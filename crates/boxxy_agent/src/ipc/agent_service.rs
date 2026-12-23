//! Server-side D-Bus implementation of `dev.boxxy.BoxxyTerminal.Agent`.

use crate::claw::notifier;
use crate::daemon::DaemonCore;
use crate::ipc::broadcasters::{
    build_pending_tasks_snapshot, emit_mcp_status_changed, emit_pending_tasks_changed,
};
use crate::ipc::session_manager::{ClawSessionManager, HostedSession, teardown_holder};
use anyhow::Result;
use boxxy_claw_protocol::{ClawEngineEvent, ClawMessage};
use std::sync::Arc;
use tokio::sync::{Mutex, watch};
use zbus::{
    Connection,
    object_server::{ResponseDispatchNotifier, SignalEmitter},
};

pub struct AgentInterface {
    pub core: Arc<DaemonCore>,
    pub client_count_tx: watch::Sender<usize>,
    pub(crate) session_manager: Arc<Mutex<ClawSessionManager>>,
}

/// Resolves the target executable and filtered `argv` for `RequestReload` (`execvp`)
/// directly from raw OS byte strings (avoiding lossy UTF-8 conversions on non-UTF8 paths).
///
/// Strips Linux's `" (deleted)"` `/proc/self/exe` suffix when the on-disk binary was
/// atomically swapped via `rename()`, removes `--background` and `--sync-settings`,
/// and guarantees a non-empty `argv` vector.
pub(crate) fn prepare_reload_exec_args<I>(
    current_exe: Option<std::path::PathBuf>,
    raw_args: I,
) -> std::result::Result<(std::ffi::CString, Vec<std::ffi::CString>), String>
where
    I: IntoIterator<Item = std::ffi::OsString>,
{
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;

    let exe_path = current_exe.ok_or_else(|| "current_exe() unavailable".to_string())?;
    let exe_bytes = exe_path.as_os_str().as_bytes();
    if exe_bytes.is_empty() {
        return Err("current_exe() returned an empty path".to_string());
    }

    let clean_bytes = match exe_bytes.strip_suffix(b" (deleted)") {
        Some(stripped) if !stripped.is_empty() && !exe_path.exists() => stripped,
        _ => exe_bytes,
    };
    let c_exe = CString::new(clean_bytes)
        .map_err(|_| "executable path contains interior NUL byte".to_string())?;

    let mut c_args: Vec<CString> = raw_args
        .into_iter()
        .filter(|arg| {
            let b = arg.as_bytes();
            b != b"--background" && b != b"--sync-settings"
        })
        .filter_map(|arg| CString::new(arg.as_bytes()).ok())
        .collect();

    if c_args.is_empty() {
        c_args.push(c_exe.clone());
    }

    Ok((c_exe, c_args))
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct DaemonStatusSnapshot {
    pub bus_name: String,
    pub version: String,
    pub is_stale_binary: bool,
    pub is_dev: bool,
    pub instance_slug: Option<String>,
    pub is_ephemeral: bool,
    pub config_dir: String,
    pub on_battery: bool,
    pub power_source: String,
    pub dream_cycle: String,
    pub is_ghost: bool,
    pub active_claw_panes: usize,
    pub detached_shells: usize,
    pub pending_tasks: usize,
    #[serde(default)]
    pub thinking_holders: std::collections::HashMap<String, String>,
}

fn is_self_exe_deleted() -> bool {
    std::fs::read_link("/proc/self/exe")
        .ok()
        .and_then(|p| p.to_str().map(|s| s.ends_with(" (deleted)")))
        .unwrap_or(false)
}

#[zbus::interface(name = "dev.boxxy.BoxxyTerminal.Agent")]
impl AgentInterface {
    async fn get_version(&self) -> String {
        if is_self_exe_deleted() {
            format!("{}-stale", crate::daemon::singleton::AGENT_VERSION)
        } else {
            crate::daemon::singleton::AGENT_VERSION.to_string()
        }
    }

    async fn get_config_dir(&self) -> String {
        boxxy_sys_utils::get_config_dir()
            .to_string_lossy()
            .into_owned()
    }

    async fn get_daemon_status(&self) -> String {
        let on_battery = self.core.power.is_on_battery();
        let dream_cycle = self.core.dream_status.get().await.label().to_string();
        let (active_claw_panes, thinking_holders) = {
            let mut manager = self.session_manager.lock().await;
            manager.prune_dead();
            let mut seen_panes = std::collections::HashSet::new();
            let mut thinking = std::collections::HashMap::new();
            for s in manager.sessions.values() {
                seen_panes.insert(s.pane_id.clone());
                if let Some(status) = s.live_turn_status.read().clone() {
                    thinking.insert(s.pane_id.clone(), status);
                }
            }
            (seen_panes.len(), thinking)
        };
        let detached_shells =
            crate::pty::query_detached_sessions_detailed(&self.core.state.pty_registry)
                .await
                .len();
        let pending_tasks = build_pending_tasks_snapshot(&self.core.state.pty_registry)
            .await
            .len();

        let snap = DaemonStatusSnapshot {
            bus_name: boxxy_sys_utils::agent_bus_name().to_string(),
            version: crate::daemon::singleton::AGENT_VERSION.to_string(),
            is_stale_binary: is_self_exe_deleted(),
            is_dev: boxxy_sys_utils::is_dev_instance(),
            instance_slug: boxxy_sys_utils::instance_id(),
            is_ephemeral: boxxy_sys_utils::is_ephemeral_mode(),
            config_dir: boxxy_sys_utils::get_config_dir()
                .to_string_lossy()
                .into_owned(),
            on_battery,
            power_source: if on_battery {
                "Battery".to_string()
            } else {
                "AC".to_string()
            },
            dream_cycle,
            is_ghost: self.core.ghost.is_ghost(),
            active_claw_panes,
            detached_shells,
            pending_tasks,
            thinking_holders,
        };
        serde_json::to_string(&snap).unwrap_or_default()
    }

    async fn update_credentials(
        &self,
        api_keys: std::collections::HashMap<String, String>,
        ollama_url: String,
    ) {
        {
            let keys_guard = self.core.state.api_keys.read().await;
            let url_guard = self.core.state.ollama_url.read().await;
            if *keys_guard == api_keys && *url_guard == ollama_url {
                return;
            }
        }

        log::info!("Updating credentials for {} providers", api_keys.len());

        let mut keys_guard = self.core.state.api_keys.write().await;
        *keys_guard = api_keys;
        let mut url_guard = self.core.state.ollama_url.write().await;
        *url_guard = ollama_url;
    }

    async fn notify_settings_invalidated(&self, #[zbus(connection)] conn: &zbus::Connection) {
        log::debug!("Settings invalidated signal received from UI. Reloading cache.");
        boxxy_settings::Settings::reload();
        self.core.registry.notify_settings_changed().await;
        self.core
            .notifications
            .clear_fault(boxxy_claw::engine::summarization::DREAM_CONFIG_FAULT_KEY);
        boxxy_claw::registry::skills::reload_if_initialized().await;
        let settings = boxxy_settings::Settings::load();
        if !settings.enable_telemetry {
            tokio::spawn(async {
                boxxy_telemetry::disable_and_purge().await;
            });
        }
        let persist = settings.pty_persistence;
        self.core
            .state
            .pty_registry
            .sync_default_persistence(persist)
            .await;

        let mcp_servers = settings.mcp_servers.clone();
        let conn_clone = conn.clone();
        let notifs_clone = self.core.notifications.clone();
        let ghost_clone = self.core.ghost.clone();
        tokio::spawn(async move {
            let statuses = boxxy_claw::sync_and_probe_mcp_servers(mcp_servers).await;
            crate::daemon::notifications::sync_mcp_fault_notifications(
                &notifs_clone,
                Some(&conn_clone),
                ghost_clone.is_ghost(),
            )
            .await;
            boxxy_claw_protocol::characters::update_mcp_status_cache(statuses.clone());
            emit_mcp_status_changed(&conn_clone, &statuses).await;
        });
    }

    #[zbus(signal)]
    async fn daemon_notification(
        emitter: &SignalEmitter<'_>,
        notification_json: String,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    async fn mcp_status_changed(
        emitter: &SignalEmitter<'_>,
        statuses_json: String,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    pub async fn claims_changed(
        emitter: &zbus::object_server::SignalEmitter<'_>,
        snapshot_json: String,
    ) -> zbus::Result<()>;

    async fn claim_startup_token(
        &self,
        #[zbus(header)] header: zbus::message::Header<'_>,
    ) -> String {
        let owner_bus_name = header
            .sender()
            .map(|s| s.as_str().to_string())
            .unwrap_or_default();
        let (was_empty, new_count) = crate::ipc::client_tracker::register_client_and_sync_count(
            owner_bus_name,
            &self.client_count_tx,
        );

        let telemetry_session_id = if was_empty {
            boxxy_telemetry::rotate_session_id()
        } else {
            boxxy_telemetry::session_id()
        };
        log::info!("Client connected. Total clients: {}", new_count);

        let snapshot = self.core.registry.snapshot().await;

        let token = boxxy_claw_protocol::characters::StartupToken {
            daemon_version: crate::daemon::singleton::AGENT_VERSION.to_string(),
            initial_revision: snapshot.revision,
            telemetry_session_id,
        };
        serde_json::to_string(&token).unwrap_or_default()
    }

    async fn get_registry_snapshot(&self) -> String {
        let snapshot = self.core.registry.snapshot().await;
        serde_json::to_string(&snapshot).unwrap_or_default()
    }

    async fn try_claim_character(
        &self,
        #[zbus(signal_emitter)] emitter: zbus::object_server::SignalEmitter<'_>,
        #[zbus(connection)] conn: &zbus::Connection,
        #[zbus(header)] header: zbus::message::Header<'_>,
        holder_id: String,
        holder_kind: u8,
        character_id: String,
    ) -> String {
        let kind = match boxxy_claw_protocol::characters::HolderKind::try_from(holder_kind) {
            Ok(k) => k,
            Err(_) => {
                return serde_json::to_string(&Result::<
                    boxxy_claw_protocol::characters::ClaimedSession,
                    boxxy_claw_protocol::characters::ClaimError,
                >::Err(
                    boxxy_claw_protocol::characters::ClaimError::UnknownCharacter { character_id },
                ))
                .unwrap_or_default();
            }
        };

        let owner_bus_name = header
            .sender()
            .map(|s| s.as_str().to_string())
            .unwrap_or_default();
        let result = self
            .do_claim(emitter, conn, holder_id, kind, character_id, owner_bus_name)
            .await;
        serde_json::to_string(&result).unwrap_or_default()
    }

    async fn release_holder(&self, #[zbus(connection)] conn: &zbus::Connection, holder_id: &str) {
        if let Some(existing) = self.core.registry.get_claim(holder_id).await
            && existing.holder_kind == boxxy_claw_protocol::characters::HolderKind::Companion
            && !boxxy_claw_protocol::characters::is_incognito_character(&existing.character_id)
        {
            let workspace = boxxy_claw::registry::workspace::global_workspace().await;
            if workspace.get_pane_pending_task_count(holder_id).await > 0 {
                if let Some(claim) = self.core.registry.detach_holder(holder_id).await {
                    log::info!(
                        "Detached companion holder {} with pending tasks (session_id={})",
                        holder_id,
                        claim.session_id
                    );
                }
                emit_pending_tasks_changed(conn, &self.core.state.pty_registry).await;
                return;
            }
        }
        if let Some(claim) =
            teardown_holder(&self.session_manager, &self.core.registry, holder_id).await
        {
            log::info!(
                "Released holder {} (kind {:?})",
                holder_id,
                claim.holder_kind
            );
        }
        emit_pending_tasks_changed(conn, &self.core.state.pty_registry).await;
    }

    async fn detach_holder(&self, #[zbus(connection)] conn: &zbus::Connection, holder_id: &str) {
        if self.core.registry.is_incognito_holder(holder_id).await {
            self.release_holder(conn, holder_id).await;
            return;
        }
        if let Some(claim) = self.core.registry.detach_holder(holder_id).await {
            log::info!(
                "Detached holder {} into background (session_id={})",
                holder_id,
                claim.session_id
            );
            emit_pending_tasks_changed(conn, &self.core.state.pty_registry).await;
        }
    }

    async fn reattach_holder(
        &self,
        #[zbus(connection)] conn: &zbus::Connection,
        #[zbus(header)] header: zbus::message::Header<'_>,
        old_holder_id: &str,
        new_holder_id: String,
    ) -> String {
        let owner_bus_name = header
            .sender()
            .map(|s| s.as_str().to_string())
            .unwrap_or_default();
        let res = self
            .do_reattach_holder(conn, old_holder_id, new_holder_id, owner_bus_name)
            .await;
        serde_json::to_string(&res).unwrap_or_default()
    }

    async fn reattach_holder_by_pid(
        &self,
        #[zbus(connection)] conn: &zbus::Connection,
        #[zbus(header)] header: zbus::message::Header<'_>,
        pid: u32,
        new_holder_id: String,
    ) -> String {
        let owner_bus_name = header
            .sender()
            .map(|s| s.as_str().to_string())
            .unwrap_or_default();
        let old_holder_opt = self.core.state.pty_registry.get_original_pane_id(pid).await;
        let res = if let Some(old_holder_id) = old_holder_opt {
            self.core
                .state
                .pty_registry
                .set_original_pane_id(pid, new_holder_id.clone())
                .await;
            self.do_reattach_holder(conn, &old_holder_id, new_holder_id, owner_bus_name)
                .await
        } else {
            None
        };
        serde_json::to_string(&res).unwrap_or_default()
    }

    async fn get_pending_tasks(&self) -> String {
        let tasks = build_pending_tasks_snapshot(&self.core.state.pty_registry).await;
        serde_json::to_string(&tasks).unwrap_or_else(|_| "[]".to_string())
    }

    async fn cancel_pending_task(
        &self,
        #[zbus(connection)] conn: &zbus::Connection,
        pane_id: &str,
        task_id: &str,
    ) {
        let Ok(parsed_id) = uuid::Uuid::parse_str(task_id) else {
            return;
        };
        let tx_opt = {
            let manager = self.session_manager.lock().await;
            manager
                .sessions
                .values()
                .find(|s| s.pane_id == pane_id)
                .map(|s| s.tx.clone())
        };
        if let Some(tx) = tx_opt {
            let _ = tx
                .send(ClawMessage::CancelTask { task_id: parsed_id })
                .await;
        } else {
            let workspace = boxxy_claw::registry::workspace::global_workspace().await;
            let raw = workspace.get_all_pending_tasks_with_pane().await;
            let remaining: Vec<boxxy_claw_protocol::ScheduledTask> = raw
                .into_iter()
                .filter(|(p, _, t)| p == pane_id && t.id != parsed_id)
                .map(|(_, _, t)| t)
                .collect();
            workspace
                .update_pane_tasks(pane_id.to_string(), remaining)
                .await;
            emit_pending_tasks_changed(conn, &self.core.state.pty_registry).await;
        }
    }

    async fn update_workspace_pane(
        &self,
        pane_id: String,
        cwd: String,
        last_command: String,
        snapshot: String,
        status: String,
    ) -> String {
        let workspace = boxxy_claw::registry::workspace::global_workspace().await;
        let cmd_opt = (!last_command.is_empty()).then_some(last_command);
        let snap_opt = (!snapshot.is_empty()).then_some(snapshot);
        let alias = workspace
            .update_pane_state(pane_id.clone(), None, None, cwd, cmd_opt, snap_opt)
            .await;
        if !status.is_empty() {
            let status_opt = (status != "Idle").then_some(status);
            workspace.set_pane_status(pane_id, status_opt).await;
        }
        alias
    }

    async fn unregister_workspace_pane(&self, pane_id: String) {
        let workspace = boxxy_claw::registry::workspace::global_workspace().await;
        workspace.unregister_pane(pane_id).await;
    }

    async fn notify_pane_command_finished(
        &self,
        pane_id: String,
        exit_code: i32,
        snapshot: String,
        cwd: String,
    ) {
        let workspace = boxxy_claw::registry::workspace::global_workspace().await;
        let last_cmd =
            boxxy_claw_protocol::extract_last_command_from_snapshot(&snapshot).to_string();
        let cmd_opt = (!last_cmd.is_empty()).then_some(last_cmd);
        let snap_opt = (!snapshot.is_empty()).then_some(snapshot.clone());
        workspace
            .update_pane_state(pane_id.clone(), None, None, cwd, cmd_opt, snap_opt)
            .await;

        let _ = workspace
            .complete_pending_command(&pane_id, exit_code, snapshot)
            .await;

        workspace
            .publish_event(boxxy_claw_protocol::ClawEvent::ProcessExited { pane_id, exit_code })
            .await;
    }

    async fn resolve_peer(&self, query_json: &str) -> String {
        let peer_opt = if let Ok(query) =
            serde_json::from_str::<boxxy_claw_protocol::characters::PeerQuery>(query_json)
        {
            self.core.registry.resolve_peer(&query).await
        } else {
            None
        };
        serde_json::to_string(&peer_opt).unwrap_or_default()
    }

    async fn request_reload(
        &self,
        #[zbus(connection)] conn: &zbus::Connection,
    ) -> ResponseDispatchNotifier<()> {
        log::info!(
            "Self-reload requested. Flushing sessions, telemetry, and executing new binary..."
        );
        self.session_manager.lock().await.shutdown_all();
        boxxy_telemetry::flush_journal().await;

        let reload_spec =
            prepare_reload_exec_args(std::env::current_exe().ok(), std::env::args_os());

        // Wait until zbus has dispatched the `RequestReload` reply (`zbus` 6.4+),
        // then synchronously release our bus name and flush the socket before `execvp`
        // so the replacement process never races its own stale name ownership.
        let conn_clone = conn.clone();
        ResponseDispatchNotifier::followed_by((), conn, async move {
            let _ = conn_clone
                .release_name(boxxy_sys_utils::agent_bus_name())
                .await;
            let _ = conn_clone.flush().await;
            match reload_spec {
                Ok((c_exe, c_args)) => {
                    // Any other thread would hang up the shells.
                    crate::pty::parent_thread::run(move || {
                        let Err(errno) = nix::unistd::execvp(&c_exe, &c_args);
                        log::error!(
                            "request_reload: execvp({c_exe:?}) failed: {errno}; closing bus connection"
                        );
                    })
                    .await;
                }
                Err(reason) => {
                    log::error!("request_reload: {reason}; closing bus connection");
                }
            }
            // `execvp` only returns on failure; close the connection so `DaemonCore::run`
            // wakes up and exits cleanly instead of lingering nameless on the session bus.
            let _ = conn_clone.close().await;
        })
    }

    async fn request_stop(
        &self,
        #[zbus(connection)] conn: &zbus::Connection,
    ) -> ResponseDispatchNotifier<()> {
        log::info!("Stop requested. Terminating sessions, flushing telemetry, and closing bus...");
        self.session_manager.lock().await.shutdown_all();
        self.core.state.pty_registry.terminate_all().await;
        boxxy_telemetry::flush_journal().await;

        // Dispatch the `Ok(())` reply to the caller *before* releasing the bus name
        // and closing the connection (`zbus` 6.4+ `ResponseDispatchNotifier::followed_by`),
        // waking `conn.closed().await` in `DaemonCore::run` for a clean exit without
        // severing the caller's D-Bus call with `NoReply`.
        let conn_clone = conn.clone();
        ResponseDispatchNotifier::followed_by((), conn, async move {
            let _ = conn_clone
                .release_name(boxxy_sys_utils::agent_bus_name())
                .await;
            let _ = conn_clone.flush().await;
            let _ = conn_clone.close().await;
        })
    }

    async fn post_claw_message(&self, session_id: &str, message_json: &str) {
        if let Ok(message) = serde_json::from_str::<ClawMessage>(message_json) {
            let pane_info = {
                let manager = self.session_manager.lock().await;
                manager.sessions.get(session_id).map(|s| {
                    if matches!(message, ClawMessage::ClawQuery { .. }) {
                        s.has_activity
                            .store(true, std::sync::atomic::Ordering::Relaxed);
                    }
                    (s.pane_id.clone(), s.tx.clone())
                })
            };

            if let Some((pane_id, tx)) = pane_info {
                if let ClawMessage::ClawQuery {
                    ref query,
                    from_companion: true,
                    ..
                } = message
                {
                    let trimmed = query.trim();
                    if !trimmed.is_empty() {
                        let store = boxxy_db::store::Store::new(self.core.db.pool());
                        let is_dup = store
                            .get_recent_msgbar_history(1)
                            .await
                            .ok()
                            .and_then(|rows| rows.into_iter().last())
                            .is_some_and(|last| last.text.trim() == trimmed);
                        if !is_dup && store.insert_msgbar_history(trimmed, "[]").await.is_ok() {
                            let _ = store.prune_msgbar_history(150, 100).await;
                        }
                    }
                }

                if let ClawMessage::ResumeSession {
                    session_id: ref resume_sid,
                    character_id: ref override_cid,
                } = message
                {
                    let store = boxxy_db::store::Store::new(self.core.db.pool());
                    if let Ok(Some(db_session)) = store.get_session(resume_sid).await {
                        let (target_cid, target_disp, target_agent) =
                            if let Some(cid) = override_cid.as_deref().filter(|s| !s.is_empty()) {
                                (cid, "", None)
                            } else {
                                (
                                    db_session.character_id.as_str(),
                                    db_session.character_display_name.as_str(),
                                    db_session.agent_name.as_deref(),
                                )
                            };
                        if let Some((_, display_name)) = self
                            .core
                            .registry
                            .resolve_and_update_holder_character(
                                &pane_id,
                                target_cid,
                                target_disp,
                                target_agent,
                                Some(resume_sid),
                            )
                            .await
                        {
                            let mut manager = self.session_manager.lock().await;
                            if let Some(hosted) = manager.sessions.get_mut(session_id) {
                                *hosted.agent_name.write() = display_name;
                                *hosted.active_session_id.write() = resume_sid.clone();
                                hosted
                                    .has_activity
                                    .store(true, std::sync::atomic::Ordering::Relaxed);
                                let aliased = hosted.clone();
                                manager.sessions.insert(resume_sid.clone(), aliased);
                            }
                        }
                    }
                }
                let _ = tx.send(message).await;
            }
        }
    }

    async fn list_claw_sessions(&self) -> Vec<(String, String, String)> {
        let mut manager = self.session_manager.lock().await;
        manager.prune_dead();
        let mut seen_panes = std::collections::HashSet::new();
        let mut out = Vec::new();
        for s in manager.sessions.values() {
            let effective_sid = s.active_session_id.read().clone();
            if seen_panes.insert(s.pane_id.clone()) {
                out.push((
                    effective_sid,
                    s.pane_id.clone(),
                    s.agent_name.read().clone(),
                ));
            }
        }
        out
    }

    async fn request_focus_pane(
        &self,
        #[zbus(signal_emitter)] emitter: zbus::object_server::SignalEmitter<'_>,
        #[zbus(connection)] conn: &zbus::Connection,
        pane_id: &str,
    ) {
        log::info!("Focus requested for pane {}", pane_id);
        // If `pane_id` belongs to a companion quick-chat session (active or detached with a timer),
        // continue that session inside a live Boxxy Terminal tab.
        if let Some(claim) = self.core.registry.get_claim(pane_id).await
            && claim.holder_kind == boxxy_claw_protocol::characters::HolderKind::Companion
        {
            self.request_continue_session(
                emitter,
                conn,
                &claim.holder_id,
                &claim.session_id,
                &claim.character_id,
                "",
            )
            .await;
            return;
        }

        // If `pane_id` belongs to a detached background session, restore it
        // instead of emitting `FocusPane` into a pane with no attached UI viewer.
        self.focus_terminal_pane_only(emitter, pane_id).await;
    }

    #[zbus(signal)]
    async fn claw_event(
        emitter: &SignalEmitter<'_>,
        session_id: String,
        event_json: String,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    pub async fn detached_sessions_changed(
        emitter: &SignalEmitter<'_>,
        sessions_json: String,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    pub async fn pending_tasks_changed(
        emitter: &SignalEmitter<'_>,
        tasks_json: String,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    pub async fn restore_detached_requested(
        emitter: &SignalEmitter<'_>,
        pid: u32,
        cwd: String,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    pub async fn spawn_character_requested(
        emitter: &SignalEmitter<'_>,
        character_id: String,
        cwd: String,
    ) -> zbus::Result<()>;

    #[zbus(signal)]
    pub async fn continue_session_requested(
        emitter: &SignalEmitter<'_>,
        holder_id: String,
        session_id: String,
        character_id: String,
        cwd: String,
    ) -> zbus::Result<()>;

    async fn request_spawn_character(
        &self,
        #[zbus(signal_emitter)] emitter: zbus::object_server::SignalEmitter<'_>,
        #[zbus(connection)] conn: &zbus::Connection,
        character: &str,
        cwd: &str,
    ) {
        let query = character.trim();
        if query.is_empty() {
            return;
        }

        let snapshot = self.core.registry.snapshot().await;
        let Some(info) = boxxy_claw_protocol::characters::find_character_exact(
            &snapshot.catalog,
            query,
            &[query],
        ) else {
            log::warn!("RequestSpawnCharacter: unknown character '{query}'");
            return;
        };

        if let boxxy_claw_protocol::characters::CharacterStatus::Active { ref pane_id } =
            info.status
        {
            log::info!(
                "RequestSpawnCharacter: '{}' is already active in pane {}; focusing instead",
                info.config.name,
                pane_id
            );
            self.focus_terminal_pane_only(emitter, pane_id).await;
            return;
        }

        // If the character currently has an active or parked companion conversation,
        // continue that exact session in Boxxy Terminal instead of spawning a blank tab.
        if let Some(comp_holder_id) = self
            .core
            .registry
            .find_companion_holder_for_character(&info.config.id)
            .await
            && self
                .session_manager
                .lock()
                .await
                .pane_has_activity(&comp_holder_id)
            && let Some(claim) = self.core.registry.get_claim(&comp_holder_id).await
        {
            self.request_continue_session(
                emitter,
                conn,
                &claim.holder_id,
                &claim.session_id,
                &info.config.id,
                cwd,
            )
            .await;
            return;
        }

        self.enqueue_or_emit_character_spawn(emitter, info.config.id.clone(), cwd)
            .await;
    }

    async fn take_pending_character_spawns(&self) -> Vec<(String, String)> {
        let mut pending = self.core.state.pending_character_spawns.write().await;
        std::mem::take(&mut *pending)
    }

    async fn get_prompt_history(&self, limit: u32) -> String {
        let cap = i64::from(limit.clamp(1, 100));
        let store = boxxy_db::store::Store::new(self.core.db.pool());
        let Ok(rows) = store.get_recent_msgbar_history(cap).await else {
            return "[]".to_string();
        };
        let mut prompts: Vec<String> = Vec::with_capacity(rows.len());
        for row in rows {
            let text = row.text.trim();
            if text.is_empty() {
                continue;
            }
            if prompts.last().is_some_and(|prev| prev == text) {
                continue;
            }
            prompts.push(text.to_string());
        }
        serde_json::to_string(&prompts).unwrap_or_else(|_| "[]".to_string())
    }

    async fn open_companion_session(
        &self,
        #[zbus(signal_emitter)] emitter: zbus::object_server::SignalEmitter<'_>,
        #[zbus(connection)] conn: &zbus::Connection,
        #[zbus(header)] header: zbus::message::Header<'_>,
        character_id: &str,
        force_new: bool,
    ) -> String {
        let owner_bus_name = header
            .sender()
            .map(|s| s.as_str().to_string())
            .unwrap_or_default();
        let res = self
            .do_open_companion_session(emitter, conn, character_id, force_new, owner_bus_name)
            .await;
        serde_json::to_string(&res).unwrap_or_default()
    }

    async fn park_companion_holder(
        &self,
        #[zbus(connection)] conn: &zbus::Connection,
        holder_id: &str,
    ) {
        let trimmed = holder_id.trim();
        if trimmed.is_empty() {
            return;
        }
        let Some(claim) = self.core.registry.get_claim(trimmed).await else {
            return;
        };
        if claim.holder_kind != boxxy_claw_protocol::characters::HolderKind::Companion {
            // Never disturb a live terminal pane (`HolderKind::Pane`) that the companion was
            // merely synced to.
            return;
        }

        let workspace = boxxy_claw::registry::workspace::global_workspace().await;
        let has_tasks = workspace.get_pane_pending_task_count(trimmed).await > 0;
        let has_activity = self.session_manager.lock().await.pane_has_activity(trimmed);

        if has_activity || has_tasks {
            let _ = self.core.registry.detach_holder(trimmed).await;
            emit_pending_tasks_changed(conn, &self.core.state.pty_registry).await;
        } else {
            let _ = teardown_holder(&self.session_manager, &self.core.registry, trimmed).await;
            emit_pending_tasks_changed(conn, &self.core.state.pty_registry).await;
        }
    }

    async fn close_companion_session(
        &self,
        #[zbus(connection)] conn: &zbus::Connection,
        target: &str,
    ) -> bool {
        let query = target.trim();
        if query.is_empty() {
            return false;
        }

        if let Some(claim) = self.core.registry.get_claim(query).await {
            if claim.holder_kind != boxxy_claw_protocol::characters::HolderKind::Companion {
                return false;
            }
            let closed =
                teardown_holder(&self.session_manager, &self.core.registry, &claim.holder_id)
                    .await
                    .is_some();
            emit_pending_tasks_changed(conn, &self.core.state.pty_registry).await;
            return closed;
        }

        let snapshot = self.core.registry.snapshot().await;
        let resolved_char_id = boxxy_claw_protocol::characters::find_character_exact(
            &snapshot.catalog,
            query,
            &[query],
        )
        .map_or_else(|| query.to_string(), |info| info.config.id.clone());

        let Some(comp_holder_id) = self
            .core
            .registry
            .find_companion_holder_for_character(&resolved_char_id)
            .await
        else {
            return false;
        };

        let closed = teardown_holder(&self.session_manager, &self.core.registry, &comp_holder_id)
            .await
            .is_some();
        emit_pending_tasks_changed(conn, &self.core.state.pty_registry).await;
        closed
    }

    async fn request_continue_session(
        &self,
        #[zbus(signal_emitter)] emitter: zbus::object_server::SignalEmitter<'_>,
        #[zbus(connection)] conn: &zbus::Connection,
        holder_id: &str,
        session_id: &str,
        character_id: &str,
        cwd: &str,
    ) {
        let holder_trimmed = holder_id.trim();
        let session_trimmed = session_id.trim();
        let char_query = character_id.trim();
        if session_trimmed.is_empty() && char_query.is_empty() {
            return;
        }

        let snapshot = self.core.registry.snapshot().await;
        let resolved_char = if !char_query.is_empty() {
            boxxy_claw_protocol::characters::find_character_exact(
                &snapshot.catalog,
                char_query,
                &[char_query],
            )
        } else {
            None
        };

        if let Some(info) = resolved_char
            && let boxxy_claw_protocol::characters::CharacterStatus::Active { ref pane_id } =
                info.status
        {
            log::info!(
                "RequestContinueSession: '{}' is already active in terminal pane {}; focusing instead",
                info.config.name,
                pane_id
            );
            self.focus_terminal_pane_only(emitter, pane_id).await;
            return;
        }

        let resolved_char_id = resolved_char
            .map(|i| i.config.id.clone())
            .unwrap_or_else(|| char_query.to_string());

        // Detach the companion holder (if still live) so the incoming terminal pane can
        // adopt the running `ClawSession` actor via `reattach_holder` without killing
        // an in-flight turn or hitting `ClaimError::AlreadyTaken`.
        if !holder_trimmed.is_empty() {
            let _ = self.core.registry.detach_holder(holder_trimmed).await;
            emit_pending_tasks_changed(conn, &self.core.state.pty_registry).await;
        }

        if session_trimmed.is_empty() {
            if !resolved_char_id.is_empty() {
                self.enqueue_or_emit_character_spawn(emitter, resolved_char_id, cwd)
                    .await;
            }
            return;
        }

        let entry = (
            holder_trimmed.to_string(),
            session_trimmed.to_string(),
            resolved_char_id,
            cwd.trim().to_string(),
        );

        if self.core.ghost.is_ghost() {
            let mut pending = self.core.state.pending_session_continuations.write().await;
            if let Some(existing) = pending.iter_mut().find(|(_, sid, _, _)| sid == &entry.1) {
                *existing = entry;
            } else {
                pending.push(entry);
            }
        } else {
            let _ = Self::continue_session_requested(&emitter, entry.0, entry.1, entry.2, entry.3)
                .await;
        }
    }

    async fn take_pending_session_continuations(&self) -> Vec<(String, String, String, String)> {
        let mut pending = self.core.state.pending_session_continuations.write().await;
        std::mem::take(&mut *pending)
    }

    async fn get_detached_sessions(&self) -> String {
        let list =
            crate::pty::query_detached_sessions_detailed(&self.core.state.pty_registry).await;
        serde_json::to_string(&list).unwrap_or_else(|_| "[]".to_string())
    }

    async fn request_restore_detached(
        &self,
        #[zbus(signal_emitter)] emitter: zbus::object_server::SignalEmitter<'_>,
        pid: u32,
    ) {
        let list =
            crate::pty::query_detached_sessions_detailed(&self.core.state.pty_registry).await;
        if list.is_empty() {
            return;
        }

        if self.core.ghost.is_ghost() {
            let mut pending = self.core.state.pending_restores.write().await;
            if pid == 0 {
                // 0 sentinel signals "restore all grouped by split layout"
                if !pending.contains(&0) {
                    pending.push(0);
                }
            } else {
                for t in list.into_iter().filter(|s| s.pid == pid) {
                    if !pending.contains(&t.pid) {
                        pending.push(t.pid);
                    }
                }
            }
        } else if pid == 0 {
            let _ = Self::restore_detached_requested(&emitter, 0, String::new()).await;
        } else {
            for t in list.into_iter().filter(|s| s.pid == pid) {
                let _ = Self::restore_detached_requested(&emitter, t.pid, t.cwd).await;
            }
        }
    }

    async fn take_pending_restores(&self) -> Vec<(u32, String)> {
        let queued: Vec<u32> = {
            let mut pending = self.core.state.pending_restores.write().await;
            std::mem::take(&mut *pending)
        };
        if queued.is_empty() {
            return Vec::new();
        }
        if queued.contains(&0) {
            return vec![(0, String::new())];
        }
        let list =
            crate::pty::query_detached_sessions_detailed(&self.core.state.pty_registry).await;
        list.into_iter()
            .filter(|s| queued.contains(&s.pid))
            .map(|s| (s.pid, s.cwd))
            .collect()
    }

    async fn take_pending_notifications(&self) -> Vec<String> {
        self.core
            .notifications
            .take_pending()
            .into_iter()
            .filter_map(|n| serde_json::to_string(&n).ok())
            .collect()
    }

    async fn terminate_detached_session(
        &self,
        #[zbus(connection)] conn: &zbus::Connection,
        pid: u32,
    ) {
        let list =
            crate::pty::query_detached_sessions_detailed(&self.core.state.pty_registry).await;
        let targets: Vec<u32> = if pid == 0 {
            list.into_iter().map(|s| s.pid).collect()
        } else {
            list.into_iter()
                .filter(|s| s.pid == pid)
                .map(|s| s.pid)
                .collect()
        };

        for target_pid in targets {
            if let Some(orig_pane_id) = self
                .core
                .state
                .pty_registry
                .get_original_pane_id(target_pid)
                .await
            {
                let _ = teardown_holder(&self.session_manager, &self.core.registry, &orig_pane_id)
                    .await;
            }
            self.core
                .state
                .pty_registry
                .set_persistence(target_pid, false)
                .await;
            crate::pty::registry::terminate_shell(target_pid);
        }
        emit_pending_tasks_changed(conn, &self.core.state.pty_registry).await;
    }
}

/// Converts select `ClawEngineEvent`s into host desktop notifications over
/// `org.freedesktop.Notifications` so reminders and long tasks always appear
/// reliably on all Linux desktops (COSMIC, KDE, Sway, GNOME) whether Boxxy
/// Terminal is open, unfocused, or running in Ghost Mode.
async fn maybe_send_desktop_notification(
    conn: &Connection,
    agent_name: &str,
    event: &ClawEngineEvent,
) {
    let raw_first = agent_name.split_whitespace().next().unwrap_or(agent_name);
    let first_name = crate::pty::prettify_character_name(raw_first);
    match event {
        ClawEngineEvent::TaskCompleted {
            character_id,
            message,
            ..
        } => {
            let title = format!("{first_name} sends a reminder");
            let body = message
                .clone()
                .unwrap_or_else(|| format!("{first_name} has finished a timer."));
            notifier::send(conn, &title, &body, Some(character_id)).await;
        }
        ClawEngineEvent::LongTaskCompleted {
            character_id,
            message,
            ..
        } => {
            let title = format!("{first_name} completed a task");
            notifier::send(conn, &title, message, Some(character_id)).await;
        }
        _ => {}
    }
}

impl AgentInterface {
    async fn enqueue_or_emit_character_spawn(
        &self,
        emitter: zbus::object_server::SignalEmitter<'_>,
        target_id: String,
        cwd: &str,
    ) {
        let cwd_owned = cwd.trim().to_string();
        if self.core.ghost.is_ghost() {
            let mut pending = self.core.state.pending_character_spawns.write().await;
            if let Some(existing) = pending.iter_mut().find(|(cid, _)| cid == &target_id) {
                existing.1 = cwd_owned;
            } else {
                pending.push((target_id, cwd_owned));
            }
        } else {
            let _ = Self::spawn_character_requested(&emitter, target_id, cwd_owned).await;
        }
    }

    async fn focus_terminal_pane_only(
        &self,
        emitter: zbus::object_server::SignalEmitter<'_>,
        pane_id: &str,
    ) {
        if let Some((pid, true)) = self
            .core
            .state
            .pty_registry
            .find_pid_by_pane_id(pane_id)
            .await
        {
            log::info!(
                "Pane {} is detached in background (pid={}); restoring detached session",
                pane_id,
                pid
            );
            self.request_restore_detached(emitter, pid).await;
            return;
        }

        let manager = self.session_manager.lock().await;
        for session in manager.sessions.values() {
            if session.pane_id == pane_id {
                let effective_sid = session.active_session_id.read().clone();
                let event = ClawEngineEvent::FocusPane;
                if let Ok(event_json) = serde_json::to_string(&event) {
                    let _ = Self::claw_event(&emitter, effective_sid, event_json).await;
                }
                break;
            }
        }
    }

    async fn do_claim(
        &self,
        emitter: zbus::object_server::SignalEmitter<'_>,
        conn: &zbus::Connection,
        holder_id: String,
        holder_kind: boxxy_claw_protocol::characters::HolderKind,
        character_id: String,
        owner_bus_name: String,
    ) -> Result<
        boxxy_claw_protocol::characters::ClaimedSession,
        boxxy_claw_protocol::characters::ClaimError,
    > {
        // Terminal panes (`HolderKind::Pane`) seamlessly adopt an active `HolderKind::Companion`
        // conversation on the same character when turns exist (or tear down an unused 0-turn
        // companion claim) so opening Boxxy Terminal continues the exact conversation without
        // failing with `AlreadyTaken`.
        if holder_kind == boxxy_claw_protocol::characters::HolderKind::Pane
            && !boxxy_claw_protocol::characters::is_incognito_character(&character_id)
            && let Some(comp_holder_id) = self
                .core
                .registry
                .find_companion_holder_for_character(&character_id)
                .await
            && comp_holder_id != holder_id
        {
            let has_activity = self
                .session_manager
                .lock()
                .await
                .pane_has_activity(&comp_holder_id);
            if has_activity
                && let Some(adopted) = self
                    .do_reattach_holder(
                        conn,
                        &comp_holder_id,
                        holder_id.clone(),
                        owner_bus_name.clone(),
                    )
                    .await
            {
                log::info!(
                    "Terminal pane {} adopted active companion session {} from {}",
                    holder_id,
                    adopted.session_id,
                    comp_holder_id
                );
                return Ok(adopted);
            }

            log::info!(
                "Terminal pane {} preempting idle companion holder {} for character {}",
                holder_id,
                comp_holder_id,
                character_id
            );
            let _ =
                teardown_holder(&self.session_manager, &self.core.registry, &comp_holder_id).await;
            emit_pending_tasks_changed(conn, &self.core.state.pty_registry).await;
        }

        let claim_res = self
            .core
            .registry
            .try_claim(
                holder_id.clone(),
                holder_kind,
                character_id.clone(),
                owner_bus_name.clone(),
            )
            .await;

        match claim_res {
            Ok(claimed_session) => {
                let session_id = claimed_session.session_id.clone();
                let is_incognito =
                    boxxy_claw_protocol::characters::is_incognito_character(&character_id);
                let character_display_name = if is_incognito {
                    boxxy_claw_protocol::characters::INCOGNITO_DISPLAY_NAME.to_string()
                } else {
                    self.core
                        .registry
                        .character_display_name(&character_id)
                        .await
                        .unwrap_or_else(|| "Unknown".to_string())
                };

                let (session, tx, rx_ui) = boxxy_claw::engine::ClawSession::new(holder_id.clone());
                let session = session.with_identity(
                    character_id.clone(),
                    character_display_name.clone(),
                    session_id.clone(),
                );

                // Register with workspace before emitting signal; for ephemeral incognito
                // sessions, purge any previous normal-character bindings on `holder_id`
                // so swarm tools never message a superseded session.
                if holder_kind == boxxy_claw_protocol::characters::HolderKind::Pane {
                    let workspace = boxxy_claw::registry::workspace::global_workspace().await;
                    if is_incognito {
                        workspace.release_all_locks(&holder_id).await;
                        workspace.unregister_pane(holder_id.clone()).await;
                        workspace
                            .update_pane_tasks(holder_id.clone(), Vec::new())
                            .await;
                    } else {
                        workspace
                            .register_pane_tx(holder_id.clone(), tx.clone())
                            .await;
                    }
                }

                {
                    // Initialize session with core state
                    let mut state_lock = session.state.lock().await;
                    state_lock.is_companion =
                        holder_kind == boxxy_claw_protocol::characters::HolderKind::Companion;
                    state_lock.tracked_pids = self.core.state.tracked_pids.clone();
                    state_lock.api_keys = self.core.state.api_keys.clone();
                    state_lock.ollama_url = self.core.state.ollama_url.clone();
                    state_lock.tx_self = tx.clone();
                }

                let active_session_id = Arc::new(parking_lot::RwLock::new(session_id.clone()));
                let shared_agent_name = Arc::new(parking_lot::RwLock::new(character_display_name));
                let live_turn_status = Arc::new(parking_lot::RwLock::new(None));
                let has_activity = Arc::new(std::sync::atomic::AtomicBool::new(false));
                let env = {
                    let mut manager = self.session_manager.lock().await;
                    // Shut down any superseded ClawSession actor previously bound to `holder_id`
                    // (e.g. character switch or `/incognito` transition) so its history flushes
                    // and its forwarder task exits cleanly instead of leaking.
                    manager.shutdown_pane(&holder_id);
                    manager.sessions.insert(
                        session_id.clone(),
                        HostedSession {
                            pane_id: holder_id.clone(),
                            agent_name: shared_agent_name.clone(),
                            active_session_id: active_session_id.clone(),
                            live_turn_status: live_turn_status.clone(),
                            has_activity: has_activity.clone(),
                            tx,
                        },
                    );
                    manager.env.clone()
                };
                session.start(env);

                let emitter = emitter.to_owned();
                let conn_clone = conn.clone();
                let pty_reg_clone = self.core.state.pty_registry.clone();
                let agent_name_for_events = shared_agent_name;
                let live_status_for_events = live_turn_status;
                let has_activity_for_events = has_activity;
                tokio::spawn(async move {
                    let mut batch = Vec::with_capacity(16);
                    while let Ok(first_event) = rx_ui.recv().await {
                        batch.clear();
                        batch.push(first_event);
                        while batch.len() < 64 {
                            match rx_ui.try_recv() {
                                Ok(ev) => batch.push(ev),
                                Err(_) => break,
                            }
                        }

                        let mut notify_tasks = false;
                        let mut signal_msgs = Vec::with_capacity(batch.len());
                        let effective_sid = active_session_id.read().clone();
                        let current_agent_name = agent_name_for_events.read().clone();

                        for event in batch.drain(..) {
                            match &event {
                                ClawEngineEvent::UserMessage { .. }
                                | ClawEngineEvent::DiagnosisComplete { .. }
                                | ClawEngineEvent::InjectCommand { .. } => {
                                    has_activity_for_events
                                        .store(true, std::sync::atomic::Ordering::Relaxed);
                                    if !matches!(event, ClawEngineEvent::UserMessage { .. }) {
                                        *live_status_for_events.write() = None;
                                    }
                                }
                                ClawEngineEvent::AgentThinking { is_thinking, .. } => {
                                    *live_status_for_events.write() =
                                        is_thinking.then(|| "Thinking…".to_string());
                                }
                                ClawEngineEvent::TurnTraceProgress {
                                    active_status,
                                    item,
                                    ..
                                } => {
                                    if live_status_for_events.read().is_some() {
                                        if let Some(status) = active_status
                                            .as_deref()
                                            .filter(|s| !s.trim().is_empty())
                                        {
                                            *live_status_for_events.write() =
                                                Some(status.trim().to_string());
                                        } else if let Some(
                                            boxxy_claw_protocol::TurnTraceItem::Tool {
                                                label, ..
                                            },
                                        ) = item
                                        {
                                            *live_status_for_events.write() =
                                                Some(format!("{label}…"));
                                        }
                                    }
                                }
                                ClawEngineEvent::AssistantTextDelta { .. } => {
                                    let mut guard = live_status_for_events.write();
                                    if guard.as_deref() == Some("Thinking…") {
                                        *guard = Some("Replying…".to_string());
                                    }
                                }
                                ClawEngineEvent::ProposeFileWrite {
                                    auto_approve: false,
                                    ..
                                }
                                | ClawEngineEvent::ProposeFileDelete { .. }
                                | ClawEngineEvent::ProposeKillProcess { .. }
                                | ClawEngineEvent::ProposeBackgroundCommand { .. }
                                | ClawEngineEvent::ProposeGetClipboard { .. }
                                | ClawEngineEvent::ProposeSetClipboard { .. }
                                | ClawEngineEvent::ProposeTerminalCommand {
                                    auto_approve: false,
                                    ..
                                } => {
                                    *live_status_for_events.write() =
                                        Some("Awaiting approval in Boxxy…".to_string());
                                }
                                ClawEngineEvent::ProposalResolved { approved, .. } => {
                                    *live_status_for_events.write() =
                                        approved.then(|| "Working…".to_string());
                                }
                                ClawEngineEvent::DismissDrawer | ClawEngineEvent::Evicted => {
                                    *live_status_for_events.write() = None;
                                }
                                _ => {}
                            }

                            maybe_send_desktop_notification(
                                &conn_clone,
                                &current_agent_name,
                                &event,
                            )
                            .await;

                            if matches!(
                                event,
                                ClawEngineEvent::TaskStatusChanged { .. }
                                    | ClawEngineEvent::TaskCompleted { .. }
                            ) {
                                notify_tasks = true;
                            }

                            if let Ok(event_json) = serde_json::to_string(&event) {
                                let mut builder = zbus::Message::signal(
                                    emitter.path(),
                                    "dev.boxxy.BoxxyTerminal.Agent",
                                    "ClawEvent",
                                );
                                if let Some(sender) = conn_clone.unique_name() {
                                    builder = builder.sender(sender);
                                }
                                if let Some(dest) = emitter.destination() {
                                    builder = builder.destination(dest);
                                }
                                if let Ok(msg) = builder.build(&(&effective_sid, &event_json)) {
                                    signal_msgs.push(msg);
                                }
                            }
                        }

                        if notify_tasks {
                            emit_pending_tasks_changed(&conn_clone, &pty_reg_clone).await;
                        }

                        if !signal_msgs.is_empty() {
                            // Batch-send queued ClawEvent signals in a single vectored socket write (zbus 6.2+)
                            let _ = conn_clone.send_all(&signal_msgs).await;
                        }
                    }
                });

                Ok(claimed_session)
            }
            Err(e) => Err(e),
        }
    }

    async fn do_reattach_holder(
        &self,
        conn: &zbus::Connection,
        old_holder_id: &str,
        new_holder_id: String,
        owner_bus_name: String,
    ) -> Option<boxxy_claw_protocol::characters::ClaimedSession> {
        let mut resolved_old = old_holder_id.to_string();
        let mut claimed = self
            .core
            .registry
            .reattach_holder(&resolved_old, new_holder_id.clone(), owner_bus_name.clone())
            .await;

        // Fallback: if `old_holder_id` did not match directly (e.g. only a single
        // unowned detached claim exists in `CharacterRegistry`), rebind that detached
        // claim so the backgrounded agent session is never stranded.
        if claimed.is_none() {
            let unowned = self.core.registry.unowned_holder_ids().await;
            if unowned.len() == 1 {
                resolved_old = unowned[0].clone();
                claimed = self
                    .core
                    .registry
                    .reattach_holder(&resolved_old, new_holder_id.clone(), owner_bus_name)
                    .await;
            }
        }

        let claimed = claimed?;
        log::info!(
            "Reattached holder {} -> {} (session_id={})",
            resolved_old,
            new_holder_id,
            claimed.session_id
        );

        {
            let mut manager = self.session_manager.lock().await;
            if resolved_old != new_holder_id {
                manager.shutdown_pane(&new_holder_id);
            }
            manager.rebind_pane(&resolved_old, &new_holder_id);
        }

        emit_pending_tasks_changed(conn, &self.core.state.pty_registry).await;
        Some(claimed)
    }

    async fn load_companion_items_from_db(
        &self,
        session_id: &str,
    ) -> (Vec<boxxy_claw_protocol::CompanionChatItem>, usize) {
        if session_id.trim().is_empty() {
            return (Vec::new(), 0);
        }
        let store = boxxy_db::store::Store::new(self.core.db.pool());
        let Ok(event_jsons) = store.get_claw_events(session_id).await else {
            return (Vec::new(), 0);
        };
        let rows: Vec<boxxy_claw_protocol::PersistentClawRow> = event_jsons
            .into_iter()
            .filter_map(|json| {
                serde_json::from_str::<boxxy_claw_protocol::PersistentClawRow>(&json).ok()
            })
            .collect();
        boxxy_claw_protocol::build_companion_chat_items(
            rows,
            boxxy_claw_protocol::DEFAULT_MAX_COMPANION_ITEMS,
        )
    }

    #[allow(clippy::too_many_lines)]
    async fn do_open_companion_session(
        &self,
        emitter: zbus::object_server::SignalEmitter<'_>,
        conn: &zbus::Connection,
        character_query: &str,
        force_new: bool,
        owner_bus_name: String,
    ) -> std::result::Result<boxxy_claw_protocol::CompanionSessionSnapshot, String> {
        let query = character_query.trim();
        if query.is_empty() {
            return Err("Missing character identifier".to_string());
        }

        let snapshot = self.core.registry.snapshot().await;
        let Some(char_info) = boxxy_claw_protocol::characters::find_character_exact(
            &snapshot.catalog,
            query,
            &[query],
        ) else {
            return Err(format!("Unknown character '{query}'"));
        };
        let resolved_char_id = char_info.config.id.clone();
        let resolved_display_name = char_info.config.display_name.clone();

        if let Some(claim) = self
            .core
            .registry
            .find_claim_for_character(&resolved_char_id)
            .await
        {
            match claim.holder_kind {
                boxxy_claw_protocol::characters::HolderKind::Pane => {
                    let runtime_info = self
                        .session_manager
                        .lock()
                        .await
                        .holder_runtime_info(&claim.holder_id);
                    let (effective_sid, live_status) = match runtime_info {
                        Some((sid, status, _, _)) => (sid, status),
                        None => (claim.session_id.clone(), None),
                    };
                    let (items, total_items) =
                        self.load_companion_items_from_db(&effective_sid).await;
                    return Ok(boxxy_claw_protocol::CompanionSessionSnapshot {
                        holder_id: claim.holder_id.clone(),
                        session_id: effective_sid,
                        character_id: resolved_char_id,
                        surface_owner: "pane".to_string(),
                        pane_id: Some(claim.holder_id),
                        is_thinking: live_status.is_some(),
                        active_status: live_status,
                        total_items,
                        items,
                    });
                }
                boxxy_claw_protocol::characters::HolderKind::Companion => {
                    let runtime_info = self
                        .session_manager
                        .lock()
                        .await
                        .holder_runtime_info(&claim.holder_id);

                    // Never kill a session that is actively running an in-flight turn in the
                    // background (e.g. if `force_new` came from `always-new-conversation` after
                    // a screen lock/unlock while the character was still thinking).
                    let is_actively_thinking = runtime_info
                        .as_ref()
                        .is_some_and(|(_, live_status, _, _)| live_status.is_some());

                    if force_new && !is_actively_thinking {
                        let _ = teardown_holder(
                            &self.session_manager,
                            &self.core.registry,
                            &claim.holder_id,
                        )
                        .await;
                        emit_pending_tasks_changed(conn, &self.core.state.pty_registry).await;
                    } else if let Some((effective_sid, live_status, _, _)) = runtime_info {
                        let _ = self
                            .core
                            .registry
                            .bind_holder_owner(&claim.holder_id, owner_bus_name)
                            .await;
                        let (items, total_items) =
                            self.load_companion_items_from_db(&effective_sid).await;
                        return Ok(boxxy_claw_protocol::CompanionSessionSnapshot {
                            holder_id: claim.holder_id,
                            session_id: effective_sid,
                            character_id: resolved_char_id,
                            surface_owner: "companion".to_string(),
                            pane_id: None,
                            is_thinking: live_status.is_some(),
                            active_status: live_status,
                            total_items,
                            items,
                        });
                    } else {
                        let _ = teardown_holder(
                            &self.session_manager,
                            &self.core.registry,
                            &claim.holder_id,
                        )
                        .await;
                    }
                }
            }
        }

        let holder_id = format!("companion:{}", uuid::Uuid::new_v4());
        let claimed = self
            .do_claim(
                emitter,
                conn,
                holder_id.clone(),
                boxxy_claw_protocol::characters::HolderKind::Companion,
                resolved_char_id.clone(),
                owner_bus_name,
            )
            .await
            .map_err(|e| e.to_string())?;

        let tx_opt = {
            let manager = self.session_manager.lock().await;
            manager
                .sessions
                .get(&claimed.session_id)
                .map(|s| s.tx.clone())
        };

        if !force_new {
            let store = boxxy_db::store::Store::new(self.core.db.pool());
            if let Ok(Some(latest)) = store
                .get_latest_session_for_character(&resolved_char_id)
                .await
            {
                let resume_sid = latest.id;
                let _ = self
                    .core
                    .registry
                    .resolve_and_update_holder_character(
                        &holder_id,
                        &resolved_char_id,
                        &resolved_display_name,
                        Some(&resolved_display_name),
                        Some(&resume_sid),
                    )
                    .await;
                {
                    let mut manager = self.session_manager.lock().await;
                    if let Some(hosted) = manager.sessions.get_mut(&claimed.session_id) {
                        *hosted.active_session_id.write() = resume_sid.clone();
                        hosted
                            .has_activity
                            .store(true, std::sync::atomic::Ordering::Relaxed);
                        let aliased = hosted.clone();
                        manager.sessions.insert(resume_sid.clone(), aliased);
                    }
                }
                if let Some(ref tx) = tx_opt {
                    let _ = tx
                        .send(ClawMessage::ResumeSession {
                            session_id: resume_sid.clone(),
                            character_id: Some(resolved_char_id.clone()),
                        })
                        .await;
                }
                let (items, total_items) = self.load_companion_items_from_db(&resume_sid).await;
                return Ok(boxxy_claw_protocol::CompanionSessionSnapshot {
                    holder_id,
                    session_id: resume_sid,
                    character_id: resolved_char_id,
                    surface_owner: "companion".to_string(),
                    pane_id: None,
                    is_thinking: false,
                    active_status: None,
                    total_items,
                    items,
                });
            }
        }

        if let Some(tx) = tx_opt {
            let _ = tx.send(ClawMessage::Initialize).await;
        }

        Ok(boxxy_claw_protocol::CompanionSessionSnapshot {
            holder_id,
            session_id: claimed.session_id,
            character_id: resolved_char_id,
            surface_owner: "companion".to_string(),
            pane_id: None,
            is_thinking: false,
            active_status: None,
            total_items: 0,
            items: Vec::new(),
        })
    }
}
