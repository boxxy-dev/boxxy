use super::oklch::{
    contrast_fg_for_hex, is_hex_dark, readable_color_on_surface, sanitize_hex_color,
};
use super::style::ThemeStyle;
use serde::{Deserialize, Serialize};

/// Resolved color tokens for a Boxxy app theme (built-in or community).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppThemeColors {
    pub window_bg: String,
    pub window_fg: String,
    pub sidebar_bg: String,
    pub sidebar_fg: String,
    pub card_bg: String,
    pub card_fg: String,
    pub headerbar_bg: String,
    pub headerbar_fg: String,
    pub popover_bg: String,
    pub popover_fg: String,
    pub accent: String,
    pub accent_fg: String,
    pub secondary: String,
    pub secondary_fg: String,
    pub highlight: String,
    pub highlight_fg: String,
    pub ink_border: String,
    pub shadow: String,
}

impl AppThemeColors {
    /// Validates and canonicalizes all 18 color tokens through [`sanitize_hex_color`],
    /// returning `None` if any field is not a valid opaque `#RRGGBB` / `#RRGGBBFF` hex string.
    #[must_use]
    pub fn sanitize(&self) -> Option<Self> {
        Some(Self {
            window_bg: sanitize_hex_color(&self.window_bg)?,
            window_fg: sanitize_hex_color(&self.window_fg)?,
            sidebar_bg: sanitize_hex_color(&self.sidebar_bg)?,
            sidebar_fg: sanitize_hex_color(&self.sidebar_fg)?,
            card_bg: sanitize_hex_color(&self.card_bg)?,
            card_fg: sanitize_hex_color(&self.card_fg)?,
            headerbar_bg: sanitize_hex_color(&self.headerbar_bg)?,
            headerbar_fg: sanitize_hex_color(&self.headerbar_fg)?,
            popover_bg: sanitize_hex_color(&self.popover_bg)?,
            popover_fg: sanitize_hex_color(&self.popover_fg)?,
            accent: sanitize_hex_color(&self.accent)?,
            accent_fg: sanitize_hex_color(&self.accent_fg)?,
            secondary: sanitize_hex_color(&self.secondary)?,
            secondary_fg: sanitize_hex_color(&self.secondary_fg)?,
            highlight: sanitize_hex_color(&self.highlight)?,
            highlight_fg: sanitize_hex_color(&self.highlight_fg)?,
            ink_border: sanitize_hex_color(&self.ink_border)?,
            shadow: sanitize_hex_color(&self.shadow)?,
        })
    }

    /// Returns the 4 signature preview swatches shown on theme rows:
    /// `[window_bg, accent, secondary, highlight]` — immediately communicating
    /// surface luminance alongside the theme's 3-color identity triad.
    #[must_use]
    pub fn preview_dots(&self) -> [&str; 4] {
        [
            &self.window_bg,
            &self.accent,
            &self.secondary,
            &self.highlight,
        ]
    }

    /// Returns the 14 canonical inspectable `(role_name, hex)` color tokens displayed in the
    /// Boxxy Store theme detail click-to-copy hex grid.
    #[must_use]
    pub fn inspectable_tokens(&self) -> [(&'static str, &str); 14] {
        [
            ("window_bg", &self.window_bg),
            ("window_fg", &self.window_fg),
            ("headerbar_bg", &self.headerbar_bg),
            ("sidebar_bg", &self.sidebar_bg),
            ("card_bg", &self.card_bg),
            ("popover_bg", &self.popover_bg),
            ("accent", &self.accent),
            ("accent_fg", &self.accent_fg),
            ("secondary", &self.secondary),
            ("secondary_fg", &self.secondary_fg),
            ("highlight", &self.highlight),
            ("highlight_fg", &self.highlight_fg),
            ("ink_border", &self.ink_border),
            ("shadow", &self.shadow),
        ]
    }

    /// Returns all 18 resolved `(role_name, hex)` tokens in canonical declaration order.
    #[must_use]
    pub fn all_tokens(&self) -> [(&'static str, &str); 18] {
        [
            ("window_bg", &self.window_bg),
            ("window_fg", &self.window_fg),
            ("sidebar_bg", &self.sidebar_bg),
            ("sidebar_fg", &self.sidebar_fg),
            ("card_bg", &self.card_bg),
            ("card_fg", &self.card_fg),
            ("headerbar_bg", &self.headerbar_bg),
            ("headerbar_fg", &self.headerbar_fg),
            ("popover_bg", &self.popover_bg),
            ("popover_fg", &self.popover_fg),
            ("accent", &self.accent),
            ("accent_fg", &self.accent_fg),
            ("secondary", &self.secondary),
            ("secondary_fg", &self.secondary_fg),
            ("highlight", &self.highlight),
            ("highlight_fg", &self.highlight_fg),
            ("ink_border", &self.ink_border),
            ("shadow", &self.shadow),
        ]
    }

    /// Computes contrast-clamped `(secondary_readable, highlight_readable)` suitable for
    /// standalone text or Rune inline pill/tag highlighting (`@file`, `:character`) on top of
    /// `card_bg`.
    #[must_use]
    pub fn readable_secondary_and_highlight(&self) -> (String, String) {
        let is_card_dark = is_hex_dark(&self.card_bg);
        (
            readable_color_on_surface(&self.secondary, is_card_dark),
            readable_color_on_surface(&self.highlight, is_card_dark),
        )
    }

    /// Returns whether `card_bg` is perceptually dark (used for hybrid-theme code/diff legibility
    /// and status color contrast selection).
    #[must_use]
    pub fn card_is_dark(&self) -> bool {
        is_hex_dark(&self.card_bg)
    }

    /// Returns a cloned copy with `accent` and auto-contrasted `accent_fg` overridden when
    /// `accent_hex` is a valid opaque hex color, leaving `secondary` and `highlight` untouched.
    #[must_use]
    pub fn with_accent_override(&self, accent_hex: &str) -> Self {
        let mut next = self.clone();
        if let Some(safe_accent) = sanitize_hex_color(accent_hex) {
            next.accent_fg = contrast_fg_for_hex(&safe_accent);
            next.accent = safe_accent;
        }
        next
    }
}

/// The status colors a theme brings along. Boxxy's own stand in for `None`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ThemeStatusColors {
    pub danger: Option<String>,
    pub warning: Option<String>,
    pub success: Option<String>,
}

/// A built-in or community Boxxy App Theme (Themes v2 package or legacy v1 `.toml` file).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppThemeDefinition {
    /// Stable slug used in `Settings.app_theme_id` (e.g. `"boxxy-dark"`, `"breeze-dark"`).
    pub id: String,
    /// Optional stable `UUIDv4` declared in Themes v2 `THEME.toml` (`id`).
    pub uuid: Option<String>,
    pub name: String,
    /// Human-readable comma-joined author attribution (`"Boxxy Team"`, `"nukeop"`).
    pub author: String,
    /// Structured list of package authors.
    pub authors: Vec<String>,
    pub description: String,
    pub is_dark: bool,
    pub style: ThemeStyle,
    pub is_builtin: bool,
    /// `true` when loaded from a Themes v2 `<slug>/{manifest.toml,THEME.toml}` package folder.
    pub is_v2_package: bool,
    /// `2` for Themes v2 packages (and built-ins), `1` for legacy flat `<slug>.toml` files.
    pub schema_version: u32,
    pub version: Option<String>,
    pub license: Option<String>,
    pub homepage: Option<String>,
    pub recommended_palette: Option<String>,
    /// Slug of the same theme in the other mode.
    pub partner_theme: Option<String>,
    pub tags: Vec<String>,
    pub colors: AppThemeColors,
    pub status: ThemeStatusColors,
}

/// Curated accent color presets for quick selection in Preferences → Themes.
pub const ACCENT_PRESETS: &[(&str, &str)] = &[
    ("Peanut Green", "#7ec868"),
    ("Boxxy Cyan", "#00acc1"),
    ("Ember Coral", "#e87a64"),
    ("Aurora Violet", "#a78bfa"),
    ("Bubblegum Pink", "#ff7eb6"),
    ("Solar Amber", "#f59e0b"),
];

/// Returns the two official built-in Boxxy themes ("Boxxy Dark" and "Boxxy Light").
#[must_use]
pub fn builtin_app_themes() -> Vec<AppThemeDefinition> {
    vec![
        AppThemeDefinition {
            id: "boxxy-dark".to_string(),
            uuid: None,
            name: "Boxxy Dark".to_string(),
            author: "Boxxy Team".to_string(),
            authors: vec!["Boxxy Team".to_string()],
            description:
                "Carbon dark surfaces with peanut green accents, sky cyan tags, and warm solar highlights."
                    .to_string(),
            is_dark: true,
            style: ThemeStyle::Tactile,
            is_builtin: true,
            is_v2_package: false,
            schema_version: 2,
            version: None,
            license: Some("MIT".to_string()),
            homepage: None,
            recommended_palette: None,
            partner_theme: None,
            tags: vec![
                "dark".to_string(),
                "carbon".to_string(),
                "default".to_string(),
            ],
            colors: AppThemeColors {
                window_bg: "#1d1d20".to_string(),
                window_fg: "#f2f4f2".to_string(),
                sidebar_bg: "#2e2e32".to_string(),
                sidebar_fg: "#f2f4f2".to_string(),
                card_bg: "#26262a".to_string(),
                card_fg: "#f2f4f2".to_string(),
                headerbar_bg: "#1d1d20".to_string(),
                headerbar_fg: "#f2f4f2".to_string(),
                popover_bg: "#2e2e32".to_string(),
                popover_fg: "#f2f4f2".to_string(),
                accent: "#7ec868".to_string(),
                accent_fg: "#0d140a".to_string(),
                secondary: "#7dc4e4".to_string(),
                secondary_fg: "#0b1620".to_string(),
                highlight: "#f5b971".to_string(),
                highlight_fg: "#201407".to_string(),
                ink_border: "#050505".to_string(),
                shadow: "#050505".to_string(),
            },
            status: ThemeStatusColors::default(),
        },
        AppThemeDefinition {
            id: "boxxy-light".to_string(),
            uuid: None,
            name: "Boxxy Light".to_string(),
            author: "Boxxy Team".to_string(),
            authors: vec!["Boxxy Team".to_string()],
            description:
                "Crisp comic-book ink outlines on warm mint paper with cyan, iris lavender, and tangerine."
                    .to_string(),
            is_dark: false,
            style: ThemeStyle::Tactile,
            is_builtin: true,
            is_v2_package: false,
            schema_version: 2,
            version: None,
            license: Some("MIT".to_string()),
            homepage: None,
            recommended_palette: None,
            partner_theme: None,
            tags: vec![
                "light".to_string(),
                "playful".to_string(),
                "clean".to_string(),
            ],
            colors: AppThemeColors {
                window_bg: "#ecfafb".to_string(),
                window_fg: "#111418".to_string(),
                sidebar_bg: "#ffffff".to_string(),
                sidebar_fg: "#111418".to_string(),
                card_bg: "#ffffff".to_string(),
                card_fg: "#111418".to_string(),
                headerbar_bg: "#ffffff".to_string(),
                headerbar_fg: "#111418".to_string(),
                popover_bg: "#ffffff".to_string(),
                popover_fg: "#111418".to_string(),
                accent: "#00acc1".to_string(),
                accent_fg: "#0d1117".to_string(),
                secondary: "#a594f9".to_string(),
                secondary_fg: "#111418".to_string(),
                highlight: "#ff9f43".to_string(),
                highlight_fg: "#111418".to_string(),
                ink_border: "#111418".to_string(),
                shadow: "#111418".to_string(),
            },
            status: ThemeStatusColors::default(),
        },
    ]
}
