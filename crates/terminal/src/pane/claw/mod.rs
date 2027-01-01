//! A pane's Claw conversation: its session, its timeline and the rules that connect engine events
//! and user actions to the drawer.
//!
//! Nothing here performs I/O. Functions change the pane and return [`ClawEffect`]s, which the app
//! runs once the window is no longer borrowed.

mod actions;
mod always_allow;
mod btw;
mod daemon;
mod picker;
mod profile;
mod reduce;
mod session;
mod slash;
mod vibe_trust;

#[cfg(test)]
mod tests;

pub use daemon::{
    Companion, OpenGoal, OpenOutcome, OpenRequest, Outgoing, announce_settings_changed,
    open_session, release_holder, run_outbox,
};
pub(super) use daemon::{SnapshotReply, await_snapshot};
pub use picker::PickerSources;
pub(super) use profile::user_speaker;
pub use reduce::reduce;
pub use session::{ClawPrompt, ClawSession};

use std::rc::Rc;

use boxxy_claw_protocol::{
    ClawMessage, CommandInfo, CommandRule, ProjectRules, ScheduledTask, SessionUsage, SpawnLocation,
};
use boxxy_claw_ui::character_style::Speaker;
use boxxy_claw_ui::{ConversationTimelineState, PastSessionAction};
use boxxy_claw_widget::{BtwState, ComposerDraft, OverlayState, Proposal, TerminalOverlayState};
use boxxy_viewer::{StructuredViewerState, ViewerEffect};
use boxxy_vte::engine::event_loop::Msg as VteLoopMsg;
use tokio::sync::oneshot;
use uuid::Uuid;

use super::PaneState;

/// Work for the app layer, in order.
#[derive(Debug)]
pub enum ClawEffect {
    /// Start or resume a session on the daemon.
    Open(OpenRequest),
    /// Send to the pane's session, or hold until it is ready.
    Post(ClawMessage),
    /// Type a command and run it, in this pane or in `target`. If that pane is gone, the command
    /// does not run.
    RunCommand {
        target: Option<String>,
        line: String,
        /// Tell the engine once the command is typed in.
        engine_waits: bool,
    },
    /// Write a script to a file and run it in this pane.
    RunScript {
        filename: String,
        script: String,
    },
    /// Read a pane's text and reply with it.
    Scrollback {
        target: Option<String>,
        max_lines: usize,
        offset_lines: usize,
        request_id: Uuid,
    },
    /// See whether the folder of a resumed conversation still exists, then offer to go there.
    CheckFolder(String),
    /// Go to a folder that exists.
    ChangeDir(String),
    /// Go on in a copy of the conversation without its last prompts and their answers.
    Branch {
        session_id: String,
        later_prompts: usize,
    },
    /// Ask in the sidebar who goes on with this conversation.
    ChooseCharacter(String),
    /// Pin, rename, archive or delete a past conversation, or find a new title for it.
    ChangePastSession(PastSessionAction),
    /// Show all conversations in the sidebar.
    ShowHistory,
    FocusPane,
    SpawnAgent {
        location: SpawnLocation,
        intent: Option<String>,
        request_id: Option<Uuid>,
    },
    CloseAgent {
        agent_name: String,
        pane_id: Option<String>,
    },
    InjectKeys {
        agent_name: String,
        pane_id: Option<String>,
        keys: String,
    },
    /// Bring back a detached shell; pid 0 means all of them.
    ReattachShell {
        pid: u32,
        cwd: Option<String>,
    },
    Notify {
        title: String,
        body: Option<String>,
    },
    /// A finished reminder or long task, attributed to its character.
    Alert {
        agent_name: String,
        character_id: String,
        summary: Option<String>,
        is_reminder: bool,
    },
    /// Mark the tab when it is in the background.
    Bell,
    Copy(String),
    /// Copy, or open a link, a picture or its menu.
    Viewer(ViewerEffect),
    /// Show the system file picker and attach what is chosen.
    PickFiles,
    /// Remember the folder as trusted, before the answer or the Vibe Mode switch that follows.
    TrustVibeFolder(String),
    /// Save it, before the answer that follows reaches the engine.
    AllowCommand(CommandRule),
    OpenModels,
    OpenStore,
    /// Flip the setting that shows code and diffs outside the trace.
    ToggleCodeBlocks,
}

impl ClawEffect {
    pub(super) fn notify(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self::Notify {
            title: title.into(),
            body: Some(body.into()),
        }
    }
}

/// A sent prompt the engine has not started on yet, kept so it can go back to the composer.
struct SentDraft {
    id: Uuid,
    draft: ComposerDraft,
    queued: bool,
    /// False for commands, which the engine carries out without echoing them.
    starts_turn: bool,
}

/// Terminal lines sent along with a prompt.
pub(super) const PROMPT_SNAPSHOT_LINES: usize = 100;

/// Drafts kept for prompts that the engine never acknowledged.
const MAX_SENT_DRAFTS: usize = 16;

/// Claw state of one pane, allocated on first use.
pub struct ClawPaneState {
    pane_id: String,
    pub session: ClawSession,
    /// Shared with the row builders of the last frame; change it with `Rc::make_mut`.
    pub timeline: Rc<ConversationTimelineState>,
    pub usage: SessionUsage,
    pub tasks: Vec<ScheduledTask>,
    pub project_rules: ProjectRules,
    /// Commands in the background. Change it with `PaneState::set_claw_commands`.
    pub commands: Vec<CommandInfo>,
    /// Set after a cancel, until the engine confirms: late events must not revive the turn.
    ignoring_aborted_turn: bool,
    sent: Vec<SentDraft>,
    /// Work for an agent spawned by another agent, started once its shell runs.
    intent: Option<String>,
    last_attempt: u64,
    /// The drawer was opened only to show a conversation that is being resumed.
    drawer_awaits_resume: bool,
    /// What the character cards show, while they show.
    picker_sources: Option<PickerSources>,
    /// What the suggested characters were built from, and who is in this pane.
    completion_sources: Option<(PickerSources, Option<String>)>,
}

impl ClawPaneState {
    fn new(pane_id: String, user: Speaker) -> Self {
        Self {
            pane_id,
            session: ClawSession::None,
            timeline: Rc::new(ConversationTimelineState::new(user)),
            usage: SessionUsage::default(),
            tasks: Vec::new(),
            project_rules: ProjectRules::default(),
            commands: Vec::new(),
            ignoring_aborted_turn: false,
            sent: Vec::new(),
            intent: None,
            last_attempt: 0,
            drawer_awaits_resume: false,
            picker_sources: None,
            completion_sources: None,
        }
    }
}

impl Drop for ClawPaneState {
    fn drop(&mut self) {
        if self.session.is_active() {
            daemon::release_holder(self.pane_id.clone());
        }
    }
}

impl PaneState {
    pub fn claw_mut(&mut self) -> &mut ClawPaneState {
        let (id, user) = (&self.id, &self.claw_user);
        self.claw
            .get_or_insert_with(|| Box::new(ClawPaneState::new(id.clone(), user.clone())))
    }

    /// The conversation, once it has something to show.
    #[must_use]
    pub fn claw_timeline(&self) -> Option<&Rc<ConversationTimelineState>> {
        let timeline = &self.claw.as_deref()?.timeline;
        (timeline.total_virtual_rows() > 0).then_some(timeline)
    }

    /// True while a program runs in front of the shell.
    #[must_use]
    pub fn has_foreground_process(&self) -> bool {
        self.is_full_screen()
            || self
                .foreground_process
                .as_deref()
                .is_some_and(|p| !p.trim().is_empty())
    }

    /// True while a full-screen program such as vim owns the terminal.
    #[must_use]
    pub fn is_full_screen(&self) -> bool {
        self.view.render_state.load().is_alt_screen
    }

    /// Asks the terminal thread for the last `max_lines` of text. Does not block.
    #[must_use]
    pub fn request_snapshot(
        &self,
        max_lines: usize,
        offset_lines: usize,
    ) -> Option<oneshot::Receiver<String>> {
        let (tx, rx) = oneshot::channel();
        self.backend
            .as_ref()?
            .notifier
            .0
            .send(VteLoopMsg::GetTextSnapshot(max_lines, offset_lines, tx))
            .ok()?;
        Some(rx)
    }

    /// Sends raw bytes to the shell.
    pub fn write_to_pty(&self, bytes: impl Into<Vec<u8>>) -> bool {
        self.backend.as_ref().is_some_and(|b| {
            b.notifier
                .0
                .send(VteLoopMsg::Input(bytes.into().into()))
                .is_ok()
        })
    }

    fn timeline_mut(&mut self) -> &mut ConversationTimelineState {
        Rc::make_mut(&mut self.claw_mut().timeline)
    }

    /// Runs the conversation's timers. Returns `true` when it must redraw.
    pub fn tick_claw_timeline(&mut self, now: f64, reduced_motion: bool) -> bool {
        self.is_claw_drawer_visible()
            && self
                .claw_timeline()
                .is_some_and(|timeline| timeline.needs_tick(now))
            && self.timeline_mut().tick(now, reduced_motion)
    }

    /// When a timer of the open drawer must run next.
    #[must_use]
    pub fn claw_timer_due(&self) -> Option<f64> {
        let overlay = self.aux.as_ref()?.claw_overlay.next_due();
        let timeline = self
            .claw_timeline()
            .filter(|_| self.is_claw_drawer_visible())
            .and_then(|timeline| timeline.next_due());
        overlay.into_iter().chain(timeline).min_by(f64::total_cmp)
    }

    /// The answer to a side question.
    pub fn btw_viewer_mut(&mut self) -> Option<&mut StructuredViewerState> {
        Some(&mut self.aux.as_mut()?.claw_overlay.btw.viewer)
    }

    fn overlay_mut(&mut self) -> &mut TerminalOverlayState {
        &mut self.aux_mut().claw_overlay
    }

    #[must_use]
    pub fn is_claw_drawer_visible(&self) -> bool {
        self.aux
            .as_ref()
            .is_some_and(|a| a.claw_drawer_open && a.claw_overlay.revealed)
    }

    /// The side question over the drawer, if this pane has one.
    #[must_use]
    pub fn btw(&self) -> Option<&BtwState> {
        self.aux.as_ref().map(|a| &a.claw_overlay.btw)
    }

    /// True while a dialog in the drawer waits for an answer.
    #[must_use]
    pub fn is_claw_asking(&self) -> bool {
        self.is_claw_drawer_visible()
            && self
                .aux
                .as_ref()
                .is_some_and(|a| a.claw_overlay.vibe_prompt.is_some())
    }

    /// Opens the drawer without taking the keyboard.
    pub fn reveal_claw_drawer(&mut self) {
        let aux = self.aux_mut();
        aux.claw_drawer_open = true;
        aux.claw_overlay.revealed = true;
    }

    fn show_claw_proposal(&mut self, proposal: Proposal) {
        self.reveal_claw_drawer();
        self.overlay_mut().show_proposal(proposal);
    }

    fn is_claw_thinking(&self) -> bool {
        self.aux.as_ref().is_some_and(|a| {
            matches!(
                a.claw_overlay.overlay_state,
                OverlayState::Thinking | OverlayState::Pending
            )
        })
    }

    /// Takes over the list of background commands, also for the steps that started them.
    pub fn set_claw_commands(&mut self, commands: Vec<CommandInfo>) {
        let claw = self.claw_mut();
        if claw.timeline.commands_differ(&commands) {
            Rc::make_mut(&mut claw.timeline).set_commands(&commands);
        }
        claw.commands = commands;
        self.sync_claw_badge();
    }

    /// How many commands of the conversation run in the background.
    #[must_use]
    pub fn running_claw_commands(&self) -> usize {
        self.claw
            .as_ref()
            .map_or(0, |c| c.commands.iter().filter(|c| c.is_running()).count())
    }

    fn settle_claw_turn(&mut self) {
        let id = self.id.clone();
        self.timeline_mut().settle_live_turn(&id);
    }

    /// Updates the corner badge, which stands in for the drawer while that is closed.
    pub(super) fn sync_claw_badge(&mut self) {
        self.passive_badge.visible = self.is_claw_active && !self.is_claw_drawer_visible();
        self.passive_badge.active_tool = self
            .aux
            .as_ref()
            .map(|a| &a.claw_overlay.indicator)
            .filter(|i| i.is_thinking)
            .map(|i| {
                i.active_tool
                    .clone()
                    .unwrap_or_else(|| "Thinking…".to_string())
            })
            .or_else(|| match self.running_claw_commands() {
                0 => None,
                1 => Some("Running a command".to_string()),
                n => Some(format!("Running {n} commands")),
            });
    }
}

/// `cd` that is safe for any path, including ones with quotes or a leading dash.
#[must_use]
pub fn cd_command(path: &str) -> String {
    format!("cd -- '{}'\r", path.replace('\'', "'\\''"))
}

/// Runs the script at `path`. The leading space keeps it out of the shell's history.
#[must_use]
pub fn run_script_command(path: &str) -> String {
    format!(" '{}'\r", path.replace('\'', "'\\''"))
}

/// Turns the escape sequences a model writes into the bytes they stand for.
#[must_use]
pub fn unescape_keys(keys: &str) -> String {
    keys.replace("\\u001b", "\x1b")
        .replace("\\e", "\x1b")
        .replace("\\r", "\r")
        .replace("\\n", "\n")
        .replace("\\t", "\t")
        .replace("\\x03", "\x03")
        .replace("\\x04", "\x04")
}
