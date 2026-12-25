//! What the What's New and Boxxy News dialogs share: the card, the hero's badge and pictures, the
//! bar over a detail page, and dates.

#![forbid(unsafe_code)]

use std::sync::OnceLock;

use boxxy_assets::image::{ThumbnailSpec, generate_thumbnail};
use boxxy_core_widgets::{TactileButton, TactileTone};
use boxxy_themes::{BoxxyChrome, BoxxyTokens, boxxy_tokens, type_scale};
use boxxy_viewer::cache::CachedThumbnail;
use chrono::{DateTime, Utc};
use rune::{Color, El, Pixels, ScrollSpec, col, el, row, text};
use rune_kit::Kit;

/// Space between a dialog and the edges of the window.
const WINDOW_MARGIN: f32 = 24.0;
const CARD_RADIUS: f32 = 12.0;

/// The pictures of the dialogs. Nothing is drawn in their place until they are decoded.
pub(crate) struct DialogArt {
    pub(crate) banner: Option<Pixels>,
    /// The girl of the app icon, peeking over her terminal.
    pub(crate) mascot: Option<Pixels>,
}

static ART: OnceLock<DialogArt> = OnceLock::new();

pub(crate) fn dialog_art() -> Option<&'static DialogArt> {
    ART.get()
}

/// Decodes the pictures of the dialogs. Call it away from the UI thread.
pub fn load_dialog_art() {
    let picture = |name, width, height| {
        let png = boxxy_gpa::png_asset(name)?;
        let thumb = generate_thumbnail(png, ThumbnailSpec::new(width, height)).ok()?;
        Some(CachedThumbnail::from(thumb).pixels)
    };
    ART.get_or_init(|| DialogArt {
        banner: picture("whats_new_banner", 1400, 400),
        mascot: picture("dev.boxxy.BoxxyTerminal", 250, 250),
    });
}

/// Height that a dialog may have in a window of this height.
pub(crate) fn max_dialog_height(window_h: f32) -> f32 {
    (window_h - 2.0 * WINDOW_MARGIN).max(200.0)
}

/// A dialog as tall as `content`, up to the height of the window, closed by a click beside it.
pub(crate) fn dialog_frame<S: 'static>(
    key: &str,
    width: f32,
    window: (f32, f32),
    content: El,
    kit: &Kit,
    on_close: impl Fn(&mut S) + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let card = col()
        .key(format!("{key}-card"))
        .w(width.min(window.0 - 2.0 * WINDOW_MARGIN))
        .max_h(max_dialog_height(window.1))
        .min_h(0.0)
        .fill(tok.popover_bg)
        .border(tok.border_width, tok.ink_border)
        .border_layout()
        .radius(CARD_RADIUS)
        .box_shadow(tok.shadow_popover)
        // Keeps clicks between the controls from reaching the backdrop.
        .on_press(|_: &mut S| {})
        .focusable(false)
        .child(
            content
                .w_full()
                .min_h(0.0)
                .shrink()
                .clip_rounded(CARD_RADIUS - tok.border_width),
        );
    el().key(format!("{key}-backdrop"))
        .absolute(0.0, 0.0)
        .size(window.0, window.1)
        .dialog_layer(&tok)
        .center()
        .on_press(move |s: &mut S| on_close(s))
        .child(card)
}

/// Content that scrolls once it is taller than `max_h` or than the dialog has room for.
pub(crate) fn dialog_scroll(key: String, max_h: f32, content: El, tok: &BoxxyTokens) -> El {
    col()
        .key(key)
        .w_full()
        .max_h(max_h)
        .min_h(0.0)
        .shrink()
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(content)
        .boxxy_scroll_bar(tok)
}

pub(crate) fn divider(tok: &BoxxyTokens) -> El {
    el().w_full().h(tok.chrome_border).fill(tok.ink_border)
}

pub(crate) fn hero_badge(label: &str, tok: &BoxxyTokens) -> El {
    row()
        .items_center()
        .gap(5.0)
        .px(10.0)
        .py(3.0)
        .radius(9999.0)
        .fill(tok.highlight)
        .border(tok.thin_border, tok.control_border)
        .box_shadow(tok.shadow_control)
        .child(boxxy_gpa::icon_el(
            "boxxy-up-arrow-in-a-star-symbolic",
            12.0,
            tok.highlight_fg,
        ))
        .child(
            text(label)
                .font(type_scale::em(0.72, 800.0).tracking(0.6))
                .color(tok.highlight_fg),
        )
}

/// A quiet button with a small label, like the one that leads back from a detail page.
pub(crate) fn flat_button(key: &str, label: &str, icon: Option<&str>, kit: &Kit) -> El {
    let tok = boxxy_tokens(kit);
    let fg = tok.popover_fg.alpha(0.85);
    row()
        .key(key.to_string())
        .role("button")
        .label(label)
        .focusable(true)
        .press_on_return()
        .items_center()
        .gap(6.0)
        .min_h(28.0)
        .px(8.0)
        .radius(6.0)
        .fill(Color::TRANSPARENT)
        .hover_fill(tok.surface_hover)
        .children(icon.map(|name| boxxy_gpa::icon_el(name, 14.0, fg)))
        .child(text(label).font(type_scale::em(0.82, 700.0)).color(fg))
}

/// Turns to the previous (`-1`) or next (`1`) page of details.
pub(crate) fn page_button(key: &str, step: i8, label: &str, enabled: bool, kit: &Kit) -> El {
    let arrow = if step < 0 { "‹" } else { "›" };
    TactileButton::new(key, arrow)
        .a11y_label(label)
        .tone(TactileTone::Flat)
        .compact_btn()
        .disabled(!enabled)
        .build(kit)
        .help(label)
}

fn parse_date(rfc3339: &str) -> Option<DateTime<Utc>> {
    let date = DateTime::parse_from_rfc3339(rfc3339.trim()).ok()?;
    Some(date.with_timezone(&Utc))
}

/// How long ago something was, or its date after two weeks. Empty for an invalid date.
pub(crate) fn relative_date(rfc3339: &str, now: DateTime<Utc>) -> String {
    let Some(date) = parse_date(rfc3339) else {
        return String::new();
    };
    match now.signed_duration_since(date).num_seconds() {
        0..60 => "just now".to_string(),
        secs @ 60..3600 => format!("{}m ago", secs / 60),
        secs @ 3600..86_400 => format!("{}h ago", secs / 3600),
        86_400..172_800 => "yesterday".to_string(),
        secs @ 172_800..1_209_600 => format!("{}d ago", secs / 86_400),
        _ => date.format("%b %-d").to_string(),
    }
}

pub(crate) fn full_date(rfc3339: &str) -> String {
    parse_date(rfc3339).map_or_else(String::new, |date| date.format("%B %-d, %Y").to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_read_naturally() {
        let now = parse_date("2026-12-23T12:00:00Z").expect("date");
        for (date, expected) in [
            ("2026-12-23T11:59:30Z", "just now"),
            ("2026-12-23T11:15:00Z", "45m ago"),
            ("2026-12-23T07:00:00Z", "5h ago"),
            ("2026-12-22T11:00:00Z", "yesterday"),
            ("2026-12-18T11:00:00Z", "5d ago"),
            ("2026-11-02T11:00:00Z", "Nov 2"),
            ("2026-12-24T11:00:00Z", "Dec 24"),
            ("soon", ""),
        ] {
            assert_eq!(relative_date(date, now), expected);
        }
        assert_eq!(full_date("2026-12-03T11:00:00Z"), "December 3, 2026");
    }
}
