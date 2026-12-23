//! Async PTY spawning (`F_DUPFD_CLOEXEC`) and detached-shell reattachment via `AgentManager`.

#![forbid(unsafe_code)]

use std::os::fd::OwnedFd;

use anyhow::{Context, Result};
use boxxy_agent::ipc::pty::SpawnOptions;
use boxxy_claw_protocol::ClawMessage;
use boxxy_settings::Settings;
use boxxy_vte::engine::event::Event as VteEvent;
use boxxy_vte::terminal::{RuneWaker, TerminalBackend};

use crate::agent_manager::{AgentManager, SubscriptionGuard};

/// Result of spawning or reattaching a PTY through `boxxy-agent`.
pub struct SpawnedPty {
    pub pid: u32,
    pub backend: TerminalBackend,
    pub vte_rx: async_channel::Receiver<VteEvent>,
    pub exit_rx: async_channel::Receiver<i32>,
    pub fg_rx: async_channel::Receiver<String>,
    pub subscriptions: Vec<SubscriptionGuard>,
    pub reattached_claw_session: Option<String>,
    /// Folder of a reattached shell, which may have changed while it was detached.
    pub cwd: Option<String>,
    /// The program that a reattached shell is running, if any.
    pub foreground: Option<String>,
}

/// Duplicates a PTY master FD safely with `F_DUPFD_CLOEXEC` (via `std::os::fd::OwnedFd::try_clone`)
/// so the UI's `TerminalBackend` and `AgentManager::spawn_process` each own an independent handle.
pub fn clone_pty_master_fd(master_fd: &OwnedFd) -> Result<OwnedFd> {
    master_fd
        .try_clone()
        .context("Failed to duplicate PTY master FD with F_DUPFD_CLOEXEC")
}

/// What a new pane runs: `command`, else the user's custom command, else `shell`.
#[must_use]
pub fn pane_argv(command: Option<Vec<String>>, settings: &Settings, shell: String) -> Vec<String> {
    if let Some(argv) = command.filter(|argv| !argv.is_empty()) {
        // One argument with spaces, like `-e "cargo test && echo done"`, is a line for the shell.
        let is_line = argv.len() == 1
            && argv[0].contains(char::is_whitespace)
            && !std::path::Path::new(&argv[0]).is_file();
        return if is_line {
            vec![shell, "-c".to_string(), argv[0].clone()]
        } else {
            argv
        };
    }
    let custom = settings.custom_command.trim();
    if settings.use_custom_command && !custom.is_empty() {
        return shlex::split(custom)
            .filter(|argv| !argv.is_empty())
            .unwrap_or_else(|| vec!["/bin/sh".to_string(), "-c".to_string(), custom.to_string()]);
    }
    if settings.login_shell {
        vec![shell, "-l".to_string()]
    } else {
        vec![shell]
    }
}

/// Spawns a fresh host PTY via `AgentManager` at default `80×24` dimensions and attaches a lock-free [`TerminalBackend`].
pub async fn spawn_new_pty(
    agent: &AgentManager,
    pane_id: String,
    layout_tag: String,
    working_dir: Option<String>,
    command_override: Option<Vec<String>>,
    settings: &Settings,
    waker: Option<RuneWaker>,
) -> Result<SpawnedPty> {
    spawn_new_pty_with_size(
        agent,
        pane_id,
        layout_tag,
        working_dir,
        command_override,
        settings,
        waker,
        80,
        24,
    )
    .await
}

/// Spawns a fresh host PTY via `AgentManager` with explicit initial `(cols, rows)` dimensions
/// and attaches a lock-free [`TerminalBackend`].
#[allow(clippy::too_many_arguments)]
pub async fn spawn_new_pty_with_size(
    agent: &AgentManager,
    pane_id: String,
    layout_tag: String,
    working_dir: Option<String>,
    command_override: Option<Vec<String>>,
    settings: &Settings,
    waker: Option<RuneWaker>,
    cols: u16,
    rows: u16,
) -> Result<SpawnedPty> {
    let master_fd = agent.create_pty().await?;
    let std_fd: OwnedFd = OwnedFd::from(master_fd);
    let backend_fd = clone_pty_master_fd(&std_fd)?;

    let shell = match agent.get_preferred_shell().await {
        Ok(s) if !s.is_empty() => s,
        _ => crate::get_host_shell(),
    };

    let argv = pane_argv(command_override, settings, shell);
    let program = argv[0].clone();

    let options = SpawnOptions {
        cwd: working_dir.unwrap_or_default(),
        argv,
        env: Vec::new(),
        cols: cols.max(2),
        rows: rows.max(1),
        pane_id,
    };

    let pid = agent
        .spawn_process(zbus::OwnedFd::from(std_fd), options)
        .await
        .with_context(|| format!("Failed to spawn host process '{program}'"))?;

    let (vte_tx, vte_rx) = async_channel::unbounded();
    let backend = TerminalBackend::from_fd_with_waker(vte_tx, backend_fd, waker);
    let (exit_rx, exit_guard) = agent.subscribe_process_exit(pid).await;
    let (fg_rx, fg_guard) = agent.subscribe_foreground_process(pid);
    // The pane id given above stays the session's owner; a layout tag only groups its tab.
    let _ = agent.set_pane_id(pid, layout_tag).await;
    let _ = agent.set_foreground_tracking(pid, true).await;

    Ok(SpawnedPty {
        pid,
        backend,
        vte_rx,
        exit_rx,
        fg_rx,
        subscriptions: vec![exit_guard, fg_guard],
        reattached_claw_session: None,
        cwd: None,
        foreground: None,
    })
}

/// Reattaches a detached background PTY session by `pid`, replaying its ring buffer
/// before live bytes arrive and rebinding any associated Claw session.
pub async fn reattach_detached_pty(
    agent: &AgentManager,
    pid: u32,
    pane_id: String,
    layout_tag: String,
    claw_event_tx: async_channel::Sender<boxxy_claw_protocol::ClawEngineEvent>,
    waker: Option<RuneWaker>,
) -> Result<SpawnedPty> {
    let (replay_bytes, master_fd) = agent.reattach(pid).await?;
    let _ = agent.set_pane_id(pid, layout_tag).await;

    let mut subscriptions = Vec::new();
    let reattached_claw_session = match agent
        .reattach_holder_by_pid_with_sender(pid, pane_id.clone(), claw_event_tx)
        .await
    {
        Ok(Some((sid, sub_guard))) => {
            subscriptions.push(sub_guard);
            Some(sid)
        }
        _ => None,
    };

    let cwd = agent.get_cwd(pid).await.ok().filter(|c| !c.is_empty());
    let _ = agent
        .update_workspace_pane(
            pane_id,
            cwd.clone().unwrap_or_default(),
            String::new(),
            String::new(),
            String::new(),
        )
        .await;

    let (vte_tx, vte_rx) = async_channel::unbounded();
    let backend = TerminalBackend::from_fd_with_replay_and_waker(
        vte_tx,
        OwnedFd::from(master_fd),
        replay_bytes,
        waker,
    );
    let (exit_rx, exit_guard) = agent.subscribe_process_exit(pid).await;
    let (fg_rx, fg_guard) = agent.subscribe_foreground_process(pid);
    subscriptions.push(exit_guard);
    subscriptions.push(fg_guard);
    // Tracking only reports changes, and may have stayed on while the shell was detached.
    let _ = agent.set_foreground_tracking(pid, true).await;
    let foreground = agent.get_foreground_process(pid).await.ok();
    let foreground = foreground.filter(|p| !p.trim().is_empty());

    Ok(SpawnedPty {
        pid,
        backend,
        vte_rx,
        exit_rx,
        fg_rx,
        subscriptions,
        reattached_claw_session,
        cwd,
        foreground,
    })
}

/// Forwards an `OSC 133;D` command completion into the active Claw session or
/// daemon workspace registry.
pub async fn bridge_osc133_command_finished(
    agent: &AgentManager,
    pane_id: String,
    exit_code: i32,
    snapshot: String,
    cwd: String,
    claw_tx: Option<&async_channel::Sender<ClawMessage>>,
) {
    if let Some(tx) = claw_tx {
        let _ = tx
            .send(ClawMessage::CommandFinished {
                exit_code,
                snapshot: snapshot.clone(),
                cwd: cwd.clone(),
            })
            .await;
    }
    let _ = agent
        .notify_pane_command_finished(pane_id, exit_code, snapshot, cwd)
        .await;
}
