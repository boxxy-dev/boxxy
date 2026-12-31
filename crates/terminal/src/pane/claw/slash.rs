//! What each `/` command does, and what the composer needs to know to suggest them.

use std::path::PathBuf;
use std::rc::Rc;

use boxxy_claw_protocol::SlashCommand;
use boxxy_claw_protocol::characters::is_incognito_character;
use boxxy_claw_ui::ConversationTimelineState;
use boxxy_claw_ui::character_style::{cached_avatar, resolve_character_display_name};
use boxxy_claw_widget::{
    CommandContext, CompletionCharacter, ComposerSubmission, MsgBarAction, ResumeSessionSummary,
};
use uuid::Uuid;

use super::{ClawEffect, Companion, OpenGoal, PaneState, PickerSources};

impl PaneState {
    /// Runs a command. One that cannot do anything now only clears the composer.
    pub(super) fn run_slash_command(
        &mut self,
        cmd: SlashCommand,
        args: &str,
        submission: ComposerSubmission,
        vibe_allowed: bool,
    ) -> Vec<ClawEffect> {
        let allowed = self.command_context().allows(cmd);
        match cmd {
            SlashCommand::Btw => self.run_btw_command(args, submission, vibe_allowed),
            SlashCommand::Incognito => self.start_incognito(args, submission),
            // The composer turns a bare `/resume` into the list of conversations.
            SlashCommand::Resume if args.is_empty() => Vec::new(),
            SlashCommand::Resume => self.resume_session(args, submission),
            SlashCommand::Debate | SlashCommand::Drama => {
                self.send_message(submission, vibe_allowed)
            }
            SlashCommand::Stop | SlashCommand::Undo => {
                if self.has_claw_session() {
                    self.send_message(submission, vibe_allowed)
                } else {
                    Vec::new()
                }
            }
            SlashCommand::Models => vec![ClawEffect::OpenModels],
            SlashCommand::Store => vec![ClawEffect::OpenStore],
            SlashCommand::Code => vec![ClawEffect::ToggleCodeBlocks],
            SlashCommand::Vibe
            | SlashCommand::Sleep
            | SlashCommand::Pin
            | SlashCommand::Web
            | SlashCommand::Clear
            | SlashCommand::Exit
                if !allowed =>
            {
                Vec::new()
            }
            SlashCommand::Vibe => self.toggle_vibe(vibe_allowed),
            SlashCommand::Sleep => self.toggle_claw_option(MsgBarAction::ToggleSleep),
            SlashCommand::Pin => self.toggle_claw_option(MsgBarAction::TogglePin),
            SlashCommand::Web => self.toggle_claw_option(MsgBarAction::ToggleWebSearch),
            SlashCommand::Clear => {
                self.timeline_mut().temporary_clear();
                self.reset_btw()
            }
            SlashCommand::Exit => {
                self.exit_claw();
                Vec::new()
            }
        }
    }

    fn start_incognito(&mut self, args: &str, submission: ComposerSubmission) -> Vec<ClawEffect> {
        if self.claw_mut().session.is_active() || self.is_claiming() {
            return self.refuse(
                submission.draft,
                "Incognito needs a new conversation",
                "Open a new pane to start one.",
            );
        }
        let args = args.to_string();
        let open = self.begin_open(OpenGoal::Incognito, false);
        self.overlay_mut().enter_incognito();
        if !args.is_empty() || !submission.payload.images.is_empty() {
            self.send_prompt(submission, Some(args));
        } else {
            self.keep_draft(Uuid::new_v4(), submission.draft, false);
        }
        vec![open]
    }

    fn resume_session(&mut self, id: &str, submission: ComposerSubmission) -> Vec<ClawEffect> {
        if self.is_claiming() {
            return self.refuse(
                submission.draft,
                "Still connecting",
                "Try again once the current conversation is ready.",
            );
        }
        self.keep_draft(Uuid::new_v4(), submission.draft, false);
        vec![self.begin_resume(id, None)]
    }

    fn begin_resume(&mut self, id: &str, character_id: Option<String>) -> ClawEffect {
        let goal = OpenGoal::Resume {
            session_id: id.to_string(),
            current: self.claw_mut().session.id().map(str::to_string),
            character_id,
        };
        self.begin_open(goal, false)
    }

    /// Whether the shell is in this folder already.
    pub(super) fn is_in_folder(&self, dir: &str) -> bool {
        let here = self.working_dir.as_deref().unwrap_or_default();
        dir.is_empty() || here.trim_end_matches('/') == dir.trim_end_matches('/')
    }

    /// Asks whether to go to the folder of the resumed conversation, unless the shell has gone
    /// there in the meantime.
    pub fn offer_folder(&mut self, dir: String) {
        if self.has_claw_session() && !self.is_in_folder(&dir) {
            self.overlay_mut().folder_offer = Some(dir);
        }
    }

    /// Continues a past conversation picked outside the composer, perhaps with someone else.
    pub fn resume_claw_session(
        &mut self,
        id: &str,
        character_id: Option<String>,
    ) -> Vec<ClawEffect> {
        if self.is_claiming() {
            return vec![ClawEffect::notify(
                "Still connecting",
                "Try again once the current conversation is ready.",
            )];
        }
        let open = self.begin_resume(id, character_id);
        self.claw_mut().drawer_awaits_resume = !self.is_claw_drawer_visible();
        self.reveal_claw_drawer();
        self.sync_claw_badge();
        vec![open]
    }

    /// Goes on with a conversation from outside the terminal, in a pane without one.
    pub fn take_over_claw_session(&mut self, companion: Companion) -> Vec<ClawEffect> {
        self.open_in_drawer(OpenGoal::TakeOver(companion))
    }

    /// Starts a conversation with a character picked outside the terminal, in a pane without one.
    pub fn start_claw_with(&mut self, character_id: String) -> Vec<ClawEffect> {
        self.open_in_drawer(OpenGoal::Start { character_id })
    }

    fn open_in_drawer(&mut self, goal: OpenGoal) -> Vec<ClawEffect> {
        let open = self.begin_open(goal, false);
        self.reveal_claw_drawer();
        self.sync_claw_badge();
        vec![open]
    }

    /// Withdraws the character: ends its session, forgets the conversation shown here and closes
    /// the drawer.
    fn exit_claw(&mut self) {
        for effect in self.reset_btw() {
            if let ClawEffect::Post(msg) = effect {
                self.send_claw(super::Outgoing::Message(msg));
            }
        }
        self.end_claw_session();
        let user = self.claw_user.clone();
        let claw = self.claw_mut();
        claw.timeline = Rc::new(ConversationTimelineState::new(user));
        claw.usage = Default::default();
        claw.sent.clear();
        self.is_pinned = false;
        let overlay = self.overlay_mut();
        overlay.has_session = false;
        overlay.agent_name = None;
        overlay.indicator.agent_name = None;
        overlay.msgbar.is_pinned = false;
        overlay.reset_for_exit();
        self.close_claw_drawer();
    }

    /// What decides which commands can run now.
    #[must_use]
    pub fn command_context(&self) -> CommandContext {
        let has_session = self.has_claw_session();
        let Some(aux) = self.aux.as_deref() else {
            return CommandContext {
                has_session,
                ..CommandContext::default()
            };
        };
        let overlay = &aux.claw_overlay;
        let bar = &overlay.msgbar;
        CommandContext {
            has_session,
            incognito: overlay.incognito,
            sleeping: bar.is_sleep,
            pinned: bar.is_pinned,
            web_search: bar.is_web_search,
            web_search_available: bar.web_search_available,
            vibe: bar.is_vibe,
            btw_busy: overlay.btw.is_loading(),
            shows_code: boxxy_viewer::always_expand_code_blocks(),
        }
    }

    /// Brings what the composer suggests up to date.
    pub fn refresh_completions(
        &mut self,
        sources: &PickerSources,
        sessions: Rc<[ResumeSessionSummary]>,
    ) {
        let commands = self.command_context();
        let cwd = self
            .working_dir
            .as_ref()
            .filter(|_| !commands.incognito)
            .map_or_default(PathBuf::from);
        let current = self.overlay_mut().picker.selected_id.clone();
        let current = current.filter(|_| !commands.incognito);

        let ctx = &mut self.overlay_mut().msgbar.completion_ctx;
        ctx.commands = commands;
        ctx.cwd = cwd;
        ctx.recent_sessions = sessions;
        let claw = self.claw_mut();
        if claw
            .completion_sources
            .as_ref()
            .is_some_and(|(s, id)| s.is_same(sources) && *id == current)
        {
            return;
        }
        let characters = sources
            .catalog
            .iter()
            .filter(|c| {
                let id = &c.config.id;
                current.as_ref() != Some(id) && !is_incognito_character(id)
            })
            .map(|c| CompletionCharacter {
                slug: c.config.name.clone(),
                name: resolve_character_display_name(c),
                role: c
                    .config
                    .duties
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .trim()
                    .to_string(),
                color_hex: c.config.color.clone(),
                avatar: cached_avatar(c),
                in_use: sources
                    .claims
                    .iter()
                    .any(|claim| claim.character_id == c.config.id),
            })
            .collect();
        claw.completion_sources = Some((sources.clone(), current));
        self.overlay_mut().msgbar.completion_ctx.characters = characters;
    }
}
