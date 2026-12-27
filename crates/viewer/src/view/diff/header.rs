//! The bar above a diff: the file, how much changed, and the buttons.

use boxxy_themes::BoxxyTokens;
use rune::{Cursor, El, Span, col, el, rich, row, text};

use super::{Shown, diff_em};
use crate::diff::{DiffPayloadKind, PreparedDiff};
use crate::view::chrome::{button, icon_button};
use crate::view::{BlockId, ViewCx, ViewerAction};

const SQUARES: usize = 5;
/// Below this width the buttons go under the path.
const ONE_LINE_WIDTH: f32 = 560.0;

/// How many squares to color as added and as removed.
fn change_squares(added: usize, removed: usize) -> (usize, usize) {
    match (added, removed) {
        (0, 0) => (0, 0),
        (_, 0) => (SQUARES, 0),
        (0, _) => (0, SQUARES),
        _ => {
            let total = added + removed;
            let green = ((added * SQUARES + total / 2) / total).clamp(1, SQUARES - 1);
            (green, SQUARES - green)
        }
    }
}

impl<S: 'static> ViewCx<'_, S> {
    pub(super) fn diff_header(
        &self,
        id: &BlockId,
        diff: &PreparedDiff,
        shown: &Shown,
        width: f32,
    ) -> El {
        let tok = self.tok;
        let about = row()
            .grow(1.0)
            .min_w(0.0)
            .gap(8.0)
            .items_center()
            .child(boxxy_gpa::icon_el(
                "boxxy-document-edit-symbolic",
                15.0,
                tok.sidebar_fg.alpha(0.65),
            ))
            .child(self.diff_path(id, diff, shown.expanded))
            .child(badge(diff.kind, tok))
            .children(stats(diff, tok));
        let actions = self.diff_buttons(id, diff, shown);
        let bar = if width < ONE_LINE_WIDTH {
            col()
                .gap(6.0)
                .child(about.w_full())
                .child(actions.self_end())
        } else {
            row().gap(8.0).items_center().child(about).child(actions)
        };
        bar.key(format!("diff-header-{id}"))
            .w_full()
            .px(10.0)
            .py(6.0)
            .fill(tok.sidebar_bg)
    }

    /// The path, which opens and closes the diff.
    fn diff_path(&self, id: &BlockId, diff: &PreparedDiff, expanded: bool) -> El {
        let tok = self.tok;
        let (dir, path) = (diff.dir_prefix.len(), &diff.path);
        let name_start = path.len() - diff.filename.len().min(path.len());
        let dim = Span::new(0, dir.min(name_start)).color(tok.sidebar_fg.alpha(0.65));
        let toggle_id = id.clone();
        let label = rich(path, vec![dim, Span::new(name_start, path.len()).bold()])
            .key(format!("diff-path-{id}"))
            .truncate_middle()
            .grow(1.0)
            .hit_slop_xy(0.0, 3.0)
            .help(path.clone())
            .cursor(Cursor::Pointer)
            .font(tok.scaled(diff_em(0.95, 400.0).mono()))
            .color(tok.sidebar_fg);
        self.on_press(label, move || {
            ViewerAction::SetDiffExpanded(toggle_id.clone(), !expanded)
        })
    }

    fn diff_buttons(&self, id: &BlockId, diff: &PreparedDiff, shown: &Shown) -> El {
        let tok = self.tok;
        let mut out = row().gap(5.0).items_center();
        if diff.kind == DiffPayloadKind::Modified && shown.expanded {
            let compact = shown.compact;
            if compact {
                let open = shown.original_open;
                let (title, help) = if open {
                    ("Hide Original", "Hide the original file")
                } else {
                    ("Original", "Show the original file beside the changes")
                };
                let drawer_id = id.clone();
                out = out.child(self.on_press(
                    button(format!("diff-drawer-{id}"), help, title, tok).expanded(open),
                    move || ViewerAction::SetDiffOriginal(drawer_id.clone(), !open),
                ));
            }
            let help = if compact {
                "Show both columns"
            } else {
                "Show one column"
            };
            let mode_id = id.clone();
            out = out.child(self.on_press(
                icon_button(
                    format!("diff-mode-{id}"),
                    help,
                    "boxxy-split-horizontal-symbolic",
                    tok,
                ),
                move || ViewerAction::SetDiffCompact(mode_id.clone(), !compact),
            ));
        }
        if !diff.hunks.is_empty() {
            out = out.child(self.copy_button(
                id,
                format!("diff-copy-{id}"),
                "Copy unified diff patch",
                diff.unified_patch.as_str(),
            ));
        }
        let expanded = shown.expanded;
        let help = if expanded {
            "Collapse diff"
        } else {
            "Expand diff"
        };
        let expand_id = id.clone();
        out.child(
            self.on_press(
                icon_button(
                    format!("diff-expand-{id}"),
                    help,
                    "boxxy-expand-vertical-symbolic",
                    tok,
                )
                .expanded(expanded),
                move || ViewerAction::SetDiffExpanded(expand_id.clone(), !expanded),
            ),
        )
    }
}

fn badge(kind: DiffPayloadKind, tok: &BoxxyTokens) -> El {
    let (title, fill, color) = match kind {
        DiffPayloadKind::Modified => ("MODIFIED", tok.accent.alpha(0.18), tok.sidebar_fg),
        DiffPayloadKind::Created => ("NEW FILE", tok.success_bg.alpha(0.20), tok.success_text),
        DiffPayloadKind::Binary => ("BINARY", tok.sidebar_fg.alpha(0.14), tok.sidebar_fg),
        DiffPayloadKind::Unchanged => ("UNCHANGED", tok.sidebar_fg.alpha(0.14), tok.sidebar_fg),
    };
    el().px(7.0).py(2.0).radius(99.0).fill(fill).child(
        text(title)
            .font(tok.scaled(diff_em(0.70, 700.0)))
            .color(color),
    )
}

fn stats(diff: &PreparedDiff, tok: &BoxxyTokens) -> Option<El> {
    let (added, removed) = (diff.stats.added_lines, diff.stats.removed_lines);
    let modified = diff.kind == DiffPayloadKind::Modified;
    if !modified && diff.kind != DiffPayloadKind::Created {
        return None;
    }
    let count = |label: String, color| {
        text(label)
            .font(tok.scaled(diff_em(0.95, 700.0).mono()))
            .color(color)
    };
    let mut out = row()
        .gap(5.0)
        .items_center()
        .child(count(format!("+{added}"), tok.success_text));
    if modified || removed > 0 {
        out = out.child(count(format!("−{removed}"), tok.destructive_text));
    }
    let (green, red) = change_squares(added, removed);
    let squares = (0..SQUARES).map(|i| {
        el().size(7.0, 7.0).radius(2.0).fill(if i < green {
            tok.success_text
        } else if i < green + red {
            tok.destructive_text
        } else {
            tok.sidebar_fg.alpha(0.2)
        })
    });
    Some(out.child(row().gap(2.0).children(squares)))
}

#[cfg(test)]
mod tests {
    use super::change_squares;

    #[test]
    fn squares_show_both_sides_of_a_change() {
        assert_eq!(change_squares(0, 0), (0, 0));
        assert_eq!(change_squares(3, 0), (5, 0));
        assert_eq!(change_squares(1, 100), (1, 4));
        assert_eq!(change_squares(100, 1), (4, 1));
    }
}
