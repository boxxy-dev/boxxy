//! The typewriter used by `/drama`: a finished answer that writes itself out.

use super::RowId;

const STEP_SECS: f64 = 0.022;

#[derive(Clone, Debug)]
pub(crate) struct Typing {
    pub(crate) row: RowId,
    /// Characters on screen.
    shown: usize,
    total: usize,
    step: usize,
    due: Option<f64>,
}

impl Typing {
    /// `None` when the text is too short to be worth it.
    pub(crate) fn new(row: RowId, content: &str) -> Option<Self> {
        let total = content.chars().count();
        (total > 2).then(|| Self {
            row,
            shown: 2,
            total,
            step: (total / 120).clamp(2, 24),
            due: None,
        })
    }

    pub(crate) fn shown<'a>(&self, content: &'a str) -> &'a str {
        content
            .char_indices()
            .nth(self.shown)
            .map_or(content, |(end, _)| &content[..end])
    }

    /// Before the first tick this is in the past, which asks for a tick at once.
    pub(crate) fn due(&self) -> f64 {
        self.due.unwrap_or(0.0)
    }

    /// Returns whether more text shows, and whether that was the last of it.
    pub(crate) fn tick(&mut self, now: f64, reduced_motion: bool) -> (bool, bool) {
        if reduced_motion {
            return (true, true);
        }
        let Some(due) = self.due else {
            self.due = Some(now + STEP_SECS);
            return (false, false);
        };
        if now < due {
            return (false, false);
        }
        // Frames may come later than asked, so catch up instead of slowing down.
        let steps = 1 + ((now - due) / STEP_SECS) as usize;
        self.shown = self
            .shown
            .saturating_add(self.step.saturating_mul(steps))
            .min(self.total);
        self.due = Some(due + steps as f64 * STEP_SECS);
        (true, self.shown == self.total)
    }
}
