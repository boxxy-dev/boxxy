//! Single-pass decoder translating inline markup (`<b>`, `<i>`, `<s>`, `<tt>`, `<a href="...">`)
//! into native Rune `(String, Vec<Span>, Vec<Link>)` gated by `LinkSafetyPolicy`.

use super::blocks::LinkSafetyPolicy;
use super::markdown::strip_pango_markup;
use crate::cache::is_allowed_link;
use boxxy_themes::BoxxyTokens;
use rune::{Link, Span};

/// Decoded native Rune rich text produced from inline markup.
#[derive(Debug, Clone)]
pub struct DecodedRichText {
    pub plain: String,
    pub spans: Vec<Span>,
    pub links: Vec<Link>,
}

#[derive(Debug, Clone)]
enum ActiveTag {
    Bold(usize),
    Italic(usize),
    Strike(usize),
    Code(usize),
    Link { start: usize, href: String },
}

/// Decodes inline markup (`<b>`, `<i>`, `<s>`, `<tt>`, `<a href="...">`) into plain UTF-8 text,
/// styled Rune `Span`s, and clickable `Link` ranges filtered by `policy`.
#[must_use]
pub fn decode_inline_markup(
    markup: &str,
    tok: &BoxxyTokens,
    policy: LinkSafetyPolicy,
) -> DecodedRichText {
    let mut plain = String::with_capacity(markup.len());
    let mut spans = Vec::new();
    let mut links = Vec::new();
    let mut active: Vec<ActiveTag> = Vec::new();

    let bytes = markup.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        match bytes[i] {
            b'<' => {
                if let Some(rel_end) = markup[i..].find('>') {
                    let tag = &markup[i + 1..i + rel_end];
                    handle_tag(
                        tag,
                        plain.len(),
                        &mut active,
                        &mut spans,
                        &mut links,
                        tok,
                        policy,
                    );
                    i += rel_end + 1;
                } else {
                    plain.push('<');
                    i += 1;
                }
            }
            b'&' => {
                let rest = &markup[i..];
                if rest.starts_with("&amp;") {
                    plain.push('&');
                    i += 5;
                } else if rest.starts_with("&lt;") {
                    plain.push('<');
                    i += 4;
                } else if rest.starts_with("&gt;") {
                    plain.push('>');
                    i += 4;
                } else if rest.starts_with("&quot;") {
                    plain.push('"');
                    i += 6;
                } else if rest.starts_with("&apos;") {
                    plain.push('\'');
                    i += 6;
                } else if rest.starts_with("&#39;") {
                    plain.push('\'');
                    i += 5;
                } else {
                    plain.push('&');
                    i += 1;
                }
            }
            _ => {
                let start = i;
                i += 1;
                while i < bytes.len() && bytes[i] != b'<' && bytes[i] != b'&' {
                    i += 1;
                }
                plain.push_str(&markup[start..i]);
            }
        }
    }

    // Close any unclosed tags safely (defensive against truncated streams).
    let end = plain.len();
    while let Some(tag) = active.pop() {
        emit_tag(tag, end, &mut spans, &mut links, tok, policy);
    }

    DecodedRichText {
        plain,
        spans,
        links,
    }
}

fn handle_tag(
    tag: &str,
    pos: usize,
    active: &mut Vec<ActiveTag>,
    spans: &mut Vec<Span>,
    links: &mut Vec<Link>,
    tok: &BoxxyTokens,
    policy: LinkSafetyPolicy,
) {
    match tag {
        "b" => active.push(ActiveTag::Bold(pos)),
        "i" => active.push(ActiveTag::Italic(pos)),
        "s" => active.push(ActiveTag::Strike(pos)),
        "tt" => active.push(ActiveTag::Code(pos)),
        "/b" => {
            if let Some(idx) = active.iter().rposition(|t| matches!(t, ActiveTag::Bold(_))) {
                let t = active.remove(idx);
                emit_tag(t, pos, spans, links, tok, policy);
            }
        }
        "/i" => {
            if let Some(idx) = active
                .iter()
                .rposition(|t| matches!(t, ActiveTag::Italic(_)))
            {
                let t = active.remove(idx);
                emit_tag(t, pos, spans, links, tok, policy);
            }
        }
        "/s" => {
            if let Some(idx) = active
                .iter()
                .rposition(|t| matches!(t, ActiveTag::Strike(_)))
            {
                let t = active.remove(idx);
                emit_tag(t, pos, spans, links, tok, policy);
            }
        }
        "/tt" => {
            if let Some(idx) = active.iter().rposition(|t| matches!(t, ActiveTag::Code(_))) {
                let t = active.remove(idx);
                emit_tag(t, pos, spans, links, tok, policy);
            }
        }
        "/a" => {
            if let Some(idx) = active
                .iter()
                .rposition(|t| matches!(t, ActiveTag::Link { .. }))
            {
                let t = active.remove(idx);
                emit_tag(t, pos, spans, links, tok, policy);
            }
        }
        _ => {
            if let Some(rest) = tag.strip_prefix("a href=\"")
                && let Some(raw_href) = rest.strip_suffix('"')
            {
                let href = strip_pango_markup(raw_href, false);
                active.push(ActiveTag::Link { start: pos, href });
            }
        }
    }
}

fn emit_tag(
    tag: ActiveTag,
    end: usize,
    spans: &mut Vec<Span>,
    links: &mut Vec<Link>,
    tok: &BoxxyTokens,
    policy: LinkSafetyPolicy,
) {
    match tag {
        ActiveTag::Bold(start) if end > start => {
            spans.push(Span::new(start, end).bold());
        }
        ActiveTag::Italic(start) if end > start => {
            spans.push(Span::new(start, end).italic());
        }
        ActiveTag::Strike(start) if end > start => {
            spans.push(Span::new(start, end).color(tok.card_fg.alpha(0.55)));
        }
        ActiveTag::Code(start) if end > start => {
            spans.push(
                Span::new(start, end)
                    .mono()
                    .color(tok.secondary_readable)
                    .bg(tok.secondary_subtle, 3.0),
            );
        }
        ActiveTag::Link { start, href } if end > start => {
            if is_allowed_link(&href, policy) {
                spans.push(
                    Span::new(start, end)
                        .color(tok.secondary_readable)
                        .underline(tok.secondary_readable),
                );
                links.push(Link::new(start..end, href.clone()).href(href));
            }
        }
        _ => {}
    }
}
