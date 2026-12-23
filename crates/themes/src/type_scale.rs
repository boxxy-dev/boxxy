//! Shared text styles matching GTK / Libadwaita sizes at the default 11 pt interface font.
//!
//! Sizes are fixed logical pixels. The window zoom follows the user's font size and text scaling,
//! so neither belongs here.

use rune::TextStyle;

/// The 11 pt interface font in logical pixels at 96 DPI (`14.67 px`).
pub const BASE_PX: f32 = px_from_pt(11.0);

/// `.title-1` (181%).
pub const TITLE_1: TextStyle = em(1.81, 800.0);
/// `.title-2` (136%), also the `AdwAlertDialog` heading.
pub const TITLE_2: TextStyle = em(1.36, 800.0);
/// `.title-3` (136%).
pub const TITLE_3: TextStyle = em(1.36, 700.0);
/// `.title-4` (118%).
pub const TITLE_4: TextStyle = em(1.18, 700.0);
/// `.heading` (100%), also button labels and header bar titles.
pub const HEADING: TextStyle = em(1.0, 700.0);
/// Default text (100%).
pub const BODY: TextStyle = em(1.0, 400.0);
/// Row subtitles (`font-size: smaller`, a 1.2 step down).
pub const SUBTITLE: TextStyle = em(1.0 / 1.2, 400.0);
/// `.caption` (82%).
pub const CAPTION: TextStyle = em(0.82, 400.0);
/// `.caption-heading` (82%).
pub const CAPTION_HEADING: TextStyle = em(0.82, 700.0);

/// Converts a font size in points to logical pixels at 96 DPI.
#[must_use]
pub const fn px_from_pt(pt: f32) -> f32 {
    pt * 96.0 / 72.0
}

/// A style for a Boxxy CSS `em` size whose parent is default-sized text.
#[must_use]
pub const fn em(factor: f32, weight: f32) -> TextStyle {
    TextStyle::new(BASE_PX * factor, weight)
}
