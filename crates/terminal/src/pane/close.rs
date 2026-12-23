//! Closing a pane: what the daemon does with its shell and conversation afterwards.

#![forbid(unsafe_code)]

use super::PaneState;
use crate::agent_manager::AgentManager;

/// What happens to the shells and conversations of closed panes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseFate {
    /// The daemon keeps them, to be brought back later.
    Background,
    Terminate,
}

/// What is left of a closed pane for the daemon to take care of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClosedPane {
    pub pane_id: String,
    pub pid: Option<u32>,
    /// The pane had a Claw conversation.
    pub had_session: bool,
    /// The title and the screen, which a background shell shows again when it comes back.
    pub snapshot: Vec<u8>,
}

impl PaneState {
    /// Lets go of the shell and the conversation without ending either.
    pub fn close(&mut self) -> ClosedPane {
        let mut snapshot = Vec::new();
        if let Some(title) = self.title.as_deref().filter(|t| !t.is_empty()) {
            snapshot.extend_from_slice(format!("\x1b]0;{title}\x07").as_bytes());
        }
        snapshot.extend_from_slice(&self.view.render_state.load().export_ansi_snapshot());
        self.backend = None;
        ClosedPane {
            pane_id: self.id.clone(),
            pid: self.pid.take(),
            had_session: self.let_go_of_claw_session(),
            snapshot,
        }
    }
}

impl ClosedPane {
    /// Carries out `fate` on the daemon. Failures are logged, since the pane is gone either way.
    pub async fn settle(self, agent: &AgentManager, fate: CloseFate) {
        // The daemon keeps an idle shell only while it has a conversation, so that goes first.
        let session = match fate {
            CloseFate::Background if self.had_session => agent.detach_holder(self.pane_id).await,
            CloseFate::Background => Ok(()),
            CloseFate::Terminate if self.had_session => agent.release_holder(self.pane_id).await,
            CloseFate::Terminate => agent.unregister_workspace_pane(self.pane_id).await,
        };
        if let Err(err) = session {
            log::warn!("Failed to settle the session of a closed pane: {err:#}");
        }
        let Some(pid) = self.pid else {
            return;
        };
        let keep = fate == CloseFate::Background;
        if let Err(err) = agent.set_persistence(pid, keep).await {
            log::warn!("Failed to set the persistence of pid {pid}: {err:#}");
        }
        let shell = if keep {
            agent
                .detach_with_snapshot(pid, self.snapshot)
                .await
                .map(|_| ())
        } else {
            // Interactive shells ignore SIGTERM, but not the end of their terminal.
            let _ = agent.signal_process_group(pid, libc::SIGTERM).await;
            agent.signal_process_group(pid, libc::SIGHUP).await
        };
        if let Err(err) = shell {
            log::warn!("Failed to settle pid {pid} of a closed pane: {err:#}");
        }
    }
}
