//! What the drawer's buttons do.

use boxxy_claw_protocol::ClawMessage;
use boxxy_claw_ui::{PastSessionAction, SessionMenu, TimelineAction, TimelineEffect};
use boxxy_claw_widget::{
    CharacterPickerAction, ComposerOp, EscapeOutcome, IndicatorAction, MsgBarAction, OverlayAction,
    OverlayState, Proposal, fill_template,
};

use super::{ClawEffect, Outgoing, PROMPT_SNAPSHOT_LINES, PaneState};

impl PaneState {
    /// Applies a drawer action. `vibe_allowed` says whether the folder is trusted for Vibe Mode.
    pub fn apply_claw_action(
        &mut self,
        action: OverlayAction,
        vibe_allowed: bool,
    ) -> Vec<ClawEffect> {
        let effects = match action {
            OverlayAction::AcceptProposal => self.resolve_proposal(true),
            OverlayAction::AlwaysAllow => self.always_allow_proposal(),
            OverlayAction::TrustFolder => self.trust_proposal_folder(),
            OverlayAction::RejectProposal => self.resolve_proposal(false),
            OverlayAction::DismissOkay => {
                self.close_claw_drawer();
                Vec::new()
            }
            OverlayAction::Indicator(IndicatorAction::CancelThinking) => {
                self.claw_mut().ignoring_aborted_turn = true;
                self.settle_claw_turn();
                let overlay = self.overlay_mut();
                overlay.set_idle();
                overlay.msgbar.queue(ComposerOp::Focus);
                self.post_if_open(ClawMessage::Abort).into_iter().collect()
            }
            OverlayAction::MsgBar(MsgBarAction::ToggleVibe) => self.toggle_vibe(vibe_allowed),
            OverlayAction::AnswerVibePrompt(trust) => {
                let effects = if trust {
                    self.trust_vibe_folder()
                } else {
                    Vec::new()
                };
                self.overlay_mut().apply_action(action);
                effects
            }
            OverlayAction::MsgBar(MsgBarAction::OpenAttachPicker) => {
                let overlay = self.overlay_mut();
                overlay.apply_action(action);
                if std::mem::replace(&mut overlay.msgbar.picker_open, true) {
                    return Vec::new();
                }
                vec![ClawEffect::PickFiles]
            }
            OverlayAction::MsgBar(
                toggle @ (MsgBarAction::ToggleSleep
                | MsgBarAction::TogglePin
                | MsgBarAction::ToggleWebSearch),
            ) => self.toggle_claw_option(toggle),
            OverlayAction::AnswerFolderOffer(switch) => {
                let dir = self.overlay_mut().folder_offer.clone();
                self.overlay_mut().apply_action(action);
                dir.filter(|_| switch)
                    .map(ClawEffect::ChangeDir)
                    .into_iter()
                    .collect()
            }
            OverlayAction::Picker(CharacterPickerAction::Resume(id)) => {
                self.resume_claw_session(&id, None)
            }
            OverlayAction::Picker(CharacterPickerAction::Choose(id)) => {
                vec![ClawEffect::ChooseCharacter(id)]
            }
            OverlayAction::Picker(CharacterPickerAction::Conversation(action)) => {
                self.apply_recent_action(action)
            }
            OverlayAction::Picker(CharacterPickerAction::ShowHistory) => {
                vec![ClawEffect::ShowHistory]
            }
            OverlayAction::Picker(action) => {
                self.overlay_mut()
                    .apply_action(OverlayAction::Picker(action));
                self.sync_picker_selection();
                Vec::new()
            }
            OverlayAction::Btw(action) => self.apply_btw_action(action, vibe_allowed),
            other => {
                self.overlay_mut().apply_action(other);
                Vec::new()
            }
        };
        self.sync_claw_badge();
        effects
    }

    /// Applies what was pressed in the menu of one of the last conversations.
    fn apply_recent_action(&mut self, action: PastSessionAction) -> Vec<ClawEffect> {
        let menu = &mut self.overlay_mut().picker.menu;
        if SessionMenu::update(menu, &action) {
            return Vec::new();
        }
        *menu = None;
        match action {
            PastSessionAction::CloseMenu => Vec::new(),
            PastSessionAction::Resume(id) => self.resume_claw_session(&id, None),
            PastSessionAction::ContinueWith {
                session_id,
                character_id,
            } => self.resume_claw_session(&session_id, Some(character_id)),
            action => vec![ClawEffect::ChangePastSession(action)],
        }
    }

    /// Asks the agent about the command that failed, which costs nothing until now.
    pub fn diagnose_lazy_error(&mut self) -> Vec<ClawEffect> {
        self.passive_badge.lazy_error = false;
        let post = self.post_if_open(ClawMessage::RequestLazyDiagnosis);
        if post.is_some() {
            self.reveal_claw_drawer();
            self.overlay_mut()
                .enter_waiting_state(Some("Diagnosing error…".to_string()));
            self.sync_claw_badge();
        }
        post.into_iter().collect()
    }

    /// Flips one of the session switches. The engine's status events have the last word.
    pub(super) fn toggle_claw_option(&mut self, toggle: MsgBarAction) -> Vec<ClawEffect> {
        let overlay = self.overlay_mut();
        overlay.apply_action(OverlayAction::MsgBar(toggle.clone()));
        let bar = &overlay.msgbar;
        let msg = match toggle {
            MsgBarAction::ToggleSleep => ClawMessage::SleepToggle(bar.is_sleep),
            MsgBarAction::TogglePin => ClawMessage::TogglePin(bar.is_pinned),
            _ => ClawMessage::ToggleWebSearch(bar.is_web_search),
        };
        self.post_if_open(msg).into_iter().collect()
    }

    /// Handles Escape in the open drawer. Returns the action to apply, if any.
    pub fn press_claw_escape(&mut self, now: f64, repeat: bool) -> Option<OverlayAction> {
        match self.overlay_mut().press_escape(now, repeat) {
            EscapeOutcome::ClosedPopup | EscapeOutcome::Armed => None,
            EscapeOutcome::Interrupt => {
                Some(OverlayAction::Indicator(IndicatorAction::CancelThinking))
            }
            EscapeOutcome::Reject => Some(OverlayAction::RejectProposal),
            EscapeOutcome::CloseDrawer => Some(OverlayAction::DismissOkay),
        }
    }

    /// Answers the waiting proposal. Without one there is nothing to answer, so a second press
    /// does nothing.
    pub(super) fn resolve_proposal(&mut self, approved: bool) -> Vec<ClawEffect> {
        let overlay = self.overlay_mut();
        let OverlayState::Action(proposal) = &overlay.overlay_state else {
            return Vec::new();
        };
        let proposal = proposal.clone();
        let text = overlay.proposal_text.clone();
        if approved && matches!(proposal, Proposal::Command { .. }) && text.trim().is_empty() {
            return Vec::new();
        }
        overlay.last_proposal_resolution = Some(approved);
        overlay.set_idle();
        if !approved {
            overlay.msgbar.queue(ComposerOp::Focus);
        }
        let reply = proposal.reply(approved).map(ClawEffect::Post);
        match proposal {
            Proposal::Bookmark {
                filename,
                script,
                placeholders,
            } => {
                self.close_claw_drawer();
                if approved {
                    let script = fill_template(&script, &placeholders, &text);
                    return vec![ClawEffect::RunScript { filename, script }];
                }
            }
            Proposal::Command { target_pane_id, .. } if approved => {
                return self.run_proposed_command(text, target_pane_id);
            }
            Proposal::BackgroundCommand { .. } if approved => {
                self.resume_live_turn();
                self.overlay_mut().set_pending();
            }
            _ if approved => {
                self.resume_live_turn();
                self.overlay_mut().enter_waiting_state(None);
            }
            _ => {}
        }
        reply.into_iter().collect()
    }

    fn resume_live_turn(&mut self) {
        self.claw_mut().ignoring_aborted_turn = false;
        if let Some(live) = self.timeline_mut().live_turn_mut() {
            live.active_status = None;
            live.working = true;
        }
    }

    /// Runs an approved command. The drawer closes when it runs in this pane, so its output shows.
    pub(super) fn run_proposed_command(
        &mut self,
        line: String,
        target: Option<String>,
    ) -> Vec<ClawEffect> {
        let target = target.filter(|t| !t.is_empty() && *t != self.id);
        if target.is_some() {
            self.claw_mut().ignoring_aborted_turn = false;
            self.overlay_mut().enter_waiting_state(None);
        } else {
            self.overlay_mut().set_idle();
            self.close_claw_drawer();
        }
        vec![ClawEffect::RunCommand {
            target,
            line,
            engine_waits: true,
        }]
    }

    /// The pane a command was for has closed. The command must not run anywhere else.
    pub fn command_target_gone(&mut self) -> Vec<ClawEffect> {
        let id = self.id.clone();
        self.settle_claw_turn();
        self.timeline_mut().push_system_row(
            &id,
            "The pane this command was for is closed, so it did not run.".to_string(),
        );
        self.overlay_mut().set_idle();
        self.reveal_claw_drawer();
        vec![ClawEffect::Post(ClawMessage::CancelPending)]
    }

    /// Asks before running a bookmark, with a field for its template values. Returns `false` when
    /// the agent is waiting for an answer, which must not be lost.
    pub fn offer_bookmark(
        &mut self,
        filename: String,
        script: String,
        placeholders: Vec<String>,
    ) -> bool {
        let overlay = self.overlay_mut();
        if matches!(&overlay.overlay_state, OverlayState::Action(p) if !matches!(p, Proposal::Bookmark { .. }))
        {
            return false;
        }
        self.show_claw_proposal(Proposal::Bookmark {
            filename,
            script,
            placeholders,
        });
        true
    }

    fn branch(&mut self, later_prompts: usize) -> Vec<ClawEffect> {
        let busy = !matches!(self.overlay_mut().overlay_state, OverlayState::Idle);
        let refusal = if self.overlay_mut().incognito {
            Some("Incognito conversations are not saved.")
        } else if busy {
            Some("Try again when the current turn is over.")
        } else {
            None
        };
        if let Some(reason) = refusal {
            return vec![ClawEffect::notify("Cannot branch now", reason)];
        }
        let session = self.claw.as_ref().and_then(|c| c.session.id());
        let session_id = session.map(str::to_string);
        session_id
            .map(|session_id| ClawEffect::Branch {
                session_id,
                later_prompts,
            })
            .into_iter()
            .collect()
    }

    /// Applies an action from a conversation row.
    pub fn apply_claw_timeline_action(&mut self, action: TimelineAction) -> Vec<ClawEffect> {
        let msg = match action {
            TimelineAction::Toggle(..)
            | TimelineAction::Viewer(..)
            | TimelineAction::Copy(_)
            | TimelineAction::Branch(_)
            | TimelineAction::FarFromEnd(_) => {
                return match self.timeline_mut().apply_action(action) {
                    Some(TimelineEffect::Copy(text)) => vec![ClawEffect::Copy(text)],
                    Some(TimelineEffect::Branch { later_prompts }) => self.branch(later_prompts),
                    Some(TimelineEffect::Viewer(effect)) => vec![ClawEffect::Viewer(effect)],
                    None => Vec::new(),
                };
            }
            // The engine confirms each of these with `QueueUpdated`.
            TimelineAction::SendQueued(id) => {
                let out = Outgoing::SendQueued {
                    id,
                    cwd: self.working_dir.clone().unwrap_or_default(),
                    snapshot: self.request_snapshot(PROMPT_SNAPSHOT_LINES, 0),
                };
                self.send_claw(out);
                return Vec::new();
            }
            TimelineAction::EditQueued(id) => ClawMessage::RemoveQueuedPrompt {
                id,
                recall_to_input: true,
            },
            TimelineAction::CancelQueued(id) => ClawMessage::RemoveQueuedPrompt {
                id,
                recall_to_input: false,
            },
        };
        self.post_if_open(msg).into_iter().collect()
    }
}
