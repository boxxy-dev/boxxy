//! Native Rune fenced `CodeBlock` renderer powered by `rune-highlights`.

use crate::highlight::{
    AUTO_COLLAPSE_CODE_LINES, CODE_CHUNK_LINES, VIRTUALIZE_LINE_THRESHOLD,
    always_expand_code_blocks, get_or_highlight_code, is_shell_language,
    strip_trailing_fence_newline,
};
use crate::view::chrome::{button, card, rule};
use crate::view::{BlockId, ViewCx, ViewerAction};
use boxxy_themes::{BoxxyTokens, type_scale};
use rune::{El, Span, col, el, rich, row, text};

impl<S: 'static> ViewCx<'_, S> {
    /// A fenced code block: a bar when collapsed, else a header above the highlighted text.
    /// Finished blocks of more than [`AUTO_COLLAPSE_CODE_LINES`] lines start collapsed.
    pub(super) fn code_block(&self, id: &BlockId, lang: &str, raw_code: &str) -> El {
        let tok = self.tok;
        let display_code = strip_trailing_fence_newline(raw_code);
        let highlighted = get_or_highlight_code(lang, display_code, tok.card_is_dark);
        let line_count = highlighted.line_count(display_code.is_empty());
        let is_shell = is_shell_language(lang);
        let starts_collapsed = !self.state.is_streaming
            && !always_expand_code_blocks()
            && line_count > AUTO_COLLAPSE_CODE_LINES;
        let collapsed = self
            .state
            .ui
            .code
            .get(id)
            .copied()
            .unwrap_or(starts_collapsed);

        let title = if collapsed { "Expand" } else { "Collapse" };
        let toggle_id = id.clone();
        let toggle = self.on_press(
            button(
                format!("code-toggle-{id}"),
                &format!("{title} code block"),
                title,
                tok,
            )
            .expanded(!collapsed),
            move || ViewerAction::SetCodeCollapsed(toggle_id.clone(), !collapsed),
        );
        let copy = self.copy_button(id, format!("code-copy-{id}"), "Copy code", raw_code);
        let header = row()
            .key(format!("code-header-{id}"))
            .w_full()
            .px(10.0)
            .py(5.0)
            .gap(8.0)
            .items_center()
            .justify_between()
            .fill(if collapsed {
                tok.card_bg
            } else {
                tok.sidebar_bg
            })
            .child(
                row()
                    .shrink()
                    .min_w(0.0)
                    .gap(6.0)
                    .items_center()
                    .child(
                        text(if lang.is_empty() { "plain" } else { lang })
                            .shrink()
                            .truncate()
                            .font(tok.scaled(type_scale::em(0.72, 600.0).mono()))
                            .color(if is_shell {
                                tok.card_fg.alpha(0.75)
                            } else {
                                tok.secondary_readable
                            }),
                    )
                    .child(
                        text(format!(
                            "· {line_count} {}",
                            if line_count == 1 { "line" } else { "lines" }
                        ))
                        .font(tok.scaled(type_scale::CAPTION))
                        .color(tok.card_fg.alpha(0.6)),
                    ),
            )
            .child(row().gap(6.0).items_center().child(toggle).child(copy));

        let mut content = col().child(header);
        if !collapsed {
            content = content.child(rule(tok)).child(build_code_chunks(
                id,
                display_code,
                &highlighted,
                line_count,
                is_shell,
                tok,
            ));
        }
        card(format!("code-block-{id}"), tok, content)
    }
}

fn build_code_chunks(
    id: &BlockId,
    display_code: &str,
    highlighted: &crate::highlight::HighlightedCode,
    line_count: usize,
    is_shell: bool,
    tok: &BoxxyTokens,
) -> El {
    let mono_style = type_scale::BODY.mono().lh(21.0);
    let fg = if is_shell {
        tok.card_fg.alpha(0.92)
    } else {
        tok.card_fg
    };

    if line_count <= VIRTUALIZE_LINE_THRESHOLD {
        let spans = spans_for_range(highlighted, 0, display_code.len());
        return el()
            .key(format!("code-body-{id}"))
            .w_full()
            .px(12.0)
            .py(10.0)
            .child(
                rich(display_code, spans)
                    .selectable(true)
                    .w_full()
                    .font(tok.scaled(mono_style))
                    .color(fg),
            );
    }

    let mut chunk_col = col()
        .key(format!("code-chunks-{id}"))
        .w_full()
        .px(12.0)
        .py(10.0);

    let mut start_line = 0;
    let mut chunk_idx = 0;
    while start_line < line_count {
        let end_line = (start_line + CODE_CHUNK_LINES).min(line_count);
        let (b_start, b_end) = highlighted.line_byte_range(display_code, start_line, end_line);
        let slice = &display_code[b_start..b_end];
        let spans = spans_for_range(highlighted, b_start, b_end);
        chunk_col = chunk_col.child(
            rich(slice, spans)
                .key(format!("code-chunk-{id}-{chunk_idx}"))
                .selectable(true)
                .w_full()
                .font(tok.scaled(mono_style))
                .color(fg),
        );
        start_line = end_line;
        chunk_idx += 1;
    }

    chunk_col
}

fn spans_for_range(
    highlighted: &crate::highlight::HighlightedCode,
    byte_start: usize,
    byte_end: usize,
) -> Vec<Span> {
    if highlighted.spans.is_empty() || byte_start >= byte_end {
        return Vec::new();
    }
    let mut out = Vec::new();
    for sp in &highlighted.spans {
        let s = sp.start_byte as usize;
        let e = sp.end_byte as usize;
        if e <= byte_start {
            continue;
        }
        if s >= byte_end {
            break;
        }
        let rel_s = s.saturating_sub(byte_start);
        let rel_e = e.min(byte_end).saturating_sub(byte_start);
        if rel_e > rel_s {
            out.push(Span::new(rel_s, rel_e).color(sp.color()));
        }
    }
    out
}
