//! Lazy right-click context menu (`AppMenu`) for terminal panes, the Claw drawer and the sidebar.
//!
//! Styled 1:1 with Boxxy Terminal's neo-brutalist `popover.terminal-menu` grammar:
//! - `234pt` card (`12pt` radius, `2pt` `ink_border`, `(4,5)` `shadow_popover`, `popover_bg`)
//! - Unified `box.linked` segmented button strips (`9pt` outer radius, `2pt` `ink_border`,
//!   single `(2,3)` `shadow_control`, `card_bg` fill, `2pt` vertical dividers, `34pt` height)
//! - Disabled linked segments retain solid `card_bg` with `38%` `card_fg` ink (no opacity washout)
//! - Flat `34pt` menu rows (`8pt` radius, transparent `2pt` rest border snapping to `accent` fill,
//!   `accent_fg` text, and `ink_border` on instant hover)
//! - Opens and closes at once, and always whole inside the window: it grows down and right from
//!   the pointer, or up and left where there is no room, and scrolls in a window shorter than itself
//! - A modal menu: Escape and a click with any button outside only close it

#![forbid(unsafe_code)]

use boxxy_themes::{BoxxyTokens, boxxy_tokens, type_scale};
use rune::{Align, Anim, Color, El, ScrollSpec, Side, Transition, Tx, col, el, row, text};
use rune_kit::Kit;

/// Standard popover width (`min-width: 230px` in original `style.css`).
pub const APP_MENU_WIDTH: f32 = 234.0;

/// Gap kept to the window's edges, which also leaves room for the menu's shadow.
const WINDOW_MARGIN: f32 = 8.0;

/// What was right-clicked, which decides the items on offer.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum AppMenuSurface {
    /// The terminal: every item.
    #[default]
    Terminal,
    /// The Claw drawer: only the items that aren't about the terminal behind it.
    ClawDrawer,
    /// The sidebar, which has no working directory either.
    Sidebar,
}

/// Snapshot of pane & window state used to build the context menu items.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AppMenuContext {
    pub surface: AppMenuSurface,
    pub has_splits: bool,
    pub is_maximized: bool,
    pub path_to_copy: Option<String>,
    pub has_selection: bool,
    pub chromeless: bool,
}

/// Actions dispatched when a context menu entry is clicked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AppMenuAction {
    Copy,
    CopyPath(String),
    Paste,
    SelectAll,
    ResetTerminal,
    SplitVertical,
    SplitHorizontal,
    ToggleMaximize,
    CloseSplit,
    ToggleSidebar,
    TabsOverview,
    OpenInFiles,
    CommandPalette,
    Preferences,
    Dismiss,
}

/// Lazily allocated right-click menu state for a pane.
#[derive(Debug, Clone, Default)]
pub struct AppMenuState {
    pub open: bool,
    /// Where the pointer was, in window points.
    pub anchor: (f32, f32),
    pub context: AppMenuContext,
}

impl AppMenuState {
    pub fn show(&mut self, x: f32, y: f32, context: AppMenuContext) {
        self.open = true;
        self.anchor = (x, y);
        self.context = context;
    }

    pub fn dismiss(&mut self) {
        self.open = false;
    }
}

/// The horizontal anchor for a pointer at `x`. Rune opens the menu right of it, or left where
/// that doesn't fit; in a window too narrow for either, the menu slides left instead.
fn anchor_x(x: f32, window_width: f32) -> f32 {
    let needed = APP_MENU_WIDTH + WINDOW_MARGIN;
    if x + needed <= window_width || x >= needed {
        x
    } else {
        (window_width - needed).max(0.0)
    }
}

/// Builds a unified neo-brutalist `popover.terminal-menu box.linked` strip:
/// outer `9pt` border + `(2,3)` hard shadow, inner `7pt` clipped row so hover fills stay flush
/// inside the `2pt` ink outline while never clipping the outer drop shadow.
fn linked_menu_strip(key: String, mt: f32, mb: f32, segments: Vec<El>, tok: &BoxxyTokens) -> El {
    let mut inner = row()
        .w_full()
        .h(34.0)
        .radius(7.0)
        .clip_rounded(7.0)
        .fill(tok.control_bg);

    let count = segments.len();
    for (idx, seg) in segments.into_iter().enumerate() {
        inner = inner.child(seg);
        if idx + 1 < count {
            inner = inner.child(el().w(tok.border_width).h(34.0).fill(tok.ink_border));
        }
    }

    el().key(key)
        .w_full()
        .mt(mt)
        .mb(mb)
        .px(tok.border_width)
        .py(tok.border_width)
        .radius(9.0)
        .fill(tok.control_bg)
        .border(tok.border_width, tok.control_border)
        .box_shadow(tok.shadow_control)
        .child(inner)
}

/// Builds a text segment inside the top `[ Copy | Copy Link ]` linked strip.
fn linked_text_segment<S, F>(
    key: String,
    label: &str,
    enabled: bool,
    tok: &BoxxyTokens,
    action: AppMenuAction,
    on_action: F,
) -> El
where
    S: 'static,
    F: Fn(&mut S, AppMenuAction, &mut Tx) + Clone + 'static,
{
    let fg = if enabled {
        tok.card_fg
    } else {
        tok.card_fg.alpha(0.38)
    };

    let mut label_el = text(label).shrink().font(type_scale::BODY).color(fg);
    if enabled {
        label_el = label_el.group_color(tok.hover_fg);
    }

    let mut seg = row()
        .key(key)
        .grow(1.0)
        .min_w(0.0)
        .h(34.0)
        .px(10.0)
        .items_center()
        .role("menuitem")
        .label(label)
        .focusable(enabled)
        .fill(tok.control_bg)
        .child(label_el);

    if enabled {
        seg = seg
            .hover_group()
            .hover_fill(tok.menu_hover_on(tok.control_bg, tok.card_fg))
            .press_fill(tok.menu_hover_on(tok.control_bg, tok.card_fg))
            .hover_motion(Anim::INSTANT, Anim::INSTANT)
            .press_motion(Anim::INSTANT, Anim::INSTANT)
            .on_press(move |s: &mut S, tx: &mut Tx| on_action(s, action.clone(), tx));
    }

    seg
}

/// Builds a centered icon segment inside the 4-button split pane linked strip.
fn linked_icon_segment<S, F>(
    key: String,
    icon_name: &str,
    a11y_label: &str,
    enabled: bool,
    tok: &BoxxyTokens,
    action: AppMenuAction,
    on_action: F,
) -> El
where
    S: 'static,
    F: Fn(&mut S, AppMenuAction, &mut Tx) + Clone + 'static,
{
    let fg = if enabled {
        tok.card_fg
    } else {
        tok.card_fg.alpha(0.38)
    };

    let mut ic = boxxy_gpa::icon_el(icon_name, 16.0, fg);
    if enabled {
        ic = ic.group_color(tok.hover_fg);
    }

    let mut seg = el()
        .key(key)
        .grow(1.0)
        .min_w(0.0)
        .h(34.0)
        .center()
        .role("menuitem")
        .label(a11y_label)
        .focusable(enabled)
        .fill(tok.control_bg)
        .child(ic);

    if enabled {
        seg = seg
            .hover_group()
            .hover_fill(tok.menu_hover_on(tok.control_bg, tok.card_fg))
            .press_fill(tok.menu_hover_on(tok.control_bg, tok.card_fg))
            .hover_motion(Anim::INSTANT, Anim::INSTANT)
            .press_motion(Anim::INSTANT, Anim::INSTANT)
            .on_press(move |s: &mut S, tx: &mut Tx| on_action(s, action.clone(), tx));
    }

    seg
}

/// Renders the neo-brutalist right-click `AppMenu` when open. Mount it at the window's root,
/// where no pane clips it.
pub fn app_menu_view<S, F>(
    state: &AppMenuState,
    window_width: f32,
    key_prefix: &str,
    sidebar_open: bool,
    kit: &Kit,
    on_action: F,
) -> Option<El>
where
    S: 'static,
    F: Fn(&mut S, AppMenuAction, &mut Tx) + Clone + 'static,
{
    if !state.open {
        return None;
    }

    let tok = boxxy_tokens(kit);
    let ctx = &state.context;

    let section_separator = |k: &str| {
        el().key(k)
            .w_full()
            .h(tok.thin_border)
            .my(3.0)
            .mx(6.0)
            .fill(tok.ink_border.alpha(0.35))
    };

    let menu_row = |k: &str, label: &str, action: AppMenuAction| -> El {
        let cb = on_action.clone();
        row()
            .key(k)
            .w_full()
            .min_h(34.0)
            .px(12.0)
            .py(5.0)
            .radius(kit.radius.md)
            .items_center()
            .role("menuitem")
            .label(label)
            .focusable(true)
            .fill(Color::TRANSPARENT)
            .border(tok.border_width, Color::TRANSPARENT)
            .hover_group()
            .hover_fill(tok.menu_hover)
            .hover_border(tok.ink_border)
            .press_fill(tok.menu_hover)
            .press_border(tok.ink_border)
            .hover_motion(Anim::INSTANT, Anim::INSTANT)
            .press_motion(Anim::INSTANT, Anim::INSTANT)
            .child(
                text(label)
                    .shrink()
                    .font(type_scale::BODY)
                    .color(tok.popover_fg)
                    .group_color(tok.hover_fg),
            )
            .on_press(move |s: &mut S, tx: &mut Tx| cb(s, action.clone(), tx))
    };

    // ── Section 1: [ Copy | Copy Link / Copy Path ] unified linked strip ──────
    let copy_seg = linked_text_segment(
        format!("{key_prefix}-copy"),
        "Copy",
        ctx.has_selection,
        &tok,
        AppMenuAction::Copy,
        on_action.clone(),
    );

    let copy_path_seg = if let Some(ref path) = ctx.path_to_copy {
        let label = if path.starts_with("http://") || path.starts_with("https://") {
            "Copy Link"
        } else {
            "Copy Path"
        };
        linked_text_segment(
            format!("{key_prefix}-copy-path"),
            label,
            true,
            &tok,
            AppMenuAction::CopyPath(path.clone()),
            on_action.clone(),
        )
    } else {
        linked_text_segment(
            format!("{key_prefix}-copy-link-disabled"),
            "Copy Link",
            false,
            &tok,
            AppMenuAction::Dismiss,
            on_action.clone(),
        )
    };

    let copy_strip = linked_menu_strip(
        format!("{key_prefix}-copy-section"),
        2.0,
        8.0,
        vec![copy_seg, copy_path_seg],
        &tok,
    );

    // ── Section 3: 4 Split Pane icon controls unified linked strip ────────────
    let max_icon = if ctx.is_maximized {
        "boxxy-view-restore-symbolic"
    } else {
        "boxxy-view-fullscreen-symbolic"
    };
    let max_label = if ctx.is_maximized {
        "Restore Split"
    } else {
        "Maximize Split"
    };
    let can_maximize = ctx.has_splits || ctx.is_maximized;

    let split_strip = linked_menu_strip(
        format!("{key_prefix}-split-section"),
        6.0,
        8.0,
        vec![
            linked_icon_segment(
                format!("{key_prefix}-split-v"),
                "boxxy-split-vertical-symbolic",
                "Split Vertical",
                true,
                &tok,
                AppMenuAction::SplitVertical,
                on_action.clone(),
            ),
            linked_icon_segment(
                format!("{key_prefix}-split-h"),
                "boxxy-split-horizontal-symbolic",
                "Split Horizontal",
                true,
                &tok,
                AppMenuAction::SplitHorizontal,
                on_action.clone(),
            ),
            linked_icon_segment(
                format!("{key_prefix}-maximize"),
                max_icon,
                max_label,
                can_maximize,
                &tok,
                AppMenuAction::ToggleMaximize,
                on_action.clone(),
            ),
            linked_icon_segment(
                format!("{key_prefix}-close-split"),
                "boxxy-split-close-symbolic",
                "Close Split",
                true,
                &tok,
                AppMenuAction::CloseSplit,
                on_action.clone(),
            ),
        ],
        &tok,
    );

    let mut menu = col()
        .key(format!("{key_prefix}-popover"))
        .w(APP_MENU_WIDTH)
        .px(9.0)
        .py(9.0)
        .gap(2.0)
        .radius(kit.radius.xl)
        .fill(tok.popover_bg)
        .border(tok.border_width, tok.ink_border)
        .box_shadow(tok.shadow_popover)
        .role("menu")
        .label("Context Menu");

    if ctx.surface == AppMenuSurface::Terminal {
        menu = menu
            .child(copy_strip)
            .child(menu_row(
                &format!("{key_prefix}-paste"),
                "Paste",
                AppMenuAction::Paste,
            ))
            .child(menu_row(
                &format!("{key_prefix}-select-all"),
                "Select All",
                AppMenuAction::SelectAll,
            ))
            .child(menu_row(
                &format!("{key_prefix}-reset"),
                "Reset",
                AppMenuAction::ResetTerminal,
            ))
            .child(split_strip);
    }

    // ── Section 4 (Chromeless mode): Sidebar + Tabs Overview ─────────────
    if ctx.chromeless {
        menu = menu
            .child(menu_row(
                &format!("{key_prefix}-toggle-sidebar"),
                if sidebar_open {
                    "Close Sidebar"
                } else {
                    "Open Sidebar"
                },
                AppMenuAction::ToggleSidebar,
            ))
            .child(menu_row(
                &format!("{key_prefix}-tabs-overview"),
                "Tabs Overview",
                AppMenuAction::TabsOverview,
            ))
            .child(section_separator(&format!("{key_prefix}-div-app")));
    }

    // ── Section 5: App & Meta Actions ─────────────────────────────────────────
    if ctx.surface != AppMenuSurface::Sidebar {
        menu = menu.child(menu_row(
            &format!("{key_prefix}-open-in-files"),
            "Open in Files",
            AppMenuAction::OpenInFiles,
        ));
    }
    menu = menu
        .child(menu_row(
            &format!("{key_prefix}-command-palette"),
            "Command Palette",
            AppMenuAction::CommandPalette,
        ))
        .child(menu_row(
            &format!("{key_prefix}-preferences"),
            "Preferences",
            AppMenuAction::Preferences,
        ));

    let (x, y) = state.anchor;
    Some(
        menu.anchored_rect_fit(
            [anchor_x(x, window_width), y, 0.0, 0.0],
            Side::Right,
            Align::Start,
            0.0,
        )
        .anchored_margin(WINDOW_MARGIN)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .transition(Transition::none())
        .instant_changes()
        .modal_tx(true, move |s: &mut S, tx: &mut Tx| {
            on_action(s, AppMenuAction::Dismiss, tx);
        })
        .modal_secondary_repost(false),
    )
}
