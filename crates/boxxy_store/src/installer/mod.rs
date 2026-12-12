//! Local state scanner, `SemVer` compatibility guard, hardened `.tar.gz` extractor,
//! atomic `RENAME_EXCHANGE` directory installer, and safe package uninstaller.

#[cfg(test)]
mod tests;

use crate::client::StoreError;
use crate::receipt::{
    LocalPackageInventory, StoreReceipt, USER_OVERRIDE_FILES, atomic_write_bytes,
    compute_local_package_inventory, is_ignored_local_file, is_valid_sha256_hex, sha256_hex,
    write_store_receipt,
};
use crate::schema::{ChangedAspect, CharacterCatalogItem, LocalInstallState};
use boxxy_claw_protocol::character_loader::{
    get_characters_dir, save_character_order_in, validate_character_package_dir,
    validate_relative_asset_path,
};
use boxxy_claw_protocol::characters::CharacterManifest;
use flate2::read::GzDecoder;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

/// Slugs reserved by built-in Boxxy Terminal characters — rejected for install, overwrite, and removal.
pub const RESERVED_CHARACTER_SLUGS: &[&str] = &["inco-gnito", "niko-una", "levi-kujo", "kuro"];

/// UUIDs reserved by built-in Boxxy Terminal characters — rejected for install and overwrite.
pub const RESERVED_CHARACTER_IDS: &[&str] = &[
    "__incognito__",
    "00000001-0000-4000-8000-000000000001",
    "00000002-0000-4000-8000-000000000002",
    "00000003-0000-4000-8000-000000000003",
];

const MAX_SLUG_LEN: usize = 48;
const MAX_UNCOMPRESSED_PACKAGE_BYTES: u64 = 8 * 1024 * 1024; // 8 MiB hard ceiling
const MAX_USER_OVERRIDE_FILE_BYTES: u64 = 10 * 1024 * 1024; // 10 MiB ceiling for custom_avatar/portrait
pub(crate) const STAGING_DIR_NAME: &str = ".store-staging";

/// Whether an installation created a new folder or atomically updated an existing character.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallKind {
    FreshInstall,
    Updated,
}

/// Summary returned by [`install_character_tarball`] / [`install_character_tarball_in`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallOutcome {
    pub slug: String,
    pub character_id: String,
    pub version: String,
    pub kind: InstallKind,
}

#[derive(Debug, Deserialize)]
struct MinimalCharacterToml {
    #[serde(default)]
    id: Option<String>,
}

struct InstalledDiskEntry {
    slug: String,
    id: Option<String>,
    version: String,
    manifest: Option<CharacterManifest>,
    inventory: LocalPackageInventory,
}

/// Formats a byte count cleanly for UI buttons and subtitles (`"610 KiB"`, `"1.2 MiB"`).
#[must_use]
pub fn format_byte_size(bytes: u64) -> String {
    const KIB: u64 = 1024;
    const MIB: u64 = 1024 * 1024;
    if bytes == 0 {
        return String::new();
    }
    if bytes < KIB {
        format!("{bytes} B")
    } else if bytes < MIB {
        format!("{} KiB", (bytes + KIB / 2) / KIB)
    } else {
        #[allow(clippy::cast_precision_loss)]
        let mib = (bytes as f64) / (MIB as f64);
        format!("{mib:.1} MiB")
    }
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

/// Validates a lowercase kebab-case package slug (`^[a-z0-9]+(-[a-z0-9]+)*$`, `<= 48` chars).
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

pub use boxxy_asset_updater::{parse_semver_triplet, satisfies_min_version};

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
pub fn classify_catalog_items(items: &[CharacterCatalogItem]) -> HashMap<String, LocalInstallState> {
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
    local: &InstalledDiskEntry,
) -> LocalInstallState {
    let inv = &local.inventory;
    if inv.package_sha256.eq_ignore_ascii_case(&item.package_sha256) {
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
            // Upstream has not changed since installation; the user edited local files.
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

    // Manual installation without `.store-receipt.json`: compare local files directly.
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
        let same = match (baseline_files.get(name), item.download.file_sha256.get(name)) {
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

fn scan_installed_entries(characters_dir: &Path) -> Vec<InstalledDiskEntry> {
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

        entries.push(InstalledDiskEntry {
            slug: slug.to_string(),
            id,
            version,
            manifest,
            inventory,
        });
    }

    entries
}

/// RAII cleanup guard ensuring `<characters_dir>/.store-staging/<op-uuid>/` is always deleted.
struct StagingDirGuard(PathBuf);

impl Drop for StagingDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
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

    extract_and_verify_tar_gz(item, tar_gz_bytes, &staged_char_dir)?;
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
        copy_preserved_user_overrides(&target_dir, &staged_char_dir)?;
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

#[allow(clippy::too_many_lines)]
fn extract_and_verify_tar_gz(
    item: &CharacterCatalogItem,
    tar_gz_bytes: &[u8],
    staged_char_dir: &Path,
) -> Result<(), StoreError> {
    if item.download.file_sha256.is_empty() {
        return Err(StoreError::InvalidPackage(
            "Catalog entry has an empty file_sha256 manifest".to_string(),
        ));
    }
    for (fname, fsha) in &item.download.file_sha256 {
        if !is_valid_sha256_hex(fsha) {
            return Err(StoreError::InvalidPackage(format!(
                "Invalid SHA-256 for declared file '{fname}'"
            )));
        }
    }

    let max_uncompressed = if item.download.uncompressed_size > 0 {
        item.download
            .uncompressed_size
            .saturating_add(4096)
            .min(MAX_UNCOMPRESSED_PACKAGE_BYTES)
    } else {
        MAX_UNCOMPRESSED_PACKAGE_BYTES
    };

    let decoder = GzDecoder::new(tar_gz_bytes);
    let mut archive = tar::Archive::new(decoder);
    archive.set_preserve_permissions(false);
    archive.set_preserve_mtime(false);

    let entries = archive
        .entries()
        .map_err(|e| StoreError::InvalidPackage(format!("Corrupt tar stream: {e}")))?;

    let mut total_uncompressed: u64 = 0;
    let mut extracted_files: BTreeMap<String, String> = BTreeMap::new();

    for entry_res in entries {
        let mut entry =
            entry_res.map_err(|e| StoreError::InvalidPackage(format!("Corrupt tar entry: {e}")))?;
        let entry_type = entry.header().entry_type();

        if entry_type.is_pax_global_extensions() || entry_type.is_pax_local_extensions() {
            if entry.size() > 4096 {
                return Err(StoreError::InvalidPackage(
                    "Oversized PAX header in archive".to_string(),
                ));
            }
            continue;
        }

        let raw_path = entry
            .path()
            .map_err(|e| StoreError::InvalidPackage(format!("Invalid UTF-8 path in tar: {e}")))?
            .into_owned();

        let mut normal_parts = Vec::with_capacity(2);
        for comp in raw_path.components() {
            match comp {
                Component::Normal(os) => {
                    let Some(s) = os.to_str() else {
                        return Err(StoreError::InvalidPackage(
                            "Non-UTF-8 filename in tar archive".to_string(),
                        ));
                    };
                    normal_parts.push(s);
                }
                _ => {
                    return Err(StoreError::InvalidPackage(format!(
                        "Unsafe path component in tar entry '{}'",
                        raw_path.display()
                    )));
                }
            }
        }

        if entry_type == tar::EntryType::Directory {
            if normal_parts.as_slice() == [item.slug.as_str()] {
                continue;
            }
            return Err(StoreError::InvalidPackage(format!(
                "Unexpected directory '{}' in archive",
                raw_path.display()
            )));
        }

        if entry_type != tar::EntryType::Regular {
            return Err(StoreError::InvalidPackage(format!(
                "Unsupported non-regular tar entry '{}' ({entry_type:?})",
                raw_path.display()
            )));
        }

        let [prefix_slug, file_name] = normal_parts.as_slice() else {
            return Err(StoreError::InvalidPackage(format!(
                "Archive entry '{}' must sit directly under '{}/'",
                raw_path.display(),
                item.slug
            )));
        };
        if *prefix_slug != item.slug {
            return Err(StoreError::InvalidPackage(format!(
                "Archive entry root '{prefix_slug}' does not match expected slug '{}'",
                item.slug
            )));
        }
        if is_ignored_local_file(file_name) {
            return Err(StoreError::InvalidPackage(format!(
                "Forbidden hidden or user-override file '{file_name}' inside store archive"
            )));
        }
        let Some(expected_file_sha) = item.download.file_sha256.get(*file_name) else {
            return Err(StoreError::InvalidPackage(format!(
                "Undeclared file '{file_name}' in archive"
            )));
        };
        if extracted_files.contains_key(*file_name) {
            return Err(StoreError::InvalidPackage(format!(
                "Duplicate file '{file_name}' in archive"
            )));
        }

        let remaining_budget = max_uncompressed
            .checked_sub(total_uncompressed)
            .ok_or_else(|| {
                StoreError::InvalidPackage("Archive exceeded uncompressed size limit".to_string())
            })?;
        if entry.size() > remaining_budget {
            return Err(StoreError::InvalidPackage(format!(
                "Entry '{file_name}' ({} B) exceeds uncompressed safety budget",
                entry.size()
            )));
        }

        let out_path = staged_char_dir.join(file_name);
        let mut out_file = File::create(&out_path)
            .map_err(|e| StoreError::Io(format!("Failed creating {}: {e}", out_path.display())))?;
        let mut hasher = Sha256::new();
        let mut limited = (&mut entry).take(remaining_budget + 1);
        let mut chunk = [0u8; 16 * 1024];
        let mut written_for_entry: u64 = 0;

        loop {
            let n = limited
                .read(&mut chunk)
                .map_err(|e| StoreError::InvalidPackage(format!("Decompression error: {e}")))?;
            if n == 0 {
                break;
            }
            written_for_entry += n as u64;
            if written_for_entry > remaining_budget {
                return Err(StoreError::InvalidPackage(
                    "Archive exceeded uncompressed size budget during stream".to_string(),
                ));
            }
            hasher.update(&chunk[..n]);
            out_file
                .write_all(&chunk[..n])
                .map_err(|e| StoreError::Io(e.to_string()))?;
        }
        out_file
            .sync_data()
            .map_err(|e| StoreError::Io(e.to_string()))?;

        total_uncompressed += written_for_entry;
        let digest = hasher.finalize();
        let mut hex = String::with_capacity(64);
        for b in digest {
            let _ = write!(&mut hex, "{b:02x}");
        }
        if !hex.eq_ignore_ascii_case(expected_file_sha) {
            return Err(StoreError::ChecksumMismatch {
                label: format!("{}/{file_name}", item.slug),
                expected: expected_file_sha.clone(),
                actual: hex,
            });
        }

        extracted_files.insert((*file_name).to_string(), hex);
    }

    for expected_name in item.download.file_sha256.keys() {
        if !extracted_files.contains_key(expected_name) {
            return Err(StoreError::InvalidPackage(format!(
                "Archive is missing declared file '{expected_name}'"
            )));
        }
    }

    for listed_name in &item.download.files {
        if !extracted_files.contains_key(listed_name) {
            return Err(StoreError::InvalidPackage(format!(
                "Archive is missing listed file '{listed_name}'"
            )));
        }
    }

    Ok(())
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

fn copy_preserved_user_overrides(
    existing_dir: &Path,
    staged_dir: &Path,
) -> Result<(), StoreError> {
    for override_name in USER_OVERRIDE_FILES {
        let src = existing_dir.join(override_name);
        let Ok(sym_meta) = fs::symlink_metadata(&src) else {
            continue;
        };
        if !sym_meta.file_type().is_file() || sym_meta.len() > MAX_USER_OVERRIDE_FILE_BYTES {
            continue;
        }
        let bytes = fs::read(&src)
            .map_err(|e| StoreError::Io(format!("Failed preserving {}: {e}", src.display())))?;
        atomic_write_bytes(&staged_dir.join(override_name), &bytes).map_err(|e| {
            StoreError::Io(format!("Failed writing preserved {override_name}: {e}"))
        })?;
    }
    Ok(())
}

/// Atomically swaps `staged_dir` and existing `target_dir` using Linux `renameat2(RENAME_EXCHANGE)`
/// so `target_dir` is never absent on disk for even a single syscall (preventing spurious
/// orphan-claim migration in `boxxy-agent`). Falls back to a `.store-backup-*` swap with rollback
/// on filesystems that do not support `RENAME_EXCHANGE`.
fn atomic_replace_existing_dir(
    staged_dir: &Path,
    target_dir: &Path,
    characters_dir: &Path,
) -> Result<(), StoreError> {
    #[cfg(target_os = "linux")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt as _;

        if let (Ok(old_c), Ok(new_c)) = (
            CString::new(staged_dir.as_os_str().as_bytes()),
            CString::new(target_dir.as_os_str().as_bytes()),
        ) {
            // SAFETY: Both paths are valid NUL-terminated CStrings; `AT_FDCWD` resolves paths
            // normally and `RENAME_EXCHANGE` atomically swaps two existing directories on the
            // same mount without deleting either.
            let rc = unsafe {
                libc::renameat2(
                    libc::AT_FDCWD,
                    old_c.as_ptr(),
                    libc::AT_FDCWD,
                    new_c.as_ptr(),
                    libc::RENAME_EXCHANGE,
                )
            };
            if rc == 0 {
                return Ok(());
            }
            let err = std::io::Error::last_os_error();
            if !matches!(
                err.raw_os_error(),
                Some(libc::EINVAL | libc::ENOSYS | libc::EOPNOTSUPP)
            ) {
                return Err(StoreError::Io(format!(
                    "Atomic directory swap failed for {}: {err}",
                    target_dir.display()
                )));
            }
        }
    }

    let backup_dir = characters_dir.join(format!(".store-backup-{}", uuid::Uuid::new_v4()));
    fs::rename(target_dir, &backup_dir).map_err(|e| {
        StoreError::Io(format!(
            "Failed backing up existing character {}: {e}",
            target_dir.display()
        ))
    })?;
    if let Err(err) = fs::rename(staged_dir, target_dir) {
        let _ = fs::rename(&backup_dir, target_dir);
        return Err(StoreError::Io(format!(
            "Failed activating updated character {}: {err}",
            target_dir.display()
        )));
    }
    let _ = fs::remove_dir_all(&backup_dir);
    Ok(())
}

fn sync_dir_best_effort(dir: &Path) {
    if let Ok(f) = File::open(dir) {
        let _ = f.sync_all();
    }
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
