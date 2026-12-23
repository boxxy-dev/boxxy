//! Images, files and long pastes attached to a message. Each is an atomic `Mark::Pill` in the
//! composer whose id names an [`Attachment`] here.
//!
//! The text decides what is attached: an attachment whose pill was deleted stays in the manager
//! only so that undo can bring it back. It is not sent and does not count towards the limits.

pub mod ingest;
pub mod tokens;

#[cfg(test)]
mod tests;

use std::fmt::Write as _;
use std::ops::Range;
use std::sync::Arc;

use boxxy_claw_protocol::ImageAttachmentMeta;
use rune::TextEdit;
use uuid::Uuid;

pub const MAX_SINGLE_ATTACHMENT_BYTES: usize = 10 * 1024 * 1024;
pub const MAX_TOTAL_ATTACHMENT_BYTES: usize = 20 * 1024 * 1024;
pub const MAX_ATTACHMENTS_PER_MESSAGE: usize = 16;
/// Text kept of one file or paste.
pub const MAX_TEXT_SNIPPET_BYTES: usize = 512 * 1024;

const PASTED_IMAGE_LABEL: &str = "Pasted Image";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachmentKind {
    Image,
    File,
    Snippet,
}

impl AttachmentKind {
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Image => "Image",
            Self::File => "File",
            Self::Snippet => "Pasted",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttachmentContent {
    /// The encoded file.
    Image(Arc<[u8]>),
    File(Arc<str>),
    Snippet(Arc<str>),
}

impl AttachmentContent {
    #[must_use]
    pub const fn kind(&self) -> AttachmentKind {
        match self {
            Self::Image(_) => AttachmentKind::Image,
            Self::File(_) => AttachmentKind::File,
            Self::Snippet(_) => AttachmentKind::Snippet,
        }
    }

    #[must_use]
    pub fn byte_len(&self) -> usize {
        match self {
            Self::Image(bytes) => bytes.len(),
            Self::File(text) | Self::Snippet(text) => text.len(),
        }
    }

    #[must_use]
    pub fn text(&self) -> Option<&str> {
        match self {
            Self::Image(_) => None,
            Self::File(text) | Self::Snippet(text) => Some(text),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    /// The id of its pill.
    pub id: String,
    /// The pill's text, which also names it to the model.
    pub token: String,
    /// The full filename, or empty for a paste.
    pub label: String,
    pub content: AttachmentContent,
    /// What hovering the pill shows.
    pub help: String,
}

impl Attachment {
    #[must_use]
    pub fn new(token: String, label: String, content: AttachmentContent) -> Self {
        let help = match content.text() {
            Some(text) => tokens::preview(&token, text),
            None if label.is_empty() => format!("{token} (Backspace to remove)"),
            None => format!("{token} — {label} (Backspace to remove)"),
        };
        Self {
            id: format!("att-{}", Uuid::new_v4().simple()),
            token,
            label,
            content,
            help,
        }
    }

    fn is_same(&self, label: &str, content: &AttachmentContent) -> bool {
        self.label == label && self.content == *content
    }

    fn header(&self) -> String {
        if self.token.contains(&self.label) {
            self.token.clone()
        } else {
            // The token holds a shortened filename.
            format!("{} · {}", self.token, self.label)
        }
    }
}

/// What the engine receives: the text with its tokens, then the attached text, plus the images in
/// the order they appear.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AttachmentPayload {
    pub text: String,
    pub images: Vec<Arc<[u8]>>,
    pub image_meta: Vec<ImageAttachmentMeta>,
}

/// Returns the MIME type of a PNG, JPEG, WebP or GIF file from its first bytes.
#[must_use]
pub fn detect_image_mime(bytes: &[u8]) -> Option<&'static str> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        Some("image/png")
    } else if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        Some("image/jpeg")
    } else if bytes.len() >= 12 && bytes.starts_with(b"RIFF") && &bytes[8..12] == b"WEBP" {
        Some("image/webp")
    } else if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        Some("image/gif")
    } else {
        None
    }
}

/// Cuts `text` to `max` bytes and appends `note`. Returns whether it was too long.
pub(crate) fn truncate_text(text: &mut String, max: usize, note: &str) -> bool {
    if text.len() <= max {
        return false;
    }
    text.truncate(text.floor_char_boundary(max));
    text.push_str(note);
    true
}

/// Inserts `insert`'s text at the caret, set off by spaces from the words around it.
pub(crate) fn insert_spaced(edit: &mut TextEdit, insert: impl FnOnce(&mut TextEdit)) {
    let (start, end) = edit.range();
    let before = edit.text[..start].chars().next_back();
    let after = edit.text[end..].chars().next();
    edit.undo_group(|e| {
        if before.is_some_and(|c| !c.is_whitespace()) {
            e.insert(" ");
        }
        insert(e);
        if after.is_none_or(|c| !c.is_whitespace()) {
            e.insert(" ");
        }
    });
}

/// Inserts `text` with the tokens of `known` as pills.
fn insert_tokens(edit: &mut TextEdit, text: &str, known: &[&Attachment]) {
    let mut rest = text;
    while let Some((at, att)) = known
        .iter()
        .filter_map(|a| rest.find(&a.token).map(|at| (at, a)))
        .min_by_key(|(at, _)| *at)
    {
        edit.insert(&rest[..at]);
        edit.insert_pill(att.id.clone(), &att.token);
        rest = &rest[at + att.token.len()..];
    }
    edit.insert(rest);
}

/// The attachments of one composer.
#[derive(Debug, Clone, Default)]
pub struct AttachmentManager {
    entries: Vec<Attachment>,
}

impl AttachmentManager {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn get(&self, id: &str) -> Option<&Attachment> {
        self.entries.iter().find(|a| a.id == id)
    }

    /// The attachments that `edit` still has a pill for, in reading order.
    #[must_use]
    pub fn attached(&self, edit: &TextEdit) -> Vec<&Attachment> {
        let mut found: Vec<&Attachment> = Vec::new();
        for (_, id) in edit.pills() {
            if let Some(att) = self.get(id)
                && !found.iter().any(|a| a.id == att.id)
            {
                found.push(att);
            }
        }
        found
    }

    /// The attachment whose pill covers byte `offset`.
    #[must_use]
    pub fn at_offset(&self, edit: &TextEdit, offset: usize) -> Option<&Attachment> {
        let (_, id) = edit.pills().find(|(range, _)| range.contains(&offset))?;
        self.get(id)
    }

    /// Inserts a pill for `content` at the caret, or returns why it cannot be attached.
    /// Attaching the same thing again refers to the first one.
    pub fn attach(
        &mut self,
        edit: &mut TextEdit,
        label: &str,
        content: AttachmentContent,
    ) -> Result<(), String> {
        let known = self.entries.iter().position(|a| a.is_same(label, &content));
        let attached = self.attached(edit);
        let already = known.is_some_and(|i| attached.iter().any(|a| a.id == self.entries[i].id));
        if !already {
            if attached.len() >= MAX_ATTACHMENTS_PER_MESSAGE {
                return Err(format!(
                    "Maximum of {MAX_ATTACHMENTS_PER_MESSAGE} attachments per message reached."
                ));
            }
            if content.byte_len() > MAX_SINGLE_ATTACHMENT_BYTES {
                return Err(if label.is_empty() {
                    "Pasted image exceeds the 10 MB limit.".to_string()
                } else {
                    ingest::too_large(label)
                });
            }
            let total: usize = attached.iter().map(|a| a.content.byte_len()).sum();
            if total + content.byte_len() > MAX_TOTAL_ATTACHMENT_BYTES {
                return Err("Attachments exceed the 20 MB total per-message limit.".to_string());
            }
        }
        let index = known.unwrap_or_else(|| self.push(label.to_string(), content, &edit.text));
        let att = &self.entries[index];
        insert_spaced(edit, |e| e.insert_pill(att.id.clone(), &att.token));
        Ok(())
    }

    fn push(&mut self, label: String, content: AttachmentContent, text: &str) -> usize {
        let token = tokens::next_token(
            content.kind(),
            &label,
            content.text(),
            self.entries.iter(),
            text,
        );
        self.entries.push(Attachment::new(token, label, content));
        self.entries.len() - 1
    }

    /// Inserts text that was cut or copied from this composer, turning its tokens back into pills.
    /// `false`, without inserting anything, when `text` holds none.
    pub(crate) fn insert_with_pills(&self, edit: &mut TextEdit, text: &str) -> bool {
        // The newest first: a recalled message may repeat an older token.
        let known: Vec<&Attachment> = self.entries.iter().rev().collect();
        let found = known.iter().any(|a| text.contains(&a.token));
        if found {
            edit.undo_group(|e| insert_tokens(e, text, &known));
        }
        found
    }

    /// Replaces the whole message with an earlier one, as one undo step.
    pub(crate) fn recall(&mut self, edit: &mut TextEdit, text: &str, attachments: &[Attachment]) {
        // Tokens stay as they were sent, so an equal one here must be the same attachment.
        let indexes: Vec<usize> = attachments
            .iter()
            .map(|att| {
                let known = self
                    .entries
                    .iter()
                    .position(|a| a.token == att.token && a.is_same(&att.label, &att.content));
                known.unwrap_or_else(|| {
                    self.entries.push(att.clone());
                    self.entries.len() - 1
                })
            })
            .collect();
        let known: Vec<&Attachment> = indexes.iter().map(|i| &self.entries[*i]).collect();
        edit.undo_group(|e| {
            e.replace_text_recorded("");
            insert_tokens(e, text, &known);
        });
    }

    /// Inserts another composer's text at the caret, with its pills. Attachments that are already
    /// here are shared, and ones whose token is taken get a new one.
    pub(crate) fn insert_draft(&mut self, edit: &mut TextEdit, draft: &TextEdit, from: &Self) {
        let mut copied = 0;
        let pills: Vec<(Range<usize>, String)> =
            draft.pills().map(|(r, id)| (r, id.to_string())).collect();
        for (range, id) in pills {
            edit.insert(&draft.text[copied..range.start]);
            let label = &draft.text[range.clone()];
            match from.get(&id) {
                Some(att) => {
                    let index = self.adopt(att, &edit.text);
                    let att = &self.entries[index];
                    edit.insert_pill(att.id.clone(), &att.token);
                }
                None => edit.insert_pill(id, label),
            }
            copied = range.end;
        }
        edit.insert(&draft.text[copied..]);
    }

    fn adopt(&mut self, att: &Attachment, text: &str) -> usize {
        if let Some(index) = self
            .entries
            .iter()
            .position(|a| a.is_same(&att.label, &att.content))
        {
            return index;
        }
        let taken = |a: &Attachment| {
            let number = |a: &Attachment| tokens::token_number(&a.token, a.content.kind());
            a.token == att.token
                || (a.content.kind() == att.content.kind()
                    && number(a).is_some()
                    && number(a) == number(att))
        };
        if text.contains(&att.token) || self.entries.iter().any(taken) {
            return self.push(att.label.clone(), att.content.clone(), text);
        }
        self.entries.push(att.clone());
        self.entries.len() - 1
    }

    #[must_use]
    pub fn build_payload(&self, edit: &TextEdit) -> AttachmentPayload {
        let mut payload = AttachmentPayload {
            text: edit.text.clone(),
            ..AttachmentPayload::default()
        };
        let mut has_text = false;
        for att in self.attached(edit) {
            match &att.content {
                AttachmentContent::Image(bytes) => {
                    payload.images.push(bytes.clone());
                    payload.image_meta.push(ImageAttachmentMeta {
                        token: att.token.clone(),
                        label: if att.label.is_empty() {
                            PASTED_IMAGE_LABEL.to_string()
                        } else {
                            att.label.clone()
                        },
                    });
                }
                AttachmentContent::File(text) | AttachmentContent::Snippet(text) => {
                    if !has_text {
                        payload.text.push_str("\n\n--- ATTACHMENTS ---");
                        has_text = true;
                    }
                    let fence = tokens::fence_for(text);
                    let header = att.header();
                    let _ = write!(
                        payload.text,
                        "\n\n**{header}**\n{fence}text\n{text}\n{fence}"
                    );
                }
            }
        }
        payload
    }
}
