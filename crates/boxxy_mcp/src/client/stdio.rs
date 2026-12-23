use std::collections::HashMap;
use std::hash::BuildHasher;
use std::process::Stdio;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use anyhow::{Context, Result};
use parking_lot::Mutex;
use rmcp::service::{ClientCacheConfig, RunningService};
use rmcp::transport::child_process::process_wrap::tokio::{CommandWrap, KillOnDrop};
use rmcp::transport::child_process::{TokioChildProcess, TokioChildProcessBuilder};
use rmcp::{RoleClient, serve_client};
use tokio::io::AsyncReadExt;
use tokio::process::ChildStderr;

use super::error::{PermanentConfigError, format_client_init_error};
use super::handler::BoxxyClientHandler;
use crate::config::MIN_TIMEOUT_MS;

/// Maximum trailing `stderr` bytes retained during Stdio initialization so startup
/// crashes (missing modules, invalid flags, auth errors) produce actionable diagnostics
/// without unbounded memory growth.
const MAX_STDERR_DIAGNOSTIC_BYTES: usize = 2_048;

/// Maximum bytes permitted on a single JSON-RPC stdout line from a Stdio MCP server (32 MiB).
/// Gives high-resolution multimodal tools (e.g. 4K base64 PNG desktop/browser screenshots)
/// headroom above `rmcp`'s 16 MiB default while strictly bounding memory against runaway output.
const MAX_STDIO_LINE_BYTES: usize = 32 * 1024 * 1024;

struct StderrStartupCapture {
    capturing: AtomicBool,
    tail: Mutex<Vec<u8>>,
}

impl StderrStartupCapture {
    fn spawn(mut stderr: ChildStderr) -> Arc<Self> {
        let state = Arc::new(Self {
            capturing: AtomicBool::new(true),
            tail: Mutex::new(Vec::new()),
        });
        let state_bg = state.clone();
        // Continuously drain child stderr until EOF so chatty MCP servers never block
        // on a full OS pipe buffer and never dump raw output onto the daemon's stderr.
        tokio::spawn(async move {
            let mut buf = [0_u8; 1_024];
            while let Ok(n) = stderr.read(&mut buf).await {
                if n == 0 {
                    break;
                }
                if state_bg.capturing.load(Ordering::Relaxed) {
                    let mut tail = state_bg.tail.lock();
                    tail.extend_from_slice(&buf[..n]);
                    if tail.len() > MAX_STDERR_DIAGNOSTIC_BYTES {
                        let overflow = tail.len() - MAX_STDERR_DIAGNOSTIC_BYTES;
                        tail.drain(..overflow);
                    }
                }
            }
        });
        state
    }

    fn finish_startup(&self) {
        self.capturing.store(false, Ordering::Relaxed);
        *self.tail.lock() = Vec::new();
    }

    fn take_summary(&self) -> Option<String> {
        self.capturing.store(false, Ordering::Relaxed);
        let raw = std::mem::take(&mut *self.tail.lock());
        if raw.is_empty() {
            return None;
        }
        let lossy = String::from_utf8_lossy(&raw);
        let trimmed = lossy.trim_start_matches('\u{FFFD}').trim();
        if trimmed.is_empty() {
            None
        } else {
            Some(trimmed.to_string())
        }
    }
}

/// Prepares a Stdio MCP command for spawning. It must not carry a `ProcessGroup` wrapper: `rmcp`
/// only cleans up servers that outlive their launcher (`npx`, `uvx`, `sh`) in a group it created
/// itself, which it does by default.
fn stdio_transport(cmd: tokio::process::Command) -> TokioChildProcessBuilder {
    let mut wrapped = CommandWrap::from(cmd);
    wrapped.wrap(KillOnDrop);
    TokioChildProcess::builder(wrapped)
        .stderr(Stdio::piped())
        .max_line_length(MAX_STDIO_LINE_BYTES)
}

/// Spawns a child-process MCP server over Stdio and completes the `initialize` handshake.
///
/// # Errors
///
/// Returns an error if the command is empty or missing from `PATH` (`PermanentConfigError`),
/// the child process fails to spawn, or the `initialize` handshake fails or times out.
pub async fn build_stdio_client<S: BuildHasher + Sync>(
    handler: BoxxyClientHandler,
    command_name: &str,
    args: &[String],
    env: &HashMap<String, String, S>,
    timeout_ms: u64,
) -> Result<RunningService<RoleClient, BoxxyClientHandler>> {
    let trimmed_cmd = command_name.trim();
    if trimmed_cmd.is_empty() {
        return Err(anyhow::Error::new(PermanentConfigError(
            "Stdio MCP server command cannot be empty".to_string(),
        )));
    }

    let mut cmd = rmcp::transport::which_command(trimmed_cmd).map_err(|e| {
        anyhow::Error::new(PermanentConfigError(format!(
            "Executable not found in PATH '{trimmed_cmd}': {e}"
        )))
    })?;
    cmd.args(args);

    // Scrub Boxxy internal/dev session markers before applying explicit server env overrides.
    for var_name in boxxy_sys_utils::env::scrubbed_pty_var_names() {
        cmd.env_remove(var_name);
    }
    for (k, v) in env {
        let key = k.trim();
        if !key.is_empty() {
            cmd.env(key, v);
        }
    }

    let (transport, stderr_opt) = stdio_transport(cmd)
        .spawn()
        .context("Failed to initialize Stdio MCP transport")?;

    let stderr_capture = stderr_opt.map(StderrStartupCapture::spawn);

    let init_timeout = Duration::from_millis(timeout_ms.max(MIN_TIMEOUT_MS));
    let init_res = tokio::time::timeout(init_timeout, serve_client(handler, transport)).await;

    let client = match init_res {
        Ok(Ok(client)) => {
            if let Some(capture) = &stderr_capture {
                capture.finish_startup();
            }
            client
        }
        Ok(Err(e)) => {
            tokio::task::yield_now().await;
            let detail = format_client_init_error(&e);
            let ctx_msg = stderr_capture
                .as_deref()
                .and_then(StderrStartupCapture::take_summary)
                .map_or_else(
                    || format!("Failed to initialize Stdio MCP client: {detail}"),
                    |stderr_tail| {
                        format!(
                            "Failed to initialize Stdio MCP client ({detail}; stderr: {stderr_tail})"
                        )
                    },
                );
            return Err(anyhow::Error::new(e).context(ctx_msg));
        }
        Err(elapsed) => {
            let ctx_msg = stderr_capture
                .as_deref()
                .and_then(StderrStartupCapture::take_summary)
                .map_or_else(
                    || {
                        format!(
                            "Timed out after {}ms waiting for Stdio MCP server '{trimmed_cmd}' to initialize",
                            init_timeout.as_millis()
                        )
                    },
                    |stderr_tail| {
                        format!(
                            "Timed out after {}ms waiting for Stdio MCP server '{trimmed_cmd}' to initialize (stderr: {stderr_tail})",
                            init_timeout.as_millis()
                        )
                    },
                );
            return Err(anyhow::Error::new(elapsed).context(ctx_msg));
        }
    };

    // Surface transport/server errors directly rather than masking them with stale cached pages.
    client
        .peer()
        .set_response_cache_config(ClientCacheConfig::default().with_serve_stale_on_error(false))
        .await;

    Ok(client)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::manager::McpClientManager;
    use rmcp::service::ClientInitializeError;

    #[tokio::test]
    async fn rejects_empty_or_whitespace_stdio_command_with_permanent_error() {
        let manager = McpClientManager::new();
        let handler = BoxxyClientHandler::new("empty-cmd", Arc::downgrade(&manager));
        let err = build_stdio_client(handler, "   ", &[], &HashMap::new(), 5_000)
            .await
            .err()
            .expect("empty command must fail");
        assert!(err.downcast_ref::<PermanentConfigError>().is_some());
    }

    #[tokio::test]
    async fn rejects_missing_binary_with_permanent_error() {
        let manager = McpClientManager::new();
        let handler = BoxxyClientHandler::new("missing-bin", Arc::downgrade(&manager));
        let err = build_stdio_client(
            handler,
            "boxxy_nonexistent_mcp_binary_9f8a7b6c",
            &[],
            &HashMap::new(),
            5_000,
        )
        .await
        .err()
        .expect("missing binary must fail");
        assert!(err.downcast_ref::<PermanentConfigError>().is_some());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn crashing_stdio_server_surfaces_stderr_diagnostic_and_preserves_typed_error() {
        let manager = McpClientManager::new();
        let handler = BoxxyClientHandler::new("crash-srv", Arc::downgrade(&manager));
        let args = vec![
            "-c".to_string(),
            "echo 'fatal: missing MCP_API_KEY env var' >&2; exit 1".to_string(),
        ];
        let err = build_stdio_client(handler, "sh", &args, &HashMap::new(), 5_000)
            .await
            .err()
            .expect("crashing stdio server must fail");

        assert!(
            err.downcast_ref::<ClientInitializeError>().is_some(),
            "Typed ClientInitializeError must remain downcastable in the anyhow chain"
        );
        let formatted = format!("{err:#}");
        assert!(
            formatted.contains("fatal: missing MCP_API_KEY env var"),
            "Expected captured stderr diagnostic in error, got: {formatted}"
        );
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn stdio_child_process_runs_as_own_process_group_leader() {
        let mut cmd = rmcp::transport::which_command("sh").expect("sh must be in PATH");
        cmd.args(["-c", "sleep 30"]);

        let (transport, _stderr) = stdio_transport(cmd)
            .spawn()
            .expect("wrapped child must spawn");

        let pid = transport.id().expect("running child must have a PID");
        let stat = std::fs::read_to_string(format!("/proc/{pid}/stat"))
            .expect("child /proc/<pid>/stat must be readable");
        // In `/proc/<pid>/stat`, fields after the closing `)` of comm are:
        // state(0), ppid(1), pgrp(2), ...
        let after_comm = stat.rsplit_once(')').expect("valid stat format").1;
        let pgrp: u32 = after_comm
            .split_whitespace()
            .nth(2)
            .expect("pgrp field")
            .parse()
            .expect("numeric pgrp");

        assert_eq!(
            pgrp, pid,
            "Stdio MCP child must be leader of its own process group for clean subtree shutdown"
        );

        if let Some(mut child) = transport.into_inner() {
            let _ = Box::into_pin(child.kill()).await;
        }
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn closing_stops_a_server_that_outlives_its_launcher() {
        fn is_running(pid: &str) -> bool {
            std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
                stat.rsplit_once(')')
                    .is_some_and(|(_, rest)| !rest.trim_start().starts_with('Z'))
            })
        }

        let dir = tempfile::tempdir().expect("tempdir");
        let pid_file = dir.path().join("pid");
        // The launcher exits on SIGTERM, but the server it started ignores the signal.
        let mut cmd = rmcp::transport::which_command("sh").expect("sh must be in PATH");
        cmd.env("PID_FILE", &pid_file).args([
            "-c",
            r#"sh -c 'trap "" TERM; echo $$ > "$PID_FILE"; while :; do sleep 0.1; done' >/dev/null 2>&1 & wait"#,
        ]);
        let (mut transport, _stderr) = stdio_transport(cmd).spawn().expect("launcher spawns");
        let mut pid = String::new();
        for _ in 0..200 {
            pid = std::fs::read_to_string(&pid_file).unwrap_or_default();
            if pid.ends_with('\n') {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let pid = pid.trim();
        assert!(is_running(pid), "the server started");

        transport.graceful_shutdown().await.expect("shutdown");
        // The kill takes a moment to arrive.
        for _ in 0..50 {
            if !is_running(pid) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let _ = std::process::Command::new("kill")
            .args(["-9", pid])
            .status();
        panic!("server {pid} outlived its launcher");
    }
}
