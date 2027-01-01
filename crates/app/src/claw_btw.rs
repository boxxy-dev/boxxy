//! The side question (`/btw`) over the window: its dialog, its keys and its text field.

#![forbid(unsafe_code)]

use boxxy_claw_widget::{
    AskEvent, AskField, BtwAction, BtwPage, ClawInputBinding, ClawInputHost, CompletionSource,
    KeyOutcome, OverlayAction, ask_completions_key, btw_dialog_view,
};
use boxxy_core_widgets::{autocomplete_row_key, autocomplete_scroll_key};
use boxxy_terminal::PaneState;
use boxxy_window::AppWindowState;
use rune::{El, Ime, Key, KeyEvent, Mods, Tx};
use rune_kit::Kit;

use crate::live::LiveSession;
use crate::live_claw::vibe_allowed;

/// The pane whose side question covers the window. Other dialogs of the window come first.
fn btw_pane(win: &AppWindowState) -> Option<&PaneState> {
    if win.has_open_dialog() || win.tab_overview.open {
        return None;
    }
    let pane = win.active_tab()?.terminal.active_pane()?;
    pane.is_btw_open().then_some(pane)
}

impl LiveSession {
    /// Opens the side question of the active pane.
    pub(crate) fn open_btw(&self) {
        {
            let mut win = self.window.borrow_mut();
            let pane = win
                .active_tab_mut()
                .and_then(|t| t.terminal.active_pane_mut());
            if let Some(pane) = pane {
                pane.open_btw();
            }
        }
        self.sync_modal_toast_state(false);
    }

    /// Whether the answer of a pane's side question may open over the window: not for a pane in
    /// the background, and not while the user writes, as the dialog takes the keyboard.
    pub(crate) fn may_open_btw_answer(&self, inputs: &ClawInputHost, pane_id: &str) -> bool {
        let win = self.window.borrow();
        let is_active = win
            .active_tab()
            .and_then(|t| t.terminal.active_pane())
            .is_some_and(|p| p.id == pane_id);
        let is_writing = inputs
            .get(pane_id)
            .is_some_and(|i| !i.composer.text.is_empty() || i.proposal.focused);
        is_active && !is_writing
    }

    /// The dialog over the window, if a side question is open.
    pub(crate) fn btw_dialog<S: 'static>(
        &self,
        [w, h]: [f32; 2],
        kit: &Kit,
        inputs: &ClawInputBinding<'_, S>,
        get_live: impl Fn(&S) -> &Self + Clone + 'static,
    ) -> Option<El> {
        let win = self.window.borrow();
        let pane = btw_pane(&win)?;
        let pane_id = pane.id.clone();
        btw_dialog_view(
            pane.btw()?,
            &inputs.for_pane(&pane.id)?,
            [w, h],
            kit,
            move |s: &mut S, action, tx: &mut Tx| {
                let live = get_live(s).clone();
                live.apply_claw_action(&pane_id, OverlayAction::Btw(action), tx);
            },
        )
    }

    /// Handles keys while the dialog is open: Escape closes the suggestions and then the dialog,
    /// and `c` copies the answer. `None` when it is closed; `Some(false)` leaves the key to the
    /// dialog's own controls.
    pub(crate) fn btw_key_capture(&self, ev: &KeyEvent, tx: &mut Tx) -> Option<bool> {
        let (pane_id, page) = {
            let win = self.window.borrow();
            let pane = btw_pane(&win)?;
            (pane.id.clone(), pane.btw()?.page?)
        };
        let action = match &ev.key {
            _ if ev.mods.ctrl || ev.mods.alt || ev.mods.logo => return Some(false),
            Key::Escape if self.close_ask_list(&pane_id) => return Some(true),
            Key::Escape => BtwAction::Close,
            Key::Text(c) if page == BtwPage::Answer && c.eq_ignore_ascii_case("c") => {
                BtwAction::Copy
            }
            _ => return Some(false),
        };
        self.apply_claw_action(&pane_id, OverlayAction::Btw(action), tx);
        Some(true)
    }

    /// Closes the question's suggestions. `false` when there are none.
    fn close_ask_list(&self, pane_id: &str) -> bool {
        let mut win = self.window.borrow_mut();
        let aux = win.pane_mut(pane_id).and_then(|p| p.aux.as_mut());
        let Some(btw) = aux.map(|a| &mut a.claw_overlay.btw) else {
            return false;
        };
        let open = btw.is_asking() && btw.ask.list.open;
        if open {
            btw.ask.close_list();
        }
        open
    }

    /// Handles input in the question's field. The result says whether the event was consumed.
    pub(crate) fn handle_ask_event(
        &self,
        inputs: &mut ClawInputHost,
        pane_id: &str,
        event: AskEvent<'_>,
        tx: &mut Tx,
    ) -> bool {
        if matches!(event, AskEvent::Edited) {
            self.refresh_completion_context(pane_id);
        }
        let outcome = {
            let mut win = self.window.borrow_mut();
            let (Some(pane), Some(input)) = (win.pane_mut(pane_id), inputs.get_mut(pane_id)) else {
                return false;
            };
            let overlay = &mut pane.aux_mut().claw_overlay;
            let cwd = &overlay.msgbar.completion_ctx.cwd;
            let ask = &mut overlay.btw.ask;
            let edit = &mut input.ask;
            match event {
                AskEvent::Edited => {
                    ask.edited(edit, cwd);
                    KeyOutcome::Highlighted
                }
                AskEvent::CaretMoved => {
                    ask.caret_moved(edit, cwd);
                    return true;
                }
                AskEvent::Key(ev) => ask.handle_key(edit, ev, cwd),
                AskEvent::AcceptCompletion(index) => {
                    edit.focused = true;
                    ask.accept(edit, index, cwd)
                }
                AskEvent::Submit => {
                    let question = edit.text.clone();
                    drop(win);
                    self.submit_btw(pane_id, &question, tx);
                    return true;
                }
            }
        };
        match outcome {
            KeyOutcome::Ignored => return false,
            KeyOutcome::Handled | KeyOutcome::Submit => {}
            KeyOutcome::Highlighted => self.reveal_ask_completion(pane_id, tx),
        }
        self.load_completions(inputs, pane_id);
        true
    }

    /// Asks what was written in the side question's dialog.
    fn submit_btw(&self, pane_id: &str, question: &str, tx: &mut Tx) {
        self.with_claw_pane(pane_id, tx, |pane| {
            let vibe = vibe_allowed(pane);
            pane.submit_btw(question, vibe)
        });
    }

    fn reveal_ask_completion(&self, pane_id: &str, tx: &mut Tx) {
        let win = self.window.borrow();
        let list = win
            .pane(pane_id)
            .and_then(PaneState::btw)
            .map(|b| &b.ask.list);
        if let Some(list) = list.filter(|list| list.open) {
            let key = ask_completions_key(pane_id);
            tx.scroll_into_view_in(
                autocomplete_scroll_key(&key),
                autocomplete_row_key(&key, list.selected_idx),
            );
        }
    }

    /// What the question being written needs loaded. `None` while no question is written.
    pub(crate) fn ask_source(
        &self,
        inputs: &ClawInputHost,
        pane_id: &str,
    ) -> Option<Option<CompletionSource>> {
        let win = self.window.borrow();
        let overlay = &win.pane(pane_id)?.aux.as_ref()?.claw_overlay;
        let edit = &inputs.get(pane_id)?.ask;
        let cwd = &overlay.msgbar.completion_ctx.cwd;
        overlay.btw.is_asking().then(|| AskField::source(edit, cwd))
    }

    /// Types into the question during the frame before Rune has focused it.
    pub(crate) fn type_into_unfocused_ask(
        &self,
        inputs: &mut ClawInputHost,
        ev: &KeyEvent,
        tx: &mut Tx,
    ) -> bool {
        let Some(pane_id) = self.focused_ask(inputs, tx) else {
            return false;
        };
        if self.handle_ask_event(inputs, &pane_id, AskEvent::Key(ev), tx) {
            return true;
        }
        if ev.key == Key::Enter && ev.mods == Mods::NONE {
            return self.handle_ask_event(inputs, &pane_id, AskEvent::Submit, tx);
        }
        if let Some(input) = inputs.get_mut(&pane_id) {
            input.ask.key(ev, None);
        }
        self.handle_ask_event(inputs, &pane_id, AskEvent::Edited, tx)
    }

    /// [`Self::type_into_unfocused_ask`] for input methods.
    pub(crate) fn ime_into_unfocused_ask(
        &self,
        inputs: &mut ClawInputHost,
        ime: &Ime,
        tx: &mut Tx,
    ) -> bool {
        let Some(pane_id) = self.focused_ask(inputs, tx) else {
            return false;
        };
        if let Some(input) = inputs.get_mut(&pane_id) {
            input.ask.ime(ime);
        }
        self.handle_ask_event(inputs, &pane_id, AskEvent::Edited, tx)
    }

    /// The pane whose question should have the keyboard, while no text field has it.
    fn focused_ask(&self, inputs: &ClawInputHost, tx: &Tx) -> Option<String> {
        if tx.text_focused() {
            return None;
        }
        let win = self.window.borrow();
        let pane = btw_pane(&win)
            .filter(|p| p.btw().is_some_and(boxxy_claw_widget::BtwState::is_asking))?;
        inputs.get(&pane.id)?.ask.focused.then(|| pane.id.clone())
    }
}
