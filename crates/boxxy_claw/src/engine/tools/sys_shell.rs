//! `sys_shell_exec`: commands the agent runs outside the user's terminal to read their output.
//! `stop_command` ends one that went on in the background.

use super::ClawApprovalHandler;
use crate::engine::ClawEnvironment;
use crate::engine::permissions::{CommandRequest, Place, decide_command, offer_for_command};
use boxxy_claw_protocol::{ClawMessage, CommandInfo, CommandMark, CommandState};
use boxxy_core_toolbox::ApprovalHandler;
use rig::tool::{Tool, ToolContext};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use std::time::Duration;

const DEFAULT_WAIT_SECS: u64 = 120;
const MAX_WAIT_SECS: u64 = 600;
/// Long enough to see a server that fails to start.
const BACKGROUND_WAIT: Duration = Duration::from_secs(2);
const MAX_OUTPUT_BYTES: usize = 50 * 1024;

const CANNOT_ASK: &str = "[NOT RUN: this command needs the user's approval, and a background worker cannot ask for it. Only read-only commands such as `git status`, `ls` or `cat`, and those the user always allows in this project, run here. Do not retry it; finish without it and name the command in your report so the main agent can run it.]";

#[derive(Deserialize)]
pub struct SysShellArgs {
    pub command: String,
    #[serde(default)]
    pub explanation: String,
    pub timeout_secs: Option<u64>,
    #[serde(default)]
    pub background: bool,
}

#[derive(Serialize)]
pub struct SysShellOutput {
    /// Normal and error output together.
    pub output: String,
    /// `None` while it runs.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub log_path: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Serialize)]
struct ShownResult<'a> {
    command: &'a str,
    #[serde(flatten)]
    out: &'a SysShellOutput,
}

impl SysShellOutput {
    const fn ended(exit_code: Option<i32>, output: String) -> Self {
        Self {
            output,
            exit_code,
            id: None,
            log_path: None,
            note: None,
        }
    }

    const fn not_run(reason: String) -> Self {
        Self::ended(Some(126), reason)
    }

    fn still_running(info: CommandInfo, output: String) -> Self {
        Self {
            output,
            exit_code: None,
            note: Some(format!(
                "Still running in the background. You are told by itself when it ends, also after your reply, so do not wait for it or check it again and again. Do something else, or finish your reply and say that it is running. Look into the log only if you need its output now. `stop_command` with id `{}` ends it.",
                info.id
            )),
            id: Some(info.id),
            log_path: Some(info.log_path),
        }
    }
}

/// Ends a command nobody waits for any more, for example because the user stopped the turn.
struct StopOnDrop {
    env: Arc<dyn ClawEnvironment>,
    id: Option<String>,
}

impl Drop for StopOnDrop {
    fn drop(&mut self) {
        let Some(id) = self.id.take() else { return };
        let Ok(runtime) = tokio::runtime::Handle::try_current() else {
            return;
        };
        let env = self.env.clone();
        runtime.spawn(async move {
            if env.stop_command(id.clone()).await.is_ok() {
                let _ = env.mark_command(id, CommandMark::Dismissed).await;
            }
        });
    }
}

/// Tool for executing host-level commands via `boxxy-agent` IPC
pub struct SysShellTool {
    pub env: Arc<dyn ClawEnvironment>,
    pub current_dir: String,
    pub approval: Arc<ClawApprovalHandler>,
}

impl SysShellTool {
    /// Asks the user unless [`decide_command`] allows the command. Returns why it must not run.
    async fn refusal(&self, command: &str, explanation: String, cwd: &str) -> Option<String> {
        let (vibe, is_headless) = {
            let state = self.approval.state.lock().await;
            (state.vibe_enabled, state.is_headless)
        };
        let request = CommandRequest {
            command,
            cwd,
            cwd_is_known: true,
            place: Place::OwnShell,
            vibe,
        };
        let settings = boxxy_settings::Settings::load();
        if decide_command(&settings, request).is_allowed() {
            return None;
        }
        if is_headless {
            return Some(CANNOT_ASK.to_string());
        }
        let (rule, trust_folder) = offer_for_command(&settings, request);
        self.approval.set_thinking(false).await;
        let outcome = self
            .approval
            .propose_command(command.to_string(), explanation, rule, trust_folder)
            .await;
        self.approval.set_thinking(true).await;
        (!outcome.is_approved()).then(|| outcome.rejection_message())
    }

    async fn run(&self, args: SysShellArgs, cwd: String) -> anyhow::Result<SysShellOutput> {
        let session_id = self.approval.session_id.clone();
        let started = self
            .env
            .start_command(session_id.clone(), args.command, cwd)
            .await;
        let id = match started {
            Ok(info) => info.id,
            Err(e) => {
                return Ok(SysShellOutput::not_run(format!("[NOT RUN: {e}]")));
            }
        };
        let mut guard = StopOnDrop {
            env: self.env.clone(),
            id: Some(id.clone()),
        };

        // A worker is gone after its reply, so nobody could tell it how the command ended.
        let is_headless = self.approval.state.lock().await.is_headless;
        let limit = if args.background && !is_headless {
            BACKGROUND_WAIT
        } else {
            let default = if is_headless {
                MAX_WAIT_SECS
            } else {
                DEFAULT_WAIT_SECS
            };
            Duration::from_secs(args.timeout_secs.unwrap_or(default).clamp(1, MAX_WAIT_SECS))
        };
        let mut info = self.env.wait_command(id.clone(), Some(limit)).await?;

        let mut note = None;
        if info.is_running() && is_headless {
            info = self.env.stop_command(id.clone()).await?;
            note = Some(format!(
                "Stopped after {} seconds, because a background worker cannot wait longer. Name the command in your report so the main agent can run it.",
                limit.as_secs()
            ));
        } else if info.is_running() {
            // The mark comes first: it may end right now, and then it has to be reported.
            self.env
                .mark_command(id.clone(), CommandMark::Background)
                .await?;
            guard.id = None;
            let tx_self = self.approval.state.lock().await.tx_self.clone();
            let _ = tx_self
                .send(ClawMessage::CommandsChanged {
                    session_id: session_id.clone(),
                })
                .await;
            crate::engine::commands::watch(self.env.clone(), id.clone(), session_id);
            let output = self.env.command_output(id, MAX_OUTPUT_BYTES).await?;
            return Ok(SysShellOutput::still_running(info, output));
        } else if info.state == CommandState::Stopped {
            note = Some("It was stopped before it was done.".to_string());
        }

        let output = self
            .env
            .command_output(id.clone(), MAX_OUTPUT_BYTES)
            .await?;
        guard.id = None;
        let _ = self.env.mark_command(id, CommandMark::Dismissed).await;
        let mut out = SysShellOutput::ended(info.exit_code, output);
        out.note = note;
        Ok(out)
    }
}

impl Tool for SysShellTool {
    const NAME: &'static str = "sys_shell_exec";

    type Error = std::io::Error;
    type Args = SysShellArgs;
    type Output = SysShellOutput;

    fn description(&self) -> String {
        "Execute non-interactive bash commands on the host system to inspect, build, test or serve (e.g. `git status`, `cargo test`, `pytest`, `npm run dev`) without polluting the user's interactive terminal. Waits up to `timeout_secs` (default 120, max 600). A command that takes longer is not killed: it goes on in the background, you get its id, log path and the output so far, and you are told by itself when it ends. Set `background` for dev servers, watchers and builds you do not want to wait for. Read a log with `file_read` or `grep_search`, and end a command with `stop_command`. Background commands end with the user's pane. Simple read-only commands and those the user always allows in this project run right away; the user may have to approve others first, so do not chain an inspection with a build. Prefer structured tools (`file_read`, `replace_in_file`, `grep_search`, `glob_search`, `list_processes`, `get_system_info`) when possible, and only resort to `sys_shell_exec` when no structured tool provides the needed detail. DO NOT use interactive commands (like `top` without `-b`, `less`, `vim`), and do not add `&` or `nohup`.".to_string()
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
                    "description": "How long to wait before the command goes on in the background (default: 120, max: 600)."
                },
                "background": {
                    "type": "boolean",
                    "description": "Do not wait for the command, except for a moment to see whether it fails to start."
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
        self.approval
            .report_tool_started(Self::NAME.to_string())
            .await;
        boxxy_telemetry::track_tool_use(Self::NAME).await;
        let base_dir = self
            .approval
            .current_dir()
            .await
            .unwrap_or_else(|| self.current_dir.clone());

        let command = args.command.clone();
        let refusal = self
            .refusal(&args.command, args.explanation.clone(), &base_dir)
            .await;
        let out = if let Some(refusal) = refusal {
            SysShellOutput::not_run(refusal)
        } else {
            self.run(args, base_dir)
                .await
                .map_err(|e| std::io::Error::other(format!("Environment Error: {e}")))?
        };
        // The model knows its own command, the conversation shows it.
        let shown = ShownResult {
            command: &command,
            out: &out,
        };
        self.approval.finish_tool(Self::NAME, &shown).await;
        Ok(out)
    }
}

#[derive(Deserialize)]
pub struct StopCommandArgs {
    pub id: String,
}

pub struct StopCommandTool {
    pub env: Arc<dyn ClawEnvironment>,
    pub approval: Arc<ClawApprovalHandler>,
}

impl StopCommandTool {
    async fn stop(&self, id: String) -> anyhow::Result<SysShellOutput> {
        let commands = self
            .env
            .list_commands(self.approval.session_id.clone())
            .await?;
        let Some(before) = commands.into_iter().find(|c| c.id == id) else {
            return Ok(SysShellOutput::not_run(format!(
                "Error: this conversation has no command `{id}`."
            )));
        };
        let info = self.env.stop_command(id.clone()).await?;
        let output = self
            .env
            .command_output(id.clone(), MAX_OUTPUT_BYTES)
            .await?;
        self.env.mark_command(id, CommandMark::Reported).await?;
        // Stopping it was the goal, so its exit code would look like a failure.
        let mut out = SysShellOutput::ended(None, output);
        out.log_path = Some(info.log_path);
        out.note = Some(if before.is_running() {
            "Stopped.".to_string()
        } else {
            format!(
                "It had already ended with exit code {}.",
                info.exit_code.unwrap_or(-1)
            )
        });
        Ok(out)
    }
}

impl Tool for StopCommandTool {
    const NAME: &'static str = "stop_command";

    type Error = std::io::Error;
    type Args = StopCommandArgs;
    type Output = SysShellOutput;

    fn description(&self) -> String {
        "End a command that `sys_shell_exec` left running in the background, together with everything it started. Returns the end of its output.".to_string()
    }

    fn parameters(&self) -> serde_json::Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "id": {
                    "type": "string",
                    "description": "The id that `sys_shell_exec` returned."
                }
            },
            "required": ["id"]
        })
    }

    async fn call(
        &self,
        _context: &mut ToolContext,
        args: Self::Args,
    ) -> Result<Self::Output, Self::Error> {
        self.approval.begin_tool(Self::NAME).await;
        let out = self
            .stop(args.id)
            .await
            .map_err(|e| std::io::Error::other(format!("Environment Error: {e}")))?;
        self.approval.finish_tool(Self::NAME, &out).await;
        Ok(out)
    }
}
