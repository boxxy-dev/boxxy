//! Host-privileged `boxxy-agent` D-Bus client manager and $O(1)$ signal multiplexer.

#![forbid(unsafe_code)]

pub mod signal_router;
#[cfg(test)]
mod tests;

use std::collections::HashMap;
use std::sync::Arc;

use anyhow::{Context, Result};
use boxxy_agent::ipc::AgentProxy;
use boxxy_agent::ipc::claw::{AgentClawError, AgentClawProxy};
use boxxy_agent::ipc::maintenance::AgentMaintenanceProxy;
use boxxy_agent::ipc::pty::{AgentPtyProxy, DetachedSessionInfo, SpawnOptions};
use boxxy_claw_protocol::{ClawEngineEvent, ClawEnvironment, ClawMessage};
use futures_util::StreamExt;
use zbus::{Connection, OwnedFd};

pub use signal_router::{PendingCaptureGuard, SignalRouter, SubscriptionGuard};

/// Centralized D-Bus signal multiplexer and connection supervisor.
/// Maintains $O(1)$ session-bus match rules regardless of open pane count.
#[derive(Clone)]
pub struct AgentConnection {
    pub exited_router: SignalRouter<u32, i32>,
    pub fg_router: SignalRouter<u32, String>,
    pub claw_router: SignalRouter<String, ClawEngineEvent>,
    /// Counts how often the daemon has left the bus.
    losses: tokio::sync::watch::Receiver<u64>,
}

impl AgentConnection {
    fn spawn_supervisors(
        conn: Connection,
        agent_proxy: AgentProxy<'static>,
        pty_proxy: AgentPtyProxy<'static>,
    ) -> Self {
        let exited_router = SignalRouter::<u32, i32>::new();
        let fg_router = SignalRouter::<u32, String>::new();
        let claw_router = SignalRouter::<String, ClawEngineEvent>::new();

        // 1. Character Claims & Catalog Cache Supervisor
        {
            let conn = conn.clone();
            let proxy = agent_proxy.clone();
            tokio::spawn(async move {
                let mut last_seen_revision = 0u64;
                loop {
                    if conn.is_closed() {
                        break;
                    }
                    if let Ok(mut stream) = proxy.receive_claims_changed().await {
                        while let Some(msg) = stream.next().await {
                            if let Ok(args) = msg.args()
                                && let Ok(snapshot) =
                                    serde_json::from_str::<
                                        boxxy_claw_protocol::characters::RegistrySnapshot,
                                    >(&args.snapshot_json)
                                && snapshot.revision > last_seen_revision
                            {
                                last_seen_revision = snapshot.revision;
                                boxxy_claw_protocol::characters::update_caches(
                                    snapshot.catalog,
                                    snapshot.claims,
                                    snapshot.revision,
                                );
                            }
                        }
                    }
                    if conn.is_closed() {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                    if let Ok(snapshot_json) = proxy.get_registry_snapshot().await
                        && let Ok(snapshot) = serde_json::from_str::<
                            boxxy_claw_protocol::characters::RegistrySnapshot,
                        >(&snapshot_json)
                    {
                        last_seen_revision = snapshot.revision;
                        boxxy_claw_protocol::characters::update_caches(
                            snapshot.catalog,
                            snapshot.claims,
                            snapshot.revision,
                        );
                    } else if !boxxy_claw_protocol::characters::CLAIMS_CACHE
                        .load()
                        .is_empty()
                    {
                        last_seen_revision = last_seen_revision.saturating_add(1);
                        let catalog =
                            (**boxxy_claw_protocol::characters::CHARACTER_CACHE.load()).clone();
                        boxxy_claw_protocol::characters::update_caches(
                            catalog,
                            Vec::new(),
                            last_seen_revision,
                        );
                    }
                }
            });
        }

        // 2. External Companion Restore Request Supervisor
        {
            let conn = conn.clone();
            let proxy = agent_proxy.clone();
            tokio::spawn(async move {
                loop {
                    if conn.is_closed() {
                        break;
                    }
                    if let Ok(mut stream) = proxy.receive_restore_detached_requested().await {
                        while let Some(msg) = stream.next().await {
                            if let Ok(args) = msg.args() {
                                let event = crate::TerminalEvent {
                                    id: String::new(),
                                    kind: crate::TerminalEventKind::RestoreDetached(
                                        args.pid,
                                        args.cwd.to_string(),
                                    ),
                                };
                                let _ = crate::TERMINAL_EVENT_BUS.send(event);
                            }
                        }
                    }
                    if conn.is_closed() {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                }
            });
        }

        // 2b. External Companion Spawn Character Supervisor
        {
            let conn = conn.clone();
            let proxy = agent_proxy.clone();
            tokio::spawn(async move {
                loop {
                    if conn.is_closed() {
                        break;
                    }
                    if let Ok(mut stream) = proxy.receive_spawn_character_requested().await {
                        while let Some(msg) = stream.next().await {
                            if let Ok(args) = msg.args() {
                                let event = crate::TerminalEvent {
                                    id: String::new(),
                                    kind: crate::TerminalEventKind::SpawnCharacter(
                                        args.character_id.to_string(),
                                        args.cwd.to_string(),
                                    ),
                                };
                                let _ = crate::TERMINAL_EVENT_BUS.send(event);
                            }
                        }
                    }
                    if conn.is_closed() {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                }
            });
        }

        // 2b-ii. External Companion Continue Session Supervisor
        {
            let conn = conn.clone();
            let proxy = agent_proxy.clone();
            tokio::spawn(async move {
                loop {
                    if conn.is_closed() {
                        break;
                    }
                    if let Ok(mut stream) = proxy.receive_continue_session_requested().await {
                        while let Some(msg) = stream.next().await {
                            if let Ok(args) = msg.args() {
                                let event = crate::TerminalEvent {
                                    id: String::new(),
                                    kind: crate::TerminalEventKind::ContinueCharacterSession {
                                        holder_id: args.holder_id.to_string(),
                                        session_id: args.session_id.to_string(),
                                        character_id: args.character_id.to_string(),
                                        cwd: args.cwd.to_string(),
                                    },
                                };
                                let _ = crate::TERMINAL_EVENT_BUS.send(event);
                            }
                        }
                    }
                    if conn.is_closed() {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                }
            });
        }

        // 2c. MCP Server Status Supervisor
        {
            let conn = conn.clone();
            let proxy = agent_proxy.clone();
            tokio::spawn(async move {
                loop {
                    if conn.is_closed() {
                        break;
                    }
                    if let Ok(mut stream) = proxy.receive_mcp_status_changed().await {
                        while let Some(msg) = stream.next().await {
                            if let Ok(args) = msg.args()
                                && let Ok(statuses) =
                                    serde_json::from_str::<Vec<(String, bool)>>(&args.statuses_json)
                            {
                                boxxy_claw_protocol::characters::update_mcp_status_cache(statuses);
                            }
                        }
                    }
                    if conn.is_closed() {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                }
            });
        }

        // 2d. Detached PTY Sessions Supervisor
        {
            let conn = conn.clone();
            let proxy = agent_proxy.clone();
            let pty_for_reconcile = pty_proxy.clone();
            tokio::spawn(async move {
                loop {
                    if conn.is_closed() {
                        break;
                    }
                    if let Ok(mut stream) = proxy.receive_detached_sessions_changed().await {
                        while let Some(msg) = stream.next().await {
                            if let Ok(args) = msg.args()
                                && let Ok(sessions) = serde_json::from_str::<Vec<DetachedSessionInfo>>(
                                    &args.sessions_json,
                                )
                            {
                                let _ = crate::TERMINAL_EVENT_BUS.send(crate::TerminalEvent {
                                    id: String::new(),
                                    kind: crate::TerminalEventKind::DetachedSessionsChanged(
                                        sessions,
                                    ),
                                });
                            }
                        }
                    }
                    if conn.is_closed() {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                    let reconciled = pty_for_reconcile
                        .list_detached_sessions_detailed()
                        .await
                        .unwrap_or_default();
                    let _ = crate::TERMINAL_EVENT_BUS.send(crate::TerminalEvent {
                        id: String::new(),
                        kind: crate::TerminalEventKind::DetachedSessionsChanged(reconciled),
                    });
                }
            });
        }

        // 2e. Daemon System & Health Notification Supervisor
        {
            let conn = conn.clone();
            let proxy = agent_proxy.clone();
            tokio::spawn(async move {
                loop {
                    if conn.is_closed() {
                        break;
                    }
                    if let Ok(mut stream) = proxy.receive_daemon_notification().await {
                        while let Some(msg) = stream.next().await {
                            if let Ok(args) = msg.args()
                                && let Ok(notif) =
                                    serde_json::from_str::<boxxy_claw_protocol::DaemonNotification>(
                                        &args.notification_json,
                                    )
                            {
                                let _ = crate::TERMINAL_EVENT_BUS.send(crate::TerminalEvent {
                                    id: String::new(),
                                    kind: crate::TerminalEventKind::DaemonNotification(Box::new(
                                        notif,
                                    )),
                                });
                            }
                        }
                    }
                    if conn.is_closed() {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                }
            });
        }

        // 2f. Daemon Loss Supervisor
        let (loss_tx, losses) = tokio::sync::watch::channel(0u64);
        {
            let proxy = agent_proxy.clone();
            tokio::spawn(async move {
                if let Ok(mut owners) = proxy.inner().receive_owner_changed().await {
                    while let Some(owner) = owners.next().await {
                        if owner.is_none() {
                            loss_tx.send_modify(|n| *n += 1);
                        }
                    }
                }
                // Keeps the channel open: a closed one would look like a loss.
                loss_tx.closed().await;
            });
        }

        // 3. Claw Session Event Multiplexer
        {
            let conn = conn.clone();
            let proxy = agent_proxy;
            let router = claw_router.clone();
            tokio::spawn(async move {
                loop {
                    if conn.is_closed() {
                        break;
                    }
                    if let Ok(mut stream) = proxy.receive_claw_event().await {
                        while let Some(msg) = stream.next().await {
                            if let Ok(args) = msg.args()
                                && let Ok(event) =
                                    serde_json::from_str::<ClawEngineEvent>(&args.event_json)
                            {
                                router.dispatch(&args.session_id.to_string(), event);
                            }
                        }
                    }
                    if conn.is_closed() {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                }
            });
        }

        // 4. PTY Process Exit Multiplexer + Reconnect State Reconciler
        {
            let conn = conn.clone();
            let proxy = pty_proxy.clone();
            let exit_router = exited_router.clone();
            let fg_cleanup = fg_router.clone();
            tokio::spawn(async move {
                loop {
                    if conn.is_closed() {
                        break;
                    }
                    if let Ok(mut stream) = proxy.receive_exited().await {
                        while let Some(signal) = stream.next().await {
                            if let Ok(args) = signal.args() {
                                fg_cleanup.remove_key(&args.pid);
                                exit_router.dispatch_once(&args.pid, args.exit_code);
                            }
                        }
                    }
                    if conn.is_closed() {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                    for pid in exit_router.active_keys() {
                        if let Ok((true, exit_code)) = proxy.get_exit_status(pid).await {
                            fg_cleanup.remove_key(&pid);
                            exit_router.dispatch_once(&pid, exit_code);
                        }
                    }
                }
            });
        }

        // 5. Foreground Process Changed Multiplexer
        {
            let proxy = pty_proxy;
            let router = fg_router.clone();
            tokio::spawn(async move {
                loop {
                    if conn.is_closed() {
                        break;
                    }
                    if let Ok(mut stream) = proxy.receive_foreground_process_changed().await {
                        while let Some(signal) = stream.next().await {
                            if let Ok(args) = signal.args() {
                                router.dispatch(&args.pid, args.process_name.to_string());
                            }
                        }
                    }
                    if conn.is_closed() {
                        break;
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(250)).await;
                }
            });
        }

        Self {
            exited_router,
            fg_router,
            claw_router,
            losses,
        }
    }
}

/// Process-wide D-Bus client for `boxxy-agent`.
#[derive(Clone)]
pub struct AgentManager {
    conn: Connection,
    agent_proxy: AgentProxy<'static>,
    proxy: AgentPtyProxy<'static>,
    claw_proxy: AgentClawProxy<'static>,
    maintenance_proxy: AgentMaintenanceProxy<'static>,
    connection: AgentConnection,
    preferred_shell: Arc<tokio::sync::OnceCell<String>>,
}

impl AgentManager {
    pub async fn new() -> Result<Self> {
        let conn = Connection::session()
            .await
            .context("Failed to connect to Session Bus")?;

        let (agent_proxy, proxy, claw_proxy, maintenance_proxy) = tokio::try_join!(
            boxxy_agent::ipc::connect_agent_proxy(&conn),
            boxxy_agent::ipc::connect_pty_proxy(&conn),
            boxxy_agent::ipc::connect_claw_proxy(&conn),
            boxxy_agent::ipc::connect_maintenance_proxy(&conn),
        )
        .context("Failed to create Agent D-Bus proxies on Session Bus")?;

        let connection =
            AgentConnection::spawn_supervisors(conn.clone(), agent_proxy.clone(), proxy.clone());

        let mut attempts = 0;
        let max_attempts = 120;
        let startup_token_json = loop {
            if conn.is_closed() {
                break String::new();
            }
            match agent_proxy.claim_startup_token().await {
                Ok(json) => break json,
                Err(e) => {
                    attempts += 1;
                    if attempts >= max_attempts {
                        log::warn!(
                            "Timed out waiting for Agent claim_startup_token on Session Bus: {e}"
                        );
                        break String::new();
                    }
                    tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                }
            }
        };
        if let Ok(token) = serde_json::from_str::<boxxy_claw_protocol::characters::StartupToken>(
            &startup_token_json,
        ) && !token.telemetry_session_id.is_empty()
        {
            boxxy_telemetry::set_session_id(&token.telemetry_session_id);
        }

        if let Ok(snapshot_json) = agent_proxy.get_registry_snapshot().await
            && let Ok(snapshot) = serde_json::from_str::<
                boxxy_claw_protocol::characters::RegistrySnapshot,
            >(&snapshot_json)
        {
            boxxy_claw_protocol::characters::update_caches(
                snapshot.catalog,
                snapshot.claims,
                snapshot.revision,
            );
            log::info!("Seeded UI Character and Claims Cache on startup.");
        }

        Ok(Self {
            conn,
            agent_proxy,
            proxy,
            claw_proxy,
            maintenance_proxy,
            connection,
            preferred_shell: Arc::new(tokio::sync::OnceCell::new()),
        })
    }

    /// Queries the daemon's `(version, config_dir)` for mismatch detection.
    pub async fn daemon_identity(&self) -> Result<(String, String)> {
        let (ver, cfg) = tokio::try_join!(
            self.agent_proxy.get_version(),
            self.agent_proxy.get_config_dir(),
        )
        .context("Failed to query daemon version/config_dir")?;
        Ok((ver, cfg))
    }

    pub async fn notify_settings_invalidated(&self) -> Result<()> {
        self.agent_proxy
            .notify_settings_invalidated()
            .await
            .context("Failed to notify agent of settings invalidation")
    }

    pub async fn update_credentials(
        &self,
        api_keys: HashMap<String, String>,
        ollama_url: String,
    ) -> Result<()> {
        let _: () = self
            .agent_proxy
            .update_credentials(api_keys, ollama_url)
            .await
            .context("Failed to update agent credentials")?;
        Ok(())
    }

    pub async fn claim_startup_token(
        &self,
    ) -> Result<boxxy_claw_protocol::characters::StartupToken> {
        let token_json = self
            .agent_proxy
            .claim_startup_token()
            .await
            .context("Failed to get startup token")?;
        let token = serde_json::from_str(&token_json).context("Failed to parse StartupToken")?;
        Ok(token)
    }

    pub async fn get_registry_snapshot(
        &self,
    ) -> Result<boxxy_claw_protocol::characters::RegistrySnapshot> {
        let snapshot_json = self
            .agent_proxy
            .get_registry_snapshot()
            .await
            .context("Failed to get registry snapshot")?;
        let snapshot =
            serde_json::from_str(&snapshot_json).context("Failed to parse RegistrySnapshot")?;
        Ok(snapshot)
    }

    pub async fn subscribe_process_exit(
        &self,
        pid: u32,
    ) -> (async_channel::Receiver<i32>, SubscriptionGuard) {
        let (rx, guard) = self.connection.exited_router.subscribe(pid);
        if let Ok((true, exit_code)) = self.proxy.get_exit_status(pid).await {
            self.connection.fg_router.remove_key(&pid);
            self.connection.exited_router.dispatch_once(&pid, exit_code);
        }
        (rx, guard)
    }

    #[must_use]
    pub fn subscribe_foreground_process(
        &self,
        pid: u32,
    ) -> (async_channel::Receiver<String>, SubscriptionGuard) {
        self.connection.fg_router.subscribe(pid)
    }

    pub async fn try_claim_character_with_sender(
        &self,
        pane_id: String,
        holder_kind: u8,
        character_id: String,
        event_tx: async_channel::Sender<ClawEngineEvent>,
    ) -> Result<(String, SubscriptionGuard)> {
        let capture = self.connection.claw_router.begin_capture();
        let mut target_id = character_id;
        let mut claimed_session_opt = None;

        for _attempt in 0..3 {
            let result_json = self
                .agent_proxy
                .try_claim_character(pane_id.clone(), holder_kind, target_id.clone())
                .await
                .context("Failed to try claim character via Agent")?;

            let result: Result<
                boxxy_claw_protocol::characters::ClaimedSession,
                boxxy_claw_protocol::characters::ClaimError,
            > = serde_json::from_str(&result_json).context("Failed to parse claim result")?;

            match result {
                Ok(claimed) => {
                    claimed_session_opt = Some(claimed);
                    break;
                }
                Err(boxxy_claw_protocol::characters::ClaimError::Migrated { to_id, .. }) => {
                    target_id = to_id;
                }
                Err(
                    boxxy_claw_protocol::characters::ClaimError::UnknownCharacter { .. }
                    | boxxy_claw_protocol::characters::ClaimError::AlreadyTaken { .. },
                ) => {
                    let catalog = boxxy_claw_protocol::characters::CHARACTER_CACHE.load();
                    let claims = boxxy_claw_protocol::characters::CLAIMS_CACHE.load();
                    let fallback = catalog
                        .iter()
                        .find(|c| {
                            c.config.id != target_id
                                && !claims.iter().any(|claim| {
                                    claim.character_id == c.config.id && claim.holder_id != pane_id
                                })
                        })
                        .or_else(|| catalog.first())
                        .map(|c| c.config.id.clone());

                    if let Some(next_id) = fallback
                        && next_id != target_id
                    {
                        target_id = next_id;
                    } else {
                        break;
                    }
                }
            }
        }

        let claimed_session =
            claimed_session_opt.ok_or_else(|| anyhow::anyhow!("Claim failed for {target_id}"))?;
        let session_id = claimed_session.session_id;
        let guard = capture.subscribe_with_sender(session_id.clone(), event_tx);
        Ok((session_id, guard))
    }

    #[must_use]
    pub fn subscribe_claw_session(
        &self,
        session_id: String,
        event_tx: async_channel::Sender<ClawEngineEvent>,
    ) -> SubscriptionGuard {
        self.connection
            .claw_router
            .subscribe_with_sender(session_id, event_tx)
    }

    /// Resolves when the daemon leaves the bus. All sessions share one signal subscription.
    pub async fn daemon_lost(&self) {
        let mut losses = self.connection.losses.clone();
        losses.mark_unchanged();
        let _ = losses.changed().await;
    }

    pub async fn is_daemon_alive(&self) -> bool {
        if self.conn.is_closed() {
            return false;
        }
        tokio::time::timeout(
            std::time::Duration::from_millis(250),
            self.agent_proxy.get_version(),
        )
        .await
        .is_ok_and(|res| res.is_ok())
    }

    pub async fn terminate_detached_session(&self, pid: u32) -> Result<()> {
        self.agent_proxy
            .terminate_detached_session(pid)
            .await
            .context("Failed to terminate detached session via Agent")
    }

    pub async fn request_focus_pane(&self, pane_id: String) -> Result<()> {
        self.agent_proxy
            .request_focus_pane(pane_id)
            .await
            .context("Failed to request focus pane via Agent")
    }

    pub async fn create_claw_session_with_sender(
        &self,
        pane_id: String,
        character_id: String,
        event_tx: async_channel::Sender<ClawEngineEvent>,
    ) -> Result<(String, SubscriptionGuard)> {
        self.try_claim_character_with_sender(pane_id, 0, character_id, event_tx)
            .await
    }

    pub async fn release_holder(&self, holder_id: String) -> Result<()> {
        self.agent_proxy
            .release_holder(holder_id)
            .await
            .context("Failed to release holder via Agent")
    }

    pub async fn detach_holder(&self, holder_id: String) -> Result<()> {
        self.agent_proxy
            .detach_holder(holder_id)
            .await
            .context("Failed to detach holder via Agent")
    }

    pub async fn reattach_holder_with_sender(
        &self,
        old_holder_id: String,
        new_pane_id: String,
        event_tx: async_channel::Sender<ClawEngineEvent>,
    ) -> Result<Option<(String, SubscriptionGuard)>> {
        let capture = self.connection.claw_router.begin_capture();
        let result_json = self
            .agent_proxy
            .reattach_holder(old_holder_id, new_pane_id)
            .await
            .context("Failed to reattach holder via Agent")?;

        let claimed_opt: Option<boxxy_claw_protocol::characters::ClaimedSession> =
            serde_json::from_str(&result_json).unwrap_or(None);

        let Some(claimed) = claimed_opt else {
            return Ok(None);
        };

        let session_id = claimed.session_id;
        let guard = capture.subscribe_with_sender(session_id.clone(), event_tx);
        Ok(Some((session_id, guard)))
    }

    pub async fn reattach_holder_by_pid_with_sender(
        &self,
        pid: u32,
        new_pane_id: String,
        event_tx: async_channel::Sender<ClawEngineEvent>,
    ) -> Result<Option<(String, SubscriptionGuard)>> {
        let capture = self.connection.claw_router.begin_capture();
        let result_json = self
            .agent_proxy
            .reattach_holder_by_pid(pid, new_pane_id)
            .await
            .context("Failed to reattach holder by pid via Agent")?;

        let claimed_opt: Option<boxxy_claw_protocol::characters::ClaimedSession> =
            serde_json::from_str(&result_json).unwrap_or(None);

        let Some(claimed) = claimed_opt else {
            return Ok(None);
        };

        let session_id = claimed.session_id;
        let guard = capture.subscribe_with_sender(session_id.clone(), event_tx);
        Ok(Some((session_id, guard)))
    }

    pub async fn get_pending_tasks(&self) -> Result<Vec<boxxy_claw_protocol::PendingTaskInfo>> {
        let json = self
            .agent_proxy
            .get_pending_tasks()
            .await
            .context("Failed to get pending tasks via Agent")?;
        let tasks = serde_json::from_str(&json).unwrap_or_default();
        Ok(tasks)
    }

    pub async fn cancel_pending_task(&self, pane_id: String, task_id: String) -> Result<()> {
        self.agent_proxy
            .cancel_pending_task(pane_id, task_id)
            .await
            .context("Failed to cancel pending task via Agent")
    }

    pub async fn update_workspace_pane(
        &self,
        pane_id: String,
        cwd: String,
        last_command: String,
        snapshot: String,
        status: String,
    ) -> Result<String> {
        self.agent_proxy
            .update_workspace_pane(pane_id, cwd, last_command, snapshot, status)
            .await
            .context("Failed to update workspace pane via Agent")
    }

    pub async fn unregister_workspace_pane(&self, pane_id: String) -> Result<()> {
        self.agent_proxy
            .unregister_workspace_pane(pane_id)
            .await
            .context("Failed to unregister workspace pane via Agent")
    }

    pub async fn notify_pane_command_finished(
        &self,
        pane_id: String,
        exit_code: i32,
        snapshot: String,
        cwd: String,
    ) -> Result<()> {
        self.agent_proxy
            .notify_pane_command_finished(pane_id, exit_code, snapshot, cwd)
            .await
            .context("Failed to notify pane command finished via Agent")
    }

    pub async fn resolve_peer(
        &self,
        query: boxxy_claw_protocol::characters::PeerQuery,
    ) -> Result<Option<boxxy_claw_protocol::characters::PeerInfo>> {
        let query_json = serde_json::to_string(&query).context("Failed to serialize PeerQuery")?;
        let result_json = self
            .agent_proxy
            .resolve_peer(query_json)
            .await
            .context("Failed to resolve peer")?;
        let info = serde_json::from_str(&result_json).context("Failed to parse PeerInfo")?;
        Ok(info)
    }

    pub async fn post_claw_message(&self, session_id: String, message: ClawMessage) -> Result<()> {
        let message_json =
            serde_json::to_string(&message).context("Failed to serialize ClawMessage")?;
        self.agent_proxy
            .post_claw_message(session_id, message_json)
            .await
            .context("Failed to post Claw message via Agent")
    }

    #[must_use]
    pub const fn proxy(&self) -> &AgentPtyProxy<'static> {
        &self.proxy
    }

    #[must_use]
    pub const fn claw_proxy(&self) -> &AgentClawProxy<'static> {
        &self.claw_proxy
    }

    pub async fn get_preferred_shell(&self) -> Result<String> {
        let proxy = &self.proxy;
        self.preferred_shell
            .get_or_try_init(|| async move {
                proxy
                    .get_preferred_shell()
                    .await
                    .context("Agent get_preferred_shell failed")
            })
            .await
            .cloned()
    }

    pub async fn create_pty(&self) -> Result<OwnedFd> {
        self.proxy
            .create_pty()
            .await
            .context("Agent create_pty failed")
    }

    pub async fn spawn_process(&self, pty_master: OwnedFd, options: SpawnOptions) -> Result<u32> {
        self.proxy
            .spawn(pty_master, options)
            .await
            .context("Agent spawn failed")
    }

    pub async fn get_cwd(&self, pid: u32) -> Result<String> {
        self.proxy
            .get_cwd(pid)
            .await
            .context("Agent get_cwd failed")
    }

    pub async fn get_foreground_process(&self, pid: u32) -> Result<String> {
        self.proxy
            .get_foreground_process(pid)
            .await
            .context("Agent get_foreground_process failed")
    }

    pub async fn get_running_processes(&self, pid: u32) -> Result<Vec<(u32, String)>> {
        self.proxy
            .get_running_processes(pid)
            .await
            .context("Agent get_running_processes failed")
    }

    pub async fn set_foreground_tracking(&self, pid: u32, enabled: bool) -> Result<()> {
        self.proxy
            .set_foreground_tracking(pid, enabled)
            .await
            .context("Agent set_foreground_tracking failed")
    }

    pub async fn signal_process_group(&self, pid: u32, signal: i32) -> Result<()> {
        self.proxy
            .signal_process_group(pid, signal)
            .await
            .context("Agent signal_process_group failed")
    }

    pub async fn set_persistence(&self, pid: u32, enabled: bool) -> Result<()> {
        self.proxy
            .set_persistence(pid, enabled)
            .await
            .context("Agent set_persistence failed")
    }

    pub async fn set_pane_id(&self, pid: u32, pane_id: String) -> Result<()> {
        self.proxy
            .set_pane_id(pid, pane_id)
            .await
            .context("Agent set_pane_id failed")
    }

    pub async fn detach(&self, pid: u32) -> Result<u32> {
        self.proxy.detach(pid).await.context("Agent detach failed")
    }

    pub async fn detach_with_snapshot(&self, pid: u32, initial_snapshot: Vec<u8>) -> Result<u32> {
        self.proxy
            .detach_with_snapshot(pid, &initial_snapshot)
            .await
            .context("Agent detach_with_snapshot failed")
    }

    pub async fn list_detached_sessions(&self) -> Result<Vec<(u32, String, u64)>> {
        self.proxy
            .list_detached_sessions()
            .await
            .context("Agent list_detached_sessions failed")
    }

    pub async fn list_detached_sessions_detailed(&self) -> Result<Vec<DetachedSessionInfo>> {
        self.proxy
            .list_detached_sessions_detailed()
            .await
            .context("Agent list_detached_sessions_detailed failed")
    }

    pub async fn reattach(&self, pid: u32) -> Result<(Vec<u8>, OwnedFd)> {
        self.proxy
            .reattach(pid)
            .await
            .context("Agent reattach failed")
    }

    pub async fn take_pending_restores(&self) -> Result<Vec<(u32, String)>> {
        self.agent_proxy
            .take_pending_restores()
            .await
            .context("Agent take_pending_restores failed")
    }

    pub async fn take_pending_character_spawns(&self) -> Result<Vec<(String, String)>> {
        self.agent_proxy
            .take_pending_character_spawns()
            .await
            .context("Agent take_pending_character_spawns failed")
    }

    pub async fn take_pending_session_continuations(
        &self,
    ) -> Result<Vec<(String, String, String, String)>> {
        self.agent_proxy
            .take_pending_session_continuations()
            .await
            .context("Agent take_pending_session_continuations failed")
    }

    pub async fn take_pending_notifications(
        &self,
    ) -> Result<Vec<boxxy_claw_protocol::DaemonNotification>> {
        let raw = self
            .agent_proxy
            .take_pending_notifications()
            .await
            .context("Agent take_pending_notifications failed")?;
        Ok(raw
            .into_iter()
            .filter_map(|json| serde_json::from_str(&json).ok())
            .collect())
    }

    pub async fn get_maintenance_status(&self) -> Result<(String, bool)> {
        let status = self
            .maintenance_proxy
            .get_maintenance_status()
            .await
            .context("Agent get_maintenance_status failed")?;
        let on_battery = self
            .maintenance_proxy
            .is_on_battery()
            .await
            .unwrap_or(false);
        Ok((status, on_battery))
    }

    pub async fn get_mcp_statuses(&self) -> Result<Vec<(String, bool)>> {
        self.maintenance_proxy
            .get_mcp_statuses()
            .await
            .context("Agent get_mcp_statuses failed")
    }
}

/// Implementation of [`ClawEnvironment`] that forwards calls over D-Bus.
pub struct DbusClawEnvironment {
    proxy: AgentClawProxy<'static>,
}

impl DbusClawEnvironment {
    #[must_use]
    pub const fn new(proxy: AgentClawProxy<'static>) -> Self {
        Self { proxy }
    }
}

fn map_claw_dbus_err(err: zbus::Error, op: &'static str) -> anyhow::Error {
    let msg = AgentClawError::from(err).into_message();
    anyhow::anyhow!("{msg}").context(op)
}

#[async_trait::async_trait]
impl ClawEnvironment for DbusClawEnvironment {
    async fn exec_shell(&self, command: String) -> Result<(i32, String, String)> {
        self.proxy
            .exec_shell(command)
            .await
            .map_err(|e| map_claw_dbus_err(e, "D-Bus exec_shell failed"))
    }

    async fn spawn_detached(&self, command: String, cwd: String) -> Result<u32> {
        self.proxy
            .spawn_detached(command, cwd)
            .await
            .map_err(|e| map_claw_dbus_err(e, "D-Bus spawn_detached failed"))
    }

    async fn read_file(&self, path: String, start_line: u32, end_line: u32) -> Result<String> {
        self.proxy
            .read_file(path, start_line, end_line)
            .await
            .map_err(|e| map_claw_dbus_err(e, "D-Bus read_file failed"))
    }

    async fn write_file(&self, path: String, content: String) -> Result<()> {
        self.proxy
            .write_file(path, content)
            .await
            .map_err(|e| map_claw_dbus_err(e, "D-Bus write_file failed"))
    }

    async fn list_directory(&self, path: String) -> Result<Vec<(String, bool, u64)>> {
        self.proxy
            .list_directory(path)
            .await
            .map_err(|e| map_claw_dbus_err(e, "D-Bus list_directory failed"))
    }

    async fn delete_file(&self, path: String) -> Result<()> {
        self.proxy
            .delete_file(path)
            .await
            .map_err(|e| map_claw_dbus_err(e, "D-Bus delete_file failed"))
    }

    async fn get_system_info(&self) -> Result<String> {
        self.proxy
            .get_system_info()
            .await
            .map_err(|e| map_claw_dbus_err(e, "D-Bus get_system_info failed"))
    }

    async fn list_processes(&self) -> Result<Vec<boxxy_claw_protocol::ProcessSample>> {
        let json = self
            .proxy
            .list_processes()
            .await
            .map_err(|e| map_claw_dbus_err(e, "D-Bus list_processes failed"))?;
        serde_json::from_str(&json).context("Failed to deserialize list_processes payload")
    }

    async fn kill_process(&self, pid: u32, signal: i32) -> Result<()> {
        self.proxy
            .kill_process(pid, signal)
            .await
            .map_err(|e| map_claw_dbus_err(e, "D-Bus kill_process failed"))
    }

    async fn get_clipboard(&self) -> Result<String> {
        self.proxy
            .get_clipboard()
            .await
            .map_err(|e| map_claw_dbus_err(e, "D-Bus get_clipboard failed"))
    }

    async fn set_clipboard(&self, text: String) -> Result<()> {
        self.proxy
            .set_clipboard(text)
            .await
            .map_err(|e| map_claw_dbus_err(e, "D-Bus set_clipboard failed"))
    }
}
