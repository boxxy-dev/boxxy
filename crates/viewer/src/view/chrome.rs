//! The frame, buttons and rules that code, tables, diagrams and diffs share.

use boxxy_themes::{BoxxyTokens, type_scale};
use rune::{Cursor, El, Tx, col, el, text};

use super::{BlockId, ViewCx, ViewerAction};

/// A bordered card that clips `content` to its corners.
pub(super) fn card(key: String, tok: &BoxxyTokens, content: El) -> El {
    col()
        .key(key)
        .w_full()
        .radius(8.0)
        .fill(tok.card_bg)
        .border(tok.border_width, tok.ink_border)
        .border_layout()
        .box_shadow(tok.shadow_control)
        .child(
            content
                .w_full()
                .clip_rounded((8.0 - tok.border_width).max(0.0)),
        )
}

pub(super) fn rule(tok: &BoxxyTokens) -> El {
    el().w_full().h(tok.thin_border).fill(tok.ink_border)
}

/// A small bordered button with a word on it.
pub(super) fn button(key: String, label: &str, title: &str, tok: &BoxxyTokens) -> El {
    frame(key, label, tok).child(
        text(title)
            .font(tok.scaled(type_scale::CAPTION_HEADING))
            .color(tok.card_fg),
    )
}

/// A small bordered button with an icon.
pub(super) fn icon_button(key: String, label: &str, icon: &str, tok: &BoxxyTokens) -> El {
    frame(key, label, tok).child(boxxy_gpa::icon_el(icon, 14.0, tok.card_fg))
}

fn frame(key: String, label: &str, tok: &BoxxyTokens) -> El {
    el().key(key)
        .role("button")
        .label(label)
        .help(label)
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .min_h(22.0)
        .px(7.0)
        .py(2.0)
        .hit_slop_xy(2.0, 4.0)
        .center()
        .radius(5.0)
        .fill(tok.control_bg)
        .hover_fill(tok.hover_on(tok.control_bg, tok.card_fg))
        .border(tok.thin_border, tok.control_border)
}

impl<S: 'static> ViewCx<'_, S> {
    /// Copies `content` and shows a tick for a moment.
    pub(super) fn copy_button(
        &self,
        id: &BlockId,
        key: String,
        label: &str,
        content: impl Into<String>,
    ) -> El {
        let copied = self.state.copied.as_ref() == Some(id);
        let (id, content) = (id.clone(), content.into());
        let icon = if copied {
            "boxxy-object-select-symbolic"
        } else {
            "boxxy-edit-copy-symbolic"
        };
        let button = icon_button(key, if copied { "Copied" } else { label }, icon, self.tok);
        self.on_press(button, move || {
            ViewerAction::Copy(id.clone(), content.clone())
        })
    }

    pub(super) fn on_press(&self, el: El, action: impl Fn() -> ViewerAction + 'static) -> El {
        let on_action = self.on_action.clone();
        el.on_press(move |s: &mut S, tx: &mut Tx| on_action(s, action(), tx))
    }
}
