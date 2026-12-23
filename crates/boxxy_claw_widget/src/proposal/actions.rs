//! What each proposal's buttons say and what they answer.

use boxxy_claw_protocol::{ClawMessage, DiffKind};

use super::Proposal;

impl Proposal {
    #[must_use]
    pub fn approve_label(&self) -> String {
        match self {
            Self::Command {
                target_pane_label: Some(label),
                ..
            } if !label.is_empty() => format!("Accept & Run in {label}"),
            Self::Command { .. } | Self::Bookmark { .. } => "Accept & Run".to_string(),
            Self::FileWrite { diff, .. } => match diff.as_ref().map(|d| d.kind) {
                Some(DiffKind::Created) => "Approve & Create",
                Some(DiffKind::Modified) => "Approve & Apply",
                _ => "Approve & Write",
            }
            .to_string(),
            Self::FileDelete { .. } => "Approve & Delete".to_string(),
            Self::BackgroundCommand { .. } => "Approve & Launch".to_string(),
            Self::KillProcess { .. } | Self::GetClipboard | Self::SetClipboard(_) | Self::None => {
                "Approve".to_string()
            }
        }
    }

    #[must_use]
    pub fn reject_label(&self) -> &'static str {
        match self {
            Self::Bookmark { .. } => "Close",
            _ => "Reject",
        }
    }

    /// What the text field of the card starts with, or `None` when the card has no field.
    #[must_use]
    pub fn field_text(&self) -> Option<&str> {
        match self {
            Self::Command { command, .. } => Some(command),
            Self::Bookmark { placeholders, .. } if !placeholders.is_empty() => Some(""),
            _ => None,
        }
    }

    /// The answer the engine waits for. A command that will run has none here: the engine hears
    /// about it once it is typed in. Bookmarks do not come from the engine.
    #[must_use]
    pub fn reply(&self, approved: bool) -> Option<ClawMessage> {
        Some(match self {
            Self::Command { .. } if !approved => ClawMessage::CancelPending,
            Self::Command { .. } | Self::Bookmark { .. } | Self::None => return None,
            Self::FileWrite { .. } => ClawMessage::FileWriteReply { approved },
            Self::FileDelete { .. } => ClawMessage::FileDeleteReply { approved },
            Self::KillProcess { .. } => ClawMessage::KillProcessReply { approved },
            Self::BackgroundCommand { .. } => ClawMessage::BackgroundCommandReply { approved },
            Self::GetClipboard => ClawMessage::GetClipboardReply { approved },
            Self::SetClipboard(_) => ClawMessage::SetClipboardReply { approved },
        })
    }
}

/// Fills `{{{name}}}` placeholders from `values`, which lists them in order between commas. The
/// last one may contain commas itself.
#[must_use]
pub fn fill_template(script: &str, placeholders: &[String], values: &str) -> String {
    let values = values.splitn(placeholders.len().max(1), ',');
    placeholders
        .iter()
        .zip(values)
        .fold(script.to_string(), |script, (name, value)| {
            script.replace(&format!("{{{{{{{name}}}}}}}"), value.trim())
        })
}
