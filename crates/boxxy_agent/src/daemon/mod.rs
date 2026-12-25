pub mod dreaming;
pub mod lifecycle;
pub mod mcp_cache_store;
pub mod notifications;
pub mod power;
pub mod priority;
pub mod singleton;

use anyhow::Result;
use boxxy_claw_protocol::{DaemonNotification, DaemonNotificationLevel, DaemonNotificationTarget};
use log::info;
use std::sync::Arc;
use tokio::sync::watch;

use crate::claw::CharacterRegistry;
use crate::core::state::AgentState;

/// The single owner of every subsystem in the daemon.
pub struct DaemonCore {
    pub state: AgentState,
    /// Persistent `pane_id → (agent_name, session_id)` mapping. Makes
    /// agent identity survive UI restarts.
    pub registry: Arc<CharacterRegistry>,
    /// "On battery / on AC" watcher. Constructed early and passed into
    /// subsystems; `UPower` updates flow through the same backing channel
    /// regardless of when clones were made.
    pub power: power::PowerMonitor,
    /// "No UIs connected" signal.
    pub ghost: lifecycle::GhostMode,
    /// What the maintenance subsystem is doing right now, readable via
    /// `MaintenanceSubsystem::get_maintenance_status()`.
    pub dream_status: dreaming::DreamStatusCell,
    /// Bounded, edge-triggered daemon notification hub (`boxxy-agent` → `boxxy-window`).
    pub notifications: notifications::NotificationHub,
    pub db: boxxy_db::Db,
}

impl DaemonCore {
    pub async fn run() -> Result<()> {
        Self::run_with_options(false).await
    }

    pub async fn run_with_options(no_singleton: bool) -> Result<()> {
        let state = AgentState::new();
        let db = boxxy_db::Db::new().await.unwrap_or_else(|e| {
            panic!("Fatal error: failed to initialize database: {e}");
        });

        // Attach SQLite-backed MCP catalog persistence before any D-Bus or Claw session turns run
        // so Turn 1 cold starts hydrate cached tool lists in < 1 ms without blocking on `npx`/`uvx`.
        mcp_cache_store::prune_expired_mcp_cache(&db).await;
        boxxy_mcp::manager::global_manager()
            .await
            .set_catalog_store(Some(Arc::new(mcp_cache_store::DbMcpCatalogStore::new(
                db.clone(),
            ))))
            .await;

        // The daemon is the single source of truth. Character assignments are
        // now purely in-memory and restart-safe by virtue of the client-tracking
        // logic. We no longer persist them to SQLite.
        let registry = Arc::new(CharacterRegistry::load_or_default(&db).await);

        // Build the watchers up front so every subsystem that later
        // clones them sees live updates as soon as the owning task
        // publishes the first value.
        let (client_tx, client_rx) = watch::channel(0usize);
        let (power_tx, power) = power::channel();
        let ghost = lifecycle::start(client_rx);
        let dream_status = dreaming::DreamStatusCell::default();
        let notifications = notifications::NotificationHub::new();

        if let Some(bak_path) = boxxy_db::take_legacy_reset_backup_path() {
            let bak_name = bak_path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("boxxy.db.bak");
            let _ = notifications.record_fault(
                true,
                DaemonNotification::new(
                    "db:legacy-reset",
                    DaemonNotificationLevel::Warning,
                    "Database Upgraded",
                    format!("Legacy database was reset cleanly. Backup saved as {bak_name}."),
                )
                .with_persistent(true)
                .with_action("Open Folder", DaemonNotificationTarget::OpenClawDataFolder),
            );
        }

        let core = Arc::new(Self {
            state,
            registry: registry.clone(),
            power: power.clone(),
            ghost: ghost.clone(),
            dream_status: dream_status.clone(),
            notifications: notifications.clone(),
            db: db.clone(),
        });

        // Start D-Bus services and claim the bus name atomically after ObjectServer is ready.
        let (conn, session_manager) = match crate::ipc::start_services_with_options(
            core.clone(),
            client_tx.clone(),
            !no_singleton,
        )
        .await
        {
            Ok(pair) => pair,
            Err(zbus::Error::NameTaken) => {
                info!(
                    "Another boxxy-agent claimed {} concurrently — standing down",
                    boxxy_sys_utils::agent_bus_name()
                );
                return Ok(());
            }
            Err(e) => return Err(e.into()),
        };
        info!("D-Bus services registered");

        // Spawn the client owner tracker. This handles automatic cleanup of
        // character assignments, PTY sessions, and swarm locks when a UI process disconnects.
        let workspace = boxxy_claw::registry::workspace::global_workspace().await;
        let session_manager_for_sig = session_manager.clone();
        let session_manager_for_close = session_manager.clone();
        let session_manager_for_reload = session_manager.clone();
        let session_manager_for_sweep = session_manager.clone();
        let pty_registry_for_sig = core.state.pty_registry.clone();
        let pty_registry_for_close = core.state.pty_registry.clone();
        crate::ipc::client_tracker::spawn_owner_tracker(
            &conn,
            registry.clone(),
            core.state.pty_registry.clone(),
            session_manager,
            workspace.clone(),
            client_tx.clone(),
        )
        .await?;

        // Wire up UPower on the system bus. Failures are logged and non-fatal —
        // `power` stays at the AC default.
        if let Err(e) = power::start(power_tx).await {
            log::warn!("power: start() failed: {e}; assuming AC");
        }

        // Bridge Dreams/Memory model failures from active sessions (title generation,
        // memory flush, wake summary) into the edge-triggered daemon notification hub.
        {
            let conn_for_dreams = conn.clone();
            let ghost_for_dreams = ghost.clone();
            let notifs_for_dreams = notifications.clone();
            let handle = tokio::runtime::Handle::current();
            boxxy_claw::engine::summarization::set_dreams_model_health_reporter(Some(Arc::new(
                move |event| match event {
                    boxxy_claw::engine::summarization::DreamsModelHealthEvent::Healthy => {
                        notifs_for_dreams
                            .clear_fault(boxxy_claw::engine::summarization::DREAM_CONFIG_FAULT_KEY);
                    }
                    boxxy_claw::engine::summarization::DreamsModelHealthEvent::Failed {
                        summary,
                    } => {
                        let conn_c = conn_for_dreams.clone();
                        let ghost_c = ghost_for_dreams.clone();
                        let notifs_c = notifs_for_dreams.clone();
                        handle.spawn(async move {
                            let notif = DaemonNotification::new(
                                boxxy_claw::engine::summarization::DREAM_CONFIG_FAULT_KEY,
                                DaemonNotificationLevel::Warning,
                                "Dreams Model Error",
                                summary,
                            )
                            .with_action(
                                "Select Models",
                                DaemonNotificationTarget::OpenModelSelection {
                                    character_id: None,
                                    open_dreams: true,
                                },
                            );
                            notifs_c
                                .notify_fault(Some(&conn_c), ghost_c.is_ghost(), notif)
                                .await;
                        });
                    }
                },
            )));
        }

        // Dream cycle: niceness-19, battery-gated, ghost-gated,
        // setting-gated. Owns its own status cell; we hand it ours so
        // `MaintenanceSubsystem::get_maintenance_status()` reads the same state.
        let dream_handle = dreaming::spawn_with_status(&core, conn.clone());

        // MCP background health monitor: warms up configured MCP servers at startup,
        // periodically checks local/active MCP server liveness while any UI window is attached,
        // and pushes `McpStatusChanged` over D-Bus whenever a server connects or disconnects.
        {
            let conn_for_listener = conn.clone();
            let handle_for_listener = tokio::runtime::Handle::current();
            boxxy_mcp::manager::global_manager()
                .await
                .set_status_listener(Some(Arc::new(move |statuses| {
                    boxxy_claw_protocol::characters::update_mcp_status_cache(statuses.clone());
                    let conn_c = conn_for_listener.clone();
                    handle_for_listener.spawn(async move {
                        crate::ipc::emit_mcp_status_changed(&conn_c, &statuses).await;
                    });
                })))
                .await;
        }
        let conn_for_mcp = conn.clone();
        let ghost_for_mcp = ghost.clone();
        let notifs_for_mcp = notifications.clone();
        tokio::spawn(async move {
            let mut last_statuses: Option<Vec<(String, bool)>> = None;
            loop {
                if conn_for_mcp.is_closed() {
                    break;
                }
                let settings = boxxy_settings::Settings::load();
                let has_enabled = settings.mcp_servers.iter().any(|s| s.enabled);
                if has_enabled && (!ghost_for_mcp.is_ghost() || last_statuses.is_none()) {
                    let statuses =
                        boxxy_claw::sync_and_probe_mcp_servers(settings.mcp_servers.clone()).await;
                    notifications::sync_mcp_fault_notifications(
                        &notifs_for_mcp,
                        Some(&conn_for_mcp),
                        ghost_for_mcp.is_ghost(),
                    )
                    .await;
                    if last_statuses.as_ref() != Some(&statuses) {
                        last_statuses = Some(statuses.clone());
                        boxxy_claw_protocol::characters::update_mcp_status_cache(statuses.clone());
                        crate::ipc::emit_mcp_status_changed(&conn_for_mcp, &statuses).await;
                    }
                } else if !has_enabled && last_statuses.as_ref().is_none_or(|s| !s.is_empty()) {
                    let empty = Vec::new();
                    last_statuses = Some(empty.clone());
                    notifs_for_mcp
                        .retain_faults_with_prefix("mcp:fault:", &std::collections::HashSet::new());
                    boxxy_claw_protocol::characters::update_mcp_status_cache(empty.clone());
                    crate::ipc::emit_mcp_status_changed(&conn_for_mcp, &empty).await;
                }

                notifications::check_skill_watcher_limit_notification(
                    &notifs_for_mcp,
                    Some(&conn_for_mcp),
                    ghost_for_mcp.is_ghost(),
                )
                .await;
                if crate::character_watcher::take_character_watch_limit_exhausted() {
                    let notif = DaemonNotification::new(
                        "watcher:characters-limit",
                        DaemonNotificationLevel::Warning,
                        "Character Auto-Reload Paused",
                        "Reached Linux file watch limit (fs.inotify.max_user_watches).",
                    );
                    notifs_for_mcp
                        .notify_fault(Some(&conn_for_mcp), ghost_for_mcp.is_ghost(), notif)
                        .await;
                }

                tokio::select! {
                    () = conn_for_mcp.closed() => break,
                    () = tokio::time::sleep(std::time::Duration::from_secs(3)) => {}
                }
            }
        });

        let db_for_telemetry = db.clone();
        let conn_for_telemetry = conn.clone();
        tokio::spawn(async move {
            boxxy_telemetry::init_with_db(db_for_telemetry);
            boxxy_telemetry::init();

            // Drain any leftover events from an earlier abrupt power-off after a brief warm-up.
            tokio::select! {
                () = conn_for_telemetry.closed() => return,
                () = tokio::time::sleep(std::time::Duration::from_secs(10)) => {}
            }
            if conn_for_telemetry.is_closed() {
                return;
            }
            boxxy_telemetry::flush_journal().await;

            let mut tick = tokio::time::interval(std::time::Duration::from_mins(30));
            // Consume the immediate first tick so periodic flushes occur every 30 minutes
            // (and immediately when a UI client disconnects).
            tick.tick().await;
            loop {
                tokio::select! {
                    () = conn_for_telemetry.closed() => break,
                    _ = tick.tick() => {}
                }
                if conn_for_telemetry.is_closed() {
                    break;
                }
                boxxy_telemetry::flush_journal().await;
            }
        });

        // Graceful shutdown on SIGTERM / SIGINT: close the bus connection so the
        // unified teardown path below flushes sessions and telemetry before exiting.
        #[cfg(unix)]
        {
            let conn_for_sig = conn.clone();
            tokio::spawn(async move {
                use tokio::signal::unix::{SignalKind, signal};
                let Ok(mut sigterm) = signal(SignalKind::terminate()) else {
                    return;
                };
                let Ok(mut sigint) = signal(SignalKind::interrupt()) else {
                    return;
                };
                tokio::select! {
                    _ = sigterm.recv() => log::info!("SIGTERM received; shutting down sessions and flushing telemetry..."),
                    _ = sigint.recv() => log::info!("SIGINT received; shutting down sessions and flushing telemetry..."),
                }
                session_manager_for_sig.lock().await.shutdown_all();
                pty_registry_for_sig.terminate_all().await;
                boxxy_telemetry::flush_journal().await;
                let _ = conn_for_sig
                    .release_name(boxxy_sys_utils::agent_bus_name())
                    .await;
                let _ = conn_for_sig.flush().await;
                let _ = conn_for_sig.close().await;
            });
        }

        // Zombie-guard sweeper: sweeps detached idle sessions (> 4h TTL, viewer_count == 0),
        // reaps idle prompt-only detached shells, prunes expired `Exited` records and stale MCP
        // catalog cache rows, and returns freed glibc arena pages to the OS when no Claw turns
        // are actively running.
        let pty_registry = core.state.pty_registry.clone();
        let db_for_sweep = db.clone();
        tokio::spawn(async move {
            let mut tick = tokio::time::interval(crate::pty::registry::SWEEP_INTERVAL);
            loop {
                tick.tick().await;
                crate::pty::reap_idle_detached_shells(&pty_registry).await;
                pty_registry.sweep_zombies().await;
                mcp_cache_store::prune_expired_mcp_cache(&db_for_sweep).await;
                if !session_manager_for_sweep.lock().await.has_in_flight_turn() {
                    drop(
                        tokio::task::spawn_blocking(boxxy_sys_utils::memory::release_free_memory)
                            .await,
                    );
                }
            }
        });

        // Spawn character watcher for hot-reloading
        if let Ok(characters_dir) = boxxy_claw_protocol::character_loader::get_characters_dir() {
            let (watcher_tx, mut watcher_rx) = tokio::sync::mpsc::channel::<()>(4);
            crate::character_watcher::spawn_character_watcher(characters_dir, watcher_tx);

            let registry_for_reload = registry.clone();
            let workspace_for_reload = workspace.clone();
            let notifs_for_reload = notifications.clone();
            let conn_for_reload = conn.clone();
            let ghost_for_reload = ghost.clone();
            tokio::spawn(async move {
                while watcher_rx.recv().await.is_some() {
                    log::info!("Character catalog change detected, reloading...");
                    match registry_for_reload.reload_catalog().await {
                        Ok((changed_char_ids, migrated_holder_ids)) => {
                            notifs_for_reload.clear_fault("character:reload");
                            let snapshot = registry_for_reload.snapshot().await;
                            // Sync live agent display names across hosted sessions (handles renames & migrations)
                            {
                                let mut mgr = session_manager_for_reload.lock().await;
                                for claim in &snapshot.claims {
                                    if let Some(info) = snapshot
                                        .catalog
                                        .iter()
                                        .find(|c| c.config.id == claim.character_id)
                                    {
                                        mgr.sync_pane_agent_name(
                                            &claim.holder_id,
                                            &info.config.display_name,
                                        );
                                    }
                                }
                            }

                            if !changed_char_ids.is_empty() || !migrated_holder_ids.is_empty() {
                                for claim in snapshot.claims {
                                    let personality_changed =
                                        changed_char_ids.contains(&claim.character_id);
                                    // Use holder_id for migrated panes to avoid invalidating
                                    // unrelated sessions that happen to share the fallback character.
                                    let was_migrated =
                                        migrated_holder_ids.contains(&claim.holder_id);
                                    if personality_changed || was_migrated {
                                        log::info!(
                                            "Sending SettingsInvalidated to pane {} (personality_changed={}, migrated={})",
                                            claim.holder_id,
                                            personality_changed,
                                            was_migrated
                                        );
                                        if let Some(tx) = workspace_for_reload
                                            .get_pane_tx_by_id(&claim.holder_id)
                                            .await
                                        {
                                            let _ = tx
                                                .send(boxxy_claw_protocol::ClawMessage::SettingsInvalidated)
                                                .await;
                                        }
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            log::warn!("Character hot-reload aborted (parse error): {e}");
                            let notif = DaemonNotification::new(
                                "character:reload",
                                DaemonNotificationLevel::Warning,
                                "Character Reload Failed",
                                e.to_string(),
                            )
                            .with_action(
                                "Open Folder",
                                DaemonNotificationTarget::OpenCharactersFolder,
                            );
                            notifs_for_reload
                                .notify_fault(
                                    Some(&conn_for_reload),
                                    ghost_for_reload.is_ghost(),
                                    notif,
                                )
                                .await;
                        }
                    }
                }
            });
        }

        // Wait until the session D-Bus connection closes (via `RequestStop`, `SIGTERM`/`SIGINT`,
        // or user desktop session logout closing the bus socket) so `boxxy-agent` never stays
        // orphaned in the background after the session bus goes away.
        conn.closed().await;
        log::info!("Session D-Bus connection closed; completing graceful daemon shutdown...");
        dream_handle.shutdown().await;
        let claw = {
            let mut manager = session_manager_for_close.lock().await;
            manager.shutdown_all();
            manager.env.clone()
        };
        pty_registry_for_close.terminate_all().await;
        claw.stop_all_commands().await;
        boxxy_telemetry::flush_journal().await;
        Ok(())
    }
}
