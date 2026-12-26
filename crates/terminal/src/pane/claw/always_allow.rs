//! "Always allow" and "Trust this folder": the third answer to a proposal.

use boxxy_claw::engine::permissions::{CommandRequest, Place, offer_for_command};
use boxxy_claw_widget::{OverlayState, Proposal};
use boxxy_settings::Settings;

use super::{ClawEffect, PaneState};

impl PaneState {
    /// Takes over what the user typed into the proposal, and what could always be allowed now.
    pub fn edit_claw_proposal(&mut self, text: &str) {
        let vibe = self.is_vibe;
        let overlay = self.overlay_mut();
        overlay.proposal_text = text.to_string();
        if let OverlayState::Action(Proposal::Command {
            rule,
            trust_folder,
            cwd: Some(cwd),
            ..
        }) = &mut overlay.overlay_state
        {
            let request = CommandRequest {
                command: text,
                cwd,
                cwd_is_known: true,
                place: Place::Terminal,
                vibe,
            };
            (*rule, *trust_folder) = offer_for_command(&Settings::load(), request);
        }
    }

    pub(super) fn always_allow_proposal(&mut self) -> Vec<ClawEffect> {
        let OverlayState::Action(proposal) = &self.overlay_mut().overlay_state else {
            return Vec::new();
        };
        let Some(rule) = proposal.rule().cloned() else {
            return Vec::new();
        };
        self.accept_after(ClawEffect::AllowCommand(rule))
    }

    pub(super) fn trust_proposal_folder(&mut self) -> Vec<ClawEffect> {
        let OverlayState::Action(proposal) = &self.overlay_mut().overlay_state else {
            return Vec::new();
        };
        let Some(folder) = proposal.trust_folder().map(str::to_string) else {
            return Vec::new();
        };
        self.accept_after(ClawEffect::TrustVibeFolder(folder))
    }

    /// Accepts the proposal, with `save` before the answer.
    fn accept_after(&mut self, save: ClawEffect) -> Vec<ClawEffect> {
        let answer = self.resolve_proposal(true);
        if answer.is_empty() {
            return answer;
        }
        std::iter::once(save).chain(answer).collect()
    }
}
