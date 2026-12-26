//! The process-wide signal streams of `boxxy-agent`, one supervised task per signal.

use std::sync::atomic::{AtomicU64, Ordering};

use boxxy_agent::ipc::AgentProxy;
use boxxy_agent::ipc::pty::{AgentPtyProxy, DetachedSessionInfo};
use boxxy_claw_protocol::characters::{self, RegistrySnapshot};
use boxxy_claw_protocol::{ClawEngineEvent, DaemonNotification};
use futures_util::StreamExt;
use tokio::sync::watch;
use zbus::Connection;

use super::SignalRouter;
use super::supervisor::supervise;
use crate::{TERMINAL_EVENT_BUS, TerminalEvent, TerminalEventKind};

/// Centralized D-Bus signal multiplexer and connection supervisor.
/// Maintains $O(1)$ session-bus match rules regardless of open pane count.
#[derive(Clone)]
pub struct AgentConnection {
    pub exited_router: SignalRouter<u32, i32>,
    pub fg_router: SignalRouter<u32, String>,
    pub claw_router: SignalRouter<String, ClawEngineEvent>,
    /// Counts how often the daemon has left the bus.
    pub(super) losses: watch::Receiver<u64>,
}

impl AgentConnection {
    pub(super) fn spawn_supervisors(
        conn: &Connection,
        agent: &AgentProxy<'static>,
        pty: &AgentPtyProxy<'static>,
    ) -> Self {
        let exited_router = SignalRouter::new();
        let fg_router = SignalRouter::new();
        let claw_router = SignalRouter::new();
        let (loss_tx, losses) = watch::channel(0);

        tokio::spawn(watch_claims(conn.clone(), agent.clone()));
        tokio::spawn(watch_restore_requests(conn.clone(), agent.clone()));
        tokio::spawn(watch_spawn_requests(conn.clone(), agent.clone()));
        tokio::spawn(watch_continue_requests(conn.clone(), agent.clone()));
        tokio::spawn(watch_mcp_statuses(conn.clone(), agent.clone()));
        tokio::spawn(watch_detached_sessions(
            conn.clone(),
            agent.clone(),
            pty.clone(),
        ));
        tokio::spawn(watch_notifications(conn.clone(), agent.clone()));
        tokio::spawn(count_losses(agent.clone(), loss_tx));
        tokio::spawn(watch_claw_events(
            conn.clone(),
            agent.clone(),
            claw_router.clone(),
        ));
        tokio::spawn(watch_exits(
            conn.clone(),
            pty.clone(),
            exited_router.clone(),
            fg_router.clone(),
        ));
        tokio::spawn(watch_foreground_processes(
            conn.clone(),
            pty.clone(),
            fg_router.clone(),
        ));

        Self {
            exited_router,
            fg_router,
            claw_router,
            losses,
        }
    }
}

fn send_event(kind: TerminalEventKind) {
    let _ = TERMINAL_EVENT_BUS.send(TerminalEvent {
        id: String::new(),
        kind,
    });
}

async fn watch_claims(conn: Connection, agent: AgentProxy<'static>) {
    let last_revision = AtomicU64::new(0);
    let apply = |snapshot: RegistrySnapshot| {
        last_revision.store(snapshot.revision, Ordering::Relaxed);
        characters::update_caches(snapshot.catalog, snapshot.claims, snapshot.revision);
    };
    supervise(
        || conn.is_closed(),
        || agent.receive_claims_changed(),
        |signal| {
            if let Ok(args) = signal.args()
                && let Ok(snapshot) = serde_json::from_str::<RegistrySnapshot>(&args.snapshot_json)
                && snapshot.revision > last_revision.load(Ordering::Relaxed)
            {
                apply(snapshot);
            }
        },
        || async {
            if let Ok(json) = agent.get_registry_snapshot().await
                && let Ok(snapshot) = serde_json::from_str(&json)
            {
                // A restarted daemon counts its revisions from the start again.
                apply(snapshot);
            } else if !characters::CLAIMS_CACHE.load().is_empty() {
                apply(RegistrySnapshot {
                    catalog: (**characters::CHARACTER_CACHE.load()).clone(),
                    claims: Vec::new(),
                    revision: last_revision.load(Ordering::Relaxed).saturating_add(1),
                });
            }
        },
    )
    .await;
}

async fn watch_restore_requests(conn: Connection, agent: AgentProxy<'static>) {
    supervise(
        || conn.is_closed(),
        || agent.receive_restore_detached_requested(),
        |signal| {
            if let Ok(args) = signal.args() {
                send_event(TerminalEventKind::RestoreDetached(args.pid, args.cwd));
            }
        },
        || async {},
    )
    .await;
}

async fn watch_spawn_requests(conn: Connection, agent: AgentProxy<'static>) {
    supervise(
        || conn.is_closed(),
        || agent.receive_spawn_character_requested(),
        |signal| {
            if let Ok(args) = signal.args() {
                send_event(TerminalEventKind::SpawnCharacter(
                    args.character_id.clone(),
                    args.cwd,
                ));
            }
        },
        || async {},
    )
    .await;
}

async fn watch_continue_requests(conn: Connection, agent: AgentProxy<'static>) {
    supervise(
        || conn.is_closed(),
        || agent.receive_continue_session_requested(),
        |signal| {
            if let Ok(args) = signal.args() {
                send_event(TerminalEventKind::ContinueCharacterSession {
                    holder_id: args.holder_id.clone(),
                    session_id: args.session_id.clone(),
                    character_id: args.character_id.clone(),
                    cwd: args.cwd,
                });
            }
        },
        || async {},
    )
    .await;
}

async fn watch_mcp_statuses(conn: Connection, agent: AgentProxy<'static>) {
    supervise(
        || conn.is_closed(),
        || agent.receive_mcp_status_changed(),
        |signal| {
            if let Ok(args) = signal.args()
                && let Ok(statuses) = serde_json::from_str(&args.statuses_json)
            {
                characters::update_mcp_status_cache(statuses);
            }
        },
        || async {},
    )
    .await;
}

async fn watch_detached_sessions(
    conn: Connection,
    agent: AgentProxy<'static>,
    pty: AgentPtyProxy<'static>,
) {
    supervise(
        || conn.is_closed(),
        || agent.receive_detached_sessions_changed(),
        |signal| {
            if let Ok(args) = signal.args()
                && let Ok(sessions) =
                    serde_json::from_str::<Vec<DetachedSessionInfo>>(&args.sessions_json)
            {
                send_event(TerminalEventKind::DetachedSessionsChanged(sessions));
            }
        },
        || async {
            let sessions = pty
                .list_detached_sessions_detailed()
                .await
                .unwrap_or_default();
            send_event(TerminalEventKind::DetachedSessionsChanged(sessions));
        },
    )
    .await;
}

async fn watch_notifications(conn: Connection, agent: AgentProxy<'static>) {
    supervise(
        || conn.is_closed(),
        || agent.receive_daemon_notification(),
        |signal| {
            if let Ok(args) = signal.args()
                && let Ok(notification) =
                    serde_json::from_str::<DaemonNotification>(&args.notification_json)
            {
                send_event(TerminalEventKind::DaemonNotification(Box::new(
                    notification,
                )));
            }
        },
        || async {},
    )
    .await;
}

async fn count_losses(agent: AgentProxy<'static>, losses: watch::Sender<u64>) {
    if let Ok(mut owners) = agent.inner().receive_owner_changed().await {
        while let Some(owner) = owners.next().await {
            if owner.is_none() {
                losses.send_modify(|n| *n += 1);
            }
        }
    }
    // Keeps the channel open: a closed one would look like a loss.
    losses.closed().await;
}

async fn watch_claw_events(
    conn: Connection,
    agent: AgentProxy<'static>,
    router: SignalRouter<String, ClawEngineEvent>,
) {
    supervise(
        || conn.is_closed(),
        || agent.receive_claw_event(),
        |signal| {
            if let Ok(args) = signal.args()
                && let Ok(event) = serde_json::from_str(&args.event_json)
            {
                router.dispatch(&args.session_id, event);
            }
        },
        || async {},
    )
    .await;
}

async fn watch_exits(
    conn: Connection,
    pty: AgentPtyProxy<'static>,
    exits: SignalRouter<u32, i32>,
    foreground: SignalRouter<u32, String>,
) {
    let report = |pid: u32, exit_code: i32| {
        foreground.remove_key(&pid);
        exits.dispatch_once(&pid, exit_code);
    };
    supervise(
        || conn.is_closed(),
        || pty.receive_exited(),
        |signal| {
            if let Ok(args) = signal.args() {
                report(args.pid, args.exit_code);
            }
        },
        || async {
            for pid in exits.active_keys() {
                if let Ok((true, exit_code)) = pty.get_exit_status(pid).await {
                    report(pid, exit_code);
                }
            }
        },
    )
    .await;
}

async fn watch_foreground_processes(
    conn: Connection,
    pty: AgentPtyProxy<'static>,
    router: SignalRouter<u32, String>,
) {
    supervise(
        || conn.is_closed(),
        || pty.receive_foreground_process_changed(),
        |signal| {
            if let Ok(args) = signal.args() {
                router.dispatch(&args.pid, args.process_name.clone());
            }
        },
        || async {},
    )
    .await;
}
