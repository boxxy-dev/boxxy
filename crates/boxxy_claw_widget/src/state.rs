//! Exclusive interaction state and mode for the Claw overlay drawer.

use crate::proposal::Proposal;

/// The exclusive interaction state of the Claw overlay drawer.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub enum OverlayState {
    /// Agent is ready. No pending proposal, no active task visible to the drawer.
    #[default]
    Idle,
    /// Agent is actively processing — LLM turn or blocking tool execution.
    /// Input remains enabled so follow-up messages enqueue cleanly.
    Thinking,
    /// A non-blocking background task is in flight; no user action required.
    Pending,
    /// Waiting for the user to approve or reject a proposal before continuing.
    Action(Proposal),
}

/// Operating mode of the slide-down terminal overlay.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum OverlayMode {
    #[default]
    Claw,
    Bookmark,
}
