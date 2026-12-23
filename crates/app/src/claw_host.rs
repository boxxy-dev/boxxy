//! Keeps each pane's Claw text fields ([`ClawInputHost`], owned by `BootstrapState` so Rune can
//! borrow them) in step with the panes behind the window's `RefCell`.

use std::path::PathBuf;

use boxxy_claw_protocol::SlashCommand;
use boxxy_claw_widget::{
    ClawInput, ClawInputHost, ComposerEvent, IngestSource, KeyOutcome, OverlayMode, PasteOutcome,
    completions_key, composer_field_key, msgbar::history,
};
use boxxy_core_widgets::{autocomplete_row_key, autocomplete_scroll_key};
use boxxy_settings::Settings;
use boxxy_window::AppWindowState;
use rune::{Ime, Key, KeyEvent, Mods, TextEdit, Tx};

use crate::live::LiveSession;
use crate::windows;

impl LiveSession {
    /// Creates fields for open drawers, applies queued edits, keeps composer focus on the active
    /// pane and drops the fields of closed panes. Returns `true` when something visible changed.
    pub(crate) fn sync_claw_inputs(&self, inputs: &mut ClawInputHost) -> bool {
        let mut win = self.window.borrow_mut();
        let mut changed = windows::take_drafts(&win, inputs);
        for pane in win
            .tabs
            .iter_mut()
            .flat_map(|t| t.terminal.panes.values_mut())
        {
            let Some(aux) = pane.aux.as_deref_mut() else {
                continue;
            };
            let msgbar = &mut aux.claw_overlay.msgbar;
            if aux.claw_drawer_open || msgbar.has_pending() || aux.claw_overlay.btw.is_open() {
                if inputs.get(&pane.id).is_none() {
                    changed = true;
                    history::load();
                    if !pane.is_claw_active {
                        msgbar.is_web_search = Settings::load().web_search_on_by_default;
                    }
                }
                let input = inputs.ensure(&pane.id);
                changed |= msgbar.apply_pending(&mut input.composer);
                let overlay = &mut aux.claw_overlay;
                if std::mem::take(&mut overlay.proposal_changed) {
                    let mut edit = TextEdit::new(&overlay.proposal_text);
                    edit.focused = overlay.mode == OverlayMode::Bookmark && edit.text.is_empty();
                    if edit.focused {
                        input.composer.focused = false;
                    }
                    input.proposal = edit;
                    changed = true;
                }
                let btw = &mut overlay.btw;
                if std::mem::take(&mut btw.reset_field) {
                    input.ask = TextEdit::new("");
                    input.ask.focused = true;
                    changed = true;
                }
                if btw.is_open() {
                    // The dialog has the keyboard until it closes.
                    input.composer.focused = false;
                    input.proposal.focused = false;
                }
                input.ask.focused &= btw.is_asking();
            }
        }
        changed |= sync_store_search(&win, &mut inputs.store_search);
        changed |= sync_tab_search(&mut win, &mut inputs.tab_search);
        changed |= sync_commit_range(&win, &mut inputs.commit_range);
        changed |= self.sync_composer_focus(&mut win, inputs);
        for pane in win
            .tabs
            .iter_mut()
            .flat_map(|t| t.terminal.panes.values_mut())
        {
            if let Some(aux) = pane.aux.as_deref_mut() {
                aux.claw_input_focused =
                    aux.claw_drawer_open && inputs.get(&pane.id).is_some_and(ClawInput::is_focused);
            }
        }
        windows::leave_drafts(self, &win, inputs);
        changed
    }

    /// Clicking another pane's composer activates that pane; switching panes any other way takes
    /// focus from the composer left behind.
    fn sync_composer_focus(&self, win: &mut AppWindowState, inputs: &mut ClawInputHost) -> bool {
        let mut last_active = self.last_active_pane.borrow_mut();
        let Some(tab) = win.active_tab_mut() else {
            return false;
        };
        let switched = *last_active != tab.terminal.active_pane_id;
        let stray = tab
            .terminal
            .panes
            .keys()
            .find(|id| {
                **id != tab.terminal.active_pane_id
                    && inputs.get(id).is_some_and(ClawInput::is_focused)
            })
            .cloned();
        let changed = stray.is_some();
        if let Some(id) = stray {
            if switched {
                if let Some(input) = inputs.get_mut(&id) {
                    input.composer.focused = false;
                    input.proposal.focused = false;
                }
            } else {
                tab.terminal.focus_pane(&id);
            }
        }
        if *last_active != tab.terminal.active_pane_id {
            last_active.clone_from(&tab.terminal.active_pane_id);
        }
        changed
    }

    /// Handles composer input. The result says whether the event was consumed.
    pub(crate) fn handle_composer_event(
        &self,
        inputs: &mut ClawInputHost,
        pane_id: &str,
        event: ComposerEvent<'_>,
        tx: &mut Tx,
    ) -> bool {
        let event = match event {
            ComposerEvent::Ask(event) => return self.handle_ask_event(inputs, pane_id, event, tx),
            other => other,
        };
        if matches!(event, ComposerEvent::Edited | ComposerEvent::Submit) {
            self.refresh_completion_context(pane_id);
        }
        let outcome = {
            let mut win = self.window.borrow_mut();
            let (Some(pane), Some(input)) = (win.pane_mut(pane_id), inputs.get_mut(pane_id)) else {
                return false;
            };
            let cwd = pane.working_dir.clone().map(PathBuf::from);
            let overlay = &mut pane.aux_mut().claw_overlay;
            let private = overlay.incognito;
            let mention_root = cwd.filter(|_| !private);
            let msgbar = &mut overlay.msgbar;
            let edit = &mut input.composer;
            match event {
                ComposerEvent::Edited => {
                    msgbar.refresh_autocomplete(edit);
                    KeyOutcome::Highlighted
                }
                ComposerEvent::CaretMoved => {
                    msgbar.caret_moved(edit);
                    return true;
                }
                ComposerEvent::Key(ev) => {
                    let field = composer_field_key(pane_id);
                    let one_line = !edit.text.contains('\n');
                    msgbar.handle_key(edit, ev, |top| {
                        tx.input_at_visual_edge(&field, top).unwrap_or(one_line)
                    })
                }
                ComposerEvent::Paste(content) => {
                    let outcome = msgbar.paste(edit, content, mention_root);
                    drop(win);
                    match outcome {
                        PasteOutcome::Ignored => return false,
                        PasteOutcome::Done(Ok(())) => {}
                        PasteOutcome::Done(Err(reason)) => self.notify(reason, None),
                        PasteOutcome::Read(request) => self.read_files(pane_id, request),
                    }
                    return true;
                }
                ComposerEvent::DropHover(over) => {
                    msgbar.drop_hover = over;
                    return true;
                }
                ComposerEvent::Drop(paths) => {
                    msgbar.drop_hover = false;
                    edit.focused = true;
                    let request =
                        msgbar.begin_ingest(IngestSource::Drop, paths.to_vec(), mention_root);
                    drop(win);
                    self.read_files(pane_id, request);
                    return true;
                }
                ComposerEvent::Hover(offset) => {
                    if !msgbar.hover(edit, offset) {
                        tx.live_only();
                    }
                    return true;
                }
                ComposerEvent::AcceptCompletion(idx) => {
                    edit.focused = true;
                    msgbar.accept_completion(edit, Some(idx))
                }
                ComposerEvent::Submit => KeyOutcome::Submit,
                ComposerEvent::Ask(_) => return false,
                ComposerEvent::ProposalEdited => {
                    overlay.proposal_text.clone_from(&input.proposal.text);
                    return true;
                }
            }
        };
        match outcome {
            KeyOutcome::Ignored => return false,
            KeyOutcome::Handled => {}
            KeyOutcome::Highlighted => self.reveal_completion(pane_id, tx),
            KeyOutcome::Submit => self.submit_composer(inputs, pane_id, tx),
        }
        self.load_completions(inputs, pane_id);
        true
    }

    /// Scrolls the highlighted suggestion into view.
    fn reveal_completion(&self, pane_id: &str, tx: &mut Tx) {
        let win = self.window.borrow();
        let list = win
            .pane(pane_id)
            .and_then(|p| p.aux.as_ref())
            .map(|a| &a.claw_overlay.msgbar.autocomplete)
            .filter(|list| list.open);
        if let Some(list) = list {
            let key = completions_key(pane_id);
            tx.scroll_into_view_in(
                autocomplete_scroll_key(&key),
                autocomplete_row_key(&key, list.selected_idx),
            );
        }
    }

    fn submit_composer(&self, inputs: &mut ClawInputHost, pane_id: &str, tx: &mut Tx) {
        let submission = {
            let mut win = self.window.borrow_mut();
            let (Some(pane), Some(input)) = (win.pane_mut(pane_id), inputs.get_mut(pane_id)) else {
                return;
            };
            let overlay = &mut pane.aux_mut().claw_overlay;
            let private = overlay.incognito;
            let msgbar = &mut overlay.msgbar;
            let edit = &mut input.composer;
            if msgbar.hold_until_loaded(edit) || !private && msgbar.expand_resume(edit) {
                return;
            }
            let command = SlashCommand::parse(&edit.text).map(|(cmd, _)| cmd);
            let record = match command {
                Some(SlashCommand::Incognito) => false,
                // It only opens the question in flight, and stays in the composer.
                Some(SlashCommand::Btw) => !overlay.btw.is_loading(),
                _ => true,
            };
            msgbar.take_submission(edit, !private && record)
        };
        if let Some(submission) = submission {
            self.submit_claw(pane_id, submission, tx);
        }
    }

    /// Types into the active pane's composer during the frame before Rune has focused it, so fast
    /// typing after `Ctrl+/` is neither lost nor sent to the shell.
    pub(crate) fn type_into_unfocused_composer(
        &self,
        inputs: &mut ClawInputHost,
        ev: &KeyEvent,
        tx: &mut Tx,
    ) -> bool {
        let Some(pane_id) = self.claw_focused_pane() else {
            return false;
        };
        if self.handle_composer_event(inputs, &pane_id, ComposerEvent::Key(ev), tx) {
            return true;
        }
        if ev.key == Key::Enter && ev.mods == Mods::NONE {
            return self.handle_composer_event(inputs, &pane_id, ComposerEvent::Submit, tx);
        }
        self.edit_composer(inputs, &pane_id, tx, |edit| {
            edit.key(ev, None);
        });
        true
    }

    /// [`Self::type_into_unfocused_composer`] for input methods.
    pub(crate) fn ime_into_unfocused_composer(
        &self,
        inputs: &mut ClawInputHost,
        ime: &Ime,
        tx: &mut Tx,
    ) -> bool {
        let Some(pane_id) = self.claw_focused_pane() else {
            return false;
        };
        self.edit_composer(inputs, &pane_id, tx, |edit| {
            edit.ime(ime);
        });
        true
    }

    fn claw_focused_pane(&self) -> Option<String> {
        let win = self.window.borrow();
        let pane = win.active_tab()?.terminal.active_pane()?;
        pane.is_claw_input_focused().then(|| pane.id.clone())
    }

    fn edit_composer(
        &self,
        inputs: &mut ClawInputHost,
        pane_id: &str,
        tx: &mut Tx,
        f: impl FnOnce(&mut TextEdit),
    ) {
        if let Some(input) = inputs.get_mut(pane_id) {
            f(&mut input.composer);
        }
        self.handle_composer_event(inputs, pane_id, ComposerEvent::Edited, tx);
    }
}

/// Shows the Store's search in its field, also after the dialog cleared it or closed.
fn sync_store_search(win: &AppWindowState, field: &mut TextEdit) -> bool {
    let search = win.store_dialog.state().and_then(|s| s.search_text());
    let query = search.unwrap_or_default();
    let focused = field.focused && search.is_some();
    if field.text == query && field.focused == focused {
        return false;
    }
    if field.text != query {
        *field = TextEdit::new(query);
    }
    field.focused = focused;
    true
}

/// Keeps the field of the Tabs Overview on the search, which ends with the overview.
fn sync_tab_search(win: &mut AppWindowState, field: &mut TextEdit) -> bool {
    let overview = &mut win.tab_overview;
    let focused =
        overview.search_open && (field.focused || std::mem::take(&mut overview.focus_search));
    if field.text == overview.search_query && field.focused == focused {
        return false;
    }
    if field.text != overview.search_query {
        *field = TextEdit::new(&overview.search_query);
    }
    field.focused = focused;
    true
}

/// Fills the range fields of What's New once they show, with the cursor in the first one.
fn sync_commit_range(win: &AppWindowState, fields: &mut [TextEdit; 2]) -> bool {
    let draft = win.whats_new_dialog.draft.as_ref();
    let shown = win.whats_new_dialog.open && draft.is_some();
    let was_shown = fields.iter().any(|f| !f.text.is_empty() || f.focused);
    let ends = draft.map_or(["", ""], |d| [d.from.as_str(), d.to.as_str()]);
    let mut changed = false;
    for (field, end) in fields.iter_mut().zip(ends) {
        if field.text != end {
            *field = TextEdit::new(end);
            changed = true;
        }
        if !shown && field.focused {
            field.focused = false;
            changed = true;
        }
    }
    if shown && !was_shown {
        fields[0].focused = true;
        changed = true;
    }
    changed
}
