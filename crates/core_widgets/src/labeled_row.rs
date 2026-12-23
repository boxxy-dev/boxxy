//! The "labels + control" line every settings-style list row is built from, so that no row has to
//! solve long text or narrow windows by itself.

use boxxy_themes::{boxxy_tokens, type_scale};
use rune::{El, col, row, text};
use rune_kit::Kit;

/// Width the labels need beside the control. With less, the control moves to its own line.
const MIN_LABEL_WIDTH: f32 = 140.0;

/// Title with an optional dim subtitle. Both wrap, even inside long paths and names.
#[must_use]
pub fn row_labels(title: &str, subtitle: Option<&str>, kit: &Kit) -> El {
    let tok = boxxy_tokens(kit);
    let mut labels = col().grow(1.0).min_w(0.0).gap(2.0).child(
        text(title)
            .font(type_scale::BODY)
            .color(tok.card_fg)
            .shrink()
            .wrap_anywhere(),
    );
    if let Some(subtitle) = subtitle {
        labels = labels.child(
            text(subtitle)
                .font(type_scale::SUBTITLE)
                .color(tok.card_fg.alpha(0.60))
                .shrink()
                .wrap_anywhere(),
        );
    }
    labels
}

/// Puts `control` at the end of a row, after `labels` (see [`row_labels`]). The control keeps its
/// size and the labels wrap in what is left; when that is too little, the control goes below them.
#[must_use]
pub fn labeled_row(labels: El, control: El) -> El {
    row()
        .w_full()
        .flex_wrap()
        .items_center()
        .justify_end()
        .gap(12.0)
        .child(
            labels
                .grow(1.0)
                .shrink()
                .min_w(0.0)
                .flex_basis(MIN_LABEL_WIDTH),
        )
        .child(control.max_w_full())
}
