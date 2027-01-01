//! Runs [`ClawEffect`]s for [`LiveSession`]: opens sessions on the daemon, forwards their events
//! into `poll`, and carries out what the engine asks of panes, tabs and shells.

#![forbid(unsafe_code)]

use std::time::Duration;

use boxxy_claw_protocol::characters::{
    CHARACTER_CACHE, CLAIMS_CACHE, CharacterClaim, CharacterInfo, find_character_exact,
    resolve_character,
};
use boxxy_claw_protocol::{ClawEngineEvent, ClawMessage, SlashCommand, SpawnLocation};
use boxxy_claw_ui::{TimelineAction, timeline_scroll_key};
use boxxy_claw_widget::{BtwState, ClawInputHost, ComposerSubmission, IngestBatch, OverlayAction};
use boxxy_settings::Settings;
use boxxy_store::StoreOpenRequest;
use boxxy_terminal::pane::claw::{cd_command, release_holder, unescape_keys};
use boxxy_terminal::{
    ClawEffect, Direction, OpenGoal, OpenOutcome, OpenRequest, Outgoing, PaneState,
    announce_settings_changed, open_session, reduce, run_outbox, try_get_agent,
};
use boxxy_window::application_detector::TabIndicatorKind;
use boxxy_window::{AppWindowState, CharacterAlert, SoundCue, TabBarAction, WindowAction};
use rune::{Tx, WakeKey};

use crate::live::{LiveEvent, LiveSession};
use crate::live_close::ShellUpdate;
use crate::live_media::{tick_viewers, viewers_due};
use crate::live_sidebar::SidebarUpdate;
use crate::windows;

/// Drives the drawers' tips and the Escape countdown.
const WAKE_CLAW_TIMERS: WakeKey = WakeKey::new(0xB0CC_0602);

/// A claim that takes longer than this has failed.
const OPEN_TIMEOUT: Duration = Duration::from_secs(30);

/// Results of background Claw work. Addressed by pane id, so background tabs keep up.
#[allow(clippy::large_enum_variant)]
pub(crate) enum ClawUpdate {
    Event {
        pane_id: String,
        attempt: u64,
        event: ClawEngineEvent,
    },
    Opened {
        pane_id: String,
        attempt: u64,
        result: Result<(OpenOutcome, async_channel::Sender<Outgoing>), String>,
    },
    /// A shell came back, perhaps with the session that was running in it.
    Reattached {
        pane_id: String,
        attempt: u64,
        session_id: Option<String>,
        outbox: async_channel::Sender<Outgoing>,
    },
    LinkLost {
        pane_id: String,
        attempt: u64,
        message: String,
    },
    /// Whether the folder of a resumed conversation still exists.
    FolderChecked {
        pane_id: String,
        path: String,
        exists: bool,
    },
    /// Files for the composer have been read.
    FilesRead {
        pane_id: String,
        batch: IngestBatch,
    },
    /// A folder's files are in the index.
    FilesListed,
    SessionsListed {
        request: u64,
        sessions: Vec<boxxy_db::models::Session>,
    },
    Sidebar(SidebarUpdate),
    /// A detached shell is gone, so its tab gets a new one.
    StartShell {
        tab_id: String,
        pane_id: String,
        cwd: Option<String>,
    },
}

impl ClawUpdate {
    pub(crate) fn pane_id(&self) -> Option<&str> {
        match self {
            Self::Event { pane_id, .. }
            | Self::Opened { pane_id, .. }
            | Self::Reattached { pane_id, .. }
            | Self::LinkLost { pane_id, .. }
            | Self::FolderChecked { pane_id, .. }
            | Self::FilesRead { pane_id, .. }
            | Self::StartShell { pane_id, .. } => Some(pane_id),
            Self::FilesListed | Self::SessionsListed { .. } | Self::Sidebar(_) => None,
        }
    }
}

/// Starts opening a session. Replaced in tests, which have no daemon.
pub(crate) type ClawOpener = std::rc::Rc<dyn Fn(&LiveSession, OpenRequest)>;

/// Sends updates to `poll` from any thread.
#[derive(Clone)]
pub(crate) struct Updates {
    tx: async_channel::Sender<LiveEvent>,
    waker: Option<rune::Waker>,
    is_main: bool,
}

impl Updates {
    /// Sends to the window that has the event's pane, or else to this one.
    pub(crate) fn send(&self, event: LiveEvent) {
        let pane_id = event.pane_id().map(str::to_string);
        windows::send(self, pane_id.as_deref(), event);
    }

    /// Redraws the window that has `pane_id`.
    pub(crate) fn redraw_pane(&self, pane_id: &str) {
        windows::send(self, Some(pane_id), LiveEvent::PtyWakeup);
    }

    pub(crate) fn queue(&self, event: LiveEvent) {
        let _ = self.tx.try_send(event);
    }

    pub(crate) fn wake(&self) {
        if let Some(waker) = &self.waker {
            waker();
        }
    }

    pub(crate) fn is_same_window(&self, other: &Self) -> bool {
        self.tx.same_channel(&other.tx)
    }

    pub(crate) const fn is_main(&self) -> bool {
        self.is_main
    }

    /// The window that reads the updates is gone.
    pub(crate) fn is_closed(&self) -> bool {
        self.tx.is_closed()
    }

    pub(crate) fn shell(&self, update: ShellUpdate) {
        self.send(LiveEvent::Shell(update));
    }

    pub(crate) fn claw(&self, update: ClawUpdate) {
        self.send(LiveEvent::Claw(Box::new(update)));
    }

    pub(crate) async fn forward(
        self,
        pane_id: String,
        attempt: u64,
        events: async_channel::Receiver<ClawEngineEvent>,
    ) {
        while let Ok(event) = events.recv().await {
            self.claw(ClawUpdate::Event {
                pane_id: pane_id.clone(),
                attempt,
                event,
            });
        }
    }
}

/// Whether Vibe Mode may run in the pane's folder.
pub(crate) fn vibe_allowed(pane: &PaneState) -> bool {
    Settings::load().may_vibe_in(pane.working_dir.as_deref().unwrap_or_default())
}

impl LiveSession {
    pub(crate) fn updates(&self) -> Updates {
        Updates {
            tx: self.tx.clone(),
            waker: self.waker.borrow().clone(),
            is_main: self.is_main,
        }
    }

    /// Changes a pane, then runs the resulting effects with the window released.
    pub(crate) fn with_claw_pane(
        &self,
        pane_id: &str,
        tx: &mut Tx,
        f: impl FnOnce(&mut PaneState) -> Vec<ClawEffect>,
    ) -> bool {
        let btw_changed;
        let effects = {
            let mut win = self.window.borrow_mut();
            let Some(pane) = win.pane_mut(pane_id) else {
                return false;
            };
            let was_visible = pane.is_claw_drawer_visible();
            let btw_open = pane.is_btw_open();
            let effects = f(pane);
            if pane.is_claw_drawer_visible() != was_visible {
                // Rune fades only what the user's own input shows; the engine opens drawers too.
                tx.animated();
            }
            btw_changed = pane.is_btw_open() != btw_open;
            effects
        };
        if btw_changed {
            self.sync_modal_toast_state(false);
        }
        for effect in effects {
            self.run_claw_effect(pane_id, effect, tx);
        }
        sync_tab_indicators(&mut self.window.borrow_mut());
        self.arm_claw_timers(tx);
        true
    }

    /// Runs the drawers' timers. Returns `true` when something on screen changed.
    pub(crate) fn tick_claw_timers(&self, now: f64, tx: &mut Tx) -> bool {
        let reduced_motion = self.reduced_motion.get();
        let mut changed = false;
        let mut typed = false;
        {
            let mut win = self.window.borrow_mut();
            let visible = win.window_visible;
            let active = win.active_tab_idx;
            typed |= visible && tick_viewers(&mut win, now);
            for (idx, tab) in win.tabs.iter_mut().enumerate() {
                if !visible || idx != active {
                    continue;
                }
                for pane in tab.terminal.panes.values_mut() {
                    typed |= pane.tick_claw_timeline(now, reduced_motion);
                    if let Some(aux) = pane.aux.as_mut() {
                        changed |= aux.claw_overlay.tick(now);
                    }
                }
            }
        }
        if changed {
            // Tips fade, which Rune skips for changes that no input caused.
            tx.animated();
        }
        self.arm_claw_timers(tx);
        changed || typed
    }

    /// Asks for a wake at the next drawer timer, or none when every visible drawer is at rest.
    pub(crate) fn arm_claw_timers(&self, tx: &mut Tx) {
        let mut win = self.window.borrow_mut();
        let viewers = viewers_due(&mut win);
        let due = win
            .active_tab()
            .filter(|_| win.window_visible)
            .into_iter()
            .flat_map(|t| t.terminal.panes.values())
            .filter_map(PaneState::claw_timer_due)
            .chain(viewers.filter(|_| win.window_visible))
            .min_by(f64::total_cmp);
        if let Some(due) = due {
            tx.wake_at_key(WAKE_CLAW_TIMERS, due);
        } else if self.claw_timer_due.get().is_some() {
            tx.cancel_wake(WAKE_CLAW_TIMERS);
        }
        self.claw_timer_due.set(due);
    }

    pub(crate) fn submit_claw(&self, pane_id: &str, submission: ComposerSubmission, tx: &mut Tx) {
        let command = SlashCommand::parse(&submission.payload.text).map(|(cmd, _)| cmd);
        self.with_claw_pane(pane_id, tx, |pane| {
            let vibe = vibe_allowed(pane);
            pane.submit_claw(submission, vibe)
        });
        if command == Some(SlashCommand::Btw) {
            return;
        }
        // Sending returns to the end, where the answer will appear.
        tx.scroll_to_bottom(timeline_scroll_key(pane_id));
    }

    pub(crate) fn apply_claw_action(&self, pane_id: &str, action: OverlayAction, tx: &mut Tx) {
        self.with_claw_pane(pane_id, tx, |pane| {
            let vibe = vibe_allowed(pane);
            pane.apply_claw_action(action, vibe)
        });
    }

    pub(crate) fn apply_claw_timeline_action(
        &self,
        pane_id: &str,
        action: TimelineAction,
        tx: &mut Tx,
    ) {
        self.with_claw_pane(pane_id, tx, |pane| pane.apply_claw_timeline_action(action));
    }

    /// Starts the task given to a pane that another agent opened.
    pub(crate) fn start_claw_intent(&self, pane_id: &str, tx: &mut Tx) {
        self.with_claw_pane(pane_id, tx, PaneState::start_claw_intent);
    }

    pub(crate) fn end_claw_session(&self, pane_id: &str, tx: &mut Tx) {
        self.with_claw_pane(pane_id, tx, |pane| {
            pane.end_claw_session();
            Vec::new()
        });
    }

    pub(crate) fn handle_claw_update(
        &self,
        inputs: &mut ClawInputHost,
        update: ClawUpdate,
        tx: &mut Tx,
    ) {
        match update {
            ClawUpdate::Event {
                pane_id,
                attempt,
                event,
            } => {
                if matches!(
                    event,
                    ClawEngineEvent::TitleChanged(_) | ClawEngineEvent::DiagnosisComplete { .. }
                ) {
                    self.history.borrow_mut().stale = true;
                }
                let may_open_btw = self.may_open_btw_answer(inputs, &pane_id);
                self.with_claw_pane(&pane_id, tx, |pane| {
                    if !pane.claw_mut().session.accepts(attempt) {
                        return Vec::new();
                    }
                    let was_loading = pane.btw().is_some_and(BtwState::is_loading);
                    let mut effects = reduce(pane, event);
                    if was_loading {
                        effects.extend(pane.present_btw_answer(may_open_btw));
                    }
                    effects
                });
            }
            ClawUpdate::Opened {
                pane_id,
                attempt,
                result,
            } => {
                let claimed = matches!(result, Ok((OpenOutcome::Ready { .. }, _)));
                let found = self.with_claw_pane(&pane_id, tx, |pane| match result {
                    Ok((outcome, outbox)) => pane.claw_opened(attempt, outcome, outbox),
                    Err(message) => pane.claw_open_failed(attempt, message),
                });
                if claimed && !found {
                    // The pane closed while its session was opening.
                    release_holder(pane_id);
                }
            }
            ClawUpdate::Reattached {
                pane_id,
                attempt,
                session_id,
                outbox,
            } => {
                self.with_claw_pane(&pane_id, tx, |pane| {
                    pane.claw_reattached(attempt, session_id, outbox);
                    Vec::new()
                });
            }
            ClawUpdate::LinkLost {
                pane_id,
                attempt,
                message,
            } => {
                self.with_claw_pane(&pane_id, tx, |pane| pane.claw_link_lost(attempt, message));
            }
            ClawUpdate::FolderChecked {
                pane_id,
                path,
                exists,
            } => {
                self.with_claw_pane(&pane_id, tx, |pane| {
                    if exists {
                        pane.offer_folder(path);
                        return Vec::new();
                    }
                    vec![ClawEffect::Notify {
                        title: "Folder not found".to_string(),
                        body: Some(format!(
                            "Directory '{path}' no longer exists. Staying in current folder."
                        )),
                    }]
                });
            }
            ClawUpdate::FilesRead { pane_id, batch } => {
                self.attach_read_files(inputs, &pane_id, batch, tx);
            }
            ClawUpdate::FilesListed => self.completions_loaded(inputs),
            ClawUpdate::SessionsListed { request, sessions } => {
                self.sessions_listed(inputs, request, sessions);
            }
            ClawUpdate::Sidebar(update) => self.sidebar_updated(update, tx),
            ClawUpdate::StartShell {
                tab_id,
                pane_id,
                cwd,
            } => self.spawn_pty_for(tab_id, pane_id, cwd, None),
        }
    }

    pub(crate) fn run_claw_effect(&self, pane_id: &str, effect: ClawEffect, tx: &mut Tx) {
        match effect {
            ClawEffect::Copy(text) => tx.copy(text),
            ClawEffect::Viewer(effect) => {
                let cwd = self
                    .window
                    .borrow()
                    .pane(pane_id)
                    .and_then(|p| p.working_dir.clone());
                self.updates().send(LiveEvent::Viewer { effect, cwd });
            }
            ClawEffect::Open(request) => {
                let open = self.claw_opener.borrow().clone();
                open(self, request);
            }
            ClawEffect::Post(msg) => {
                if let Some(pane) = self.window.borrow_mut().pane_mut(pane_id) {
                    pane.send_claw(Outgoing::Message(msg));
                }
            }
            ClawEffect::RunCommand {
                target,
                line,
                engine_waits,
            } => self.run_command(pane_id, target, line, engine_waits, tx),
            ClawEffect::RunScript { filename, script } => {
                self.write_script(pane_id, filename, script);
            }
            ClawEffect::Scrollback {
                target,
                max_lines,
                offset_lines,
                request_id,
            } => {
                let target = target.as_deref().unwrap_or(pane_id);
                let text = self
                    .window_of_pane(target)
                    .window
                    .borrow()
                    .pane(target)
                    .and_then(|p| p.request_snapshot(max_lines, offset_lines));
                if let Some(pane) = self.window.borrow_mut().pane_mut(pane_id) {
                    pane.send_claw(Outgoing::Scrollback { request_id, text });
                }
            }
            ClawEffect::CheckFolder(path) => self.check_folder(pane_id, path),
            ClawEffect::ChangeDir(path) => {
                let busy = self.window.borrow().pane(pane_id).is_none_or(|pane| {
                    pane.is_full_screen() || !pane.write_to_pty(cd_command(&path))
                });
                if busy {
                    self.notify(
                        "Folder switch skipped".to_string(),
                        Some("The terminal is busy.".to_string()),
                    );
                }
            }
            ClawEffect::Branch {
                session_id,
                later_prompts,
            } => self.branch_session(pane_id, session_id, later_prompts),
            ClawEffect::ChooseCharacter(id) => self.choose_character(id, tx),
            ClawEffect::ChangePastSession(action) => self.handle_past_session(action, tx),
            ClawEffect::ShowHistory => self.show_history(tx),
            ClawEffect::FocusPane => {
                let mut win = self.window.borrow_mut();
                let tab = win
                    .tabs
                    .iter()
                    .position(|t| t.terminal.panes.contains_key(pane_id));
                if let Some(idx) = tab {
                    win.tabs[idx].terminal.focus_pane(pane_id);
                    win.select_tab(idx);
                    tx.focus_window(win.window_id.clone());
                }
            }
            ClawEffect::SpawnAgent {
                location,
                intent,
                request_id,
            } => self.spawn_agent(pane_id, location, intent, request_id),
            ClawEffect::CloseAgent {
                agent_name,
                pane_id,
            } => {
                let target = pane_id.unwrap_or_else(|| resolve_pane_id(&agent_name));
                self.window_of_pane(&target).close_agent(&target);
            }
            ClawEffect::InjectKeys {
                agent_name,
                pane_id,
                keys,
            } => {
                let target = pane_id.unwrap_or_else(|| resolve_pane_id(&agent_name));
                let owner = self.window_of_pane(&target);
                if let Some(pane) = owner.window.borrow().pane(&target) {
                    pane.write_to_pty(unescape_keys(&keys));
                }
            }
            ClawEffect::ReattachShell { pid, cwd } => {
                self.reattach_shell(pid, cwd.unwrap_or_default());
            }
            ClawEffect::PickFiles => self.pick_files(pane_id, tx),
            ClawEffect::TrustVibeFolder(dir) => self.trust_vibe_folder(pane_id, &dir),
            ClawEffect::AllowCommand(rule) => self.allow_command(pane_id, &rule),
            ClawEffect::OpenModels => self.updates().send(LiveEvent::OpenModels),
            ClawEffect::OpenStore => {
                self.handle_window_action(WindowAction::OpenStore(StoreOpenRequest::Default));
            }
            ClawEffect::ToggleCodeBlocks => self.toggle_code_blocks(),
            ClawEffect::Notify { title, body } => self.notify(title, body),
            ClawEffect::Alert {
                agent_name,
                character_id,
                summary,
                is_reminder,
            } => self.alert(pane_id, &agent_name, &character_id, summary, is_reminder),
            ClawEffect::Bell => {
                let mut win = self.window.borrow_mut();
                win.ring_bell(pane_id, tx.clock());
            }
        }
    }

    pub(crate) fn notify(&self, title: String, body: Option<String>) {
        if self.notify_in_preferences(&title, body.as_deref()) {
            return;
        }
        let toasts = &mut self.window.borrow_mut().toast_region;
        toasts.push_info(title, body, None);
    }

    fn trust_vibe_folder(&self, pane_id: &str, dir: &str) {
        let saved = Settings::try_update(|s| {
            if !s.vibe_trusted_dirs.iter().any(|d| d == dir) {
                s.vibe_trusted_dirs.push(dir.to_string());
            }
        });
        if let Err(err) = saved {
            self.notify(
                "Could not trust the folder".to_string(),
                Some(format!("Vibe Mode keeps asking in {dir}. {err}")),
            );
        }
        // Preferences keeps its own copy and would write the old one back.
        if let Some(prefs) = self.prefs.borrow_mut().inner.as_mut() {
            let saved = &Settings::load().vibe_trusted_dirs;
            prefs.settings.vibe_trusted_dirs.clone_from(saved);
        }
        let mut win = self.window.borrow_mut();
        let Some(pane) = win.pane_mut(pane_id) else {
            return;
        };
        if pane.has_claw_session() {
            // It may have been turned off while the proposal waited.
            pane.send_claw(if pane.is_vibe {
                Outgoing::TrustedVibe
            } else {
                Outgoing::NewSettings
            });
        } else {
            boxxy_sys_utils::runtime().spawn(announce_settings_changed());
        }
    }

    /// Opens a session on the daemon and then serves it until the pane lets go of it.
    pub(crate) fn open_claw_session(&self, request: OpenRequest) {
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn(async move {
            let (pane_id, attempt) = (request.pane_id.clone(), request.attempt);
            let (event_tx, events) = async_channel::unbounded();
            let (outbox, outgoing) = async_channel::unbounded();
            let open = async {
                let agent = try_get_agent().await?;
                let character = match &request.goal {
                    OpenGoal::Resume { session_id, .. } => session_character(session_id).await,
                    OpenGoal::TakeOver(companion) if companion.character_id.is_empty() => {
                        session_character(&companion.session_id).await
                    }
                    OpenGoal::Start { .. } | OpenGoal::Incognito | OpenGoal::TakeOver(_) => None,
                };
                let outcome = open_session(agent, request, character, event_tx).await?;
                anyhow::Ok((agent, outcome))
            };
            let result = match tokio::time::timeout(OPEN_TIMEOUT, open).await {
                Ok(Ok(opened)) => Ok(opened),
                Ok(Err(err)) => {
                    log::warn!("Failed to open Claw session: {err:#}");
                    Err(err.to_string())
                }
                Err(_) => Err("boxxy-agent did not answer in time.".to_string()),
            };
            let (agent, session_id, result) = match result {
                Ok((agent, outcome)) => {
                    let id = match &outcome {
                        OpenOutcome::Ready { session_id, .. } => Some(session_id.clone()),
                        OpenOutcome::FocusedElsewhere | OpenOutcome::RestoreShell { .. } => None,
                    };
                    (Some(agent), id, Ok((outcome, outbox)))
                }
                Err(message) => (None, None, Err(message)),
            };
            updates.claw(ClawUpdate::Opened {
                pane_id: pane_id.clone(),
                attempt,
                result,
            });
            // Events wait in `events` until here, so they always follow `Opened`.
            if let (Some(agent), Some(session_id)) = (agent, session_id) {
                tokio::spawn(updates.clone().forward(pane_id.clone(), attempt, events));
                if let Err(err) = run_outbox(agent, session_id, outgoing).await {
                    updates.claw(ClawUpdate::LinkLost {
                        pane_id,
                        attempt,
                        message: err.to_string(),
                    });
                }
            }
        });
    }

    fn check_folder(&self, pane_id: &str, path: String) {
        let updates = self.updates();
        let pane_id = pane_id.to_string();
        boxxy_sys_utils::runtime().spawn(async move {
            let exists = tokio::fs::metadata(&path)
                .await
                .is_ok_and(|meta| meta.is_dir());
            updates.claw(ClawUpdate::FolderChecked {
                pane_id,
                path,
                exists,
            });
        });
    }

    fn spawn_agent(
        &self,
        source: &str,
        location: SpawnLocation,
        intent: Option<String>,
        request_id: Option<uuid::Uuid>,
    ) {
        let cwd = {
            let win = self.window.borrow();
            win.pane(source).and_then(|p| p.working_dir.clone())
        };
        let new_id = match location {
            SpawnLocation::NewTab => {
                self.handle_window_action(WindowAction::TabBar(TabBarAction::NewTab));
                let win = self.window.borrow();
                win.active_tab().map(|t| t.terminal.active_pane_id.clone())
            }
            SpawnLocation::VerticalSplit => self.split_pane(source, Direction::Right),
            SpawnLocation::HorizontalSplit => self.split_pane(source, Direction::Down),
        };
        let Some(new_id) = new_id else {
            return;
        };
        let reply_to = {
            let mut win = self.window.borrow_mut();
            if let (Some(intent), Some(pane)) = (intent, win.pane_mut(&new_id)) {
                pane.set_claw_intent(intent);
            }
            win.pane_mut(source)
                .and_then(|p| p.claw_mut().session.outbox())
        };
        if let (Some(request_id), Some(reply_to)) = (request_id, reply_to) {
            boxxy_sys_utils::runtime().spawn(async move {
                let alias = match try_get_agent().await {
                    Ok(agent) => agent
                        .update_workspace_pane(
                            new_id.clone(),
                            cwd.unwrap_or_default(),
                            String::new(),
                            String::new(),
                            "Idle".to_string(),
                        )
                        .await
                        .unwrap_or_else(|_| new_id.clone()),
                    Err(_) => new_id.clone(),
                };
                let _ = reply_to.try_send(Outgoing::Message(ClawMessage::SpawnAgentReply {
                    request_id,
                    pane_id: new_id,
                    alias,
                }));
            });
        }
    }

    fn alert(
        &self,
        pane_id: &str,
        agent_name: &str,
        character_id: &str,
        summary: Option<String>,
        is_reminder: bool,
    ) {
        let catalog = CHARACTER_CACHE.load();
        let character = find_character_exact(&catalog, character_id, &[agent_name]);
        let name = character.map_or_else(
            || boxxy_claw_ui::prettify_character_name(agent_name),
            boxxy_claw_ui::resolve_character_display_name,
        );
        let name = name.split(' ').next().filter(|s| !s.is_empty());
        let name = name.unwrap_or("Claw").to_string();
        let color = character.map_or_else(String::new, |c| c.config.color.clone());
        let summary = summary.unwrap_or_else(|| format!("{name} has finished a timer."));
        let mut win = self.window.borrow_mut();
        let active = win.active_tab().map(|t| t.meta.id.clone());
        let Some(tab_id) = win
            .tabs
            .iter()
            .find(|t| t.terminal.panes.contains_key(pane_id))
            .map(|t| t.meta.id.clone())
        else {
            return;
        };
        let settings = Settings::load();
        if is_reminder && settings.enable_timer_sounds {
            win.sound_cues.play(SoundCue::Timer);
        } else if !is_reminder && settings.enable_task_sounds {
            win.sound_cues.play(SoundCue::Task);
        }
        let in_view = win.window_focused && active.as_ref() == Some(&tab_id);
        win.toast_region.push_character_alert(CharacterAlert {
            character_id: character.map_or(character_id, |c| &c.config.id).to_string(),
            name,
            color,
            message: summary,
            tab_id,
            pane_id: pane_id.to_string(),
            is_reminder,
            in_view,
        });
    }
}

/// Shows which tabs have a conversation or a reminder.
fn sync_tab_indicators(win: &mut AppWindowState) {
    for tab in &mut win.tabs {
        let mut panes = tab.terminal.panes.values();
        tab.meta.indicator = if panes.clone().any(PaneState::has_pending_claw_task) {
            TabIndicatorKind::Timer
        } else if panes.any(|p| p.is_claw_active) {
            TabIndicatorKind::Claw
        } else {
            TabIndicatorKind::None
        };
    }
}

/// Finds which character a past conversation was with.
async fn session_character(session_id: &str) -> Option<String> {
    let db = boxxy_db::Db::new().await.ok()?;
    let session = boxxy_db::store::Store::new(db.pool())
        .get_session(session_id)
        .await
        .ok()??;
    let names = [
        session.character_display_name.as_str(),
        session.agent_name.as_deref().unwrap_or_default(),
        session.name.as_str(),
    ];
    resolve_character(&CHARACTER_CACHE.load(), &session.character_id, &names)
        .map(|c| c.config.id.clone())
}

fn normalize_peer_key(raw: &str) -> String {
    raw.trim()
        .trim_start_matches(['@', ':'])
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .map(|c| c.to_ascii_lowercase())
        .collect()
}

/// Finds the pane an agent means by a pane id, character or petname.
pub(crate) fn resolve_pane_id_in(
    target: &str,
    claims: &[CharacterClaim],
    catalog: &[CharacterInfo],
) -> String {
    let target = target.trim().trim_start_matches(['@', ':']).trim();
    if target.is_empty() {
        return String::new();
    }
    let key = normalize_peer_key(target);
    let names_match = |name: &str| !key.is_empty() && normalize_peer_key(name) == key;
    claims
        .iter()
        .find(|claim| {
            claim.holder_id.eq_ignore_ascii_case(target)
                || claim.character_id.eq_ignore_ascii_case(target)
                || names_match(&claim.petname)
                || catalog
                    .iter()
                    .find(|c| c.config.id == claim.character_id)
                    .is_some_and(|c| {
                        names_match(&c.config.display_name) || names_match(&c.config.name)
                    })
        })
        .map_or_else(|| target.to_string(), |claim| claim.holder_id.clone())
}

fn resolve_pane_id(target: &str) -> String {
    resolve_pane_id_in(target, &CLAIMS_CACHE.load(), &CHARACTER_CACHE.load())
}
