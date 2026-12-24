//! The text size of the drawer and the terminals: `Ctrl` with `+`, `-`, `0` or the wheel, and
//! pinching.

#![forbid(unsafe_code)]

use boxxy_settings::Settings;
use boxxy_terminal::PaneState;
use rune::{GesturePhase, MagnifyEvent};

use crate::live::LiveSession;

const STEP_PERCENT: i32 = 10;

impl LiveSession {
    /// Makes the text of the active pane's drawer, or of the terminals when it shows none, `steps`
    /// larger, or smaller below zero. `None` resets it.
    pub(crate) fn zoom_text(&self, steps: Option<i32>) {
        let drawer = self
            .window
            .borrow()
            .active_tab()
            .and_then(|t| t.terminal.active_pane())
            .is_some_and(PaneState::is_claw_drawer_visible);
        step_size(drawer, steps);
    }

    /// [`Self::zoom_text`] for the wheel and pinches over pane `pane_id`.
    pub(crate) fn magnify_text(&self, pane_id: &str, event: &MagnifyEvent) {
        let drawer = self
            .window
            .borrow()
            .pane(pane_id)
            .is_some_and(PaneState::is_claw_drawer_visible);
        let (steps, rest) = take_steps(self.zoom_rest.get(), event);
        self.zoom_rest.set(rest);
        if steps != 0 {
            step_size(drawer, Some(steps));
        }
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

/// Every pane follows the settings, so they are all that has to change.
fn step_size(drawer: bool, steps: Option<i32>) {
    let _ = Settings::update(|s| {
        if drawer {
            s.overlay_font_scale = steps.map_or(100, |steps| {
                let change = steps.saturating_mul(STEP_PERCENT);
                let percent = (s.overlay_font_scale as i32).saturating_add(change);
                percent.clamp(60, 220) as u32
            });
        } else {
            s.font_size = steps.map_or_else(
                || Settings::default().font_size,
                |steps| i32::from(s.font_size).saturating_add(steps).clamp(6, 72) as u16,
            );
        }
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
