//! Remembers the main window's size and maximized state across launches (`state.json`).

#![forbid(unsafe_code)]

use boxxy_settings::AppState;
use rune::WindowGeometry;

/// Last window state reported by the window system. Stays empty in headless runs, so tests and
/// `--snap` never write `state.json`.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(crate) struct WindowSnapshot {
    /// Logical size while neither maximized nor full screen: what un-maximizing returns to.
    floating_size: Option<(i32, i32)>,
    maximized: Option<bool>,
}

impl WindowSnapshot {
    pub(crate) fn record(&mut self, geometry: WindowGeometry) {
        self.record_parts(
            geometry.physical_size,
            geometry.scale_factor,
            geometry.maximized,
            geometry.full_screen,
        );
    }

    pub(crate) fn record_parts(
        &mut self,
        (width, height): (u32, u32),
        scale: f64,
        maximized: bool,
        full_screen: bool,
    ) {
        if width == 0 || height == 0 || scale <= 0.0 || full_screen {
            return;
        }
        self.maximized = Some(maximized);
        if !maximized {
            let logical = |px: u32| (f64::from(px) / scale).round() as i32;
            self.floating_size = Some((logical(width), logical(height)));
        }
    }

    pub(crate) const fn floating_size(self) -> Option<(i32, i32)> {
        self.floating_size
    }

    pub(crate) fn apply_to(self, state: &mut AppState) {
        if let Some((width, height)) = self.floating_size {
            state.window_width = width;
            state.window_height = height;
        }
        if let Some(maximized) = self.maximized {
            state.is_maximized = maximized;
        }
    }

    pub(crate) fn save(self) {
        if self != Self::default() {
            AppState::update(|state| self.apply_to(state));
        }
    }
}
