//! "Always allow": the third answer to a proposed command.

use boxxy_claw::engine::permissions::{CommandRequest, Place, decide_command};
use boxxy_claw_widget::{OverlayState, Proposal};
use boxxy_settings::Settings;

use super::{ClawEffect, PaneState};

impl PaneState {
    /// Takes over what the user typed into the proposal, and what could always be allowed now.
    pub fn edit_claw_proposal(&mut self, text: &str) {
        let overlay = self.overlay_mut();
        overlay.proposal_text = text.to_string();
        if let OverlayState::Action(Proposal::Command {
            rule,
            cwd: Some(cwd),
            ..
        }) = &mut overlay.overlay_state
        {
            let request = CommandRequest {
                command: text,
                cwd,
                cwd_is_known: true,
                place: Place::Terminal,
                vibe: false,
            };
            *rule = decide_command(&Settings::load(), request).into_rule();
        }
    }

    pub(super) fn always_allow_proposal(&mut self) -> Vec<ClawEffect> {
        let OverlayState::Action(proposal) = &self.overlay_mut().overlay_state else {
            return Vec::new();
        };
        let Some(rule) = proposal.rule().cloned() else {
            return Vec::new();
        };
        let answer = self.resolve_proposal(true);
        if answer.is_empty() {
            return answer;
        }
        std::iter::once(ClawEffect::AllowCommand(rule))
            .chain(answer)
            .collect()
    }
}
