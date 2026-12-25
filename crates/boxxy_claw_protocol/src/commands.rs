//! Commands a character runs outside the user's terminal.

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CommandState {
    Running,
    /// Ended by itself, also if a signal from elsewhere ended it.
    Exited,
    /// Ended because someone asked for it.
    Stopped,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommandInfo {
    pub id: String,
    /// The conversation it belongs to.
    pub session_id: String,
    pub command: String,
    pub cwd: String,
    pub state: CommandState,
    /// `128 + signal` if a signal ended it. `None` while it runs.
    pub exit_code: Option<i32>,
    pub started_at: DateTime<Utc>,
    pub finished_at: Option<DateTime<Utc>>,
    /// Normal and error output together.
    pub log_path: String,
    /// The latest line of output with text in it, without colours.
    pub last_line: String,
    /// The character went on without waiting for it.
    pub background: bool,
    /// The character knows how it ended.
    pub reported: bool,
    /// Left out of the list the user sees.
    #[serde(default)]
    pub hidden: bool,
}

impl CommandInfo {
    #[must_use]
    pub fn is_running(&self) -> bool {
        self.state == CommandState::Running
    }

    /// Whether the character still has to be told how it ended.
    #[must_use]
    pub fn needs_report(&self) -> bool {
        self.background && !self.reported && !self.is_running()
    }

    /// How long it ran, or has been running at `now`: `12s`, `3m 20s`, `1h 5m`.
    #[must_use]
    pub fn run_time(&self, now: DateTime<Utc>) -> String {
        let end = self.finished_at.unwrap_or(now);
        let secs = (end - self.started_at).num_seconds().max(0);
        match (secs / 3600, secs / 60 % 60, secs % 60) {
            (0, 0, s) => format!("{s}s"),
            (0, m, s) => format!("{m}m {s}s"),
            (h, m, _) => format!("{h}h {m}m"),
        }
    }

    /// How it ended, for the user. `None` while it runs.
    #[must_use]
    pub fn result_label(&self) -> Option<String> {
        let at = self.finished_at?;
        let time = self.run_time(at);
        Some(match (self.state, self.exit_code) {
            (CommandState::Running, _) => return None,
            (CommandState::Stopped, _) => format!("Stopped after {time}"),
            (CommandState::Exited, None | Some(0)) => format!("Finished after {time}"),
            (CommandState::Exited, Some(code)) => {
                format!("Failed after {time} (exit code {code})")
            }
        })
    }

    /// Whether it ended by itself with an error.
    #[must_use]
    pub fn failed(&self) -> bool {
        self.state == CommandState::Exited && self.exit_code.is_some_and(|code| code != 0)
    }
}

/// What the engine notes down about a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandMark {
    Background,
    Reported,
    /// Takes it off the user's list. The character is still told how it ended.
    Hidden,
    /// Forgets a finished command. Its log stays only if the character was pointed to it.
    Dismissed,
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeDelta;

    #[test]
    fn results_say_how_and_when_a_command_ended() {
        let start = Utc::now();
        let mut command = CommandInfo {
            id: "cmd-1".into(),
            session_id: "chat".into(),
            command: "make".into(),
            cwd: "/".into(),
            state: CommandState::Running,
            exit_code: None,
            started_at: start,
            finished_at: None,
            log_path: "/log".into(),
            last_line: String::new(),
            background: true,
            reported: false,
            hidden: false,
        };
        for (secs, time) in [(-3, "0s"), (12, "12s"), (200, "3m 20s"), (3_900, "1h 5m")] {
            assert_eq!(command.run_time(start + TimeDelta::seconds(secs)), time);
        }
        assert_eq!(command.result_label(), None);

        command.finished_at = Some(start + TimeDelta::seconds(200));
        for (state, code, label, failed) in [
            (CommandState::Exited, 0, "Finished after 3m 20s", false),
            (
                CommandState::Exited,
                101,
                "Failed after 3m 20s (exit code 101)",
                true,
            ),
            (CommandState::Stopped, 143, "Stopped after 3m 20s", false),
        ] {
            command.state = state;
            command.exit_code = Some(code);
            assert_eq!(command.result_label().as_deref(), Some(label));
            assert_eq!(command.failed(), failed);
        }
    }
}
