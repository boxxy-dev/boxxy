//! The drawer's text size: `Ctrl` with `+`, `-`, `0` or the wheel, and pinching.

#![forbid(unsafe_code)]

use boxxy_settings::Settings;
use boxxy_terminal::PaneState;
use rune::{GesturePhase, MagnifyEvent};

use crate::live::LiveSession;

const STEP_PERCENT: i32 = 10;

impl LiveSession {
    /// Makes the drawer's text `steps` larger, or smaller below zero. `None` resets it. Returns
    /// `false` when the active pane shows no drawer, so that the terminal is zoomed instead.
    pub(crate) fn zoom_claw(&self, steps: Option<i32>) -> bool {
        let shown = self
            .window
            .borrow()
            .active_tab()
            .and_then(|t| t.terminal.active_pane())
            .is_some_and(PaneState::is_claw_drawer_visible);
        if shown {
            step_scale(steps);
        }
        shown
    }

    /// [`Self::zoom_claw`] for the wheel and pinches over pane `pane_id`.
    pub(crate) fn magnify_claw(&self, pane_id: &str, event: &MagnifyEvent) -> bool {
        let shown = self
            .window
            .borrow()
            .pane(pane_id)
            .is_some_and(PaneState::is_claw_drawer_visible);
        if !shown {
            return false;
        }
        let steps = take_steps(self.claw_zoom_rest.get(), event);
        self.claw_zoom_rest.set(steps.1);
        if steps.0 != 0 {
            step_scale(Some(steps.0));
        }
        true
    }
}

/// Whole steps in `rest` plus `event`, and what is left for the next event.
fn take_steps(rest: f32, event: &MagnifyEvent) -> (i32, f32) {
    if event.cancelled {
        return (0, 0.0);
    }
    let change = event
        .ticks
        .unwrap_or(event.delta * 100.0 / STEP_PERCENT as f32);
    // A new gesture or a change of direction starts over.
    let fresh = event.phase == GesturePhase::Began || rest * change < 0.0;
    let total = if fresh { change } else { rest + change };
    if !total.is_finite() {
        return (0, 0.0);
    }
    (total.trunc() as i32, total.fract())
}

/// Every pane follows the setting, so it is all that has to change.
fn step_scale(steps: Option<i32>) {
    let _ = Settings::update(|s| {
        s.overlay_font_scale = steps.map_or(100, |steps| {
            let percent = s.overlay_font_scale as i32 + steps * STEP_PERCENT;
            percent.clamp(60, 220) as u32
        });
    });
}

#[cfg(test)]
mod tests {
    use rune::MagnifyEvent;

    use super::take_steps;

    #[test]
    fn small_movements_add_up_to_steps() {
        let notch = |ticks| MagnifyEvent::new(0.0).wheel(true).ticks(Some(ticks));
        assert_eq!(take_steps(0.0, &notch(1.0)), (1, 0.0));
        assert_eq!(take_steps(0.0, &notch(-2.0)), (-2, 0.0));
        assert_eq!(take_steps(0.75, &notch(0.5)), (1, 0.25));
        assert_eq!(take_steps(0.75, &notch(-0.5)), (0, -0.5), "turning back");
    }
}
