//! Vibe Mode runs commands without asking, so it only turns on in a folder the user trusts.

use boxxy_claw_protocol::ClawMessage;
use boxxy_claw_widget::VibePrompt;
use boxxy_settings::validate_vibe_trusted_dir;

use super::{ClawEffect, PaneState};

impl PaneState {
    /// Turns Vibe Mode on or off, or asks first. `allowed` says whether the folder is trusted.
    pub(super) fn toggle_vibe(&mut self, allowed: bool) -> Vec<ClawEffect> {
        let on = !self.overlay_mut().msgbar.is_vibe;
        if !on || allowed {
            return self.set_vibe(on);
        }
        let dir = self.working_dir.clone().unwrap_or_default();
        let overlay = self.overlay_mut();
        overlay.msgbar.plus_open = false;
        overlay.vibe_prompt = Some(match validate_vibe_trusted_dir(&dir) {
            Ok(dir) => VibePrompt::Trust(dir),
            Err(reason) => VibePrompt::Refused(reason.to_string()),
        });
        Vec::new()
    }

    /// Trusts the folder the question was about, wherever the shell is by now.
    pub(super) fn trust_vibe_folder(&mut self) -> Vec<ClawEffect> {
        let Some(VibePrompt::Trust(dir)) = self.overlay_mut().vibe_prompt.take() else {
            return Vec::new();
        };
        self.is_vibe = true;
        self.overlay_mut().msgbar.is_vibe = true;
        vec![ClawEffect::TrustVibeFolder(dir)]
    }

    fn set_vibe(&mut self, on: bool) -> Vec<ClawEffect> {
        self.is_vibe = on;
        self.overlay_mut().msgbar.is_vibe = on;
        self.post_if_open(ClawMessage::ToggleVibe(on))
            .into_iter()
            .collect()
    }
}
