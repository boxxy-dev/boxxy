//! The `[Image N · name]`, `[File N · name]` and `[Pasted ~N lines]` labels that stand for
//! attachments in a message, and how pasted text turns into one.

use super::{Attachment, AttachmentKind};

/// Single-line pastes up to this length stay editable text; anything else becomes a pill.
pub const PASTE_INLINE_MAX_CHARS: usize = 100;
const MAX_INLINE_FILENAME_CHARS: usize = 32;
const FILENAME_HEAD_CHARS: usize = 16;
const FILENAME_TAIL_CHARS: usize = 12;

/// Normalizes line endings to `\n` and drops the trailing one of a single copied line.
#[must_use]
pub fn normalize_pasted_text(raw: &str) -> String {
    let lf = if raw.contains('\r') {
        raw.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        raw.to_string()
    };
    if let Some(without_trailing) = lf.strip_suffix('\n')
        && !without_trailing.contains('\n')
    {
        return without_trailing.to_string();
    }
    lf
}

/// Whether normalized pasted text should collapse into a `[Pasted ~N lines]` pill.
#[must_use]
pub fn should_collapse_pasted_text(normalized: &str) -> bool {
    let trimmed = normalized.trim();
    !trimmed.is_empty()
        && (trimmed.contains('\n') || trimmed.chars().count() > PASTE_INLINE_MAX_CHARS)
}

/// Shortens a filename for a token. Brackets become parentheses, so they cannot end it early.
#[must_use]
pub fn compact_filename(name: &str) -> String {
    let clean: String = name
        .chars()
        .filter(|c| !c.is_control())
        .map(|c| match c {
            '[' => '(',
            ']' => ')',
            _ => c,
        })
        .collect();
    let clean = clean.trim();
    let total = clean.chars().count();
    if total <= MAX_INLINE_FILENAME_CHARS {
        return clean.to_string();
    }
    let head: String = clean.chars().take(FILENAME_HEAD_CHARS).collect();
    let tail: String = clean.chars().skip(total - FILENAME_TAIL_CHARS).collect();
    format!("{head}…{tail}")
}

/// `N` of the token at the start of `text`, when it is a whole token of this kind.
pub(super) fn token_number(text: &str, kind: AttachmentKind) -> Option<u32> {
    let rest = text
        .strip_prefix('[')?
        .strip_prefix(kind.word())?
        .strip_prefix(' ')?;
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let (number, after) = rest.split_at(digits);
    let close = after.find(']')?;
    let delimited = close == 0 || after.starts_with(" · ") || after.starts_with(": ");
    (delimited && !after[..close].contains('\n'))
        .then(|| number.parse().ok())
        .flatten()
}

/// A token for a new attachment, unlike any in `existing` or already in `text`.
#[must_use]
pub fn next_token<'a>(
    kind: AttachmentKind,
    label: &str,
    content: Option<&str>,
    existing: impl Iterator<Item = &'a Attachment> + Clone,
    text: &str,
) -> String {
    if kind == AttachmentKind::Snippet {
        let lines = content.unwrap_or_default().trim().lines().count().max(1);
        let unit = if lines == 1 { "line" } else { "lines" };
        let taken =
            |token: &str| text.contains(token) || existing.clone().any(|a| a.token == token);
        let first = format!("[Pasted ~{lines} {unit}]");
        if !taken(&first) {
            return first;
        }
        #[allow(clippy::maybe_infinite_iter)]
        return (2_u32..)
            .map(|n| format!("[Pasted #{n} ~{lines} {unit}]"))
            .find(|token| !taken(token))
            .unwrap_or(first);
    }
    let in_text = text
        .match_indices('[')
        .filter_map(|(at, _)| token_number(&text[at..], kind));
    let number = existing
        .filter_map(|a| token_number(&a.token, kind))
        .chain(in_text)
        .max()
        .unwrap_or(0)
        .saturating_add(1);
    let name = compact_filename(label);
    if name.is_empty() {
        format!("[{} {number}]", kind.word())
    } else {
        format!("[{} {number} · {name}]", kind.word())
    }
}

/// A code fence longer than any run of backticks in `content`, so the content cannot close it.
#[must_use]
pub fn fence_for(content: &str) -> String {
    let (mut longest, mut run) = (0_usize, 0_usize);
    for b in content.bytes() {
        run = if b == b'`' { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    "`".repeat((longest + 1).max(3))
}

/// The first lines of `content` under `title`, for a tooltip.
#[must_use]
pub fn preview(title: &str, content: &str) -> String {
    const MAX_LINES: usize = 8;
    const MAX_CHARS: usize = 320;

    let mut lines = content.lines();
    let mut shown = String::new();
    for (i, line) in lines.by_ref().take(MAX_LINES).enumerate() {
        if i > 0 {
            shown.push('\n');
        }
        shown.extend(line.chars().take(MAX_CHARS + 1));
    }
    if let Some((cut, _)) = shown.char_indices().nth(MAX_CHARS) {
        shown.truncate(cut);
        shown.push('…');
    } else if lines.next().is_some() {
        shown.push_str("\n…");
    }
    format!("{title}\n\n{shown}")
}
