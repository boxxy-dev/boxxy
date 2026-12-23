//! Setting a shortcut by pressing it: what was pressed so far, and what happens to
//! `keybindings.toml`.

use boxxy_keybindings::{Chord, KeyCode, Modifiers, ShortcutId, keymap, reserved_reason};

use super::{PreferencesSubpage, PreferencesUiState};

/// What was pressed since the "Set Shortcut" subpage opened.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ShortcutRecorder {
    /// Waits to be saved.
    pub pending: Option<Chord>,
    /// Save it as a smart shortcut, which goes to the terminal when there is nothing to do.
    pub smart: bool,
    /// Why the last keys cannot be a shortcut.
    pub refused: Option<&'static str>,
}

/// What the buttons of the Shortcuts page and its recorder do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShortcutAction {
    /// Back to the default.
    Reset(ShortcutId),
    AskResetAll,
    CancelResetAll,
    ConfirmResetAll,
    /// Use the recorded keys instead of the current ones.
    Save,
    /// Use the recorded keys besides the current ones.
    Add,
    ToggleSmart,
    /// Forget one of the current shortcuts.
    Remove(Chord),
    /// Turn one of the current shortcuts into a smart one.
    MakeSmart(Chord),
    /// Leave the action without a shortcut.
    Disable,
}

impl PreferencesUiState {
    /// The action whose shortcut is being recorded. It gets every key until the subpage closes.
    #[must_use]
    pub const fn recorded_shortcut(&self) -> Option<ShortcutId> {
        match self.subpage {
            PreferencesSubpage::ShortcutCapture { id } => Some(id),
            _ => None,
        }
    }

    /// Takes one key press while [`Self::recorded_shortcut`] is some action.
    pub fn record_shortcut_key(&mut self, key: KeyCode, modifiers: Modifiers) {
        if self.recorded_shortcut().is_none() {
            return;
        }
        let has_pending = self.shortcut_recorder.pending.is_some();
        match key {
            KeyCode::Escape if modifiers.is_empty() => self.close_recorder(),
            KeyCode::BackSpace if modifiers.is_empty() && has_pending => {
                self.shortcut_recorder = ShortcutRecorder::default();
            }
            KeyCode::BackSpace if modifiers.is_empty() => {
                self.apply_shortcut_action(ShortcutAction::Disable);
            }
            KeyCode::Return if modifiers.is_empty() && has_pending => {
                self.apply_shortcut_action(ShortcutAction::Save);
            }
            _ => {
                let chord = Chord::new(key, modifiers, false);
                self.shortcut_recorder.refused = reserved_reason(chord);
                if self.shortcut_recorder.refused.is_none() {
                    self.shortcut_recorder.pending = Some(chord);
                }
            }
        }
    }

    pub(super) fn apply_shortcut_action(&mut self, action: ShortcutAction) {
        match action {
            ShortcutAction::Reset(id) => {
                boxxy_keybindings::reset_action(id);
                self.close_recorder();
                return;
            }
            ShortcutAction::AskResetAll => {
                self.confirm_reset_shortcuts = true;
                return;
            }
            ShortcutAction::CancelResetAll => {
                self.confirm_reset_shortcuts = false;
                return;
            }
            ShortcutAction::ConfirmResetAll => {
                if std::mem::take(&mut self.confirm_reset_shortcuts) {
                    boxxy_keybindings::reset_all();
                }
                return;
            }
            ShortcutAction::ToggleSmart => {
                self.shortcut_recorder.smart = !self.shortcut_recorder.smart;
                return;
            }
            _ => {}
        }

        let Some(id) = self.recorded_shortcut() else {
            return;
        };
        let mut chords = keymap().chords_for(id).to_vec();
        match action {
            ShortcutAction::Save | ShortcutAction::Add => {
                let Some(mut chord) = self.shortcut_recorder.pending else {
                    return;
                };
                chord.performable = self.shortcut_recorder.smart && id.supports_performable();
                if action == ShortcutAction::Save {
                    chords.clear();
                }
                chords.retain(|c| c.signature() != chord.signature());
                chords.push(chord);
                boxxy_keybindings::set_action_chords(id, chords, true);
                self.close_recorder();
            }
            ShortcutAction::Disable => {
                boxxy_keybindings::set_action_chords(id, Vec::new(), false);
                self.close_recorder();
            }
            ShortcutAction::Remove(chord) => {
                chords.retain(|c| c.signature() != chord.signature());
                boxxy_keybindings::set_action_chords(id, chords, false);
            }
            ShortcutAction::MakeSmart(chord) => {
                for c in &mut chords {
                    c.performable |= c.signature() == chord.signature();
                }
                boxxy_keybindings::set_action_chords(id, chords, false);
            }
            _ => {}
        }
    }

    fn close_recorder(&mut self) {
        self.shortcut_recorder = ShortcutRecorder::default();
        if self.recorded_shortcut().is_some() {
            self.subpage = PreferencesSubpage::None;
        }
    }
}
