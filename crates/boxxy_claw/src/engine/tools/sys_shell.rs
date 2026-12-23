//! `sys_shell_exec`: commands the agent runs outside the user's terminal to read their output.

use super::ClawApprovalHandler;
use crate::engine::ClawEnvironment;
use crate::engine::vibe_guard::{is_read_only_command, is_safe_vibe_command};
use boxxy_core_toolbox::ApprovalHandler;
use rig::tool::{Tool, ToolContext};
use serde::{Deserialize, Serialize};
use std::sync::Arc;

const CANNOT_ASK: &str = "[NOT RUN: this command needs the user's approval, and a background worker cannot ask for it. Only read-only commands such as `git status`, `ls` or `cat` run here. Do not retry it; finish without it and name the command in your report so the main agent can run it.]";

#[derive(Deserialize)]
pub struct SysShellArgs {
    pub command: String,
    #[serde(default)]
    pub explanation: String,
    pub timeout_secs: Option<u64>,
}

#[derive(Serialize)]
pub struct SysShellOutput {
    pub stdout: String,
    pub stderr: String,
    pub exit_code: i32,
}

impl SysShellOutput {
    const fn failed(exit_code: i32, stderr: String) -> Self {
        Self {
            stdout: String::new(),
            stderr,
            exit_code,
        }
    }
}

/// Tool for executing host-level commands via `boxxy-agent` IPC
pub struct SysShellTool {
    pub env: Arc<dyn ClawEnvironment>,
    pub current_dir: String,
    pub approval: Arc<ClawApprovalHandler>,
}

impl SysShellTool {
    /// Asks the user unless the command is harmless or they chose not to be asked. Returns why
    /// it must not run.
    async fn refusal(&self, command: &str, explanation: String, cwd: &str) -> Option<String> {
        let settings = boxxy_settings::Settings::load();
        if !settings.ask_before_shell || is_read_only_command(command, cwd) {
            return None;
        }
        let (vibe_enabled, is_headless) = {
            let state = self.approval.state.lock().await;
            (state.vibe_enabled, state.is_headless)
        };
        if vibe_enabled && is_safe_vibe_command(command, cwd, &settings.vibe_trusted_dirs) {
            return None;
        }
        if is_headless {
            return Some(CANNOT_ASK.to_string());
        }
        self.approval.set_thinking(false).await;
        let outcome = self
            .approval
            .propose_background_command(command.to_string(), explanation)
            .await;
        self.approval.set_thinking(true).await;
        (!outcome.is_approved()).then(|| outcome.rejection_message())
    }
}

impl Tool for SysShellTool {
    const NAME: &'static str = "sys_shell_exec";

    type Error = std::io::Error;
    type Args = SysShellArgs;
    type Output = SysShellOutput;

    fn description(&self) -> String {
        "Execute non-interactive bash commands in the background on the host system (default 120s timeout, up to 180s) to inspect, build, or test (e.g. `git status`, `git diff`, `cargo check`, `cargo test`, `pytest`) without polluting the user's interactive terminal. Simple read-only commands run right away; the user may have to approve others first, so do not chain an inspection with a build. Prefer structured tools (`file_read`, `replace_in_file`, `grep_search`, `glob_search`, `list_processes`, `get_system_info`) when possible, and only resort to `sys_shell_exec` when no structured tool provides the needed detail. DO NOT use interactive commands (like `top` without `-b`, `less`, `vim`) or long-running servers (use `run_background_command` instead).".to_string()
    }

    fn parameters(&self) -> serde_json::Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "command": {
                    "type": "string",
                    "description": "The exact bash command to execute."
                },
                "explanation": {
                    "type": "string",
                    "description": "A brief, 1-sentence explanation of why you run it, shown to the user if they have to approve it."
                },
                "timeout_secs": {
                    "type": "integer",
                    "description": "Optional timeout in seconds (default: 120, max: 180)."
                }
            },
            "required": ["command", "explanation"]
        })
    }

    async fn call(
        &self,
        _context: &mut ToolContext,
        args: Self::Args,
    ) -> Result<Self::Output, Self::Error> {
        let timeout_secs = args.timeout_secs.unwrap_or(120).clamp(5, 180);
        self.approval
            .report_tool_started(Self::NAME.to_string())
            .await;
        boxxy_telemetry::track_tool_use(Self::NAME).await;
        let base_dir = self
            .approval
            .current_dir()
            .await
            .unwrap_or_else(|| self.current_dir.clone());

        let refusal = self
            .refusal(&args.command, args.explanation, &base_dir)
            .await;
        let out = if let Some(refusal) = refusal {
            SysShellOutput::failed(126, refusal)
        } else {
            let command = if base_dir.is_empty() {
                args.command
            } else {
                format!(
                    "cd '{}' && {}",
                    base_dir.replace('\'', "'\\''"),
                    args.command
                )
            };
            match tokio::time::timeout(
                std::time::Duration::from_secs(timeout_secs),
                self.env.exec_shell(command),
            )
            .await
            {
                Ok(Ok((exit_code, stdout, stderr))) => SysShellOutput {
                    stdout,
                    stderr,
                    exit_code,
                },
                Ok(Err(e)) => {
                    return Err(std::io::Error::other(format!("Environment Error: {e}")));
                }
                Err(_) => SysShellOutput::failed(
                    124,
                    format!(
                        "[ERROR: Command timed out after {timeout_secs} seconds. Pass a higher `timeout_secs` (up to 180) or narrow the test/build target.]"
                    ),
                ),
            }
        };
        self.approval
            .report_tool_result(
                Self::NAME.to_string(),
                serde_json::to_string(&out).unwrap_or_default(),
            )
            .await;
        Ok(out)
    }
}
