//! Filesystem package validation (`validate_theme_package_dir`) and `boxxy-terminal +doctor`
//! directory diagnostics (`diagnose_themes_dir`).

use super::community::parse_community_theme_toml;
use super::oklch::is_hex_dark;
use super::schema::{
    CUSTOM_THEME_OVERRIDES_FILE, MAX_THEME_DESCRIPTION_CHARS, MAX_THEME_SLUG_LEN, MAX_THEME_TAGS,
    THEME_SCHEMA_VERSION_V2, ThemeCustomOverrides, ThemeDocToml, ThemeManifest,
    is_reserved_theme_slug, is_valid_semver, is_valid_theme_slug, parse_uuid_v4,
    validate_theme_relative_path,
};
use super::style::ThemeStyle;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

/// Diagnostic result for a single community theme entry (`<slug>/` v2 folder or `<slug>.toml` v1 file).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThemeDirDiagnostic {
    pub slug: String,
    pub uuid: Option<String>,
    pub schema_version: u32,
    pub is_legacy_v1: bool,
    pub warnings: Vec<String>,
    pub error: Option<String>,
}

/// Strictly validates a Themes v2 package directory for `boxxy-terminal +doctor` and `boxxy-store`.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn validate_theme_package_dir(dir: &Path) -> ThemeDirDiagnostic {
    let slug = dir.file_name().map_or_else(
        || dir.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    let mut warnings = Vec::new();

    let fail = |schema_version: u32,
                uuid: Option<String>,
                warnings: Vec<String>,
                msg: String|
     -> ThemeDirDiagnostic {
        ThemeDirDiagnostic {
            slug: slug.clone(),
            uuid,
            schema_version,
            is_legacy_v1: false,
            warnings,
            error: Some(msg),
        }
    };

    if let Ok(meta) = fs::symlink_metadata(dir) {
        if meta.file_type().is_symlink() {
            return fail(
                0,
                None,
                warnings,
                format!("{}: symlinks are not allowed", dir.display()),
            );
        }
    } else {
        return fail(
            0,
            None,
            warnings,
            format!("{}: directory does not exist", dir.display()),
        );
    }

    if is_reserved_theme_slug(&slug) {
        return fail(
            0,
            None,
            warnings,
            format!("{slug}: slug is reserved by a built-in Boxxy Terminal theme"),
        );
    }
    if !is_valid_theme_slug(&slug) {
        return fail(
            0,
            None,
            warnings,
            format!(
                "{slug}: invalid theme directory slug (must be lowercase kebab-case, max {MAX_THEME_SLUG_LEN} chars)"
            ),
        );
    }

    let manifest_path = dir.join("manifest.toml");
    let theme_path = dir.join("THEME.toml");
    if !manifest_path.is_file() {
        return fail(
            0,
            None,
            warnings,
            format!("{slug}: missing required manifest.toml"),
        );
    }
    if !theme_path.is_file() {
        return fail(
            0,
            None,
            warnings,
            format!("{slug}: missing required THEME.toml"),
        );
    }

    let raw_manifest = match fs::read_to_string(&manifest_path) {
        Ok(s) => s,
        Err(e) => {
            return fail(
                0,
                None,
                warnings,
                format!("{}: read error ({e})", manifest_path.display()),
            );
        }
    };
    let manifest: ThemeManifest = match toml::from_str(&raw_manifest) {
        Ok(m) => m,
        Err(e) => {
            return fail(
                0,
                None,
                warnings,
                format!("{}: {e}", manifest_path.display()),
            );
        }
    };

    let schema_version = manifest.schema_version;
    if schema_version < THEME_SCHEMA_VERSION_V2 {
        return fail(
            schema_version,
            None,
            warnings,
            format!(
                "{}: schema_version must be >= {THEME_SCHEMA_VERSION_V2} (got {schema_version})",
                manifest_path.display()
            ),
        );
    }
    if schema_version > THEME_SCHEMA_VERSION_V2 {
        warnings.push(format!(
            "{slug}: manifest.toml uses newer schema_version = {schema_version} (running v{THEME_SCHEMA_VERSION_V2}); unknown fields will be ignored"
        ));
    }

    if !is_valid_semver(&manifest.package.version) {
        return fail(
            schema_version,
            None,
            warnings,
            format!(
                "{}: [package].version '{}' must be valid SemVer (e.g. '1.0.0')",
                manifest_path.display(),
                manifest.package.version
            ),
        );
    }

    if manifest.package.authors.iter().all(|a| a.trim().is_empty()) {
        warnings.push(format!(
            "{slug}: [package].authors in manifest.toml is empty"
        ));
    }
    let desc_trimmed = manifest.package.description.trim();
    if desc_trimmed.is_empty() {
        warnings.push(format!(
            "{slug}: [package].description in manifest.toml is empty"
        ));
    } else if desc_trimmed.chars().count() > MAX_THEME_DESCRIPTION_CHARS {
        warnings.push(format!(
            "{slug}: [package].description exceeds {MAX_THEME_DESCRIPTION_CHARS} characters"
        ));
    }
    if manifest.package.license.trim().is_empty() {
        warnings.push(format!(
            "{slug}: [package].license in manifest.toml is empty"
        ));
    }
    if manifest.package.tags.len() > MAX_THEME_TAGS {
        warnings.push(format!(
            "{slug}: [package].tags has more than {MAX_THEME_TAGS} tags (extra tags are truncated)"
        ));
    } else if manifest
        .package
        .tags
        .iter()
        .any(|t| !is_valid_theme_slug(t.trim()))
    {
        warnings.push(format!(
            "{slug}: [package].tags should use lowercase kebab-case strings"
        ));
    }

    if let Some(ref hp) = manifest.package.homepage
        && !hp.trim().starts_with("https://")
    {
        return fail(
            schema_version,
            None,
            warnings,
            format!(
                "{}: [package].homepage must start with 'https://'",
                manifest_path.display()
            ),
        );
    }

    if let Some(ref min_ver) = manifest.package.min_boxxy_version
        && !is_valid_semver(min_ver)
    {
        return fail(
            schema_version,
            None,
            warnings,
            format!(
                "{}: [package].min_boxxy_version '{min_ver}' must be valid SemVer",
                manifest_path.display()
            ),
        );
    }

    if let Some(ref assets_map) = manifest.assets {
        for (asset_key, rel_path) in assets_map {
            if let Err(err) = validate_theme_relative_path(rel_path) {
                return fail(
                    schema_version,
                    None,
                    warnings,
                    format!("{}: [assets].{asset_key}: {err}", manifest_path.display()),
                );
            }
        }
    }

    if let Some(rec) = manifest
        .pairing
        .as_ref()
        .and_then(|p| p.recommended_palette.as_deref())
    {
        let trimmed = rec.trim();
        if trimmed.is_empty() {
            warnings.push(format!(
                "{slug}: [pairing].recommended_palette in manifest.toml is empty"
            ));
        } else if crate::load_palette(trimmed).is_none() {
            warnings.push(format!(
                "{slug}: [pairing].recommended_palette '{trimmed}' does not match any built-in terminal palette"
            ));
        }
    }

    if let Some(partner) = manifest
        .pairing
        .as_ref()
        .and_then(|p| p.partner_theme.as_deref())
        .map(str::trim)
        && (!is_valid_theme_slug(partner) || is_reserved_theme_slug(partner) || partner == slug)
    {
        warnings.push(format!(
            "{slug}: [pairing].partner_theme '{partner}' must be the slug of another theme"
        ));
    }

    let raw_theme = match fs::read_to_string(&theme_path) {
        Ok(s) => s,
        Err(e) => {
            return fail(
                schema_version,
                None,
                warnings,
                format!("{}: read error ({e})", theme_path.display()),
            );
        }
    };
    let theme_doc: ThemeDocToml = match toml::from_str(&raw_theme) {
        Ok(d) => d,
        Err(e) => {
            return fail(
                schema_version,
                None,
                warnings,
                format!("{}: {e}", theme_path.display()),
            );
        }
    };

    let uuid = if let Some(raw_id) = theme_doc.id.as_deref() {
        let Some(valid_uuid) = parse_uuid_v4(raw_id) else {
            return fail(
                schema_version,
                None,
                warnings,
                format!(
                    "{}: id '{raw_id}' must be a valid UUIDv4",
                    theme_path.display()
                ),
            );
        };
        Some(valid_uuid)
    } else {
        warnings.push(format!(
            "{slug}: THEME.toml omits 'id' (a stable UUIDv4 is required for Boxxy Store submissions)"
        ));
        None
    };

    if theme_doc
        .name
        .as_deref()
        .map(str::trim)
        .is_none_or(str::is_empty)
    {
        return fail(
            schema_version,
            uuid,
            warnings,
            format!("{}: missing non-empty 'name'", theme_path.display()),
        );
    }

    let Some(mode_raw) = theme_doc.mode.as_deref().map(str::trim) else {
        return fail(
            schema_version,
            uuid,
            warnings,
            format!(
                "{}: missing required 'mode' ('light' or 'dark')",
                theme_path.display()
            ),
        );
    };
    if mode_raw != "light" && mode_raw != "dark" {
        return fail(
            schema_version,
            uuid,
            warnings,
            format!(
                "{}: mode must be 'light' or 'dark' (got '{mode_raw}')",
                theme_path.display()
            ),
        );
    }

    let style_warning = |file: &str, style: Option<&str>| {
        let unknown = style.filter(|s| ThemeStyle::from_name(s).is_none())?;
        Some(format!(
            "{slug}: unknown style '{unknown}' in {file} ('tactile', 'soft' or 'glass'); it is ignored"
        ))
    };
    warnings.extend(style_warning("THEME.toml", theme_doc.style.as_deref()));

    if let Err(hex_err) = theme_doc
        .colors
        .validate_provided_hex(&theme_path.display().to_string())
    {
        return fail(schema_version, uuid, warnings, hex_err);
    }

    for unknown in theme_doc.colors.unknown_keys.keys() {
        warnings.push(format!(
            "{slug}: unknown [colors] key '{unknown}' in THEME.toml"
        ));
    }

    if let Some(status) = &theme_doc.status {
        if let Err(err) = status.validate_provided_hex(&theme_path.display().to_string()) {
            return fail(schema_version, uuid, warnings, err);
        }
        for unknown in status.unknown_keys.keys() {
            warnings.push(format!(
                "{slug}: unknown [status] key '{unknown}' in THEME.toml"
            ));
        }
    }

    let (is_dark, resolved_colors) = match theme_doc.colors.resolve_colors(Some(mode_raw)) {
        Ok(pair) => pair,
        Err(err) => {
            return fail(
                schema_version,
                uuid,
                warnings,
                format!("{}: {err}", theme_path.display()),
            );
        }
    };

    let detected_dark = is_hex_dark(&resolved_colors.window_bg);
    if detected_dark != is_dark {
        warnings.push(format!(
            "{slug}: THEME.toml mode is '{mode_raw}' but window_bg ({}) luminance suggests '{}'",
            resolved_colors.window_bg,
            if detected_dark { "dark" } else { "light" }
        ));
    }

    let custom_path = dir.join(CUSTOM_THEME_OVERRIDES_FILE);
    if custom_path.exists() {
        let Ok(sym_meta) = fs::symlink_metadata(&custom_path) else {
            return fail(
                schema_version,
                uuid,
                warnings,
                format!("{}: cannot stat custom.toml", custom_path.display()),
            );
        };
        if !sym_meta.file_type().is_file() {
            return fail(
                schema_version,
                uuid,
                warnings,
                format!(
                    "{}: custom.toml must be a regular file",
                    custom_path.display()
                ),
            );
        }
        let raw_custom = match fs::read_to_string(&custom_path) {
            Ok(s) => s,
            Err(e) => {
                return fail(
                    schema_version,
                    uuid,
                    warnings,
                    format!("{}: read error ({e})", custom_path.display()),
                );
            }
        };
        let custom: ThemeCustomOverrides = match toml::from_str(&raw_custom) {
            Ok(c) => c,
            Err(e) => {
                return fail(
                    schema_version,
                    uuid,
                    warnings,
                    format!("{}: {e}", custom_path.display()),
                );
            }
        };
        if let Some(ref mode_ov) = custom.mode {
            let m = mode_ov.trim();
            if m != "light" && m != "dark" {
                return fail(
                    schema_version,
                    uuid,
                    warnings,
                    format!(
                        "{}: custom.toml mode must be 'light' or 'dark' (got '{m}')",
                        custom_path.display()
                    ),
                );
            }
        }
        warnings.extend(style_warning("custom.toml", custom.style.as_deref()));
        if let Some(ref status) = custom.status {
            if let Err(err) = status.validate_provided_hex(&custom_path.display().to_string()) {
                return fail(schema_version, uuid, warnings, err);
            }
            for unknown in status.unknown_keys.keys() {
                warnings.push(format!(
                    "{slug}: unknown [status] key '{unknown}' in custom.toml"
                ));
            }
        }
        if let Some(ref colors_ov) = custom.colors {
            if let Err(hex_err) =
                colors_ov.validate_provided_hex(&custom_path.display().to_string())
            {
                return fail(schema_version, uuid, warnings, hex_err);
            }
            for unknown in colors_ov.unknown_keys.keys() {
                warnings.push(format!(
                    "{slug}: unknown [colors] key '{unknown}' in custom.toml"
                ));
            }
        }
    }

    // Check directory entries for symlinks or unexpected subdirectories
    if let Ok(entries) = fs::read_dir(dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if let Ok(meta) = fs::symlink_metadata(&p) {
                let name = entry.file_name().to_string_lossy().into_owned();
                if meta.file_type().is_symlink() {
                    return fail(
                        schema_version,
                        uuid,
                        warnings,
                        format!("{slug}/{name}: symlinks are not allowed in theme packages"),
                    );
                }
                if meta.file_type().is_dir() && !name.starts_with('.') {
                    warnings.push(format!(
                        "{slug}/{name}/: unexpected subdirectory inside theme package"
                    ));
                }
            }
        }
    }

    ThemeDirDiagnostic {
        slug,
        uuid,
        schema_version,
        is_legacy_v1: false,
        warnings,
        error: None,
    }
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
        let file_name = file_path.file_name().map_or_else(
            || format!("{slug}.toml"),
            |n| n.to_string_lossy().into_owned(),
        );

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
                error: Some(format!(
                    "{}: TOML syntax error ({toml_err})",
                    file_path.display()
                )),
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

    diagnostics.sort_by(|a, b| {
        a.slug
            .cmp(&b.slug)
            .then_with(|| a.is_legacy_v1.cmp(&b.is_legacy_v1))
    });
    diagnostics
}
