//! Pure-Rust compile-time SVG, PNG, and GTK Grappa (`.gpa`) animated vector icon engine for
//! Boxxy Terminal on Rune.

#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::sync::LazyLock;

use rune::{Color, El, Icon, IconSource, el, icon};

pub mod gpa;
mod path_math;
mod xml;

pub use gpa::{GpaAnimation, GpaAnimationDirection, GpaEasing, GpaIconDoc, GpaPlayback};

include!(concat!(env!("OUT_DIR"), "/generated_icons.rs"));

static PARSED_GPA_DOCS: LazyLock<HashMap<&'static str, GpaIconDoc>> = LazyLock::new(|| {
    GPA_ICON_SOURCES
        .iter()
        .map(|&(name, src)| (name, GpaIconDoc::parse(name, src)))
        .collect()
});

fn normalize_name(name: &str) -> &str {
    let trimmed = name.trim();
    trimmed
        .strip_suffix(".svg")
        .or_else(|| trimmed.strip_suffix(".gpa"))
        .or_else(|| trimmed.strip_suffix(".png"))
        .unwrap_or(trimmed)
}

/// Looks up a compile-time static `.svg` icon by stem (e.g. `"boxxy-settings-symbolic"` or `"python"`).
#[must_use]
pub fn static_icon(name: &str) -> Option<&'static Icon> {
    let key = normalize_name(name);
    STATIC_SVG_ICONS
        .binary_search_by_key(&key, |&(k, _)| k)
        .ok()
        .map(|idx| &STATIC_SVG_ICONS[idx].1)
}

/// Looks up a parsed Grappa `.gpa` icon document by stem (e.g. `"boxxy-bell"`, `"boxxy-spinner"`).
#[must_use]
pub fn gpa_icon(name: &str) -> Option<&'static GpaIconDoc> {
    let key = normalize_name(name);
    PARSED_GPA_DOCS.get(key)
}

/// Looks up an embedded `.png` raster asset by stem (e.g. `"dev.boxxy.BoxxyTerminal"`,
/// `"whats_new_banner"`, `"text_attachment"`).
#[must_use]
pub fn png_asset(name: &str) -> Option<&'static [u8]> {
    let key = normalize_name(name);
    PNG_ASSETS
        .binary_search_by_key(&key, |&(k, _)| k)
        .ok()
        .map(|idx| PNG_ASSETS[idx].1)
}

/// Returns every indexed static `.svg` icon stem in alphabetical order.
#[must_use]
pub fn all_static_icon_names() -> Vec<&'static str> {
    STATIC_SVG_ICONS.iter().map(|&(k, _)| k).collect()
}

/// Returns every indexed Grappa `.gpa` icon stem in alphabetical order.
#[must_use]
pub fn all_gpa_icon_names() -> Vec<&'static str> {
    GPA_ICON_SOURCES.iter().map(|&(k, _)| k).collect()
}

/// Returns every indexed `.png` raster asset stem in alphabetical order.
#[must_use]
pub fn all_png_asset_names() -> Vec<&'static str> {
    PNG_ASSETS.iter().map(|&(k, _)| k).collect()
}

/// Resolves any Boxxy icon (static `.svg` or `.gpa`) into a Rune [`IconSource`].
#[must_use]
pub fn icon_source(name: &str, state: Option<&str>, elapsed_secs: f32) -> Option<IconSource> {
    if let Some(ic) = static_icon(name) {
        return Some(IconSource::Static(ic));
    }
    gpa_icon(name).map(|doc| IconSource::Dynamic(doc.render_icon(state, elapsed_secs)))
}

/// Builds a Rune [`El`] rendering a static `.svg` or resting `.gpa` icon tinted to `color`.
#[must_use]
pub fn icon_el(name: &str, size: f32, color: Color) -> El {
    gpa_el(name, None, 0.0, size, color)
}

/// Builds a Rune [`El`] rendering a `.gpa` (or `.svg`) icon at `(state, elapsed_secs)` tinted to `color`.
#[must_use]
pub fn gpa_el(name: &str, state: Option<&str>, elapsed_secs: f32, size: f32, color: Color) -> El {
    match icon_source(name, state, elapsed_secs) {
        Some(src) => icon(src, size).color(color),
        None => el().size(size, size),
    }
}

#[cfg(test)]
mod tests;
