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
}

/// What the engine notes down about a command.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandMark {
    Background,
    Reported,
    /// Forgets a finished command. Its log stays only if the character was pointed to it.
    Dismissed,
}
