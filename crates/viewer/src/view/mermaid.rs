//! Native GPU Mermaid diagram renderer (`rune-mermaid`) styled with `BoxxyTokens`.

use crate::view::chrome::{card, rule};
use crate::view::{BlockId, ViewCx};
use boxxy_themes::{BoxxyTokens, type_scale};
use rune::{El, col, el, row, text};
use rune_mermaid::{DiagramStyle, Hover, SkippedStatement};

/// More lines than these are only counted.
const SKIPPED_SHOWN: usize = 3;

/// Builds a `rune_mermaid::DiagramStyle` harmonized with Boxxy's active theme tokens.
#[must_use]
pub fn boxxy_mermaid_style(tok: &BoxxyTokens, max_width: f32) -> DiagramStyle {
    let mut style = DiagramStyle::neutral(tok.card_is_dark);
    style.text = tok.card_fg;
    style.muted = tok.card_fg.alpha(0.68);
    style.surface = tok.card_bg;
    style.surface_border = tok.ink_border;
    style.node_fill = tok.sidebar_bg;
    style.node_border = tok.ink_border;
    style.line = tok.card_fg.alpha(0.72);
    style.cluster_fill = tok.secondary_subtle;
    style.note_fill = tok.highlight_subtle;
    style.note_border = tok.highlight;
    style.max_width = (max_width - 28.0).clamp(240.0, 960.0);
    style
}

impl<S: 'static> ViewCx<'_, S> {
    /// Draws a `mermaid` fence, or shows its source while it cannot be drawn.
    pub(super) fn mermaid_block(&self, id: &BlockId, source: &str, max_width: f32) -> El {
        let tok = self.tok;
        let style = boxxy_mermaid_style(tok, max_width);
        let rendered = if self.state.is_streaming {
            rune_mermaid::render_streaming(source, &style, Hover::Edges, tok.accent)
        } else {
            rune_mermaid::render_with_hover(source, &style, Hover::Edges, tok.accent)
        };
        let Some(diagram) = rendered else {
            return self.code_block(id, "mermaid", source);
        };
        let header = row()
            .w_full()
            .px(10.0)
            .py(5.0)
            .items_center()
            .justify_between()
            .fill(tok.sidebar_bg)
            .child(
                text("mermaid · diagram")
                    .font(tok.scaled(type_scale::em(0.72, 600.0).mono()))
                    .color(tok.highlight_readable),
            )
            .child(self.copy_button(
                id,
                format!("mermaid-copy-{id}"),
                "Copy Mermaid source",
                source,
            ));
        // The last line of a diagram that is still being written is often incomplete.
        let skipped = if self.state.is_streaming {
            Vec::new()
        } else {
            rune_mermaid::skipped_statements_with(source, &style)
        };
        let mut content = col().child(header).child(rule(tok)).child(
            el().w_full()
                .px(10.0)
                .py(10.0)
                .items_center()
                .child(diagram),
        );
        if !skipped.is_empty() {
            content = content
                .child(rule(tok))
                .child(skipped_note(id, &skipped, tok));
        }
        card(format!("mermaid-card-{id}"), tok, content)
    }
}

/// Says which lines of the source the diagram is missing.
fn skipped_note(id: &BlockId, skipped: &[SkippedStatement], tok: &BoxxyTokens) -> El {
    let title = match skipped.len() {
        1 => "1 line could not be read and is not in the diagram:".to_string(),
        n => format!("{n} lines could not be read and are not in the diagram:"),
    };
    let more = skipped.len().saturating_sub(SKIPPED_SHOWN);
    col()
        .key(format!("mermaid-skipped-{id}"))
        .w_full()
        .px(10.0)
        .py(6.0)
        .gap(2.0)
        .child(
            text(title)
                .shrink()
                .wrap()
                .font(tok.scaled(type_scale::CAPTION_HEADING))
                .color(tok.warning_text),
        )
        .children(skipped.iter().take(SKIPPED_SHOWN).map(|s| {
            text(format!("Line {}: {}", s.line, s.statement))
                .shrink()
                .truncate()
                .font(tok.scaled(type_scale::CAPTION.mono()))
                .color(tok.card_fg.alpha(0.68))
        }))
        .children((more > 0).then(|| {
            text(format!("and {more} more"))
                .font(tok.scaled(type_scale::CAPTION))
                .color(tok.card_fg.alpha(0.68))
        }))
}
