//! One column, for narrow places and new files.

use boxxy_themes::BoxxyTokens;
use rune::{El, ScrollSpec, col, el, row, text};

use super::{BlockId, chunked, diff_em, hunk_header, line_row};
use crate::diff::{DiffRowTone, PreparedDiff};

/// The part of the card the original covers.
const ORIGINAL_SHARE: f32 = 0.58;

pub(super) fn created(id: &BlockId, diff: &PreparedDiff, tok: &BoxxyTokens) -> El {
    let mut body = col().key(format!("diff-body-{id}-created")).w_full();
    for (h, hunk) in diff.hunks.iter().enumerate() {
        let lines = hunk.right_lines.iter().map(|line| line_row(line, tok));
        body = body.child(chunked(&format!("diff-new-{id}-{h}"), lines));
    }
    body
}

pub(super) fn unified(
    id: &BlockId,
    diff: &PreparedDiff,
    original_open: bool,
    width: f32,
    tok: &BoxxyTokens,
) -> El {
    let mut body = col().key(format!("diff-body-{id}-compact")).w_full();
    for (h, hunk) in diff.hunks.iter().enumerate() {
        let lines = hunk.unified_lines.iter().map(|line| line_row(line, tok));
        body = body
            .child(hunk_header(&hunk.header, tok))
            .child(chunked(&format!("diff-unified-{id}-{h}"), lines));
    }
    if original_open {
        let drawer_w = (width * ORIGINAL_SHARE).round();
        body = body.child(
            original(id, diff, tok)
                .absolute(width - 2.0 * tok.border_width - drawer_w, 0.0)
                .w(drawer_w)
                .h_full(),
        );
    }
    body
}

/// The lines before the change, over the right side of the card.
fn original(id: &BlockId, diff: &PreparedDiff, tok: &BoxxyTokens) -> El {
    let mut lines = col()
        .key(format!("diff-original-{id}"))
        .grow(1.0)
        .flex_basis(0.0)
        .min_w(0.0)
        .h_full()
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(
            el().w_full()
                .px(8.0)
                .py(3.0)
                .fill(tok.highlight_subtle)
                .child(
                    text("Original (Before)")
                        .font(tok.scaled(diff_em(0.82, 700.0)))
                        .color(tok.highlight_readable),
                ),
        );
    for (h, hunk) in diff.hunks.iter().enumerate() {
        let left = hunk.left_lines.iter();
        let rows = left
            .filter(|line| line.tone != DiffRowTone::Empty)
            .map(|line| line_row(line, tok));
        lines = lines.child(chunked(&format!("diff-original-{id}-{h}"), rows));
    }
    row()
        .key(format!("diff-drawer-panel-{id}"))
        .fill(tok.card_bg)
        .child(el().w(2.0).h_full().fill(tok.accent))
        .child(lines)
}
