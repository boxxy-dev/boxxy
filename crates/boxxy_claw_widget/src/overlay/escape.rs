//! What Escape does in the drawer, most local first.

use super::{OverlayAction, TerminalOverlayState};
use crate::msgbar::MsgBarAction;
use crate::state::OverlayState;

/// How long the first Escape waits for the second.
const ARMED_SECS: f64 = 3.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EscapeOutcome {
    /// Closed a question, a menu, or the completion popup.
    ClosedPopup,
    /// Now asking for a second press.
    Armed,
    Interrupt,
    Reject,
    CloseDrawer,
}

impl TerminalOverlayState {
    /// Handles Escape at `now`. The caller carries out `Interrupt`, `Reject` and `CloseDrawer`.
    /// `repeat` is true for a held key, which must not count as the second press.
    pub fn press_escape(&mut self, now: f64, repeat: bool) -> EscapeOutcome {
        if self.vibe_prompt.is_some() {
            self.apply_action(OverlayAction::AnswerVibePrompt(false));
            return EscapeOutcome::ClosedPopup;
        }
        if self.msgbar.plus_open {
            self.apply_action(OverlayAction::MsgBar(MsgBarAction::ClosePlusMenu));
            return EscapeOutcome::ClosedPopup;
        }
        if self.msgbar.autocomplete.open {
            self.msgbar.close_completions();
            return EscapeOutcome::ClosedPopup;
        }
        match self.overlay_state {
            OverlayState::Thinking => {
                let armed = self.escape_armed_until.is_some_and(|until| now < until);
                if armed && !repeat {
                    self.disarm_escape();
                    return EscapeOutcome::Interrupt;
                }
                if !armed {
                    self.escape_armed_until = Some(now + ARMED_SECS);
                    self.tips.hide();
                }
                EscapeOutcome::Armed
            }
            OverlayState::Action(_) => EscapeOutcome::Reject,
            OverlayState::Idle | OverlayState::Pending => EscapeOutcome::CloseDrawer,
        }
    }

    #[must_use]
    pub const fn is_escape_armed(&self) -> bool {
        self.escape_armed_until.is_some()
    }

    pub(super) const fn disarm_escape(&mut self) {
        self.escape_armed_until = None;
    }
}
