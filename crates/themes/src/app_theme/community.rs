use super::colors::{AppThemeDefinition, builtin_app_themes};
use super::manifest::{
    CUSTOM_THEME_OVERRIDES_FILE, RawThemeColorsToml, ThemeDirDiagnostic, is_reserved_theme_slug,
    load_theme_package_dir, validate_theme_package_dir,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Deserialize, Serialize)]
struct CommunityThemeToml {
    meta: Option<CommunityMetaToml>,
    colors: RawThemeColorsToml,
}

#[derive(Debug, Deserialize, Serialize, Default)]
struct CommunityMetaToml {
    name: Option<String>,
    author: Option<String>,
    description: Option<String>,
    mode: Option<String>,
    tags: Option<Vec<String>>,
}

const SEEDED_README: &str = r##"# Boxxy Community App Themes (v2)

Install curated themes directly from **Boxxy Store** (`Preferences → Themes → Browse Store…`), or drop your own **Themes v2** package folders into this directory!
Boxxy themes strictly define hex color tokens (`#RRGGBB`) so they never break layout, padding, or geometry.

## Package Structure (`<slug>/`)

```text
my-theme/
├── manifest.toml     # Package metadata, SemVer version, authors, tags & optional terminal palette pairing
├── THEME.toml        # Stable UUIDv4 id, display name, mode ("dark" | "light") & [colors]
└── custom.toml       # Optional local color/name overrides (preserved across Boxxy Store updates!)
```

Legacy v1 single-file `<slug>.toml` themes remain supported (`schema_version = 1`), though migrating to a v2 `<slug>/` folder enables Boxxy Store metadata, palette pairing, and non-destructive `custom.toml` overrides.

## Theme Color Roles

Every Boxxy theme defines a 3-color identity triad alongside surface and ink tokens:
- `accent` *(Required)*: Primary interaction — selected tabs, selected sidebar rows, checked switches, primary action buttons, and shadowed hover surfaces.
- `secondary` *(Required)*: Supporting identity — category tag pills, status pills, the Claw `Okay` button, and `@file` input tags.
- `highlight` *(Required)*: Attention & discovery — `FRESH UPDATE` badges, Vibe Mode badge, live active interval laps, search matches, and `:character` mention tags.

## Minimal `manifest.toml`

```toml
schema_version = 2

[package]
version = "1.0.0"
authors = ["your-handle"]
description = "Soft pastels in baby pink, sky blue, and lemon candy."
license = "MIT"
tags = ["pastel", "pink", "light"]

[pairing]
recommended_palette = "Catppuccin Latte" # optional built-in terminal ANSI palette hint
```

## Minimal `THEME.toml`

```toml
id = "a1b4c720-8e3f-4d19-9c2a-5f6e7d8c9b05" # fresh UUIDv4
name = "Cotton Candy"
mode = "light" # "light" or "dark"

[colors]
# Required (5 fields)
window_bg = "#fff5f8"
window_fg = "#1e1b24"
accent    = "#ff7eb6"
secondary = "#7cc6fe"
highlight = "#ffe066"

# Optional surfaces, foregrounds & ink (derived automatically via WCAG fallback chain if omitted)
sidebar_bg   = "#fce8ef"
card_bg      = "#ffffff"
popover_bg   = "#fce8ef"
accent_fg    = "#1e1b24"
secondary_fg = "#1e1b24"
highlight_fg = "#1e1b24"
ink_border   = "#1e1b24"
shadow       = "#1e1b24"
```
"##;

static README_SYNCED_DIR: std::sync::LazyLock<parking_lot::Mutex<Option<PathBuf>>> =
    std::sync::LazyLock::new(|| parking_lot::Mutex::new(None));

/// Returns the user's community themes directory (`<config_dir>/themes`).
#[must_use]
pub fn get_app_themes_dir() -> PathBuf {
    boxxy_sys_utils::get_config_dir().join("themes")
}

/// Ensures `<config_dir>/themes` exists and refreshes `README.md` once per config dir so
/// existing users always have up-to-date documentation.
pub fn ensure_app_themes_dir() -> PathBuf {
    let dir = get_app_themes_dir();
    let is_new = !dir.exists();
    let _ = fs::create_dir_all(&dir);

    if is_new {
        let _ = fs::write(dir.join("README.md"), SEEDED_README);
        *README_SYNCED_DIR.lock() = Some(dir.clone());
    } else {
        let needs_readme_sync = {
            let guard = README_SYNCED_DIR.lock();
            guard.as_ref() != Some(&dir)
        };
        if needs_readme_sync {
            let readme_path = dir.join("README.md");
            let current = fs::read_to_string(&readme_path).unwrap_or_default();
            if current != SEEDED_README {
                let _ = fs::write(&readme_path, SEEDED_README);
            }
            *README_SYNCED_DIR.lock() = Some(dir.clone());
        }
    }

    dir
}

type CommunityFileMeta = (OsString, Option<std::time::SystemTime>, u64);
type CommunityDirStamp = (PathBuf, Vec<CommunityFileMeta>);
type CachedCommunityThemes = Option<(CommunityDirStamp, Vec<AppThemeDefinition>)>;

static COMMUNITY_CACHE: std::sync::LazyLock<parking_lot::Mutex<CachedCommunityThemes>> =
    std::sync::LazyLock::new(|| parking_lot::Mutex::new(None));

/// Clears the cached community themes list so subsequent [`discover_community_themes`] or
/// [`resolve_app_theme`] calls re-read disk immediately (used after Boxxy Store install/update/remove).
pub fn invalidate_community_theme_cache() {
    *COMMUNITY_CACHE.lock() = None;
}

fn stat_file_meta(path: &Path) -> (Option<std::time::SystemTime>, u64) {
    fs::symlink_metadata(path).ok().map_or((None, 0), |m| {
        if m.file_type().is_file() {
            (m.modified().ok(), m.len())
        } else {
            (None, 0)
        }
    })
}

fn compute_dir_stamp(dir: &Path) -> CommunityDirStamp {
    let mut meta_list = Vec::new();
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.filter_map(Result::ok) {
            let name_os = entry.file_name();
            let name_lossy = name_os.to_string_lossy();
            if name_lossy.starts_with('.') {
                continue;
            }
            let path = entry.path();
            let Ok(sym_meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if sym_meta.file_type().is_dir() {
                for tracked in ["manifest.toml", "THEME.toml", CUSTOM_THEME_OVERRIDES_FILE] {
                    let sub_path = path.join(tracked);
                    let (mtime, len) = stat_file_meta(&sub_path);
                    let mut key = name_os.clone();
                    key.push("/");
                    key.push(tracked);
                    meta_list.push((key, mtime, len));
                }
            } else if sym_meta.file_type().is_file()
                && path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("toml"))
            {
                meta_list.push((name_os, sym_meta.modified().ok(), sym_meta.len()));
            }
        }
        meta_list.sort_by(|a, b| a.0.cmp(&b.0));
    }
    (dir.to_path_buf(), meta_list)
}

/// Discovers and parses all valid Themes v2 folders and legacy `.toml` community themes in `<config_dir>/themes`.
///
/// Uses an mtime/size metadata cache so repeated calls on unchanged directories do zero file reads.
#[must_use]
pub fn discover_community_themes() -> Vec<AppThemeDefinition> {
    let dir = ensure_app_themes_dir();
    let stamp = compute_dir_stamp(&dir);
    {
        let guard = COMMUNITY_CACHE.lock();
        if let Some((cached_stamp, cached_themes)) = guard.as_ref()
            && cached_stamp == &stamp
        {
            return cached_themes.clone();
        }
    }
    let parsed = discover_community_themes_in(&dir);
    *COMMUNITY_CACHE.lock() = Some((stamp, parsed.clone()));
    parsed
}

/// Pure directory scanner for Themes v2 `<slug>/` folders and legacy v1 `<slug>.toml` files.
///
/// If both `<slug>/` (v2) and `<slug>.toml` (v1) exist, the v2 package folder takes precedence.
#[must_use]
pub fn discover_community_themes_in(dir: &Path) -> Vec<AppThemeDefinition> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };

    let mut v2_dirs = Vec::new();
    let mut v1_files = Vec::new();

    for entry in entries.filter_map(Result::ok) {
        let name_os = entry.file_name();
        let Some(name_str) = name_os.to_str() else {
            continue;
        };
        if name_str.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let Ok(sym_meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if sym_meta.file_type().is_dir() {
            if path.join("manifest.toml").is_file() || path.join("THEME.toml").is_file() {
                v2_dirs.push((name_str.to_string(), path));
            }
        } else if sym_meta.file_type().is_file()
            && path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("toml"))
        {
            v1_files.push(path);
        }
    }

    v2_dirs.sort_by(|a, b| a.0.cmp(&b.0));
    v1_files.sort();

    let mut loaded_slugs = HashSet::new();
    let mut themes = Vec::new();

    // 1. Themes v2 package folders take precedence
    for (raw_dir_name, dir_path) in v2_dirs {
        let slug = raw_dir_name.trim().to_lowercase().replace(' ', "-");
        if slug.is_empty() || is_reserved_theme_slug(&slug) || loaded_slugs.contains(&slug) {
            continue;
        }
        if let Ok(theme) = load_theme_package_dir(&dir_path, &slug) {
            loaded_slugs.insert(slug);
            themes.push(theme);
        }
    }

    // 2. Legacy v1 flat `<slug>.toml` files (unless shadowed by a v2 folder)
    for path in v1_files {
        let Some(stem) = path.file_stem().and_then(|s| s.to_str()) else {
            continue;
        };
        let slug = stem.trim().to_lowercase().replace(' ', "-");
        if slug.is_empty() || is_reserved_theme_slug(&slug) || loaded_slugs.contains(&slug) {
            continue;
        }
        let Ok(content) = fs::read_to_string(&path) else {
            continue;
        };
        if let Some(theme) = parse_community_theme_toml(&slug, &content) {
            loaded_slugs.insert(slug);
            themes.push(theme);
        }
    }

    themes.sort_by(|a, b| a.id.cmp(&b.id));
    themes
}

/// Parses a single legacy v1 community `.toml` string into an `AppThemeDefinition`.
/// Returns `None` if required colors (`window_bg`, `window_fg`, `accent`, `secondary`, `highlight`)
/// are missing or invalid hex.
#[must_use]
pub fn parse_community_theme_toml(slug: &str, content: &str) -> Option<AppThemeDefinition> {
    let parsed: CommunityThemeToml = toml::from_str(content).ok()?;
    let meta = parsed.meta.unwrap_or_default();
    let (is_dark, colors) = parsed.colors.resolve_colors(meta.mode.as_deref()).ok()?;

    let name = meta
        .name
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| slug.replace('-', " "));
    let author = meta
        .author
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "community".to_string());
    let authors = vec![author.clone()];
    let description = meta
        .description
        .map_or_else(String::new, |s| s.trim().to_string());
    let tags = meta
        .tags
        .unwrap_or_default()
        .into_iter()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .take(6)
        .collect();

    Some(AppThemeDefinition {
        id: slug.to_string(),
        uuid: None,
        name,
        author,
        authors,
        description,
        is_dark,
        is_builtin: false,
        is_v2_package: false,
        schema_version: 1,
        version: None,
        license: None,
        homepage: None,
        recommended_palette: None,
        tags,
        colors,
    })
}

/// Inspects every Themes v2 folder and legacy v1 `.toml` file in `themes_dir` for `boxxy-terminal +doctor`.
///
/// Validates syntax, schemas, hex tokens, duplicate UUIDs, reserved slug collisions, and emits
/// actionable warnings for legacy v1 `.toml` themes and shadowed v1 files.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn diagnose_themes_dir(themes_dir: &Path) -> Vec<ThemeDirDiagnostic> {
    let Ok(entries) = fs::read_dir(themes_dir) else {
        return Vec::new();
    };

    let mut v2_dirs = Vec::new();
    let mut v1_files = Vec::new();

    for entry in entries.filter_map(Result::ok) {
        let name_os = entry.file_name();
        let name_lossy = name_os.to_string_lossy();
        if name_lossy.starts_with('.') || name_lossy.eq_ignore_ascii_case("README.md") {
            continue;
        }
        let path = entry.path();
        let Ok(sym_meta) = fs::symlink_metadata(&path) else {
            continue;
        };
        if sym_meta.file_type().is_symlink() || sym_meta.file_type().is_dir() {
            v2_dirs.push(path);
        } else if sym_meta.file_type().is_file()
            && path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("toml"))
        {
            v1_files.push(path);
        }
    }

    v2_dirs.sort();
    v1_files.sort();

    let mut diagnostics = Vec::new();
    let mut valid_v2_slugs = HashSet::new();
    let mut seen_uuids: HashMap<String, String> = HashMap::new();

    for dir_path in v2_dirs {
        let mut diag = validate_theme_package_dir(&dir_path);
        if diag.error.is_none() {
            if let Some(ref uuid_str) = diag.uuid {
                if let Some(prev_slug) = seen_uuids.get(uuid_str) {
                    diag.error = Some(format!(
                        "{}/THEME.toml: duplicate id '{uuid_str}' (already used by '{prev_slug}')",
                        diag.slug
                    ));
                } else {
                    seen_uuids.insert(uuid_str.clone(), diag.slug.clone());
                    valid_v2_slugs.insert(diag.slug.clone());
                }
            } else {
                valid_v2_slugs.insert(diag.slug.clone());
            }
        }
        diagnostics.push(diag);
    }

    for file_path in v1_files {
        let raw_stem = file_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("unknown");
        let slug = raw_stem.trim().to_lowercase().replace(' ', "-");
        let file_name = file_path
            .file_name()
            .map_or_else(|| format!("{slug}.toml"), |n| n.to_string_lossy().into_owned());

        if is_reserved_theme_slug(&slug) {
            diagnostics.push(ThemeDirDiagnostic {
                slug,
                uuid: None,
                schema_version: 1,
                is_legacy_v1: true,
                warnings: Vec::new(),
                error: Some(format!(
                    "{}: slug is reserved by a built-in Boxxy Terminal theme",
                    file_path.display()
                )),
            });
            continue;
        }

        let content = match fs::read_to_string(&file_path) {
            Ok(c) => c,
            Err(e) => {
                diagnostics.push(ThemeDirDiagnostic {
                    slug,
                    uuid: None,
                    schema_version: 1,
                    is_legacy_v1: true,
                    warnings: Vec::new(),
                    error: Some(format!("{}: read error ({e})", file_path.display())),
                });
                continue;
            }
        };

        if let Err(toml_err) = toml::from_str::<toml::Value>(&content) {
            diagnostics.push(ThemeDirDiagnostic {
                slug,
                uuid: None,
                schema_version: 1,
                is_legacy_v1: true,
                warnings: Vec::new(),
                error: Some(format!("{}: TOML syntax error ({toml_err})", file_path.display())),
            });
            continue;
        }

        if parse_community_theme_toml(&slug, &content).is_none() {
            diagnostics.push(ThemeDirDiagnostic {
                slug,
                uuid: None,
                schema_version: 1,
                is_legacy_v1: true,
                warnings: Vec::new(),
                error: Some(format!(
                    "{}: missing required hex color fields or invalid #RRGGBB values",
                    file_path.display()
                )),
            });
            continue;
        }

        let warning = if valid_v2_slugs.contains(&slug) {
            format!(
                "{file_name}: legacy v1 theme is shadowed by Themes v2 folder '{slug}/' and ignored (remove '{file_name}' to clean up)"
            )
        } else {
            format!(
                "{file_name}: legacy v1 single-file theme (still supported; migrate to '{slug}/manifest.toml' + '{slug}/THEME.toml' or install from Boxxy Store for auto-updates)"
            )
        };

        diagnostics.push(ThemeDirDiagnostic {
            slug,
            uuid: None,
            schema_version: 1,
            is_legacy_v1: true,
            warnings: vec![warning],
            error: None,
        });
    }

    diagnostics.sort_by(|a, b| a.slug.cmp(&b.slug).then_with(|| a.is_legacy_v1.cmp(&b.is_legacy_v1)));
    diagnostics
}

/// Resolves a theme by ID across built-in themes and community themes, falling back to `boxxy-dark`.
#[must_use]
pub fn resolve_app_theme(theme_id: &str) -> AppThemeDefinition {
    let target = theme_id.trim();
    let builtins = builtin_app_themes();
    if let Some(found) = builtins
        .iter()
        .find(|t| t.id.eq_ignore_ascii_case(target) || t.name.eq_ignore_ascii_case(target))
    {
        return found.clone();
    }

    let community = discover_community_themes();
    if let Some(found) = community
        .into_iter()
        .find(|t| t.id.eq_ignore_ascii_case(target) || t.name.eq_ignore_ascii_case(target))
    {
        return found;
    }

    builtins
        .into_iter()
        .next()
        .expect("builtin_app_themes is non-empty")
}

/// Removes a community theme (Themes v2 package directory or legacy v1 `.toml` file) from
/// `<config_dir>/themes/` and invalidates the in-memory community theme cache.
///
/// # Errors
/// Returns an error if `slug` is reserved, unsafe, or removing the entry fails.
pub fn remove_community_theme(slug: &str) -> Result<(), String> {
    let themes_dir = get_app_themes_dir();
    remove_community_theme_in(&themes_dir, slug)
}

/// Directory-parameterized variant of [`remove_community_theme`].
///
/// Unlinks symlinks directly (`fs::remove_file`) rather than calling `fs::remove_dir_all`
/// so symlinked theme folders neither fail with `ENOTDIR` nor delete external targets.
///
/// # Errors
/// Returns an error if `slug` is reserved, unsafe, or removing the entry fails.
pub fn remove_community_theme_in(themes_dir: &Path, slug: &str) -> Result<(), String> {
    let trimmed = slug.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('.')
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains('\0')
    {
        return Err(format!("Invalid theme slug '{trimmed}'"));
    }
    let normalized = trimmed.to_lowercase().replace(' ', "-");
    if is_reserved_theme_slug(&normalized) {
        return Err(format!("Built-in theme '{normalized}' cannot be removed"));
    }

    let entries = match fs::read_dir(themes_dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            invalidate_community_theme_cache();
            return Ok(());
        }
        Err(e) => return Err(format!("Failed to read themes directory: {e}")),
    };

    for entry in entries.filter_map(Result::ok) {
        let name_os = entry.file_name();
        let Some(name_str) = name_os.to_str() else {
            continue;
        };
        if name_str.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let Ok(sym_meta) = fs::symlink_metadata(&path) else {
            continue;
        };

        let dir_match = (sym_meta.file_type().is_dir() || sym_meta.file_type().is_symlink())
            && name_str.trim().to_lowercase().replace(' ', "-") == normalized;
        let toml_match = (sym_meta.file_type().is_file() || sym_meta.file_type().is_symlink())
            && path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("toml"))
            && path
                .file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|stem| stem.trim().to_lowercase().replace(' ', "-") == normalized);

        if dir_match {
            if sym_meta.file_type().is_symlink() {
                fs::remove_file(&path)
                    .map_err(|e| format!("Failed to remove symlink {}: {e}", path.display()))?;
            } else {
                fs::remove_dir_all(&path)
                    .map_err(|e| format!("Failed to remove {}: {e}", path.display()))?;
            }
        } else if toml_match {
            fs::remove_file(&path)
                .map_err(|e| format!("Failed to remove {}: {e}", path.display()))?;
        }
    }

    if let Ok(dir) = fs::File::open(themes_dir) {
        let _ = dir.sync_all();
    }
    invalidate_community_theme_cache();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn remove_community_theme_handles_v2_dirs_legacy_toml_reserved_and_symlinks() {
        let tmp = tempfile::tempdir().unwrap();
        let themes_dir = tmp.path().join("themes");
        fs::create_dir_all(&themes_dir).unwrap();

        // Reject unsafe and reserved slugs
        assert!(remove_community_theme_in(&themes_dir, "").is_err());
        assert!(remove_community_theme_in(&themes_dir, ".hidden").is_err());
        assert!(remove_community_theme_in(&themes_dir, "../escape").is_err());
        assert!(remove_community_theme_in(&themes_dir, "boxxy-dark").is_err());
        assert!(remove_community_theme_in(&themes_dir, "boxxy-light").is_err());

        // Missing slug is a no-op
        remove_community_theme_in(&themes_dir, "nonexistent-theme").unwrap();

        // V2 theme directory
        let v2_dir = themes_dir.join("synth-dusk");
        fs::create_dir_all(&v2_dir).unwrap();
        fs::write(v2_dir.join("THEME.toml"), "[colors]\n").unwrap();
        remove_community_theme_in(&themes_dir, "synth-dusk").unwrap();
        assert!(!v2_dir.exists());

        // Legacy v1 flat .toml file
        let v1_file = themes_dir.join("pastel-mint.toml");
        fs::write(&v1_file, "[colors]\n").unwrap();
        remove_community_theme_in(&themes_dir, "pastel-mint").unwrap();
        assert!(!v1_file.exists());

        // Symlinked theme directory is unlinked without deleting target contents
        #[cfg(unix)]
        {
            let external_dir = tmp.path().join("external-theme");
            fs::create_dir_all(&external_dir).unwrap();
            fs::write(external_dir.join("THEME.toml"), "[colors]\n").unwrap();
            let linked = themes_dir.join("linked-theme");
            std::os::unix::fs::symlink(&external_dir, &linked).unwrap();

            remove_community_theme_in(&themes_dir, "linked-theme").unwrap();
            assert!(!linked.exists());
            assert!(external_dir.join("THEME.toml").is_file());
        }
    }
}
