//! Original and changed lines side by side.

use boxxy_themes::BoxxyTokens;
use rune::{El, col, el, row};

use super::{BlockId, chunked, hunk_header, line_row};
use crate::diff::PreparedDiff;

pub(super) fn split(id: &BlockId, diff: &PreparedDiff, tok: &BoxxyTokens) -> El {
    let half = |line| {
        col()
            .grow(1.0)
            .flex_basis(0.0)
            .min_w(0.0)
            .child(line_row(line, tok).grow(1.0))
    };
    let mut body = col().key(format!("diff-body-{id}-split")).w_full();
    for (h, hunk) in diff.hunks.iter().enumerate() {
        // Pairs share a row, so that both sides stay level when a line wraps.
        let pairs = hunk.left_lines.iter().zip(&hunk.right_lines);
        let rows = pairs.map(|(left, right)| {
            row()
                .w_full()
                .child(half(left))
                .child(el().w(1.0).fill(tok.card_fg.alpha(0.16)))
                .child(half(right))
        });
        body = body
            .child(hunk_header(&hunk.header, tok))
            .child(chunked(&format!("diff-split-{id}-{h}"), rows));
    }
    body
}
