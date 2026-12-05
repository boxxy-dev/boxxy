//! Daemon-side driver for the Dream Cycle.
//!
//! Wraps `boxxy_claw::memories::DreamOrchestrator` (which owns the
//! three-phase LLM consolidation) and adds the daemon-side safety
//! envelope:
//!   * pause while on battery so we don't drain power for consolidation,
//!   * pause while a UI is attached (ghost mode) so token spend happens
//!     when the user isn't actively interacting,
//!   * honour the `enable_auto_dreaming` setting,
//!   * an initial 10-second warm-up so the UI renders before we start
//!     grinding,
//!   * exponential backoff on consecutive LLM failures.
//!
//! A record of what's happening at any given moment is exposed via
//! `DreamStatus` so `MaintenanceSubsystem::get_maintenance_status()`
//! stops being a stub.

use std::sync::Arc;
use std::time::Duration;
use tokio::sync::{Mutex, RwLock, watch};

use boxxy_claw_protocol::{
    DaemonNotification, DaemonNotificationLevel, DaemonNotificationTarget,
};
use zbus::Connection;

const DREAM_CONFIG_FAULT_KEY: &str = "dreaming:config-fault";

/// Classifies non-transient credential, authorization, or missing-model failures in the
/// Dream Cycle while ignoring transient network blips, rate limits (`429`), and JSON parse retries.
fn classify_permanent_dream_error(err_msg: &str) -> Option<String> {
    let lower = err_msg.to_ascii_lowercase();
    if lower.contains("429")
        || lower.contains("rate limit")
        || lower.contains("timed out")
        || lower.contains("timeout")
        || lower.contains("json parse")
        || lower.contains("connection reset")
    {
        return None;
    }

    if lower.contains("401")
        || lower.contains("unauthorized")
        || lower.contains("invalid api key")
        || lower.contains("api key not valid")
        || lower.contains("invalid_api_key")
        || lower.contains("authentication")
        || lower.contains("missing api key")
    {
        return Some(
            "Authentication failed for the configured Dreams model. Check your API key or model selection."
                .to_string(),
        );
    }
    if lower.contains("403") || lower.contains("permission_denied") || lower.contains("forbidden") {
        return Some(
            "Access denied (403) for the configured Dreams model. Check permissions or select another model."
                .to_string(),
        );
    }
    if lower.contains("model_not_found")
        || lower.contains("model not found")
        || lower.contains("does not exist")
        || lower.contains("no model configured")
    {
        return Some(
            "The configured Dreams model is unavailable. Select a valid Dreams model."
                .to_string(),
        );
    }
    None
}

/// One of these snapshots what the daemon is currently doing with its
/// spare cycles. `MaintenanceSubsystem` just formats this into a string.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum DreamStatus {
    /// Nobody has asked us to dream yet (or the 10 s warm-up is still
    /// running).
    #[default]
    Idle,
    /// Feature disabled in Preferences.
    Disabled,
    /// UPower says we're on battery; standing down until AC.
    PausedOnBattery,
    /// A UI is attached; we'd rather stay out of the way.
    PausedUIAttached,
    /// LLM call in flight: extracting facts + patterns from interactions.
    Running,
}

impl DreamStatus {
    pub fn label(&self) -> &'static str {
        match self {
            DreamStatus::Idle => "idle",
            DreamStatus::Disabled => "disabled",
            DreamStatus::PausedOnBattery => "paused_on_battery",
            DreamStatus::PausedUIAttached => "paused_ui_attached",
            DreamStatus::Running => "running",
        }
    }
}

/// Shared, cheap-to-clone status cell.
#[derive(Clone, Default)]
pub struct DreamStatusCell {
    inner: Arc<RwLock<DreamStatus>>,
}

impl DreamStatusCell {
    pub fn new(initial: DreamStatus) -> Self {
        Self {
            inner: Arc::new(RwLock::new(initial)),
        }
    }

    pub async fn get(&self) -> DreamStatus {
        *self.inner.read().await
    }

    pub async fn set(&self, s: DreamStatus) {
        *self.inner.write().await = s;
    }
}

/// Lifecycle handle for the dedicated `boxxy-dream` OS thread.
///
/// Because `boxxy-dream` drives async work via `Handle::block_on` on a dedicated
/// niced OS thread rather than `tokio::spawn`, dropping the daemon's Tokio
/// `Runtime` while `boxxy-dream` is still parked on a timer wakes that timer
/// against a shutting-down runtime and panics (`A Tokio 1.x context was found,
/// but it is being shutdown`). [`DreamTaskHandle::shutdown`] cancels the root
/// future and joins the OS thread while the runtime is still alive.
pub struct DreamTaskHandle {
    shutdown_tx: watch::Sender<bool>,
    join_handle: Option<std::thread::JoinHandle<()>>,
}

impl DreamTaskHandle {
    /// Signals the `boxxy-dream` loop to stop immediately and awaits OS thread
    /// exit via `spawn_blocking` before the daemon drops its Tokio runtime.
    pub async fn shutdown(mut self) {
        let _ = self.shutdown_tx.send_replace(true);
        if let Some(join_handle) = self.join_handle.take() {
            let _ = tokio::task::spawn_blocking(move || {
                let _ = join_handle.join();
            })
            .await;
        }
    }
}

impl Drop for DreamTaskHandle {
    fn drop(&mut self) {
        let _ = self.shutdown_tx.send_replace(true);
    }
}

async fn wait_for_shutdown(shutdown_rx: &mut watch::Receiver<bool>) {
    // Resolves immediately if `true` was already sent or `shutdown_tx` was dropped.
    let _ = shutdown_rx.wait_for(|&stop| stop).await;
}

fn spawn_niced_dream_thread<F, Fut>(task_fn: F) -> DreamTaskHandle
where
    F: FnOnce() -> Fut + Send + 'static,
    Fut: std::future::Future<Output = ()>,
{
    let (shutdown_tx, mut shutdown_rx) = watch::channel(false);
    let handle = tokio::runtime::Handle::current();

    // Run the dreaming loop on a dedicated OS thread niced down to
    // `MAINTENANCE_NICE` (19). Using `Handle::block_on` keeps the root future
    // pinned to this low-priority thread so we never nice down the shared
    // `boxxy-agent-worker` threads that serve latency-critical PTYs and D-Bus.
    let join_handle = std::thread::Builder::new()
        .name("boxxy-dream".to_string())
        .spawn(move || {
            if *shutdown_rx.borrow() {
                return;
            }
            if let Err(e) =
                super::priority::set_current_thread_nice(super::priority::MAINTENANCE_NICE)
            {
                log::warn!("dreaming: failed to set thread nice level: {e}");
            }
            if *shutdown_rx.borrow() {
                return;
            }

            let fut = task_fn();
            handle.block_on(async move {
                tokio::select! {
                    biased;
                    () = wait_for_shutdown(&mut shutdown_rx) => {}
                    () = fut => {}
                }
            });
        })
        .ok();

    if join_handle.is_none() {
        log::warn!("dreaming: failed to spawn boxxy-dream OS thread");
    }

    DreamTaskHandle {
        shutdown_tx,
        join_handle,
    }
}

/// Spawns the daemon's dreaming task. `status` is shared with
/// `DaemonCore` + `MaintenanceSubsystem` so the D-Bus interface can
/// read what we're doing in real time.
///
/// The task:
///   1. Sets its OS thread's nice level to `MAINTENANCE_NICE`.
///   2. Sleeps 10 s so the UI finishes its first paint.
///   3. Waits for ghost mode + AC + setting-enabled (checked each
///      minute) before running a cycle. After each cycle, sleeps 15
///      minutes before considering another one.
#[must_use]
pub fn spawn_with_status(core: &super::DaemonCore, conn: Connection) -> DreamTaskHandle {
    let power = core.power.clone();
    let ghost = core.ghost.clone();
    let status_task = core.dream_status.clone();
    let db = core.db.clone();
    let api_keys = core.state.api_keys.clone();
    let ollama_url = core.state.ollama_url.clone();
    let notifications = core.notifications.clone();

    spawn_niced_dream_thread(move || async move {
        let loop_fut = async {
            // Initial warm-up: give GTK + window-mapping 10 s of quiet.
            tokio::time::sleep(Duration::from_secs(10)).await;

            // Poll-then-run loop. `tokio::time::interval` ticks on a fixed
            // cadence; we just check whether conditions are right.
            let mut tick = tokio::time::interval(Duration::from_secs(60));
            // First tick fires immediately — skip it so we respect the 10 s
            // warm-up we just did.
            tick.tick().await;

            let mut consecutive_failures: u32 = 0;

            loop {
                tick.tick().await;

                let settings = boxxy_preferences::Settings::load();
                if !settings.enable_auto_dreaming {
                    notifications.clear_fault(DREAM_CONFIG_FAULT_KEY);
                    status_task.set(DreamStatus::Disabled).await;
                    continue;
                }
                if power.is_on_battery() {
                    status_task.set(DreamStatus::PausedOnBattery).await;
                    continue;
                }
                let has_owned_companion = boxxy_claw_protocol::characters::CLAIMS_CACHE
                    .load()
                    .iter()
                    .any(|c| !c.owner_bus_name.is_empty());
                if !ghost.is_ghost() || has_owned_companion {
                    // UI or external companion chat is attached; let the user type
                    // without a background LLM call stealing tokens.
                    status_task.set(DreamStatus::PausedUIAttached).await;
                    continue;
                }

                status_task.set(DreamStatus::Running).await;
                let ipc_keys = api_keys.read().await.clone();
                let ipc_ollama = ollama_url.read().await.clone();
                match run_one_cycle(&db, &settings, &ipc_keys, &ipc_ollama).await {
                    Ok(()) => {
                        consecutive_failures = 0;
                        notifications.clear_fault(DREAM_CONFIG_FAULT_KEY);
                        status_task.set(DreamStatus::Idle).await;
                        // Don't re-run immediately; give the kernel/LLM budget a
                        // break even if nothing else changes.
                        tokio::time::sleep(Duration::from_secs(15 * 60)).await;
                    }
                    Err(e) => {
                        consecutive_failures = consecutive_failures.saturating_add(1);
                        let backoff_secs = (60u64 << consecutive_failures.min(4)).min(15 * 60);
                        let err_str = format!("{e:#}");
                        log::warn!(
                            "dreaming: cycle failed (attempt {}, backing off {}s): {}",
                            consecutive_failures,
                            backoff_secs,
                            err_str
                        );
                        if let Some(summary) = classify_permanent_dream_error(&err_str) {
                            let notif = DaemonNotification::new(
                                DREAM_CONFIG_FAULT_KEY,
                                DaemonNotificationLevel::Warning,
                                "Dreams Model Error",
                                summary,
                            )
                            .with_action(
                                "Select Models",
                                DaemonNotificationTarget::OpenModelSelection {
                                    character_id: None,
                                },
                            );
                            notifications
                                .notify_fault(Some(&conn), ghost.is_ghost(), notif)
                                .await;
                        }
                        status_task.set(DreamStatus::Idle).await;
                        tokio::time::sleep(Duration::from_secs(backoff_secs)).await;
                    }
                }
            }
        };

        tokio::select! {
            biased;
            () = conn.closed() => {}
            () = loop_fut => {}
        }
    })
}

async fn run_one_cycle(
    db: &boxxy_db::Db,
    settings: &boxxy_preferences::Settings,
    ipc_keys: &std::collections::HashMap<String, String>,
    ipc_ollama: &str,
) -> anyhow::Result<()> {
    // Reuse the daemon's shared SQLite connection pool instead of opening and
    // migrating a brand-new pool on every Dream Cycle.
    let db_arc = Arc::new(Mutex::new(Some(db.clone())));

    // Merge disk/env keys with any non-empty keys pushed to the daemon over IPC (`UpdateCredentials`).
    let creds =
        boxxy_claw::engine::agent_config::merge_session_credentials(settings, ipc_keys, ipc_ollama);

    let model = settings.effective_memory_model();

    let orchestrator = boxxy_claw::memories::DreamOrchestrator::new(db_arc, creds, model);
    orchestrator.run_cycle().await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_labels_are_stable() {
        assert_eq!(DreamStatus::Idle.label(), "idle");
        assert_eq!(DreamStatus::Running.label(), "running");
        assert_eq!(DreamStatus::PausedOnBattery.label(), "paused_on_battery");
    }

    #[tokio::test]
    async fn status_cell_read_back_roundtrip() {
        let cell = DreamStatusCell::default();
        assert_eq!(cell.get().await, DreamStatus::Idle);
        cell.set(DreamStatus::Running).await;
        assert_eq!(cell.get().await, DreamStatus::Running);
    }

    #[test]
    fn classify_permanent_dream_error_distinguishes_auth_from_transient_errors() {
        assert!(classify_permanent_dream_error("HTTP 401 Unauthorized: invalid_api_key").is_some());
        assert!(classify_permanent_dream_error("403 Forbidden: permission_denied").is_some());
        assert!(classify_permanent_dream_error("Error: model_not_found").is_some());
        assert!(classify_permanent_dream_error("HTTP 429 rate limit exceeded").is_none());
        assert!(classify_permanent_dream_error("request timed out after 30s").is_none());
        assert!(classify_permanent_dream_error("Dream Cycle JSON parse error: EOF").is_none());
    }

    #[test]
    fn dream_thread_shutdown_cancels_sleep_and_interval_before_runtime_drop() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use tokio::sync::oneshot;

        // 1. Shutdown while parked in initial warm-up `sleep`, followed immediately by `Runtime` drop.
        let panicked_sleep = Arc::new(AtomicBool::new(false));
        {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("build test runtime");
            let panicked_flag = panicked_sleep.clone();

            rt.block_on(async move {
                let (entered_tx, entered_rx) = oneshot::channel();
                let handle = spawn_niced_dream_thread(move || async move {
                    struct PanicTracker(Arc<AtomicBool>);
                    impl Drop for PanicTracker {
                        fn drop(&mut self) {
                            if std::thread::panicking() {
                                self.0.store(true, Ordering::SeqCst);
                            }
                        }
                    }
                    let _tracker = PanicTracker(panicked_flag);
                    let _ = entered_tx.send(());
                    tokio::time::sleep(Duration::from_secs(10)).await;
                    let mut tick = tokio::time::interval(Duration::from_secs(60));
                    tick.tick().await;
                    loop {
                        tick.tick().await;
                    }
                });

                entered_rx.await.expect("dream thread entered async block");
                // Yield briefly so the `sleep(10s)` timer entry is registered on the wheel.
                tokio::time::sleep(Duration::from_millis(10)).await;
                handle.shutdown().await;
            });
        }
        assert!(
            !panicked_sleep.load(Ordering::SeqCst),
            "boxxy-dream must exit cleanly without panicking when runtime shuts down during warm-up sleep"
        );

        // 2. Shutdown while parked in `interval::tick`, followed immediately by `Runtime` drop.
        let panicked_interval = Arc::new(AtomicBool::new(false));
        {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("build test runtime");
            let panicked_flag = panicked_interval.clone();

            rt.block_on(async move {
                let (ticking_tx, ticking_rx) = oneshot::channel();
                let handle = spawn_niced_dream_thread(move || async move {
                    struct PanicTracker(Arc<AtomicBool>);
                    impl Drop for PanicTracker {
                        fn drop(&mut self) {
                            if std::thread::panicking() {
                                self.0.store(true, Ordering::SeqCst);
                            }
                        }
                    }
                    let _tracker = PanicTracker(panicked_flag);
                    let mut tick = tokio::time::interval(Duration::from_secs(60));
                    tick.tick().await;
                    let _ = ticking_tx.send(());
                    loop {
                        tick.tick().await;
                    }
                });

                ticking_rx.await.expect("dream thread entered interval loop");
                tokio::time::sleep(Duration::from_millis(10)).await;
                handle.shutdown().await;
            });
        }
        assert!(
            !panicked_interval.load(Ordering::SeqCst),
            "boxxy-dream must exit cleanly without panicking when runtime shuts down during interval tick"
        );

        // 3. Immediate 0ms shutdown right after spawn (before thread may have entered `block_on`).
        {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .expect("build test runtime");
            rt.block_on(async {
                let handle = spawn_niced_dream_thread(|| async {
                    tokio::time::sleep(Duration::from_secs(60)).await;
                });
                handle.shutdown().await;
            });
        }
    }
}
