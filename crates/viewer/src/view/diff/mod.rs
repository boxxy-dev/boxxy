//! The diff card: two columns when there is room, else one with the original behind a button.

mod compact;
mod header;
mod split;

use boxxy_themes::{BoxxyTokens, type_scale};
use rune::{Color, El, Span, TextStyle, col, el, rich, row, text};

use super::chrome::{card, rule};
use super::{BlockId, ViewCx};
use crate::diff::{
    DiffPayloadKind, DiffRowTone, PreparedDiff, PreparedDiffLine, SPLIT_WIDTH_THRESHOLD,
    get_or_prepare_diff,
};
use crate::parser::blocks::GalleryItem;
use crate::parser::markdown::escape_pango;

/// `file_diff_compact` starts closed when it changes more lines than this.
const COLLAPSE_OVER_LINES: usize = 12;
/// Lines drawn as one group, so that groups off screen cost nothing to paint.
const CHUNK_LINES: usize = 50;

/// What the reader chose for one diff.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DiffUiState {
    pub expanded: Option<bool>,
    pub compact: Option<bool>,
    pub original_open: bool,
}

/// How a diff shows now.
struct Shown {
    expanded: bool,
    compact: bool,
    original_open: bool,
}

/// A size inside the diff card, whose own CSS sets `font-size: 1.05em`.
const fn diff_em(factor: f32, weight: f32) -> TextStyle {
    type_scale::em(1.05 * factor, weight)
}

fn starts_expanded(schema: &str, diff: &PreparedDiff) -> bool {
    match schema {
        "file_diff_collapsed" => false,
        "file_diff_compact" => {
            diff.stats.added_lines + diff.stats.removed_lines <= COLLAPSE_OVER_LINES
        }
        _ => true,
    }
}

impl<S: 'static> ViewCx<'_, S> {
    pub(super) fn diff_card(&self, id: &BlockId, schema: &str, payload: &str, width: f32) -> El {
        let tok = self.tok;
        let key = format!("diff-card-{id}");
        let Some(diff) = get_or_prepare_diff(payload, tok.card_is_dark) else {
            return card(key, tok, notice("Failed to render file diff.", tok));
        };
        let ui = self.state.ui.diffs.get(id).copied().unwrap_or_default();
        let shown = Shown {
            expanded: ui
                .expanded
                .unwrap_or_else(|| starts_expanded(schema, &diff)),
            compact: ui.compact.unwrap_or(width < SPLIT_WIDTH_THRESHOLD),
            original_open: ui.original_open,
        };
        let mut content = col().child(self.diff_header(id, &diff, &shown, width));
        if shown.expanded {
            content = content
                .child(rule(tok))
                .child(self.diff_body(id, &diff, &shown, width));
        }
        card(key, tok, content)
    }

    fn diff_body(&self, id: &BlockId, diff: &PreparedDiff, shown: &Shown, width: f32) -> El {
        let tok = self.tok;
        let body = match diff.kind {
            DiffPayloadKind::Binary if !diff.payload.preview_images.is_empty() => {
                let items: Vec<GalleryItem> = diff
                    .payload
                    .preview_images
                    .iter()
                    .map(|(label, path)| GalleryItem {
                        url: path.clone(),
                        title: label.clone(),
                        alt: label.clone(),
                        caption: Some(escape_pango(label)),
                    })
                    .collect();
                return el().w_full().px(12.0).py(10.0).child(self.gallery(
                    id,
                    &items,
                    width - 28.0,
                ));
            }
            DiffPayloadKind::Binary => {
                return notice(
                    "Binary or non-text file detected — line-by-line text diff skipped.",
                    tok,
                );
            }
            DiffPayloadKind::Unchanged => {
                return notice("No textual changes between original and new file.", tok);
            }
            DiffPayloadKind::Created => compact::created(id, diff, tok),
            DiffPayloadKind::Modified if shown.compact => {
                compact::unified(id, diff, shown.original_open, width, tok)
            }
            DiffPayloadKind::Modified => split::split(id, diff, tok),
        };
        if diff.stats.omitted_lines == 0 {
            return body;
        }
        let omitted = format!(
            "⋯ {} additional lines omitted for responsiveness ⋯",
            diff.stats.omitted_lines
        );
        col()
            .w_full()
            .child(body)
            .child(el().w_full().h(1.0).fill(tok.card_fg.alpha(0.18)))
            .child(
                el().w_full().px(12.0).py(8.0).center().child(
                    text(omitted)
                        .font(tok.scaled(type_scale::CAPTION))
                        .color(tok.card_fg.alpha(0.65)),
                ),
            )
    }
}

fn notice(message: &str, tok: &BoxxyTokens) -> El {
    el().w_full().px(14.0).py(12.0).child(
        text(message)
            .max_w_full()
            .font(tok.scaled(type_scale::BODY))
            .color(tok.card_fg.alpha(0.65)),
    )
}

/// The `@@` line above the lines of a hunk.
fn hunk_header(header: &str, tok: &BoxxyTokens) -> El {
    el().w_full()
        .px(10.0)
        .py(3.0)
        .fill(tok.secondary_subtle)
        .child(
            text(header)
                .shrink()
                .truncate()
                .font(tok.scaled(diff_em(0.82, 400.0).mono()))
                .color(tok.secondary_readable),
        )
}

/// Stacks `lines` in groups of [`CHUNK_LINES`].
fn chunked(key: &str, lines: impl IntoIterator<Item = El>) -> El {
    let mut lines = lines.into_iter().peekable();
    let mut out = col().key(key.to_string()).w_full();
    let mut chunk = 0;
    while lines.peek().is_some() {
        out = out.child(
            col()
                .key(format!("{key}-{chunk}"))
                .w_full()
                .children(lines.by_ref().take(CHUNK_LINES)),
        );
        chunk += 1;
    }
    out
}

fn tone_bg(tone: DiffRowTone, tok: &BoxxyTokens) -> Color {
    let dark = tok.card_is_dark;
    match tone {
        DiffRowTone::Insert => tok.success_bg.alpha(if dark { 0.18 } else { 0.14 }),
        DiffRowTone::Delete => tok.destructive_bg.alpha(if dark { 0.20 } else { 0.14 }),
        DiffRowTone::Empty => tok.sidebar_bg.alpha(0.45),
        DiffRowTone::Context => Color::TRANSPARENT,
    }
}

fn tone_emphasis_bg(tone: DiffRowTone, tok: &BoxxyTokens) -> Color {
    match tone {
        DiffRowTone::Insert => tok.success_bg.alpha(0.38),
        DiffRowTone::Delete => tok.destructive_bg.alpha(0.38),
        DiffRowTone::Context | DiffRowTone::Empty => tok.highlight_subtle,
    }
}

/// One line: its number, a sign, and the text, which wraps.
fn line_row(line: &PreparedDiffLine, tok: &BoxxyTokens) -> El {
    let (sign, sign_color) = match line.tone {
        DiffRowTone::Insert => ("+", tok.success_text),
        DiffRowTone::Delete => ("−", tok.destructive_text),
        DiffRowTone::Context | DiffRowTone::Empty => (" ", tok.card_fg.alpha(0.45)),
    };
    let number = line
        .line_no
        .map_or_else(|| "   ".to_string(), |n| format!("{n:>3}"));
    let emphasis = tone_emphasis_bg(line.tone, tok);
    let spans = line
        .syntax_spans
        .iter()
        .map(|s| Span::new(s.start_byte as usize, s.end_byte as usize).color(s.color()))
        .chain(
            line.emphasis_ranges
                .iter()
                .map(|&(s, e)| Span::new(s as usize, e as usize).bg(emphasis, 1.0)),
        )
        .collect::<Vec<_>>();
    let font = |weight| tok.scaled(diff_em(1.0, weight).mono().lh(21.0));
    let content = if line.text.is_empty() {
        " "
    } else {
        &line.text
    };
    row()
        .w_full()
        .px(6.0)
        .py(1.0)
        .gap(6.0)
        .fill(tone_bg(line.tone, tok))
        .child(
            text(number)
                .font(font(400.0))
                .color(tok.card_fg.alpha(0.48)),
        )
        .child(text(sign).font(font(700.0)).color(sign_color))
        .child(
            rich(content, spans)
                .grow(1.0)
                .flex_basis(0.0)
                .min_w(0.0)
                .font(font(400.0))
                .color(tok.card_fg),
        )
}
