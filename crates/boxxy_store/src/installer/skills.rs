//! Skills v2 package local state scanner, verification, atomic installation, and safe removal.

use super::archive::{
    STAGING_DIR_NAME, StagingDirGuard, atomic_replace_existing_dir, extract_and_verify_tar_gz,
    sync_dir_best_effort,
};
use super::{InstallKind, InstallOutcome, MAX_SLUG_LEN, satisfies_min_version};
use crate::client::{MAX_SKILL_ARCHIVE_DOWNLOAD_BYTES, StoreError};
use crate::receipt::{
    LocalPackageInventory, STORE_RECEIPT_FILENAME, StoreReceipt, compute_local_package_inventory,
    is_valid_sha256_hex, sha256_hex, write_store_receipt,
};
use crate::schema::{ChangedAspect, LocalInstallState, SkillCatalogItem};
use boxxy_claw_protocol::skill_loader::{
    ALLOWED_SKILL_PACKAGE_FILES, MAX_SKILL_MANIFEST_BYTES, SkillManifest, get_skills_dir,
    is_kebab_case_token, is_reserved_skill_slug, parse_skill_uuid_v4, validate_skill_package_dir,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::Path;

pub use boxxy_claw_protocol::skill_loader::RESERVED_SKILL_SLUGS;

const MAX_UNCOMPRESSED_SKILL_BYTES: u64 = 512 * 1024; // 512 KiB hard ceiling

struct InstalledSkillEntry {
    slug: String,
    id: Option<String>,
    version: String,
    inventory: LocalPackageInventory,
}

/// Validates a lowercase kebab-case skill package slug (`^[a-z0-9]+(-[a-z0-9]+)*$`, `<= 48` chars).
///
/// # Errors
/// Returns [`StoreError`] if `slug` is empty, oversized, reserved, or not lowercase kebab-case.
pub fn validate_skill_store_slug(slug: &str) -> Result<(), StoreError> {
    if slug.is_empty() || slug.len() > MAX_SLUG_LEN {
        return Err(StoreError::InvalidPackage(format!(
            "Invalid skill slug '{slug}'"
        )));
    }
    if is_reserved_skill_slug(slug) {
        return Err(StoreError::ReservedSkill(slug.to_string()));
    }
    if !is_kebab_case_token(slug) {
        return Err(StoreError::InvalidPackage(format!(
            "Skill slug '{slug}' must be lowercase kebab-case"
        )));
    }
    Ok(())
}

/// Fast zero-hashing check returning `true` if `<config_dir>/boxxyclaw/skills/` contains at least
/// one non-reserved Skills v2 package folder (`manifest.toml` + `SKILL.md` or `.store-receipt.json`).
#[must_use]
pub fn has_any_non_reserved_installed_skill() -> bool {
    has_any_non_reserved_installed_skill_in(&get_skills_dir())
}

/// Directory-parameterized variant of [`has_any_non_reserved_installed_skill`].
#[must_use]
pub fn has_any_non_reserved_installed_skill_in(skills_dir: &Path) -> bool {
    let Ok(read_dir) = fs::read_dir(skills_dir) else {
        return false;
    };
    for entry in read_dir.flatten() {
        let name_os = entry.file_name();
        let Some(slug) = name_os.to_str() else {
            continue;
        };
        if slug.is_empty() || slug.starts_with('.') || is_reserved_skill_slug(slug) {
            continue;
        }
        let path = entry.path();
        if entry.file_type().is_ok_and(|ft| ft.is_dir())
            && path.join("SKILL.md").is_file()
            && (path.join("manifest.toml").is_file() || path.join(STORE_RECEIPT_FILENAME).is_file())
        {
            return true;
        }
    }
    false
}

/// Classifies every skill catalog item against the active `<config_dir>/boxxyclaw/skills/` directory.
#[must_use]
pub fn classify_skill_catalog_items(
    items: &[SkillCatalogItem],
) -> HashMap<String, LocalInstallState> {
    classify_skill_catalog_items_in(&get_skills_dir(), items, env!("CARGO_PKG_VERSION"))
}

/// Directory- and version-parameterized variant of [`classify_skill_catalog_items`].
#[must_use]
pub fn classify_skill_catalog_items_in(
    skills_dir: &Path,
    items: &[SkillCatalogItem],
    app_version: &str,
) -> HashMap<String, LocalInstallState> {
    let installed = scan_installed_skills(skills_dir);
    let mut by_id: HashMap<&str, usize> = HashMap::with_capacity(installed.len());
    let mut by_slug: HashMap<&str, usize> = HashMap::with_capacity(installed.len());

    for (idx, entry) in installed.iter().enumerate() {
        by_slug.insert(entry.slug.as_str(), idx);
        if let Some(ref id) = entry.id {
            by_id.insert(id.as_str(), idx);
        }
    }

    let mut out = HashMap::with_capacity(items.len());
    for item in items {
        let incompatible = !satisfies_min_version(app_version, item.min_boxxy_version.as_deref());
        let matched_idx = by_id
            .get(item.id.as_str())
            .copied()
            .or_else(|| by_slug.get(item.slug.as_str()).copied());

        let state = match (matched_idx, incompatible) {
            (_, true) => LocalInstallState::Incompatible {
                required_version: item.min_boxxy_version.clone().unwrap_or_default(),
            },
            (None, false) => LocalInstallState::NotInstalled,
            (Some(idx), false) => classify_single_installed_skill(item, &installed[idx]),
        };
        out.insert(item.slug.clone(), state);
    }
    out
}

fn classify_single_installed_skill(
    item: &SkillCatalogItem,
    local: &InstalledSkillEntry,
) -> LocalInstallState {
    let inv = &local.inventory;
    if inv
        .package_sha256
        .eq_ignore_ascii_case(&item.package_sha256)
    {
        return LocalInstallState::Installed {
            local_slug: local.slug.clone(),
            version: local.version.clone(),
            modified_locally: false,
        };
    }

    if let Some(ref receipt) = inv.receipt {
        let upstream_changed = !receipt
            .installed_package_sha256
            .eq_ignore_ascii_case(&item.package_sha256)
            || receipt.installed_version != item.version;
        let modified_locally = !inv
            .package_sha256
            .eq_ignore_ascii_case(&receipt.installed_package_sha256);

        if !upstream_changed {
            return LocalInstallState::Installed {
                local_slug: local.slug.clone(),
                version: local.version.clone(),
                modified_locally: true,
            };
        }

        let base_map = if receipt.installed_file_sha256.is_empty() {
            &inv.file_sha256
        } else {
            &receipt.installed_file_sha256
        };
        let changed_aspects = diff_skill_changed_aspects(item, base_map);
        return LocalInstallState::UpdateAvailable {
            local_slug: local.slug.clone(),
            installed_version: local.version.clone(),
            new_version: item.version.clone(),
            changed_aspects,
            modified_locally,
        };
    }

    let changed_aspects = diff_skill_changed_aspects(item, &inv.file_sha256);
    LocalInstallState::UpdateAvailable {
        local_slug: local.slug.clone(),
        installed_version: local.version.clone(),
        new_version: item.version.clone(),
        changed_aspects,
        modified_locally: false,
    }
}

fn diff_skill_changed_aspects(
    item: &SkillCatalogItem,
    baseline_files: &BTreeMap<String, String>,
) -> Vec<ChangedAspect> {
    let mut aspects = HashSet::with_capacity(2);
    let mut all_names: HashSet<&str> = baseline_files.keys().map(String::as_str).collect();
    for k in item.download.file_sha256.keys() {
        all_names.insert(k.as_str());
    }

    for name in all_names {
        let same = match (
            baseline_files.get(name),
            item.download.file_sha256.get(name),
        ) {
            (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
            _ => false,
        };
        if same {
            continue;
        }
        if name.eq_ignore_ascii_case("SKILL.md") {
            aspects.insert(ChangedAspect::Instructions);
        } else {
            aspects.insert(ChangedAspect::Metadata);
        }
    }

    let mut sorted: Vec<ChangedAspect> = aspects.into_iter().collect();
    sorted.sort();
    sorted
}

fn scan_installed_skills(skills_dir: &Path) -> Vec<InstalledSkillEntry> {
    let Ok(read_dir) = fs::read_dir(skills_dir) else {
        return Vec::new();
    };
    let mut entries = Vec::new();

    for entry_res in read_dir.flatten() {
        let name_os = entry_res.file_name();
        let Some(slug) = name_os.to_str() else {
            continue;
        };
        if slug.is_empty() || slug.starts_with('.') || is_reserved_skill_slug(slug) {
            continue;
        }
        let path = entry_res.path();
        if !entry_res.file_type().is_ok_and(|ft| ft.is_dir()) {
            continue;
        }
        if !path.join("SKILL.md").is_file() {
            continue;
        }

        let manifest_path = path.join("manifest.toml");
        let manifest = fs::symlink_metadata(&manifest_path)
            .ok()
            .filter(|m| m.file_type().is_file() && m.len() <= MAX_SKILL_MANIFEST_BYTES)
            .and_then(|_| fs::read_to_string(&manifest_path).ok())
            .and_then(|raw| toml::from_str::<SkillManifest>(&raw).ok());

        let Ok(inventory) = compute_local_package_inventory(&path) else {
            continue;
        };

        let id = manifest
            .as_ref()
            .and_then(|m| m.package.id.as_deref())
            .and_then(parse_skill_uuid_v4)
            .or_else(|| {
                inventory
                    .receipt
                    .as_ref()
                    .and_then(|r| parse_skill_uuid_v4(&r.id))
            });

        let version = manifest
            .as_ref()
            .map(|m| m.package.version.trim().to_string())
            .filter(|v| !v.is_empty())
            .or_else(|| {
                inventory
                    .receipt
                    .as_ref()
                    .map(|r| r.installed_version.trim().to_string())
                    .filter(|v| !v.is_empty())
            })
            .unwrap_or_else(|| "1.0.0".to_string());

        entries.push(InstalledSkillEntry {
            slug: slug.to_string(),
            id,
            version,
            inventory,
        });
    }

    entries
}

/// Verifies and atomically installs or updates `item` from `tar_gz_bytes` into
/// `<config_dir>/boxxyclaw/skills/`.
///
/// Blocking CPU + filesystem operation — invoke inside `spawn_blocking`.
///
/// # Errors
/// Returns [`StoreError`] on any checksum, archive structure, manifest, frontmatter, or I/O failure.
pub fn install_skill_tarball(
    item: &SkillCatalogItem,
    tar_gz_bytes: &[u8],
) -> Result<InstallOutcome, StoreError> {
    let skills_dir = get_skills_dir();
    install_skill_tarball_in(&skills_dir, item, tar_gz_bytes, env!("CARGO_PKG_VERSION"))
}

/// Directory- and version-parameterized variant of [`install_skill_tarball`].
///
/// # Errors
/// Returns [`StoreError`] on any checksum, archive structure, manifest, frontmatter, or I/O failure.
#[allow(clippy::too_many_lines)]
pub fn install_skill_tarball_in(
    skills_dir: &Path,
    item: &SkillCatalogItem,
    tar_gz_bytes: &[u8],
    app_version: &str,
) -> Result<InstallOutcome, StoreError> {
    validate_skill_store_slug(&item.slug)?;
    if tar_gz_bytes.len() > MAX_SKILL_ARCHIVE_DOWNLOAD_BYTES {
        return Err(StoreError::PayloadTooLarge {
            url: format!("{}.tar.gz", item.slug),
            limit_bytes: MAX_SKILL_ARCHIVE_DOWNLOAD_BYTES,
        });
    }
    if parse_skill_uuid_v4(&item.id).is_none() {
        return Err(StoreError::InvalidPackage(format!(
            "Skill catalog id '{}' is not a valid UUIDv4",
            item.id
        )));
    }
    if !satisfies_min_version(app_version, item.min_boxxy_version.as_deref()) {
        return Err(StoreError::IncompatibleVersion(
            item.min_boxxy_version.clone().unwrap_or_default(),
        ));
    }
    if !is_valid_sha256_hex(&item.download.tar_gz_sha256) {
        return Err(StoreError::InvalidPackage(
            "Missing valid tar_gz_sha256 in skill catalog entry".to_string(),
        ));
    }

    let actual_tar_sha = sha256_hex(tar_gz_bytes);
    if !actual_tar_sha.eq_ignore_ascii_case(&item.download.tar_gz_sha256) {
        return Err(StoreError::ChecksumMismatch {
            label: format!("{}.tar.gz", item.slug),
            expected: item.download.tar_gz_sha256.clone(),
            actual: actual_tar_sha,
        });
    }

    fs::create_dir_all(skills_dir).map_err(|e| StoreError::Io(e.to_string()))?;

    let existing_by_id = scan_installed_skills(skills_dir)
        .into_iter()
        .find(|e| e.id.as_deref() == Some(item.id.as_str()));
    let target_slug = existing_by_id
        .as_ref()
        .map_or_else(|| item.slug.clone(), |e| e.slug.clone());
    if is_reserved_skill_slug(&target_slug) {
        return Err(StoreError::ReservedSkill(target_slug));
    }
    let target_dir = skills_dir.join(&target_slug);

    if let Ok(sym_meta) = fs::symlink_metadata(&target_dir) {
        if sym_meta.file_type().is_symlink() {
            return Err(StoreError::InvalidPackage(format!(
                "Refusing to overwrite symlinked skill directory '{}'",
                target_dir.display()
            )));
        }
        if !sym_meta.file_type().is_dir() {
            return Err(StoreError::InvalidPackage(format!(
                "Refusing to overwrite non-directory skill path '{}'",
                target_dir.display()
            )));
        }
    }

    let op_dir = skills_dir
        .join(STAGING_DIR_NAME)
        .join(uuid::Uuid::new_v4().to_string());
    let _staging_guard = StagingDirGuard(op_dir.clone());
    let staged_skill_dir = op_dir.join(&item.slug);
    fs::create_dir_all(&staged_skill_dir).map_err(|e| StoreError::Io(e.to_string()))?;

    extract_and_verify_tar_gz(
        &item.slug,
        &item.download,
        tar_gz_bytes,
        &staged_skill_dir,
        MAX_UNCOMPRESSED_SKILL_BYTES,
        Some(ALLOWED_SKILL_PACKAGE_FILES),
    )?;
    verify_staged_skill_package(item, &staged_skill_dir)?;

    let receipt = StoreReceipt {
        source: "boxxy-store".to_string(),
        slug: item.slug.clone(),
        id: item.id.clone(),
        installed_version: item.version.clone(),
        installed_package_sha256: item.package_sha256.clone(),
        installed_file_sha256: item.download.file_sha256.clone(),
        installed_at: chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
    };
    write_store_receipt(&staged_skill_dir, &receipt)
        .map_err(|e| StoreError::Io(format!("Failed writing skill store receipt: {e}")))?;

    let is_update = target_dir.exists();
    sync_dir_best_effort(&staged_skill_dir);
    if is_update {
        atomic_replace_existing_dir(&staged_skill_dir, &target_dir, skills_dir)?;
    } else {
        fs::rename(&staged_skill_dir, &target_dir).map_err(|e| {
            StoreError::Io(format!(
                "Failed moving staged skill to {}: {e}",
                target_dir.display()
            ))
        })?;
    }
    sync_dir_best_effort(skills_dir);

    Ok(InstallOutcome {
        slug: target_slug,
        character_id: item.id.clone(),
        version: item.version.clone(),
        kind: if is_update {
            InstallKind::Updated
        } else {
            InstallKind::FreshInstall
        },
    })
}

fn verify_staged_skill_package(
    item: &SkillCatalogItem,
    staged_skill_dir: &Path,
) -> Result<(), StoreError> {
    let validated =
        validate_skill_package_dir(staged_skill_dir).map_err(StoreError::InvalidPackage)?;
    if !validated.id.eq_ignore_ascii_case(&item.id) {
        return Err(StoreError::InvalidPackage(format!(
            "manifest.toml [package].id '{}' does not match catalog id '{}'",
            validated.id, item.id
        )));
    }
    Ok(())
}

/// Removes an installed non-reserved Skills v2 package folder from
/// `<config_dir>/boxxyclaw/skills/`.
///
/// # Errors
/// Returns [`StoreError`] if `slug` is reserved, unsafe, not a directory, or removal fails.
pub fn remove_installed_skill(slug: &str) -> Result<(), StoreError> {
    let skills_dir = get_skills_dir();
    remove_installed_skill_in(&skills_dir, slug)
}

/// Directory-parameterized variant of [`remove_installed_skill`].
///
/// # Errors
/// Returns [`StoreError`] if `slug` is reserved, unsafe, not a directory, or removal fails.
pub fn remove_installed_skill_in(skills_dir: &Path, slug: &str) -> Result<(), StoreError> {
    let trimmed = slug.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('.')
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains('\0')
    {
        return Err(StoreError::InvalidPackage(format!(
            "Invalid skill directory name '{trimmed}'"
        )));
    }
    if is_reserved_skill_slug(trimmed) {
        return Err(StoreError::ReservedSkill(trimmed.to_string()));
    }

    let target = skills_dir.join(trimmed);
    match fs::symlink_metadata(&target) {
        Ok(meta) if meta.file_type().is_symlink() => {
            fs::remove_file(&target).map_err(|e| StoreError::Io(e.to_string()))?;
        }
        Ok(meta) if meta.file_type().is_dir() => {
            fs::remove_dir_all(&target).map_err(|e| StoreError::Io(e.to_string()))?;
        }
        Ok(_) => {
            return Err(StoreError::InvalidPackage(format!(
                "{} is not a skill package directory",
                target.display()
            )));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(StoreError::Io(e.to_string())),
    }

    sync_dir_best_effort(skills_dir);
    Ok(())
}
