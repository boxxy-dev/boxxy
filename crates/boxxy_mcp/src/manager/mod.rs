mod breaker;
pub mod cache_store;
#[cfg(test)]
mod tests;

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant, SystemTime};

use futures_util::future::join_all;
use log::{debug, error, info, warn};
use parking_lot::Mutex as SyncMutex;
use rmcp::RoleClient;
use rmcp::model::Tool as McpToolDefinition;
use rmcp::service::{MAX_CLIENT_CACHE_TTL, RunningService, ServiceError};
use tokio::sync::{Mutex as AsyncMutex, OnceCell, RwLock};

pub use self::breaker::CircuitBreakerOpenError;
use self::breaker::{CircuitBreakerState, PERMANENT_CONFIG_COOLDOWN, TRANSIENT_COOLDOWN};
use self::cache_store::{
    HydratedPayload, compute_config_fingerprint, current_epoch_ms, validate_and_parse_persisted,
};
pub use self::cache_store::{
    MAX_PERSISTED_DISCOVERY_AGE_MS, McpCatalogStore, PersistedToolList, server_config_fingerprint,
};
use crate::catalog::{McpCatalogPlan, ServerCatalogEntry, assemble_catalog_plan};
use crate::client::error::{
    format_service_error, is_anyhow_connection_refused, is_permanent_failure, is_session_expired,
    loggable_cause, parse_retry_after_ms,
};
use crate::client::handler::BoxxyClientHandler;
use crate::client::http::{is_loopback_http_url, probe_loopback_http_port};
use crate::config::{MIN_TIMEOUT_MS, McpServerConfig, McpTransport};
use crate::rig_bridge::tool::{DynamicMcpTool, McpToolObserver};

pub type McpClientWrapper = RunningService<RoleClient, BoxxyClientHandler>;

/// Callback invoked whenever background warm-connection or circuit-breaker transitions
/// alter the effective `[(server_name, is_available)]` set.
pub type McpStatusListener = Arc<dyn Fn(Vec<(String, bool)>) + Send + Sync>;

/// Grace period for `RunningService::close_with_timeout`: accommodates `rmcp 3.12`'s
/// 3s stdin-EOF wait + `SIGTERM` + 3s wait on Stdio and 5s `DELETE` cleanup on HTTP.
const GRACEFUL_CLOSE_TIMEOUT: Duration = Duration::from_secs(7);

#[derive(Debug, Clone)]
pub(super) struct CachedToolList {
    pub(super) tools: Vec<McpToolDefinition>,
    /// Optional expiration derived from `rmcp 3.12`'s merged `ttlMs` cache hint across pages
    /// (or remaining persisted staleness budget when hydrated from [`McpCatalogStore`]).
    /// `None` when a live server omitted `ttlMs` (stateful `2025-11-25` sessions that
    /// invalidate via `notifications/tools/list_changed`).
    pub(super) expires_at: Option<Instant>,
    /// `true` when loaded optimistically from [`McpCatalogStore`] prior to a live
    /// `tools/list` verification in the current daemon lifetime.
    pub(super) hydrated_from_store: bool,
}

impl CachedToolList {
    fn is_fresh(&self, now: Instant) -> bool {
        self.expires_at.is_none_or(|exp| now < exp)
    }
}

#[derive(Debug, Clone, Copy)]
struct CachedPlanStamp {
    fingerprint: u64,
    expires_at: Option<Instant>,
}

enum ToolFetchOutcome {
    Ready(Vec<McpToolDefinition>),
    AuthRequired(String),
    SessionClosed,
    Failed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct StdioBinaryStamp {
    pub(super) len: u64,
    pub(super) modified: Option<SystemTime>,
    #[cfg(unix)]
    pub(super) ino: u64,
}

impl StdioBinaryStamp {
    pub(super) fn probe(command: &str) -> Option<Self> {
        let trimmed = command.trim();
        if trimmed.is_empty() {
            return None;
        }
        let cmd = rmcp::transport::which_command(trimmed).ok()?;
        let meta = std::fs::metadata(cmd.as_std().get_program()).ok()?;
        Some(Self {
            len: meta.len(),
            modified: meta.modified().ok(),
            #[cfg(unix)]
            ino: {
                use std::os::unix::fs::MetadataExt;
                meta.ino()
            },
        })
    }
}

struct WarmRefreshGuard {
    manager: Weak<McpClientManager>,
    server_name: String,
}

impl Drop for WarmRefreshGuard {
    fn drop(&mut self) {
        if let Some(mgr) = self.manager.upgrade() {
            mgr.warm_refresh_in_flight.lock().remove(&self.server_name);
        }
    }
}

pub struct McpClientManager {
    self_weak: Weak<Self>,
    configs: RwLock<HashMap<String, McpServerConfig>>,
    active_clients: RwLock<HashMap<String, Arc<McpClientWrapper>>>,
    stdio_stamps: RwLock<HashMap<String, StdioBinaryStamp>>,
    tool_cache: RwLock<HashMap<String, CachedToolList>>,
    failed_servers: RwLock<HashMap<String, CircuitBreakerState>>,
    catalog_store: RwLock<Option<Arc<dyn McpCatalogStore>>>,
    status_listener: RwLock<Option<McpStatusListener>>,
    /// Per-server single-flight mutex preventing duplicate process spawns / HTTP handshakes
    /// when concurrent callers invoke `ensure_client` for the same disconnected server.
    connect_locks: SyncMutex<HashMap<String, Arc<AsyncMutex<()>>>>,
    /// Per-server single-flight mutex coalescing concurrent cold `tools/list` fetches.
    tool_fetch_locks: SyncMutex<HashMap<String, Arc<AsyncMutex<()>>>>,
    /// Tracks servers with an active background cold-start warm-connect/refresh task.
    warm_refresh_in_flight: SyncMutex<HashSet<String>>,
    /// Tracks servers that have completed at least one live `tools/list` check in this process
    /// lifetime so post-TTL refreshes always query the live server rather than re-hydrating SQLite.
    live_verified_servers: SyncMutex<HashSet<String>>,
    /// Monotonic per-server generation counter preventing an in-flight `list_all_tools`
    /// response from overwriting a concurrent `notifications/tools/list_changed` invalidation.
    cache_generations: SyncMutex<HashMap<String, u64>>,
    /// Lock-free-fast stamp of the most recently assembled [`McpCatalogPlan`], invalidated on
    /// `notifications/tools/list_changed`, session eviction, config changes, or `ttlMs` expiry.
    last_plan_stamp: SyncMutex<Option<CachedPlanStamp>>,
}

static MANAGER: OnceCell<Arc<McpClientManager>> = OnceCell::const_new();

pub async fn global_manager() -> Arc<McpClientManager> {
    MANAGER
        .get_or_init(|| async { McpClientManager::new() })
        .await
        .clone()
}

impl McpClientManager {
    #[must_use]
    pub fn new() -> Arc<Self> {
        Arc::new_cyclic(|weak| Self {
            self_weak: weak.clone(),
            configs: RwLock::new(HashMap::new()),
            active_clients: RwLock::new(HashMap::new()),
            stdio_stamps: RwLock::new(HashMap::new()),
            tool_cache: RwLock::new(HashMap::new()),
            failed_servers: RwLock::new(HashMap::new()),
            catalog_store: RwLock::new(None),
            status_listener: RwLock::new(None),
            connect_locks: SyncMutex::new(HashMap::new()),
            tool_fetch_locks: SyncMutex::new(HashMap::new()),
            warm_refresh_in_flight: SyncMutex::new(HashSet::new()),
            live_verified_servers: SyncMutex::new(HashSet::new()),
            cache_generations: SyncMutex::new(HashMap::new()),
            last_plan_stamp: SyncMutex::new(None),
        })
    }

    /// Attaches or replaces the optional persistent catalog store (e.g. `boxxy-db` SQLite cache).
    pub async fn set_catalog_store(&self, store: Option<Arc<dyn McpCatalogStore>>) {
        *self.catalog_store.write().await = store;
    }

    /// Registers or clears the callback notified when background warm-connection tasks alter
    /// server availability.
    pub async fn set_status_listener(&self, listener: Option<McpStatusListener>) {
        *self.status_listener.write().await = listener;
    }

    /// Registers `listener` only if no status listener is currently configured (allowing
    /// headless callers to bind a local cache updater without overriding a daemon D-Bus hook).
    pub async fn set_status_listener_if_unset(&self, listener: McpStatusListener) {
        let mut slot = self.status_listener.write().await;
        if slot.is_none() {
            *slot = Some(listener);
        }
    }

    async fn notify_status_listener(&self) {
        let listener = self.status_listener.read().await.clone();
        if let Some(cb) = listener {
            let statuses = self.cached_server_statuses().await;
            cb(statuses);
        }
    }

    /// Disconnects all active in-memory MCP sessions and clears volatile caches while
    /// preserving `configs` and the attached [`McpCatalogStore`] (used to simulate cold
    /// daemon restarts in integration tests).
    pub async fn drop_in_memory_sessions(&self) {
        self.clear_plan_stamp();
        self.live_verified_servers.lock().clear();
        self.failed_servers.write().await.clear();
        self.stdio_stamps.write().await.clear();
        self.tool_cache.write().await.clear();
        let clients: Vec<(String, Arc<McpClientWrapper>)> =
            self.active_clients.write().await.drain().collect();
        for (name, client) in clients {
            self.bump_generation(&name);
            Self::shutdown_client_gracefully(&name, client);
        }
    }

    /// Returns the most recent valid [`McpCatalogPlan`] fingerprint if no server's tool list
    /// has been invalidated, reconfigured, or expired since the plan was built.
    #[must_use]
    pub fn cached_plan_fingerprint(&self) -> Option<u64> {
        let stamp = (*self.last_plan_stamp.lock())?;
        if stamp.expires_at.is_some_and(|exp| Instant::now() >= exp) {
            return None;
        }
        Some(stamp.fingerprint)
    }

    fn clear_plan_stamp(&self) {
        *self.last_plan_stamp.lock() = None;
    }

    fn tighten_plan_stamp_expiry(&self, candidate_expiry: Option<Instant>) {
        let Some(exp) = candidate_expiry else {
            return;
        };
        let mut guard = self.last_plan_stamp.lock();
        if let Some(stamp) = guard.as_mut() {
            stamp.expires_at = Some(stamp.expires_at.map_or(exp, |cur| cur.min(exp)));
        }
    }

    fn generation_sum(&self) -> u64 {
        self.cache_generations
            .lock()
            .values()
            .fold(0u64, |acc, v| acc.wrapping_add(*v))
    }

    fn named_async_lock(
        table: &SyncMutex<HashMap<String, Arc<AsyncMutex<()>>>>,
        server_name: &str,
    ) -> Arc<AsyncMutex<()>> {
        let mut locks = table.lock();
        if let Some(existing) = locks.get(server_name) {
            return existing.clone();
        }
        let created = Arc::new(AsyncMutex::new(()));
        locks.insert(server_name.to_string(), created.clone());
        created
    }

    fn server_connect_lock(&self, server_name: &str) -> Arc<AsyncMutex<()>> {
        Self::named_async_lock(&self.connect_locks, server_name)
    }

    fn server_tool_fetch_lock(&self, server_name: &str) -> Arc<AsyncMutex<()>> {
        Self::named_async_lock(&self.tool_fetch_locks, server_name)
    }

    fn current_generation(&self, server_name: &str) -> u64 {
        self.cache_generations
            .lock()
            .get(server_name)
            .copied()
            .unwrap_or(0)
    }

    fn bump_generation(&self, server_name: &str) {
        let mut gens = self.cache_generations.lock();
        let entry = gens.entry(server_name.to_string()).or_insert(0);
        *entry = entry.wrapping_add(1);
        drop(gens);
        self.clear_plan_stamp();
    }

    async fn invalidate_persisted_cache(&self, server_name: &str) {
        let store = self.catalog_store.read().await.clone();
        if let Some(store) = store {
            store.invalidate(server_name).await;
        }
    }

    async fn persist_tools_to_store(
        &self,
        server_name: &str,
        tools: &[McpToolDefinition],
        bounded_ttl: Option<Duration>,
    ) {
        let Some(store) = self.catalog_store.read().await.clone() else {
            return;
        };
        let Some(cfg) = self.configs.read().await.get(server_name).cloned() else {
            return;
        };
        let stamp = match &cfg.transport {
            McpTransport::Stdio { command, .. } => {
                let recorded = self.stdio_stamps.read().await.get(server_name).cloned();
                recorded.or_else(|| StdioBinaryStamp::probe(command))
            }
            McpTransport::Http { .. } => None,
        };
        let Ok(tools_json) = serde_json::to_string(tools) else {
            return;
        };
        let fp = compute_config_fingerprint(&cfg, stamp.as_ref());
        let fetched_at_ms = current_epoch_ms();
        let expires_at_ms = bounded_ttl.map(|ttl| {
            let delta = i64::try_from(ttl.as_millis()).unwrap_or(i64::MAX);
            fetched_at_ms.saturating_add(delta)
        });
        store
            .save(
                server_name,
                &fp,
                PersistedToolList {
                    tools_json,
                    fetched_at_ms,
                    expires_at_ms,
                },
            )
            .await;
    }

    async fn evict_unverified_hydrated_cache(&self, server_name: &str) {
        let removed = {
            let mut cache = self.tool_cache.write().await;
            cache
                .get(server_name)
                .is_some_and(|entry| entry.hydrated_from_store)
                && cache.remove(server_name).is_some()
        };
        if removed {
            self.bump_generation(server_name);
        }
    }

    fn shutdown_client_gracefully(name: &str, client: Arc<McpClientWrapper>) {
        match Arc::try_unwrap(client) {
            Ok(mut owned_client) => {
                let server_name = name.to_string();
                tokio::spawn(async move {
                    if let Err(join_err) = owned_client
                        .close_with_timeout(GRACEFUL_CLOSE_TIMEOUT)
                        .await
                    {
                        debug!(
                            "MCP server '{server_name}' background task ended during close: {join_err}"
                        );
                    }
                });
            }
            Err(shared_client) => {
                // An in-flight `call_tool` temporarily holds a clone; cancel immediately so
                // the call aborts and `ChildWithCleanup::drop` reaps any child process.
                shared_client.cancellation_token().cancel();
            }
        }
    }

    /// Evicts `expected` from `active_clients` and invalidates its cached tools if and only if
    /// `expected` is still the registered client instance for `server_name`.
    pub(crate) async fn evict_if_same_client(
        &self,
        server_name: &str,
        expected: &Arc<McpClientWrapper>,
    ) -> bool {
        let evicted = {
            let mut clients = self.active_clients.write().await;
            if clients
                .get(server_name)
                .is_some_and(|cur| Arc::ptr_eq(cur, expected))
            {
                clients.remove(server_name)
            } else {
                None
            }
        };
        if let Some(dead) = evicted {
            self.bump_generation(server_name);
            self.tool_cache.write().await.remove(server_name);
            Self::shutdown_client_gracefully(server_name, dead);
            true
        } else {
            false
        }
    }

    async fn trip_permanent_breaker(
        &self,
        server_name: &str,
        client: &Arc<McpClientWrapper>,
        reason: String,
    ) {
        self.evict_if_same_client(server_name, client).await;
        self.invalidate_persisted_cache(server_name).await;
        self.failed_servers.write().await.insert(
            server_name.to_string(),
            CircuitBreakerState {
                tripped_at: Instant::now(),
                cooldown: PERMANENT_CONFIG_COOLDOWN,
                last_error: reason,
            },
        );
    }

    fn check_unchanged_stdio_stamp(
        server_name: &str,
        cfg: &McpServerConfig,
        recorded_stamps: &HashMap<String, StdioBinaryStamp>,
        failed_snapshot: &HashMap<String, CircuitBreakerState>,
        to_disconnect: &mut Vec<String>,
        to_reset_breaker: &mut Vec<String>,
        to_invalidate_store: &mut Vec<String>,
    ) {
        let McpTransport::Stdio { command, .. } = &cfg.transport else {
            return;
        };
        let live_stamp = StdioBinaryStamp::probe(command);
        if let Some(prev_stamp) = recorded_stamps.get(server_name) {
            if live_stamp.as_ref() != Some(prev_stamp) {
                to_disconnect.push(server_name.to_string());
                to_reset_breaker.push(server_name.to_string());
                to_invalidate_store.push(server_name.to_string());
            }
        } else if failed_snapshot.contains_key(server_name) && live_stamp.is_some() {
            // Binary was installed after an earlier PermanentConfigError.
            to_reset_breaker.push(server_name.to_string());
        }
    }

    /// Synchronizes the active server configurations with the user's preferences.
    ///
    /// Disconnects and invalidates cached tools for any server that was removed,
    /// disabled, or had its transport/timeout configuration modified.
    #[allow(clippy::too_many_lines)]
    pub async fn update_configs(&self, servers: Vec<McpServerConfig>) {
        let mut to_disconnect: Vec<String> = Vec::new();
        let mut to_reset_breaker: Vec<String> = Vec::new();
        let mut to_invalidate_store: Vec<String> = Vec::new();
        let mut removed_completely: Vec<String> = Vec::new();
        let mut catalog_policy_changed = false;

        {
            let mut configs = self.configs.write().await;
            let mut new_configs = HashMap::with_capacity(servers.len());

            for server in servers {
                if server.enabled {
                    new_configs.insert(server.name.clone(), server);
                }
            }

            let recorded_stamps = self.stdio_stamps.read().await;
            let failed_snapshot = self.failed_servers.read().await;

            for (old_name, old_cfg) in configs.iter() {
                match new_configs.get(old_name) {
                    None => {
                        to_disconnect.push(old_name.clone());
                        to_reset_breaker.push(old_name.clone());
                        to_invalidate_store.push(old_name.clone());
                        removed_completely.push(old_name.clone());
                        catalog_policy_changed = true;
                    }
                    Some(new_cfg) if !same_connection_config(old_cfg, new_cfg) => {
                        to_disconnect.push(old_name.clone());
                        to_reset_breaker.push(old_name.clone());
                        if old_cfg.transport != new_cfg.transport {
                            to_invalidate_store.push(old_name.clone());
                        }
                        catalog_policy_changed = true;
                    }
                    Some(same_conn_cfg) => {
                        if same_conn_cfg.always_inline != old_cfg.always_inline {
                            catalog_policy_changed = true;
                        }
                        Self::check_unchanged_stdio_stamp(
                            old_name,
                            same_conn_cfg,
                            &recorded_stamps,
                            &failed_snapshot,
                            &mut to_disconnect,
                            &mut to_reset_breaker,
                            &mut to_invalidate_store,
                        );
                    }
                }
            }
            drop(failed_snapshot);
            drop(recorded_stamps);

            for new_name in new_configs.keys() {
                if !configs.contains_key(new_name) {
                    to_reset_breaker.push(new_name.clone());
                    catalog_policy_changed = true;
                }
            }

            *configs = new_configs;
        }

        if catalog_policy_changed || !to_disconnect.is_empty() {
            self.clear_plan_stamp();
        }

        if !to_reset_breaker.is_empty() {
            let mut failed = self.failed_servers.write().await;
            for name in &to_reset_breaker {
                failed.remove(name);
            }
        }

        if !to_invalidate_store.is_empty() {
            for name in &to_invalidate_store {
                self.invalidate_persisted_cache(name).await;
            }
        }

        if to_disconnect.is_empty() {
            return;
        }

        for name in &to_disconnect {
            self.bump_generation(name);
            self.live_verified_servers.lock().remove(name);
        }

        if !removed_completely.is_empty() {
            for table in [&self.connect_locks, &self.tool_fetch_locks] {
                let mut locks = table.lock();
                for name in &removed_completely {
                    if locks
                        .get(name)
                        .is_some_and(|arc| Arc::strong_count(arc) == 1)
                    {
                        locks.remove(name);
                    }
                }
            }
        }

        {
            let mut stamps = self.stdio_stamps.write().await;
            for name in &to_disconnect {
                stamps.remove(name);
            }
        }

        {
            let mut cache = self.tool_cache.write().await;
            for name in &to_disconnect {
                cache.remove(name);
            }
        }

        let mut removed_clients = Vec::new();
        {
            let mut active_clients = self.active_clients.write().await;
            for name in to_disconnect {
                if let Some(client) = active_clients.remove(&name) {
                    removed_clients.push((name, client));
                }
            }
        }

        for (name, client) in removed_clients {
            info!("Disconnecting MCP server: {name}");
            Self::shutdown_client_gracefully(&name, client);
        }
    }

    /// Invalidates the local tool cache, persisted catalog store entry, and `rmcp`'s per-page
    /// response cache for a server.
    pub async fn invalidate_tool_cache(&self, server_name: &str) {
        self.bump_generation(server_name);
        self.tool_cache.write().await.remove(server_name);
        self.invalidate_persisted_cache(server_name).await;
        let client_opt = self.active_clients.read().await.get(server_name).cloned();
        if let Some(client) = client_opt {
            client.peer().clear_response_cache().await;
        }
    }

    /// Ensures a live client connection exists for `server_name`, coalescing concurrent
    /// callers onto a single connection attempt and reconnecting with exponential backoff
    /// if the previous session was closed or never started.
    ///
    /// # Errors
    ///
    /// Returns [`CircuitBreakerOpenError`] if the server is in cooldown, an error if
    /// `server_name` is unconfigured, or the underlying transport/initialization error.
    pub async fn ensure_client(&self, server_name: &str) -> anyhow::Result<Arc<McpClientWrapper>> {
        {
            let clients = self.active_clients.read().await;
            if let Some(client) = clients.get(server_name)
                && !client.is_closed()
                && !client.is_transport_closed()
            {
                return Ok(client.clone());
            }
        }

        // Single-flight gate per server name: prevents duplicate Stdio child spawns or
        // racing HTTP sessions when multiple panes or parallel tool calls hit a cold server.
        let connect_gate = self.server_connect_lock(server_name);
        let _connect_guard = connect_gate.lock().await;

        let stale_dead_client = {
            let mut clients = self.active_clients.write().await;
            if let Some(client) = clients.get(server_name) {
                if !client.is_closed() && !client.is_transport_closed() {
                    return Ok(client.clone());
                }
                clients.remove(server_name)
            } else {
                None
            }
        };

        if let Some(dead) = stale_dead_client {
            self.bump_generation(server_name);
            self.tool_cache.write().await.remove(server_name);
            Self::shutdown_client_gracefully(server_name, dead);
        }

        {
            let failed = self.failed_servers.read().await;
            if let Some(breaker) = failed.get(server_name)
                && let Some(open_err) = breaker.open_error(server_name)
            {
                return Err(anyhow::Error::new(open_err));
            }
        }

        let config = self
            .configs
            .read()
            .await
            .get(server_name)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("MCP server '{server_name}' is not configured"))?;

        self.connect_with_retries(server_name, &config).await
    }

    #[allow(clippy::too_many_lines)]
    async fn connect_with_retries(
        &self,
        server_name: &str,
        config: &McpServerConfig,
    ) -> anyhow::Result<Arc<McpClientWrapper>> {
        info!("MCP: Establishing connection to '{server_name}'...");

        let attempts = config.effective_attempts();
        let mut delay_ms = config.backoff.effective_initial_ms();
        let max_delay_ms = config.backoff.effective_max_ms();

        let mut last_err = None;
        let mut permanent_failure = false;

        for attempt in 1..=attempts {
            let handler = BoxxyClientHandler::new(server_name, self.self_weak.clone());
            let res = match &config.transport {
                McpTransport::Stdio { command, args, env } => {
                    crate::client::stdio::build_stdio_client(
                        handler,
                        command,
                        args,
                        env,
                        config.timeout_ms,
                    )
                    .await
                }
                McpTransport::Http { url, headers, .. } => {
                    crate::client::http::build_streamable_http_client(
                        handler,
                        url,
                        headers,
                        config.timeout_ms,
                    )
                    .await
                }
            };

            match res {
                Ok(client) => {
                    let client_arc = Arc::new(client);
                    if let McpTransport::Stdio { command, .. } = &config.transport
                        && let Some(stamp) = StdioBinaryStamp::probe(command)
                    {
                        self.stdio_stamps
                            .write()
                            .await
                            .insert(server_name.to_string(), stamp);
                    }
                    let has_hydrated_cache = self
                        .tool_cache
                        .read()
                        .await
                        .get(server_name)
                        .is_some_and(|c| c.hydrated_from_store);
                    if !has_hydrated_cache {
                        self.bump_generation(server_name);
                    }
                    self.failed_servers.write().await.remove(server_name);
                    self.active_clients
                        .write()
                        .await
                        .insert(server_name.to_string(), client_arc.clone());
                    return Ok(client_arc);
                }
                Err(e) => {
                    let is_perm = is_permanent_failure(&e);
                    let is_local_offline = matches!(
                        &config.transport,
                        McpTransport::Http { url, .. } if is_loopback_http_url(url)
                    ) && is_anyhow_connection_refused(&e);

                    let server_retry_ms = parse_retry_after_ms(&e, delay_ms, max_delay_ms);

                    let reason = loggable_cause(&e).unwrap_or_else(|| "no details".to_string());
                    last_err = Some(e);
                    if is_perm {
                        permanent_failure = true;
                        warn!(
                            "MCP connection to '{server_name}' failed with permanent configuration/auth error; skipping retries."
                        );
                        break;
                    }
                    if is_local_offline {
                        warn!(
                            "Local MCP server '{server_name}' is offline (Connection refused); skipping retry backoff."
                        );
                        break;
                    }
                    if attempt < attempts {
                        let wait_ms = server_retry_ms.unwrap_or(delay_ms);
                        warn!(
                            "MCP connection attempt {attempt}/{attempts} for '{server_name}' failed; retrying in {wait_ms}ms: {reason}"
                        );
                        tokio::time::sleep(Duration::from_millis(wait_ms)).await;
                        delay_ms = config.backoff.next_delay_ms(delay_ms);
                    }
                }
            }
        }

        let final_err = last_err
            .unwrap_or_else(|| anyhow::anyhow!("Failed to connect to MCP server '{server_name}'"));

        let cooldown = if permanent_failure {
            PERMANENT_CONFIG_COOLDOWN
        } else {
            TRANSIENT_COOLDOWN
        };
        self.failed_servers.write().await.insert(
            server_name.to_string(),
            CircuitBreakerState {
                tripped_at: Instant::now(),
                cooldown,
                last_error: final_err.to_string(),
            },
        );
        self.evict_unverified_hydrated_cache(server_name).await;
        if permanent_failure {
            self.invalidate_persisted_cache(server_name).await;
        }

        Err(final_err)
    }

    async fn read_fresh_cached_tools_state(
        &self,
        server_name: &str,
    ) -> Option<(Vec<McpToolDefinition>, bool)> {
        let now = Instant::now();
        let cache = self.tool_cache.read().await;
        cache
            .get(server_name)
            .filter(|entry| entry.is_fresh(now))
            .map(|entry| (entry.tools.clone(), entry.hydrated_from_store))
    }

    async fn read_fresh_verified_tools(&self, server_name: &str) -> Option<Vec<McpToolDefinition>> {
        let now = Instant::now();
        let cache = self.tool_cache.read().await;
        cache
            .get(server_name)
            .filter(|entry| !entry.hydrated_from_store && entry.is_fresh(now))
            .map(|entry| entry.tools.clone())
    }

    async fn inspect_active_client(&self, server_name: &str) -> Option<Arc<McpClientWrapper>> {
        {
            let clients = self.active_clients.read().await;
            match clients.get(server_name) {
                Some(client) if !client.is_closed() && !client.is_transport_closed() => {
                    return Some(client.clone());
                }
                None => return None,
                Some(_) => {}
            }
        }

        let stale_dead = {
            let mut clients = self.active_clients.write().await;
            if let Some(client) = clients.get(server_name) {
                if !client.is_closed() && !client.is_transport_closed() {
                    return Some(client.clone());
                }
                clients.remove(server_name)
            } else {
                None
            }
        };

        if let Some(dead) = stale_dead {
            self.bump_generation(server_name);
            self.tool_cache.write().await.remove(server_name);
            Self::shutdown_client_gracefully(server_name, dead);
        }
        None
    }

    async fn try_hydrate_from_store(
        &self,
        server_name: &str,
        cfg: &McpServerConfig,
    ) -> Option<CachedToolList> {
        let store = self.catalog_store.read().await.clone()?;

        if self
            .failed_servers
            .read()
            .await
            .get(server_name)
            .and_then(|b| b.open_error(server_name))
            .is_some()
        {
            return None;
        }

        let live_stamp = match &cfg.transport {
            McpTransport::Stdio { command, .. } => Some(StdioBinaryStamp::probe(command)?),
            McpTransport::Http { url, .. } => {
                if is_loopback_http_url(url) && !probe_loopback_http_port(url).await {
                    self.failed_servers
                        .write()
                        .await
                        .entry(server_name.to_string())
                        .or_insert_with(|| CircuitBreakerState {
                            tripped_at: Instant::now(),
                            cooldown: TRANSIENT_COOLDOWN,
                            last_error: "Connection refused".to_string(),
                        });
                    return None;
                }
                None
            }
        };

        let fp = compute_config_fingerprint(cfg, live_stamp.as_ref());
        let persisted = store.load(server_name, &fp).await?;

        match validate_and_parse_persisted(&persisted, current_epoch_ms()) {
            HydratedPayload::Valid {
                tools,
                remaining_ttl,
            } => {
                if let Some(stamp) = live_stamp {
                    self.stdio_stamps
                        .write()
                        .await
                        .insert(server_name.to_string(), stamp);
                }
                Some(CachedToolList {
                    tools,
                    expires_at: Instant::now().checked_add(remaining_ttl),
                    hydrated_from_store: true,
                })
            }
            HydratedPayload::Stale => {
                store.invalidate(server_name).await;
                None
            }
            HydratedPayload::Corrupt => {
                warn!("MCP: Purging corrupted persisted tool catalog for '{server_name}'");
                store.invalidate(server_name).await;
                None
            }
        }
    }

    fn spawn_background_warm_refresh(&self, server_name: &str) {
        let Some(manager) = self.self_weak.upgrade() else {
            return;
        };
        if !self
            .warm_refresh_in_flight
            .lock()
            .insert(server_name.to_string())
        {
            return;
        }

        let name = server_name.to_string();
        let guard = WarmRefreshGuard {
            manager: self.self_weak.clone(),
            server_name: name.clone(),
        };
        tokio::spawn(async move {
            let _guard = guard;
            manager.run_background_warm_refresh(&name).await;
        });
    }

    async fn run_background_warm_refresh(&self, server_name: &str) {
        if !self.configs.read().await.contains_key(server_name) {
            return;
        }

        let client = match self.ensure_client(server_name).await {
            Ok(c) => c,
            Err(e) => {
                if e.downcast_ref::<CircuitBreakerOpenError>().is_some() {
                    debug!("MCP warm refresh skipped for '{server_name}': {e}");
                } else {
                    warn!("MCP background warm connect failed for '{server_name}': {e}");
                }
                self.evict_unverified_hydrated_cache(server_name).await;
                self.notify_status_listener().await;
                return;
            }
        };

        let fetch_gate = self.server_tool_fetch_lock(server_name);
        let _fetch_guard = fetch_gate.lock().await;
        if self.read_fresh_verified_tools(server_name).await.is_some() {
            self.notify_status_listener().await;
            return;
        }

        if self
            .fetch_live_tools_with_reconnect(server_name, client)
            .await
            .is_none()
        {
            self.evict_unverified_hydrated_cache(server_name).await;
            self.invalidate_persisted_cache(server_name).await;
        }
        self.notify_status_listener().await;
    }

    /// Verifies TCP port liveness for loopback HTTP MCP servers (`127.0.0.1`, `[::1]`, `localhost`),
    /// evicting stopped live sessions or tripping/clearing transient circuit breakers in `< 0.5 ms`.
    /// Returns `false` when the server is a loopback HTTP endpoint whose port is closed.
    async fn reconcile_loopback_liveness(
        &self,
        server_name: &str,
        cfg: &McpServerConfig,
        already_live: bool,
    ) -> bool {
        let McpTransport::Http { url, .. } = &cfg.transport else {
            return true;
        };
        if !is_loopback_http_url(url) {
            return true;
        }

        let port_open = probe_loopback_http_port(url).await;
        if already_live && !port_open {
            info!("MCP: Local server '{server_name}' is no longer listening; disconnecting.");
            self.bump_generation(server_name);
            let removed = self.active_clients.write().await.remove(server_name);
            self.tool_cache.write().await.remove(server_name);
            if let Some(client) = removed {
                Self::shutdown_client_gracefully(server_name, client);
            }
            self.failed_servers.write().await.insert(
                server_name.to_string(),
                CircuitBreakerState {
                    tripped_at: Instant::now(),
                    cooldown: TRANSIENT_COOLDOWN,
                    last_error: "Local server stopped listening".to_string(),
                },
            );
            false
        } else if !already_live && port_open {
            self.failed_servers.write().await.remove(server_name);
            true
        } else if !already_live && !port_open {
            self.evict_unverified_hydrated_cache(server_name).await;
            self.failed_servers
                .write()
                .await
                .entry(server_name.to_string())
                .or_insert_with(|| CircuitBreakerState {
                    tripped_at: Instant::now(),
                    cooldown: TRANSIENT_COOLDOWN,
                    last_error: "Connection refused".to_string(),
                });
            false
        } else {
            true
        }
    }

    /// Returns the cached tools for a server.
    ///
    /// On cold startup (when no live client has listed tools yet), hydrates immediately from
    /// [`McpCatalogStore`] in `< 1 ms` after verifying local preconditions (circuit breaker,
    /// `Stdio` binary stamp on `PATH`, or loopback HTTP TCP port liveness) and spawns a
    /// background warm-connect task. Otherwise connects and fetches all tool pages via
    /// `list_all_tools_with_cache_hint()`.
    pub async fn get_tools(&self, server_name: &str) -> Option<Vec<McpToolDefinition>> {
        let cfg = self.configs.read().await.get(server_name).cloned()?;
        let mut live_client = self.inspect_active_client(server_name).await;

        if !self
            .reconcile_loopback_liveness(server_name, &cfg, live_client.is_some())
            .await
        {
            return None;
        }
        if live_client.is_none()
            && self
                .failed_servers
                .read()
                .await
                .get(server_name)
                .and_then(|b| b.open_error(server_name))
                .is_some()
        {
            return None;
        }

        if let Some((tools, hydrated_from_store)) =
            self.read_fresh_cached_tools_state(server_name).await
        {
            if hydrated_from_store {
                self.spawn_background_warm_refresh(server_name);
            }
            return Some(tools);
        }

        if self.catalog_store.read().await.is_some()
            && !self.live_verified_servers.lock().contains(server_name)
        {
            let fetch_gate = self.server_tool_fetch_lock(server_name);
            let fetch_guard = fetch_gate.lock().await;

            if let Some((tools, hydrated_from_store)) =
                self.read_fresh_cached_tools_state(server_name).await
            {
                if hydrated_from_store {
                    self.spawn_background_warm_refresh(server_name);
                }
                return Some(tools);
            }

            let gen_before = self.current_generation(server_name);
            if let Some(hydrated_entry) = self.try_hydrate_from_store(server_name, &cfg).await
                && self.current_generation(server_name) == gen_before
                && self.configs.read().await.contains_key(server_name)
            {
                let tools = hydrated_entry.tools.clone();
                self.tool_cache
                    .write()
                    .await
                    .insert(server_name.to_string(), hydrated_entry);
                drop(fetch_guard);
                self.spawn_background_warm_refresh(server_name);
                return Some(tools);
            }
        }

        let client = match live_client.take() {
            Some(c) => c,
            None => match self.ensure_client(server_name).await {
                Ok(c) => c,
                Err(e) => {
                    if e.downcast_ref::<CircuitBreakerOpenError>().is_some() {
                        debug!("{e}");
                    } else {
                        error!("Failed to connect to MCP server '{server_name}': {e}");
                    }
                    return None;
                }
            },
        };

        if let Some(tools) = self.read_fresh_verified_tools(server_name).await {
            return Some(tools);
        }

        let fetch_gate = self.server_tool_fetch_lock(server_name);
        let _fetch_guard = fetch_gate.lock().await;

        if let Some(tools) = self.read_fresh_verified_tools(server_name).await {
            return Some(tools);
        }

        self.fetch_live_tools_with_reconnect(server_name, client)
            .await
    }

    async fn fetch_live_tools_with_reconnect(
        &self,
        server_name: &str,
        client: Arc<McpClientWrapper>,
    ) -> Option<Vec<McpToolDefinition>> {
        match self.fetch_tools_once(server_name, &client).await {
            ToolFetchOutcome::Ready(tools) => Some(tools),
            ToolFetchOutcome::AuthRequired(reason) => {
                warn!(
                    "MCP server '{server_name}' rejected tools/list with authorization challenge; entering cooldown."
                );
                self.trip_permanent_breaker(server_name, &client, reason)
                    .await;
                None
            }
            ToolFetchOutcome::SessionClosed => {
                info!(
                    "MCP session for '{server_name}' closed before tools/list completed; reconnecting once..."
                );
                self.evict_if_same_client(server_name, &client).await;
                let reconnected = match self.ensure_client(server_name).await {
                    Ok(c) => c,
                    Err(e) => {
                        error!("Failed to reconnect to MCP server '{server_name}': {e}");
                        return None;
                    }
                };
                match self.fetch_tools_once(server_name, &reconnected).await {
                    ToolFetchOutcome::Ready(tools) => Some(tools),
                    ToolFetchOutcome::AuthRequired(reason) => {
                        self.trip_permanent_breaker(server_name, &reconnected, reason)
                            .await;
                        None
                    }
                    ToolFetchOutcome::SessionClosed | ToolFetchOutcome::Failed => None,
                }
            }
            ToolFetchOutcome::Failed => None,
        }
    }

    #[allow(clippy::too_many_lines)]
    async fn fetch_tools_once(
        &self,
        server_name: &str,
        client: &Arc<McpClientWrapper>,
    ) -> ToolFetchOutcome {
        let start_gen = self.current_generation(server_name);

        // Do not send `tools/list` to an MCP server whose handshake declared no tools capability.
        if client
            .peer_info()
            .is_some_and(|info| info.capabilities.tools.is_none())
        {
            self.live_verified_servers
                .lock()
                .insert(server_name.to_string());
            let empty_tools = Vec::new();
            if self
                .commit_tools_if_current(
                    server_name,
                    client,
                    start_gen,
                    CachedToolList {
                        tools: empty_tools.clone(),
                        expires_at: None,
                        hydrated_from_store: false,
                    },
                )
                .await
            {
                self.persist_tools_to_store(server_name, &empty_tools, None)
                    .await;
            }
            return ToolFetchOutcome::Ready(empty_tools);
        }

        let timeout = self.configs.read().await.get(server_name).map_or_else(
            || Duration::from_millis(60_000),
            McpServerConfig::effective_timeout,
        );

        let merged =
            match tokio::time::timeout(timeout, client.list_all_tools_with_cache_hint()).await {
                Ok(Ok(merged)) => {
                    self.live_verified_servers
                        .lock()
                        .insert(server_name.to_string());
                    merged
                }
                Ok(Err(e)) => {
                    let formatted = format_service_error(&e);
                    if e.is_authorization_required() {
                        self.live_verified_servers
                            .lock()
                            .insert(server_name.to_string());
                        error!("Failed to list tools for MCP server '{server_name}': {formatted}");
                        return ToolFetchOutcome::AuthRequired(formatted);
                    }
                    if matches!(e, ServiceError::TransportClosed)
                        || is_session_expired(&e)
                        || client.is_closed()
                        || client.is_transport_closed()
                    {
                        return ToolFetchOutcome::SessionClosed;
                    }
                    error!("Failed to list tools for MCP server '{server_name}': {formatted}");
                    return ToolFetchOutcome::Failed;
                }
                Err(_) => {
                    error!(
                        "Timed out after {}ms listing tools for MCP server '{server_name}'",
                        timeout.as_millis()
                    );
                    return ToolFetchOutcome::Failed;
                }
            };

        // Honor SEP-2549 merged cache hints across paginated `tools/list` responses:
        // - `Some(0)`: server explicitly forbids caching (dynamic tool catalog) — never persisted.
        // - `Some(ms)`: cache up to the earliest page expiry, bounded by `MAX_CLIENT_CACHE_TTL`.
        // - `None`: server omitted `ttlMs` (legacy stateful session); cache until `list_changed`.
        match merged.ttl_ms {
            Some(0) => {
                if self.current_generation(server_name) == start_gen {
                    self.tool_cache.write().await.remove(server_name);
                    self.clear_plan_stamp();
                    self.invalidate_persisted_cache(server_name).await;
                }
            }
            Some(ms) => {
                let bounded_ttl = Duration::from_millis(ms).min(MAX_CLIENT_CACHE_TTL);
                let expires_at = Instant::now().checked_add(bounded_ttl);
                if self
                    .commit_tools_if_current(
                        server_name,
                        client,
                        start_gen,
                        CachedToolList {
                            tools: merged.items.clone(),
                            expires_at,
                            hydrated_from_store: false,
                        },
                    )
                    .await
                {
                    self.persist_tools_to_store(server_name, &merged.items, Some(bounded_ttl))
                        .await;
                }
            }
            None => {
                if self
                    .commit_tools_if_current(
                        server_name,
                        client,
                        start_gen,
                        CachedToolList {
                            tools: merged.items.clone(),
                            expires_at: None,
                            hydrated_from_store: false,
                        },
                    )
                    .await
                {
                    self.persist_tools_to_store(server_name, &merged.items, None)
                        .await;
                }
            }
        }

        ToolFetchOutcome::Ready(merged.items)
    }

    async fn commit_tools_if_current(
        &self,
        server_name: &str,
        client: &Arc<McpClientWrapper>,
        expected_gen: u64,
        entry: CachedToolList,
    ) -> bool {
        let still_same_client = self
            .active_clients
            .read()
            .await
            .get(server_name)
            .is_some_and(|cur| Arc::ptr_eq(cur, client));
        if !still_same_client {
            return false;
        }

        if self.current_generation(server_name) == expected_gen {
            let new_expiry = entry.expires_at;
            let mut cache = self.tool_cache.write().await;
            let tools_unchanged = cache
                .get(server_name)
                .is_some_and(|prev| prev.tools == entry.tools);
            cache.insert(server_name.to_string(), entry);
            drop(cache);

            if tools_unchanged {
                self.tighten_plan_stamp_expiry(new_expiry);
            } else {
                self.clear_plan_stamp();
            }
            true
        } else {
            debug!(
                "MCP: Skipping stale tool-list cache commit for '{server_name}' after concurrent invalidation"
            );
            false
        }
    }

    /// Returns `[(server_name, is_available)]` sorted alphabetically from in-memory connection
    /// and hydrated catalog state without spawning child processes or blocking on remote I/O.
    pub async fn cached_server_statuses(&self) -> Vec<(String, bool)> {
        let mut names: Vec<String> = self.configs.read().await.keys().cloned().collect();
        if names.is_empty() {
            return Vec::new();
        }
        names.sort();

        let now = Instant::now();
        let clients = self.active_clients.read().await;
        let cache = self.tool_cache.read().await;
        let failed = self.failed_servers.read().await;

        names
            .into_iter()
            .map(|name| {
                let is_live = clients
                    .get(&name)
                    .is_some_and(|c| !c.is_closed() && !c.is_transport_closed());
                let has_open_breaker = failed
                    .get(&name)
                    .and_then(|b| b.open_error(&name))
                    .is_some();
                let has_fresh_cache = cache.get(&name).is_some_and(|c| c.is_fresh(now));
                let available = is_live || (has_fresh_cache && !has_open_breaker);
                (name, available)
            })
            .collect()
    }

    async fn check_single_server_status(
        &self,
        name: String,
        cfg: McpServerConfig,
    ) -> (String, bool) {
        let already_live = self
            .active_clients
            .read()
            .await
            .get(&name)
            .is_some_and(|c| !c.is_closed() && !c.is_transport_closed());

        if !self
            .reconcile_loopback_liveness(&name, &cfg, already_live)
            .await
        {
            return (name, false);
        }

        if already_live {
            return (name, true);
        }
        let connected = self.ensure_client(&name).await.is_ok();
        (name, connected)
    }

    /// Returns `[(server_name, is_connected)]` sorted alphabetically for all enabled MCP servers,
    /// probing all configured servers concurrently.
    pub async fn get_server_statuses(&self) -> Vec<(String, bool)> {
        let mut entries: Vec<(String, McpServerConfig)> = self
            .configs
            .read()
            .await
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();

        if entries.is_empty() {
            return Vec::new();
        }
        entries.sort_by(|a, b| a.0.cmp(&b.0));

        join_all(
            entries
                .into_iter()
                .map(|(name, cfg)| self.check_single_server_status(name, cfg)),
        )
        .await
    }

    /// Returns `[(server_name, last_error)]` sorted alphabetically for any currently enabled
    /// MCP server that tripped a permanent configuration or authorization circuit-breaker fault
    /// (excluding offline loopback servers and transient network timeouts).
    pub async fn permanent_failures(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = {
            let configs = self.configs.read().await;
            let failed = self.failed_servers.read().await;
            failed
                .iter()
                .filter(|(name, state)| {
                    state.cooldown == PERMANENT_CONFIG_COOLDOWN && configs.contains_key(*name)
                })
                .map(|(name, state)| (name.clone(), state.last_error.clone()))
                .collect()
        };
        out.sort_by(|a, b| a.0.cmp(&b.0));
        out
    }

    /// Fetches the current model-visible tool catalog across all enabled MCP servers concurrently,
    /// sorted alphabetically by `server_name` for deterministic prompt prefix caching.
    pub async fn catalog_snapshot(&self) -> Vec<ServerCatalogEntry> {
        let mut server_configs: Vec<(String, u64, bool)> = self
            .configs
            .read()
            .await
            .values()
            .map(|c| {
                (
                    c.name.clone(),
                    c.timeout_ms.max(MIN_TIMEOUT_MS),
                    c.always_inline,
                )
            })
            .collect();

        if server_configs.is_empty() {
            return Vec::new();
        }
        server_configs.sort_by(|a, b| a.0.cmp(&b.0));

        let fetched = join_all(server_configs.into_iter().map(
            |(name, timeout_ms, always_inline)| async move {
                let tools = self.get_tools(&name).await;
                (name, timeout_ms, always_inline, tools)
            },
        ))
        .await;

        let client_weaks: HashMap<String, Weak<McpClientWrapper>> = self
            .active_clients
            .read()
            .await
            .iter()
            .map(|(k, v)| (k.clone(), Arc::downgrade(v)))
            .collect();
        let mut entries = Vec::with_capacity(fetched.len());

        for (name, timeout_ms, always_inline, tools_opt) in fetched {
            let Some(raw_tools) = tools_opt else {
                continue;
            };
            // Cold-hydrated catalogs may not have a live `active_clients` entry yet; `Weak::new()`
            // delegates on-demand connection to `McpClientManager::ensure_client` when invoked.
            let fallback_client = client_weaks.get(&name).cloned().unwrap_or_default();
            entries.push(ServerCatalogEntry::from_raw_tools(
                name,
                timeout_ms,
                always_inline,
                fallback_client,
                raw_tools,
            ));
        }

        entries
    }

    /// Assembles the adaptive inline/deferred [`McpCatalogPlan`] across all enabled MCP servers
    /// and updates the cached catalog fingerprint when all connected catalogs are cacheable.
    pub async fn build_catalog_plan(
        &self,
        observer: Option<Arc<dyn McpToolObserver>>,
    ) -> McpCatalogPlan {
        let Some(manager_arc) = self.self_weak.upgrade() else {
            return assemble_catalog_plan(&[], Self::new(), observer);
        };

        let gen_before = self.generation_sum();
        let snapshot = self.catalog_snapshot().await;
        let plan = assemble_catalog_plan(&snapshot, manager_arc, observer);

        let cache_summary = {
            let cache = self.tool_cache.read().await;
            let mut all_cached = true;
            let mut earliest_expiry: Option<Instant> = None;
            for srv in &snapshot {
                let Some(cached_entry) = cache.get(&srv.server_name) else {
                    // Server returned SEP-2549 `ttlMs: 0` (uncacheable dynamic catalog) or was evicted.
                    all_cached = false;
                    break;
                };
                if let Some(exp) = cached_entry.expires_at {
                    earliest_expiry = Some(earliest_expiry.map_or(exp, |cur| cur.min(exp)));
                }
            }
            drop(cache);
            all_cached.then_some(earliest_expiry)
        };

        if let Some(expires_at) = cache_summary
            && self.generation_sum() == gen_before
        {
            *self.last_plan_stamp.lock() = Some(CachedPlanStamp {
                fingerprint: plan.fingerprint,
                expires_at,
            });
        } else {
            self.clear_plan_stamp();
        }

        plan
    }

    /// Builds `rig::tool::DynamicTool` instances for all enabled MCP servers concurrently
    /// while preserving deterministic `(server_name, tool)` ordering for LLM prompt prefix caching.
    ///
    /// Pass `observer` so MCP tool invocations report start/result events to the
    /// Claw indicator badge, read-only sidebar debug log, and telemetry.
    pub async fn build_rig_tools(
        &self,
        observer: Option<Arc<dyn McpToolObserver>>,
    ) -> Vec<rig::tool::DynamicTool> {
        let snapshot = self.catalog_snapshot().await;
        if snapshot.is_empty() {
            return Vec::new();
        }

        let mut rig_tools: Vec<rig::tool::DynamicTool> = Vec::new();
        let mut seen_names = HashSet::new();
        let manager_arc = self.self_weak.upgrade();

        for server in snapshot {
            for entry in server.tools {
                if !seen_names.insert(entry.normalized_name.clone()) {
                    warn!(
                        "MCP: Skipping duplicate tool name '{}' from server '{}'",
                        entry.normalized_name, server.server_name
                    );
                    continue;
                }
                let dynamic_tool = DynamicMcpTool {
                    manager: manager_arc.clone(),
                    fallback_client: server.fallback_client.clone(),
                    mcp_tool: entry.mcp_tool,
                    server_name: server.server_name.clone(),
                    timeout_ms: server.timeout_ms,
                    observer: observer.clone(),
                };
                if let Some(tool) =
                    dynamic_tool.to_dynamic_tool_with_schema(entry.translated_schema)
                {
                    rig_tools.push(tool);
                }
            }
        }

        rig_tools
    }

    #[cfg(test)]
    pub(crate) async fn inject_test_client(
        &self,
        config: McpServerConfig,
        client: Arc<McpClientWrapper>,
    ) {
        let name = config.name.clone();
        self.configs.write().await.insert(name.clone(), config);
        self.active_clients.write().await.insert(name, client);
        self.clear_plan_stamp();
    }
}

fn same_connection_config(left: &McpServerConfig, right: &McpServerConfig) -> bool {
    left.name == right.name
        && left.transport == right.transport
        && left.enabled == right.enabled
        && left.timeout_ms == right.timeout_ms
        && left.max_retries == right.max_retries
        && left.backoff == right.backoff
}
