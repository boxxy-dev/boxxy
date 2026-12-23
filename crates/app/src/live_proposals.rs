//! Runs what the user approved in a Claw drawer: commands and bookmark scripts.

#![forbid(unsafe_code)]

use std::path::Path;

use boxxy_bookmarks::BookmarksManager;
use boxxy_claw_protocol::ClawMessage;
use boxxy_claw_widget::OverlayAction;
use boxxy_terminal::ClawEffect;
use boxxy_terminal::pane::claw::run_script_command;
use rune::Tx;

use crate::live::{LiveEvent, LiveSession};

const DOUBLE_CLICK_SECS: f64 = 0.4;

impl LiveSession {
    /// Whether a press on one of the drawer's answer buttons counts. Answering swaps the buttons,
    /// so the second half of a double click would land on whatever took their place.
    pub(crate) fn takes_answer(&self, action: &OverlayAction, now: f64) -> bool {
        if !matches!(
            action,
            OverlayAction::AcceptProposal
                | OverlayAction::RejectProposal
                | OverlayAction::DismissOkay
        ) {
            return true;
        }
        now - self.last_answer.replace(now) >= DOUBLE_CLICK_SECS
    }

    /// Types a command into `target`, or into this pane without one. If that pane is gone, the
    /// command does not run.
    pub(crate) fn run_command(
        &self,
        pane_id: &str,
        target: Option<String>,
        line: String,
        engine_waits: bool,
        tx: &mut Tx,
    ) {
        let target_id = target.as_deref().unwrap_or(pane_id);
        let sent = self
            .window_of_pane(target_id)
            .window
            .borrow()
            .pane(target_id)
            .is_some_and(|pane| pane.write_to_pty(format!("{line}\r")));
        let mut win = self.window.borrow_mut();
        let accepted = ClawMessage::TerminalCommandAccepted {
            target_pane_id: target,
        };
        let effects = match win.pane_mut(pane_id) {
            Some(pane) if !sent => pane.command_target_gone(),
            _ if engine_waits => vec![ClawEffect::Post(accepted)],
            _ => Vec::new(),
        };
        drop(win);
        for effect in effects {
            self.run_claw_effect(pane_id, effect, tx);
        }
    }

    /// Saves a script off the UI thread. `poll` then runs it in the pane.
    pub(crate) fn write_script(&self, pane_id: &str, filename: String, script: String) {
        let (updates, pane_id) = (self.updates(), pane_id.to_string());
        boxxy_sys_utils::runtime().spawn_blocking(move || {
            updates.send(match BookmarksManager::write_run(&filename, &script) {
                Ok(path) => LiveEvent::ScriptReady { pane_id, path },
                Err(err) => LiveEvent::Notice {
                    title: format!("Cannot run {filename}"),
                    body: Some(err.to_string()),
                },
            });
        });
    }

    pub(crate) fn run_script(&self, pane_id: &str, path: &Path) {
        if let Some(pane) = self.window.borrow().pane(pane_id) {
            pane.write_to_pty(run_script_command(&path.to_string_lossy()));
        }
    }
}
