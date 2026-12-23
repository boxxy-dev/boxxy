//! The row every Boxxy dropdown shows: its label, colors and check mark.

use std::cell::RefCell;
use std::rc::Rc;

use boxxy_themes::{BoxxyTokens, type_scale};
use rune::{Color, El, PointerEvent, Spring, row, runtime_slot, text};

pub(crate) const OPTION_ROW_HEIGHT: f32 = 30.0;
pub(crate) const OPTION_ROW_PADDING: f32 = 8.0;
const OPTION_ROW_RADIUS: f32 = 4.0;
const CHECK_SIZE: f32 = 18.0;

#[derive(Default)]
struct PopupMemory {
    mouse: Option<(f32, f32)>,
    /// The dropdown's key and the id of its option with the keyboard focus.
    focused: Option<(String, String)>,
}

/// What the open dropdown of a window remembers between frames.
#[derive(Clone)]
pub(crate) struct OptionPopup(Rc<RefCell<PopupMemory>>);

impl OptionPopup {
    /// The window's memory. Only `view` can look it up, so handlers keep a clone.
    pub(crate) fn current() -> Self {
        Self(runtime_slot(PopupMemory::default, None))
    }

    /// Whether the mouse itself moved, rather than a scroll moving rows under a resting one. Only
    /// then may it take the highlight from the arrow keys.
    pub(crate) fn mouse_moved(&self, p: PointerEvent) -> bool {
        let at = Some((p.window_x, p.window_y));
        self.0.borrow_mut().mouse.replace((p.window_x, p.window_y)) != at
    }

    pub(crate) fn focused(&self, dropdown: &str) -> Option<String> {
        let memory = self.0.borrow();
        let (key, id) = memory.focused.as_ref()?;
        (key == dropdown).then(|| id.clone())
    }

    /// Returns whether the focused option changed.
    pub(crate) fn set_focused(&self, dropdown: &str, id: &str) -> bool {
        let next = Some((dropdown.to_owned(), id.to_owned()));
        let mut memory = self.0.borrow_mut();
        let changed = memory.focused != next;
        memory.focused = next;
        changed
    }

    pub(crate) fn clear_focused(&self, dropdown: &str) {
        let mut memory = self.0.borrow_mut();
        if memory
            .focused
            .as_ref()
            .is_some_and(|(key, _)| key == dropdown)
        {
            memory.focused = None;
        }
    }
}

/// The check mark of a chosen option. It keeps its space while hidden, so labels stay aligned.
#[must_use]
pub fn option_check(shown: bool, color: Color) -> El {
    boxxy_gpa::icon_el("boxxy-object-select-symbolic", CHECK_SIZE, color)
        .opacity(if shown { 1.0 } else { 0.0 })
        .a11y_hidden()
}

pub(crate) struct OptionRow<'a> {
    pub label: &'a str,
    pub detail: &'a str,
    pub leading: Option<El>,
    pub trailing: Option<El>,
    pub selected: bool,
    pub highlighted: bool,
    pub disabled: bool,
}

impl OptionRow<'_> {
    /// Solid accent marks the one highlighted row, and a tint with a check the chosen one.
    pub(crate) fn build(self, tok: &BoxxyTokens) -> El {
        let fg = if self.highlighted {
            tok.accent_fg
        } else {
            tok.popover_fg
        };
        let font = if self.selected {
            type_scale::HEADING
        } else {
            type_scale::BODY
        };

        let mut item = row()
            .key("option")
            .min_h(OPTION_ROW_HEIGHT)
            .px(OPTION_ROW_PADDING)
            .gap(8.0)
            .items_center()
            .radius(OPTION_ROW_RADIUS)
            .motion(Spring::NONE);
        if self.highlighted && !self.disabled {
            item = item.fill(tok.accent);
        } else if self.selected && !self.disabled {
            item = item.fill(tok.accent.alpha(0.22));
        }

        if let Some(leading) = self.leading {
            item = item.child(row().items_center().a11y_hidden().child(leading));
        }
        let mut label = text(self.label)
            .shrink()
            .truncate()
            .font(font)
            .color(fg)
            .a11y_hidden();
        if self.detail.is_empty() {
            label = label.grow(1.0);
        }
        item = item.child(label);
        if !self.detail.is_empty() {
            item = item.child(
                text(self.detail)
                    .grow(1.0)
                    .shrink()
                    .truncate()
                    .font(type_scale::BODY)
                    .color(fg.alpha(0.7))
                    .a11y_hidden(),
            );
        }
        if let Some(trailing) = self.trailing {
            item = item.child(row().items_center().a11y_hidden().child(trailing));
        }
        item.child(option_check(self.selected, fg))
    }
}
