use serde::{Deserialize, Serialize};
use std::fmt;

/// Maximum `.glsl` source size accepted from disk (1 MiB).
pub const MAX_SHADER_SOURCE_BYTES: usize = 1024 * 1024;

/// High-level functional category declared by a shader.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ShaderCategory {
    #[default]
    Background,
    Postprocess,
    Cursor,
}

impl fmt::Display for ShaderCategory {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Background => write!(f, "Background"),
            Self::Postprocess => write!(f, "Post-Process"),
            Self::Cursor => write!(f, "Cursor"),
        }
    }
}

/// Native pipeline stage a shader targets by default.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ShaderMode {
    /// Stage 1: renders behind crisp native Pango/GSK terminal text (`draw_background = false`).
    #[default]
    Background,
    /// Stage 2: post-processes the full rendered terminal texture via `iChannel0`.
    FullContent,
}

impl fmt::Display for ShaderMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Background => write!(f, "Background"),
            Self::FullContent => write!(f, "Full Content"),
        }
    }
}

/// User-configurable execution mode override stored in `Settings`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ShaderExecutionMode {
    /// Resolves automatically from shader metadata and `iChannel0` AST introspection.
    #[default]
    Auto,
    /// Forces Stage 1 background-only rendering behind crisp native text.
    BackgroundOnly,
    /// Forces Stage 2 full-terminal post-processing (`iChannel0` = terminal texture).
    FullContent,
}

impl fmt::Display for ShaderExecutionMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Auto => write!(f, "Auto"),
            Self::BackgroundOnly => write!(f, "Background Only"),
            Self::FullContent => write!(f, "Full Content"),
        }
    }
}

/// Frame-clock scheduling policy for active shaders across panes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ShaderAnimationMode {
    /// Animates only the focused terminal pane; unfocused panes hold their last frame at 0 Hz.
    #[default]
    FocusedOnly,
    /// Animates all mapped, visible terminal panes.
    Always,
    /// Freezes `iTime = 0.0` with zero frame-clock tick callbacks.
    Static,
}

impl fmt::Display for ShaderAnimationMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::FocusedOnly => write!(f, "Focused Pane Only"),
            Self::Always => write!(f, "All Visible Panes"),
            Self::Static => write!(f, "Static (0 Hz)"),
        }
    }
}

/// Intrinsic animation cadence of a compiled shader.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AnimationKind {
    /// Does not depend on `iTime`/`iFrame`; re-renders strictly when terminal content changes.
    Static,
    /// Animates continuously on `gdk::FrameClock`.
    #[default]
    Continuous,
    /// Wakes on cursor/keystroke/command events and sleeps automatically after `settle_seconds`.
    OnEvent,
}

impl fmt::Display for AnimationKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Static => write!(f, "Static (0% idle GPU)"),
            Self::Continuous => write!(f, "Animated"),
            Self::OnEvent => write!(f, "Event-Driven"),
        }
    }
}

/// Optional curation/safety badges surfaced in Preferences and `+shader list`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SafetyBadge {
    BatteryFriendly,
    TextSafe,
    HighMotion,
    PhotosensitiveWarning,
}

impl fmt::Display for SafetyBadge {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::BatteryFriendly => write!(f, "Battery Friendly"),
            Self::TextSafe => write!(f, "Text Safe"),
            Self::HighMotion => write!(f, "High Motion"),
            Self::PhotosensitiveWarning => write!(f, "Photosensitive Warning"),
        }
    }
}

/// Ghostty-compatible integer cursor style constants (`CURSORSTYLE_*`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(i32)]
pub enum CursorStyleId {
    #[default]
    Block = 0,
    BlockHollow = 1,
    Bar = 2,
    Underline = 3,
    Lock = 4,
}

/// Simplified Claw AI state exposed in `BoxxyExt.iBoxxyClawState.x`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
#[repr(u8)]
pub enum ClawShaderState {
    #[default]
    Off = 0,
    Waiting = 1,
    Working = 2,
    PendingAction = 3,
    Sleep = 4,
}

/// Target OpenGL dialect requested by the active GDK context.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GlTarget {
    /// Desktop OpenGL 3.3 Core (`#version 330 core`).
    Desktop330,
    /// OpenGL ES 3.0 (`#version 300 es`).
    Embedded300Es,
}
