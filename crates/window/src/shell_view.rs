//! Pure-Rust Rune view composition and demo fixture for [`AppWindowState`].

#![forbid(unsafe_code)]

use boxxy_bookmarks::{bookmark_delete_view, bookmark_menu_view, bookmarks_sidebar_view};
use boxxy_claw_ui::{SidebarAction, past_session_card_view, past_session_menu_view};
use boxxy_claw_widget::{ClawInputBinding, OverlayAction, recent_menu_view};
use boxxy_core_widgets::{HEADER_ICON_WIDTH, TactileButton};
use boxxy_store::store_question_view;
use boxxy_terminal::{
    Direction, PaneAction, PaneState, TabAction, tab_preview_view, tab_terminal_view_with_tx,
};
use boxxy_themes::{BoxxyChrome, Surface, boxxy_tokens, type_scale};
use rune::{Color, Edge, El, TextEdit, Transition, Tx, col, el, row, text};
use rune_kit::Kit;

use crate::application_detector::TabIndicatorKind;
use crate::boxxy_news::boxxy_news_dialog_view;
use crate::close_protection::close_dialog_view;
use crate::context_menu::context_menu_view;
use crate::detached_sessions::{background_shells_dialog_view, background_shells_pill};
use crate::media::welcome_dialog_view;
use crate::shell::{AppWindowState, CONTENT_MIN_WIDTH, HEADERBAR_HEIGHT, WindowAction, WindowTab};
use crate::shell_tabs::tab_drop_target;
use crate::store_bridge::store_modal_overlay_view;
use crate::tab_bar::{TabBarAction, TabMeta, tab_bar_view};
use crate::tab_bell::TabBell;
use crate::tab_menu::{TabColor, tab_context_menu_view};
use crate::tab_title::ResolvedTabTitle;
use crate::toast_view::{asset_updates_toast_view, toast_region_view};
use crate::update_dialog::update_dialog_view;
use crate::whats_new_view::{RangeFields, whats_new_dialog_view};
use crate::widgets::{
    SIDEBAR_HEADER_ICONS_WIDTH, SIDEBAR_SLIDE, SidebarTab, TabOverviewAction, TabPlace,
    fit_sidebar_width, header_flight, sidebar_resize_handle, tab_flight, tab_overview_view,
    window_sidebar_body_view, window_sidebar_header_view,
};
use crate::window_controls::{WindowButtonLayout, window_controls_row};

/// Widest average in the development tag, whose text has to be placed before it is measured.
const DEV_LABEL_CHAR_WIDTH: f32 = 6.5;

/// Space before the buttons in the window's corner.
const CORNER_INSET: f32 = 8.0;
/// How much wider the sidebar's button is while the sidebar is open.
const TOGGLE_STRETCH: f32 = 16.0;

/// Renders the complete Boxxy Terminal MVU window shell (full-height docked sidebar beside the
/// `HeaderBar` + `BoxxyTabBar` + active `TabTerminalState` column, plus modal dialogs).
pub fn app_window_view<S, F>(
    win: &mut AppWindowState,
    width: f32,
    height: f32,
    scale: f32,
    kit: &Kit,
    on_action: F,
) -> El
where
    S: 'static,
    F: Fn(&mut S, WindowAction) + Clone + 'static,
{
    let on_win = on_action.clone();
    app_window_view_with_tx(
        win,
        width,
        height,
        scale,
        kit,
        None,
        on_action,
        move |s: &mut S, act, _tx: &mut Tx| on_win(s, act),
    )
}

/// Renders the complete Boxxy Terminal MVU window shell with a [`Tx`]-aware callback for
/// host window operations (`MinimizeWindow`, `MaximizeWindow`, `RequestCloseWindow`, `CloseDialog`).
#[allow(clippy::too_many_lines, clippy::too_many_arguments)]
pub fn app_window_view_with_tx<S, F, W>(
    win: &mut AppWindowState,
    width: f32,
    height: f32,
    scale: f32,
    kit: &Kit,
    claw_inputs: Option<&ClawInputBinding<'_, S>>,
    on_action: F,
    on_window_cmd: W,
) -> El
where
    S: 'static,
    F: Fn(&mut S, WindowAction) + Clone + 'static,
    W: Fn(&mut S, WindowAction, &mut Tx) + Clone + 'static,
{
    let tok = boxxy_tokens(kit);
    // The header bar of some styles continues the terminal, or the Claw drawer over it.
    let below_header = tok
        .header_continues_terminal()
        .then(|| win.active_tab()?.terminal.active_pane())
        .flatten();
    let drawer_shown = below_header.is_some_and(PaneState::is_claw_drawer_visible);
    let header_kit = below_header.map(|pane| {
        let below = if drawer_shown {
            tok.window_bg
        } else {
            pane.background()
        };
        kit.clone().with_ext(tok.with_header_like(below))
    });
    let header_kit = header_kit.as_ref().unwrap_or(kit);
    let header_tok = boxxy_tokens(header_kit);
    let w = width.max(320.0);
    let h = height.max(240.0);
    let resolved = win.resolved_titles();
    let tab_pairs: Vec<(TabMeta, ResolvedTabTitle)> = win
        .tabs
        .iter()
        .zip(resolved)
        .map(|(t, r)| (t.meta.clone(), r))
        .collect();

    let show_header = win.is_headerbar_visible();
    let sidebar_open = win.sidebar_open;
    let docked_max_w = w - tok.chrome_border - CONTENT_MIN_WIDTH;
    let docked_w = fit_sidebar_width(win.sidebar_width, docked_max_w);
    let content_w = if sidebar_open {
        (w - docked_w - tok.chrome_border).max(120.0)
    } else {
        w
    };

    let leading_win_w = WindowButtonLayout::width_for(&win.window_buttons.leading);
    let trailing_win_w = WindowButtonLayout::width_for(&win.window_buttons.trailing);
    let mut left_chrome_w = 16.0;
    // Room for the buttons in the window's corner, which are over the open sidebar otherwise.
    if !sidebar_open {
        left_chrome_w += HEADER_ICON_WIDTH + 36.0;
        if leading_win_w > 0.0 {
            left_chrome_w += leading_win_w + 6.0;
        }
    }
    let mut right_chrome_w = 16.0 + HEADER_ICON_WIDTH + 6.0;
    if trailing_win_w > 0.0 {
        right_chrome_w += trailing_win_w + 6.0;
    }
    let dev_label = win
        .is_dev_mode
        .then(|| boxxy_sys_utils::dev_header_tag().unwrap_or_else(|| "DEV".to_string()));
    if let Some(label) = &dev_label {
        right_chrome_w += label.chars().count() as f32 * DEV_LABEL_CHAR_WIDTH + 24.0;
    }
    if win.bg_shells_dialog.count() > 0 {
        right_chrome_w += 54.0;
    }
    let corner_room = left_chrome_w - 16.0;
    let mut corner_w = HEADER_ICON_WIDTH;
    if leading_win_w > 0.0 {
        corner_w += leading_win_w + 6.0;
    }
    // The button is wider while the sidebar is open, if its page icons leave the room.
    let toggle_stretch = if sidebar_open {
        (docked_w - CORNER_INSET - corner_w - SIDEBAR_HEADER_ICONS_WIDTH).clamp(0.0, TOGGLE_STRETCH)
    } else {
        0.0
    };
    let tab_bar_avail = (content_w - left_chrome_w - right_chrome_w).max(160.0);

    let (corner_fg, corner_kit) = if sidebar_open {
        (tok.sidebar_fg, kit)
    } else {
        (header_tok.headerbar_fg, header_kit)
    };
    let on_sidebar = on_action.clone();
    let sidebar_btn = TactileButton::header_icon(
        "hdr-sidebar-toggle",
        "boxxy-dock-left-symbolic",
        "Toggle Sidebar",
    )
    .in_header(corner_fg)
    .build(kit)
    .w(HEADER_ICON_WIDTH + toggle_stretch)
    .keyboard_focus_only()
    .on_press(move |s: &mut S| on_sidebar(s, WindowAction::ToggleSidebar));

    // The menu's title field starts with the title the tab has.
    let fill_title = {
        let access = claw_inputs.map(|inputs| inputs.rename_field().access);
        let titles: Vec<_> = tab_pairs
            .iter()
            .filter_map(|(meta, _)| Some((meta.id.clone(), meta.custom_title.clone()?)))
            .collect();
        move |s: &mut S, tab_id: &str| {
            if let Some(access) = &access {
                let title = titles.iter().find(|(id, _)| id == tab_id);
                *access(s) = TextEdit::new(title.map_or("", |(_, title)| title));
            }
        }
    };

    let (on_tb, fill) = (on_action.clone(), fill_title.clone());
    let on_maximize = on_window_cmd.clone();
    let tab_bar = tab_bar_view(
        &win.window_id,
        &tab_pairs,
        win.active_tab_idx,
        tab_bar_avail,
        &win.tab_bar,
        header_kit,
        move |s: &mut S, act| {
            if let TabBarAction::OpenContextMenu { tab_id, .. } = &act {
                fill(s, tab_id);
            }
            on_tb(s, WindowAction::TabBar(act));
        },
        move |s: &mut S, tx: &mut Tx| on_maximize(s, WindowAction::MaximizeWindow, tx),
    );

    let on_overview = on_action.clone();
    let overview_btn = TactileButton::header_icon(
        "hdr-tab-overview",
        "boxxy-tab-overview-symbolic",
        "Tabs Overview",
    )
    .in_header(header_tok.headerbar_fg)
    .selected(win.tab_overview.open)
    .build(kit)
    .keyboard_focus_only()
    .on_press(move |s: &mut S| on_overview(s, WindowAction::ToggleTabOverview));

    let mut right_controls = row().key("hdr-right-controls").gap(6.0).items_center();

    if let Some(dev_label) = dev_label {
        right_controls = right_controls.child(
            el().key("hdr-dev-badge")
                .px(8.0)
                .py(2.0)
                .radius(6.0)
                .fill(tok.warning_bg.alpha(0.20))
                .border(1.0, tok.warning_bg.alpha(0.45))
                .child(
                    text(dev_label)
                        .font(type_scale::em(0.78, 800.0))
                        .color(tok.warning_bg),
                ),
        );
    }

    if let Some(pill) = background_shells_pill("hdr-bg-shells", &win.bg_shells_dialog, kit) {
        let on_bg = on_action.clone();
        right_controls = right_controls
            .child(pill.on_press(move |s: &mut S| on_bg(s, WindowAction::OpenBackgroundShells)));
    }

    right_controls = right_controls.child(overview_btn);

    if !win.window_buttons.trailing.is_empty() {
        right_controls = right_controls.child(window_controls_row(
            "hdr-window-controls",
            &win.window_buttons.trailing,
            win.is_maximized,
            header_kit,
            on_window_cmd.clone(),
        ));
    }

    let header_bg = if win.glass_tint.is_some() && !drawer_shown {
        Color::TRANSPARENT
    } else {
        header_tok.headerbar_bg
    };
    let mut headerbar = row()
        .key("boxxy-headerbar")
        .w_full()
        .h(HEADERBAR_HEIGHT)
        .px(8.0)
        .gap(6.0)
        .items_center()
        .window_drag();

    let mut corner = row().key("window-corner").gap(6.0).items_center();
    if !win.window_buttons.leading.is_empty() {
        corner = corner.child(window_controls_row(
            "hdr-window-controls-leading",
            &win.window_buttons.leading,
            win.is_maximized,
            corner_kit,
            on_window_cmd.clone(),
        ));
    }
    let corner = corner.child(sidebar_btn);
    headerbar = headerbar
        .child(el().key("hdr-corner-room").ml(-6.0).w(corner_room))
        .child(tab_bar)
        .child(right_controls);

    let header_occupied = if show_header {
        HEADERBAR_HEIGHT + tok.chrome_border
    } else {
        0.0
    };
    let body_h = (h - header_occupied).max(120.0);

    let mut body_row = row().key("window-body").w_full().grow(1.0).min_h(0.0);

    let keyboard_elsewhere = win.keyboard_elsewhere;
    // In the overview, the tab is in its card instead.
    if let Some(active_tab) = win
        .tabs
        .get_mut(win.active_tab_idx)
        .filter(|_| !win.tab_overview.open)
    {
        active_tab
            .terminal
            .background_image
            .clone_from(&win.background_image);
        active_tab.terminal.see_through = win.glass_tint.is_some();
        if win.glass_tint.is_some() {
            for pane in active_tab.terminal.panes.values_mut() {
                pane.view.config.draw_background = false;
            }
        }
        active_tab.terminal.keyboard_elsewhere = keyboard_elsewhere;
        let on_term = on_window_cmd.clone();
        let term_el = tab_terminal_view_with_tx(
            &mut active_tab.terminal,
            content_w,
            body_h,
            scale,
            kit,
            claw_inputs,
            move |s: &mut S, act, tx: &mut Tx| on_term(s, WindowAction::Terminal(act), tx),
        );
        let stage = el()
            .key("window-terminal-stage")
            .grow(1.0)
            .min_w(0.0)
            .h_full()
            .child(term_el);
        body_row = body_row.child(tab_flight(stage, &active_tab.meta.id, TabPlace::Window));
    }

    // Nothing may be behind a sidebar that shows the desktop, so the content has the background.
    let background = win.glass_tint.unwrap_or(tok.window_bg);
    let (root_bg, content_bg) = if tok.over_desktop {
        (Color::TRANSPARENT, background)
    } else {
        (background, Color::TRANSPARENT)
    };
    let mut content_col = col()
        .key("window-content")
        .w(content_w)
        .h_full()
        .min_h(0.0)
        .fill(content_bg);

    // Like the tab below it, the header bar is in the card while the overview is open.
    if show_header
        && !win.tab_overview.open
        && let Some(tab) = win.active_tab()
    {
        let header = col()
            .key("window-header")
            .w_full()
            .fill(header_bg)
            .child(headerbar)
            .child(el().w_full().h(tok.chrome_border).fill(tok.ink_border));
        content_col = content_col.child(header_flight(header, &tab.meta.id, TabPlace::Window));
    }
    content_col = content_col.child(body_row);

    // Painted below the corner and the sidebar's header, but after them for the Tab key.
    let mut layout = row()
        .key("window-layout")
        .w_full()
        .h_full()
        .min_h(0.0)
        .paint_order(-2);
    if sidebar_open {
        let sidebar = col()
            .key("window-sidebar")
            .w(docked_w)
            .h_full()
            .min_h(0.0)
            .surface(&tok, Surface::Sidebar)
            .label("Sidebar")
            .child(sidebar_body(
                win,
                docked_w,
                kit,
                claw_inputs,
                &on_action,
                &on_window_cmd,
            ));
        let separator = el()
            .key("sidebar-separator")
            .w(tok.chrome_border)
            .h_full()
            .fill(tok.ink_border);
        layout = layout.child(
            row()
                .key("window-sidebar-dock")
                .h_full()
                .min_h(0.0)
                .transition(Transition::move_edge(Edge::Leading).fade_last(0.01))
                .transition_motion(SIDEBAR_SLIDE, SIDEBAR_SLIDE)
                .child(sidebar)
                .child(separator),
        );
    }
    layout = layout.child(content_col);

    let mut root = el()
        .key(format!("app-window-{}", win.window_id))
        .size(w, h)
        .clip_rounded(0.0)
        .fill(root_bg);
    if show_header || sidebar_open {
        root = root.child(
            corner
                .absolute(CORNER_INSET, 0.0)
                .h(HEADERBAR_HEIGHT)
                .transition(Transition::identity()),
        );
    }
    // The sidebar's edge uncovers its header beside the corner, so that nothing slides below it.
    let header_x = CORNER_INSET + corner_w + toggle_stretch;
    let on_tab = on_action.clone();
    // The icon of the page that shows closes the sidebar.
    let active_page = win.sidebar_tab;
    let mut sidebar_header = window_sidebar_header_view(
        "sidebar",
        header_x,
        docked_w,
        sidebar_open,
        win.sidebar_tab,
        kit,
        move |s: &mut S, tab| {
            let action = if tab == active_page {
                WindowAction::ToggleSidebar
            } else {
                WindowAction::SetSidebarTab(tab)
            };
            on_tab(s, action);
        },
    );
    if sidebar_open {
        let on_menu = on_window_cmd.clone();
        sidebar_header =
            sidebar_header
                .window_drag()
                .on_secondary_press(move |s: &mut S, p, tx: &mut Tx| {
                    on_menu(s, WindowAction::OpenSidebarMenu { x: p.x, y: p.y }, tx);
                });
    }
    root = root.child(sidebar_header.paint_order(-1)).child(layout);
    root = tab_drop_target(root, win, on_action.clone());

    if sidebar_open {
        root = root.child(sidebar_resize_handle(
            h,
            docked_w,
            docked_max_w,
            tok.chrome_border,
            on_action.clone(),
        ));
    }

    if win.sidebar_open && win.sidebar_tab == SidebarTab::Claw {
        let on_claw = on_window_cmd.clone();
        let rename = claw_inputs.map(ClawInputBinding::rename_field);
        if let Some(menu) = past_session_menu_view(
            &win.claw_sidebar,
            rename.as_ref(),
            kit,
            move |s: &mut S, act, tx: &mut Tx| on_claw(s, WindowAction::ClawSidebar(act), tx),
        ) {
            root = root.child(menu);
        }
        root = root.children(past_session_card_view(&win.claw_sidebar, kit));
    }

    if let Some(pane) = win.pane_with_session_menu()
        && let Some(aux) = &pane.aux
    {
        let (on_menu, pane_id) = (on_window_cmd.clone(), pane.id.clone());
        let rename = claw_inputs.map(ClawInputBinding::rename_field);
        root = root.children(recent_menu_view(
            &aux.claw_overlay.picker,
            &pane.id,
            rename.as_ref(),
            kit,
            move |s: &mut S, act, tx: &mut Tx| {
                let action = PaneAction::ClawOverlay(pane_id.clone(), OverlayAction::Picker(act));
                on_menu(s, WindowAction::Terminal(TabAction::Pane(action)), tx);
            },
        ));
    }

    let on_bookmark = {
        let on_window_cmd = on_window_cmd.clone();
        move |s: &mut S, act, tx: &mut Tx| on_window_cmd(s, WindowAction::Bookmarks(act), tx)
    };
    if win.is_bookmark_menu_open() {
        let rename = claw_inputs.map(ClawInputBinding::rename_field);
        if let Some(menu) = bookmark_menu_view(
            &win.bookmarks_sidebar,
            rename.as_ref(),
            kit,
            on_bookmark.clone(),
        ) {
            root = root.child(menu);
        }
    }

    if win.tab_overview.open {
        let on_ov = on_action.clone();
        let cards = win.overview_cards();
        let search = claw_inputs.map(ClawInputBinding::tab_search_field);
        let (tabs, background) = (&mut win.tabs, &win.background_image);
        if let Some(ov_el) = tab_overview_view(
            &win.tab_overview,
            &tab_pairs,
            &cards,
            win.active_tab_idx,
            win.is_dev_mode,
            &win.bg_shells_dialog,
            w,
            h,
            body_h / content_w,
            search.as_ref(),
            kit,
            |idx, width| {
                let tab = &mut tabs[idx].terminal;
                tab.background_image.clone_from(background);
                tab_preview_view(tab, (content_w, body_h), width, scale, kit)
            },
            move |s: &mut S, act| {
                if let TabOverviewAction::OpenTabMenu(tab_id) = &act {
                    fill_title(s, tab_id);
                }
                on_ov(s, WindowAction::TabOverview(act));
            },
        ) {
            root = root.child(ov_el);
        }
    }

    let menu = &win.tab_bar.context_menu;
    if let Some(open_id) = &menu.open_tab_id
        && let Some(tab) = win.tabs.iter().find(|t| t.meta.id == *open_id)
    {
        let on_menu = on_window_cmd.clone();
        let title = claw_inputs.map(ClawInputBinding::rename_field);
        root = root.child(tab_context_menu_view(
            menu,
            tab,
            win.tabs.len(),
            title.as_ref(),
            kit,
            move |s: &mut S, act, tx: &mut Tx| on_menu(s, WindowAction::TabBar(act), tx),
        ));
    }

    if let Some(menu) = context_menu_view(win, w, kit, on_window_cmd.clone()) {
        root = root.child(menu);
    }

    if let Some(question) = bookmark_delete_view(&win.bookmarks_sidebar, kit, on_bookmark) {
        root = root.child(question);
    }

    if win.bg_shells_dialog.open {
        let on_bg = on_action.clone();
        if let Some(bg_el) =
            background_shells_dialog_view(&win.bg_shells_dialog, kit, move |s: &mut S, act| {
                on_bg(s, WindowAction::BackgroundShells(act));
            })
        {
            root = root.child(bg_el);
        }
    }

    if let Some(store_state) = win.store_dialog.state() {
        let on_store = on_action.clone();
        let on_store = move |s: &mut S, act| on_store(s, WindowAction::Store(act));
        let search = claw_inputs.map(ClawInputBinding::store_search_field);
        root = root.child(store_modal_overlay_view(
            store_state,
            search.as_ref(),
            w,
            h,
            kit,
            on_store.clone(),
        ));
        root = root.children(store_question_view(store_state, kit, on_store));
    }

    if win.welcome_dialog.open {
        let on_wel = on_action.clone();
        if let Some(wel_el) =
            welcome_dialog_view(&win.welcome_dialog, w, h, kit, move |s: &mut S, act| {
                on_wel(s, WindowAction::Welcome(act));
            })
        {
            root = root.child(wel_el);
        }
    }

    if win.whats_new_dialog.open {
        let on_wn = on_action.clone();
        let fields = claw_inputs.map(|inputs| {
            let [from, to] = inputs.commit_range_fields();
            RangeFields { from, to }
        });
        root = root.children(whats_new_dialog_view(
            &win.whats_new_dialog,
            fields.as_ref(),
            w,
            h,
            kit,
            move |s: &mut S, act| on_wn(s, WindowAction::WhatsNew(act)),
        ));
    }

    if win.boxxy_news_dialog.open {
        let on_news = on_action.clone();
        if let Some(news_el) =
            boxxy_news_dialog_view(&win.boxxy_news_dialog, w, h, kit, move |s: &mut S, act| {
                on_news(s, WindowAction::BoxxyNews(act));
            })
        {
            root = root.child(news_el);
        }
    }

    if let Some(offer) = &win.update_dialog {
        let on_update = on_window_cmd.clone();
        root = root.child(update_dialog_view(
            offer,
            win.bg_shells_dialog.count(),
            kit,
            move |s: &mut S, act, tx: &mut Tx| on_update(s, WindowAction::Update(act), tx),
        ));
    }

    // Closing can be asked for while any of the dialogs above is open.
    if let Some(ref close_state) = win.close_dialog {
        let on_close = on_window_cmd;
        root = root.child(close_dialog_view(
            close_state,
            kit,
            move |s: &mut S, d, tx: &mut Tx| {
                on_close(s, WindowAction::CloseDialog(d), tx);
            },
        ));
    }

    let on_toast = on_action.clone();
    let toast = toast_region_view(&win.toast_region, kit, move |s: &mut S, act| {
        on_toast(s, WindowAction::Toast(act));
    });
    let toast = toast.or_else(|| {
        if win.toast_region.modal_open || win.has_open_dialog() {
            return None;
        }
        let on_rev = on_action.clone();
        asset_updates_toast_view(
            &win.asset_updates_toast,
            kit,
            move |s: &mut S| on_rev(s, WindowAction::ReviewAssetUpdatesToast),
            move |s: &mut S| on_action(s, WindowAction::DismissAssetUpdatesToast),
        )
    });

    root.children(toast)
}

/// Sidebar interior below its header. Footer shortcuts go to their window-level dialogs.
fn sidebar_body<S, F, W>(
    win: &AppWindowState,
    width: f32,
    kit: &Kit,
    claw_inputs: Option<&ClawInputBinding<'_, S>>,
    on_action: &F,
    on_window_cmd: &W,
) -> El
where
    S: 'static,
    F: Fn(&mut S, WindowAction) + Clone + 'static,
    W: Fn(&mut S, WindowAction, &mut Tx) + Clone + 'static,
{
    let on_claw = on_window_cmd.clone();
    let on_bookmark = on_window_cmd.clone();
    let on_menu = on_window_cmd.clone();
    let on_filter = on_action.clone();
    let on_palette = on_action.clone();
    let character_id = win
        .claw_sidebar
        .agent
        .as_ref()
        .map(|a| a.character_id.clone())
        .filter(|id| !id.is_empty());
    window_sidebar_body_view(
        "sidebar",
        win.sidebar_tab,
        &win.claw_sidebar,
        claw_inputs
            .map(ClawInputBinding::history_search_field)
            .as_ref(),
        &win.colors_sidebar,
        || {
            let search = claw_inputs.map(ClawInputBinding::bookmark_search_field);
            bookmarks_sidebar_view(
                &win.bookmarks_sidebar,
                search.as_ref(),
                width,
                kit,
                move |s: &mut S, act, tx: &mut Tx| on_bookmark(s, WindowAction::Bookmarks(act), tx),
            )
        },
        kit,
        move |s: &mut S, act, tx: &mut Tx| {
            let models = |open_dreams| WindowAction::OpenModelSelection {
                character_id: character_id.clone(),
                open_dreams,
            };
            let act = match act {
                SidebarAction::OpenModelSelection => models(false),
                SidebarAction::OpenDreamsModelSelection => models(true),
                SidebarAction::OpenMcpSettings => {
                    WindowAction::OpenPreferencesPage("mcp".to_string())
                }
                other => WindowAction::ClawSidebar(other),
            };
            on_claw(s, act, tx);
        },
        move |s: &mut S, q| on_filter(s, WindowAction::SetColorsFilter(q)),
        move |s: &mut S, act| on_palette(s, WindowAction::TerminalPalette(act)),
    )
    .on_secondary_press(move |s: &mut S, p, tx: &mut Tx| {
        on_menu(s, WindowAction::OpenSidebarMenu { x: p.x, y: p.y }, tx);
    })
}

/// Builds a rich multi-tab [`AppWindowState`] fixture showcasing Smart Tab Naming
/// collision disambiguation, tab color dots, Claw/Bell indicators, `--dev` badge,
/// Background Shells count pill, and a split active tab.
#[must_use]
pub fn demo_window_state() -> AppWindowState {
    let mut tab1 = WindowTab {
        meta: TabMeta {
            id: "tab-1".to_string(),
            custom_title: None,
            color: Some(TabColor::Green),
            indicator: TabIndicatorKind::Claw,
            bell: None,
            pinned: false,
        },
        terminal: boxxy_terminal::demo_split_tree_tab(false, None),
        is_non_terminal: false,
    };
    tab1.terminal.active_pane_id = "pane-1".to_string();
    if let Some(pane) = tab1.terminal.active_pane_mut() {
        pane.working_dir = Some("/home/demo/projects/boxxy-rune/src".to_string());
    }
    let pane_in = |id: &str, dir: Option<&str>| {
        let mut pane = PaneState::new_blank(id);
        pane.working_dir = dir.map(str::to_string);
        pane
    };

    let mut tab2 = WindowTab::new(
        "tab-2",
        pane_in("pane-t2", Some("/home/demo/projects/boxxy-agent/src")),
    );
    tab2.meta.color = Some(TabColor::Blue);

    let mut editor = pane_in("pane-t3", Some("/home/demo/projects/boxxy-rune"));
    editor.foreground_process = Some("nvim".to_string());
    let mut tab3 = WindowTab::new("tab-3", editor);
    tab3.meta.color = Some(TabColor::Orange);
    tab3.meta.indicator = TabIndicatorKind::Timer;

    let mut remote = pane_in("pane-t4", None);
    remote.title = Some("prod@api-01: /var/log/nginx".to_string());
    remote.foreground_process = Some("ssh".to_string());
    let tab4 = WindowTab::new("tab-4", remote);

    let mut win = AppWindowState::new("win-main", tab1);
    win.home_dir_override = Some("/home/demo".to_string());
    win.hostname_override = Some("workstation".to_string());
    win.is_dev_mode = true;
    win.sidebar_open = true;
    win.bg_shells_dialog
        .sessions
        .push(boxxy_agent::ipc::pty::DetachedSessionInfo {
            pid: 4242,
            pane_id: "detached-1".to_string(),
            idle_secs: 185,
            cwd: "/home/demo/projects/boxxy-rune".to_string(),
            foreground_process: "cargo".to_string(),
            waiting_for_input: false,
            character_id: "niko-una".to_string(),
            character_name: "Niko".to_string(),
            character_slug: "niko-una".to_string(),
            session_id: "sess-4242".to_string(),
            pending_task_count: 1,
        });
    win.add_tab(tab2);
    win.add_tab(tab3);
    win.add_tab(tab4);
    win.select_tab(0);
    win.tabs[1].meta.bell = Some(TabBell::default());
    win
}

/// Ensures `Direction` is re-exported cleanly for pane drag-and-drop callers.
pub const fn _direction_marker(_: Direction) {}
