use anyhow::{Context, Result};
use boxxy_agent::ipc::AgentProxy;
use boxxy_agent::ipc::claw::{AgentClawError, AgentClawProxy};
use boxxy_agent::ipc::maintenance::AgentMaintenanceProxy;
use boxxy_agent::ipc::pty::{AgentPtyProxy, DetachedSessionInfo, SpawnOptions};
use boxxy_claw_protocol::{ClawEngineEvent, ClawEnvironment, ClawMessage};
use futures_util::StreamExt;
use parking_lot::Mutex;
use std::collections::HashMap;
use std::hash::Hash;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use zbus::{Connection, OwnedFd};

static NEXT_SUBSCRIPTION_ID: AtomicU64 = AtomicU64::new(1);

/// RAII guard that removes a registered listener from its `SignalRouter`
/// as soon as the owning pane or subscriber is dropped.
pub struct SubscriptionGuard {
    cleanup: Option<Box<dyn FnOnce() + Send>>,
}

impl SubscriptionGuard {
    pub fn new(cleanup: impl FnOnce() + Send + 'static) -> Self {
        Self {
            cleanup: Some(Box::new(cleanup)),
        }
    }
}

impl Drop for SubscriptionGuard {
    fn drop(&mut self) {
        if let Some(cleanup) = self.cleanup.take() {
            cleanup();
        }
    }
}

const MAX_CAPTURE_EVENTS: usize = 256;

struct RouterInner<K, V> {
    subscribers: HashMap<K, Vec<(u64, async_channel::Sender<V>)>>,
    captures: HashMap<u64, Vec<(K, V)>>,
}

/// Short-lived RAII capture handle created before an async D-Bus claim/reattach RPC
/// whose target `session_id` is returned by the RPC itself. Any unmatched signals
/// arriving while the RPC is in flight are buffered and atomically replayed in FIFO
/// order when `subscribe_with_sender` completes (or discarded if dropped on error).
pub struct PendingCaptureGuard<K, V>
where
    K: Eq + Hash + Clone + Send + 'static,
    V: Clone + Send + 'static,
{
    capture_id: u64,
    inner: Arc<Mutex<RouterInner<K, V>>>,
    consumed: bool,
}

impl<K, V> PendingCaptureGuard<K, V>
where
    K: Eq + Hash + Clone + Send + 'static,
    V: Clone + Send + 'static,
{
    pub fn subscribe_with_sender(
        mut self,
        key: K,
        tx: async_channel::Sender<V>,
    ) -> SubscriptionGuard {
        self.consumed = true;
        let sub_id = NEXT_SUBSCRIPTION_ID.fetch_add(1, Ordering::Relaxed);
        {
            let mut state = self.inner.lock();
            if let Some(buffered) = state.captures.remove(&self.capture_id) {
                for (k, v) in buffered {
                    if k == key {
                        let _ = tx.try_send(v);
                    }
                }
            }
            state
                .subscribers
                .entry(key.clone())
                .or_default()
                .push((sub_id, tx));
        }

        let inner = self.inner.clone();
        SubscriptionGuard::new(move || {
            let mut state = inner.lock();
            if let Some(list) = state.subscribers.get_mut(&key) {
                list.retain(|(id, _)| *id != sub_id);
                if list.is_empty() {
                    state.subscribers.remove(&key);
                }
            }
        })
    }
}

impl<K, V> Drop for PendingCaptureGuard<K, V>
where
    K: Eq + Hash + Clone + Send + 'static,
    V: Clone + Send + 'static,
{
    fn drop(&mut self) {
        if !self.consumed {
            self.inner.lock().captures.remove(&self.capture_id);
        }
    }
}

/// Thread-safe, lock-free-await signal router that multiplexes a single D-Bus
/// signal stream to keyed per-pane channels.
///
/// Uses `parking_lot::Mutex` (never held across `.await`) + unbounded `try_send`
/// so `SubscriptionGuard::drop` can deterministically remove subscribers
/// synchronously, dropping the channel `Sender` and immediately waking any
/// awaiting `Receiver::recv().await` task on pane close.
pub struct SignalRouter<K, V> {
    inner: Arc<Mutex<RouterInner<K, V>>>,
}

impl<K, V> Clone for SignalRouter<K, V> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
        }
    }
}

impl<K, V> Default for SignalRouter<K, V>
where
    K: Eq + Hash + Clone + Send + 'static,
    V: Clone + Send + 'static,
{
    fn default() -> Self {
        Self::new()
    }
}

impl<K, V> SignalRouter<K, V>
where
    K: Eq + Hash + Clone + Send + 'static,
    V: Clone + Send + 'static,
{
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(RouterInner {
                subscribers: HashMap::new(),
                captures: HashMap::new(),
            })),
        }
    }

    /// Starts buffering unmatched signals while an async claim/reattach RPC is in flight
    /// so signals overtaking the method reply are replayed losslessly upon subscription.
    pub fn begin_capture(&self) -> PendingCaptureGuard<K, V> {
        let capture_id = NEXT_SUBSCRIPTION_ID.fetch_add(1, Ordering::Relaxed);
        self.inner.lock().captures.insert(capture_id, Vec::new());
        PendingCaptureGuard {
            capture_id,
            inner: self.inner.clone(),
            consumed: false,
        }
    }

    /// Registers an existing `Sender<V>` under `key` and returns an RAII
    /// `SubscriptionGuard` that removes it on drop.
    pub fn subscribe_with_sender(&self, key: K, tx: async_channel::Sender<V>) -> SubscriptionGuard {
        let sub_id = NEXT_SUBSCRIPTION_ID.fetch_add(1, Ordering::Relaxed);
        {
            let mut state = self.inner.lock();
            state
                .subscribers
                .entry(key.clone())
                .or_default()
                .push((sub_id, tx));
        }

        let inner = self.inner.clone();
        SubscriptionGuard::new(move || {
            let mut state = inner.lock();
            if let Some(list) = state.subscribers.get_mut(&key) {
                list.retain(|(id, _)| *id != sub_id);
                if list.is_empty() {
                    state.subscribers.remove(&key);
                }
            }
        })
    }

    /// Creates a new unbounded channel, registers its `Sender` under `key`,
    /// and returns `(Receiver<V>, SubscriptionGuard)`. When the guard drops,
    /// the stored `Sender` is dropped so `rx.recv().await` terminates immediately.
    pub fn subscribe(&self, key: K) -> (async_channel::Receiver<V>, SubscriptionGuard) {
        let (tx, rx) = async_channel::unbounded();
        let guard = self.subscribe_with_sender(key, tx);
        (rx, guard)
    }

    /// Dispatches `value` to all active subscribers for `key`, automatically
    /// purging any closed channels, or buffers it into active pending captures
    /// if no live subscriber is registered yet.
    pub fn dispatch(&self, key: &K, value: V) {
        let mut state = self.inner.lock();
        let mut delivered = false;
        if let Some(list) = state.subscribers.get_mut(key) {
            list.retain(|(_, tx)| {
                if !tx.is_closed() && tx.try_send(value.clone()).is_ok() {
                    delivered = true;
                    true
                } else {
                    false
                }
            });
            if list.is_empty() {
                state.subscribers.remove(key);
            }
        }
        if !delivered && !state.captures.is_empty() {
            for buf in state.captures.values_mut() {
                if buf.len() < MAX_CAPTURE_EVENTS {
                    buf.push((key.clone(), value.clone()));
                }
            }
        }
    }

    /// Dispatches `value` once and removes all subscribers for `key` (used for
    /// terminal one-shot events like process `Exited`).
    pub fn dispatch_once(&self, key: &K, value: V) {
        let removed = self.inner.lock().subscribers.remove(key);
        if let Some(list) = removed {
            for (_, tx) in list {
                let _ = tx.try_send(value.clone());
            }
        }
    }

    /// Removes all subscribers for `key` (dropping their `Sender`s).
    pub fn remove_key(&self, key: &K) {
        self.inner.lock().subscribers.remove(key);
    }

    /// Returns a snapshot of keys that currently have at least one live subscriber.
    pub fn active_keys(&self) -> Vec<K> {
        let mut state = self.inner.lock();
        state.subscribers.retain(|_, list| {
            list.retain(|(_, tx)| !tx.is_closed());
            !list.is_empty()
        });
        state.subscribers.keys().cloned().collect()
    }

    #[cfg(test)]
    pub fn subscriber_count(&self, key: &K) -> usize {
        self.inner.lock().subscribers.get(key).map_or(0, Vec::len)
    }
}

/// Centralized D-Bus signal multiplexer and connection supervisor.
/// Maintains $O(1)$ session-bus match rules regardless of open pane count.
#[derive(Clone)]
pub struct AgentConnection {
    pub exited_router: SignalRouter<u32, i32>,
    pub fg_router: SignalRouter<u32, String>,
    pub claw_router: SignalRouter<String, ClawEngineEvent>,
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
                    // Reconcile snapshot on stream reconnect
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
                        // Daemon is unreachable (e.g. stopped via "Stop Agent"): clear
                        // volatile claims so the UI never treats dead sessions as active.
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

        // 2d. Detached PTY Sessions Supervisor (eliminates idle D-Bus polling in AppWindow)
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
                                && let Ok(sessions) = serde_json::from_str::<
                                    Vec<crate::DetachedSessionInfo>,
                                >(
                                    &args.sessions_json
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
                                && let Ok(notif) = serde_json::from_str::<
                                    boxxy_claw_protocol::DaemonNotification,
                                >(
                                    &args.notification_json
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
                    // Reconcile any processes that exited while the stream was reconnecting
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
        }
    }
}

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

        // Wait for the agent to claim its D-Bus name and respond if it is still starting up.
        let mut attempts = 0;
        let max_attempts = 120; // 3 seconds total (25ms intervals)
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
        if let Ok(token) = serde_json::from_str::<
            boxxy_claw_protocol::characters::StartupToken,
        >(&startup_token_json)
            && !token.telemetry_session_id.is_empty()
        {
            boxxy_telemetry::set_session_id(&token.telemetry_session_id);
        }

        // Seed the UI character cache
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

    pub async fn disconnect(&self) {
        // notify_client_disconnected removed in Phase 2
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

    /// Subscribes to exit notifications for `pid` via the centralized
    /// `AgentConnection` router. If the daemon reports that `pid` has already
    /// exited, the exit code is dispatched immediately.
    pub async fn subscribe_process_exit(
        &self,
        pid: u32,
    ) -> (async_channel::Receiver<i32>, SubscriptionGuard) {
        // Register in router *before* querying exit status so we cannot miss
        // an `Exited` signal emitted concurrently with the query.
        let (rx, guard) = self.connection.exited_router.subscribe(pid);
        if let Ok((true, exit_code)) = self.proxy.get_exit_status(pid).await {
            self.connection.fg_router.remove_key(&pid);
            self.connection.exited_router.dispatch_once(&pid, exit_code);
        }
        (rx, guard)
    }

    /// Subscribes to foreground process changes for `pid` via the centralized
    /// `AgentConnection` router.
    pub fn subscribe_foreground_process(
        &self,
        pid: u32,
    ) -> (async_channel::Receiver<String>, SubscriptionGuard) {
        self.connection.fg_router.subscribe(pid)
    }

    /// Claims a character for `pane_id` and routes its `ClawEngineEvent`s
    /// directly into the provided `event_tx` via `AgentConnection::claw_router`.
    /// Automatically recovers if the requested character was migrated, removed,
    /// or already claimed by another holder.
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

    pub fn subscribe_claw_session(
        &self,
        session_id: String,
        event_tx: async_channel::Sender<ClawEngineEvent>,
    ) -> SubscriptionGuard {
        self.connection
            .claw_router
            .subscribe_with_sender(session_id, event_tx)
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
        // Begin buffering unmatched ClawEvents before calling `reattach_holder_by_pid`
        // so immediate `Identity` / `RestoreHistory` hydration signals emitted by
        // `RebindPane` are never dropped even if they arrive before the RPC returns.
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

    pub fn proxy(&self) -> &AgentPtyProxy<'static> {
        &self.proxy
    }

    pub fn claw_proxy(&self) -> &AgentClawProxy<'static> {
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

    /// Returns the raw `DetachOutcome` code: 0=Terminated, 1=Detached,
    /// 2=StillViewed, 3=DetachedUnbuffered, u32::MAX=Unknown.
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

    /// Queries the daemon's Maintenance interface for `(dream_status_label, is_on_battery)`.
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

    /// Queries the daemon's Maintenance interface for live MCP server connection statuses
    /// `[(server_name, is_connected)]`.
    pub async fn get_mcp_statuses(&self) -> Result<Vec<(String, bool)>> {
        self.maintenance_proxy
            .get_mcp_statuses()
            .await
            .context("Agent get_mcp_statuses failed")
    }
}

/// Implementation of ClawEnvironment that forwards calls over D-Bus.
/// Used by scenarios or UI-side code that still needs to run Claw sessions locally.
pub struct DbusClawEnvironment {
    proxy: AgentClawProxy<'static>,
}

impl DbusClawEnvironment {
    pub fn new(proxy: AgentClawProxy<'static>) -> Self {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn signal_router_guard_drop_removes_subscriber_and_closes_receiver() {
        let router = SignalRouter::<u32, String>::new();
        let (rx, guard) = router.subscribe(1001);
        assert_eq!(router.subscriber_count(&1001), 1);

        router.dispatch(&1001, "nvim".to_string());
        assert_eq!(rx.recv().await.unwrap(), "nvim");

        // Dropping the guard must remove the subscriber and drop its Sender
        // so `rx.recv().await` immediately resolves with Err.
        drop(guard);
        assert_eq!(router.subscriber_count(&1001), 0);
        assert!(rx.recv().await.is_err());
    }

    #[tokio::test]
    async fn signal_router_purges_closed_receiver_on_dispatch() {
        let router = SignalRouter::<String, i32>::new();
        let (tx, rx) = async_channel::unbounded();
        let _guard = router.subscribe_with_sender("session-1".to_string(), tx);
        assert_eq!(router.subscriber_count(&"session-1".to_string()), 1);

        rx.close();
        router.dispatch(&"session-1".to_string(), 42);
        assert_eq!(router.subscriber_count(&"session-1".to_string()), 0);
    }

    #[tokio::test]
    async fn signal_router_dispatch_once_delivers_and_clears_key() {
        let router = SignalRouter::<u32, i32>::new();
        let (rx1, _g1) = router.subscribe(77);
        let (rx2, _g2) = router.subscribe(77);
        assert_eq!(router.subscriber_count(&77), 2);

        router.dispatch_once(&77, 0);
        assert_eq!(router.subscriber_count(&77), 0);
        assert_eq!(rx1.recv().await.unwrap(), 0);
        assert_eq!(rx2.recv().await.unwrap(), 0);
    }

    #[tokio::test]
    async fn signal_router_capture_replays_events_arriving_before_rpc_return() {
        let router = SignalRouter::<String, i32>::new();
        let capture = router.begin_capture();

        // Signals arrive while the D-Bus RPC is still in flight (before session_id is known)
        router.dispatch(&"sess-target".to_string(), 10);
        router.dispatch(&"sess-unrelated".to_string(), 99);
        router.dispatch(&"sess-target".to_string(), 20);

        let (tx, rx) = async_channel::unbounded();
        let _guard = capture.subscribe_with_sender("sess-target".to_string(), tx);

        // Subsequent live dispatch arrives in FIFO order right after the replayed events
        router.dispatch(&"sess-target".to_string(), 30);

        assert_eq!(rx.recv().await.unwrap(), 10);
        assert_eq!(rx.recv().await.unwrap(), 20);
        assert_eq!(rx.recv().await.unwrap(), 30);
    }
}
