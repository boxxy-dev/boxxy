//! Side questions: opening the session they need, and losing it.

use boxxy_claw_protocol::ClawMessage;
use boxxy_claw_protocol::characters::INCOGNITO_CHARACTER_ID;
use boxxy_claw_widget::{
    BtwAction, BtwAgent, BtwEffect, BtwStatus, ComposerOp, ComposerSubmission, PriorExchange,
};

use super::{ClawEffect, Outgoing, PROMPT_SNAPSHOT_LINES, PaneState};

impl PaneState {
    /// Shows the side question over the drawer: a field to write one, the one in flight, or an
    /// answer that has not been read.
    pub fn open_btw(&mut self) {
        if !self.is_claw_drawer_visible() {
            self.open_claw_with_extracted_text(None);
        }
        let _ = self.apply_btw_action(BtwAction::Open, false);
    }

    #[must_use]
    pub fn is_btw_open(&self) -> bool {
        self.aux
            .as_ref()
            .is_some_and(|a| a.claw_overlay.btw.is_open())
    }

    pub(super) fn apply_btw_action(
        &mut self,
        action: BtwAction,
        vibe_allowed: bool,
    ) -> Vec<ClawEffect> {
        self.sync_btw_agent();
        let was_open = self.is_btw_open();
        let effects = match self.overlay_mut().btw.apply(action) {
            Some(BtwEffect::Cancel(id)) => self.cancel_btw(id),
            Some(BtwEffect::Ask { question, prior }) => self.ask_btw(question, prior, vibe_allowed),
            Some(BtwEffect::Viewer(effect)) => vec![ClawEffect::Viewer(effect)],
            None => Vec::new(),
        };
        self.focus_composer_after_btw(was_open);
        effects
    }

    /// Shows an answer that just arrived while the drawer is open, or only tells about it when
    /// the dialog may not open now. A closed drawer has already told about it.
    pub fn present_btw_answer(&mut self, may_open: bool) -> Vec<ClawEffect> {
        let Some(btw) = self.btw().filter(|b| b.status == BtwStatus::UnreadReady) else {
            return Vec::new();
        };
        if !self.is_claw_drawer_visible() {
            return Vec::new();
        }
        if may_open {
            return self.apply_btw_action(BtwAction::Open, false);
        }
        let name = btw.last.as_ref().map_or("", |last| last.agent.name.trim());
        let who = if name.is_empty() { "Claw" } else { name };
        vec![ClawEffect::Notify {
            title: format!("{who} answered your /btw question — click BTW Ready to view"),
            body: None,
        }]
    }

    /// Asks what was written in the dialog, and closes it.
    pub fn submit_btw(&mut self, question: &str, vibe_allowed: bool) -> Vec<ClawEffect> {
        let question = question.trim();
        if question.is_empty() {
            return Vec::new();
        }
        let was_open = self.is_btw_open();
        let prior = self.overlay_mut().btw.follow_up.take();
        let effects = self.ask_btw(question.to_string(), prior, vibe_allowed);
        self.focus_composer_after_btw(was_open);
        effects
    }

    /// `/btw` opens the dialog, and `/btw question` asks at once.
    pub(super) fn run_btw_command(
        &mut self,
        question: &str,
        submission: ComposerSubmission,
        vibe_allowed: bool,
    ) -> Vec<ClawEffect> {
        if self.overlay_mut().btw.is_loading() {
            if !question.is_empty() {
                let draft = Box::new(submission.draft);
                self.overlay_mut().msgbar.queue(ComposerOp::Restore(draft));
            }
            self.open_btw();
            return Vec::new();
        }
        if question.is_empty() {
            self.open_btw();
            return Vec::new();
        }
        if !submission.payload.images.is_empty() {
            return self.refuse(
                submission.draft,
                "Side questions cannot carry pictures",
                "Mention the picture's file with @ instead.",
            );
        }
        self.ask_btw(question.to_string(), None, vibe_allowed)
    }

    fn ask_btw(
        &mut self,
        question: String,
        prior: Option<PriorExchange>,
        vibe_allowed: bool,
    ) -> Vec<ClawEffect> {
        let open = self.open_if_needed(vibe_allowed);
        self.sync_btw_agent();
        let private = self.overlay_mut().incognito;
        let btw = &mut self.overlay_mut().btw;
        let request_id = btw.start(question.clone(), prior.clone());
        let (cwd, snapshot) = if private {
            (String::new(), None)
        } else {
            (
                self.working_dir.clone().unwrap_or_default(),
                self.request_snapshot(PROMPT_SNAPSHOT_LINES, 0),
            )
        };
        self.send_claw(Outgoing::Btw {
            request_id,
            question,
            prior,
            cwd,
            snapshot,
        });
        open.into_iter().collect()
    }

    /// Names the character that would answer a question asked now.
    pub(super) fn sync_btw_agent(&mut self) {
        let overlay = self.overlay_mut();
        if overlay.btw.is_loading() {
            return;
        }
        let character_id = if overlay.incognito {
            Some(INCOGNITO_CHARACTER_ID.to_string())
        } else {
            overlay.picker.selected_id.clone()
        };
        overlay.btw.agent = BtwAgent {
            name: overlay.agent_name.clone().unwrap_or_default(),
            character_id: character_id.unwrap_or_default(),
        };
    }

    fn cancel_btw(&self, id: uuid::Uuid) -> Vec<ClawEffect> {
        let cancel = ClawMessage::CancelBtw {
            request_id: Some(id),
        };
        self.post_if_open(cancel).into_iter().collect()
    }

    /// Forgets the side question of the previous conversation.
    pub(super) fn reset_btw(&mut self) -> Vec<ClawEffect> {
        let was_open = self.is_btw_open();
        let pending = self.overlay_mut().btw.reset_session();
        self.focus_composer_after_btw(was_open);
        pending.map_or_default(|id| self.cancel_btw(id))
    }

    /// Ends a side question that will get no answer. It can be retried.
    pub(super) fn lose_btw(&mut self, message: &str) {
        if let Some(aux) = self.aux.as_mut() {
            aux.claw_overlay.btw.fail(message);
        }
    }

    fn focus_composer_after_btw(&mut self, was_open: bool) {
        if was_open && !self.is_btw_open() && self.is_claw_drawer_visible() {
            self.overlay_mut().msgbar.queue(ComposerOp::Focus);
        }
    }
}

/// Whether a side question is among messages that were held back.
pub(super) fn holds_btw(pending: &[Outgoing]) -> bool {
    pending
        .iter()
        .any(|out| matches!(out, Outgoing::Btw { .. }))
}
