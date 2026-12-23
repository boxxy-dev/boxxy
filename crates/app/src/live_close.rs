//! Closing panes, tabs and the window, and the shells that go to the background instead: finds
//! out what still runs before anything closes, tells the daemon what to do with the rest, and
//! brings detached shells back.

#![forbid(unsafe_code)]

use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

use boxxy_bookmarks::BookmarkEditorState;
use boxxy_claw_protocol::characters::{CHARACTER_CACHE, CLAIMS_CACHE, is_incognito_character};
use boxxy_claw_protocol::{PendingTaskInfo, TaskType};
use boxxy_command_palette::CommandPaletteState;
use boxxy_model_selection::GlobalModelSelectorHost;
use boxxy_settings::Settings;
use boxxy_terminal::pane::spawn::reattach_detached_pty;
use boxxy_terminal::{
    AgentManager, CloseFate, ClosedPane, Companion, DetachedSessionInfo, Direction, PaneState,
    TERMINAL_EVENT_BUS, TerminalEventKind, new_pane_id, parse_layout_tag, run_outbox,
    try_get_agent,
};
use boxxy_viewer::MediaHost;
use boxxy_window::{
    AppWindowState, BackgroundShellsAction, CloseDecision, CloseItem, CloseScope, CloseWork,
    WindowTab, deserves_bell,
};
use rune::Tx;
use tokio::sync::broadcast::error::RecvError;

use crate::live::{LiveEvent, LiveSession};
use crate::live_claw::{ClawUpdate, Updates};
use crate::live_converse::{Converse, pending_conversations};
use crate::live_pty::pty_waker;
use crate::windows;

/// A shell that does not answer for this long counts as idle.
const PROCESS_TIMEOUT: Duration = Duration::from_millis(500);
/// The window closes after this long even if the daemon has not answered.
const SETTLE_TIMEOUT: Duration = Duration::from_secs(5);
/// How long a terminated shell takes to leave the daemon's list.
const TERMINATE_DELAY: Duration = Duration::from_millis(100);

/// The panes that are about to close.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct CloseTargets {
    pub(crate) pids: Vec<u32>,
    pub(crate) pane_ids: HashSet<String>,
    /// Pane and character name of each open conversation.
    pub(crate) agents: Vec<(String, String)>,
}

/// A detached shell on its way into a pane.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Reattach {
    pub(crate) tab_id: String,
    pub(crate) pane_id: String,
    pub(crate) layout_tag: String,
    pub(crate) attempt: u64,
    pub(crate) pid: u32,
    pub(crate) cwd: String,
}

/// Work for the daemon.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ShellJob {
    Check {
        scope: CloseScope,
        targets: CloseTargets,
    },
    Settle {
        panes: Vec<ClosedPane>,
        fate: CloseFate,
        /// The window waits for this before it closes.
        closes_window: bool,
    },
    /// Read the detached shells, to show them in the dialog if `open` is set.
    List {
        open: bool,
    },
    /// End a detached shell; pid 0 means all of them.
    Terminate(u32),
    ReattachAll,
    Reattach(Reattach),
}

/// Runs a [`ShellJob`]. Replaced in tests, which have no daemon.
pub(crate) type ShellRunner = Rc<dyn Fn(&LiveSession, ShellJob)>;

pub(crate) enum ShellUpdate {
    /// What runs in the panes that are about to close.
    Checked {
        scope: CloseScope,
        work: CloseWork,
    },
    /// The daemon has taken over; the window can go.
    CloseWindow,
    Listed {
        shells: Vec<DetachedSessionInfo>,
        open: bool,
    },
    /// Something outside the window asked for a shell; pid 0 means all of them.
    Restore {
        pid: u32,
        cwd: String,
    },
    ReattachAll(Vec<DetachedSessionInfo>),
    /// Something outside the window asked for a conversation.
    Converse {
        with: Converse,
        cwd: String,
        /// The app was started for it, so its empty first tab will do.
        at_start: bool,
    },
}

/// The surfaces that would cover the question about closing.
pub(crate) struct CoveringHosts<'a> {
    pub(crate) palette: &'a mut CommandPaletteState,
    pub(crate) models: &'a mut GlobalModelSelectorHost,
    pub(crate) media: &'a mut MediaHost,
    pub(crate) bookmark_editor: &'a mut Option<BookmarkEditorState>,
}

impl LiveSession {
    fn run_shell_job(&self, job: ShellJob) {
        let run = self.shell_runner.borrow().clone();
        run(self, job);
    }

    pub(crate) fn request_close(&self, scope: CloseScope) {
        self.window.borrow_mut().request_close(scope);
        self.check_close_request();
    }

    /// Starts looking into a close request that the window has just taken, if any.
    pub(crate) fn check_close_request(&self) {
        let (scope, targets) = {
            let mut win = self.window.borrow_mut();
            let Some(scope) = win.take_close_request() else {
                return;
            };
            let targets = close_targets(&win.panes_in(&scope));
            (scope, targets)
        };
        self.run_shell_job(ShellJob::Check { scope, targets });
    }

    pub(crate) fn handle_shell_update(
        &self,
        update: ShellUpdate,
        hosts: CoveringHosts<'_>,
        tx: &mut Tx,
    ) {
        match update {
            ShellUpdate::Checked { scope, work } => {
                {
                    let mut win = self.window.borrow_mut();
                    if win.panes_in(&scope).is_empty() {
                        // Its programs have ended since.
                        win.close_guard.finish();
                        return;
                    }
                }
                let daemon_alive = work.daemon_alive;
                let fate = self.window.borrow_mut().close_checked(scope.clone(), work);
                match fate {
                    Some(fate) => self.finish_close(&scope, fate, daemon_alive, tx),
                    None => self.uncover_close_dialog(hosts),
                }
            }
            ShellUpdate::CloseWindow => tx.close_window(),
            ShellUpdate::Listed { shells, open } => {
                let mut win = self.window.borrow_mut();
                let none = shells.is_empty();
                win.bg_shells_dialog.set_sessions(shells);
                win.bg_shells_dialog.open |= open && !none;
                win.sync_modal_toast_deferral();
                drop(win);
                if open && none {
                    self.notify("No detached background shells.".into(), None);
                }
            }
            ShellUpdate::Restore { pid, cwd } => {
                // Every window hears of it.
                if windows::is_first(self) {
                    self.reattach_shell(pid, cwd);
                }
            }
            ShellUpdate::ReattachAll(shells) => self.reattach_shells(shells),
            ShellUpdate::Converse {
                with,
                cwd,
                at_start,
            } => {
                if windows::is_first(self) {
                    self.converse(with, cwd, at_start, tx);
                }
            }
        }
    }

    /// The question is part of the window, which these would cover.
    fn uncover_close_dialog(&self, hosts: CoveringHosts<'_>) {
        hosts.palette.close();
        hosts.models.close();
        hosts.media.close();
        self.prefs.borrow_mut().close();
        self.close_bookmark_editor(hosts.bookmark_editor);
        self.sync_modal_toast_state(false);
    }

    pub(crate) fn answer_close_dialog(&self, decision: CloseDecision, tx: &mut Tx) {
        let answer = self.window.borrow_mut().resolve_close_dialog(decision);
        self.sync_modal_toast_state(false);
        if let Some((scope, fate)) = answer {
            self.finish_close(&scope, fate, true, tx);
        }
    }

    /// Closes what the user asked to close.
    fn finish_close(&self, scope: &CloseScope, fate: CloseFate, daemon_alive: bool, tx: &mut Tx) {
        let scope = scope_now(&self.window.borrow(), scope);
        let closes_window = scope == CloseScope::Window;
        let panes = {
            let mut win = self.window.borrow_mut();
            let panes = win.close(&scope);
            if !closes_window {
                win.close_guard.finish();
            }
            panes
        };
        if daemon_alive {
            self.settle(panes, fate, closes_window);
        } else if closes_window {
            tx.close_window();
        }
    }

    /// Closes a pane whose program has ended, without asking, and the tab or window with it if
    /// nothing else is in there. A pane started with `--hold` stays, with its output.
    ///
    /// Both the agent's report and the end of the output lead here, whichever comes first. When
    /// the agent itself stops, its shells go with it and only the output ends.
    pub(crate) fn close_exited(
        &self,
        pane_id: &str,
        bookmark_editor: &mut Option<BookmarkEditorState>,
        tx: &mut Tx,
    ) {
        let (scope, hold) = {
            let mut win = self.window.borrow_mut();
            let Some(pane) = win.pane_mut(pane_id) else {
                return;
            };
            if pane.pid.take().is_none() {
                // Closed already, with a window that is about to go, or held.
                return;
            }
            pane.foreground_process = None;
            let hold = pane.hold_on_exit;
            let ended = pane.running_command.take();
            if ended.is_some_and(|command| deserves_bell(&command)) {
                win.ring_bell(pane_id, tx.clock());
            }
            let scope = CloseScope::Pane {
                tab_id: String::new(),
                pane_id: pane_id.to_string(),
            };
            (scope_now(&win, &scope), hold)
        };
        let closes_window = scope == CloseScope::Window;
        if hold || (closes_window && self.keeps_window_for_bookmark(bookmark_editor, tx)) {
            self.end_claw_session(pane_id, tx);
            return;
        }
        let panes = {
            let mut win = self.window.borrow_mut();
            let panes = win.close(&scope);
            let question = win.close_dialog.as_ref().map(|d| d.scope.clone());
            if question.is_some_and(|q| closes_window || win.panes_in(&q).is_empty()) {
                win.resolve_close_dialog(CloseDecision::Cancel);
            }
            if closes_window {
                win.close_guard.try_begin();
            }
            panes
        };
        self.sync_modal_toast_state(false);
        self.settle(panes, CloseFate::Terminate, closes_window);
    }

    /// Closes a pane that an agent is done with, without asking. The last tab stays.
    pub(crate) fn close_agent(&self, pane_id: &str) {
        let panes = {
            let mut win = self.window.borrow_mut();
            let Some(tab) = win
                .tabs
                .iter()
                .find(|t| t.terminal.panes.contains_key(pane_id))
            else {
                return;
            };
            let tab_id = tab.meta.id.clone();
            let scope = if tab.terminal.has_splits() {
                CloseScope::Pane {
                    tab_id,
                    pane_id: pane_id.to_string(),
                }
            } else {
                CloseScope::Tab { tab_id }
            };
            win.close(&scope)
        };
        // An agent of another window may have asked.
        self.updates().send(LiveEvent::PtyWakeup);
        self.settle(panes, CloseFate::Terminate, false);
    }

    fn settle(&self, panes: Vec<ClosedPane>, fate: CloseFate, closes_window: bool) {
        if !panes.is_empty() && !closes_window {
            // Their scrollback may have been large.
            boxxy_sys_utils::schedule_idle_memory_trim(boxxy_sys_utils::DEFAULT_IDLE_TRIM_DELAY);
        }
        if closes_window || !panes.is_empty() {
            self.run_shell_job(ShellJob::Settle {
                panes,
                fate,
                closes_window,
            });
        }
    }

    /// Shows the detached shells, or a notice when there are none.
    pub(crate) fn open_background_shells(&self) {
        {
            let mut win = self.window.borrow_mut();
            win.close_tab_overview();
            win.hamburger_open = false;
            // The known ones show at once, and the daemon's list follows.
            win.bg_shells_dialog.open = win.bg_shells_dialog.count() > 0;
            win.sync_modal_toast_deferral();
        }
        self.run_shell_job(ShellJob::List { open: true });
    }

    pub(crate) fn handle_background_shells(&self, action: BackgroundShellsAction) {
        {
            let mut win = self.window.borrow_mut();
            win.bg_shells_dialog.apply(&action);
            win.sync_modal_toast_deferral();
        }
        match action {
            BackgroundShellsAction::Dismiss => {}
            BackgroundShellsAction::Reattach { pid, cwd } => self.reattach_shell(pid, cwd),
            BackgroundShellsAction::Terminate(pid) => self.run_shell_job(ShellJob::Terminate(pid)),
            BackgroundShellsAction::RestoreAll => self.run_shell_job(ShellJob::ReattachAll),
            BackgroundShellsAction::TerminateAll => self.run_shell_job(ShellJob::Terminate(0)),
        }
    }

    /// Brings a detached shell back in a new tab, with its session if it had one. Pid 0 brings
    /// all of them back.
    pub(crate) fn reattach_shell(&self, pid: u32, cwd: String) {
        if pid == 0 {
            self.run_shell_job(ShellJob::ReattachAll);
            return;
        }
        self.reattach_into(None, Direction::Right, pid, cwd);
    }

    /// Brings shells back, with those that shared a tab in one tab again.
    fn reattach_shells(&self, shells: Vec<DetachedSessionInfo>) {
        for tab in group_by_tab(shells) {
            let mut tab_id = None;
            for (direction, shell) in tab {
                let target = tab_id.as_deref();
                tab_id = self.reattach_into(target, direction, shell.pid, shell.cwd);
            }
        }
    }

    /// Opens a pane for a detached shell, in a new tab or next to the active pane of `tab_id`.
    /// Returns the tab's id.
    fn reattach_into(
        &self,
        tab_id: Option<&str>,
        direction: Direction,
        pid: u32,
        cwd: String,
    ) -> Option<String> {
        let settings = Settings::load();
        let is_dark = self.is_dark();
        let mut pane = PaneState::new_blank(new_pane_id());
        pane.apply_settings(&settings, is_dark);
        pane.working_dir = (!cwd.is_empty()).then(|| cwd.clone());
        let attempt = pane.expect_claw_session();
        let pane_id = pane.id.clone();
        let (tab_id, layout_tag) = {
            let mut win = self.window.borrow_mut();
            let tab_id = match tab_id {
                Some(id) => {
                    let tab = win.tabs.iter_mut().find(|t| t.meta.id == id)?;
                    tab.terminal.split_active(direction, pane);
                    win.sync_pane_lifecycle();
                    id.to_string()
                }
                None => {
                    // `add_tab` picks the id.
                    let mut tab = WindowTab::new("", pane);
                    tab.meta.color = settings
                        .colored_tabs
                        .then(|| crate::live_appearance::random_tab_color(&win));
                    tab.terminal.dim_inactive_panes = settings.dim_inactive_panes;
                    tab.terminal.pane_move_handle = settings.pane_move_handle;
                    win.add_tab(tab)
                }
            };
            let tab = win.tabs.iter().find(|t| t.meta.id == tab_id)?;
            let layout_tag = tab.terminal.layout_tag(&pane_id);
            (tab_id, layout_tag)
        };
        self.run_shell_job(ShellJob::Reattach(Reattach {
            tab_id: tab_id.clone(),
            pane_id,
            layout_tag,
            attempt,
            pid,
            cwd,
        }));
        Some(tab_id)
    }

    /// Follows the daemon's detached shells, requests from elsewhere to bring one back, and what
    /// the daemon has to say.
    pub(crate) fn watch_background_shells(&self) {
        let updates = self.updates();
        let is_first = windows::is_first(self);
        let mut events = TERMINAL_EVENT_BUS.subscribe();
        boxxy_sys_utils::runtime().spawn(async move {
            if let Ok(agent) = try_get_agent().await {
                list_shells(agent, &updates, false).await;
                if is_first {
                    // Asked for while no window was open.
                    for (pid, cwd) in agent.take_pending_restores().await.unwrap_or_default() {
                        updates.shell(ShellUpdate::Restore { pid, cwd });
                    }
                    for (with, cwd) in pending_conversations(agent).await {
                        updates.shell(ShellUpdate::Converse {
                            with,
                            cwd,
                            at_start: true,
                        });
                    }
                    for notif in agent.take_pending_notifications().await.unwrap_or_default() {
                        updates.send(LiveEvent::DaemonNotification(Box::new(notif)));
                    }
                }
            }
            loop {
                let event = match events.recv().await {
                    Ok(event) => event.kind,
                    Err(RecvError::Lagged(_)) => {
                        if let Ok(agent) = try_get_agent().await {
                            list_shells(agent, &updates, false).await;
                        }
                        continue;
                    }
                    Err(RecvError::Closed) => return,
                };
                if updates.is_closed() {
                    return;
                }
                match event {
                    TerminalEventKind::DetachedSessionsChanged(shells) => {
                        updates.shell(ShellUpdate::Listed {
                            shells,
                            open: false,
                        });
                    }
                    TerminalEventKind::RestoreDetached(pid, cwd) => {
                        updates.shell(ShellUpdate::Restore { pid, cwd });
                    }
                    TerminalEventKind::SpawnCharacter(character_id, cwd) => {
                        updates.shell(ShellUpdate::Converse {
                            with: Converse::Character(character_id),
                            cwd,
                            at_start: false,
                        });
                    }
                    TerminalEventKind::ContinueCharacterSession {
                        holder_id,
                        session_id,
                        character_id,
                        cwd,
                    } => {
                        updates.shell(ShellUpdate::Converse {
                            with: Converse::Companion(Companion {
                                holder_id,
                                session_id,
                                character_id,
                            }),
                            cwd,
                            at_start: false,
                        });
                    }
                    TerminalEventKind::DaemonNotification(notif) => {
                        updates.send(LiveEvent::DaemonNotification(notif));
                    }
                    _ => {}
                }
            }
        });
    }

    /// Gives a shell back that arrived after its pane was closed. The daemon keeps it if it is
    /// busy, and ends it if it is idle.
    pub(crate) fn return_shell(&self, pid: u32) {
        boxxy_sys_utils::runtime().spawn(async move {
            if let Ok(agent) = try_get_agent().await
                && let Err(err) = agent.detach(pid).await
            {
                log::warn!("Failed to give pid {pid} back: {err:#}");
            }
        });
    }

    /// Runs a [`ShellJob`] on the daemon.
    pub(crate) fn run_on_daemon(&self, job: ShellJob) {
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn(async move {
            match job {
                ShellJob::Check { scope, targets } => {
                    let work = find_work(targets).await;
                    updates.shell(ShellUpdate::Checked { scope, work });
                }
                ShellJob::Settle {
                    panes,
                    fate,
                    closes_window,
                } => {
                    let settle = async {
                        let agent = try_get_agent().await?;
                        for pane in panes {
                            pane.settle(agent, fate).await;
                        }
                        if !closes_window {
                            list_shells(agent, &updates, false).await;
                        }
                        anyhow::Ok(())
                    };
                    match tokio::time::timeout(SETTLE_TIMEOUT, settle).await {
                        Ok(Ok(())) => {}
                        Ok(Err(err)) => log::warn!("Failed to settle closed panes: {err:#}"),
                        Err(_) => log::warn!("boxxy-agent did not settle closed panes in time"),
                    }
                    if closes_window {
                        updates.shell(ShellUpdate::CloseWindow);
                    }
                }
                ShellJob::List { open } => match try_get_agent().await {
                    Ok(agent) => list_shells(agent, &updates, open).await,
                    Err(_) => updates.shell(ShellUpdate::Listed {
                        shells: Vec::new(),
                        open,
                    }),
                },
                ShellJob::Terminate(pid) => {
                    if let Ok(agent) = try_get_agent().await {
                        if let Err(err) = agent.terminate_detached_session(pid).await {
                            log::warn!("Failed to end background shell {pid}: {err:#}");
                        }
                        tokio::time::sleep(TERMINATE_DELAY).await;
                        list_shells(agent, &updates, false).await;
                    }
                }
                ShellJob::ReattachAll => {
                    if let Ok(agent) = try_get_agent().await
                        && let Ok(shells) = agent.list_detached_sessions_detailed().await
                    {
                        updates.shell(ShellUpdate::ReattachAll(shells));
                    }
                }
                ShellJob::Reattach(request) => reattach(request, updates).await,
            }
        });
    }
}

async fn list_shells(agent: &AgentManager, updates: &Updates, open: bool) {
    match agent.list_detached_sessions_detailed().await {
        Ok(shells) => updates.shell(ShellUpdate::Listed { shells, open }),
        Err(err) => log::warn!("Failed to list background shells: {err:#}"),
    }
}

/// What closing `scope` comes to by now: the last pane of a tab takes the tab with it, and the
/// last tab the window.
fn scope_now(win: &AppWindowState, scope: &CloseScope) -> CloseScope {
    match scope {
        CloseScope::Pane { pane_id, .. } => {
            let mut tabs = win.tabs.iter();
            let Some(tab) = tabs.find(|t| t.terminal.panes.contains_key(pane_id)) else {
                return scope.clone();
            };
            let tab_id = tab.meta.id.clone();
            if tab.terminal.has_splits() {
                let pane_id = pane_id.clone();
                CloseScope::Pane { tab_id, pane_id }
            } else {
                scope_now(win, &CloseScope::Tab { tab_id })
            }
        }
        CloseScope::Tab { tab_id } if win.tabs.len() == 1 && win.tabs[0].meta.id == *tab_id => {
            CloseScope::Window
        }
        _ => scope.clone(),
    }
}

fn close_targets(panes: &[&PaneState]) -> CloseTargets {
    let claims = CLAIMS_CACHE.load();
    let catalog = CHARACTER_CACHE.load();
    let mut agents = Vec::new();
    for pane in panes.iter().filter(|p| p.is_claw_active) {
        let claim = claims.iter().find(|c| c.holder_id == pane.id);
        let incognito = pane.aux.as_ref().is_some_and(|a| a.claw_overlay.incognito)
            || claim.is_some_and(|c| is_incognito_character(&c.character_id));
        if incognito {
            continue;
        }
        let character = claim.and_then(|claim| {
            let found = catalog.iter().find(|c| c.config.id == claim.character_id);
            found.map(boxxy_claw_ui::resolve_character_display_name)
        });
        let name = character.unwrap_or_else(|| "AI Agent".to_string());
        agents.push((pane.id.clone(), name));
    }
    CloseTargets {
        pids: panes.iter().filter_map(|p| p.pid).collect(),
        pane_ids: panes.iter().map(|p| p.id.clone()).collect(),
        agents,
    }
}

async fn find_work(targets: CloseTargets) -> CloseWork {
    if targets.pids.is_empty() && targets.agents.is_empty() {
        return CloseWork::default();
    }
    let Ok(Ok(agent)) = tokio::time::timeout(SETTLE_TIMEOUT, try_get_agent()).await else {
        return CloseWork::default();
    };
    if !agent.is_daemon_alive().await {
        return CloseWork::default();
    }
    let checks = targets.pids.iter().map(|&pid| async move {
        match tokio::time::timeout(PROCESS_TIMEOUT, agent.get_running_processes(pid)).await {
            Ok(Ok(processes)) => processes,
            _ => {
                log::warn!("Could not find out what runs in pid {pid}");
                Vec::new()
            }
        }
    });
    let mut processes = Vec::new();
    for check in checks {
        processes.extend(check.await);
    }
    let tasks = agent.get_pending_tasks().await.unwrap_or_default();
    CloseWork {
        daemon_alive: true,
        items: close_items(processes, tasks, targets),
    }
}

/// Lists programs, then scheduled tasks, then the conversations without a task.
pub(crate) fn close_items(
    processes: Vec<(u32, String)>,
    mut tasks: Vec<PendingTaskInfo>,
    targets: CloseTargets,
) -> Vec<CloseItem> {
    tasks.retain(|t| !t.is_detached && targets.pane_ids.contains(&t.pane_id));
    let mut items: Vec<_> = processes
        .into_iter()
        .map(|(pid, name)| CloseItem {
            title: name,
            detail: format!("Process {pid}"),
        })
        .collect();
    items.extend(tasks.iter().map(|task| {
        let kind = match task.task_type {
            TaskType::Notification => "Reminder",
            TaskType::Command => "Scheduled Command",
            TaskType::Query => "Scheduled Query",
        };
        let agent = Some(task.character_name.as_str()).filter(|n| !n.is_empty());
        CloseItem {
            title: task.payload.clone(),
            detail: format!("{kind} by {}", agent.unwrap_or("AI Agent")),
        }
    }));
    let idle_agents = targets
        .agents
        .into_iter()
        .filter(|(pane_id, _)| !tasks.iter().any(|t| t.pane_id == *pane_id));
    items.extend(idle_agents.map(|(_, name)| CloseItem {
        title: name,
        detail: "Active AI Agent Session".to_string(),
    }));
    items
}

type TabShells = Vec<(Direction, DetachedSessionInfo)>;

/// Sorts shells into the tabs they came from, each in the order its panes were opened.
pub(crate) fn group_by_tab(shells: Vec<DetachedSessionInfo>) -> Vec<TabShells> {
    let mut tabs: Vec<(String, Vec<(usize, Direction, DetachedSessionInfo)>)> = Vec::new();
    for shell in shells {
        let (tab, position, direction) = parse_layout_tag(&shell.pane_id);
        let tab = tab.to_string();
        let entry = (position, direction, shell);
        match tabs.iter_mut().find(|(key, _)| *key == tab) {
            Some((_, panes)) => panes.push(entry),
            None => tabs.push((tab, vec![entry])),
        }
    }
    tabs.into_iter()
        .map(|(_, mut panes)| {
            panes.sort_by_key(|(position, ..)| *position);
            panes.into_iter().map(|(_, dir, s)| (dir, s)).collect()
        })
        .collect()
}

/// Attaches a detached shell to its pane, then serves its session until the pane lets go of it.
async fn reattach(request: Reattach, updates: Updates) {
    let Reattach {
        tab_id,
        pane_id,
        layout_tag,
        attempt,
        pid,
        cwd,
    } = request;
    let (event_tx, events) = async_channel::unbounded();
    let (outbox, outgoing) = async_channel::unbounded();
    let shell = async {
        let agent = try_get_agent().await?;
        let waker = Some(pty_waker(&updates, &pane_id));
        let spawned =
            reattach_detached_pty(agent, pid, pane_id.clone(), layout_tag, event_tx, waker).await?;
        anyhow::Ok((agent, spawned))
    };
    let (agent, spawned) = match shell.await {
        Ok(shell) => shell,
        Err(err) => {
            log::warn!("Failed to reattach pid {pid}: {err:#}; starting a new shell");
            updates.claw(ClawUpdate::Reattached {
                pane_id: pane_id.clone(),
                attempt,
                session_id: None,
                outbox,
            });
            updates.claw(ClawUpdate::StartShell {
                tab_id,
                pane_id,
                cwd: (!cwd.is_empty()).then_some(cwd),
            });
            return;
        }
    };
    let session_id = spawned.reattached_claw_session.clone();
    updates.send(LiveEvent::PtySpawned {
        pane_id: pane_id.clone(),
        spawned,
    });
    updates.claw(ClawUpdate::Reattached {
        pane_id: pane_id.clone(),
        attempt,
        session_id: session_id.clone(),
        outbox,
    });
    if let Some(session_id) = session_id {
        tokio::spawn(updates.clone().forward(pane_id.clone(), attempt, events));
        if let Err(err) = run_outbox(agent, session_id, outgoing).await {
            updates.claw(ClawUpdate::LinkLost {
                pane_id,
                attempt,
                message: err.to_string(),
            });
        }
    }
}
