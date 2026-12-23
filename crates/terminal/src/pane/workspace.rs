//! What the daemon hears of a pane, so that agents in other panes know what goes on there.
//! A pane with an agent of its own tells that one instead, except for its folder.

#![forbid(unsafe_code)]

use std::sync::LazyLock;

use super::PaneState;
use super::claw::{PROMPT_SNAPSHOT_LINES, SnapshotReply, await_snapshot};
use crate::agent_manager::AgentManager;

enum PaneReport {
    Folder(String),
    Status(String),
    CommandFinished {
        exit_code: i32,
        cwd: String,
        snapshot: Option<SnapshotReply>,
    },
}

/// One queue for all panes, since a late report must not replace a newer one.
static REPORTS: LazyLock<async_channel::Sender<(String, PaneReport)>> = LazyLock::new(|| {
    let (tx, rx) = async_channel::unbounded::<(String, PaneReport)>();
    boxxy_sys_utils::runtime().spawn(async move {
        while let Ok((pane_id, report)) = rx.recv().await {
            let sent = match crate::try_get_agent().await {
                Ok(agent) => report.send(agent, pane_id).await,
                Err(err) => Err(err),
            };
            if let Err(err) = sent {
                log::debug!("Could not tell the agent about a pane: {err:#}");
            }
        }
    });
    tx
});

impl PaneReport {
    async fn send(self, agent: &AgentManager, pane_id: String) -> anyhow::Result<()> {
        let none = String::new;
        match self {
            Self::Folder(cwd) => agent
                .update_workspace_pane(pane_id, cwd, none(), none(), none())
                .await
                .map(|_| ()),
            Self::Status(status) => agent
                .update_workspace_pane(pane_id, none(), none(), none(), status)
                .await
                .map(|_| ()),
            Self::CommandFinished {
                exit_code,
                cwd,
                snapshot,
            } => {
                let Some(snapshot) = await_snapshot(snapshot).await else {
                    return Ok(());
                };
                agent
                    .notify_pane_command_finished(pane_id, exit_code, snapshot, cwd)
                    .await
            }
        }
    }
}

/// How the daemon calls what a pane does.
pub(super) fn status_of(process: Option<&str>) -> String {
    process.map_or_else(|| "Idle".to_string(), |p| format!("Running: {p}"))
}

impl PaneState {
    fn report(&self, report: PaneReport) {
        // Without a shell the daemon does not know the pane.
        if self.pid.is_some() {
            let _ = REPORTS.try_send((self.id.clone(), report));
        }
    }

    pub(super) fn report_working_dir(&self) {
        if let Some(cwd) = self.working_dir.clone() {
            self.report(PaneReport::Folder(cwd));
        }
    }

    pub(super) fn report_status(&self) {
        let status = status_of(self.foreground_process.as_deref());
        self.report(PaneReport::Status(status));
    }

    pub(super) fn report_finished_to_workspace(&self, exit_code: i32) {
        if self.pid.is_some() {
            self.report(PaneReport::CommandFinished {
                exit_code,
                cwd: self.working_dir.clone().unwrap_or_default(),
                snapshot: self.request_snapshot(PROMPT_SNAPSHOT_LINES, 0),
            });
        }
    }
}
