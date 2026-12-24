//! Streaming-resilient CommonMark/GFM parser producing `Vec<ContentBlock>`.

use super::blocks::{ContentBlock, GalleryItem, ListItem, TableAlignment, TableCell};
use super::gallery::{coalesce_image_galleries, may_have_gallery_candidates};
use pulldown_cmark::{Alignment, CodeBlockKind, Event, Parser, Tag, TagEnd};

/// Appends `text` to `out`, escaping `&`, `<`, and `>` for inline markup body text.
pub fn write_escaped_pango(out: &mut String, text: &str) {
    let bytes = text.as_bytes();
    let mut last = 0;
    for (i, &b) in bytes.iter().enumerate() {
        let replacement = match b {
            b'&' => "&amp;",
            b'<' => "&lt;",
            b'>' => "&gt;",
            _ => continue,
        };
        if last < i {
            out.push_str(&text[last..i]);
        }
        out.push_str(replacement);
        last = i + 1;
    }
    if last < text.len() {
        out.push_str(&text[last..]);
    }
}

/// Escapes text for safe inclusion in inline markup body text.
#[must_use]
pub fn escape_pango(text: &str) -> String {
    if !text
        .as_bytes()
        .iter()
        .any(|&b| matches!(b, b'&' | b'<' | b'>'))
    {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len() + 16);
    write_escaped_pango(&mut out, text);
    out
}

/// Appends `text` to `out`, escaping XML attribute special characters for double-quoted attributes.
pub fn write_escaped_pango_attr(out: &mut String, text: &str) {
    let bytes = text.as_bytes();
    let mut last = 0;
    for (i, &b) in bytes.iter().enumerate() {
        let replacement = match b {
            b'&' => "&amp;",
            b'<' => "&lt;",
            b'>' => "&gt;",
            b'"' => "&quot;",
            b'\'' => "&apos;",
            _ => continue,
        };
        if last < i {
            out.push_str(&text[last..i]);
        }
        out.push_str(replacement);
        last = i + 1;
    }
    if last < text.len() {
        out.push_str(&text[last..]);
    }
}

/// Escapes text for safe inclusion inside a double-quoted XML attribute (e.g. `href="..."`).
#[must_use]
pub fn escape_pango_attr(text: &str) -> String {
    if !text
        .as_bytes()
        .iter()
        .any(|&b| matches!(b, b'&' | b'<' | b'>' | b'"' | b'\''))
    {
        return text.to_string();
    }
    let mut out = String::with_capacity(text.len() + 16);
    write_escaped_pango_attr(&mut out, text);
    out
}

/// Strips inline XML tags and decodes character entities in a single pass.
/// When `newlines_as_spaces` is true, `\n` outside tags is converted to `' '` (for TSV export).
#[must_use]
pub fn strip_pango_markup(markup: &str, newlines_as_spaces: bool) -> String {
    let mut out = String::with_capacity(markup.len());
    let bytes = markup.as_bytes();
    let mut i = 0;
    let mut in_tag = false;

    while i < bytes.len() {
        let b = bytes[i];
        if in_tag {
            if b == b'>' {
                in_tag = false;
            }
            i += 1;
            continue;
        }

        match b {
            b'<' => {
                in_tag = true;
                i += 1;
            }
            b'\n' if newlines_as_spaces => {
                out.push(' ');
                i += 1;
            }
            b'&' => {
                let rest = &markup[i..];
                if rest.starts_with("&amp;") {
                    out.push('&');
                    i += 5;
                } else if rest.starts_with("&lt;") {
                    out.push('<');
                    i += 4;
                } else if rest.starts_with("&gt;") {
                    out.push('>');
                    i += 4;
                } else if rest.starts_with("&quot;") {
                    out.push('"');
                    i += 6;
                } else if rest.starts_with("&apos;") {
                    out.push('\'');
                    i += 6;
                } else if rest.starts_with("&#39;") {
                    out.push('\'');
                    i += 5;
                } else {
                    out.push('&');
                    i += 1;
                }
            }
            _ => {
                let start = i;
                i += 1;
                while i < bytes.len() {
                    let nb = bytes[i];
                    if nb == b'<' || nb == b'&' || (newlines_as_spaces && nb == b'\n') {
                        break;
                    }
                    i += 1;
                }
                out.push_str(&markup[start..i]);
            }
        }
    }

    out
}

/// Normalizes a fenced code block's info string:
/// extracts the first word (delimited by whitespace, `,`, `{`, or `:`), strips optional
/// Pandoc/Quarto `.` class prefixes, and lowercases ASCII.
#[must_use]
pub fn normalize_fence_language(info: &str) -> String {
    let trimmed = info.trim().trim_start_matches('{').trim_start_matches('.');
    let token = trimmed
        .split(|c: char| c.is_ascii_whitespace() || matches!(c, ',' | '{' | '}' | ':' | ';'))
        .next()
        .unwrap_or_default();
    token
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '#' | '.' | '-'))
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

#[derive(Debug, Clone)]
enum InlineStyle {
    Strong,
    Emphasis,
    Strikethrough,
    Link(String),
}

impl InlineStyle {
    fn write_open(&self, out: &mut String) {
        match self {
            Self::Strong => out.push_str("<b>"),
            Self::Emphasis => out.push_str("<i>"),
            Self::Strikethrough => out.push_str("<s>"),
            Self::Link(escaped_url) => {
                out.push_str("<a href=\"");
                out.push_str(escaped_url);
                out.push_str("\">");
            }
        }
    }

    const fn close_tag(&self) -> &'static str {
        match self {
            Self::Strong => "</b>",
            Self::Emphasis => "</i>",
            Self::Strikethrough => "</s>",
            Self::Link(_) => "</a>",
        }
    }
}

#[derive(Debug)]
enum ParseContainer {
    List {
        ordered: bool,
        start: u64,
        items: Vec<ListItem>,
    },
    Item {
        blocks: Vec<ContentBlock>,
        checked: Option<bool>,
    },
    Paragraph(String, bool),
    Heading(u8, String),
    BlockQuote {
        blocks: Vec<ContentBlock>,
    },
    CodeBlock(String, String),
    Image {
        url: String,
        title: String,
        alt: String,
    },
    Table {
        alignments: Vec<TableAlignment>,
        headers: Vec<String>,
        rows: Vec<Vec<TableCell>>,
        in_head: bool,
        current_row: Vec<TableCell>,
    },
    TableCell {
        markup: String,
        images: Vec<GalleryItem>,
    },
}

/// Parses a Markdown string into a sequence of `ContentBlock`s, including GFM tables,
/// clickable links, nested blockquotes, and automatic multi-image gallery coalescing.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn parse_markdown(input: &str) -> Vec<ContentBlock> {
    let parser = Parser::new_ext(input, pulldown_cmark::Options::all());

    let mut root_blocks = Vec::new();
    let mut stack: Vec<ParseContainer> = Vec::new();
    let mut inline_styles: Vec<InlineStyle> = Vec::new();

    for event in parser {
        match event {
            Event::Start(tag) => {
                if is_block_tag(&tag) {
                    maybe_close_implicit_paragraph(&mut stack, &inline_styles, &mut root_blocks);
                }
                match tag {
                    Tag::Paragraph => {
                        stack.push(ParseContainer::Paragraph(String::new(), false));
                    }
                    Tag::Heading { level, .. } => {
                        stack.push(ParseContainer::Heading(level as u8, String::new()));
                    }
                    Tag::BlockQuote(_) => {
                        stack.push(ParseContainer::BlockQuote { blocks: Vec::new() });
                    }
                    Tag::CodeBlock(kind) => {
                        let lang = if let CodeBlockKind::Fenced(info) = kind {
                            normalize_fence_language(&info)
                        } else {
                            String::new()
                        };
                        stack.push(ParseContainer::CodeBlock(lang, String::new()));
                    }
                    Tag::List(first_item_number) => stack.push(ParseContainer::List {
                        ordered: first_item_number.is_some(),
                        start: first_item_number.unwrap_or(1),
                        items: Vec::new(),
                    }),
                    Tag::Item => stack.push(ParseContainer::Item {
                        blocks: Vec::new(),
                        checked: None,
                    }),
                    Tag::Image {
                        dest_url, title, ..
                    } => {
                        flush_non_empty_top_paragraph(&mut stack, &inline_styles, &mut root_blocks);
                        stack.push(ParseContainer::Image {
                            url: dest_url.into_string(),
                            title: title.into_string(),
                            alt: String::new(),
                        });
                    }
                    Tag::Table(alignments) => {
                        let mapped = alignments
                            .into_iter()
                            .map(|a| match a {
                                Alignment::None => TableAlignment::None,
                                Alignment::Left => TableAlignment::Left,
                                Alignment::Center => TableAlignment::Center,
                                Alignment::Right => TableAlignment::Right,
                            })
                            .collect();
                        stack.push(ParseContainer::Table {
                            alignments: mapped,
                            headers: Vec::new(),
                            rows: Vec::new(),
                            in_head: false,
                            current_row: Vec::new(),
                        });
                    }
                    Tag::TableHead => {
                        if let Some(ParseContainer::Table {
                            in_head,
                            current_row,
                            ..
                        }) = find_enclosing_table(&mut stack)
                        {
                            *in_head = true;
                            current_row.clear();
                        }
                    }
                    Tag::TableRow => {
                        if let Some(ParseContainer::Table {
                            in_head,
                            current_row,
                            ..
                        }) = find_enclosing_table(&mut stack)
                        {
                            *in_head = false;
                            current_row.clear();
                        }
                    }
                    Tag::TableCell => {
                        stack.push(ParseContainer::TableCell {
                            markup: String::new(),
                            images: Vec::new(),
                        });
                    }
                    Tag::Strong if !is_in_image(&stack) => {
                        let style = InlineStyle::Strong;
                        append_inline_open(&mut stack, &inline_styles, &style);
                        inline_styles.push(style);
                    }
                    Tag::Emphasis if !is_in_image(&stack) => {
                        let style = InlineStyle::Emphasis;
                        append_inline_open(&mut stack, &inline_styles, &style);
                        inline_styles.push(style);
                    }
                    Tag::Strikethrough if !is_in_image(&stack) => {
                        let style = InlineStyle::Strikethrough;
                        append_inline_open(&mut stack, &inline_styles, &style);
                        inline_styles.push(style);
                    }
                    Tag::Link { dest_url, .. } if !is_in_image(&stack) => {
                        let escaped_url = escape_pango_attr(&dest_url);
                        let style = InlineStyle::Link(escaped_url);
                        append_inline_open(&mut stack, &inline_styles, &style);
                        inline_styles.push(style);
                    }
                    _ => {}
                }
            }
            Event::End(tag) => {
                if matches!(tag, TagEnd::Item | TagEnd::List(_) | TagEnd::BlockQuote(_)) {
                    maybe_close_implicit_paragraph(&mut stack, &inline_styles, &mut root_blocks);
                }

                match tag {
                    TagEnd::TableCell => {
                        if let Some(ParseContainer::TableCell { mut markup, images }) = stack.pop()
                            && let Some(ParseContainer::Table { current_row, .. }) =
                                find_enclosing_table(&mut stack)
                        {
                            close_inline_tags(&mut markup, &inline_styles);
                            inline_styles.clear();
                            let cleaned = if has_visible_text_outside_tags(&markup) {
                                markup.trim().to_string()
                            } else {
                                String::new()
                            };
                            current_row.push(TableCell {
                                markup: cleaned,
                                images,
                            });
                        }
                    }
                    TagEnd::TableHead => {
                        if let Some(ParseContainer::Table {
                            headers,
                            in_head,
                            current_row,
                            ..
                        }) = find_enclosing_table(&mut stack)
                        {
                            *headers = std::mem::take(current_row)
                                .into_iter()
                                .map(|c| c.markup)
                                .collect();
                            *in_head = false;
                        }
                    }
                    TagEnd::TableRow => {
                        if let Some(ParseContainer::Table {
                            rows, current_row, ..
                        }) = find_enclosing_table(&mut stack)
                        {
                            let row = std::mem::take(current_row);
                            if !row.is_empty() {
                                rows.push(row);
                            }
                        }
                    }
                    _ if is_block_tag_end(&tag) => {
                        if let Some(container) = stack.pop() {
                            let block = match (tag, container) {
                                (TagEnd::Paragraph, ParseContainer::Paragraph(mut markup, _)) => {
                                    close_inline_tags(&mut markup, &inline_styles);
                                    inline_styles.clear();
                                    finalize_paragraph(markup)
                                }
                                (
                                    TagEnd::Heading(_),
                                    ParseContainer::Heading(level, mut markup),
                                ) => {
                                    close_inline_tags(&mut markup, &inline_styles);
                                    inline_styles.clear();
                                    Some(ContentBlock::Heading { level, markup })
                                }
                                (TagEnd::BlockQuote(_), ParseContainer::BlockQuote { blocks }) => {
                                    if blocks.is_empty() {
                                        None
                                    } else {
                                        Some(ContentBlock::Blockquote(blocks))
                                    }
                                }
                                (TagEnd::CodeBlock, ParseContainer::CodeBlock(lang, code)) => {
                                    Some(ContentBlock::Code { lang, code })
                                }
                                (TagEnd::Item, ParseContainer::Item { blocks, checked }) => {
                                    if let Some(ParseContainer::List { items, .. }) =
                                        stack.last_mut()
                                    {
                                        items.push(ListItem { blocks, checked });
                                    }
                                    None
                                }
                                (
                                    TagEnd::List(_),
                                    ParseContainer::List {
                                        ordered,
                                        start,
                                        items,
                                    },
                                ) => Some(ContentBlock::List {
                                    ordered,
                                    start,
                                    items,
                                }),
                                (TagEnd::Image, ParseContainer::Image { url, title, alt }) => {
                                    if let Some(ParseContainer::TableCell { images, .. }) =
                                        find_enclosing_table_cell(&mut stack)
                                    {
                                        images.push(GalleryItem {
                                            url,
                                            title,
                                            alt,
                                            caption: None,
                                        });
                                        None
                                    } else {
                                        Some(ContentBlock::Image { url, title, alt })
                                    }
                                }
                                (
                                    TagEnd::Table,
                                    ParseContainer::Table {
                                        alignments,
                                        headers,
                                        rows,
                                        ..
                                    },
                                ) => Some(ContentBlock::Table {
                                    alignments,
                                    headers,
                                    rows,
                                }),
                                _ => None,
                            };

                            if let Some(b) = block {
                                push_block(&mut root_blocks, &mut stack, b);
                            }
                        }
                    }
                    TagEnd::Strong
                        if !is_in_image(&stack)
                            && pop_matching_inline(&mut inline_styles, InlineKind::Strong) =>
                    {
                        append_inline_close(&mut stack, "</b>");
                    }
                    TagEnd::Emphasis
                        if !is_in_image(&stack)
                            && pop_matching_inline(&mut inline_styles, InlineKind::Emphasis) =>
                    {
                        append_inline_close(&mut stack, "</i>");
                    }
                    TagEnd::Strikethrough
                        if !is_in_image(&stack)
                            && pop_matching_inline(
                                &mut inline_styles,
                                InlineKind::Strikethrough,
                            ) =>
                    {
                        append_inline_close(&mut stack, "</s>");
                    }
                    TagEnd::Link
                        if !is_in_image(&stack)
                            && pop_matching_inline(&mut inline_styles, InlineKind::Link) =>
                    {
                        append_inline_close(&mut stack, "</a>");
                    }
                    _ => {}
                }
            }
            Event::Text(t) => {
                if is_in_code_block(&stack) || is_in_image(&stack) {
                    append_raw_text(&mut stack, &inline_styles, &t);
                } else {
                    append_escaped_text(&mut stack, &inline_styles, &t);
                }
            }
            Event::Code(c) => {
                if is_in_image(&stack) {
                    append_raw_text(&mut stack, &inline_styles, &c);
                } else {
                    append_inline_code(&mut stack, &inline_styles, &c);
                }
            }
            Event::SoftBreak => {
                if is_in_table_cell(&stack) {
                    append_raw_text(&mut stack, &inline_styles, " ");
                } else {
                    append_raw_text(&mut stack, &inline_styles, "\n");
                }
            }
            Event::HardBreak => {
                append_raw_text(&mut stack, &inline_styles, "\n");
            }
            Event::Rule => {
                maybe_close_implicit_paragraph(&mut stack, &inline_styles, &mut root_blocks);
                push_block(&mut root_blocks, &mut stack, ContentBlock::Rule);
            }
            Event::TaskListMarker(checked) => {
                if let Some(ParseContainer::Item { checked: c, .. }) = stack.last_mut() {
                    *c = Some(checked);
                }
            }
            Event::Html(html) | Event::InlineHtml(html) => {
                if is_html_line_break(&html) {
                    append_raw_text(&mut stack, &inline_styles, "\n");
                } else {
                    append_escaped_text(&mut stack, &inline_styles, &html);
                }
            }
            _ => {}
        }
    }

    // Flush unfinished containers for streaming support (closing any open inline tags)
    while let Some(container) = stack.pop() {
        let block = match container {
            ParseContainer::Paragraph(mut markup, _) => {
                close_inline_tags(&mut markup, &inline_styles);
                inline_styles.clear();
                finalize_paragraph(markup)
            }
            ParseContainer::Heading(level, mut markup) => {
                close_inline_tags(&mut markup, &inline_styles);
                inline_styles.clear();
                Some(ContentBlock::Heading { level, markup })
            }
            ParseContainer::BlockQuote { blocks } => {
                if blocks.is_empty() {
                    None
                } else {
                    Some(ContentBlock::Blockquote(blocks))
                }
            }
            ParseContainer::CodeBlock(lang, code) => Some(ContentBlock::Code { lang, code }),
            ParseContainer::Item { blocks, checked } => {
                if let Some(ParseContainer::List { items, .. }) = stack.last_mut() {
                    items.push(ListItem { blocks, checked });
                }
                None
            }
            ParseContainer::List {
                ordered,
                start,
                items,
            } => Some(ContentBlock::List {
                ordered,
                start,
                items,
            }),
            ParseContainer::Image { url, title, alt } => {
                if let Some(ParseContainer::TableCell { images, .. }) =
                    find_enclosing_table_cell(&mut stack)
                {
                    images.push(GalleryItem {
                        url,
                        title,
                        alt,
                        caption: None,
                    });
                    None
                } else {
                    Some(ContentBlock::Image { url, title, alt })
                }
            }
            ParseContainer::TableCell { mut markup, images } => {
                close_inline_tags(&mut markup, &inline_styles);
                inline_styles.clear();
                if let Some(ParseContainer::Table { current_row, .. }) =
                    find_enclosing_table(&mut stack)
                {
                    let cleaned = if has_visible_text_outside_tags(&markup) {
                        markup.trim().to_string()
                    } else {
                        String::new()
                    };
                    current_row.push(TableCell {
                        markup: cleaned,
                        images,
                    });
                }
                None
            }
            ParseContainer::Table {
                alignments,
                mut headers,
                mut rows,
                in_head,
                current_row,
            } => {
                if !current_row.is_empty() {
                    if in_head && headers.is_empty() {
                        headers = current_row.into_iter().map(|c| c.markup).collect();
                    } else {
                        rows.push(current_row);
                    }
                }
                Some(ContentBlock::Table {
                    alignments,
                    headers,
                    rows,
                })
            }
        };

        if let Some(b) = block {
            push_block(&mut root_blocks, &mut stack, b);
        }
    }

    if !may_have_gallery_candidates(&root_blocks) {
        return root_blocks;
    }

    coalesce_image_galleries(root_blocks)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InlineKind {
    Strong,
    Emphasis,
    Strikethrough,
    Link,
}

fn pop_matching_inline(styles: &mut Vec<InlineStyle>, expected: InlineKind) -> bool {
    let matches_kind = |s: &InlineStyle| {
        matches!(
            (s, expected),
            (InlineStyle::Strong, InlineKind::Strong)
                | (InlineStyle::Emphasis, InlineKind::Emphasis)
                | (InlineStyle::Strikethrough, InlineKind::Strikethrough)
                | (InlineStyle::Link(_), InlineKind::Link)
        )
    };
    if let Some(pos) = styles.iter().rposition(matches_kind) {
        styles.remove(pos);
        true
    } else {
        false
    }
}

fn close_inline_tags(out: &mut String, styles: &[InlineStyle]) {
    for style in styles.iter().rev() {
        out.push_str(style.close_tag());
    }
}

fn reopen_inline_tags(styles: &[InlineStyle]) -> String {
    if styles.is_empty() {
        return String::new();
    }
    let mut out = String::with_capacity(styles.len() * 8);
    for style in styles {
        style.write_open(&mut out);
    }
    out
}

fn has_visible_text_outside_tags(markup: &str) -> bool {
    let mut in_tag = false;
    for ch in markup.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag && !ch.is_whitespace() => return true,
            _ => {}
        }
    }
    false
}

fn finalize_paragraph(markup: String) -> Option<ContentBlock> {
    if !has_visible_text_outside_tags(&markup) {
        return None;
    }
    let trimmed = markup.trim();
    if trimmed.len() == markup.len() {
        Some(ContentBlock::Paragraph(markup))
    } else {
        Some(ContentBlock::Paragraph(trimmed.to_string()))
    }
}

fn is_html_line_break(html: &str) -> bool {
    let trimmed = html.trim();
    trimmed.eq_ignore_ascii_case("<br>")
        || trimmed.eq_ignore_ascii_case("<br/>")
        || trimmed.eq_ignore_ascii_case("<br />")
}

fn find_enclosing_table_cell(stack: &mut [ParseContainer]) -> Option<&mut ParseContainer> {
    stack
        .iter_mut()
        .rev()
        .find(|c| matches!(c, ParseContainer::TableCell { .. }))
}

fn find_enclosing_table(stack: &mut [ParseContainer]) -> Option<&mut ParseContainer> {
    stack
        .iter_mut()
        .rev()
        .find(|c| matches!(c, ParseContainer::Table { .. }))
}

fn flush_non_empty_top_paragraph(
    stack: &mut Vec<ParseContainer>,
    inline_styles: &[InlineStyle],
    root_blocks: &mut Vec<ContentBlock>,
) {
    let should_flush = matches!(
        stack.last(),
        Some(ParseContainer::Paragraph(m, _)) if has_visible_text_outside_tags(m)
    );
    if should_flush && let Some(ParseContainer::Paragraph(mut markup, implicit)) = stack.pop() {
        let trimmed_len = markup.trim_end().len();
        markup.truncate(trimmed_len);
        close_inline_tags(&mut markup, inline_styles);
        if let Some(block) = finalize_paragraph(markup) {
            push_block(root_blocks, stack, block);
        }
        if !implicit {
            stack.push(ParseContainer::Paragraph(
                reopen_inline_tags(inline_styles),
                false,
            ));
        }
    }
}

const fn is_block_tag(tag: &Tag<'_>) -> bool {
    matches!(
        tag,
        Tag::Paragraph
            | Tag::Heading { .. }
            | Tag::BlockQuote(_)
            | Tag::CodeBlock(_)
            | Tag::List(_)
            | Tag::Item
            | Tag::Image { .. }
            | Tag::Table(_)
    )
}

#[allow(clippy::trivially_copy_pass_by_ref)]
const fn is_block_tag_end(tag: &TagEnd) -> bool {
    matches!(
        tag,
        TagEnd::Paragraph
            | TagEnd::Heading(_)
            | TagEnd::BlockQuote(_)
            | TagEnd::CodeBlock
            | TagEnd::List(_)
            | TagEnd::Item
            | TagEnd::Image
            | TagEnd::Table
    )
}

fn is_in_code_block(stack: &[ParseContainer]) -> bool {
    matches!(stack.last(), Some(ParseContainer::CodeBlock(_, _)))
}

fn is_in_image(stack: &[ParseContainer]) -> bool {
    stack
        .iter()
        .rev()
        .any(|c| matches!(c, ParseContainer::Image { .. }))
}

fn is_in_table_cell(stack: &[ParseContainer]) -> bool {
    stack
        .iter()
        .rev()
        .any(|c| matches!(c, ParseContainer::TableCell { .. }))
}

fn ensure_text_target<'a>(
    stack: &'a mut Vec<ParseContainer>,
    inline_styles: &[InlineStyle],
) -> Option<&'a mut String> {
    let needs_paragraph = matches!(
        stack.last(),
        Some(
            ParseContainer::Item { .. }
                | ParseContainer::List { .. }
                | ParseContainer::BlockQuote { .. }
        ) | None
    );

    if needs_paragraph {
        stack.push(ParseContainer::Paragraph(
            reopen_inline_tags(inline_styles),
            true,
        ));
    }

    match stack.last_mut()? {
        ParseContainer::Paragraph(s, _)
        | ParseContainer::Heading(_, s)
        | ParseContainer::CodeBlock(_, s)
        | ParseContainer::TableCell { markup: s, .. } => Some(s),
        ParseContainer::Image { alt, .. } => Some(alt),
        _ => None,
    }
}

fn append_raw_text(stack: &mut Vec<ParseContainer>, inline_styles: &[InlineStyle], text: &str) {
    if let Some(target) = ensure_text_target(stack, inline_styles) {
        target.push_str(text);
    }
}

fn append_escaped_text(stack: &mut Vec<ParseContainer>, inline_styles: &[InlineStyle], text: &str) {
    if let Some(target) = ensure_text_target(stack, inline_styles) {
        write_escaped_pango(target, text);
    }
}

fn append_inline_code(stack: &mut Vec<ParseContainer>, inline_styles: &[InlineStyle], code: &str) {
    if let Some(target) = ensure_text_target(stack, inline_styles) {
        target.push_str("<tt>");
        write_escaped_pango(target, code);
        target.push_str("</tt>");
    }
}

fn append_inline_open(
    stack: &mut Vec<ParseContainer>,
    inline_styles: &[InlineStyle],
    style: &InlineStyle,
) {
    if let Some(target) = ensure_text_target(stack, inline_styles) {
        style.write_open(target);
    }
}

fn append_inline_close(stack: &mut [ParseContainer], close_tag: &str) {
    if let Some(
        ParseContainer::Paragraph(s, _)
        | ParseContainer::Heading(_, s)
        | ParseContainer::TableCell { markup: s, .. },
    ) = stack.last_mut()
    {
        s.push_str(close_tag);
    }
}

fn maybe_close_implicit_paragraph(
    stack: &mut Vec<ParseContainer>,
    inline_styles: &[InlineStyle],
    root_blocks: &mut Vec<ContentBlock>,
) {
    let is_implicit = matches!(stack.last(), Some(ParseContainer::Paragraph(_, true)));

    if is_implicit && let Some(ParseContainer::Paragraph(mut markup, _)) = stack.pop() {
        close_inline_tags(&mut markup, inline_styles);
        if let Some(block) = finalize_paragraph(markup) {
            push_block(root_blocks, stack, block);
        }
    }
}

fn push_block(
    root_blocks: &mut Vec<ContentBlock>,
    stack: &mut [ParseContainer],
    block: ContentBlock,
) {
    for container in stack.iter_mut().rev() {
        match container {
            ParseContainer::Item { blocks, .. } | ParseContainer::BlockQuote { blocks } => {
                blocks.push(block);
                return;
            }
            _ => {}
        }
    }
    root_blocks.push(block);
}
