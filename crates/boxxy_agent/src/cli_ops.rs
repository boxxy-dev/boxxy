//! Shared D-Bus client operations used by both `boxxy-terminal +agent`,
//! `boxxy-terminal +doctor`, and the low-level `boxxy-agent` daemon binary.

use crate::ipc::pty::DetachedSessionInfo;
use crate::ipc::{
    connect_agent_proxy, connect_control_session, connect_maintenance_proxy, connect_pty_proxy,
    is_service_unavailable,
};
use anyhow::{Context, Result};
use serde::Serialize;

fn map_daemon_call_error(err: zbus::Error, bus_name: &str) -> anyhow::Error {
    if is_service_unavailable(&err) {
        anyhow::Error::new(err).context(format!("No running boxxy-agent responded on '{bus_name}'"))
    } else {
        anyhow::Error::new(err).context(format!("D-Bus call to '{bus_name}' failed"))
    }
}

/// Snapshot of a running `boxxy-agent` daemon's status over session D-Bus.
#[derive(Debug, Clone, Serialize)]
pub struct DaemonStatusReport {
    pub bus_name: String,
    pub version: String,
    pub config_dir: String,
    pub on_battery: bool,
    pub power_source: &'static str,
    pub dream_cycle: String,
    pub active_claw_panes: usize,
    pub detached_shells: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub daemon_footprint: Option<boxxy_sys_utils::ProcessFootprint>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ui_footprint: Option<boxxy_sys_utils::ProcessFootprint>,
}

async fn query_bus_owner_footprint(
    conn: &zbus::Connection,
    well_known_name: &str,
) -> Option<boxxy_sys_utils::ProcessFootprint> {
    let dbus = zbus::fdo::DBusProxy::new(conn).await.ok()?;
    let bus_name = zbus::names::BusName::try_from(well_known_name).ok()?;
    let pid = dbus.get_connection_unix_process_id(bus_name).await.ok()?;
    boxxy_sys_utils::read_process_footprint(pid)
}

/// Queries the active `boxxy-agent` instance on the session D-Bus.
/// Returns an error if the session bus is unreachable or no daemon owns `agent_bus_name()`.
pub async fn query_status() -> Result<DaemonStatusReport> {
    let conn = connect_control_session()
        .await
        .context("Failed to connect to the session D-Bus")?;
    let bus_name = boxxy_sys_utils::agent_bus_name().to_string();
    let (agent_proxy, maint_proxy, pty_proxy) = tokio::try_join!(
        connect_agent_proxy(&conn),
        connect_maintenance_proxy(&conn),
        connect_pty_proxy(&conn),
    )?;

    let version = agent_proxy
        .get_version()
        .await
        .map_err(|e| map_daemon_call_error(e, &bus_name))?;
    let (
        config_dir,
        dream_cycle,
        on_battery,
        claw_sessions,
        detached_ptys,
        daemon_footprint,
        ui_footprint,
    ) = tokio::join!(
        async { agent_proxy.get_config_dir().await.unwrap_or_default() },
        async {
            maint_proxy
                .get_maintenance_status()
                .await
                .unwrap_or_else(|_| "unknown".to_string())
        },
        async { maint_proxy.is_on_battery().await.unwrap_or(false) },
        async { agent_proxy.list_claw_sessions().await.unwrap_or_default() },
        async {
            pty_proxy
                .list_detached_sessions_detailed()
                .await
                .unwrap_or_default()
        },
        query_bus_owner_footprint(&conn, &bus_name),
        query_bus_owner_footprint(&conn, boxxy_sys_utils::gtk_app_id()),
    );

    Ok(DaemonStatusReport {
        bus_name,
        version,
        config_dir,
        on_battery,
        power_source: if on_battery { "Battery" } else { "AC" },
        dream_cycle,
        active_claw_panes: claw_sessions.len(),
        detached_shells: detached_ptys.len(),
        daemon_footprint,
        ui_footprint,
    })
}

/// Lists all detached PTY sessions currently kept alive by `boxxy-agent`.
pub async fn query_detached_sessions() -> Result<Vec<DetachedSessionInfo>> {
    let conn = connect_control_session()
        .await
        .context("Failed to connect to the session D-Bus")?;
    let proxy = connect_pty_proxy(&conn).await?;
    let bus_name = boxxy_sys_utils::agent_bus_name();
    proxy
        .list_detached_sessions_detailed()
        .await
        .map_err(|e| map_daemon_call_error(e, bus_name))
}

/// Requests a graceful stop of the running `boxxy-agent` daemon (flushes telemetry first).
pub async fn request_stop() -> Result<()> {
    let conn = connect_control_session()
        .await
        .context("Failed to connect to the session D-Bus")?;
    let proxy = connect_agent_proxy(&conn).await?;
    let bus_name = boxxy_sys_utils::agent_bus_name();
    proxy
        .request_stop()
        .await
        .map_err(|e| map_daemon_call_error(e, bus_name))?;
    Ok(())
}

/// Requests an in-place `exec()` reload of the running `boxxy-agent` daemon.
pub async fn request_restart() -> Result<()> {
    let conn = connect_control_session()
        .await
        .context("Failed to connect to the session D-Bus")?;
    let proxy = connect_agent_proxy(&conn).await?;
    let bus_name = boxxy_sys_utils::agent_bus_name();
    proxy
        .request_reload()
        .await
        .map_err(|e| map_daemon_call_error(e, bus_name))?;
    Ok(())
}

/// Formats and prints [`DaemonStatusReport`] for human terminal output.
pub fn print_status_human(report: &DaemonStatusReport) {
    println!("Boxxy Agent v{} ({})", report.version, report.bus_name);
    println!("  Config Dir:        {}", report.config_dir);
    println!("  Power Source:      {}", report.power_source);
    println!("  Dream Cycle:       {}", report.dream_cycle);
    println!("  Active Claw Panes: {}", report.active_claw_panes);
    println!("  Detached Shells:   {}", report.detached_shells);
    if let Some(ref fp) = report.daemon_footprint {
        println!("  Daemon Footprint:  {}", fp.format_human());
    }
    if let Some(ref ui_fp) = report.ui_footprint {
        println!("  UI Footprint:      {}", ui_fp.format_human());
    }
}

/// Formats and prints detached PTY sessions for human terminal output.
pub fn print_sessions_human(sessions: &[DetachedSessionInfo]) {
    if sessions.is_empty() {
        println!("No detached PTY sessions.");
        return;
    }
    println!(
        "{:>8}  {:>8}  {:<16}  {:<10}  {:<30}  PANE_ID",
        "PID", "IDLE_S", "PROCESS", "STATE", "CWD"
    );
    for s in sessions {
        let proc_label = if s.foreground_process.is_empty() {
            "(shell)"
        } else {
            s.foreground_process.as_str()
        };
        let state_label = if s.waiting_for_input {
            "INPUT_WAIT"
        } else {
            "DETACHED"
        };
        println!(
            "{:>8}  {:>8}  {:<16}  {:<10}  {:<30}  {}",
            s.pid, s.idle_secs, proc_label, state_label, s.cwd, s.pane_id
        );
    }
}
