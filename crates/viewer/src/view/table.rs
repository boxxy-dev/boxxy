//! Native Rune GFM Table renderer with alternating row shading, embedded cell thumbnails,
//! and 1-click Copy TSV formatting.

use crate::parser::blocks::{TableAlignment, TableCell};
use crate::parser::markdown::strip_pango_markup;
use crate::view::chrome::{card, rule};
use crate::view::{BlockId, ViewCx};
use boxxy_themes::type_scale;
use rune::{El, TextStyle, col, el, row, text};

/// Formats a parsed Markdown table as clean tab-separated values (TSV) for 1-click Copy.
#[must_use]
pub fn format_table_tsv(headers: &[String], rows: &[Vec<TableCell>]) -> String {
    let mut out = String::new();
    if !headers.is_empty() {
        for (i, h) in headers.iter().enumerate() {
            if i > 0 {
                out.push('\t');
            }
            out.push_str(&strip_pango_markup(h, true));
        }
        out.push('\n');
    }
    for r in rows {
        for (i, cell) in r.iter().enumerate() {
            if i > 0 {
                out.push('\t');
            }
            out.push_str(&strip_pango_markup(&cell.markup, true));
        }
        out.push('\n');
    }
    out
}

impl<S: 'static> ViewCx<'_, S> {
    /// A GFM table in a card, with pictures in its cells and a button that copies it.
    pub(super) fn table(
        &self,
        id: &BlockId,
        alignments: &[TableAlignment],
        headers: &[String],
        rows: &[Vec<TableCell>],
    ) -> El {
        let tok = self.tok;
        let cols = headers
            .len()
            .max(rows.iter().map(Vec::len).max().unwrap_or(0))
            .max(1);
        let align = |c: usize, cell: El| match alignments.get(c) {
            Some(TableAlignment::Center) => cell.items_center(),
            Some(TableAlignment::Right) => cell.items_end(),
            _ => cell,
        };
        let toolbar = row()
            .w_full()
            .px(10.0)
            .py(5.0)
            .items_center()
            .justify_between()
            .fill(tok.sidebar_bg)
            .child(
                text(format!("Table · {cols} cols × {} rows", rows.len()))
                    .font(tok.scaled(type_scale::CAPTION))
                    .color(tok.sidebar_fg.alpha(0.8)),
            )
            .child(self.copy_button(
                id,
                format!("table-copy-{id}"),
                "Copy table to clipboard",
                format_table_tsv(headers, rows),
            ));
        let line = || row().w_full().px(8.0).py(6.0).gap(8.0);
        let mut content = col().child(toolbar).child(rule(tok));

        if !headers.is_empty() {
            let cells = (0..cols).map(|c| {
                let markup = headers.get(c).map_or("", String::as_str);
                align(c, col().grow(1.0).flex_basis(0.0).min_w(0.0))
                    .child(self.table_text(markup, type_scale::HEADING))
            });
            content = content
                .child(line().fill(tok.sidebar_bg.alpha(0.75)).children(cells))
                .child(rule(tok));
        }
        for (r, cells) in rows.iter().enumerate() {
            let mut body = line().key(format!("table-row-{id}-{r}"));
            if r % 2 == 1 {
                body = body.fill(tok.sidebar_bg.alpha(0.35));
            }
            for c in 0..cols {
                let mut cell_box = align(c, col().grow(1.0).flex_basis(0.0).min_w(0.0).gap(4.0));
                if let Some(cell) = cells.get(c) {
                    if !cell.markup.is_empty() {
                        cell_box = cell_box.child(self.table_text(&cell.markup, type_scale::BODY));
                    }
                    cell_box = cell_box.children(cell.images.iter().enumerate().filter_map(
                        |(i, image)| {
                            self.table_cell_image(format!("tbl-img-{id}-{r}-{c}-{i}"), image)
                        },
                    ));
                }
                body = body.child(cell_box);
            }
            if r > 0 {
                content = content.child(el().w_full().h(1.0).fill(tok.ink_border.alpha(0.22)));
            }
            content = content.child(body);
        }
        card(format!("table-card-{id}"), tok, content)
    }

    fn table_text(&self, markup: &str, font: TextStyle) -> El {
        self.rich_text(markup)
            .max_w_full()
            .font(self.tok.scaled(font))
            .color(self.tok.card_fg)
    }
}
