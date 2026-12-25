//! Themes v2 package local state scanner, verification, atomic installation, and safe removal.

use super::archive::{
    STAGING_DIR_NAME, StagingDirGuard, atomic_replace_existing_dir, copy_preserved_user_overrides,
    extract_and_verify_tar_gz, sync_dir_best_effort,
};
use super::{InstallKind, InstallOutcome, MAX_SLUG_LEN, satisfies_min_version};
use crate::client::{MAX_THEME_ARCHIVE_DOWNLOAD_BYTES, StoreError};
use crate::receipt::{
    LocalPackageInventory, StoreReceipt, compute_local_package_inventory, is_valid_sha256_hex,
    read_store_receipt, sha256_hex, write_store_receipt,
};
use crate::schema::{ChangedAspect, LocalInstallState, ThemeCatalogItem};
use boxxy_themes::app_theme::{
    CUSTOM_THEME_OVERRIDES_FILE, ThemeDocToml, ThemeManifest, get_app_themes_dir,
    invalidate_community_theme_cache, is_reserved_theme_slug, parse_uuid_v4,
    validate_theme_package_dir,
};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::Path;

pub use boxxy_themes::app_theme::RESERVED_THEME_SLUGS;

const MAX_UNCOMPRESSED_THEME_BYTES: u64 = 1024 * 1024; // 1 MiB hard ceiling
const MAX_THEME_CUSTOM_OVERRIDE_BYTES: u64 = 256 * 1024; // 256 KiB ceiling for custom.toml
const ALLOWED_THEME_FILES: &[&str] = &["manifest.toml", "THEME.toml", "LICENSE"];
const THEME_OVERRIDE_FILES: &[&str] = &[CUSTOM_THEME_OVERRIDES_FILE];

struct InstalledThemeEntry {
    slug: String,
    id: Option<String>,
    version: String,
    inventory: LocalPackageInventory,
}

/// Validates a lowercase kebab-case theme package slug (`^[a-z0-9]+(-[a-z0-9]+)*$`, `<= 48` chars).
///
/// # Errors
/// Returns [`StoreError`] if `slug` is empty, oversized, reserved, or not lowercase kebab-case.
pub fn validate_theme_store_slug(slug: &str) -> Result<(), StoreError> {
    if slug.is_empty() || slug.len() > MAX_SLUG_LEN {
        return Err(StoreError::InvalidPackage(format!(
            "Invalid theme slug '{slug}'"
        )));
    }
    if is_reserved_theme_slug(slug) {
        return Err(StoreError::ReservedTheme(slug.to_string()));
    }
    let valid = slug.split('-').all(|seg| {
        !seg.is_empty()
            && seg
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
    });
    if !valid {
        return Err(StoreError::InvalidPackage(format!(
            "Theme slug '{slug}' must be lowercase kebab-case"
        )));
    }
    Ok(())
}

/// Fast zero-hashing check returning `true` if `<config_dir>/themes/` contains at least one
/// non-reserved Themes v2 package folder (`manifest.toml` + `THEME.toml`).
#[must_use]
pub fn has_any_non_reserved_installed_theme() -> bool {
    has_any_non_reserved_installed_theme_in(&get_app_themes_dir())
}

/// Directory-parameterized variant of [`has_any_non_reserved_installed_theme`].
#[must_use]
pub fn has_any_non_reserved_installed_theme_in(themes_dir: &Path) -> bool {
    let Ok(read_dir) = fs::read_dir(themes_dir) else {
        return false;
    };
    for entry in read_dir.flatten() {
        let name_os = entry.file_name();
        let Some(slug) = name_os.to_str() else {
            continue;
        };
        if slug.is_empty() || slug.starts_with('.') || is_reserved_theme_slug(slug) {
            continue;
        }
        let path = entry.path();
        if entry.file_type().is_ok_and(|ft| ft.is_dir())
            && path.join("manifest.toml").is_file()
            && path.join("THEME.toml").is_file()
        {
            return true;
        }
    }
    false
}

/// Whether the theme `slug` in `<config_dir>/themes/` was installed from Boxxy Store. Reads a file.
#[must_use]
pub fn is_store_theme(slug: &str) -> bool {
    is_store_theme_in(&get_app_themes_dir(), slug)
}

/// Directory-parameterized variant of [`is_store_theme`].
#[must_use]
pub fn is_store_theme_in(themes_dir: &Path, slug: &str) -> bool {
    validate_theme_store_slug(slug).is_ok() && read_store_receipt(&themes_dir.join(slug)).is_some()
}

/// Classifies every theme catalog item against the active `<config_dir>/themes/` directory.
#[must_use]
pub fn classify_theme_catalog_items(
    items: &[ThemeCatalogItem],
) -> HashMap<String, LocalInstallState> {
    classify_theme_catalog_items_in(&get_app_themes_dir(), items, env!("CARGO_PKG_VERSION"))
}

/// Directory- and version-parameterized variant of [`classify_theme_catalog_items`].
#[must_use]
pub fn classify_theme_catalog_items_in(
    themes_dir: &Path,
    items: &[ThemeCatalogItem],
    app_version: &str,
) -> HashMap<String, LocalInstallState> {
    let installed = scan_installed_themes(themes_dir);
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
            (Some(idx), false) => classify_single_installed_theme(item, &installed[idx]),
        };
        out.insert(item.slug.clone(), state);
    }
    out
}

fn classify_single_installed_theme(
    item: &ThemeCatalogItem,
    local: &InstalledThemeEntry,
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
        let changed_aspects = diff_theme_changed_aspects(item, base_map);
        return LocalInstallState::UpdateAvailable {
            local_slug: local.slug.clone(),
            installed_version: local.version.clone(),
            new_version: item.version.clone(),
            changed_aspects,
            modified_locally,
        };
    }

    let changed_aspects = diff_theme_changed_aspects(item, &inv.file_sha256);
    LocalInstallState::UpdateAvailable {
        local_slug: local.slug.clone(),
        installed_version: local.version.clone(),
        new_version: item.version.clone(),
        changed_aspects,
        modified_locally: false,
    }
}

fn diff_theme_changed_aspects(
    item: &ThemeCatalogItem,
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
        if name.eq_ignore_ascii_case("THEME.toml") {
            aspects.insert(ChangedAspect::Colors);
        } else {
            aspects.insert(ChangedAspect::Metadata);
        }
    }

    let mut sorted: Vec<ChangedAspect> = aspects.into_iter().collect();
    sorted.sort();
    sorted
}

fn scan_installed_themes(themes_dir: &Path) -> Vec<InstalledThemeEntry> {
    let Ok(read_dir) = fs::read_dir(themes_dir) else {
        return Vec::new();
    };
    let mut entries = Vec::new();

    for entry_res in read_dir.flatten() {
        let name_os = entry_res.file_name();
        let Some(slug) = name_os.to_str() else {
            continue;
        };
        if slug.is_empty() || slug.starts_with('.') || is_reserved_theme_slug(slug) {
            continue;
        }
        let path = entry_res.path();
        if !entry_res.file_type().is_ok_and(|ft| ft.is_dir()) {
            continue;
        }
        let Ok(theme_raw) = fs::read_to_string(path.join("THEME.toml")) else {
            continue;
        };
        let Ok(parsed_theme) = toml::from_str::<ThemeDocToml>(&theme_raw) else {
            continue;
        };
        let id = parsed_theme.id.as_deref().and_then(parse_uuid_v4);

        let manifest = fs::read_to_string(path.join("manifest.toml"))
            .ok()
            .and_then(|raw| toml::from_str::<ThemeManifest>(&raw).ok());
        let version = manifest
            .as_ref()
            .map(|m| m.package.version.trim().to_string())
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| "1.0.0".to_string());

        let Ok(inventory) = compute_local_package_inventory(&path) else {
            continue;
        };

        entries.push(InstalledThemeEntry {
            slug: slug.to_string(),
            id,
            version,
            inventory,
        });
    }

    entries
}

/// Verifies and atomically installs or updates `item` from `tar_gz_bytes` into `<config_dir>/themes/`.
///
/// Blocking CPU + filesystem operation — invoke inside `spawn_blocking`.
///
/// # Errors
/// Returns [`StoreError`] on any checksum, archive structure, manifest, hex color, or I/O failure.
pub fn install_theme_tarball(
    item: &ThemeCatalogItem,
    tar_gz_bytes: &[u8],
) -> Result<InstallOutcome, StoreError> {
    let themes_dir = get_app_themes_dir();
    install_theme_tarball_in(&themes_dir, item, tar_gz_bytes, env!("CARGO_PKG_VERSION"))
}

/// Directory- and version-parameterized variant of [`install_theme_tarball`].
///
/// # Errors
/// Returns [`StoreError`] on any checksum, archive structure, manifest, hex color, or I/O failure.
#[allow(clippy::too_many_lines)]
pub fn install_theme_tarball_in(
    themes_dir: &Path,
    item: &ThemeCatalogItem,
    tar_gz_bytes: &[u8],
    app_version: &str,
) -> Result<InstallOutcome, StoreError> {
    validate_theme_store_slug(&item.slug)?;
    if tar_gz_bytes.len() > MAX_THEME_ARCHIVE_DOWNLOAD_BYTES {
        return Err(StoreError::PayloadTooLarge {
            url: format!("{}.tar.gz", item.slug),
            limit_bytes: MAX_THEME_ARCHIVE_DOWNLOAD_BYTES,
        });
    }
    if parse_uuid_v4(&item.id).is_none() {
        return Err(StoreError::InvalidPackage(format!(
            "Theme catalog id '{}' is not a valid UUIDv4",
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
            "Missing valid tar_gz_sha256 in theme catalog entry".to_string(),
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

    fs::create_dir_all(themes_dir).map_err(|e| StoreError::Io(e.to_string()))?;

    let existing_by_id = scan_installed_themes(themes_dir)
        .into_iter()
        .find(|e| e.id.as_deref() == Some(item.id.as_str()));
    let target_slug = existing_by_id
        .as_ref()
        .map_or_else(|| item.slug.clone(), |e| e.slug.clone());
    let target_dir = themes_dir.join(&target_slug);

    if let Ok(sym_meta) = fs::symlink_metadata(&target_dir)
        && sym_meta.file_type().is_symlink()
    {
        return Err(StoreError::InvalidPackage(format!(
            "Refusing to overwrite symlinked theme directory '{}'",
            target_dir.display()
        )));
    }

    let op_dir = themes_dir
        .join(STAGING_DIR_NAME)
        .join(uuid::Uuid::new_v4().to_string());
    let _staging_guard = StagingDirGuard(op_dir.clone());
    let staged_theme_dir = op_dir.join(&item.slug);
    fs::create_dir_all(&staged_theme_dir).map_err(|e| StoreError::Io(e.to_string()))?;

    extract_and_verify_tar_gz(
        &item.slug,
        &item.download,
        tar_gz_bytes,
        &staged_theme_dir,
        MAX_UNCOMPRESSED_THEME_BYTES,
        Some(ALLOWED_THEME_FILES),
    )?;
    verify_staged_theme_package(item, &staged_theme_dir)?;

    let receipt = StoreReceipt {
        source: "boxxy-store".to_string(),
        slug: item.slug.clone(),
        id: item.id.clone(),
        installed_version: item.version.clone(),
        installed_package_sha256: item.package_sha256.clone(),
        installed_file_sha256: item.download.file_sha256.clone(),
        installed_at: chrono::Utc::now().format("%Y-%m-%dT%H:%M:%SZ").to_string(),
    };
    write_store_receipt(&staged_theme_dir, &receipt)
        .map_err(|e| StoreError::Io(format!("Failed writing theme store receipt: {e}")))?;

    let is_update = target_dir.exists();
    if is_update {
        copy_preserved_user_overrides(
            &target_dir,
            &staged_theme_dir,
            THEME_OVERRIDE_FILES,
            MAX_THEME_CUSTOM_OVERRIDE_BYTES,
        )?;
        sync_dir_best_effort(&staged_theme_dir);
        atomic_replace_existing_dir(&staged_theme_dir, &target_dir, themes_dir)?;
    } else {
        sync_dir_best_effort(&staged_theme_dir);
        fs::rename(&staged_theme_dir, &target_dir).map_err(|e| {
            StoreError::Io(format!(
                "Failed moving staged theme to {}: {e}",
                target_dir.display()
            ))
        })?;
    }
    sync_dir_best_effort(themes_dir);
    invalidate_community_theme_cache();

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

fn verify_staged_theme_package(
    item: &ThemeCatalogItem,
    staged_theme_dir: &Path,
) -> Result<(), StoreError> {
    let diag = validate_theme_package_dir(staged_theme_dir);
    if let Some(err) = diag.error {
        return Err(StoreError::InvalidPackage(err));
    }
    if diag.schema_version < 2 {
        return Err(StoreError::InvalidPackage(
            "Store theme package is missing a valid schema_version = 2 manifest.toml".to_string(),
        ));
    }
    let Some(pkg_uuid) = diag.uuid else {
        return Err(StoreError::InvalidPackage(
            "Store theme THEME.toml is missing required UUIDv4 'id'".to_string(),
        ));
    };
    if !pkg_uuid.eq_ignore_ascii_case(&item.id) {
        return Err(StoreError::InvalidPackage(format!(
            "THEME.toml id '{pkg_uuid}' does not match catalog id '{}'",
            item.id
        )));
    }
    Ok(())
}

/// Removes an installed non-reserved Themes v2 package folder from `<config_dir>/themes/`.
///
/// # Errors
/// Returns [`StoreError`] if `slug` is reserved, unsafe, or removal fails.
pub fn remove_installed_theme(slug: &str) -> Result<(), StoreError> {
    let themes_dir = get_app_themes_dir();
    remove_installed_theme_in(&themes_dir, slug)
}

/// Directory-parameterized variant of [`remove_installed_theme`].
///
/// # Errors
/// Returns [`StoreError`] if `slug` is reserved, unsafe, or removal fails.
pub fn remove_installed_theme_in(themes_dir: &Path, slug: &str) -> Result<(), StoreError> {
    let trimmed = slug.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('.')
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains('\0')
    {
        return Err(StoreError::InvalidPackage(format!(
            "Invalid theme directory name '{trimmed}'"
        )));
    }
    if is_reserved_theme_slug(trimmed) {
        return Err(StoreError::ReservedTheme(trimmed.to_string()));
    }

    let target = themes_dir.join(trimmed);
    match fs::symlink_metadata(&target) {
        Ok(meta) if meta.file_type().is_symlink() => {
            fs::remove_file(&target).map_err(|e| StoreError::Io(e.to_string()))?;
        }
        Ok(meta) if meta.file_type().is_dir() => {
            fs::remove_dir_all(&target).map_err(|e| StoreError::Io(e.to_string()))?;
        }
        Ok(_) => {
            return Err(StoreError::InvalidPackage(format!(
                "{} is not a theme package directory",
                target.display()
            )));
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(StoreError::Io(e.to_string())),
    }

    sync_dir_best_effort(themes_dir);
    invalidate_community_theme_cache();
    Ok(())
}
