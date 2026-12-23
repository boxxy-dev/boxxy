//! Character package local state scanner, verification, atomic installation, and safe removal.

use super::archive::{
    STAGING_DIR_NAME, StagingDirGuard, atomic_replace_existing_dir, copy_preserved_user_overrides,
    extract_and_verify_tar_gz, sync_dir_best_effort,
};
use super::{InstallKind, InstallOutcome, MAX_SLUG_LEN, satisfies_min_version};
use crate::client::StoreError;
use crate::receipt::{
    LocalPackageInventory, StoreReceipt, USER_OVERRIDE_FILES, compute_local_package_inventory,
    is_valid_sha256_hex, sha256_hex, write_store_receipt,
};
use crate::schema::{ChangedAspect, CharacterCatalogItem, LocalInstallState};
use boxxy_claw_protocol::character_loader::{
    get_characters_dir, save_character_order_in, validate_character_package_dir,
    validate_relative_asset_path,
};
use boxxy_claw_protocol::characters::CharacterManifest;
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::Path;

/// Slugs reserved by built-in Boxxy Terminal characters — rejected for install, overwrite, and removal.
pub const RESERVED_CHARACTER_SLUGS: &[&str] = &["inco-gnito", "niko-una", "levi-kujo", "kuro"];

/// UUIDs reserved by built-in Boxxy Terminal characters — rejected for install and overwrite.
pub const RESERVED_CHARACTER_IDS: &[&str] = &[
    "__incognito__",
    "00000001-0000-4000-8000-000000000001",
    "00000002-0000-4000-8000-000000000002",
    "00000003-0000-4000-8000-000000000003",
];

const MAX_UNCOMPRESSED_CHARACTER_BYTES: u64 = 8 * 1024 * 1024; // 8 MiB hard ceiling
const MAX_USER_OVERRIDE_FILE_BYTES: u64 = 10 * 1024 * 1024; // 10 MiB ceiling for custom_avatar/portrait

#[derive(Debug, Deserialize)]
struct MinimalCharacterToml {
    #[serde(default)]
    id: Option<String>,
}

struct InstalledCharacterEntry {
    slug: String,
    id: Option<String>,
    version: String,
    manifest: Option<CharacterManifest>,
    inventory: LocalPackageInventory,
}

/// Returns `true` if `slug` is one of Boxxy's reserved built-in character slugs.
#[must_use]
pub fn is_reserved_character_slug(slug: &str) -> bool {
    let trimmed = slug.trim();
    RESERVED_CHARACTER_SLUGS
        .iter()
        .any(|reserved| trimmed.eq_ignore_ascii_case(reserved))
}

/// Returns `true` if `id` is one of Boxxy's reserved built-in character UUIDs.
#[must_use]
pub fn is_reserved_character_id(id: &str) -> bool {
    let trimmed = id.trim();
    RESERVED_CHARACTER_IDS
        .iter()
        .any(|reserved| trimmed.eq_ignore_ascii_case(reserved))
}

/// Validates a lowercase kebab-case character package slug (`^[a-z0-9]+(-[a-z0-9]+)*$`, `<= 48` chars).
///
/// # Errors
/// Returns [`StoreError`] if `slug` is empty, oversized, reserved, or not lowercase kebab-case.
pub fn validate_store_slug(slug: &str) -> Result<(), StoreError> {
    if slug.is_empty() || slug.len() > MAX_SLUG_LEN {
        return Err(StoreError::InvalidPackage(format!(
            "Invalid character slug '{slug}'"
        )));
    }
    if is_reserved_character_slug(slug) {
        return Err(StoreError::ReservedCharacter(slug.to_string()));
    }
    let valid = slug.split('-').all(|seg| {
        !seg.is_empty()
            && seg
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    });
    if !valid {
        return Err(StoreError::InvalidPackage(format!(
            "Slug '{slug}' must be lowercase kebab-case"
        )));
    }
    Ok(())
}

/// Fast zero-hashing check returning `true` if `<config_dir>/boxxyclaw/characters/` contains
/// at least one non-reserved character folder with a `CHARACTER.toml` file.
#[must_use]
pub fn has_any_non_reserved_installed_character() -> bool {
    let Ok(chars_dir) = get_characters_dir() else {
        return false;
    };
    has_any_non_reserved_installed_character_in(&chars_dir)
}

/// Directory-parameterized variant of [`has_any_non_reserved_installed_character`].
#[must_use]
pub fn has_any_non_reserved_installed_character_in(characters_dir: &Path) -> bool {
    let Ok(read_dir) = fs::read_dir(characters_dir) else {
        return false;
    };
    for entry in read_dir.flatten() {
        let name_os = entry.file_name();
        let Some(slug) = name_os.to_str() else {
            continue;
        };
        if slug.is_empty() || slug.starts_with('.') || is_reserved_character_slug(slug) {
            continue;
        }
        if entry.file_type().is_ok_and(|ft| ft.is_dir())
            && entry.path().join("CHARACTER.toml").is_file()
        {
            return true;
        }
    }
    false
}

/// Classifies every catalog item against the active `<config_dir>/boxxyclaw/characters/` directory.
#[must_use]
pub fn classify_catalog_items(
    items: &[CharacterCatalogItem],
) -> HashMap<String, LocalInstallState> {
    let Ok(chars_dir) = get_characters_dir() else {
        return HashMap::new();
    };
    classify_catalog_items_in(&chars_dir, items, env!("CARGO_PKG_VERSION"))
}

/// Directory- and version-parameterized variant of [`classify_catalog_items`].
#[must_use]
pub fn classify_catalog_items_in(
    characters_dir: &Path,
    items: &[CharacterCatalogItem],
    app_version: &str,
) -> HashMap<String, LocalInstallState> {
    let installed = scan_installed_entries(characters_dir);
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
            (Some(idx), false) => classify_single_installed(item, &installed[idx]),
        };
        out.insert(item.slug.clone(), state);
    }
    out
}

fn classify_single_installed(
    item: &CharacterCatalogItem,
    local: &InstalledCharacterEntry,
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
        let changed_aspects = diff_changed_aspects(item, local.manifest.as_ref(), base_map);
        return LocalInstallState::UpdateAvailable {
            local_slug: local.slug.clone(),
            installed_version: local.version.clone(),
            new_version: item.version.clone(),
            changed_aspects,
            modified_locally,
        };
    }

    let changed_aspects = diff_changed_aspects(item, local.manifest.as_ref(), &inv.file_sha256);
    LocalInstallState::UpdateAvailable {
        local_slug: local.slug.clone(),
        installed_version: local.version.clone(),
        new_version: item.version.clone(),
        changed_aspects,
        modified_locally: false,
    }
}

fn diff_changed_aspects(
    item: &CharacterCatalogItem,
    local_manifest: Option<&CharacterManifest>,
    baseline_files: &BTreeMap<String, String>,
) -> Vec<ChangedAspect> {
    let mut aspects = HashSet::with_capacity(4);
    let mut all_names: HashSet<&str> = baseline_files.keys().map(String::as_str).collect();
    for k in item.download.file_sha256.keys() {
        all_names.insert(k.as_str());
    }

    let declared_avatar = local_manifest.and_then(|m| m.assets.avatar.as_deref());
    let declared_portrait = local_manifest.and_then(|m| m.assets.portrait.as_deref());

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
        let lower = name.to_ascii_lowercase();
        if lower == "character.toml" {
            aspects.insert(ChangedAspect::Persona);
        } else if lower == "manifest.toml" || lower == "license" {
            aspects.insert(ChangedAspect::Metadata);
        } else if declared_portrait == Some(name)
            || lower.starts_with("portrait.")
            || item
                .assets
                .portrait_url
                .rsplit('/')
                .next()
                .is_some_and(|u| u.eq_ignore_ascii_case(name))
        {
            aspects.insert(ChangedAspect::Portrait);
        } else if declared_avatar == Some(name)
            || lower.starts_with("avatar.")
            || item
                .assets
                .avatar_url
                .rsplit('/')
                .next()
                .is_some_and(|u| u.eq_ignore_ascii_case(name))
        {
            aspects.insert(ChangedAspect::Avatar);
        } else {
            aspects.insert(ChangedAspect::Metadata);
        }
    }

    let mut sorted: Vec<ChangedAspect> = aspects.into_iter().collect();
    sorted.sort();
    sorted
}

fn scan_installed_entries(characters_dir: &Path) -> Vec<InstalledCharacterEntry> {
    let Ok(read_dir) = fs::read_dir(characters_dir) else {
        return Vec::new();
    };
    let mut entries = Vec::new();

    for entry_res in read_dir.flatten() {
        let name_os = entry_res.file_name();
        let Some(slug) = name_os.to_str() else {
            continue;
        };
        if slug.is_empty() || slug.starts_with('.') || is_reserved_character_slug(slug) {
            continue;
        }
        let path = entry_res.path();
        if !entry_res.file_type().is_ok_and(|ft| ft.is_dir()) {
            continue;
        }
        let Ok(char_raw) = fs::read_to_string(path.join("CHARACTER.toml")) else {
            continue;
        };
        let Ok(parsed_char) = toml::from_str::<MinimalCharacterToml>(&char_raw) else {
            continue;
        };
        let id = parsed_char
            .id
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty() && !is_reserved_character_id(s));

        let manifest = fs::read_to_string(path.join("manifest.toml"))
            .ok()
            .and_then(|raw| toml::from_str::<CharacterManifest>(&raw).ok());
        let version = manifest
            .as_ref()
            .map(|m| m.package.version.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "1.0.0".to_string());

        let Ok(inventory) = compute_local_package_inventory(&path) else {
            continue;
        };

        entries.push(InstalledCharacterEntry {
            slug: slug.to_string(),
            id,
            version,
            manifest,
            inventory,
        });
    }

    entries
}

/// Verifies and atomically installs or updates `item` from `tar_gz_bytes` into the active
/// `<config_dir>/boxxyclaw/characters/` directory.
///
/// Blocking CPU + filesystem operation — invoke inside `spawn_blocking`.
///
/// # Errors
/// Returns [`StoreError`] on any checksum, archive structure, manifest, image, or I/O failure.
pub fn install_character_tarball(
    item: &CharacterCatalogItem,
    tar_gz_bytes: &[u8],
) -> Result<InstallOutcome, StoreError> {
    let chars_dir = get_characters_dir().map_err(|e| StoreError::Io(e.to_string()))?;
    install_character_tarball_in(&chars_dir, item, tar_gz_bytes, env!("CARGO_PKG_VERSION"))
}

/// Directory- and version-parameterized variant of [`install_character_tarball`].
///
/// # Errors
/// Returns [`StoreError`] on any checksum, archive structure, manifest, image, or I/O failure.
pub fn install_character_tarball_in(
    characters_dir: &Path,
    item: &CharacterCatalogItem,
    tar_gz_bytes: &[u8],
    app_version: &str,
) -> Result<InstallOutcome, StoreError> {
    validate_store_slug(&item.slug)?;
    if is_reserved_character_id(&item.id) {
        return Err(StoreError::ReservedCharacter(item.id.clone()));
    }
    if !satisfies_min_version(app_version, item.min_boxxy_version.as_deref()) {
        return Err(StoreError::IncompatibleVersion(
            item.min_boxxy_version.clone().unwrap_or_default(),
        ));
    }
    if !is_valid_sha256_hex(&item.download.tar_gz_sha256) {
        return Err(StoreError::InvalidPackage(
            "Missing valid tar_gz_sha256 in catalog entry".to_string(),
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

    fs::create_dir_all(characters_dir).map_err(|e| StoreError::Io(e.to_string()))?;

    // Resolve target folder: if this UUID is already installed under an existing non-reserved
    // directory slug, update that directory in-place so `characters.json` ordering stays stable.
    let existing_by_id = scan_installed_entries(characters_dir)
        .into_iter()
        .find(|e| e.id.as_deref() == Some(item.id.as_str()));
    let target_slug = existing_by_id
        .as_ref()
        .map_or_else(|| item.slug.clone(), |e| e.slug.clone());
    let target_dir = characters_dir.join(&target_slug);

    if let Ok(sym_meta) = fs::symlink_metadata(&target_dir)
        && sym_meta.file_type().is_symlink()
    {
        return Err(StoreError::InvalidPackage(format!(
            "Refusing to overwrite symlinked character directory '{}'",
            target_dir.display()
        )));
    }

    let op_dir = characters_dir
        .join(STAGING_DIR_NAME)
        .join(uuid::Uuid::new_v4().to_string());
    let _staging_guard = StagingDirGuard(op_dir.clone());
    let staged_char_dir = op_dir.join(&item.slug);
    fs::create_dir_all(&staged_char_dir).map_err(|e| StoreError::Io(e.to_string()))?;

    extract_and_verify_tar_gz(
        &item.slug,
        &item.download,
        tar_gz_bytes,
        &staged_char_dir,
        MAX_UNCOMPRESSED_CHARACTER_BYTES,
        None,
    )?;
    verify_staged_character_package(item, &staged_char_dir)?;

    let receipt = StoreReceipt {
        source: "boxxy-store".to_string(),
        slug: item.slug.clone(),
        id: item.id.clone(),
        installed_version: item.version.clone(),
        installed_package_sha256: item.package_sha256.clone(),
        installed_file_sha256: item.download.file_sha256.clone(),
        installed_at: chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
    };
    write_store_receipt(&staged_char_dir, &receipt)
        .map_err(|e| StoreError::Io(format!("Failed writing store receipt: {e}")))?;

    let is_update = target_dir.exists();
    if is_update {
        copy_preserved_user_overrides(
            &target_dir,
            &staged_char_dir,
            USER_OVERRIDE_FILES,
            MAX_USER_OVERRIDE_FILE_BYTES,
        )?;
        sync_dir_best_effort(&staged_char_dir);
        atomic_replace_existing_dir(&staged_char_dir, &target_dir, characters_dir)?;
    } else {
        sync_dir_best_effort(&staged_char_dir);
        fs::rename(&staged_char_dir, &target_dir).map_err(|e| {
            StoreError::Io(format!(
                "Failed moving staged package to {}: {e}",
                target_dir.display()
            ))
        })?;
    }
    sync_dir_best_effort(characters_dir);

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

fn verify_staged_character_package(
    item: &CharacterCatalogItem,
    staged_char_dir: &Path,
) -> Result<(), StoreError> {
    let diag = validate_character_package_dir(staged_char_dir);
    if let Some(err) = diag.error {
        return Err(StoreError::InvalidPackage(err));
    }
    if diag.schema_version < 2 {
        return Err(StoreError::InvalidPackage(
            "Store package is missing a valid schema_version = 2 manifest.toml".to_string(),
        ));
    }

    let char_raw = fs::read_to_string(staged_char_dir.join("CHARACTER.toml"))
        .map_err(|e| StoreError::InvalidPackage(format!("CHARACTER.toml read error: {e}")))?;
    let parsed_char: MinimalCharacterToml = toml::from_str(&char_raw)
        .map_err(|e| StoreError::InvalidPackage(format!("CHARACTER.toml parse error: {e}")))?;
    let pkg_id = parsed_char.id.unwrap_or_default();
    if !pkg_id.trim().eq_ignore_ascii_case(&item.id) {
        return Err(StoreError::InvalidPackage(format!(
            "CHARACTER.toml id '{}' does not match catalog id '{}'",
            pkg_id.trim(),
            item.id
        )));
    }

    let man_raw = fs::read_to_string(staged_char_dir.join("manifest.toml"))
        .map_err(|e| StoreError::InvalidPackage(format!("manifest.toml read error: {e}")))?;
    let manifest: CharacterManifest = toml::from_str(&man_raw)
        .map_err(|e| StoreError::InvalidPackage(format!("manifest.toml parse error: {e}")))?;

    for (label, opt_rel) in [
        ("avatar", manifest.assets.avatar.as_deref()),
        ("portrait", manifest.assets.portrait.as_deref()),
    ] {
        let Some(rel) = opt_rel else {
            return Err(StoreError::InvalidPackage(format!(
                "Store character manifest.toml is missing required [assets].{label}"
            )));
        };
        let clean = validate_relative_asset_path(rel, true)
            .map_err(|e| StoreError::InvalidPackage(e.to_string()))?;
        let img_bytes = fs::read(staged_char_dir.join(&clean))
            .map_err(|e| StoreError::InvalidPackage(format!("Missing {label} '{clean}': {e}")))?;
        boxxy_assets::image::decode_character_asset_rgba(&img_bytes).map_err(|e| {
            StoreError::InvalidPackage(format!("Invalid {label} image '{clean}': {e}"))
        })?;
    }

    Ok(())
}

/// Removes an installed non-reserved character from `<config_dir>/boxxyclaw/characters/` and
/// prunes its slug from `characters.json` if present.
///
/// # Errors
/// Returns [`StoreError`] if `slug` is reserved, unsafe, or removal fails.
pub fn remove_installed_character(slug: &str) -> Result<(), StoreError> {
    let chars_dir = get_characters_dir().map_err(|e| StoreError::Io(e.to_string()))?;
    remove_installed_character_in(&chars_dir, slug)
}

/// Directory-parameterized variant of [`remove_installed_character`].
///
/// # Errors
/// Returns [`StoreError`] if `slug` is reserved, unsafe, or removal fails.
pub fn remove_installed_character_in(characters_dir: &Path, slug: &str) -> Result<(), StoreError> {
    let trimmed = slug.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('.')
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains('\0')
    {
        return Err(StoreError::InvalidPackage(format!(
            "Invalid character directory name '{trimmed}'"
        )));
    }
    if is_reserved_character_slug(trimmed) {
        return Err(StoreError::ReservedCharacter(trimmed.to_string()));
    }

    let target = characters_dir.join(trimmed);
    match fs::symlink_metadata(&target) {
        Ok(meta) if meta.file_type().is_symlink() => {
            fs::remove_file(&target).map_err(|e| StoreError::Io(e.to_string()))?;
        }
        Ok(meta) if meta.file_type().is_dir() => {
            fs::remove_dir_all(&target).map_err(|e| StoreError::Io(e.to_string()))?;
        }
        Ok(_) => {
            return Err(StoreError::InvalidPackage(format!(
                "{} is not a character directory",
                target.display()
            )));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(StoreError::Io(e.to_string())),
    }

    let order_path = characters_dir.join("characters.json");
    if let Ok(raw) = fs::read_to_string(&order_path)
        && let Ok(mut order) = serde_json::from_str::<Vec<String>>(&raw)
    {
        let before = order.len();
        order.retain(|s| s != trimmed);
        if order.len() != before {
            let _ = save_character_order_in(characters_dir, &order);
        }
    }
    sync_dir_best_effort(characters_dir);
    Ok(())
}
