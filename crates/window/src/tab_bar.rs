//! `BoxxyTabBar`: flush neo-brutalist tab strip (`250..=120 pt` dynamic width),
//! gliding `+` button, left `[TabColor dot · Claw/Timer · Bell]`, permanently reserved
//! `16 pt` App Category `.gpa` slot for `0 px` title shift, and tabs that can be dragged to
//! another place, onto another window, or out into a window of their own.

#![forbid(unsafe_code)]

use boxxy_terminal::PaneDragPayload;
use boxxy_themes::{BoxxyTokens, boxxy_tokens, parse_rune_color, type_scale};
use rune::{
    Anim, Color, El, PayloadDragOutcome, PayloadHover, PointerEvent, Spring, Tx, WakeKey, el, row,
    text,
};
use rune_kit::{Hsv, Kit};

use crate::application_detector::{ApplicationCategory, TabIndicatorKind};
use crate::tab_bell::TabBell;
use crate::tab_menu::{TabColor, TabContextMenuState, TabMenuPlace};
use crate::tab_title::ResolvedTabTitle;

pub const TAB_MAX_WIDTH: f32 = 250.0;
pub const TAB_MIN_WIDTH: f32 = 120.0;
pub const TAB_HEIGHT: f32 = 34.0;
pub const TAB_ADD_BTN_SIZE: f32 = 30.0;
/// Key of the horizontal viewport that scrolls once tabs reach [`TAB_MIN_WIDTH`].
pub const TAB_SCROLL_KEY: &str = "boxxy-tab-scroll";
/// How far below the strip a tab has to be dragged to leave the window.
pub const TEAR_OFF_DISTANCE: f32 = 32.0;

/// How long a dragged pane has to stay over a tab for the tab to show.
pub const PANE_DRAG_SWITCH_SECS: f64 = 0.35;
const WAKE_PANE_DRAG_SWITCH: WakeKey = WakeKey::new(0xB0CC_060A);

const CLOSE_SIZE: f32 = 20.0;
/// How the other tabs make room for a dragged one.
const MAKE_ROOM: Spring = Spring::new(0.22, 0.0);

/// Per-tab UI metadata displayed in `BoxxyTabBar` and `BoxxyTabOverview`.
#[derive(Clone, Debug, Default)]
pub struct TabMeta {
    pub id: String,
    pub custom_title: Option<String>,
    pub color: Option<TabColor>,
    pub indicator: TabIndicatorKind,
    pub bell: Option<TabBell>,
    pub pinned: bool,
}

/// What a dragged tab carries. Any window of the app can take it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabDragPayload {
    pub window_id: String,
    pub tab_id: String,
}

/// A tab of this window that is being dragged.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TabDragState {
    pub tab_id: String,
    /// Its place before the drag, which Escape brings back.
    pub origin_index: usize,
    /// It is too far from the strip to have a place there, so letting go gives it its own window.
    pub outside: bool,
}

/// Actions emitted by [`tab_bar_view`] and [`crate::tab_menu::tab_context_menu_view`].
#[derive(Clone, Debug, PartialEq)]
pub enum TabBarAction {
    SelectTab(usize),
    NewTab,
    CloseTab(String),
    CloseOtherTabs(String),
    SetTabColor(String, Option<TabColor>),
    /// Shows or hides the picker for a color of one's own.
    ToggleColorPicker,
    /// Like `SetTabColor`, but the menu stays open.
    PickTabColor(String, Hsv),
    RenameTab(String, Option<String>),
    MoveTabToNewWindow(String),
    OpenContextMenu {
        tab_id: String,
        place: TabMenuPlace,
    },
    DismissContextMenu,
    StartTabDrag(String),
    /// A dragged tab is over the strip, where it would take the place `slot`.
    HoverTab {
        payload: TabDragPayload,
        slot: usize,
    },
    /// A tab of another window is no longer over the strip.
    LeaveTab,
    /// A tab of this window went too far from the strip, or came back.
    HoverOutside(bool),
    /// Letting go of a tab, at the end if `slot` is `None`.
    DropTab {
        payload: TabDragPayload,
        slot: Option<usize>,
    },
    /// The drag of a tab of this window is over, wherever it ended.
    EndTabDrag(PayloadDragOutcome),
    /// A dragged pane entered or left the tab, which shows at `switch_at` if the pane stays.
    HoverPaneDrop {
        tab_id: String,
        switch_at: Option<f64>,
    },
    DropPane {
        tab_id: String,
        pane_id: String,
    },
}

/// Stateful controller for `BoxxyTabBar`.
#[derive(Clone, Debug, Default)]
pub struct TabBarState {
    pub drag: Option<TabDragState>,
    /// The place that a tab dragged here from another window would take.
    pub incoming: Option<usize>,
    pub context_menu: TabContextMenuState,
    /// Tab hovered while dragging a `PaneDragPayload` over the tab bar (hover-to-switch).
    pub pane_drag_hover_tab: Option<String>,
    /// When that tab shows, on the clock of `App::poll`.
    pub pane_drag_switch_at: Option<f64>,
}

impl TabBarState {
    /// Computes the dynamic width of each tab (`250..=120 pt`) before horizontal scroll engages.
    #[must_use]
    pub fn compute_tab_width(available_width: f32, tab_count: usize, gap: f32) -> f32 {
        if tab_count == 0 {
            return TAB_MAX_WIDTH;
        }
        let reserve_add = TAB_ADD_BTN_SIZE + gap * 2.0;
        let gaps = (tab_count.saturating_sub(1) as f32) * gap;
        let usable = (available_width - reserve_add - gaps).max(TAB_MIN_WIDTH);
        (usable / tab_count as f32).clamp(TAB_MIN_WIDTH, TAB_MAX_WIDTH)
    }

    /// The place of a dragged tab whose left edge is at `left`: it changes where that edge passes
    /// the middle of a neighbor.
    #[must_use]
    pub fn slot_at(left: f32, tab_width: f32, slots: usize, gap: f32) -> usize {
        let steps = (left / (tab_width + gap)).round().max(0.0);
        (steps as usize).min(slots.saturating_sub(1))
    }

    #[must_use]
    pub fn is_dragging(&self, tab_id: &str) -> bool {
        self.drag.as_ref().is_some_and(|d| d.tab_id == tab_id)
    }

    #[must_use]
    pub fn is_dragged_outside(&self) -> bool {
        self.drag.as_ref().is_some_and(|d| d.outside)
    }
}

/// Renders `BoxxyTabBar` with dynamic `250..=120 pt` flush tabs and a gliding `+` button.
/// `on_double_click` runs for a double click on a tab, which stands for one on the header bar.
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub fn tab_bar_view<S, F, D>(
    window_id: &str,
    tabs: &[(TabMeta, ResolvedTabTitle)],
    active_idx: usize,
    available_width: f32,
    bar_state: &TabBarState,
    kit: &Kit,
    on_action: F,
    on_double_click: D,
) -> El
where
    S: 'static,
    F: Fn(&mut S, TabBarAction) + Clone + 'static,
    D: Fn(&mut S, &mut Tx) + Clone + 'static,
{
    let tok = boxxy_tokens(kit);
    let dragged_outside = bar_state.is_dragged_outside();
    let places = tabs.len() + usize::from(bar_state.incoming.is_some());
    let shown = places - usize::from(dragged_outside);
    let tab_w = TabBarState::compute_tab_width(available_width, shown, tok.tab_gap);

    let tabs_w = (shown as f32 * (tab_w + tok.tab_gap) - tok.tab_gap).max(0.0);
    let viewport_w = tabs_w
        .min(available_width - TAB_ADD_BTN_SIZE - tok.tab_gap * 2.0)
        .max(0.0);
    let making_room = bar_state.drag.is_some() || bar_state.incoming.is_some();

    let mut strip = row()
        .key("boxxy-tab-strip")
        .w(tabs_w)
        .h(TAB_HEIGHT)
        .gap(tok.tab_gap)
        .items_center();

    for (idx, (meta, resolved)) in tabs.iter().enumerate() {
        if bar_state.incoming == Some(idx) {
            strip = strip.child(incoming_gap(tab_w));
        }
        let is_dragged = bar_state.is_dragging(&meta.id);
        if is_dragged && dragged_outside {
            continue;
        }
        let is_active = idx == active_idx;
        let is_pane_drop_hover = bar_state.pane_drag_hover_tab.as_deref() == Some(meta.id.as_str());

        let (bg, fg, border_col) = if is_pane_drop_hover {
            (tok.secondary, tok.secondary_fg, tok.control_border)
        } else if is_active {
            (tok.accent, tok.accent_fg, tok.control_border)
        } else {
            (tok.control_bg, tok.card_fg, tok.control_border)
        };
        // A dragged tab passes over the others without meaning them.
        let plain_hover = is_active || making_room;
        let hover_fg = if plain_hover || is_pane_drop_hover {
            fg
        } else {
            tok.hover_fg
        };
        let tab_id_close = meta.id.clone();
        let on_close = on_action.clone();
        // Its own group, so that only hovering the button itself turns the cross.
        let close_btn = el()
            .key(format!("tab-close-{}", meta.id))
            .role("button")
            .label(format!("Close tab {}", resolved.title))
            .size(CLOSE_SIZE, CLOSE_SIZE)
            .hit_slop(2.0)
            .radius(CLOSE_SIZE * 0.5)
            .center()
            .fill(Color::TRANSPARENT)
            .hover_group()
            .hover_fill(tok.window_bg)
            .hover_motion(Anim::INSTANT, Anim::INSTANT)
            .keyboard_focus_only()
            .on_press(move |s: &mut S| on_close(s, TabBarAction::CloseTab(tab_id_close.clone())))
            .child(cross(if is_active { fg } else { hover_fg }).group_color(tok.window_fg));
        let close_btn = el().child(close_btn).group_opacity(
            if is_active { 1.0 } else { 0.0 },
            if plain_hover && !is_active { 0.0 } else { 1.0 },
        );

        let on_sel = on_action.clone();
        let colors = TabColors {
            bg,
            fg,
            border: border_col,
            hover_fg,
        };
        let tab_el = tab_face(meta, resolved, tab_w, is_active, colors, &tok)
            .role("tab")
            .label(resolved.title.clone())
            .hover_group()
            .hover_fill(if plain_hover {
                bg
            } else {
                tok.hover_on(bg, fg)
            })
            .hover_motion(Anim::INSTANT, Anim::INSTANT)
            .keyboard_focus_only()
            .on_press(move |s: &mut S| on_sel(s, TabBarAction::SelectTab(idx)))
            .on_double_press(on_double_click.clone())
            .child(close_btn);

        let (hover_id, on_hover) = (meta.id.clone(), on_action.clone());
        let (drop_id, on_drop) = (meta.id.clone(), on_action.clone());
        let tab_el = tab_el
            .accepts_payload(|_: &S, payload| payload.is::<PaneDragPayload>())
            .on_payload_hover(move |s: &mut S, hover, tx| {
                if hover.entered() || hover.left() {
                    let tab_id = hover_id.clone();
                    let switch_at = hover.over().then(|| tx.clock() + PANE_DRAG_SWITCH_SECS);
                    match switch_at {
                        Some(due) => tx.wake_at_key(WAKE_PANE_DRAG_SWITCH, due),
                        None => tx.cancel_wake(WAKE_PANE_DRAG_SWITCH),
                    }
                    on_hover(s, TabBarAction::HoverPaneDrop { tab_id, switch_at });
                } else {
                    tx.live_only();
                }
            })
            .on_payload_drop_as(move |s: &mut S, dragged: &PaneDragPayload, _, _| {
                let (tab_id, pane_id) = (drop_id.clone(), dragged.pane_id.clone());
                on_drop(s, TabBarAction::DropPane { tab_id, pane_id });
            });

        let (menu_id, on_menu) = (meta.id.clone(), on_action.clone());
        let (middle_id, on_middle) = (meta.id.clone(), on_action.clone());
        let (drag_id, on_start) = (meta.id.clone(), on_action.clone());
        let on_end = on_action.clone();
        let mut tab_el = tab_el
            .on_secondary_press(move |s: &mut S, _, _: &mut Tx| {
                let (tab_id, place) = (menu_id.clone(), TabMenuPlace::Strip);
                on_menu(s, TabBarAction::OpenContextMenu { tab_id, place });
            })
            .on_middle_press(move |s: &mut S| {
                on_middle(s, TabBarAction::CloseTab(middle_id.clone()));
            })
            .drag_payload(TabDragPayload {
                window_id: window_id.to_string(),
                tab_id: meta.id.clone(),
            })
            .drag_preview({
                let (meta, resolved, kit) = (meta.clone(), resolved.clone(), kit.clone());
                move |_: &S| {
                    let tok = boxxy_tokens(&kit);
                    let colors = TabColors {
                        bg: tok.accent,
                        fg: tok.accent_fg,
                        border: tok.control_border,
                        hover_fg: tok.accent_fg,
                    };
                    let close = el().size(CLOSE_SIZE, CLOSE_SIZE).center();
                    tab_face(&meta, &resolved, tab_w, true, colors, &tok)
                        .child(close.child(cross(tok.accent_fg)))
                }
            })
            .drag_preview_opacity(1.0)
            .on_payload_drag_start(move |s: &mut S, _, _: &mut Tx| {
                on_start(s, TabBarAction::StartTabDrag(drag_id.clone()));
            })
            .on_payload_drag_end(move |s: &mut S, outcome, _: &mut Tx| {
                on_end(s, TabBarAction::EndTabDrag(outcome));
            });
        if making_room {
            tab_el = tab_el.motion(MAKE_ROOM);
        }
        if is_dragged {
            // The preview under the pointer stands for it, and its place stays free.
            tab_el = tab_el.opacity(0.0).opacity_motion(Anim::INSTANT);
        }

        strip = strip.child(tab_el);
    }
    if bar_state.incoming.is_some_and(|slot| slot >= tabs.len()) {
        strip = strip.child(incoming_gap(tab_w));
    }

    let target = TabTarget {
        window_id: window_id.to_string(),
        tabs: tabs.len(),
        available_width,
        gap: tok.tab_gap,
        current: match &bar_state.drag {
            Some(drag) if !drag.outside => tabs.iter().position(|(m, _)| m.id == drag.tab_id),
            _ => bar_state.incoming,
        },
    };
    let strip = target.clone().install(strip, true, on_action.clone());

    // Gliding flat `+` button right after the last tab (matches `tabbar button.new-tab-btn`).
    let on_new = on_action.clone();
    let add_btn = el()
        .key("tab-bar-add")
        .role("button")
        .label("New Tab")
        .focusable(true)
        .size(28.0, 28.0)
        .radius(6.0)
        .center()
        .fill(Color::TRANSPARENT)
        .hover_fill(tok.surface_hover)
        .hover_motion(Anim::INSTANT, Anim::INSTANT)
        .keyboard_focus_only()
        .on_press(move |s: &mut S| on_new(s, TabBarAction::NewTab))
        .child(boxxy_gpa::icon_el(
            "boxxy-plus-symbolic",
            14.0,
            tok.headerbar_fg,
        ));

    let bar = row()
        .key("boxxy-tab-bar")
        .grow(1.0)
        .min_w(0.0)
        .h(TAB_HEIGHT)
        .gap(tok.tab_gap)
        .items_center()
        .label("Tab Bar")
        .child(
            row()
                .key(TAB_SCROLL_KEY)
                .w(viewport_w)
                .h(TAB_HEIGHT)
                .scroll_x()
                .scroll_x_wheel(true)
                .child(strip),
        )
        .child(add_btn);
    // Beside the tabs, a tab goes to the end.
    target.install(bar, false, on_action)
}

fn cross(color: Color) -> El {
    boxxy_gpa::icon_el("boxxy-cross-small-symbolic", 12.0, color)
}

#[derive(Clone, Copy)]
struct TabColors {
    bg: Color,
    fg: Color,
    border: Color,
    hover_fg: Color,
}

/// How a tab looks, without its close button.
fn tab_face(
    meta: &TabMeta,
    resolved: &ResolvedTabTitle,
    width: f32,
    is_active: bool,
    colors: TabColors,
    tok: &BoxxyTokens,
) -> El {
    let TabColors {
        bg,
        fg,
        border,
        hover_fg,
    } = colors;

    // Left indicators: [TabColor dot · Claw/Timer .gpa · Bell .gpa]
    let mut left_group = row()
        .key(format!("tab-left-{}", meta.id))
        .gap(4.0)
        .items_center();

    if let Some(color) = meta.color {
        let dot_col = parse_rune_color(&color.hex(), tok.accent);
        left_group = left_group.child(
            el().key(format!("tab-color-dot-{}", meta.id))
                .size(14.0, 14.0)
                .radius(7.0)
                .fill(dot_col)
                .border(1.2, tok.ink_border),
        );
    }

    if let Some(icon_name) = meta.indicator.gpa_icon_name() {
        left_group = left_group
            .child(boxxy_gpa::gpa_el(icon_name, None, 0.0, 13.0, fg).group_color(hover_fg));
    }

    if let Some(bell) = &meta.bell {
        left_group = left_group.child(bell.view(13.0, tok.highlight_readable));
    }

    // Permanently reserved 16pt App Category .gpa slot before centered title (0 px shift).
    let app_slot = build_reserved_app_slot(
        &meta.id,
        resolved.app_state.application_category,
        fg,
        hover_fg,
    );

    let center_group = row()
        .key(format!("tab-center-{}", meta.id))
        .grow(1.0)
        .min_w(0.0)
        .gap(5.0)
        .items_center()
        .justify_center()
        .child(app_slot)
        .child(
            text(resolved.title.clone())
                .shrink()
                .truncate()
                .font(type_scale::em(0.9, if is_active { 700.0 } else { 400.0 }))
                .color(fg)
                .group_color(hover_fg),
        );

    // Flush neo-brutalist tab: 2pt ink_border, zero drop shadow so the compact strip never clips.
    row()
        .key(format!("tab-{}", meta.id))
        .w(width)
        .h(TAB_HEIGHT)
        .px(8.0)
        .gap(4.0)
        .items_center()
        .radius(8.0)
        .fill(bg)
        .border(tok.border_width, border)
        .child(left_group)
        .child(center_group)
}

/// The free place for a tab from another window.
fn incoming_gap(width: f32) -> El {
    el().key("tab-incoming")
        .size(width, TAB_HEIGHT)
        .motion(MAKE_ROOM)
}

/// Where dragged tabs can go in the strip.
#[derive(Clone)]
struct TabTarget {
    window_id: String,
    tabs: usize,
    available_width: f32,
    gap: f32,
    /// The place that the dragged tab has now.
    current: Option<usize>,
}

impl TabTarget {
    /// The place for `payload` at `point`, or the last one if `point` is not in the strip.
    fn slot(&self, payload: &TabDragPayload, point: Option<PointerEvent>, tx: &Tx) -> usize {
        let own = payload.window_id == self.window_id;
        let slots = self.tabs + usize::from(!own);
        let Some(point) = point else {
            return slots - 1;
        };
        let width = TabBarState::compute_tab_width(self.available_width, slots, self.gap);
        let grab = tx.active_app_drag().map_or(0.0, |d| d.grab_offset()[0]);
        TabBarState::slot_at(point.x - grab.min(width), width, slots, self.gap)
    }

    /// Lets `target` take tabs. Only in the strip does the pointer say where they go.
    fn install<S, F>(self, target: El, is_strip: bool, on_action: F) -> El
    where
        S: 'static,
        F: Fn(&mut S, TabBarAction) + Clone + 'static,
    {
        let (on_hover, dropped) = (on_action.clone(), self.clone());
        target
            .on_payload_hover(move |s: &mut S, hover: &PayloadHover, tx: &mut Tx| {
                let Some(payload) = hover.downcast_ref::<TabDragPayload>() else {
                    return;
                };
                if !hover.over() {
                    if payload.window_id == self.window_id {
                        tx.live_only();
                    } else {
                        on_hover(s, TabBarAction::LeaveTab);
                    }
                    return;
                }
                let slot = self.slot(payload, hover.point().filter(|_| is_strip), tx);
                if self.current == Some(slot) {
                    tx.live_only();
                } else {
                    let payload = payload.clone();
                    on_hover(s, TabBarAction::HoverTab { payload, slot });
                }
            })
            .on_payload_drop_as(move |s: &mut S, payload: &TabDragPayload, point, tx| {
                // By now Rune has ended the drag, so the place is the one shown last.
                let slot = dropped
                    .current
                    .unwrap_or_else(|| dropped.slot(payload, is_strip.then_some(point), tx));
                let (payload, slot) = (payload.clone(), Some(slot));
                on_action(s, TabBarAction::DropTab { payload, slot });
            })
    }
}

fn build_reserved_app_slot(
    tab_id: &str,
    category: ApplicationCategory,
    fg: Color,
    hover_fg: Color,
) -> El {
    let mut slot = el()
        .key(format!("tab-app-slot-{tab_id}"))
        .size(16.0, 16.0)
        .items_center()
        .justify_center();

    if let Some(icon_name) = category.gpa_icon_name() {
        slot = slot.child(boxxy_gpa::gpa_el(icon_name, None, 0.0, 14.0, fg).group_color(hover_fg));
    }
    slot
}
