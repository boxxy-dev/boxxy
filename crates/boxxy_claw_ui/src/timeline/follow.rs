//! Staying at the end of the conversation, and the way back to it.
//!
//! Rune's `stick_bottom` follows the end until the reader scrolls up, and again once they return.

use boxxy_themes::{BoxxyTokens, type_scale};
use rune::{Cursor, El, Transition, Tx, col, row, text};

/// Closer to the end than this, the way back is not worth a button.
pub(crate) const FAR_POINTS: f32 = 240.0;

/// The key of the scrolling view of conversation `id`.
#[must_use]
pub fn timeline_scroll_key(id: &str) -> String {
    format!("claw-timeline-{id}")
}

pub(crate) fn jump_to_latest<S: 'static>(scroll_key: String, tok: &BoxxyTokens) -> El {
    col()
        .key("claw-jump-layer")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .justify_end()
        .items_center()
        .pb(12.0)
        .child(
            row()
                .key("claw-jump-latest")
                .role("button")
                .label("Jump to latest")
                .focusable(true)
                .press_on_return()
                .cursor(Cursor::Pointer)
                .px(12.0)
                .py(5.0)
                .gap(6.0)
                .items_center()
                .radius(999.0)
                .fill(tok.popover_bg)
                .hover_fill(tok.surface_hover)
                .border(tok.border_width, tok.ink_border)
                .box_shadow(tok.shadow_control)
                .transition(Transition::opacity())
                .on_press(move |_: &mut S, tx: &mut Tx| {
                    tx.scroll_to_bottom(scroll_key.as_str());
                })
                .child(
                    text("↓ Jump to latest")
                        .font(tok.scaled(type_scale::CAPTION_HEADING))
                        .color(tok.popover_fg),
                ),
        )
}
