use boxxy_models::ModelProvider;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fmt;

// --- Cursor Shape ---
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum CursorShape {
    #[default]
    Block,
    IBeam,
    Underline,
}

impl fmt::Display for CursorShape {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Block => write!(f, "Block"),
            Self::IBeam => write!(f, "I-Beam"),
            Self::Underline => write!(f, "Underline"),
        }
    }
}

// --- Image Preview Trigger ---
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum ImagePreviewTrigger {
    None,
    #[default]
    Click,
    Hover,
}

impl fmt::Display for ImagePreviewTrigger {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::None => write!(f, "Disabled"),
            Self::Click => write!(f, "On Click (Shift+Click)"),
            Self::Hover => write!(f, "On Hover"),
        }
    }
}

// --- Interface Style ---
/// How controls are drawn, on top of any app theme.
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum InterfaceStyle {
    Tactile,
    Soft,
    Glass,
    /// The style the theme asks for. Also what an unknown value means.
    #[default]
    #[serde(other)]
    Theme,
}

impl InterfaceStyle {
    /// The name of the style in place of the theme's own one.
    #[must_use]
    pub const fn style_name(self) -> Option<&'static str> {
        match self {
            Self::Theme => None,
            Self::Tactile => Some("tactile"),
            Self::Soft => Some("soft"),
            Self::Glass => Some("glass"),
        }
    }
}

// --- Pane Move Handle ---
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "snake_case")]
pub enum PaneMoveHandleMode {
    Always,
    #[default]
    #[serde(alias = "splits_only")]
    SplitPanesOnly,
    Never,
}

impl PaneMoveHandleMode {
    #[must_use]
    pub const fn as_name(self) -> &'static str {
        match self {
            Self::Always => "always",
            Self::SplitPanesOnly => "split_panes_only",
            Self::Never => "never",
        }
    }

    #[must_use]
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "always" => Some(Self::Always),
            "split_panes_only" => Some(Self::SplitPanesOnly),
            "never" => Some(Self::Never),
            _ => None,
        }
    }

    #[must_use]
    pub const fn should_show(self, is_split: bool) -> bool {
        match self {
            Self::Always => true,
            Self::SplitPanesOnly => is_split,
            Self::Never => false,
        }
    }
}

impl fmt::Display for PaneMoveHandleMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Always => write!(f, "Always"),
            Self::SplitPanesOnly => write!(f, "Split Panes"),
            Self::Never => write!(f, "Never"),
        }
    }
}

// --- Currency ---
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "UPPERCASE")]
pub enum Currency {
    #[default]
    #[serde(alias = "usd")]
    Usd,
    #[serde(alias = "eur")]
    Eur,
    #[serde(alias = "cny")]
    Cny,
    #[serde(alias = "inr")]
    Inr,
    #[serde(alias = "brl")]
    Brl,
}

impl Currency {
    #[must_use]
    pub const fn all() -> &'static [Self] {
        &[Self::Usd, Self::Eur, Self::Cny, Self::Inr, Self::Brl]
    }

    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Usd => "USD",
            Self::Eur => "EUR",
            Self::Cny => "CNY",
            Self::Inr => "INR",
            Self::Brl => "BRL",
        }
    }

    #[must_use]
    pub const fn symbol(self) -> &'static str {
        match self {
            Self::Usd => "$",
            Self::Eur => "€",
            Self::Cny => "¥",
            Self::Inr => "₹",
            Self::Brl => "R$",
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Usd => "US Dollar ($ - USD)",
            Self::Eur => "Euro (€ - EUR)",
            Self::Cny => "Chinese Yuan (¥ - CNY)",
            Self::Inr => "Indian Rupee (₹ - INR)",
            Self::Brl => "Brazilian Real (R$ - BRL)",
        }
    }

    /// Static offline fallback conversion rate from 1.0 USD.
    #[must_use]
    pub const fn fallback_rate_from_usd(self) -> f64 {
        match self {
            Self::Usd => 1.0,
            Self::Eur => 0.89222,
            Self::Cny => 6.691,
            Self::Inr => 95.06,
            Self::Brl => 5.057,
        }
    }

    #[must_use]
    pub fn rate_from_usd(self) -> f64 {
        if self == Self::Usd {
            return 1.0;
        }
        boxxy_sys_utils::get_exchange_rate(self.code())
            .unwrap_or_else(|| self.fallback_rate_from_usd())
    }
}

impl fmt::Display for Currency {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.label())
    }
}

// --- Color Scheme ---
#[derive(Debug, Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum ColorScheme {
    #[default]
    Default,
    Light,
    Dark,
}

impl fmt::Display for ColorScheme {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Default => write!(f, "Follow System"),
            Self::Light => write!(f, "Light"),
            Self::Dark => write!(f, "Dark"),
        }
    }
}

// --- User Profile ---
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq, Default)]
pub struct UserProfile {
    /// User's display name. Empty string = not set (show placeholder "You").
    #[serde(default)]
    pub display_name: String,
    /// Hex color override (e.g. "#a1b2c3"). None uses the built-in default.
    #[serde(default)]
    pub color: Option<String>,
}

/// What the user changed about one shader.
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq, Default)]
#[serde(default)]
pub struct PerShaderConfig {
    /// Values of its `// control` uniforms that differ from the shader's own.
    pub uniforms: HashMap<String, serde_json::Value>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelConfigState {
    /// No provider or model has been selected.
    Unconfigured,
    /// A provider is selected, but the required API key is empty/missing.
    MissingApiKey { provider_name: String },
    /// A custom OpenAI-compatible endpoint was removed or disabled.
    ProviderUnavailable { provider_name: String },
    /// Ollama is selected, but the local instance is offline or unreachable.
    OllamaOffline,
    /// `llama.cpp` (`llama-server`) is selected, but the instance is offline or unreachable.
    LlamaCppOffline,
    /// The model is fully resolved, validated, and ready for use.
    Ready(ModelProvider),
}

/// What characters may run in one project without asking.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ProjectPermissions {
    /// The project's folder, with symlinks resolved.
    pub dir: String,
    /// Such as `cargo test`. `boxxy-claw` decides which commands one of these covers.
    pub commands: Vec<String>,
}
