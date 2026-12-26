//! UI-shaped, host-agnostic description of an agent proposal.

mod actions;
mod view;

pub use actions::fill_template;
pub(crate) use view::proposal_card_view;
pub use view::proposal_field_key;

use boxxy_claw_protocol::CommandRule;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Proposal {
    None,
    Command {
        command: String,
        /// What "Always allow" would allow. The app keeps it in step with the edited command.
        rule: Option<CommandRule>,
        /// Where it would run, if a rule can cover it at all.
        cwd: Option<String>,
        target_pane_id: Option<String>,
        target_pane_label: Option<String>,
    },
    Bookmark {
        filename: String,
        script: String,
        placeholders: Vec<String>,
    },
    FileWrite {
        path: String,
        content: String,
        diff: Option<boxxy_claw_protocol::FileDiff>,
    },
    FileDelete {
        path: String,
    },
    KillProcess {
        pid: u32,
        name: String,
    },
    BackgroundCommand {
        command: String,
        explanation: String,
        rule: Option<CommandRule>,
    },
    GetClipboard,
    SetClipboard(String),
}
