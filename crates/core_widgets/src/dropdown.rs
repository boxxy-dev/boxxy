//! Neo-brutalist dropdown controls ([`BoxxySelect`] and [`BoxxyFilterDropdown`]) wrapping
//! `rune-kit`'s first-party [`Select`](rune_kit::headless::Select) and [`Combobox`] primitives.
//!
//! Both widgets render a tactile trigger (`card_bg` at rest, `accent` when open, `2.0 pt`
//! `ink_border`, `(2.0, 3.0)` `shadow_control`, `▾`/`▴` chevron) and push their anchored modal
//! popover surface (`popover_bg`, `2.0 pt` `ink_border`, `(4.0, 5.0)` `shadow_popover`) into a
//! root overlay `layer` mounted via [`rune_kit::root`].

#![forbid(unsafe_code)]

use std::rc::Rc;

use boxxy_themes::{BoxxyChrome, boxxy_tokens, type_scale};
use rune::{Anim, Color, El, Spring, Transition, Tx, col, row, text};
use rune_kit::headless::{
    ComboboxEvent, ComboboxFilter, Select as HeadlessSelect, SelectOption, SelectOptionState,
    SelectState, resolve_combobox_trigger_label, select_option_key,
};
use rune_kit::{Combobox, ComboboxOption, ComboboxState, Kit, Placement, popover};

use crate::option_row::{OPTION_ROW_PADDING, OptionPopup, OptionRow};

type SelectOptionLeadingFn = Box<dyn Fn(SelectOptionState<'_>) -> Option<El>>;
type ComboOptionLeadingFn = Box<dyn Fn(&ComboboxOption) -> Option<El>>;
type ComboAccess<S> = Rc<dyn for<'s> Fn(&'s mut S) -> &'s mut ComboboxState>;
type ComboOptionTrailingFn = Box<dyn Fn(&ComboboxOption, bool) -> Option<El>>;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
enum TriggerSizing {
    #[default]
    Intrinsic,
    Fixed(f32),
    Fill,
}

struct TriggerVisualSpec<'a> {
    key: String,
    a11y_label: String,
    display_label: Option<&'a str>,
    placeholder: &'a str,
    leading: Option<El>,
    open: bool,
    disabled: bool,
    compact: bool,
    flat: bool,
    sizing: TriggerSizing,
}

fn build_dropdown_trigger(kit: &Kit, spec: TriggerVisualSpec<'_>) -> El {
    let tok = boxxy_tokens(kit);
    let active = spec.open && !spec.disabled;
    let fill = if active {
        tok.accent
    } else if spec.flat {
        Color::TRANSPARENT
    } else {
        tok.control_bg
    };
    let fg = if active {
        tok.accent_fg
    } else if spec.display_label.is_some() {
        tok.card_fg
    } else {
        tok.card_fg.alpha(0.56)
    };
    let chevron_color = if active {
        tok.accent_fg
    } else {
        tok.card_fg.alpha(0.80)
    };

    let shown_text = spec.display_label.unwrap_or(spec.placeholder);
    let label_el = text(shown_text)
        .shrink()
        .truncate()
        .font(if spec.flat {
            type_scale::BODY
        } else {
            type_scale::HEADING
        })
        .color(fg);

    let mut left = row().items_center().gap(6.0);
    if !matches!(spec.sizing, TriggerSizing::Intrinsic) {
        left = left.grow(1.0).min_w(0.0);
    }
    if let Some(lead) = spec.leading {
        left = left.child(row().items_center().a11y_hidden().child(lead));
    }
    left = left.child(label_el);

    let chevron_name = if active {
        "boxxy-up-symbolic"
    } else {
        "boxxy-down-symbolic"
    };
    let chevron = boxxy_gpa::icon_el(chevron_name, 13.0, chevron_color).a11y_hidden();

    let (min_h, px, py, radius) = if spec.compact {
        (28.0, 10.0, 3.0, 6.0)
    } else {
        (34.0, 12.0, 5.0, kit.radius.md)
    };

    let mut btn = row()
        .key(spec.key)
        .role("button")
        .label(spec.a11y_label)
        .focusable(!spec.disabled)
        .press_on_return()
        .items_center()
        .justify_between()
        .gap(8.0)
        .min_h(min_h)
        .px(px)
        .py(py)
        .radius(radius)
        .fill(fill)
        .motion(Spring::NONE)
        .hover_motion(Anim::INSTANT, Anim::INSTANT)
        .press_motion(Anim::INSTANT, Anim::INSTANT)
        .child(left)
        .child(chevron);

    if !spec.flat {
        btn = btn
            .border(tok.border_width, tok.control_border)
            .box_shadow(tok.shadow_control);
    }

    btn = match spec.sizing {
        TriggerSizing::Intrinsic => btn,
        TriggerSizing::Fixed(w) => btn.w(w),
        TriggerSizing::Fill => btn.w_full().shrink(),
    };

    if spec.disabled {
        btn = btn.opacity(0.48);
    } else if active {
        btn = btn.hover_fill(tok.accent).press_fill(tok.accent);
    } else {
        let (hover, press) = if spec.flat {
            (tok.surface_hover, tok.surface_press)
        } else {
            (
                tok.hover_on(fill, tok.card_fg),
                tok.press_on(fill, tok.card_fg),
            )
        };
        btn = btn
            .hover_fill(hover)
            .press_fill(press)
            .press_offset(tok.press_shift, tok.press_shift);
    }

    btn
}

/// Non-searchable neo-brutalist dropdown (`AdwComboRow` / `GtkDropDown` parity) backed by
/// [`rune_kit::headless::Select`] and [`SelectState`].
pub struct BoxxySelect {
    key: String,
    headless: HeadlessSelect,
    options_snapshot: Vec<SelectOption>,
    current_id: Option<String>,
    current_label_override: Option<String>,
    placeholder: String,
    a11y_label: Option<String>,
    leading: Option<El>,
    option_leading: Option<SelectOptionLeadingFn>,
    sizing: TriggerSizing,
    popup_min_w: f32,
    popup_max_w: f32,
    max_height: f32,
    compact: bool,
    flat: bool,
    open: bool,
    disabled: bool,
}

impl BoxxySelect {
    /// Creates a [`BoxxySelect`] from [`SelectOption`] items (`id` + `label`).
    #[must_use]
    pub fn options(
        key: impl Into<String>,
        options: impl IntoIterator<Item = impl Into<SelectOption>>,
    ) -> Self {
        let key_str = key.into();
        let collected: Vec<SelectOption> = options.into_iter().map(Into::into).collect();
        let headless = HeadlessSelect::new(key_str.clone())
            .options(collected.iter().cloned())
            .placement(Placement::BottomStart)
            .gap(4.0)
            .popup_autofocus(true);
        Self {
            key: key_str,
            headless,
            options_snapshot: collected,
            current_id: None,
            current_label_override: None,
            placeholder: "Select…".to_string(),
            a11y_label: None,
            leading: None,
            option_leading: None,
            sizing: TriggerSizing::Intrinsic,
            popup_min_w: 180.0,
            popup_max_w: 360.0,
            max_height: 248.0,
            compact: false,
            flat: false,
            open: false,
            disabled: false,
        }
    }

    /// Binds open/close state to an app-owned [`SelectState`].
    #[must_use]
    pub fn open_state<S: 'static>(
        mut self,
        state: &SelectState,
        access: impl for<'a> Fn(&'a mut S) -> &'a mut SelectState + 'static,
    ) -> Self {
        self.open = state.is_open();
        self.headless = self.headless.open_state(state, access);
        self
    }

    /// Drives open/close state manually (pair with [`Self::on_toggle`] and [`Self::on_close`]).
    #[must_use]
    pub fn open(mut self, open: bool) -> Self {
        self.open = open;
        self.headless = self.headless.open(open);
        self
    }

    #[must_use]
    pub fn on_toggle<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.headless = self.headless.on_toggle(f);
        self
    }

    #[must_use]
    pub fn on_close<S: 'static>(mut self, f: impl Fn(&mut S) + 'static) -> Self {
        self.headless = self.headless.on_close(f);
        self
    }

    #[must_use]
    pub fn current(mut self, id: Option<&str>) -> Self {
        self.current_id = id.map(str::to_owned);
        self.headless = self.headless.current(id);
        self
    }

    #[must_use]
    pub fn current_label(mut self, label: Option<impl Into<String>>) -> Self {
        let mapped = label.map(Into::into);
        self.current_label_override.clone_from(&mapped);
        self.headless = self.headless.current_label(mapped);
        self
    }

    #[must_use]
    pub fn placeholder(mut self, text: impl Into<String>) -> Self {
        let s = text.into();
        self.placeholder.clone_from(&s);
        self.headless = self.headless.placeholder(s);
        self
    }

    #[must_use]
    pub fn label(mut self, label: impl Into<String>) -> Self {
        let s = label.into();
        self.a11y_label = Some(s.clone());
        self.headless = self.headless.label(s);
        self
    }

    #[must_use]
    pub fn leading(mut self, leading: El) -> Self {
        self.leading = Some(leading);
        self
    }

    #[must_use]
    pub fn option_leading(
        mut self,
        render: impl Fn(SelectOptionState<'_>) -> Option<El> + 'static,
    ) -> Self {
        self.option_leading = Some(Box::new(render));
        self
    }

    #[must_use]
    pub const fn width(mut self, width: f32) -> Self {
        self.sizing = TriggerSizing::Fixed(width);
        if width > self.popup_min_w {
            self.popup_min_w = width;
        }
        self
    }

    #[must_use]
    pub const fn fill(mut self) -> Self {
        self.sizing = TriggerSizing::Fill;
        self
    }

    #[must_use]
    pub const fn compact(mut self) -> Self {
        self.compact = true;
        self
    }

    /// Draws the closed trigger without a frame, as `AdwComboRow` does inside a list row.
    #[must_use]
    pub const fn flat(mut self) -> Self {
        self.flat = true;
        self
    }

    #[must_use]
    pub const fn popup_width_bounds(mut self, min_w: f32, max_w: f32) -> Self {
        self.popup_min_w = min_w;
        self.popup_max_w = max_w;
        self
    }

    #[must_use]
    pub const fn max_height(mut self, max_h: f32) -> Self {
        self.max_height = max_h;
        self
    }

    #[must_use]
    pub fn placement(mut self, placement: Placement) -> Self {
        self.headless = self.headless.placement(placement);
        self
    }

    #[must_use]
    pub fn step_closed(mut self, enabled: bool) -> Self {
        self.headless = self.headless.step_closed(enabled);
        self
    }

    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self.headless = self.headless.disabled(disabled);
        self
    }

    #[must_use]
    pub fn on_choose<S: 'static>(
        mut self,
        f: impl Fn(&mut S, &str, &mut Tx) + Clone + 'static,
    ) -> Self {
        self.headless = self.headless.on_choose(f);
        self
    }

    fn resolve_display_label(&self) -> Option<&str> {
        if let Some(ref ov) = self.current_label_override {
            return Some(ov.as_str());
        }
        let id = self.current_id.as_deref()?;
        self.options_snapshot
            .iter()
            .find(|o| o.id() == id)
            .map(SelectOption::label)
    }

    /// Builds the trigger [`El`] in-place and pushes the open modal listbox overlay into `layer`.
    #[must_use]
    pub fn build(mut self, kit: &Kit, layer: &mut Vec<El>) -> El {
        let tok = boxxy_tokens(kit).into_owned();
        let display_label = self.resolve_display_label().map(str::to_owned);
        let a11y = self
            .a11y_label
            .clone()
            .unwrap_or_else(|| self.placeholder.clone());

        let trigger = build_dropdown_trigger(
            kit,
            TriggerVisualSpec {
                key: format!("{}-visual", self.key),
                a11y_label: a11y,
                display_label: display_label.as_deref(),
                placeholder: &self.placeholder,
                leading: self.leading.take(),
                open: self.open,
                disabled: self.disabled,
                compact: self.compact,
                flat: self.flat,
                sizing: self.sizing,
            },
        );

        let surface = col()
            .max_h(self.max_height)
            .min_h(0.0)
            .shrink()
            .min_w(self.popup_min_w)
            .max_w(self.popup_max_w.max(self.popup_min_w))
            .radius(kit.radius.md)
            .fill(tok.popover_bg)
            .border(tok.border_width, tok.ink_border)
            .box_shadow(tok.shadow_popover);

        let option_leading = self.option_leading.take();
        let bar_tok = tok.clone();
        let row_tok = tok;

        let select_key = self.key;
        let popup = OptionPopup::current();
        let is_open = self.open && !self.disabled;
        if !is_open {
            popup.clear_focused(&select_key);
        }
        // Until the popup has taken the keyboard, the highlight is where focus will land.
        let highlighted_id = is_open
            .then(|| {
                popup.focused(&select_key).or_else(|| {
                    let enabled = || self.options_snapshot.iter().filter(|o| !o.is_disabled());
                    enabled()
                        .find(|o| Some(o.id()) == self.current_id.as_deref())
                        .or_else(|| enabled().next())
                        .map(|o| o.id().to_owned())
                })
            })
            .flatten();

        self.headless
            .trigger(trigger)
            .surface(surface)
            .transition(Transition::identity())
            .rows_container(col().key("rows").padding(4.0).gap(2.0).items_stretch())
            .render_option(move |opt| {
                let item = OptionRow {
                    label: opt.label,
                    detail: "",
                    leading: option_leading.as_ref().and_then(|f| f(opt)),
                    trailing: None,
                    selected: opt.selected,
                    highlighted: highlighted_id.as_deref() == Some(opt.id),
                    disabled: opt.disabled,
                }
                .build(&row_tok);
                if opt.disabled {
                    return item.opacity(0.45);
                }

                let focused = (select_key.clone(), opt.id.to_owned());
                let hovered = focused.clone();
                let (focus_popup, mouse_popup) = (popup.clone(), popup.clone());
                item.focus_highlight(row_tok.accent)
                    .on_focus_change_any(move |gained, tx| {
                        if !gained || !focus_popup.set_focused(&focused.0, &focused.1) {
                            tx.live_only();
                        }
                    })
                    .on_pointer_move_any(move |p, tx| {
                        if mouse_popup.mouse_moved(p)
                            && mouse_popup.focused(&hovered.0).as_deref()
                                != Some(hovered.1.as_str())
                        {
                            tx.focus(select_option_key(&hovered.0, &hovered.1), false);
                        }
                        tx.live_only();
                    })
            })
            .build_with(layer, move |rows| {
                popover::fit_scroll(rows)
                    .boxxy_scroll_bar(&bar_tok)
                    .w_full()
                    .shrink()
                    .min_h(0.0)
            })
    }
}

/// Searchable virtualized neo-brutalist dropdown (`GtkDropDown` with search parity) wrapping
/// [`rune_kit::Combobox`] (`El::virtual_rows`, 889+ items at 0 Hz idle).
pub struct BoxxyFilterDropdown<'a, S: 'static> {
    key: String,
    options: &'a [ComboboxOption],
    combo: Combobox<S>,
    access: ComboAccess<S>,
    current_id: Option<String>,
    current_label_override: Option<String>,
    placeholder: String,
    a11y_label: Option<String>,
    leading: Option<El>,
    option_leading: Option<ComboOptionLeadingFn>,
    option_trailing: Option<ComboOptionTrailingFn>,
    highlighted_id: Option<String>,
    sizing: TriggerSizing,
    popup_fixed_w: Option<f32>,
    popup_min_w: f32,
    compact: bool,
    open: bool,
    disabled: bool,
}

impl<'a, S: 'static> BoxxyFilterDropdown<'a, S> {
    #[must_use]
    pub fn new(
        key: impl Into<String>,
        state: &ComboboxState,
        options: &'a [ComboboxOption],
        access: impl for<'s> Fn(&'s mut S) -> &'s mut ComboboxState + 'static,
    ) -> Self {
        let key_str = key.into();
        // Rune does not tell a row's content whether it is highlighted.
        let highlighted_id = state
            .is_open()
            .then(|| {
                let shown = ComboboxFilter::default().apply(options, &state.search().text);
                state.active_index(options, &shown)
            })
            .flatten()
            .map(|i| options[i].id.clone());
        let access: ComboAccess<S> = Rc::new(access);
        let combo_access = Rc::clone(&access);
        let combo = Combobox::new(key_str.clone(), state, options, move |s| combo_access(s))
            .search_placeholder("Search…")
            .max_height(264.0)
            .match_trigger_width()
            .menu_min_width(240.0);
        Self {
            key: key_str,
            options,
            combo,
            access,
            current_id: None,
            current_label_override: None,
            placeholder: "Select…".to_string(),
            a11y_label: None,
            leading: None,
            option_leading: None,
            option_trailing: None,
            highlighted_id,
            sizing: TriggerSizing::Intrinsic,
            popup_fixed_w: None,
            popup_min_w: 240.0,
            compact: false,
            open: state.is_open(),
            disabled: false,
        }
    }

    #[must_use]
    pub fn label(mut self, label: impl Into<String>) -> Self {
        let s = label.into();
        self.a11y_label = Some(s.clone());
        self.combo = self.combo.label(s);
        self
    }

    #[must_use]
    pub fn current(mut self, id: Option<&str>) -> Self {
        self.current_id = id.map(str::to_owned);
        self.combo = self.combo.current(id);
        self
    }

    #[must_use]
    pub fn current_label(mut self, label: Option<&str>) -> Self {
        self.current_label_override = label.map(str::to_owned);
        self.combo = self.combo.current_label(label);
        self
    }

    #[must_use]
    pub fn placeholder(mut self, text: impl Into<String>) -> Self {
        let s = text.into();
        self.placeholder.clone_from(&s);
        self.combo = self.combo.placeholder(s);
        self
    }

    #[must_use]
    pub fn search_placeholder(mut self, text: impl Into<String>) -> Self {
        self.combo = self.combo.search_placeholder(text);
        self
    }

    #[must_use]
    pub fn empty_message(mut self, text: impl Into<String>) -> Self {
        self.combo = self.combo.empty_message(text);
        self
    }

    #[must_use]
    pub fn leading(mut self, leading: El) -> Self {
        self.leading = Some(leading);
        self
    }

    #[must_use]
    pub fn option_leading(
        mut self,
        render: impl Fn(&ComboboxOption) -> Option<El> + 'static,
    ) -> Self {
        self.option_leading = Some(Box::new(render));
        self
    }

    #[must_use]
    pub fn option_trailing(
        mut self,
        render: impl Fn(&ComboboxOption, bool) -> Option<El> + 'static,
    ) -> Self {
        self.option_trailing = Some(Box::new(render));
        self
    }

    #[must_use]
    pub fn footer(mut self, footer: El) -> Self {
        self.combo = self.combo.footer(footer);
        self
    }

    #[must_use]
    pub const fn width(mut self, width: f32) -> Self {
        self.sizing = TriggerSizing::Fixed(width);
        if width > self.popup_min_w {
            self.popup_min_w = width;
        }
        self
    }

    #[must_use]
    pub fn fill(mut self) -> Self {
        self.sizing = TriggerSizing::Fill;
        self.combo = self.combo.fill();
        self
    }

    #[must_use]
    pub const fn compact(mut self) -> Self {
        self.compact = true;
        self
    }

    #[must_use]
    pub fn popup_width(mut self, width: f32) -> Self {
        self.popup_fixed_w = Some(width);
        self.combo = self.combo.menu_width(width);
        self
    }

    #[must_use]
    pub fn min_popup_width(mut self, min_w: f32) -> Self {
        self.popup_min_w = min_w;
        self.combo = self.combo.menu_min_width(min_w);
        self
    }

    #[must_use]
    pub fn max_height(mut self, max_h: f32) -> Self {
        self.combo = self.combo.max_height(max_h);
        self
    }

    #[must_use]
    pub fn placement(mut self, placement: Placement) -> Self {
        self.combo = self.combo.placement(placement);
        self
    }

    #[must_use]
    pub fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self.combo = self.combo.disabled(disabled);
        self
    }

    #[must_use]
    pub fn on_search_change(mut self, f: impl Fn(&mut S, &str, &mut Tx) + 'static) -> Self {
        self.combo = self.combo.on_search_change(f);
        self
    }

    #[must_use]
    pub fn on_choose(mut self, f: impl Fn(&mut S, &str, &mut Tx) + 'static) -> Self {
        self.combo = self.combo.on_choose(f);
        self
    }

    /// Builds the trigger [`El`] in-place and pushes the open searchable virtualized popover
    /// into `layer`.
    #[must_use]
    pub fn build(mut self, kit: &Kit, layer: &mut Vec<El>) -> El {
        let display_label = resolve_combobox_trigger_label(
            self.options,
            self.current_id.as_deref(),
            self.current_label_override.as_deref(),
        );
        let a11y = self
            .a11y_label
            .clone()
            .unwrap_or_else(|| self.placeholder.clone());

        let trigger = build_dropdown_trigger(
            kit,
            TriggerVisualSpec {
                key: format!("{}-visual", self.key),
                a11y_label: a11y,
                display_label,
                placeholder: &self.placeholder,
                leading: self.leading.take(),
                open: self.open,
                disabled: self.disabled,
                compact: self.compact,
                flat: false,
                sizing: self.sizing,
            },
        );

        let tok = boxxy_tokens(kit).into_owned();
        let mut combo_kit = kit.clone();
        combo_kit.c.border_base = tok.scrollbar_thumb_rest;
        combo_kit.c.border_strong = tok.accent;

        // Rune always puts a hairline under the search field; Boxxy separates it by space alone.
        combo_kit.c.border_weak = Color::TRANSPARENT;
        // Rune paints the pointer's row and the keyboard's row separately. `OptionRow` paints the
        // one highlight instead, which the mouse and the arrow keys both move.
        combo_kit.c.hover = Color::TRANSPARENT;

        let option_leading = self.option_leading.take();
        let option_trailing = self.option_trailing.take();
        let highlighted_id = self.highlighted_id.take();
        let access = self.access;
        let popup = OptionPopup::current();
        let mut combo =
            self.combo
                .trigger(trigger)
                .show_check(false)
                .render_option(move |opt, selected| {
                    let highlighted = highlighted_id.as_deref() == Some(opt.id.as_str());
                    let row = OptionRow {
                        label: &opt.label,
                        detail: &opt.detail,
                        leading: option_leading.as_ref().and_then(|f| f(opt)),
                        trailing: option_trailing.as_ref().and_then(|f| f(opt, selected)),
                        selected,
                        highlighted,
                        disabled: opt.disabled,
                    }
                    .build(&tok)
                    // Covers Rune's own row padding, so the whole row reacts to the pointer.
                    .ml(-OPTION_ROW_PADDING)
                    .mr(-OPTION_ROW_PADDING);
                    if opt.disabled {
                        return row;
                    }
                    let access = Rc::clone(&access);
                    let popup = popup.clone();
                    let id = opt.id.clone();
                    row.on_pointer_move_local(move |s: &mut S, p, tx| {
                        if !popup.mouse_moved(p) || highlighted {
                            tx.live_only();
                            return;
                        }
                        access(s).step(ComboboxEvent::Highlight {
                            id: id.clone(),
                            reveal: false,
                        });
                    })
                });
        if self.popup_fixed_w.is_none() {
            combo = combo.menu_min_width(self.popup_min_w);
        }
        combo.build(&combo_kit, layer)
    }
}
