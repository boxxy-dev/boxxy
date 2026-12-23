//! Asynchronous host PTY spawning (`boxxy-agent`), split-pane creation, and Vi mode async
//! extraction/link/word-search worker dispatch for [`LiveSession`].

#![forbid(unsafe_code)]

use std::sync::Arc;

use boxxy_settings::Settings;
use boxxy_terminal::pane::spawn::spawn_new_pty_with_size;
use boxxy_terminal::{Direction, PaneState, PaneViAsyncOp, new_pane_id, try_get_agent};
use boxxy_vte::terminal::RuneWaker;

use crate::live::{LiveEvent, LiveSession};
use crate::live_claw::Updates;

/// Redraws the window of `pane_id` when its terminal has new output.
pub(crate) fn pty_waker(updates: &Updates, pane_id: &str) -> RuneWaker {
    let (updates, pane_id) = (updates.clone(), pane_id.to_string());
    Arc::new(move || updates.redraw_pane(&pane_id))
}

impl LiveSession {
    /// Computes initial `(cols, rows)` for a new PTY from the current viewport & pane metrics.
    fn estimated_initial_grid(&self, tab_id: &str, pane_id: &str) -> (u16, u16) {
        let (vw, vh, scale) = *self.last_viewport.borrow();
        let mut win = self.window.borrow_mut();
        let header_h = if win.hide_headerbar { 0.0 } else { 44.0 };
        let pane_w = vw.max(200.0);
        let pane_h = (vh - header_h).max(120.0);
        if let Some(tab) = win.tabs.iter_mut().find(|t| t.meta.id == tab_id)
            && let Some(pane) = tab.terminal.panes.get_mut(pane_id)
        {
            pane.view
                .metrics
                .ensure_updated(&pane.view.config.font, scale);
            let (cols, rows) =
                pane.view
                    .metrics
                    .grid_dimensions(pane_w, pane_h, pane.view.config.padding);
            return (cols.clamp(2, 512) as u16, rows.clamp(1, 256) as u16);
        }
        (120, 36)
    }

    /// Spawns a live host PTY via `boxxy-agent` for `(tab_id, pane_id)`.
    pub(crate) fn spawn_pty_for(
        &self,
        tab_id: String,
        pane_id: String,
        working_dir: Option<String>,
        command: Option<Vec<String>>,
    ) {
        let updates = self.updates();
        let settings = (*Settings::load()).clone();
        let (init_cols, init_rows) = self.estimated_initial_grid(&tab_id, &pane_id);
        let pty_waker = pty_waker(&updates, &pane_id);
        let layout_tag = {
            let win = self.window.borrow();
            let tab = win.tabs.iter().find(|t| t.meta.id == tab_id);
            tab.map_or_else(|| pane_id.clone(), |t| t.terminal.layout_tag(&pane_id))
        };

        boxxy_sys_utils::runtime().spawn(async move {
            let res = match try_get_agent().await {
                Ok(agent) => {
                    spawn_new_pty_with_size(
                        agent,
                        pane_id.clone(),
                        layout_tag,
                        working_dir,
                        command,
                        &settings,
                        Some(pty_waker),
                        init_cols,
                        init_rows,
                    )
                    .await
                }
                Err(err) => Err(err),
            };

            match res {
                Ok(spawned) => {
                    updates.send(LiveEvent::PtySpawned { pane_id, spawned });
                }
                Err(err) => {
                    log::warn!("Failed to spawn host PTY via boxxy-agent: {err:#}");
                    updates.send(LiveEvent::PtySpawnFailed {
                        pane_id,
                        message: format!("{err:#}. Open a new tab to try again."),
                    });
                }
            }
        });
    }

    /// Splits the active pane in `dir` and spawns a live PTY for the new split leaf.
    pub(crate) fn split_active_pane(&self, dir: Direction) {
        let active = {
            let win = self.window.borrow();
            win.active_tab().map(|t| t.terminal.active_pane_id.clone())
        };
        if let Some(pane_id) = active {
            self.split_pane(&pane_id, dir);
        }
    }

    /// Splits a pane in any tab and returns the id of the new one.
    pub(crate) fn split_pane(&self, pane_id: &str, dir: Direction) -> Option<String> {
        let settings = Settings::load();
        let is_dark = self
            .last_settings
            .borrow()
            .as_ref()
            .map_or(true, |(_, d)| *d);
        let spawned = {
            let mut win = self.window.borrow_mut();
            let tab = win
                .tabs
                .iter_mut()
                .find(|t| t.terminal.panes.contains_key(pane_id));
            let res = tab.and_then(|tab| {
                let next_id = new_pane_id();
                let mut new_pane = PaneState::new_blank(next_id.clone());
                new_pane.apply_settings(&settings, is_dark);
                tab.terminal
                    .split_pane(pane_id, dir, new_pane)
                    .then(|| (tab.meta.id.clone(), next_id, tab.cwd().map(str::to_string)))
            });
            win.sync_pane_lifecycle();
            res
        };
        let (tid, pid, cwd) = spawned?;
        self.spawn_pty_for(tid, pid.clone(), cwd, None);
        Some(pid)
    }

    /// Spawns a background task awaiting an async Vi oneshot (`ViSearchWord`, `ViOpenLink`,
    /// `ViExtractForClaw`) and wakes Rune's `poll` loop when the response arrives.
    pub(crate) fn spawn_vi_async_op(&self, pane_id: String, op: PaneViAsyncOp) {
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn(async move {
            let ev_opt = match op {
                PaneViAsyncOp::SearchWord(rx) => rx
                    .await
                    .ok()
                    .flatten()
                    .map(|word| LiveEvent::ViWordSearched { pane_id, word }),
                PaneViAsyncOp::OpenLink(rx) => rx
                    .await
                    .ok()
                    .flatten()
                    .map(|uri| LiveEvent::ViOpenLink { pane_id, uri }),
                PaneViAsyncOp::AskClaw(rx) => rx
                    .await
                    .ok()
                    .flatten()
                    .map(|text| LiveEvent::ViAskClawExtracted { pane_id, text }),
            };
            if let Some(ev) = ev_opt {
                updates.send(ev);
            }
        });
    }
}
