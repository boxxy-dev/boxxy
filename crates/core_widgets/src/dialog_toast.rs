//! A short message at the bottom of a dialog, which covers the window's own messages.

use boxxy_themes::{BoxxyTokens, type_scale};
use rune::{El, el, row, text};

const MIN_SECS: f64 = 3.0;
/// Time to read one character, for the longer messages.
const SECS_PER_CHAR: f64 = 0.06;

#[derive(Clone, Debug)]
pub struct DialogToast {
    pub text: String,
    /// Set by the first [`Self::tick`].
    until: Option<f64>,
}

impl DialogToast {
    #[must_use]
    pub fn new(text: impl Into<String>) -> Self {
        Self {
            text: text.into(),
            until: None,
        }
    }

    /// Takes down a message that was up long enough. Returns `true` when it went.
    pub fn tick(slot: &mut Option<Self>, now: f64) -> bool {
        let Some(toast) = slot else {
            return false;
        };
        let shown = (toast.text.chars().count() as f64 * SECS_PER_CHAR).max(MIN_SECS);
        let until = *toast.until.get_or_insert(now + shown);
        // Wakes can come a hair early.
        let over = now + 1e-4 >= until;
        if over {
            *slot = None;
        }
        over
    }

    /// When [`Self::tick`] has something to do next.
    #[must_use]
    pub const fn due(&self) -> Option<f64> {
        self.until
    }

    #[must_use]
    pub fn view(&self, key: &str, tok: &BoxxyTokens) -> El {
        row()
            .key(format!("{key}-layer"))
            .pin(Some(24.0), None, Some(24.0), Some(24.0))
            .justify_center()
            .child(
                el().key(key.to_string())
                    .role("status")
                    .label(self.text.as_str())
                    .max_w(560.0)
                    .px(16.0)
                    .py(9.0)
                    .radius(8.0)
                    .fill(tok.popover_bg)
                    .border(tok.border_width, tok.ink_border)
                    .box_shadow(tok.shadow_popover)
                    .child(
                        text(self.text.as_str())
                            .shrink()
                            .wrap()
                            .font(type_scale::BODY)
                            .color(tok.popover_fg),
                    ),
            )
    }
}
