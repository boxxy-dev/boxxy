//! Splits Markdown that is still arriving into a part that is final and a tail to parse again.

use pulldown_cmark::{Event, Options, Parser};

use crate::parser::blocks::ContentBlock;

/// Whether text anywhere in `text` can change how earlier blocks read, so that it cannot be split.
pub(crate) fn needs_full_parse(text: &str) -> bool {
    // Link and footnote definitions apply to the whole text. Pictures join into galleries.
    if text.contains("]:") || text.contains("![") {
        return true;
    }
    let mut lines = text.lines().peekable();
    while let Some(line) = lines.next() {
        let start = line.trim_start();
        // HTML blocks, and definitions that turn the paragraph before them into a term.
        if start.starts_with('<') || start.starts_with(':') {
            return true;
        }
        // `---` may open a metadata block, unless a blank line follows.
        let fence = line.trim_end();
        if matches!(fence, "---" | "+++")
            && lines.peek().is_some_and(|next| !next.trim().is_empty())
        {
            return true;
        }
    }
    false
}

/// Whether pictures were found that may join with a neighbour.
pub(crate) fn has_gallery(blocks: &[ContentBlock]) -> bool {
    blocks.iter().any(|b| {
        matches!(
            b,
            ContentBlock::Image { .. } | ContentBlock::ImageGallery { .. }
        )
    })
}

/// Where the last block of `tail` starts, when the blocks before it are final.
///
/// Text added at the end only reaches the last block. Its first line must be complete, as part of
/// a line can still turn into something that belongs to the block before.
pub(crate) fn settled_len(tail: &str) -> Option<usize> {
    let mut depth = 0_usize;
    let mut last = 0;
    for (event, range) in Parser::new_ext(tail, Options::all()).into_offset_iter() {
        match event {
            Event::Start(_) => {
                if depth == 0 {
                    last = range.start;
                }
                depth += 1;
            }
            Event::End(_) => depth -= 1,
            Event::Rule if depth == 0 => last = range.start,
            _ => {}
        }
    }
    let line = tail[..last].rfind('\n').map_or(0, |at| at + 1);
    (line > 0 && tail[line..].contains('\n')).then_some(line)
}
