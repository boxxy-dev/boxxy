//! Session lifecycle: `None → Claiming → Active → Evicted`, and what a submitted message does in
//! each state.

use std::sync::Arc;

use boxxy_claw_protocol::{
    AgentStatus, ClawMessage, ImageAttachmentMeta, ProjectRules, SlashCommand, SlashSubmitEffect,
    classify_submit_effect,
};
use boxxy_claw_widget::{ComposerDraft, ComposerOp, ComposerSubmission};
use tokio::sync::oneshot;
use uuid::Uuid;

use super::btw::holds_btw;
use super::{
    ClawEffect, MAX_SENT_DRAFTS, OpenGoal, OpenOutcome, OpenRequest, Outgoing,
    PROMPT_SNAPSHOT_LINES, PaneState, SentDraft, daemon,
};
use crate::agent_manager::SubscriptionGuard;

#[derive(Debug)]
pub struct ClawPrompt {
    pub id: Uuid,
    pub text: String,
    pub images: Vec<Arc<[u8]>>,
    pub image_meta: Vec<ImageAttachmentMeta>,
    pub cwd: String,
    pub snapshot: Option<oneshot::Receiver<String>>,
    /// Written by another agent rather than typed here.
    pub from_agent: bool,
}

/// A live session. Dropping it stops its events and its outbox.
pub struct SessionLink {
    id: String,
    attempt: u64,
    outbox: async_channel::Sender<Outgoing>,
    _guard: Option<SubscriptionGuard>,
}

#[derive(Default)]
pub enum ClawSession {
    #[default]
    None,
    /// Waiting for the daemon. Everything sent meanwhile is held in order.
    Claiming {
        attempt: u64,
        pending: Vec<Outgoing>,
        /// The session to return to if this one does not open.
        previous: Option<SessionLink>,
    },
    Active(SessionLink),
    /// Taken over by another pane, which has the conversation now.
    Evicted,
}

impl ClawSession {
    fn link(&self) -> Option<&SessionLink> {
        match self {
            Self::Active(link) => Some(link),
            Self::Claiming { previous, .. } => previous.as_ref(),
            Self::None | Self::Evicted => None,
        }
    }

    #[must_use]
    pub fn is_active(&self) -> bool {
        self.link().is_some()
    }

    #[must_use]
    pub fn id(&self) -> Option<&str> {
        self.link().map(|l| l.id.as_str())
    }

    /// Lets background work reply to this session after the window is released.
    #[must_use]
    pub fn outbox(&self) -> Option<async_channel::Sender<Outgoing>> {
        self.link().map(|l| l.outbox.clone())
    }

    /// Whether events from `attempt` belong to the session shown now.
    #[must_use]
    pub fn accepts(&self, attempt: u64) -> bool {
        self.link().is_some_and(|l| l.attempt == attempt)
    }

    fn send(&mut self, out: Outgoing) {
        match self {
            Self::Active(link) => {
                let _ = link.outbox.try_send(out);
            }
            Self::Claiming { pending, .. } => pending.push(out),
            Self::None | Self::Evicted => {}
        }
    }
}

impl PaneState {
    /// Sends to the session, holds it while claiming, or drops it when there is none.
    pub fn send_claw(&mut self, out: Outgoing) {
        self.claw_mut().session.send(out);
    }

    /// Tells the agent that a shell command ended, which it may be waiting for.
    pub fn report_command_finished(&mut self, exit_code: i32) {
        if self.is_claw_active {
            let out = Outgoing::CommandFinished {
                exit_code,
                cwd: self.working_dir.clone().unwrap_or_default(),
                snapshot: self.request_snapshot(PROMPT_SNAPSHOT_LINES, 0),
            };
            self.send_claw(out);
        } else {
            self.report_finished_to_workspace(exit_code);
        }
    }

    /// Tells the agent which program is running in the shell, or none.
    pub fn report_foreground_process(&mut self) {
        if self.is_claw_active {
            let process_name = self.foreground_process.clone().unwrap_or_default();
            self.send_claw(Outgoing::Message(ClawMessage::ForegroundProcessChanged {
                process_name,
            }));
        } else {
            self.report_status();
        }
    }

    /// Handles a message from the composer. `vibe_allowed` says whether the folder is trusted.
    pub fn submit_claw(
        &mut self,
        submission: ComposerSubmission,
        vibe_allowed: bool,
    ) -> Vec<ClawEffect> {
        let text = submission.payload.text.trim().to_string();
        match SlashCommand::parse(&text) {
            Some((cmd, args)) => self.run_slash_command(cmd, args, submission, vibe_allowed),
            None => self.send_message(submission, vibe_allowed),
        }
    }

    /// Sends a message, opening a session with the selected character first if there is none.
    pub(super) fn send_message(
        &mut self,
        submission: ComposerSubmission,
        vibe_allowed: bool,
    ) -> Vec<ClawEffect> {
        let open = self.open_if_needed(vibe_allowed);
        self.send_prompt(submission, None);
        open.into_iter().collect()
    }

    /// Opens a session with the selected character if there is none.
    pub(super) fn open_if_needed(&mut self, vibe_allowed: bool) -> Option<ClawEffect> {
        if self.has_claw_session() {
            return None;
        }
        let character_id = self.overlay_mut().picker.selected_id.clone();
        let goal = OpenGoal::Start {
            character_id: character_id.unwrap_or_default(),
        };
        Some(self.begin_open(goal, vibe_allowed))
    }

    pub(super) fn is_claiming(&self) -> bool {
        self.claw
            .as_ref()
            .is_some_and(|c| matches!(c.session, ClawSession::Claiming { .. }))
    }

    /// Puts a message that cannot be sent back into the composer and says why.
    pub(super) fn refuse(
        &mut self,
        draft: ComposerDraft,
        title: &str,
        body: &str,
    ) -> Vec<ClawEffect> {
        self.overlay_mut()
            .msgbar
            .queue(ComposerOp::Restore(Box::new(draft)));
        vec![ClawEffect::notify(title, body)]
    }

    /// Reserves the pane for a session that opens in the background.
    fn start_claiming(&mut self) -> u64 {
        let claw = self.claw_mut();
        claw.last_attempt += 1;
        let attempt = claw.last_attempt;
        claw.drawer_awaits_resume = false;
        let previous = match std::mem::take(&mut claw.session) {
            ClawSession::Active(link) => Some(link),
            _ => None,
        };
        claw.session = ClawSession::Claiming {
            attempt,
            pending: Vec::new(),
            previous,
        };
        attempt
    }

    /// Like opening a session, for one the daemon returns together with a reattached shell.
    pub fn expect_claw_session(&mut self) -> u64 {
        self.start_claiming()
    }

    pub(super) fn begin_open(&mut self, goal: OpenGoal, vibe_allowed: bool) -> ClawEffect {
        let attempt = self.start_claiming();
        let pane_id = self.id.clone();
        let overlay = self.overlay_mut();
        overlay.incognito = false;
        let msgbar = &overlay.msgbar;
        let request = OpenRequest {
            pane_id,
            attempt,
            goal,
            vibe: msgbar.is_vibe && vibe_allowed,
            web_search: msgbar.is_web_search,
        };
        self.set_claw_active(true);
        ClawEffect::Open(request)
    }

    pub(super) fn send_prompt(&mut self, submission: ComposerSubmission, text: Option<String>) {
        let ComposerSubmission { payload, draft } = submission;
        let text = text.unwrap_or(payload.text);
        let effect = classify_submit_effect(&text);
        let id = Uuid::new_v4();
        let private = self.overlay_mut().incognito;
        let prompt = ClawPrompt {
            id,
            text,
            images: payload.images,
            image_meta: payload.image_meta,
            cwd: if private {
                String::new()
            } else {
                self.working_dir.clone().unwrap_or_default()
            },
            snapshot: if private {
                None
            } else {
                self.request_snapshot(PROMPT_SNAPSHOT_LINES, 0)
            },
            from_agent: false,
        };
        self.keep_draft(id, draft, effect == SlashSubmitEffect::StartsTurn);
        if effect == SlashSubmitEffect::StartsTurn {
            // The conversation goes on here.
            self.overlay_mut().folder_offer = None;
        }
        self.send_claw(Outgoing::Prompt(prompt));
        match effect {
            SlashSubmitEffect::StartsTurn => {
                self.claw_mut().ignoring_aborted_turn = false;
                self.overlay_mut().enter_waiting_state(None);
            }
            SlashSubmitEffect::CancelAndSettle => {
                self.claw_mut().ignoring_aborted_turn = true;
                self.settle_claw_turn();
                self.overlay_mut().set_idle();
            }
            SlashSubmitEffect::InstantControl | SlashSubmitEffect::FrontendOnly => {}
        }
        self.sync_claw_badge();
    }

    pub(super) fn keep_draft(&mut self, id: Uuid, draft: ComposerDraft, starts_turn: bool) {
        let sent = &mut self.claw_mut().sent;
        if sent.len() == MAX_SENT_DRAFTS {
            sent.remove(0);
        }
        sent.push(SentDraft {
            id,
            draft,
            queued: false,
            starts_turn,
        });
    }

    /// Gives a freshly spawned agent its first task, to start once its shell runs.
    pub fn set_claw_intent(&mut self, intent: String) {
        if !intent.trim().is_empty() {
            self.claw_mut().intent = Some(intent);
        }
    }

    /// Starts the task from [`Self::set_claw_intent`] with the first free character.
    pub fn start_claw_intent(&mut self) -> Vec<ClawEffect> {
        let Some(text) = self.claw.as_mut().and_then(|c| c.intent.take()) else {
            return Vec::new();
        };
        let Some(character) =
            boxxy_claw_protocol::characters::find_first_available_character(Some(&self.id))
        else {
            return vec![ClawEffect::notify(
                "No character is free",
                "Every character is already working in another pane.",
            )];
        };
        let goal = OpenGoal::Start {
            character_id: character.config.id,
        };
        let open = self.begin_open(goal, false);
        let prompt = ClawPrompt {
            id: Uuid::new_v4(),
            text,
            images: Vec::new(),
            image_meta: Vec::new(),
            cwd: self.working_dir.clone().unwrap_or_default(),
            snapshot: self.request_snapshot(PROMPT_SNAPSHOT_LINES, 0),
            from_agent: true,
        };
        self.send_claw(Outgoing::Prompt(prompt));
        self.overlay_mut().set_thinking(None);
        vec![open]
    }

    /// Applies the result of an [`OpenRequest`] and sends what was held back.
    pub fn claw_opened(
        &mut self,
        attempt: u64,
        outcome: OpenOutcome,
        outbox: async_channel::Sender<Outgoing>,
    ) -> Vec<ClawEffect> {
        let pane_id = self.id.clone();
        let session = &mut self.claw_mut().session;
        let ClawSession::Claiming {
            attempt: current, ..
        } = session
        else {
            // `/exit` or the end of the shell came first.
            if matches!(outcome, OpenOutcome::Ready { .. }) && !session.is_active() {
                daemon::release_holder(pane_id);
            }
            return Vec::new();
        };
        if *current != attempt {
            return Vec::new();
        }
        let ClawSession::Claiming {
            pending, previous, ..
        } = std::mem::take(session)
        else {
            return Vec::new();
        };
        let mut effects = Vec::new();
        match outcome {
            OpenOutcome::Ready { session_id, guard } => {
                self.link_session(attempt, session_id, Some(guard), outbox, pending);
                return effects;
            }
            OpenOutcome::FocusedElsewhere => {}
            OpenOutcome::RestoreShell { pid, cwd } => {
                effects.push(ClawEffect::ReattachShell {
                    pid,
                    cwd: Some(cwd),
                });
            }
        }
        // The `/resume` was carried out in another pane, so there is nothing to restore here.
        self.claw_mut().sent.clear();
        if std::mem::take(&mut self.claw_mut().drawer_awaits_resume) {
            self.close_claw_drawer();
        }
        if previous.is_none() || holds_btw(&pending) {
            self.lose_btw("The conversation is open in another pane.");
        }
        self.return_to(previous);
        effects
    }

    /// Applies the session that came with a reattached shell, or none.
    pub fn claw_reattached(
        &mut self,
        attempt: u64,
        session_id: Option<String>,
        outbox: async_channel::Sender<Outgoing>,
    ) {
        let session = &mut self.claw_mut().session;
        if !matches!(session, ClawSession::Claiming { attempt: a, .. } if *a == attempt) {
            return;
        }
        let ClawSession::Claiming { pending, .. } = std::mem::take(session) else {
            return;
        };
        if let Some(id) = session_id {
            self.link_session(attempt, id, None, outbox, pending);
            self.reveal_claw_drawer();
            self.sync_claw_badge();
        } else {
            self.lose_btw("The conversation did not come back with its shell.");
            self.return_to(None);
        }
    }

    fn link_session(
        &mut self,
        attempt: u64,
        id: String,
        guard: Option<SubscriptionGuard>,
        outbox: async_channel::Sender<Outgoing>,
        pending: Vec<Outgoing>,
    ) {
        for out in pending {
            let _ = outbox.try_send(out);
        }
        let claw = self.claw_mut();
        // The session sends its own.
        claw.project_rules = ProjectRules::default();
        claw.session = ClawSession::Active(SessionLink {
            id,
            attempt,
            outbox,
            _guard: guard,
        });
        self.set_claw_commands(Vec::new());
        self.set_claw_active(true);
        self.overlay_mut().has_session = true;
    }

    /// Handles a session that could not be opened. Nothing the user typed is lost.
    pub fn claw_open_failed(&mut self, attempt: u64, message: String) -> Vec<ClawEffect> {
        let session = &mut self.claw_mut().session;
        if !matches!(session, ClawSession::Claiming { attempt: a, .. } if *a == attempt) {
            return Vec::new();
        }
        let ClawSession::Claiming {
            pending, previous, ..
        } = std::mem::take(session)
        else {
            return Vec::new();
        };
        if previous.is_none() || holds_btw(&pending) {
            self.lose_btw(&message);
        }
        self.return_to(previous);
        self.restore_sent_drafts();
        vec![ClawEffect::notify(
            "Could not start the conversation",
            message,
        )]
    }

    /// Handles losing the daemon while a session was open.
    pub fn claw_link_lost(&mut self, attempt: u64, message: String) -> Vec<ClawEffect> {
        let session = &mut self.claw_mut().session;
        match session {
            ClawSession::Active(link) if link.attempt == attempt => *session = ClawSession::None,
            ClawSession::Claiming {
                pending, previous, ..
            } => {
                // The new session reports its own failure.
                if previous.as_ref().is_some_and(|l| l.attempt == attempt) {
                    *previous = None;
                    if !holds_btw(pending) {
                        self.lose_btw(&message);
                    }
                }
                return Vec::new();
            }
            _ => return Vec::new(),
        }
        self.lose_btw(&message);
        self.return_to(None);
        self.restore_sent_drafts();
        vec![ClawEffect::notify("Conversation interrupted", message)]
    }

    /// Ends the session because its shell exited.
    pub fn end_claw_session(&mut self) {
        let Some(claw) = self.claw.as_mut() else {
            return;
        };
        let was_active = claw.session.is_active();
        claw.session = ClawSession::None;
        claw.tasks.clear();
        self.lose_btw("The conversation has ended.");
        self.return_to(None);
        if was_active {
            daemon::release_holder(self.id.clone());
        }
    }

    /// Drops the session but leaves it running on the daemon. Returns whether there was one.
    pub(crate) fn let_go_of_claw_session(&mut self) -> bool {
        self.claw.as_mut().is_some_and(|claw| {
            let was_active = claw.session.is_active();
            claw.session = ClawSession::None;
            was_active
        })
    }

    /// Settles into Idle with `previous` as the session, or none.
    fn return_to(&mut self, previous: Option<SessionLink>) {
        let has_session = previous.is_some();
        let claw = self.claw_mut();
        claw.session = previous.map_or(ClawSession::None, ClawSession::Active);
        claw.ignoring_aborted_turn = false;
        if !has_session {
            self.set_claw_commands(Vec::new());
        }
        self.settle_claw_turn();
        let has_rows = self.claw_timeline().is_some();
        let overlay = self.overlay_mut();
        overlay.set_idle();
        overlay.has_session = has_session || has_rows;
        overlay.incognito &= has_session;
        overlay.folder_offer = None;
        self.set_claw_active(has_session);
    }

    pub(super) fn set_claw_active(&mut self, active: bool) {
        self.is_claw_active = active;
        if !active {
            self.passive_badge.lazy_error = false;
            self.set_claw_status(AgentStatus::Off);
        } else if self.session_status == AgentStatus::Off {
            self.set_claw_status(AgentStatus::Waiting);
        }
        self.sync_claw_badge();
    }

    pub(super) fn set_claw_status(&mut self, status: AgentStatus) {
        let msgbar = &mut self.overlay_mut().msgbar;
        msgbar.is_sleep = status == AgentStatus::Sleep;
        msgbar.status = status.clone();
        self.session_status = status;
    }

    fn restore_sent_drafts(&mut self) {
        let sent = std::mem::take(&mut self.claw_mut().sent);
        let msgbar = &mut self.overlay_mut().msgbar;
        // Each goes in front of what is there, so the oldest goes last.
        for s in sent.into_iter().rev() {
            msgbar.queue(ComposerOp::Restore(Box::new(s.draft)));
        }
    }

    /// Whether there is a session or one is being opened.
    #[must_use]
    pub fn has_claw_session(&self) -> bool {
        self.claw
            .as_ref()
            .is_some_and(|c| !matches!(c.session, ClawSession::None | ClawSession::Evicted))
    }

    /// Posts `msg` if there is a session or one is being opened.
    pub(super) fn post_if_open(&self, msg: ClawMessage) -> Option<ClawEffect> {
        self.has_claw_session().then_some(ClawEffect::Post(msg))
    }
}
