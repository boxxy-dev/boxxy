//! Rotating helpful tips shown while the agent is thinking or launching background tasks.

pub const TIPS: &[&str] = &[
    "Get the GNOME Shell extension in Desktop Integrations",
    "Type `@file` to attach a file or folder",
    "Type `:character` to bring another character into the chat",
    "Use `/resume` to pick up a past conversation",
    "Press Enter while a character works to queue a message",
    "Press Esc twice to interrupt a character",
    "Press `Ctrl+Shift+B` to ask a side question while you wait",
    "Paste or drop images and files right into the chat",
    "Start a new chat with `/incognito` to keep it private",
    "Use `/debate` to have two characters argue a topic",
    "Find community characters in the Boxxy Store with `/store`",
    "Ask a character to remind you of something in 2 minutes",
    "You can ask a character to go to sleep",
    "Characters can see your terminal output",
    "Hold `Shift` and click a link to preview images and videos",
    "Press `Ctrl+Shift+P` to search every Boxxy command",
    "Try editing the personality of your characters",
    "Turn off these tips and sounds in Preferences",
    "Are you using Arch, btw?",
];

pub const PENDING_TIPS: &[&str] = &[
    "Launching in the background…",
    "Working in the background — you can keep typing",
    "Background task in progress",
];

/// Wait before the first tip, so quick turns show none.
const SHOW_DELAY: f64 = 1.0;
/// Time between tips.
const ROTATE: f64 = 15.0;
/// A tip on screen stays at least this long after the work it covered is done.
const MIN_DISPLAY: f64 = 6.0;

/// Rotating tips. The owner calls [`Self::tick`] at [`Self::due`]; nothing runs in between.
#[derive(Debug, Clone)]
pub struct TipsCycleState {
    pub enabled: bool,
    pub active: bool,
    pub pending_mode: bool,
    pub current_index: usize,
    shown_at: Option<f64>,
    show_due: Option<f64>,
}

impl Default for TipsCycleState {
    fn default() -> Self {
        Self {
            enabled: true,
            active: false,
            pending_mode: false,
            current_index: 0,
            shown_at: None,
            show_due: None,
        }
    }
}

impl TipsCycleState {
    /// Starts showing tips. Does nothing while the same tips are already running.
    pub fn start(&mut self, pending_mode: bool) {
        if !self.enabled || (self.active && self.pending_mode == pending_mode) {
            return;
        }
        if self.pending_mode != pending_mode {
            self.hide();
        }
        self.active = true;
        self.pending_mode = pending_mode;
    }

    /// Stops after the current tip has been up for its minimum time.
    pub fn stop(&mut self) {
        self.active = false;
        self.show_due = None;
    }

    /// Takes the tip away now. An active cycle shows the next one after the usual delay.
    pub fn hide(&mut self) {
        self.shown_at = None;
        self.show_due = None;
    }

    pub fn set_enabled(&mut self, enabled: bool) {
        self.enabled = enabled;
        if !enabled {
            self.active = false;
            self.hide();
        }
    }

    /// Whether [`Self::tick`] has anything to wait for.
    #[must_use]
    pub const fn is_running(&self) -> bool {
        self.active || self.shown_at.is_some()
    }

    /// Moves the cycle to `now`. Returns `true` when the visible tip changed.
    pub fn tick(&mut self, now: f64) -> bool {
        match (self.shown_at, self.active) {
            (Some(at), true) if now >= at + ROTATE => self.show_next(now),
            (Some(at), false) if now >= at + MIN_DISPLAY => {
                self.hide();
                true
            }
            (None, true) => {
                let due = *self.show_due.get_or_insert(now + SHOW_DELAY);
                now >= due && self.show_next(now)
            }
            _ => false,
        }
    }

    /// When to call [`Self::tick`] next. Known once `tick` has seen the current cycle.
    #[must_use]
    pub fn due(&self) -> Option<f64> {
        match (self.shown_at, self.active) {
            (Some(at), true) => Some(at + ROTATE),
            (Some(at), false) => Some(at + MIN_DISPLAY),
            (None, true) => self.show_due,
            (None, false) => None,
        }
    }

    #[must_use]
    pub fn current_tip(&self) -> Option<&'static str> {
        self.shown_at?;
        let pool = self.pool();
        pool.get(self.current_index % pool.len()).copied()
    }

    fn show_next(&mut self, now: f64) -> bool {
        self.current_index = next_index(self.current_index, self.pool().len(), now);
        self.shown_at = Some(now);
        self.show_due = None;
        true
    }

    const fn pool(&self) -> &'static [&'static str] {
        if self.pending_mode {
            PENDING_TIPS
        } else {
            TIPS
        }
    }
}

/// Picks any tip but the current one, seeded by the clock.
fn next_index(current: usize, len: usize, now: f64) -> usize {
    let current = current % len;
    let mut x = now.to_bits() ^ (current as u64 + 1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    let pick = (x % (len as u64 - 1)) as usize;
    if pick >= current { pick + 1 } else { pick }
}
