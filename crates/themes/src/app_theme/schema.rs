//! Themes v2 package schemas (`manifest.toml`, `THEME.toml`, `custom.toml`), SemVer/slug/UUIDv4
//! validators, pre-derivation override merging, 5→18 WCAG/OKLCH token derivation, and package loading.

use super::colors::{AppThemeColors, AppThemeDefinition, ThemeStatusColors};
use super::oklch::{contrast_fg_for_hex, is_hex_dark, sanitize_hex_color};
use super::style::ThemeStyle;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path};

/// Current Themes v2 manifest schema version.
pub const THEME_SCHEMA_VERSION_V2: u32 = 2;

/// Slugs reserved by Boxxy's built-in official themes (`Boxxy Dark` and `Boxxy Light`).
pub const RESERVED_THEME_SLUGS: &[&str] = &["boxxy-dark", "boxxy-light"];

/// User-local override filename preserved across Boxxy Store updates and ignored by `package_sha256`.
pub const CUSTOM_THEME_OVERRIDES_FILE: &str = "custom.toml";

pub(super) const MAX_THEME_SLUG_LEN: usize = 48;
pub(super) const MAX_THEME_TAGS: usize = 6;
pub(super) const MAX_THEME_DESCRIPTION_CHARS: usize = 160;

/// Returns `true` if `slug` matches one of Boxxy's built-in official theme slugs.
#[must_use]
pub fn is_reserved_theme_slug(slug: &str) -> bool {
    let trimmed = slug.trim();
    RESERVED_THEME_SLUGS
        .iter()
        .any(|reserved| trimmed.eq_ignore_ascii_case(reserved))
}

/// Returns `true` if `slug` is a valid lowercase kebab-case package slug (`<= 48` chars).
#[must_use]
pub fn is_valid_theme_slug(slug: &str) -> bool {
    !slug.is_empty()
        && slug.len() <= MAX_THEME_SLUG_LEN
        && slug.split('-').all(|seg| {
            !seg.is_empty()
                && seg
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
}

/// Validates a `SemVer` 2.0 version string (`major.minor.patch` with optional `-pre` / `+build`).
#[must_use]
pub fn is_valid_semver(raw: &str) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    let (without_build, build_opt) = match trimmed.split_once('+') {
        Some((lhs, rhs)) => (lhs, Some(rhs)),
        None => (trimmed, None),
    };
    if let Some(build) = build_opt
        && !is_dot_separated_ident(build)
    {
        return false;
    }
    let (core, pre_opt) = match without_build.split_once('-') {
        Some((lhs, rhs)) => (lhs, Some(rhs)),
        None => (without_build, None),
    };
    if let Some(pre) = pre_opt
        && !is_dot_separated_ident(pre)
    {
        return false;
    }
    let mut parts = core.split('.');
    is_semver_num(parts.next())
        && is_semver_num(parts.next())
        && is_semver_num(parts.next())
        && parts.next().is_none()
}

fn is_semver_num(part: Option<&str>) -> bool {
    let Some(s) = part else {
        return false;
    };
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    if s.len() > 1 && s.starts_with('0') {
        return false;
    }
    s.parse::<u32>().is_ok()
}

fn is_dot_separated_ident(s: &str) -> bool {
    !s.is_empty()
        && s.split('.').all(|seg| {
            !seg.is_empty() && seg.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        })
}

/// Validates that any future relative asset path stays strictly inside the theme package directory.
///
/// # Errors
/// Returns a descriptive error if `raw` is empty, absolute, or contains traversal/invalid characters.
pub fn validate_theme_relative_path(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err("asset path cannot be empty".to_string());
    }
    if trimmed.contains('\0') || trimmed.contains('\\') {
        return Err(format!(
            "asset path '{trimmed}' contains invalid characters"
        ));
    }
    let path = Path::new(trimmed);
    if path.is_absolute() {
        return Err(format!(
            "asset path '{trimmed}' must be relative to the theme directory"
        ));
    }
    for comp in path.components() {
        if !matches!(comp, Component::Normal(_)) {
            return Err(format!(
                "asset path '{trimmed}' cannot contain '.' or '..' traversal components"
            ));
        }
    }
    Ok(trimmed.to_string())
}

/// Themes v2 `manifest.toml` distribution metadata.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemeManifest {
    pub schema_version: u32,
    #[serde(default)]
    pub package: ThemePackageMeta,
    #[serde(default)]
    pub pairing: Option<ThemePairingMeta>,
    /// Reserved for forward-compatible v3+ relative asset declarations (guarded against traversal).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub assets: Option<BTreeMap<String, String>>,
}

/// `[package]` metadata table inside `manifest.toml`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemePackageMeta {
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub authors: Vec<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub license: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub homepage: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min_boxxy_version: Option<String>,
}

/// Optional `[pairing]` table inside `manifest.toml`: what goes well with the theme.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ThemePairingMeta {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended_palette: Option<String>,
    /// Slug of the same theme in the other mode, used by Follow System.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub partner_theme: Option<String>,
}

/// Themes v2 `THEME.toml` document.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ThemeDocToml {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    /// `"tactile"` (default), `"soft"` or `"glass"`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    pub colors: RawThemeColorsToml,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<RawThemeStatusToml>,
}

/// User-local `<slug>/custom.toml` overrides (preserved across Boxxy Store updates).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ThemeCustomOverrides {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub style: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub colors: Option<RawThemeColorsToml>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<RawThemeStatusToml>,
}

/// Optional `[status]` table of `THEME.toml` and `custom.toml`. Boxxy's own colors stand in for
/// missing ones.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RawThemeStatusToml {
    pub danger: Option<String>,
    pub warning: Option<String>,
    pub success: Option<String>,
    #[serde(flatten, default, skip_serializing)]
    pub unknown_keys: BTreeMap<String, toml::Value>,
}

impl RawThemeStatusToml {
    fn apply_overrides(&mut self, ov: &Self) {
        for (own, new) in [
            (&mut self.danger, &ov.danger),
            (&mut self.warning, &ov.warning),
            (&mut self.success, &ov.success),
        ] {
            if new.is_some() {
                own.clone_from(new);
            }
        }
    }

    /// Checks that every given color is a valid hex color.
    ///
    /// # Errors
    /// Returns an error naming the offending `[status].<key>`.
    pub fn validate_provided_hex(&self, file_label: &str) -> Result<(), String> {
        for (key, value) in [
            ("danger", &self.danger),
            ("warning", &self.warning),
            ("success", &self.success),
        ] {
            if let Some(raw) = value
                && sanitize_hex_color(raw).is_none()
            {
                return Err(format!(
                    "{file_label}: [status].{key} must be a valid #RRGGBB hex color (got '{raw}')"
                ));
            }
        }
        Ok(())
    }

    fn resolve(&self) -> ThemeStatusColors {
        let color = |raw: &Option<String>| raw.as_deref().and_then(sanitize_hex_color);
        ThemeStatusColors {
            danger: color(&self.danger),
            warning: color(&self.warning),
            success: color(&self.success),
        }
    }
}

/// Raw `[colors]` token table shared across `THEME.toml`, `custom.toml`, and legacy v1 `.toml`.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RawThemeColorsToml {
    pub window_bg: Option<String>,
    pub window_fg: Option<String>,
    pub sidebar_bg: Option<String>,
    pub sidebar_fg: Option<String>,
    pub card_bg: Option<String>,
    pub card_fg: Option<String>,
    pub headerbar_bg: Option<String>,
    pub headerbar_fg: Option<String>,
    pub popover_bg: Option<String>,
    pub popover_fg: Option<String>,
    pub accent: Option<String>,
    pub accent_fg: Option<String>,
    pub secondary: Option<String>,
    pub secondary_fg: Option<String>,
    pub highlight: Option<String>,
    pub highlight_fg: Option<String>,
    pub ink_border: Option<String>,
    pub shadow: Option<String>,
    #[serde(flatten, default, skip_serializing)]
    pub unknown_keys: BTreeMap<String, toml::Value>,
}

impl RawThemeColorsToml {
    /// Overlays non-`None` color overrides from `ov` onto `self` *before* fallback derivation.
    pub fn apply_overrides(&mut self, ov: &Self) {
        macro_rules! merge_field {
            ($field:ident) => {
                if let Some(ref val) = ov.$field {
                    self.$field = Some(val.clone());
                }
            };
        }
        merge_field!(window_bg);
        merge_field!(window_fg);
        merge_field!(sidebar_bg);
        merge_field!(sidebar_fg);
        merge_field!(card_bg);
        merge_field!(card_fg);
        merge_field!(headerbar_bg);
        merge_field!(headerbar_fg);
        merge_field!(popover_bg);
        merge_field!(popover_fg);
        merge_field!(accent);
        merge_field!(accent_fg);
        merge_field!(secondary);
        merge_field!(secondary_fg);
        merge_field!(highlight);
        merge_field!(highlight_fg);
        merge_field!(ink_border);
        merge_field!(shadow);
    }

    /// Returns every `(key_name, raw_value)` pair explicitly provided in this table.
    fn provided_entries(&self) -> [(&'static str, Option<&str>); 18] {
        [
            ("window_bg", self.window_bg.as_deref()),
            ("window_fg", self.window_fg.as_deref()),
            ("sidebar_bg", self.sidebar_bg.as_deref()),
            ("sidebar_fg", self.sidebar_fg.as_deref()),
            ("card_bg", self.card_bg.as_deref()),
            ("card_fg", self.card_fg.as_deref()),
            ("headerbar_bg", self.headerbar_bg.as_deref()),
            ("headerbar_fg", self.headerbar_fg.as_deref()),
            ("popover_bg", self.popover_bg.as_deref()),
            ("popover_fg", self.popover_fg.as_deref()),
            ("accent", self.accent.as_deref()),
            ("accent_fg", self.accent_fg.as_deref()),
            ("secondary", self.secondary.as_deref()),
            ("secondary_fg", self.secondary_fg.as_deref()),
            ("highlight", self.highlight.as_deref()),
            ("highlight_fg", self.highlight_fg.as_deref()),
            ("ink_border", self.ink_border.as_deref()),
            ("shadow", self.shadow.as_deref()),
        ]
    }

    /// Strictly checks that every explicitly provided color field parses via [`sanitize_hex_color`].
    ///
    /// # Errors
    /// Returns a descriptive error naming the offending `[colors].<key>` token.
    pub fn validate_provided_hex(&self, file_label: &str) -> Result<(), String> {
        for (key, opt_val) in self.provided_entries() {
            if let Some(raw) = opt_val
                && sanitize_hex_color(raw).is_none()
            {
                return Err(format!(
                    "{file_label}: [colors].{key} must be a valid #RRGGBB hex color (got '{raw}')"
                ));
            }
        }
        Ok(())
    }

    /// Resolves all 18 color tokens using Boxxy's WCAG & surface derivation chain.
    ///
    /// # Errors
    /// Returns a descriptive error if any of the 5 required tokens (`window_bg`, `window_fg`,
    /// `accent`, `secondary`, `highlight`) is missing or invalid `#RRGGBB`.
    #[allow(clippy::similar_names, clippy::too_many_lines)]
    pub fn resolve_colors(
        &self,
        declared_mode: Option<&str>,
    ) -> Result<(bool, AppThemeColors), String> {
        let req = |key: &str, opt: Option<&str>| -> Result<String, String> {
            let Some(raw) = opt else {
                return Err(format!("missing required [colors].{key}"));
            };
            sanitize_hex_color(raw).ok_or_else(|| {
                format!("[colors].{key} must be a valid #RRGGBB hex color (got '{raw}')")
            })
        };

        let window_bg = req("window_bg", self.window_bg.as_deref())?;
        let window_fg = req("window_fg", self.window_fg.as_deref())?;
        let accent = req("accent", self.accent.as_deref())?;
        let secondary = req("secondary", self.secondary.as_deref())?;
        let highlight = req("highlight", self.highlight.as_deref())?;

        let is_dark = match declared_mode.map(str::trim) {
            Some(m) if m.eq_ignore_ascii_case("light") => false,
            Some(m) if m.eq_ignore_ascii_case("dark") => true,
            _ => is_hex_dark(&window_bg),
        };

        let sidebar_bg = self
            .sidebar_bg
            .as_deref()
            .and_then(sanitize_hex_color)
            .unwrap_or_else(|| window_bg.clone());
        let sidebar_fg = self
            .sidebar_fg
            .as_deref()
            .and_then(sanitize_hex_color)
            .unwrap_or_else(|| window_fg.clone());

        let card_bg = self
            .card_bg
            .as_deref()
            .and_then(sanitize_hex_color)
            .unwrap_or_else(|| window_bg.clone());
        let card_fg = self
            .card_fg
            .as_deref()
            .and_then(sanitize_hex_color)
            .unwrap_or_else(|| window_fg.clone());

        let headerbar_bg = self
            .headerbar_bg
            .as_deref()
            .and_then(sanitize_hex_color)
            .unwrap_or_else(|| sidebar_bg.clone());
        let headerbar_fg = self
            .headerbar_fg
            .as_deref()
            .and_then(sanitize_hex_color)
            .unwrap_or_else(|| sidebar_fg.clone());

        let popover_bg = self
            .popover_bg
            .as_deref()
            .and_then(sanitize_hex_color)
            .unwrap_or_else(|| sidebar_bg.clone());
        let popover_fg = self
            .popover_fg
            .as_deref()
            .and_then(sanitize_hex_color)
            .unwrap_or_else(|| sidebar_fg.clone());

        let accent_fg = self
            .accent_fg
            .as_deref()
            .and_then(sanitize_hex_color)
            .unwrap_or_else(|| contrast_fg_for_hex(&accent));
        let secondary_fg = self
            .secondary_fg
            .as_deref()
            .and_then(sanitize_hex_color)
            .unwrap_or_else(|| contrast_fg_for_hex(&secondary));
        let highlight_fg = self
            .highlight_fg
            .as_deref()
            .and_then(sanitize_hex_color)
            .unwrap_or_else(|| contrast_fg_for_hex(&highlight));

        let default_ink = if is_dark { "#07080c" } else { "#111418" };
        let ink_border = self
            .ink_border
            .as_deref()
            .and_then(sanitize_hex_color)
            .unwrap_or_else(|| default_ink.to_string());
        let shadow = self
            .shadow
            .as_deref()
            .and_then(sanitize_hex_color)
            .unwrap_or_else(|| ink_border.clone());

        Ok((
            is_dark,
            AppThemeColors {
                window_bg,
                window_fg,
                sidebar_bg,
                sidebar_fg,
                card_bg,
                card_fg,
                headerbar_bg,
                headerbar_fg,
                popover_bg,
                popover_fg,
                accent,
                accent_fg,
                secondary,
                secondary_fg,
                highlight,
                highlight_fg,
                ink_border,
                shadow,
            },
        ))
    }
}

/// Parses a `UUIDv4` string, returning its canonical lowercase hyphenated representation.
#[must_use]
pub fn parse_uuid_v4(raw: &str) -> Option<String> {
    let parsed = uuid::Uuid::parse_str(raw.trim()).ok()?;
    (parsed.get_version_num() == 4).then(|| parsed.to_string())
}

/// Loads a Themes v2 package directory (`manifest.toml` + `THEME.toml` + optional `custom.toml`)
/// into an [`AppThemeDefinition`].
///
/// # Errors
/// Returns a human-readable error if `manifest.toml` or `THEME.toml` cannot be read/parsed,
/// `schema_version == 0`, `[package].homepage` uses an unsafe URI scheme, or required color
/// tokens are missing/invalid.
#[allow(clippy::too_many_lines)]
pub fn load_theme_package_dir(dir: &Path, slug: &str) -> Result<AppThemeDefinition, String> {
    if is_reserved_theme_slug(slug) {
        return Err(format!("slug '{slug}' is reserved by Boxxy Terminal"));
    }
    if fs::symlink_metadata(dir).map_or(true, |m| m.file_type().is_symlink()) {
        return Err(format!(
            "{}: symlinks are not allowed for theme directories",
            dir.display()
        ));
    }

    let manifest_path = dir.join("manifest.toml");
    let raw_manifest = fs::read_to_string(&manifest_path)
        .map_err(|e| format!("{}: read error ({e})", manifest_path.display()))?;
    let manifest: ThemeManifest = toml::from_str(&raw_manifest)
        .map_err(|e| format!("{}: TOML error ({e})", manifest_path.display()))?;
    if manifest.schema_version == 0 {
        return Err(format!(
            "{}: schema_version cannot be 0",
            manifest_path.display()
        ));
    }

    let theme_path = dir.join("THEME.toml");
    let raw_theme = fs::read_to_string(&theme_path)
        .map_err(|e| format!("{}: read error ({e})", theme_path.display()))?;
    let mut theme_doc: ThemeDocToml = toml::from_str(&raw_theme)
        .map_err(|e| format!("{}: TOML error ({e})", theme_path.display()))?;

    // Apply optional non-destructive `custom.toml` user overrides before color fallback derivation.
    let custom_path = dir.join(CUSTOM_THEME_OVERRIDES_FILE);
    if custom_path.is_file()
        && fs::symlink_metadata(&custom_path).is_ok_and(|m| m.file_type().is_file())
        && let Ok(raw_custom) = fs::read_to_string(&custom_path)
        && let Ok(custom) = toml::from_str::<ThemeCustomOverrides>(&raw_custom)
    {
        if let Some(name_ov) = custom.name.filter(|s| !s.trim().is_empty()) {
            theme_doc.name = Some(name_ov);
        }
        if let Some(mode_ov) = custom.mode.filter(|s| !s.trim().is_empty()) {
            theme_doc.mode = Some(mode_ov);
        }
        if custom.style.is_some() {
            theme_doc.style = custom.style;
        }
        if let Some(ref color_ov) = custom.colors {
            theme_doc.colors.apply_overrides(color_ov);
        }
        if let Some(ref status_ov) = custom.status {
            theme_doc
                .status
                .get_or_insert_default()
                .apply_overrides(status_ov);
        }
    }

    let (is_dark, colors) = theme_doc
        .colors
        .resolve_colors(theme_doc.mode.as_deref())
        .map_err(|e| format!("{}: {e}", theme_path.display()))?;

    let uuid = theme_doc.id.as_deref().and_then(parse_uuid_v4);
    let name = theme_doc
        .name
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| slug.replace('-', " "));

    let authors: Vec<String> = manifest
        .package
        .authors
        .into_iter()
        .map(|a| a.trim().to_string())
        .filter(|a| !a.is_empty())
        .collect();
    let author = if authors.is_empty() {
        "community".to_string()
    } else {
        authors.join(", ")
    };

    let description = manifest.package.description.trim().to_string();
    let version = {
        let v = manifest.package.version.trim();
        (!v.is_empty()).then(|| v.to_string())
    };
    let license = {
        let l = manifest.package.license.trim();
        (!l.is_empty()).then(|| l.to_string())
    };
    let homepage = manifest
        .package
        .homepage
        .map(|h| h.trim().to_string())
        .filter(|h| h.starts_with("https://"));
    let pairing = manifest.pairing.unwrap_or_default();
    let recommended_palette = pairing
        .recommended_palette
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty());
    let partner_theme = pairing
        .partner_theme
        .map(|s| s.trim().to_string())
        .filter(|s| is_valid_theme_slug(s));
    let tags = manifest
        .package
        .tags
        .into_iter()
        .map(|t| t.trim().to_string())
        .filter(|t| !t.is_empty())
        .take(MAX_THEME_TAGS)
        .collect();

    Ok(AppThemeDefinition {
        id: slug.to_string(),
        uuid,
        name,
        author,
        authors,
        description,
        is_dark,
        style: theme_doc
            .style
            .as_deref()
            .and_then(ThemeStyle::from_name)
            .unwrap_or_default(),
        is_builtin: false,
        is_v2_package: true,
        schema_version: manifest.schema_version,
        version,
        license,
        homepage,
        recommended_palette,
        partner_theme,
        tags,
        colors,
        status: theme_doc.status.unwrap_or_default().resolve(),
    })
}
