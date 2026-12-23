//! The bell of a tab that wants to be looked at. It rings, and then rests until the tab shows.

#![forbid(unsafe_code)]

use std::time::Duration;

use boxxy_terminal::RunningCommand;
use rune::{Color, El};

use crate::application_detector::{ApplicationCategory, BELL_GPA_ICON, classify_executable};
use crate::shell::AppWindowState;

/// How long a bell moves.
const RING_SECS: f64 = 1.8;
/// Shorter commands end before anyone looks away.
const LONG_COMMAND: Duration = Duration::from_secs(5);

/// An unread bell. Times are on the clock of `App::poll`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TabBell {
    started: f64,
    rests_at: f64,
    now: f64,
}

impl TabBell {
    #[must_use]
    pub const fn is_ringing(&self) -> bool {
        self.now < self.rests_at
    }

    /// Ringing again keeps the bell moving, without a jump back to the start.
    fn ring(&mut self, now: f64) {
        if !self.is_ringing() {
            self.started = now;
        }
        self.now = now;
        self.rests_at = now + RING_SECS;
    }

    pub(crate) fn view(&self, size: f32, color: Color) -> El {
        let state = if self.is_ringing() { "1" } else { "0" };
        let elapsed = (self.now - self.started) as f32;
        boxxy_gpa::gpa_el(BELL_GPA_ICON, Some(state), elapsed, size, color)
    }
}

/// Whether a command that ended is worth a bell: a long one, and not a program that someone was
/// using, like an editor.
#[must_use]
pub fn deserves_bell(command: &RunningCommand) -> bool {
    let is_job = command.program.as_deref().is_none_or(|program| {
        classify_executable(program, command.full_screen) == ApplicationCategory::RunningCommand
    });
    is_job && !command.full_screen && command.elapsed() >= LONG_COMMAND
}

impl AppWindowState {
    /// Rings the bell of the tab with `pane_id`, unless it is the one that shows.
    pub fn ring_bell(&mut self, pane_id: &str, now: f64) {
        let shown = self.active_tab_idx;
        let mut tabs = self.tabs.iter_mut().enumerate();
        let tab = tabs.find(|(_, tab)| tab.terminal.panes.contains_key(pane_id));
        if let Some((idx, tab)) = tab
            && idx != shown
        {
            tab.meta.bell.get_or_insert_default().ring(now);
        }
    }

    /// Moves the ringing bells on, or lets them rest at once if nobody sees them move. Returns
    /// whether one changed, and whether one still rings.
    pub fn tick_bells(&mut self, now: f64, animate: bool) -> (bool, bool) {
        let (mut changed, mut ringing) = (false, false);
        let bells = self
            .tabs
            .iter_mut()
            .filter_map(|tab| tab.meta.bell.as_mut());
        for bell in bells.filter(|bell| bell.is_ringing()) {
            bell.now = if animate { now } else { bell.rests_at };
            changed = true;
            ringing |= bell.is_ringing();
        }
        (changed, ringing)
    }
}
