//! What a character knows about the project the user is in.

mod instructions;
#[cfg(test)]
mod tests;

pub use instructions::{InstructionFile, ProjectInstructions, load_project_instructions};

use crate::engine::ClawEngineEvent;
use crate::engine::session::SessionState;
use std::path::{Path, PathBuf};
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

/// The nearest folder with `.git`, from `cwd` upwards, or `cwd` itself without one.
///
/// `.git` may be a file, as in worktrees and submodules. `home` and `/` are never projects, and
/// nothing above `home` is searched. Both paths must be canonical.
#[must_use]
pub fn find_project_root(cwd: &Path, home: Option<&Path>) -> Option<PathBuf> {
    if cwd.parent().is_none() || home.is_some_and(|h| h.starts_with(cwd)) {
        return None;
    }
    let root = cwd
        .ancestors()
        .take_while(|dir| dir.parent().is_some() && home != Some(*dir))
        .find(|dir| dir.join(".git").exists())
        .unwrap_or(cwd);
    Some(root.to_path_buf())
}
