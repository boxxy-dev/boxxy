//! Runs what the user approved in a Claw drawer: commands and bookmark scripts.

#![forbid(unsafe_code)]

use std::path::Path;

use boxxy_bookmarks::BookmarksManager;
use boxxy_claw_protocol::{ClawMessage, CommandRule};
use boxxy_claw_widget::OverlayAction;
use boxxy_settings::Settings;
use boxxy_terminal::pane::claw::run_script_command;
use boxxy_terminal::{ClawEffect, Outgoing};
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
                | OverlayAction::AlwaysAllow
                | OverlayAction::TrustFolder
                | OverlayAction::RejectProposal
                | OverlayAction::DismissOkay
        ) {
            return true;
        }
        now - self.last_answer.replace(now) >= DOUBLE_CLICK_SECS
    }

    /// Saves what the user always allows. The answer to the proposal follows in any case, so
    /// without the rule the command runs once.
    pub(crate) fn allow_command(&self, pane_id: &str, rule: &CommandRule) {
        let mut refused = None;
        let saved = Settings::try_update(|s| {
            refused = s.allow_command(&rule.project, &rule.command).err();
        });
        let problem = refused
            .map(str::to_string)
            .or_else(|| saved.err().map(|e| e.to_string()));
        if let Some(problem) = problem {
            self.notify(
                format!("Could not save “Always allow {}”", rule.command),
                Some(format!("It runs only this time. {problem}")),
            );
            return;
        }
        // Preferences keeps its own copy and would write the old one back.
        if let Some(prefs) = self.prefs.borrow_mut().inner.as_mut() {
            let saved = &Settings::load().project_permissions;
            prefs.settings.project_permissions.clone_from(saved);
        }
        if let Some(pane) = self.window.borrow_mut().pane_mut(pane_id) {
            pane.send_claw(Outgoing::NewSettings);
        }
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
