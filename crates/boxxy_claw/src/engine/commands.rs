//! Commands the character left running: telling the conversation when they end, and what the
//! model reads about them. The commands themselves live in the runner behind `ClawEnvironment`.

use crate::engine::session::SessionState;
use crate::engine::{ClawEngineEvent, ClawEnvironment, ClawMessage};
use boxxy_claw_protocol::{CommandInfo, CommandMark, CommandState};
use std::fmt::Write as _;
use std::sync::Arc;
use tokio::sync::Mutex;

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
                .send(ClawMessage::CommandsChanged {
                    session_id: session_id.clone(),
                })
                .await;
            let _ = tx
                .send(ClawMessage::BackgroundCommandEnded { session_id })
                .await;
        }
    });
}

/// Sends the user's list of commands if it changed since the last time, or in any case if the
/// pane has to learn it again. Only the session's own loop calls it, so an older list never
/// arrives after a newer one.
pub(crate) async fn announce(
    env: &dyn ClawEnvironment,
    session_id: &str,
    state: &Mutex<SessionState>,
    tx_ui: &async_channel::Sender<ClawEngineEvent>,
    always: bool,
) {
    let mut commands = env
        .list_commands(session_id.to_string())
        .await
        .unwrap_or_default();
    commands.retain(|c| c.background && !c.hidden);
    {
        let mut state = state.lock().await;
        if state.is_headless || (!always && state.commands == commands) {
            return;
        }
        state.commands.clone_from(&commands);
    }
    let _ = tx_ui.send(ClawEngineEvent::CommandsChanged(commands)).await;
}

/// Ends a command of this conversation for the user, without making the caller wait.
pub(crate) async fn stop(env: Arc<dyn ClawEnvironment>, session_id: &str, id: String) {
    if find(env.as_ref(), session_id, &id).await.is_some() {
        // `watch` tells the UI when it is gone.
        tokio::spawn(async move { env.stop_command(id).await });
    }
}

/// Takes a finished command off the user's list.
pub(crate) async fn dismiss(env: &dyn ClawEnvironment, session_id: &str, id: String) {
    let command = find(env, session_id, &id).await;
    if command.is_some_and(|c| !c.is_running()) {
        let _ = env.mark_command(id, CommandMark::Hidden).await;
    }
}

async fn find(env: &dyn ClawEnvironment, session_id: &str, id: &str) -> Option<CommandInfo> {
    let commands = env.list_commands(session_id.to_string()).await.ok()?;
    commands.into_iter().find(|c| c.id == id)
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
        if forget {
            // They must not show up in the next conversation while they end.
            for command in &commands {
                let _ = env
                    .mark_command(command.id.clone(), CommandMark::Hidden)
                    .await;
            }
        }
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
                    command.run_time(chrono::Utc::now())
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
                    command.run_time(chrono::Utc::now()),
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
            let time = c.run_time(chrono::Utc::now());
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
            hidden: false,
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
