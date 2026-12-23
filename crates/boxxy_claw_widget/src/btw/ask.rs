//! `@file` suggestions for the field where a side question is written.

use std::path::Path;

use boxxy_core_widgets::{AutocompleteKeyOutcome, AutocompleteState};
use rune::{KeyEvent, Mods, TextEdit};

use crate::msgbar::autocomplete::{CompletionSource, file_source, resolve_files};
use crate::msgbar::{KeyOutcome, insert_mention};

/// The text itself lives in `ClawInputHost`. `cwd` is the folder that paths are relative to.
#[derive(Debug, Clone, Default)]
pub struct AskField {
    pub list: AutocompleteState,
    /// Suggestions stay closed until the text changes.
    closed: bool,
}

impl AskField {
    pub fn edited(&mut self, edit: &TextEdit, cwd: &Path) {
        self.closed = false;
        self.update(edit, cwd);
    }

    /// Follows the caret with an open list. Moving it does not open one.
    pub fn caret_moved(&mut self, edit: &TextEdit, cwd: &Path) {
        if self.list.open {
            self.update(edit, cwd);
        }
    }

    /// Shows files that were just listed, if the text still asks for them.
    pub fn files_loaded(&mut self, edit: &TextEdit, cwd: &Path) {
        if edit.focused && !self.closed {
            self.update(edit, cwd);
        }
    }

    pub fn close_list(&mut self) {
        self.list.dismiss();
        self.closed = true;
    }

    /// What the host should load for the suggestions at the caret.
    #[must_use]
    pub fn source(edit: &TextEdit, cwd: &Path) -> Option<CompletionSource> {
        file_source(&edit.text, edit.focus, cwd)
    }

    pub fn handle_key(&mut self, edit: &mut TextEdit, ev: &KeyEvent, cwd: &Path) -> KeyOutcome {
        let shift = ev.mods
            == Mods {
                shift: true,
                ..Mods::NONE
            };
        if ev.mods != Mods::NONE && !shift {
            return KeyOutcome::Ignored;
        }
        let outcome = self.list.handle_key(&ev.key, shift);
        self.apply(edit, outcome, cwd)
    }

    pub fn accept(&mut self, edit: &mut TextEdit, index: usize, cwd: &Path) -> KeyOutcome {
        match self.list.accept(Some(index)) {
            Some(outcome) => self.apply(edit, outcome, cwd),
            None => KeyOutcome::Ignored,
        }
    }

    fn apply(
        &mut self,
        edit: &mut TextEdit,
        outcome: AutocompleteKeyOutcome,
        cwd: &Path,
    ) -> KeyOutcome {
        match outcome {
            AutocompleteKeyOutcome::Accepted {
                insert_text,
                replace_range,
                ..
            } => {
                if insert_mention(edit, cwd, replace_range, &insert_text) {
                    self.edited(edit, cwd);
                }
                KeyOutcome::Handled
            }
            AutocompleteKeyOutcome::Navigated(_) => KeyOutcome::Highlighted,
            AutocompleteKeyOutcome::Dismissed => {
                self.closed = true;
                KeyOutcome::Handled
            }
            AutocompleteKeyOutcome::Ignored => KeyOutcome::Ignored,
        }
    }

    fn update(&mut self, edit: &TextEdit, cwd: &Path) {
        let caret = edit.focus;
        let found = (edit.range() == (caret, caret))
            .then(|| resolve_files(&edit.text, caret, cwd))
            .flatten()
            // A mention that was already accepted is complete.
            .filter(|(range, _)| !edit.pills().any(|(pill, _)| pill.contains(&range.start)));
        match found {
            Some((range, items)) => self.list.show(items, range),
            None => self.list.dismiss(),
        }
    }
}
