//! Whether a tool may act right away or has to ask the user first.
//!
//! Every tool asks here, so the reasons not to ask are in one place: the command only reads, Vibe
//! Mode trusts the folder, or the user always allows the command in this project. The checks of
//! the first two are in [`super::vibe_guard`].

mod project_rules;
mod tools;
mod trust;

#[cfg(test)]
mod attack_tests;
#[cfg(test)]
mod tests;

pub use trust::{folder_for_file, offer_for_command};

use super::vibe_guard::{
    is_read_only_command, is_safe_vibe_command, is_safe_vibe_command_entering, is_safe_vibe_path,
    is_safe_vibe_path_elsewhere,
};
use boxxy_claw_protocol::CommandRule;
use boxxy_settings::Settings;

/// Where a command would run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// In a `bash` of its own, outside the user's terminal.
    OwnShell,
    /// Typed into the user's terminal.
    Terminal,
    /// Typed into the user's terminal too, but only suggested in a reply. The user's rules are
    /// for commands the character asked to run, so they do not start it.
    Reply,
}

#[derive(Debug, Clone, Copy)]
pub struct CommandRequest<'a> {
    pub command: &'a str,
    pub cwd: &'a str,
    /// False when the folder is only a guess. The rules of its project do not count then.
    pub cwd_is_known: bool,
    pub place: Place,
    pub vibe: bool,
}

/// Why a tool need not ask.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    /// The user turned asking off.
    NeverAsk,
    ReadOnly,
    Vibe,
    ProjectRule,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Decision {
    Allow(Reason),
    /// `rule` is what would make this command run without asking, if there is such a rule.
    Ask {
        rule: Option<CommandRule>,
    },
}

impl Decision {
    #[must_use]
    pub const fn is_allowed(&self) -> bool {
        matches!(self, Self::Allow(_))
    }

    #[must_use]
    pub fn into_rule(self) -> Option<CommandRule> {
        match self {
            Self::Allow(_) => None,
            Self::Ask { rule } => rule,
        }
    }
}

/// Looks at the disk, to follow symlinks and find the project.
#[must_use]
pub fn decide_command(settings: &Settings, request: CommandRequest<'_>) -> Decision {
    let CommandRequest {
        command,
        cwd,
        cwd_is_known,
        place,
        vibe,
    } = request;
    if place == Place::OwnShell {
        if !settings.ask_before_shell {
            return Decision::Allow(Reason::NeverAsk);
        }
        if is_read_only_command(command, cwd) {
            return Decision::Allow(Reason::ReadOnly);
        }
    } else if is_typed_differently(command) {
        return Decision::Ask { rule: None };
    } else if vibe && is_read_only_command(command, cwd) {
        // Without Vibe Mode, nothing is typed into the user's terminal unasked.
        return Decision::Allow(Reason::ReadOnly);
    }
    let trusted = &settings.vibe_trusted_dirs;
    if vibe
        && (is_safe_vibe_command(command, cwd, trusted)
            || is_safe_vibe_command_entering(command, cwd, trusted))
    {
        return Decision::Allow(Reason::Vibe);
    }
    if place == Place::Reply || !cwd_is_known {
        return Decision::Ask { rule: None };
    }
    project_rules::decide(settings, command, cwd)
}

/// Whether a file may be written without asking.
#[must_use]
pub fn may_write_file(settings: &Settings, path: &str, cwd: &str, vibe: bool) -> bool {
    let trusted = &settings.vibe_trusted_dirs;
    vibe && (is_safe_vibe_path(path, cwd, trusted)
        || is_safe_vibe_path_elsewhere(path, cwd, trusted))
}

/// Whether an interactive shell may do something else with `command` than the checks assume. They
/// read it like `bash -c`, but here it goes through the line editor, where a carriage return is
/// Enter and Ctrl+U clears the line, and then to whatever shell the user has.
fn is_typed_differently(command: &str) -> bool {
    let mut in_single = false;
    let mut in_double = false;
    let mut chars = command.chars().peekable();
    let mut backslashes = 0;
    while let Some(c) = chars.next() {
        if c.is_control() && c != '\n' {
            return true;
        }
        let escaped = backslashes % 2 == 1;
        backslashes = if c == '\\' { backslashes + 1 } else { 0 };
        match c {
            // In fish, `\'` does not end the quotes.
            '\'' if in_single => {
                if escaped {
                    return true;
                }
                in_single = false;
            }
            '\'' if !in_double && !escaped => in_single = true,
            '"' if !in_single && !escaped => in_double = !in_double,
            // `!word` stands for an earlier command.
            '!' if !in_single && !escaped => {
                let next = chars.peek().copied().unwrap_or(' ');
                if !(next.is_whitespace() || matches!(next, '=' | '"')) {
                    return true;
                }
            }
            _ => {}
        }
    }
    false
}
