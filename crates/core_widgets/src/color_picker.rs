//! Neo-brutalist [`ColorSwatchPicker`] wrapping `rune-kit`'s first-party [`ColorPicker`] &
//! [`Hsv`] (`GtkColorDialogButton` parity).
//!
//! Renders a tactile `28×28 pt` rounded-square swatch trigger (`2.0 pt` `ink_border`, `(2.0, 3.0)`
//! hard shadow, centered `16×16 pt` [`ColorDot`]) that opens an anchored modal [`Popover`]
//! containing a 2D saturation/brightness square, hue slider strip, `#rrggbb` hex field, and
//! optional curated preset swatches.

#![forbid(unsafe_code)]

use std::rc::Rc;

use boxxy_themes::boxxy_tokens;
use rune::{Anim, El, Spring, TextEdit, Tx, el};
use rune_kit::{ColorPicker, Hsv, Kit, Placement, Popover};

use crate::tactile::ColorDot;

type ColorCallback<S> = Rc<dyn Fn(&mut S, String, &mut Tx)>;

/// Persistent UI state for a [`ColorSwatchPicker`].
#[derive(Clone, Debug)]
pub struct ColorSwatchPickerState {
    pub open: bool,
    pub hsv: Hsv,
    pub hex_edit: TextEdit,
}

impl Default for ColorSwatchPickerState {
    fn default() -> Self {
        Self::from_hex("#7ec868")
    }
}

impl ColorSwatchPickerState {
    /// Initializes picker state from a `#RRGGBB` hex string (falling back to `#7ec868`).
    #[must_use]
    pub fn from_hex(hex_str: &str) -> Self {
        let hsv = Hsv::from_hex(hex_str).unwrap_or_else(|| Hsv::new(105.0, 0.48, 0.78));
        let hex_edit = TextEdit::new(hsv.hex());
        Self {
            open: false,
            hsv,
            hex_edit,
        }
    }

    /// Synchronizes `hsv` and `hex_edit` when an external theme or preset updates the color
    /// while the popover is closed.
    pub fn sync_hex_str(&mut self, hex_str: &str) {
        // Converting back from hex loses the hue of greys, so an unchanged color is left alone.
        if let Some(next) = Hsv::from_hex(hex_str)
            && next.hex() != self.hsv.hex()
        {
            self.hsv = next;
            if !self.open {
                ColorPicker::sync_hex(&mut self.hex_edit, next);
            }
        }
    }

    /// Returns the canonical lowercase `#rrggbb` hex string for the current color.
    #[must_use]
    pub fn hex_string(&self) -> String {
        self.hsv.hex()
    }
}

/// Tactile `28×28 pt` swatch trigger + anchored [`ColorPicker`] popover.
pub struct ColorSwatchPicker<S: 'static> {
    key: String,
    state: ColorSwatchPickerState,
    access: Rc<dyn for<'a> Fn(&'a mut S) -> &'a mut ColorSwatchPickerState>,
    label: String,
    swatches: Vec<Hsv>,
    placement: Placement,
    active: bool,
    disabled: bool,
    on_change: Option<ColorCallback<S>>,
    on_commit: Option<ColorCallback<S>>,
}

impl<S: 'static> ColorSwatchPicker<S> {
    #[must_use]
    pub fn new(
        key: impl Into<String>,
        state: &ColorSwatchPickerState,
        access: impl for<'a> Fn(&'a mut S) -> &'a mut ColorSwatchPickerState + 'static,
    ) -> Self {
        Self {
            key: key.into(),
            state: state.clone(),
            access: Rc::new(access),
            label: "Custom Color".to_string(),
            swatches: Vec::new(),
            placement: Placement::BottomEnd,
            active: false,
            disabled: false,
            on_change: None,
            on_commit: None,
        }
    }

    #[must_use]
    pub fn label(mut self, label: impl Into<String>) -> Self {
        self.label = label.into();
        self
    }

    /// Populates suggested swatches from `(name, "#rrggbb")` pairs (e.g. `ACCENT_PRESETS`).
    #[must_use]
    pub fn preset_pairs(mut self, pairs: &[(&str, &str)]) -> Self {
        self.swatches = pairs
            .iter()
            .filter_map(|&(_, hex_code)| Hsv::from_hex(hex_code))
            .collect();
        self
    }

    /// Populates suggested swatches from `#rrggbb` strings.
    #[must_use]
    pub fn preset_hexes<'a>(mut self, hexes: impl IntoIterator<Item = &'a str>) -> Self {
        self.swatches = hexes.into_iter().filter_map(Hsv::from_hex).collect();
        self
    }

    /// Highlights the `28×28 pt` swatch well when an explicit custom color is active.
    #[must_use]
    pub const fn active(mut self, active: bool) -> Self {
        self.active = active;
        self
    }

    #[must_use]
    pub const fn placement(mut self, placement: Placement) -> Self {
        self.placement = placement;
        self
    }

    #[must_use]
    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    /// Invoked with canonical `#rrggbb` on live drag, swatch selection, or valid hex typing.
    #[must_use]
    pub fn on_change(mut self, f: impl Fn(&mut S, String, &mut Tx) + 'static) -> Self {
        self.on_change = Some(Rc::new(f));
        self
    }

    /// Invoked with canonical `#rrggbb` when a color selection is committed (drag end, swatch
    /// press, or `Enter` / blur in the hex field).
    #[must_use]
    pub fn on_commit(mut self, f: impl Fn(&mut S, String, &mut Tx) + 'static) -> Self {
        self.on_commit = Some(Rc::new(f));
        self
    }

    /// Builds the `28×28 pt` swatch trigger [`El`] and pushes the open [`ColorPicker`] popover
    /// into `layer`.
    #[must_use]
    pub fn build(self, kit: &Kit, layer: &mut Vec<El>) -> El {
        let tok = boxxy_tokens(kit);
        let swatch_color = self.state.hsv.to_color();
        let highlighted = (self.state.open || self.active) && !self.disabled;

        let inner_dot = ColorDot::new(format!("{}-dot", self.key), swatch_color)
            .size(16.0)
            .build(kit)
            .a11y_hidden();

        let border_col = if highlighted {
            tok.accent
        } else {
            tok.ink_border
        };
        let fill_col = if self.state.open && !self.disabled {
            tok.surface_hover
        } else {
            tok.card_bg
        };

        let mut trigger = el()
            .key(format!("{}-swatch", self.key))
            .role("button")
            .label(format!("{} ({})", self.label, self.state.hsv.hex()))
            .focusable(!self.disabled)
            .press_on_return()
            .size(28.0, 28.0)
            .center()
            .radius(6.0)
            .fill(fill_col)
            .border(tok.border_width, border_col)
            .box_shadow(tok.shadow_control)
            .motion(Spring::NONE)
            .hover_motion(Anim::INSTANT, Anim::INSTANT)
            .press_motion(Anim::INSTANT, Anim::INSTANT)
            .child(inner_dot);

        if self.disabled {
            trigger = trigger.opacity(0.48);
        } else {
            let toggle_access = Rc::clone(&self.access);
            trigger = trigger
                .hover_fill(tok.surface_hover)
                .press_fill(tok.accent)
                .press_offset(1.0, 1.0)
                .on_press(move |s: &mut S| {
                    let st = toggle_access(s);
                    st.open = !st.open;
                    if st.open {
                        ColorPicker::sync_hex(&mut st.hex_edit, st.hsv);
                    }
                });
        }

        if !self.state.open || self.disabled {
            return Popover::new(&self.key)
                .trigger(trigger)
                .open(false)
                .build(kit, layer);
        }

        let change_access = Rc::clone(&self.access);
        let change_cb = self.on_change.clone();
        let commit_access = Rc::clone(&self.access);
        let commit_cb = self.on_commit;
        let hex_access = Rc::clone(&self.access);
        let close_access = Rc::clone(&self.access);

        let mut picker = ColorPicker::new(self.state.hsv)
            .label(self.label.clone())
            .size(236.0, 140.0)
            .hex_field(&self.state.hex_edit, move |s: &mut S| {
                &mut hex_access(s).hex_edit
            })
            .on_change(move |s: &mut S, hsv: Hsv, tx: &mut Tx| {
                change_access(s).hsv = hsv;
                if let Some(ref cb) = change_cb {
                    cb(s, hsv.hex(), tx);
                }
            })
            .on_commit(move |s: &mut S, hsv: Hsv, tx: &mut Tx| {
                let st = commit_access(s);
                st.hsv = hsv;
                ColorPicker::sync_hex(&mut st.hex_edit, hsv);
                if let Some(ref cb) = commit_cb {
                    cb(s, hsv.hex(), tx);
                }
            });

        if !self.swatches.is_empty() {
            picker = picker.swatches(self.swatches);
        }

        Popover::new(&self.key)
            .label(self.label)
            .trigger(trigger)
            .placement(self.placement)
            .padding(12.0)
            .width(260.0)
            .open(true)
            .on_close(move |s: &mut S| {
                close_access(s).open = false;
            })
            .child(picker.build(kit).key(format!("{}-picker", self.key)))
            .build(kit, layer)
    }
}
