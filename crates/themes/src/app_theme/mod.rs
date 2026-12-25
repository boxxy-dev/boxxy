//! Boxxy App Theme engine (`Boxxy Dark`, `Boxxy Light`, `Follow System`, Custom Accent Overrides,
//! Community **Themes v2** packages, legacy v1 `.toml`, OKLCH/WCAG contrast derivation, and
//! `+doctor` filesystem diagnostics).

pub mod colors;
pub mod community;
pub mod diagnostics;
pub mod oklch;
pub mod schema;
pub mod style;

pub use colors::{
    ACCENT_PRESETS, AppThemeColors, AppThemeDefinition, ThemeStatusColors, builtin_app_themes,
};
pub use community::{
    community_theme_revision, discover_community_themes, discover_community_themes_in,
    ensure_app_themes_dir, get_app_themes_dir, invalidate_community_theme_cache,
    parse_community_theme_toml, remove_community_theme, remove_community_theme_in,
    resolve_app_theme,
};
pub use diagnostics::{ThemeDirDiagnostic, diagnose_themes_dir, validate_theme_package_dir};
pub use oklch::{
    Oklch, contrast_fg_for_hex, hex_to_oklch, is_hex_dark, oklch_to_hex, readable_color_on_surface,
    relative_luminance_hex, sanitize_hex_color,
};
pub use schema::{
    CUSTOM_THEME_OVERRIDES_FILE, RESERVED_THEME_SLUGS, RawThemeColorsToml, RawThemeStatusToml,
    THEME_SCHEMA_VERSION_V2, ThemeCustomOverrides, ThemeDocToml, ThemeManifest, ThemePackageMeta,
    ThemePairingMeta, is_reserved_theme_slug, is_valid_semver, is_valid_theme_slug,
    load_theme_package_dir, parse_uuid_v4, validate_theme_relative_path,
};
pub use style::ThemeStyle;

/// The dark and the light theme that Follow System switches between: the chosen theme and its
/// partner when both are in `community`, and otherwise `None` for Boxxy's own two.
#[must_use]
pub fn system_theme_pair<'a>(
    app_theme_id: &str,
    community: &'a [AppThemeDefinition],
) -> Option<[&'a AppThemeDefinition; 2]> {
    let find = |id: &str| community.iter().find(|t| t.id.eq_ignore_ascii_case(id));
    let theme = find(app_theme_id.trim())?;
    let partner = find(theme.partner_theme.as_deref()?)?;
    match (theme.is_dark, partner.is_dark) {
        (true, false) => Some([theme, partner]),
        (false, true) => Some([partner, theme]),
        _ => None,
    }
}

/// Resolves the effective Boxxy app theme ID (`"boxxy-dark"`, `"boxxy-light"`, or a community
/// slug) taking `follow_system_scheme` and the OS `system_dark` preference into account.
///
/// Looks at the themes folder while following the system, so `view` must not call it.
#[must_use]
pub fn effective_app_theme_id(
    app_theme_id: &str,
    follow_system_scheme: bool,
    system_dark: bool,
) -> String {
    let id = app_theme_id.trim();
    // Boxxy's own themes always pair with each other.
    let community = if follow_system_scheme && !id.is_empty() && !is_reserved_theme_slug(id) {
        discover_community_themes()
    } else {
        Vec::new()
    };
    effective_app_theme_id_in(id, follow_system_scheme, system_dark, &community).to_string()
}

/// [`effective_app_theme_id`] with a known list of community themes.
#[must_use]
pub fn effective_app_theme_id_in<'a>(
    app_theme_id: &'a str,
    follow_system_scheme: bool,
    system_dark: bool,
    community: &'a [AppThemeDefinition],
) -> &'a str {
    let id = app_theme_id.trim();
    if follow_system_scheme {
        match system_theme_pair(id, community) {
            Some([dark, light]) => &if system_dark { dark } else { light }.id,
            None if system_dark => "boxxy-dark",
            None => "boxxy-light",
        }
    } else if id.is_empty() {
        "boxxy-dark"
    } else {
        id
    }
}

/// Resolves the effective [`AppThemeDefinition`] (official or community, before any user custom
/// accent override) for `app_theme_id`, `follow_system_scheme`, and `system_dark`.
///
/// Used by `Preferences → Themes` subtitles (e.g. `"Boxxy Dark default (#7ec868)"`) and theme
/// resolution helpers.
#[must_use]
pub fn resolve_effective_app_theme(
    app_theme_id: &str,
    follow_system_scheme: bool,
    system_dark: bool,
) -> AppThemeDefinition {
    resolve_app_theme(&effective_app_theme_id(
        app_theme_id,
        follow_system_scheme,
        system_dark,
    ))
}

#[cfg(test)]
mod tests;
