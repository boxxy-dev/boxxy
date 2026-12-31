//! What a character knows about the project the user is in.

mod instructions;
#[cfg(test)]
mod tests;

pub use boxxy_sys_utils::find_project_root;
pub use instructions::{InstructionFile, ProjectInstructions, load_project_instructions};

use crate::engine::ClawEngineEvent;
use crate::engine::session::SessionState;
use tokio::sync::Mutex;

/// Tells the UI which instruction files are in use, if that changed since the last time.
pub async fn announce_rules(
    state: &Mutex<SessionState>,
    tx_ui: &async_channel::Sender<ClawEngineEvent>,
    instructions: Option<&ProjectInstructions>,
) {
    let rules = instructions.map_or_default(ProjectInstructions::summary);
    {
        let mut state = state.lock().await;
        if state.is_headless || state.project_rules == rules {
            return;
        }
        state.project_rules.clone_from(&rules);
    }
    let _ = tx_ui
        .send(ClawEngineEvent::ProjectRulesChanged(rules))
        .await;
}
