//! Commands the character left running: telling the conversation when they end, and what the
//! model reads about them. The commands themselves live in the runner behind `ClawEnvironment`.

use crate::engine::{ClawEnvironment, ClawMessage};
use boxxy_claw_protocol::{CommandInfo, CommandMark, CommandState};
use std::fmt::Write as _;
use std::sync::Arc;

/// Stays in the history, so it is short. The rest is in the log.
const REPORT_OUTPUT_BYTES: usize = 4 * 1024;
const MAX_COMMAND_CHARS: usize = 200;

pub(crate) const WAKE_PROMPT: &str = "WAKEUP: Something you left running in the background has ended. See FINISHED COMMANDS. Go on with what waited for it, or tell the user briefly how it went.";

/// Waits for the end of a background command and tells whichever pane then has the conversation.
pub(crate) fn watch(env: Arc<dyn ClawEnvironment>, id: String, session_id: String) {
    tokio::spawn(async move {
        if env.wait_command(id, None).await.is_err() {
            return;
        }
        let workspace = crate::registry::workspace::global_workspace().await;
        // Without a pane the next turn after `/resume` reports it.
        if let Some(tx) = workspace.get_session_tx(&session_id).await {
            let _ = tx
                .send(ClawMessage::BackgroundCommandEnded { session_id })
                .await;
        }
    });
}

/// The commands that ended by themselves and that the model does not know about.
pub(crate) async fn ended_unseen(env: &dyn ClawEnvironment, session_id: &str) -> Vec<CommandInfo> {
    let mut commands = env
        .list_commands(session_id.to_string())
        .await
        .unwrap_or_default();
    commands.retain(|c| c.needs_report() && c.state == CommandState::Exited);
    commands
}

/// Ends the running commands of a conversation without making the caller wait.
pub(crate) fn stop_all(env: Arc<dyn ClawEnvironment>, session_id: String, forget: bool) {
    tokio::spawn(async move {
        let commands = env.list_commands(session_id).await.unwrap_or_default();
        futures_util::future::join_all(commands.into_iter().map(|command| {
            let env = env.clone();
            async move {
                if command.is_running() {
                    let _ = env.stop_command(command.id.clone()).await;
                }
                if forget {
                    let _ = env.mark_command(command.id, CommandMark::Dismissed).await;
                }
            }
        }))
        .await;
    });
}

#[derive(Default)]
pub(crate) struct TurnCommands {
    /// Stays in the history.
    pub finished: String,
    /// Only for this turn.
    pub running: String,
    finished_ids: Vec<String>,
}

impl TurnCommands {
    pub(crate) async fn load(env: &dyn ClawEnvironment, session_id: &str) -> Self {
        let commands = env
            .list_commands(session_id.to_string())
            .await
            .unwrap_or_default();
        let mut out = Self::default();
        for command in commands.iter().filter(|c| c.background) {
            if command.is_running() {
                let _ = write!(
                    out.running,
                    "\n- {}, for {}",
                    describe(command),
                    duration(command)
                );
            } else if command.needs_report() {
                let output = env
                    .command_output(command.id.clone(), REPORT_OUTPUT_BYTES)
                    .await
                    .unwrap_or_else(|e| format!("[The output cannot be read: {e}]"));
                let _ = write!(
                    out.finished,
                    "\n{} {} after {}. Output:\n```\n{}\n```",
                    describe(command),
                    outcome(command),
                    duration(command),
                    output.trim_end()
                );
                out.finished_ids.push(command.id.clone());
            }
        }
        if !out.finished.is_empty() {
            out.finished
                .insert_str(0, "--- FINISHED COMMANDS (sys_shell_exec) ---");
        }
        if !out.running.is_empty() {
            out.running.insert_str(
                0,
                "--- COMMANDS STILL RUNNING (you are told when they end) ---",
            );
        }
        out
    }

    /// Call it once the history has the report.
    pub(crate) async fn mark_reported(&self, env: &dyn ClawEnvironment) {
        for id in &self.finished_ids {
            let _ = env.mark_command(id.clone(), CommandMark::Reported).await;
        }
    }
}

fn describe(command: &CommandInfo) -> String {
    format!(
        "`{}` (id `{}`, log `{}`)",
        short(&command.command),
        command.id,
        command.log_path
    )
}

fn outcome(command: &CommandInfo) -> String {
    match (command.state, command.exit_code) {
        (CommandState::Stopped, _) => "was stopped".to_string(),
        (_, Some(code)) => format!("ended with exit code {code}"),
        (_, None) => "ended".to_string(),
    }
}

/// The line the user sees above the reply nobody asked for.
pub(crate) fn notice(commands: &[CommandInfo]) -> String {
    let lines: Vec<String> = commands
        .iter()
        .map(|c| {
            let command = short(&c.command);
            let time = duration(c);
            match c.exit_code {
                Some(0) => format!("✅ `{command}` finished after {time}"),
                Some(code) => format!("❌ `{command}` failed after {time} (exit code {code})"),
                None => format!("`{command}` ended after {time}"),
            }
        })
        .collect();
    lines.join("\n\n")
}

/// One line without backticks, which would end the code span around it.
fn short(command: &str) -> String {
    let line = command
        .trim()
        .lines()
        .next()
        .unwrap_or_default()
        .replace('`', "'");
    let mut out: String = line.chars().take(MAX_COMMAND_CHARS).collect();
    if out.len() < line.len() || command.trim().lines().nth(1).is_some() {
        out.push('…');
    }
    out
}

fn duration(command: &CommandInfo) -> String {
    let end = command.finished_at.unwrap_or_else(chrono::Utc::now);
    let secs = (end - command.started_at).num_seconds().max(0);
    match (secs / 3600, secs / 60 % 60, secs % 60) {
        (0, 0, s) => format!("{s}s"),
        (0, m, s) => format!("{m}m {s}s"),
        (h, m, _) => format!("{h}h {m}m"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{TimeDelta, Utc};

    #[test]
    fn the_notice_names_each_command_and_its_result() {
        let start = Utc::now();
        let command = |command: &str, exit_code, secs| CommandInfo {
            id: "cmd-1".into(),
            session_id: "chat".into(),
            command: command.into(),
            cwd: "/".into(),
            state: CommandState::Exited,
            exit_code: Some(exit_code),
            started_at: start,
            finished_at: Some(start + TimeDelta::seconds(secs)),
            log_path: "/log".into(),
            last_line: String::new(),
            background: true,
            reported: false,
        };
        assert_eq!(
            notice(&[
                command("cargo test", 0, 200),
                command("echo `date`\nfalse", 1, 3700)
            ]),
            "✅ `cargo test` finished after 3m 20s\n\n\
             ❌ `echo 'date'…` failed after 1h 1m (exit code 1)"
        );
    }
}
