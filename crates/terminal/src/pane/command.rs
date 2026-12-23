//! The command that runs in a pane: how long it took, and what it leaves behind.

#![forbid(unsafe_code)]

use std::time::{Duration, Instant};

use super::PaneState;

/// A command in front of the shell. Shells without integration only show it by its program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RunningCommand {
    pub since: Instant,
    /// The last program that it ran.
    pub program: Option<String>,
    /// It took over the whole terminal at some point.
    pub full_screen: bool,
}

impl RunningCommand {
    #[must_use]
    pub fn elapsed(&self) -> Duration {
        self.since.elapsed()
    }
}

impl PaneState {
    /// Notes that a command runs, which may be the one that is known already.
    pub(super) fn start_command(&mut self, program: Option<String>) {
        let full_screen = self.is_full_screen();
        let command = self.running_command.get_or_insert_with(|| RunningCommand {
            since: Instant::now(),
            program: None,
            full_screen,
        });
        if program.is_some() {
            command.program = program;
        }
    }

    /// Sets the program that the agent sees in front of the shell; empty when there is none.
    /// Returns the command that ended with it.
    pub fn set_foreground_process(&mut self, process: String) -> Option<RunningCommand> {
        let process = Some(process).filter(|p| !p.trim().is_empty());
        let ended = if process.is_some() {
            self.start_command(process.clone());
            None
        } else {
            if self.foreground_process.is_some() {
                self.title = None;
            }
            self.running_command.take()
        };
        self.foreground_process = process;
        self.report_foreground_process();
        ended
    }

    /// A full-screen program names the terminal after itself, which is over when it leaves.
    pub(super) fn follow_alt_screen(&mut self, entered: bool) {
        if !entered {
            self.title = None;
        } else if let Some(command) = &mut self.running_command {
            command.full_screen = true;
        }
    }
}
