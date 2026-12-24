//! `MsgBar`: the Claw composer around `rune::TextEdit`, with attachments as atomic `Mark::Pill`
//! chips, `@file` / `:character` styling, completion, history, and the `+` menu.

pub mod attachment;
pub mod autocomplete;
#[cfg(test)]
mod completion_tests;
pub mod composer;
pub mod file_index;
mod frecency;
pub mod history;
pub mod plus_menu;
pub mod slash;
pub mod view;

use std::path::{Path, PathBuf};

use attachment::ingest::{
    IngestBatch, IngestItem, IngestRequest, IngestSource, pasted_image_paths,
};
use attachment::tokens::{normalize_pasted_text, should_collapse_pasted_text};
use attachment::{
    AttachmentContent, AttachmentManager, MAX_SINGLE_ATTACHMENT_BYTES, MAX_TEXT_SNIPPET_BYTES,
};
use autocomplete::{CompletionContext, CompletionSource, completion_source, resolve_completions};
use boxxy_claw_protocol::{AgentStatus, SlashCommand};
use boxxy_core_widgets::{AutocompleteKeyOutcome, AutocompleteState};
use composer::{ComposerDraft, ComposerOp, ComposerSubmission};
use history::{HistoryEntry, MsgHistory};
use rune::{ClipboardContent, Key, KeyEvent, Mods, TextEdit};
use std::ops::Range;

/// Actions emitted by `MsgBar` controls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MsgBarAction {
    ToggleSleep,
    TogglePin,
    ToggleWebSearch,
    ToggleVibe,
    TogglePlusMenu,
    ClosePlusMenu,
    OpenAttachPicker,
}

/// What a paste into the composer needs next.
#[derive(Debug, PartialEq, Eq)]
pub enum PasteOutcome {
    /// Left to the text field.
    Ignored,
    /// Done, or refused for the given reason.
    Done(Result<(), String>),
    Read(IngestRequest),
}

/// What a key press in the composer did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyOutcome {
    /// Left to the text field.
    Ignored,
    Handled,
    /// The highlighted suggestion changed and should be scrolled into view.
    Highlighted,
    /// Accepted a command that runs at once.
    Submit,
}

/// Starts the ids of `@file` and `:character` pills.
pub(crate) const MENTION_PILL: &str = "mention:";

/// Persistent state for the `MsgBar` composer. The text itself lives in `ClawInputHost`.
#[derive(Clone, Debug)]
pub struct MsgBarState {
    pub attachments: AttachmentManager,
    pub autocomplete: AutocompleteState,
    pub completion_ctx: CompletionContext,
    /// Suggestions stay closed until the text changes.
    completions_closed: bool,
    pub history: MsgHistory,
    pub status: AgentStatus,
    pub is_thinking: bool,
    pub is_sleep: bool,
    pub is_pinned: bool,
    pub is_web_search: bool,
    pub is_vibe: bool,
    /// Whether the settings allow web search at all.
    pub web_search_available: bool,
    pub plus_open: bool,
    /// Files from another app are over the drawer.
    pub drop_hover: bool,
    /// The system file picker is open for this composer.
    pub picker_open: bool,
    pending: Vec<ComposerOp>,
    /// Files being read.
    loading: Vec<u64>,
    last_ingest: u64,
    /// The text when the user pressed Enter while files were still loading.
    held: Option<String>,
    /// Id of the attachment under the pointer.
    hovered: Option<String>,
}

impl Default for MsgBarState {
    fn default() -> Self {
        Self::new()
    }
}

impl MsgBarState {
    #[must_use]
    pub fn new() -> Self {
        Self {
            attachments: AttachmentManager::new(),
            autocomplete: AutocompleteState::default(),
            completion_ctx: CompletionContext::default(),
            completions_closed: false,
            history: MsgHistory::default(),
            status: AgentStatus::Off,
            is_thinking: false,
            is_sleep: false,
            is_pinned: false,
            is_web_search: false,
            is_vibe: false,
            web_search_available: true,
            plus_open: false,
            drop_hover: false,
            picker_open: false,
            pending: Vec::new(),
            loading: Vec::new(),
            last_ingest: 0,
            held: None,
            hovered: None,
        }
    }

    /// Requests an edit from code that has no access to the composer text.
    pub fn queue(&mut self, op: ComposerOp) {
        self.pending.push(op);
    }

    #[must_use]
    pub fn has_pending(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Applies queued edits to `edit`. Returns `true` when there were any.
    pub fn apply_pending(&mut self, edit: &mut TextEdit) -> bool {
        if self.pending.is_empty() {
            return false;
        }
        for op in std::mem::take(&mut self.pending) {
            match op {
                ComposerOp::Focus => edit.focused = true,
                ComposerOp::Blur => edit.focused = false,
                ComposerOp::Paste(raw) => {
                    let _ = self.insert_pasted_text(edit, &raw);
                }
                ComposerOp::Restore(draft) => self.restore_draft(edit, *draft),
            }
        }
        true
    }

    /// Puts an unsent draft back, ahead of anything typed since.
    fn restore_draft(&mut self, edit: &mut TextEdit, draft: ComposerDraft) {
        let focused = edit.focused;
        if edit.text.trim().is_empty() {
            *edit = draft.edit;
            edit.focused = focused;
            self.attachments = draft.attachments;
        } else {
            let caret = edit.focus;
            let attachments = &mut self.attachments;
            edit.undo_group(|e| {
                e.set_caret(0);
                attachments.insert_draft(e, &draft.edit, &draft.attachments);
                e.insert("\n\n");
                let end = e.focus + caret;
                e.set_caret(end);
            });
        }
        self.autocomplete.dismiss();
    }

    /// Suggests completions for text that was just edited.
    pub fn refresh_autocomplete(&mut self, edit: &TextEdit) {
        self.completions_closed = false;
        self.update_completions(edit);
    }

    /// Follows the caret with an open list. Moving it does not open one.
    pub fn caret_moved(&mut self, edit: &TextEdit) {
        if self.autocomplete.open {
            self.update_completions(edit);
        }
    }

    /// Shows what a [`CompletionSource`] brought, if the text still asks for it.
    pub fn completions_loaded(&mut self, edit: &TextEdit) {
        if edit.focused && !self.completions_closed {
            self.update_completions(edit);
        }
    }

    /// Closes the suggestions until the text changes.
    pub fn close_completions(&mut self) {
        self.autocomplete.dismiss();
        self.completions_closed = true;
    }

    /// What the host should load for the suggestions at the caret.
    #[must_use]
    pub fn completion_source(&self, edit: &TextEdit) -> Option<CompletionSource> {
        completion_source(&edit.text, edit.focus, &self.completion_ctx)
    }

    fn update_completions(&mut self, edit: &TextEdit) {
        let caret = edit.focus;
        let found = (edit.range() == (caret, caret))
            .then(|| resolve_completions(&edit.text, caret, &self.completion_ctx))
            .flatten()
            // A mention that was already accepted is complete.
            .filter(|(range, _)| !edit.pills().any(|(pill, _)| pill.contains(&range.start)));
        match found {
            Some((range, items)) => self.autocomplete.show(items, range),
            None => self.autocomplete.dismiss(),
        }
    }

    /// Replaces the completion's trigger text with the accepted item, as one undo step.
    pub fn accept_completion(&mut self, edit: &mut TextEdit, index: Option<usize>) -> KeyOutcome {
        match self.autocomplete.accept(index) {
            Some(AutocompleteKeyOutcome::Accepted {
                insert_text,
                replace_range,
                ..
            }) => self.insert_completion(edit, replace_range, &insert_text),
            _ => KeyOutcome::Ignored,
        }
    }

    fn insert_completion(
        &mut self,
        edit: &mut TextEdit,
        range: Range<usize>,
        insert: &str,
    ) -> KeyOutcome {
        if insert.starts_with('/') {
            splice(edit, range, insert);
            // `/resume ` goes on to the conversations.
            if insert.ends_with(' ') {
                self.refresh_autocomplete(edit);
            }
            return if SlashCommand::auto_submits_on_complete(insert) {
                KeyOutcome::Submit
            } else {
                KeyOutcome::Handled
            };
        }
        if insert_mention(edit, &self.completion_ctx.cwd, range, insert) {
            self.refresh_autocomplete(edit);
        }
        KeyOutcome::Handled
    }

    /// Handles keys for the suggestions, and Up/Down for the history. `at_edge` says whether the
    /// caret is on the first (`true`) or last line as shown.
    pub fn handle_key(
        &mut self,
        edit: &mut TextEdit,
        ev: &KeyEvent,
        at_edge: impl Fn(bool) -> bool,
    ) -> KeyOutcome {
        let shift = ev.mods
            == Mods {
                shift: true,
                ..Mods::NONE
            };
        if ev.mods != Mods::NONE && !shift {
            return KeyOutcome::Ignored;
        }
        match self.autocomplete.handle_key(&ev.key, shift) {
            AutocompleteKeyOutcome::Accepted {
                insert_text,
                replace_range,
                ..
            } => return self.insert_completion(edit, replace_range, &insert_text),
            AutocompleteKeyOutcome::Navigated(_) => return KeyOutcome::Highlighted,
            AutocompleteKeyOutcome::Dismissed => {
                self.completions_closed = true;
                return KeyOutcome::Handled;
            }
            AutocompleteKeyOutcome::Ignored => {}
        }
        if shift {
            return KeyOutcome::Ignored;
        }
        let recalled = match ev.key {
            Key::Up if at_edge(true) => {
                let attached = self.attachments.attached(edit).into_iter().cloned();
                self.history.navigate_up(|| HistoryEntry {
                    text: edit.text.clone(),
                    attachments: attached.collect(),
                })
            }
            Key::Down if at_edge(false) => self.history.navigate_down(),
            _ => None,
        };
        let Some(entry) = recalled else {
            return KeyOutcome::Ignored;
        };
        self.attachments
            .recall(edit, &entry.text, &entry.attachments);
        self.close_completions();
        KeyOutcome::Handled
    }

    /// Turns a bare `/resume` into the list of conversations. `false` for anything else.
    pub fn expand_resume(&mut self, edit: &mut TextEdit) -> bool {
        if SlashCommand::parse(&edit.text) != Some((SlashCommand::Resume, "")) {
            return false;
        }
        edit.replace_text_recorded("/resume ");
        self.refresh_autocomplete(edit);
        true
    }

    /// Takes the message out of the composer, clearing it but keeping its focus.
    /// `record` is false for messages that must not reach the Up/Down history.
    #[must_use]
    pub fn take_submission(
        &mut self,
        edit: &mut TextEdit,
        record: bool,
    ) -> Option<ComposerSubmission> {
        let payload = self.attachments.build_payload(edit);
        if payload.text.trim().is_empty() {
            return None;
        }
        if record {
            let attached = self.attachments.attached(edit).into_iter().cloned();
            self.history.push(edit.text.clone(), attached.collect());
        } else {
            self.history.reset();
        }
        let draft = ComposerDraft {
            edit: edit.clone(),
            attachments: std::mem::take(&mut self.attachments),
        };
        edit.clear();
        self.autocomplete.dismiss();
        Some(ComposerSubmission { payload, draft })
    }

    /// Inserts pasted or Vi-extracted text: several lines or a long one as a pill, else as text.
    pub fn insert_pasted_text(
        &mut self,
        edit: &mut TextEdit,
        raw_text: &str,
    ) -> Result<(), String> {
        let mut text = normalize_pasted_text(raw_text);
        if text.is_empty() {
            return Ok(());
        }
        let result = if should_collapse_pasted_text(&text) {
            attachment::truncate_text(&mut text, MAX_TEXT_SNIPPET_BYTES, "\n… [truncated]");
            let content = AttachmentContent::Snippet(text.into());
            self.attachments.attach(edit, "", content)
        } else {
            edit.insert(&text);
            Ok(())
        };
        self.refresh_autocomplete(edit);
        result
    }

    /// Handles a paste: files, else text, else an image. `mention_root` is as in
    /// [`IngestRequest`].
    pub fn paste(
        &mut self,
        edit: &mut TextEdit,
        content: &ClipboardContent,
        mention_root: Option<PathBuf>,
    ) -> PasteOutcome {
        if !content.files().is_empty() {
            let paths = content.files().to_vec();
            return PasteOutcome::Read(self.begin_ingest(IngestSource::Drop, paths, mention_root));
        }
        let text = content.text();
        if !text.is_empty() {
            if self.attachments.insert_with_pills(edit, text) {
                return PasteOutcome::Done(Ok(()));
            }
            if let Some(paths) = pasted_image_paths(text) {
                let source = IngestSource::PastedText(text.to_string());
                return PasteOutcome::Read(self.begin_ingest(source, paths, None));
            }
            return PasteOutcome::Done(self.insert_pasted_text(edit, text));
        }
        let Some(image) = content.image() else {
            return PasteOutcome::Ignored;
        };
        // Checked first, because attaching copies the bytes.
        if image.png().len() > MAX_SINGLE_ATTACHMENT_BYTES {
            return PasteOutcome::Done(Err("Pasted image exceeds the 10 MB limit.".to_string()));
        }
        let content = AttachmentContent::Image(image.png().into());
        PasteOutcome::Done(self.attachments.attach(edit, "", content))
    }

    /// Starts reading files. The caller runs the request and passes the result to
    /// [`Self::finish_ingest`].
    pub fn begin_ingest(
        &mut self,
        source: IngestSource,
        paths: Vec<PathBuf>,
        mention_root: Option<PathBuf>,
    ) -> IngestRequest {
        self.last_ingest += 1;
        self.loading.push(self.last_ingest);
        IngestRequest {
            id: self.last_ingest,
            source,
            paths,
            mention_root,
        }
    }

    /// Inserts files that were read at the caret. Returns what to tell the user.
    pub fn finish_ingest(&mut self, edit: &mut TextEdit, batch: IngestBatch) -> Vec<String> {
        let Some(at) = self.loading.iter().position(|id| *id == batch.id) else {
            return Vec::new();
        };
        self.loading.remove(at);
        // Text changed after Enter is not what the user asked to send.
        let unchanged = self.held.as_deref() == Some(edit.text.as_str());
        let mut complete = true;
        let mut notices = Vec::new();
        for item in batch.items {
            let refused = match item {
                IngestItem::Attach { label, content } => {
                    self.attachments.attach(edit, &label, content).err()
                }
                IngestItem::Mentions(mentions) => {
                    attachment::insert_spaced(edit, |e| e.insert(&mentions));
                    None
                }
                IngestItem::Paste(raw) => self.insert_pasted_text(edit, &raw).err(),
                IngestItem::Notice(notice) => {
                    notices.push(notice);
                    None
                }
                IngestItem::Rejected(reason) => Some(reason),
            };
            if let Some(reason) = refused {
                complete = false;
                if !notices.contains(&reason) {
                    notices.push(reason);
                }
            }
        }
        self.held = (unchanged && complete).then(|| edit.text.clone());
        notices
    }

    /// Remembers to send the message once its files are read. `false` when none are loading.
    pub fn hold_until_loaded(&mut self, edit: &TextEdit) -> bool {
        if self.loading.is_empty() {
            return false;
        }
        self.held = Some(edit.text.clone());
        true
    }

    /// Whether a held message can be sent now. Asks only once.
    pub fn take_ready(&mut self, edit: &TextEdit) -> bool {
        self.loading.is_empty() && self.held.take().is_some_and(|text| text == edit.text)
    }

    fn loading_label(&self) -> Option<&'static str> {
        if self.loading.is_empty() {
            None
        } else if self.held.is_some() {
            Some("Sending once attached…")
        } else {
            Some("Attaching…")
        }
    }

    /// Notes which pill is under the pointer. Returns whether that changed.
    pub fn hover(&mut self, edit: &TextEdit, offset: Option<usize>) -> bool {
        let id = offset
            .and_then(|at| self.attachments.at_offset(edit, at))
            .map(|att| att.id.clone());
        let changed = self.hovered != id;
        self.hovered = id;
        changed
    }

    fn hovered_help(&self) -> Option<&str> {
        let att = self.attachments.get(self.hovered.as_deref()?)?;
        Some(&att.help)
    }
}

/// Puts an accepted `@file` or `:character` in place of `range`. Returns `true` for a folder,
/// which goes on to its files.
pub(crate) fn insert_mention(
    edit: &mut TextEdit,
    cwd: &Path,
    range: Range<usize>,
    insert: &str,
) -> bool {
    if let Some(mention) = insert.strip_prefix('@') {
        if mention.ends_with('/') {
            splice(edit, range, insert);
            return true;
        }
        let (path, _) = file_index::split_line_range(mention);
        frecency::record(cwd, path);
    }
    edit.undo_group(|e| {
        e.replace_with_pill(range, format!("{MENTION_PILL}{insert}"), insert);
        match e.text[e.focus..].chars().next() {
            Some(' ') => e.set_caret(e.focus + 1),
            Some(c) if c.is_whitespace() => {}
            _ => e.insert(" "),
        }
    });
    false
}

/// Replaces `range` through the editor so other marks, pills and undo history survive.
fn splice(edit: &mut TextEdit, range: Range<usize>, insert_text: &str) {
    edit.undo_group(|e| {
        e.set_selection(range.start, range.end);
        e.insert(insert_text);
    });
}
