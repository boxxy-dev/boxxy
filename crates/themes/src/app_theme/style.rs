use serde::{Deserialize, Serialize};

/// How a theme draws its controls, apart from its colors.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeStyle {
    /// Ink outlines, hard offset shadows and accent-colored hovers.
    #[default]
    Tactile,
    /// Hairline outlines, blurred shadows and quiet hovers.
    Soft,
    /// See-through controls and popups with a lit edge, on Soft's quiet colors.
    Glass,
}

impl ThemeStyle {
    /// Parses the `style` of `THEME.toml`, or `None` when it is not a known one.
    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        match name.trim() {
            "tactile" => Some(Self::Tactile),
            "soft" => Some(Self::Soft),
            "glass" => Some(Self::Glass),
            _ => None,
        }
    }

    /// The name [`Self::from_name`] parses.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Tactile => "tactile",
            Self::Soft => "soft",
            Self::Glass => "glass",
        }
    }
}
