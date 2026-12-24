use std::cell::RefCell;
use std::rc::Rc;

use boxxy_claw_protocol::ClawMessage;
use boxxy_settings::PaneMoveHandleMode;
use boxxy_themes::build_boxxy_kit;
use boxxy_vte::engine::event::Event as VteEvent;
use rune::{App, AppSpec, Cx, Env};

use crate::{
    AppMenuContext, Direction, MediaKind, MediaPreviewState, Osc94Progress, PaneDragPayload,
    PaneOutput, PaneState, SPLIT_DIVIDER_THICKNESS, SearchBarAction, SearchBarState, SplitTree,
    TabTerminalState, classify_media_uri, demo_split_tree_tab, tab_terminal_view,
};

#[test]
fn fresh_pane_allocates_zero_aux_ui_until_activated() {
    let mut pane = PaneState::new_blank("p0");
    assert!(!pane.is_aux_allocated());

    pane.open_search_bar();
    assert!(pane.is_aux_allocated());
    assert!(pane.aux.as_ref().is_some_and(|a| a.search_bar.open));

    pane.apply_search_action(SearchBarAction::QueryChanged("cargo".to_string()));
    assert_eq!(pane.view.search_query.as_deref(), Some("cargo"));

    pane.apply_search_action(SearchBarAction::Dismiss);
    assert!(pane.view.search_query.is_none());
    assert!(pane.aux.as_ref().is_some_and(|a| !a.search_bar.open));
}

#[test]
fn search_bar_respects_alt_screen_two_char_guard_and_regex_escaping() {
    let mut sb = SearchBarState::new();
    sb.open_standard();
    sb.query = "a".to_string();

    // Alt-screen suppresses 1-char passive highlight unless forced.
    assert_eq!(sb.effective_viewport_query(true, false), None);
    assert_eq!(
        sb.effective_viewport_query(true, true).as_deref(),
        Some("a")
    );
    assert_eq!(
        sb.effective_viewport_query(false, false).as_deref(),
        Some("a")
    );

    sb.query = "foo.bar[0]".to_string();
    sb.whole_words = true;
    assert_eq!(sb.compiled_pattern().as_deref(), Some(r"\bfoo\.bar\[0\]\b"));
}

#[test]
fn media_uri_classifier_and_preview_pin_semantics() {
    assert_eq!(
        classify_media_uri("file:///tmp/screenshot.PNG?raw=1"),
        Some(MediaKind::Image)
    );
    assert_eq!(
        classify_media_uri("https://boxxy.dev/demo.mp4#t=2"),
        Some(MediaKind::Video)
    );
    assert_eq!(classify_media_uri("https://boxxy.dev/index.html"), None);

    let mut preview = MediaPreviewState::default();
    assert!(preview.show("/tmp/a.webp", 20.0, 40.0, true));
    assert!(!preview.is_pinned);
    // Pin on click
    assert!(preview.show("/tmp/a.webp", 20.0, 40.0, false));
    assert!(preview.is_pinned);
    // Hovering another URI must not override pinned preview
    assert!(preview.show("/tmp/b.png", 40.0, 60.0, true));
    assert_eq!(preview.active_uri.as_deref(), Some("/tmp/a.webp"));
}

#[test]
fn pane_handles_osc133_lazy_error_and_claw_bridge() {
    let mut pane = PaneState::new_blank("p1");
    pane.working_dir = Some("/tmp/work".to_string());
    pane.last_command = Some("cargo check".to_string());

    let (tx, rx) = async_channel::unbounded();
    let out = pane.handle_vte_event(VteEvent::Osc133D(Some(101)), Some(&tx));
    assert!(matches!(out, Some(PaneOutput::Osc133D(_, Some(101)))));
    // Whether the failure is worth a notice is up to the agent.
    assert!(!pane.passive_badge.lazy_error);
    pane.passive_badge.lazy_error = true;

    let msg = rx.try_recv().expect("ClawMessage::CommandFinished sent");
    assert!(matches!(
        msg,
        ClawMessage::CommandFinished {
            exit_code: 101,
            cwd,
            ..
        } if cwd == "/tmp/work"
    ));

    // The next command that works clears the notice.
    let _ = pane.handle_vte_event(VteEvent::Osc133D(Some(0)), Some(&tx));
    assert!(!pane.passive_badge.lazy_error);

    // OSC 9;4 progress updates OSD state.
    let _ = pane.handle_vte_event(
        VteEvent::ProgressChanged {
            state: 1,
            progress: 75,
        },
        None,
    );
    assert_eq!(pane.osd.progress, Osc94Progress::Normal(0.75));
}

#[test]
fn split_tree_four_way_splits_divider_resize_neighbor_focus_and_move() {
    let mut tree = SplitTree::single("p1");
    assert!(!tree.has_splits());

    assert!(tree.split_pane("p1", "p2", Direction::Right));
    assert!(tree.split_pane("p1", "p3", Direction::Down));
    assert!(tree.split_pane("p2", "p4", Direction::Down));
    assert_eq!(tree.pane_count(), 4);

    // Directional neighbor lookup in 2x2 grid:
    // [p1 | p2]
    // [p3 | p4]
    assert_eq!(
        tree.find_neighbor("p1", Direction::Right, 1000.0, 600.0)
            .as_deref(),
        Some("p2")
    );
    assert_eq!(
        tree.find_neighbor("p1", Direction::Down, 1000.0, 600.0)
            .as_deref(),
        Some("p3")
    );
    assert_eq!(
        tree.find_neighbor("p4", Direction::Left, 1000.0, 600.0)
            .as_deref(),
        Some("p3")
    );
    assert_eq!(
        tree.find_neighbor("p4", Direction::Up, 1000.0, 600.0)
            .as_deref(),
        Some("p2")
    );

    // Divider drag resize clamps within [0.12, 0.88] and updates pane widths.
    let (_, divs_before) = tree.layout(1000.0, 600.0, SPLIT_DIVIDER_THICKNESS);
    let root_div = divs_before[0];
    assert!(tree.adjust_ratio(root_div.split_id, 150.0, root_div.parent_extent));
    let (rects_after, _) = tree.layout(1000.0, 600.0, SPLIT_DIVIDER_THICKNESS);
    let p1_rect = rects_after.iter().find(|(id, _)| id == "p1").unwrap().1;
    let p2_rect = rects_after.iter().find(|(id, _)| id == "p2").unwrap().1;
    assert!(p1_rect.width > p2_rect.width + 200.0);

    // Move p3 to the Right of p4 via drag-and-drop reparenting.
    assert!(tree.move_pane("p3", "p4", Direction::Right));
    assert_eq!(tree.pane_count(), 4);
    assert_eq!(
        tree.find_neighbor("p4", Direction::Right, 1000.0, 600.0)
            .as_deref(),
        Some("p3")
    );

    // Remove pane collapses parent cleanly; cannot remove last pane.
    assert!(tree.remove_pane("p3"));
    assert!(tree.remove_pane("p4"));
    assert!(tree.remove_pane("p2"));
    assert_eq!(tree.pane_count(), 1);
    assert!(!tree.remove_pane("p1"));
}

#[test]
fn pane_move_handle_mode_gating() {
    let pane = PaneState::new_blank("p1");
    assert!(!pane.drag_handle_enabled(PaneMoveHandleMode::SplitPanesOnly, false));
    assert!(pane.drag_handle_enabled(PaneMoveHandleMode::SplitPanesOnly, true));
    assert!(pane.drag_handle_enabled(PaneMoveHandleMode::Always, false));
    assert!(!pane.drag_handle_enabled(PaneMoveHandleMode::Never, true));
}

#[test]
fn headless_runtime_verifies_split_resize_maximize_search_and_drop_zone_preview() {
    struct Harness {
        tab: Rc<RefCell<TabTerminalState>>,
    }

    let app = App::new(AppSpec::new(
        "SplitTree Harness",
        (1000.0, 640.0),
        || Harness {
            tab: Rc::new(RefCell::new(demo_split_tree_tab(
                true,
                Some(Direction::Right),
            ))),
        },
        |s: &Harness, cx: &mut Cx<Harness>| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, true);
            let scale = cx.env().scale;
            let mut tab = s.tab.borrow_mut();
            tab_terminal_view(
                &mut tab,
                1000.0,
                640.0,
                scale,
                &kit,
                |_: &mut Harness, _| {},
            )
        },
    ));

    let mut rt = app.headless_runtime((1000.0, 640.0), Env::new(true, 1.0));
    rt.frame(0.0);

    // Verify 4 panes + SearchBar + Drop-zone preview are mounted cleanly in the first frame.
    assert_eq!(rt.state.tab.borrow().pane_count(), 4);
    assert!(
        rt.state
            .tab
            .borrow()
            .panes
            .get("pane-1")
            .and_then(|p| p.aux.as_ref())
            .is_some_and(|a| a.search_bar.open)
    );

    // 1. Complete the drag-and-drop move (pane-3 -> Right of pane-2) and re-render.
    assert!(rt.state.tab.borrow_mut().complete_pane_drag());
    assert_eq!(rt.state.tab.borrow().active_pane_id, "pane-3");
    rt.frame(1.0 / 60.0);

    // 2. Drag root divider and verify geometry updates cleanly.
    let split_id = {
        let tab = rt.state.tab.borrow();
        let (_, divs) = tab.tree.layout(1000.0, 640.0, SPLIT_DIVIDER_THICKNESS);
        divs[0].split_id
    };
    assert!(rt.state.tab.borrow_mut().resize_divider(split_id, 0.35));
    rt.frame(2.0 / 60.0);

    // 3. Toggle maximize on active pane and verify single maximized pane renders.
    assert!(rt.state.tab.borrow_mut().toggle_maximize());
    assert!(rt.state.tab.borrow().is_maximized);
    rt.frame(3.0 / 60.0);

    // 4. Open lazy context menu with chromeless navigation enabled and verify render.
    {
        let mut tab = rt.state.tab.borrow_mut();
        tab.toggle_maximize();
        if let Some(p) = tab.active_pane_mut() {
            p.open_context_menu(
                120.0,
                90.0,
                AppMenuContext {
                    surface: Default::default(),
                    has_splits: true,
                    is_maximized: false,
                    path_to_copy: Some("https://boxxy.dev".to_string()),
                    has_selection: true,
                    chromeless: true,
                },
            );
        }
    }
    rt.frame(4.0 / 60.0);
    assert!(
        rt.state
            .tab
            .borrow()
            .active_pane()
            .and_then(|p| p.aux.as_ref())
            .is_some_and(|a| a.app_menu.open)
    );

    // 5. Start a new drag to verify drop-zone hit-testing across all 4 quadrants.
    let rect = crate::PaneRect {
        x: 0.0,
        y: 0.0,
        width: 400.0,
        height: 300.0,
    };
    assert_eq!(
        SplitTree::hit_test_drop_zone(rect, 40.0, 150.0),
        Direction::Left
    );
    assert_eq!(
        SplitTree::hit_test_drop_zone(rect, 360.0, 150.0),
        Direction::Right
    );
    assert_eq!(
        SplitTree::hit_test_drop_zone(rect, 200.0, 30.0),
        Direction::Up
    );
    assert_eq!(
        SplitTree::hit_test_drop_zone(rect, 200.0, 270.0),
        Direction::Down
    );

    // Suppress unused warning on PaneDragPayload
    let _ = PaneDragPayload {
        pane_id: "pane-1".to_string(),
        tab_id: "demo-tab".to_string(),
    };
}

#[test]
fn context_menu_renders_linked_strips_clamps_bounds_and_dismisses_on_outside_click() {
    use std::cell::RefCell;
    use std::rc::Rc;

    use crate::{AppMenuAction, AppMenuState, app_menu_view};

    #[derive(Clone)]
    struct MenuHarness {
        menu: Rc<RefCell<AppMenuState>>,
        last_action: Rc<RefCell<Option<AppMenuAction>>>,
    }

    let app = rune::App::new(rune::AppSpec::new(
        "Context Menu Test",
        (540.0, 560.0),
        || {
            let mut initial = AppMenuState::default();
            // Anchor near bottom-right corner to verify viewport clamping.
            initial.show(
                500.0,
                500.0,
                AppMenuContext {
                    surface: Default::default(),
                    has_splits: false,
                    is_maximized: false,
                    path_to_copy: None,
                    has_selection: false,
                    chromeless: false,
                },
            );
            MenuHarness {
                menu: Rc::new(RefCell::new(initial)),
                last_action: Rc::new(RefCell::new(None)),
            }
        },
        |s: &MenuHarness, _cx: &mut rune::Cx<MenuHarness>| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, true);
            let menu = s.menu.borrow();
            let mut root = rune::el().key("menu-test-root").size(540.0, 560.0);
            if let Some(el) = app_menu_view(
                &menu,
                540.0,
                "ctx",
                false,
                &kit,
                |st: &mut MenuHarness, act, _tx: &mut rune::Tx| {
                    *st.last_action.borrow_mut() = Some(act.clone());
                    if act == AppMenuAction::Dismiss {
                        st.menu.borrow_mut().dismiss();
                    }
                },
            ) {
                root = root.child(el);
            }
            root
        },
    ));

    let mut rt = app.headless_runtime((540.0, 560.0), rune::Env::new(true, 1.0));
    rt.frame(0.0);

    // Menu is open and clamped inside the 540x560 viewport.
    assert!(rt.state.menu.borrow().open);

    // It opens whole, in one frame.
    let menu = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("ctx-popover"));
    let menu = menu.expect("menu");
    assert_eq!(menu.opacity, 1.0);
    let [x, y, w, h] = menu.rect;
    assert!(
        x >= 8.0 && y >= 8.0 && x + w <= 532.0 && y + h <= 552.0,
        "{:?}",
        menu.rect
    );

    // A click outside dismisses the context menu.
    rt.pointer_down(20.0, 20.0);
    rt.pointer_up(20.0, 20.0);
    rt.frame(1.0 / 60.0);
    assert_eq!(*rt.state.last_action.borrow(), Some(AppMenuAction::Dismiss));
    assert!(!rt.state.menu.borrow().open);

    // Re-open with selection, URL, splits, and chromeless mode enabled and click Paste.
    rt.state.menu.borrow_mut().show(
        40.0,
        40.0,
        AppMenuContext {
            surface: Default::default(),
            has_splits: true,
            is_maximized: true,
            path_to_copy: Some("https://boxxy.dev".to_string()),
            has_selection: true,
            chromeless: true,
        },
    );
    rt.frame(2.0 / 60.0);
    assert!(rt.state.menu.borrow().open);
    rt.click("ctx-paste");
    rt.frame(3.0 / 60.0);
    assert_eq!(*rt.state.last_action.borrow(), Some(AppMenuAction::Paste));
}

#[test]
fn pane_apply_settings_syncs_font_padding_cursor_and_palette() {
    let mut pane = PaneState::new_blank("p-settings");
    let mut settings = boxxy_settings::Settings::default();
    settings.font_name = "JetBrainsMono Nerd Font".to_string();
    settings.font_size = 14;
    settings.padding = 12;
    settings.theme = "Dracula".to_string();
    settings.cursor_shape = boxxy_settings::CursorShape::IBeam;
    settings.cursor_color_override = true;
    settings.cursor_color = "rgb(255, 128, 64)".to_string();
    settings.hide_scrollbars = false;

    let rev_before = pane.view.palette.revision;
    pane.apply_settings(&settings, true);

    assert_eq!(pane.view.config.font.family, "JetBrainsMono Nerd Font");
    assert_eq!(pane.view.config.font.size_pt, 14.0);
    assert_eq!(pane.view.config.padding, 12.0);
    assert_eq!(
        pane.view.config.default_cursor_shape,
        boxxy_vte::engine::ansi::CursorShape::Beam
    );
    assert!(!pane.hide_scrollbars);
    assert!(pane.view.palette.revision > rev_before);
    assert_eq!(pane.view.palette.cursor, rune::Color::srgb_u8(255, 128, 64));

    // Applying identical settings is a no-op on palette revision.
    let rev_after = pane.view.palette.revision;
    pane.apply_settings(&settings, true);
    assert_eq!(pane.view.palette.revision, rev_after);
}

#[test]
fn right_click_yields_to_tui_in_mouse_mode_and_shift_right_click_opens_app_menu() {
    use std::sync::Arc;

    use arc_swap::ArcSwap;
    use boxxy_vte::terminal::HeadlessTerminal;
    use rune::{Mods, PhysicalInput, PointerButton, Runtime, Tx};

    use crate::{PaneAction, TabAction, tab_terminal_view_with_tx};

    let mut h = HeadlessTerminal::new(40, 8);
    // Enable SGR mouse reporting (`?1000;1006h`) and emit an OSC 8 link on row 0
    h.feed(b"\x1b[?1000;1006h\x1b]8;;https://boxxy.dev\x1b\\boxxy.dev\x1b]8;;\x1b\\");
    let rs = Arc::new(ArcSwap::from_pointee(h.render_state()));
    let pane = PaneState::new_with_render_state("pane-1", rs);
    let tab = Rc::new(RefCell::new(TabTerminalState::new("tab-1", pane)));

    let mut rt = Runtime::new(
        tab,
        |s: &Rc<RefCell<TabTerminalState>>, cx: &mut Cx<Rc<RefCell<TabTerminalState>>>| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, true);
            let scale = cx.env().scale;
            let mut tab = s.borrow_mut();
            tab_terminal_view_with_tx(
                &mut tab,
                420.0,
                220.0,
                scale,
                &kit,
                None,
                |st: &mut Rc<RefCell<TabTerminalState>>, act: TabAction, tx: &mut Tx| {
                    let mut tab = st.borrow_mut();
                    let has_splits = tab.panes.len() > 1;
                    let is_max = tab.is_maximized;
                    match act {
                        TabAction::Pane(PaneAction::Focus(pid)) => {
                            tab.focus_pane(&pid);
                        }
                        TabAction::Pane(PaneAction::PointerDrag { pane_id, input }) => {
                            if let Some(p) = tab.panes.get_mut(&pane_id) {
                                let _ = p
                                    .apply_pointer_drag::<Rc<RefCell<TabTerminalState>>>(input, tx);
                            }
                        }
                        TabAction::Pane(PaneAction::SecondaryPress {
                            pane_id,
                            x,
                            y,
                            window,
                            mods,
                        }) => {
                            if let Some(p) = tab.panes.get_mut(&pane_id) {
                                p.apply_secondary_press(
                                    x, y, window, mods, has_splits, is_max, false,
                                );
                            }
                        }
                        _ => {}
                    }
                },
            )
        },
        (420.0, 220.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // 1. Plain Right-Click in `MOUSE_MODE` must NOT steal right-click to open Boxxy's AppMenu!
    rt.button_down(24.0, 18.0, PointerButton::Secondary);
    rt.button_up(24.0, 18.0, PointerButton::Secondary);
    rt.frame(0.02);
    assert!(
        !rt.state.borrow().panes["pane-1"]
            .aux
            .as_ref()
            .is_some_and(|a| a.app_menu.open),
        "plain right-click in MOUSE_MODE must yield to the TUI app without opening AppMenu"
    );

    // 2. Shift + Right-Click overrides `MOUSE_MODE`, opens Boxxy's AppMenu, and populates `path_to_copy`!
    rt.physical_input(PhysicalInput::Modifiers(Mods::SHIFT));
    rt.button_down(24.0, 18.0, PointerButton::Secondary);
    rt.button_up(24.0, 18.0, PointerButton::Secondary);
    rt.physical_input(PhysicalInput::Modifiers(Mods::NONE));
    rt.frame(0.05);

    let tab_borrow = rt.state.borrow();
    let aux = tab_borrow.panes["pane-1"]
        .aux
        .as_ref()
        .expect("Shift+Right-Click lazily allocated AppMenu");
    assert!(aux.app_menu.open);
    assert_eq!(
        aux.app_menu.context.path_to_copy.as_deref(),
        Some("https://boxxy.dev")
    );
}

#[test]
fn wheel_touchpad_alt_scroll_mouse_mode_scrollbar_scrub_and_zoom_resize() {
    use std::sync::Arc;

    use arc_swap::ArcSwap;
    use boxxy_vte::terminal::HeadlessTerminal;
    use boxxy_vte::view::HeadlessPointerTarget;
    use rune::{GesturePhase, MagnifyEvent, Mods, Runtime, Tx, WheelEvent};

    use crate::{PaneAction, TabAction, tab_terminal_view_with_tx};

    struct WheelHarness {
        term: Rc<RefCell<HeadlessTerminal>>,
        pty_writes: Rc<RefCell<Vec<Vec<u8>>>>,
        tab: Rc<RefCell<TabTerminalState>>,
    }

    let mut h = HeadlessTerminal::new(40, 6);
    for idx in 0..20 {
        h.feed(format!("scroll-row-{idx:02} payload\r\n").as_bytes());
    }
    h.feed(b"bottom-prompt-line");

    let rs = Arc::new(ArcSwap::from_pointee(h.render_state()));
    let mut pane = PaneState::new_with_render_state("pane-1", rs);
    pane.hide_scrollbars = false;
    let tab = Rc::new(RefCell::new(TabTerminalState::new("tab-1", pane)));

    let harness = WheelHarness {
        term: Rc::new(RefCell::new(h)),
        pty_writes: Rc::new(RefCell::new(Vec::new())),
        tab,
    };

    let mut rt = Runtime::new(
        harness,
        |s: &WheelHarness, cx: &mut Cx<WheelHarness>| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, true);
            let scale = cx.env().scale;
            let mut tab = s.tab.borrow_mut();
            tab_terminal_view_with_tx(
                &mut tab,
                420.0,
                200.0,
                scale,
                &kit,
                None,
                |st: &mut WheelHarness, act: TabAction, tx: &mut Tx| {
                    let mut tab = st.tab.borrow_mut();
                    match act {
                        TabAction::Pane(PaneAction::Focus(pid)) => {
                            tab.focus_pane(&pid);
                        }
                        TabAction::Pane(PaneAction::PointerDrag { pane_id, input }) => {
                            if let Some(p) = tab.panes.get_mut(&pane_id) {
                                let rs_arc = p.view.render_state.clone();
                                let mut t = st.term.borrow_mut();
                                let mut writes = st.pty_writes.borrow_mut();
                                let mut target =
                                    HeadlessPointerTarget::new(&mut t, &rs_arc, &mut writes);
                                let _ = p.view.handle_pointer_drag(input, &mut target);
                            }
                        }
                        TabAction::Pane(PaneAction::Wheel { pane_id, event }) => {
                            if let Some(p) = tab.panes.get_mut(&pane_id) {
                                let rs_arc = p.view.render_state.clone();
                                let mut t = st.term.borrow_mut();
                                let mut writes = st.pty_writes.borrow_mut();
                                let mut target =
                                    HeadlessPointerTarget::new(&mut t, &rs_arc, &mut writes);
                                let _ = p.view.handle_wheel_event(&event, &mut target);
                            }
                        }
                        TabAction::Pane(PaneAction::Magnify { pane_id, event }) => {
                            if let Some(p) = tab.panes.get_mut(&pane_id) {
                                p.apply_magnify(&event, tx);
                            }
                        }
                        TabAction::Pane(PaneAction::ScrollbarHover { pane_id, hovered }) => {
                            if let Some(p) = tab.panes.get_mut(&pane_id) {
                                p.apply_scrollbar_hover(hovered, tx);
                            }
                        }
                        TabAction::Pane(PaneAction::ScrollbarDrag {
                            pane_id,
                            phase,
                            dy,
                            pane_height,
                            cancelled,
                        }) => {
                            if let Some(p) = tab.panes.get_mut(&pane_id) {
                                let rs_arc = p.view.render_state.clone();
                                let mut t = st.term.borrow_mut();
                                let mut writes = st.pty_writes.borrow_mut();
                                let mut target =
                                    HeadlessPointerTarget::new(&mut t, &rs_arc, &mut writes);
                                PaneState::scrub_scrollbar_target(
                                    &mut p.scrollbar_dragging,
                                    &mut p.scrollbar_drag_start_offset,
                                    phase,
                                    dy,
                                    pane_height,
                                    cancelled,
                                    &mut target,
                                );
                            }
                        }
                        _ => {}
                    }
                },
            )
        },
        (420.0, 200.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert!(
        rt.find("pane-pane-1-vscroll-thumb").is_none(),
        "terminal overlay scrollbar must stay invisible at rest when display_offset == 0"
    );

    let ch = rt.state.tab.borrow().panes["pane-1"]
        .view
        .metrics
        .char_height;

    // 1. Fractional touchpad accumulation (`ev.precise = true`): two 0.6-line upward swipes -> +1 line
    rt.wheel_event(
        WheelEvent::new(0.0, ch * 0.6)
            .at(80.0, 80.0)
            .precise(true)
            .phase(GesturePhase::Moved),
    );
    rt.frame(0.016);
    assert_eq!(
        rt.state.tab.borrow().panes["pane-1"]
            .view
            .render_state
            .load()
            .display_offset,
        0
    );
    rt.wheel_event(
        WheelEvent::new(0.0, ch * 0.6)
            .at(80.0, 80.0)
            .precise(true)
            .phase(GesturePhase::Moved),
    );
    rt.frame(0.016);
    assert_eq!(
        rt.state.tab.borrow().panes["pane-1"]
            .view
            .render_state
            .load()
            .display_offset,
        1
    );

    // 2. Direction-reversal instant response: 1.0-line downward swipe immediately scrolls back to 0!
    rt.wheel_event(
        WheelEvent::new(0.0, -ch * 1.0)
            .at(80.0, 80.0)
            .precise(true)
            .phase(GesturePhase::Ended),
    );
    rt.frame(0.016);
    assert_eq!(
        rt.state.tab.borrow().panes["pane-1"]
            .view
            .render_state
            .load()
            .display_offset,
        0
    );

    // 3. Scroll-while-selecting: advance past trackpad RUN_IDLE (0.6s > 0.5s), hold primary mouse
    // button down, and scroll up 1 discrete wheel notch (+3 lines).
    rt.frame(0.6);
    rt.pointer_down(40.0, 80.0);
    rt.wheel_event(
        WheelEvent::new(0.0, 40.0)
            .at(40.0, 80.0)
            .ticks(Some(1.0))
            .notch(true),
    );
    rt.pointer_up(40.0, 80.0);
    rt.frame(0.016);
    {
        let tab = rt.state.tab.borrow();
        let snap = tab.panes["pane-1"].view.render_state.load();
        assert_eq!(snap.display_offset, 3);
        assert!(
            snap.selection_range.is_some(),
            "wheel scroll during held drag must extend selection across scrolled lines"
        );
    }

    // 4. Interactive overlay scrollbar thumb hover & drag scrubbing across `0..=history_size`
    let dark_kit = build_boxxy_kit("boxxy-dark", false, None, true);
    let dark_tok = boxxy_themes::boxxy_tokens(&dark_kit).into_owned();
    {
        let els = rt.elements();
        let thumb_rest = els
            .iter()
            .find(|e| e.key.as_deref() == Some("pane-pane-1-vscroll-thumb"))
            .expect("6 pt scrollback thumb mounted while display_offset > 0");
        assert_eq!(thumb_rest.rect[2], 6.0);
        assert_eq!(thumb_rest.fill, dark_tok.scrollbar_thumb_rest);
    }
    let (sx, sy) = rt
        .find("pane-pane-1-vscroll-thumb")
        .expect("visible overlay scrollbar thumb");
    rt.pointer_move(sx, sy);
    rt.frame(0.016);
    assert!(rt.state.tab.borrow().panes["pane-1"].scrollbar_hovered);
    {
        let els = rt.elements();
        let thumb_hov = els
            .iter()
            .find(|e| e.key.as_deref() == Some("pane-pane-1-vscroll-thumb"))
            .expect("hovered thumb");
        let track_hov = els
            .iter()
            .find(|e| e.key.as_deref() == Some("pane-pane-1-vscroll-track"))
            .expect("hovered trough");
        assert_eq!(
            thumb_hov.rect[2], 12.0,
            "hovered terminal scrollbar thumb must widen to 12 pt"
        );
        assert_eq!(
            thumb_hov.fill, dark_tok.accent,
            "hovered terminal scrollbar thumb must use tok.accent"
        );
        assert_eq!(
            track_hov.fill,
            dark_tok.window_bg.alpha(0.78),
            "hovered trough must use window_bg @ 78%"
        );
    }
    // Drag thumb upward toward top of history
    rt.pointer_down(sx, sy);
    rt.pointer_move(sx, sy - 90.0);
    rt.pointer_up(sx, sy - 90.0);
    rt.frame(0.016);
    assert!(
        rt.state.tab.borrow().panes["pane-1"]
            .view
            .render_state
            .load()
            .display_offset
            > 8,
        "dragging scrollbar thumb upward must scrub into scrollback history"
    );

    // 5. `Ctrl + Wheel` and `MagnifyEvent` zoom adjust `font.zoom` and shrink fitted grid dimensions!
    let (cols_before, rows_before) = {
        let tab = rt.state.tab.borrow();
        let p = &tab.panes["pane-1"];
        p.view
            .metrics
            .grid_dimensions(420.0, 200.0, p.view.config.padding)
    };
    rt.wheel_event(
        WheelEvent::new(0.0, 40.0)
            .at(80.0, 80.0)
            .ticks(Some(2.0))
            .mods(Mods::CTRL),
    );
    rt.magnify_event(MagnifyEvent::new(0.25).at(80.0, 80.0));
    rt.frame(0.016);
    {
        let tab = rt.state.tab.borrow();
        let p = &tab.panes["pane-1"];
        assert!(p.view.config.font.zoom > 1.4);
        let (cols_after, rows_after) =
            p.view
                .metrics
                .grid_dimensions(420.0, 200.0, p.view.config.padding);
        assert!(cols_after < cols_before && rows_after < rows_before);
    }

    // 6. `ALTERNATE_SCROLL` (`?1049h` + `?1007h`) emits cursor Up/Down keys without `MOUSE_MODE`
    {
        let mut t = rt.state.term.borrow_mut();
        t.feed(b"\x1b[?1049;1007h");
        let snap = t.render_state();
        rt.state.tab.borrow().panes["pane-1"]
            .view
            .render_state
            .store(Arc::new(snap));
        rt.state.pty_writes.borrow_mut().clear();
    }
    rt.frame(0.6);
    rt.wheel_event(
        WheelEvent::new(0.0, 40.0)
            .at(80.0, 80.0)
            .ticks(Some(1.0))
            .notch(true),
    );
    rt.frame(0.016);
    assert_eq!(
        rt.state.pty_writes.borrow().last().map(Vec::as_slice),
        Some(b"\x1b[A\x1b[A\x1b[A".as_slice())
    );

    // 7. `MOUSE_MODE` (`?1000;1006h`) encodes SGR wheel-up (`64`) / wheel-down (`65`) reports!
    {
        let mut t = rt.state.term.borrow_mut();
        t.feed(b"\x1b[?1000;1006h");
        let snap = t.render_state();
        rt.state.tab.borrow().panes["pane-1"]
            .view
            .render_state
            .store(Arc::new(snap));
        rt.state.pty_writes.borrow_mut().clear();
    }
    rt.frame(0.6);
    rt.wheel_event(
        WheelEvent::new(0.0, -40.0)
            .at(20.0, 20.0)
            .ticks(Some(-1.0))
            .notch(true),
    );
    rt.frame(0.016);
    let last_mouse = String::from_utf8(
        rt.state
            .pty_writes
            .borrow()
            .last()
            .expect("SGR wheel report")
            .clone(),
    )
    .unwrap();
    assert!(
        last_mouse.starts_with("\x1b[<65;"),
        "expected SGR wheel-down 65 report, got {last_mouse:?}"
    );
}

#[test]
fn normalize_file_uri_and_resolve_local_path_handle_line_col_and_ancestor_cwd() {
    use crate::{normalize_file_uri, resolve_local_path};

    assert_eq!(
        normalize_file_uri("file://workstation/tmp/archive.png"),
        "file:///tmp/archive.png"
    );
    assert_eq!(
        normalize_file_uri("file:///tmp/archive.png"),
        "file:///tmp/archive.png"
    );
    assert_eq!(
        normalize_file_uri("https://boxxy.dev/docs"),
        "https://boxxy.dev/docs"
    );

    let tmp = std::env::temp_dir().join(format!("boxxy-vte07-{}", uuid::Uuid::new_v4()));
    let src_dir = tmp.join("src");
    let nested_cwd = src_dir.join("sub").join("deep");
    std::fs::create_dir_all(&nested_cwd).expect("create temp dirs");
    let lib_rs = src_dir.join("lib.rs");
    std::fs::write(&lib_rs, "pub fn answer() -> u32 { 42 }\n").expect("write lib.rs");
    let expected = lib_rs.canonicalize().unwrap_or_else(|_| lib_rs.clone());

    // 1. Resolve `src/lib.rs:42:10` relative to workspace root
    assert_eq!(
        resolve_local_path("src/lib.rs:42:10", Some(&tmp.to_string_lossy())),
        Some(expected.clone())
    );

    // 2. Resolve `src/lib.rs:42` even after shell `cd`ed into `src/sub/deep` (ancestor walk!)
    assert_eq!(
        resolve_local_path("src/lib.rs:42", Some(&nested_cwd.to_string_lossy())),
        Some(expected)
    );

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn dnd_files_and_uri_list_bracketed_paste_ctrl_click_path_and_osc8_media_preview() {
    use std::path::PathBuf;
    use std::sync::Arc;

    use arc_swap::ArcSwap;
    use boxxy_settings::ImagePreviewTrigger;
    use boxxy_vte::terminal::HeadlessTerminal;
    use boxxy_vte::view::HeadlessPointerTarget;
    use rune::{Mods, PhysicalInput, Runtime, Tx};

    use crate::{PaneAction, TabAction, tab_terminal_view_with_tx};

    let tmp = std::env::temp_dir().join(format!("boxxy-vte07-ui-{}", uuid::Uuid::new_v4()));
    let src_dir = tmp.join("src");
    std::fs::create_dir_all(&src_dir).expect("create temp src");
    let lib_rs = src_dir.join("lib.rs");
    std::fs::write(&lib_rs, "pub struct Demo;\n").expect("write lib.rs");
    let expected_lib = lib_rs.canonicalize().unwrap_or(lib_rs);

    struct Vte07Harness {
        term: Rc<RefCell<HeadlessTerminal>>,
        pty_writes: Rc<RefCell<Vec<Vec<u8>>>>,
        tab: Rc<RefCell<TabTerminalState>>,
    }

    let mut h = HeadlessTerminal::new(60, 8);
    // Enable bracketed paste (`?2004h`), emit `src/lib.rs:42:10` on row 0, and an OSC 8 image link on row 1
    h.feed(
        b"\x1b[?2004hsrc/lib.rs:42:10\r\n\x1b]8;;file://workstation/tmp/diagram.png\x1b\\diagram.png\x1b]8;;\x1b\\",
    );
    let rs = Arc::new(ArcSwap::from_pointee(h.render_state()));
    let mut pane = PaneState::new_with_render_state("pane-1", rs);
    pane.working_dir = Some(tmp.to_string_lossy().into_owned());
    pane.image_preview_trigger = ImagePreviewTrigger::Click;

    let harness = Vte07Harness {
        term: Rc::new(RefCell::new(h)),
        pty_writes: Rc::new(RefCell::new(Vec::new())),
        tab: Rc::new(RefCell::new(TabTerminalState::new("tab-1", pane))),
    };

    let mut rt = Runtime::new(
        harness,
        |s: &Vte07Harness, cx: &mut Cx<Vte07Harness>| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, true);
            let scale = cx.env().scale;
            let mut tab = s.tab.borrow_mut();
            tab_terminal_view_with_tx(
                &mut tab,
                480.0,
                220.0,
                scale,
                &kit,
                None,
                |st: &mut Vte07Harness, act: TabAction, tx: &mut Tx| {
                    let mut tab = st.tab.borrow_mut();
                    match act {
                        TabAction::Pane(PaneAction::Focus(pid)) => {
                            tab.focus_pane(&pid);
                        }
                        TabAction::Pane(PaneAction::PointerDrag { pane_id, input }) => {
                            if let Some(p) = tab.panes.get_mut(&pane_id) {
                                let _ = p.apply_pointer_drag::<Vte07Harness>(input, tx);
                            }
                        }
                        TabAction::Pane(PaneAction::PointerHover {
                            pane_id,
                            x,
                            y,
                            mods,
                        }) => {
                            if let Some(p) = tab.panes.get_mut(&pane_id) {
                                p.apply_pointer_hover(x, y, mods, tx);
                            }
                        }
                        TabAction::Pane(PaneAction::PointerLeave(pane_id)) => {
                            if let Some(p) = tab.panes.get_mut(&pane_id) {
                                p.apply_pointer_leave(tx);
                            }
                        }
                        TabAction::Pane(PaneAction::DropFiles { pane_id, paths }) => {
                            if let Some(p) = tab.panes.get_mut(&pane_id) {
                                let rs_arc = p.view.render_state.clone();
                                let mut t = st.term.borrow_mut();
                                let mut writes = st.pty_writes.borrow_mut();
                                let mut target =
                                    HeadlessPointerTarget::new(&mut t, &rs_arc, &mut writes);
                                let _ = p.apply_drop_files_on_target(&paths, &mut target);
                            }
                        }
                        TabAction::Pane(PaneAction::DropText { pane_id, text }) => {
                            if let Some(p) = tab.panes.get_mut(&pane_id) {
                                let rs_arc = p.view.render_state.clone();
                                let mut t = st.term.borrow_mut();
                                let mut writes = st.pty_writes.borrow_mut();
                                let mut target =
                                    HeadlessPointerTarget::new(&mut t, &rs_arc, &mut writes);
                                let _ = p.apply_drop_text_on_target(&text, &mut target);
                            }
                        }
                        _ => {}
                    }
                },
            )
        },
        (480.0, 220.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // 1. OS `drop_files` quotes leading `-flag.txt` & spaces and wraps in `\x1b[200~...\x1b[201~`!
    rt.drop_files(
        vec![
            PathBuf::from("/tmp/clean.rs"),
            PathBuf::from("-flag.txt"),
            PathBuf::from("/tmp/my doc.md"),
        ],
        Some((60.0, 60.0)),
    );
    rt.frame(0.016);
    assert_eq!(
        rt.state.pty_writes.borrow().last().map(Vec::as_slice),
        Some(b"\x1b[200~/tmp/clean.rs '-flag.txt' '/tmp/my doc.md'\x1b[201~".as_slice())
    );

    // 2. OS `drop_text` with `text/uri-list` (`#` comment + percent-encoded `file://`) converts to local paths!
    rt.drop_text(
        "# portal drop\r\nfile:///tmp/a.png\r\nfile://host/tmp/My%20File.txt\r\n",
        Some((60.0, 60.0)),
    );
    rt.frame(0.032);
    assert_eq!(
        rt.state.pty_writes.borrow().last().map(Vec::as_slice),
        Some(b"\x1b[200~/tmp/a.png '/tmp/My File.txt'\x1b[201~".as_slice())
    );

    let (pad, cw, ch) = {
        let tab = rt.state.tab.borrow();
        let p = &tab.panes["pane-1"];
        (
            p.view.config.padding,
            p.view.metrics.char_width,
            p.view.metrics.char_height,
        )
    };

    // 3. `Ctrl + Click` on `src/lib.rs:42:10` (row 0, col 3) resolves & opens `src/lib.rs`!
    let row0_x = pad + cw * 3.5;
    let row0_y = pad + ch * 0.5;
    rt.physical_input(PhysicalInput::Modifiers(Mods::CTRL));
    rt.pointer_down(row0_x, row0_y);
    rt.pointer_up(row0_x, row0_y);
    rt.physical_input(PhysicalInput::Modifiers(Mods::NONE));
    rt.frame(0.048);
    let path_reqs = rt.take_path_requests();
    assert_eq!(path_reqs.len(), 1);
    assert_eq!(path_reqs[0].path, expected_lib);

    // 4. `Shift + Click` (`ImagePreviewTrigger::Click`) on OSC 8 `diagram.png` (row 1, col 2) shows & pins preview!
    let row1_x = pad + cw * 2.5;
    let row1_y = pad + ch * 1.5;
    rt.physical_input(PhysicalInput::Modifiers(Mods::SHIFT));
    rt.pointer_down(row1_x, row1_y);
    rt.pointer_up(row1_x, row1_y);
    rt.physical_input(PhysicalInput::Modifiers(Mods::NONE));
    rt.frame(0.064);
    assert!(
        rt.find("pane-pane-1-preview-card").is_some(),
        "Shift+Click on OSC 8 media link must show media_preview_card"
    );
    assert!(
        rt.state.tab.borrow().panes["pane-1"]
            .aux
            .as_ref()
            .unwrap()
            .media_preview
            .is_pinned
    );

    // Ordinary click outside unpins and dismisses the preview card.
    rt.pointer_down(pad + cw * 25.0, pad + ch * 4.0);
    rt.pointer_up(pad + cw * 25.0, pad + ch * 4.0);
    rt.frame(0.080);
    assert!(rt.find("pane-pane-1-preview-card").is_none());

    // 5. Switch to `ImagePreviewTrigger::Hover`: hovering over row 1 shows unpinned preview,
    // moving off hides it automatically!
    rt.state
        .tab
        .borrow_mut()
        .panes
        .get_mut("pane-1")
        .unwrap()
        .image_preview_trigger = ImagePreviewTrigger::Hover;
    rt.pointer_move(row1_x, row1_y);
    rt.frame(0.096);
    assert!(rt.find("pane-pane-1-preview-card").is_some());
    rt.pointer_move(pad + cw * 25.0, pad + ch * 4.0);
    rt.frame(0.112);
    assert!(rt.find("pane-pane-1-preview-card").is_none());

    let _ = std::fs::remove_dir_all(&tmp);
}

#[test]
fn wrapped_multiline_regex_search_cache_active_match_and_live_shader_telemetry_settle() {
    use std::sync::Arc;

    use arc_swap::ArcSwap;
    use boxxy_vte::engine::index::{Column, Line, Point};
    use boxxy_vte::terminal::HeadlessTerminal;
    use boxxy_vte::view::{HeadlessPointerTarget, is_active_search_match};

    // 16-column grid so `"prefix needle_wrapped_token suffix"` soft-wraps across rows (`WRAPLINE`)!
    let mut h = HeadlessTerminal::new(16, 6);
    h.feed(b"needle_top_01\r\n");
    for idx in 0..8 {
        h.feed(format!("filler_{idx:02}\r\n").as_bytes());
    }
    // Emit OSC 4 color override on index 2 (`#112233`) + soft-wrapped line at bottom!
    h.feed(b"\x1b]4;2;rgb:11/22/33\x07xx needle_wrapped_02 yy");

    let rs = Arc::new(ArcSwap::from_pointee(h.render_state()));
    let mut pane = PaneState::new_with_render_state("pane-1", rs.clone());

    // Configure Stage 1 `bundled:cursor_blaze` (`OnEvent`) + `show_vte_grid`
    let mut settings = boxxy_settings::Settings::default();
    settings.enable_shaders = true;
    settings.cursor_shader = Some("bundled:cursor_blaze".to_string());
    settings.show_vte_grid = true;
    pane.apply_settings(&settings, true);
    assert!(pane.view.config.show_vte_grid);

    // 1. Wrapped multiline regex search via `SearchViewportCache` + `FindPrevious` scrollback jump!
    pane.open_search_bar();
    pane.apply_search_action(SearchBarAction::ToggleRegex);
    let mut pty_writes = Vec::new();
    {
        let mut target = HeadlessPointerTarget::new(&mut h, &rs, &mut pty_writes);
        pane.apply_search_action_on_target(
            SearchBarAction::QueryChanged("needle_[a-z]+_[0-9]{2}".to_string()),
            &mut target,
        );
    }

    let snap_bottom = rs.load();
    let matches_bottom = pane
        .view
        .search_cache
        .resolve(
            &snap_bottom,
            pane.view.active_search_regex.as_deref().unwrap(),
            pane.view.search_query.as_deref(),
            pane.view.search_case_insensitive,
            pane.view.search_force_alt_screen,
        )
        .to_vec();
    assert_eq!(
        matches_bottom.len(),
        1,
        "soft-wrapped `needle_wrapped_02` across WRAPLINE rows must resolve as 1 match"
    );
    assert!(
        matches_bottom[0].end.line > matches_bottom[0].start.line,
        "wrapped match must span multiple grid rows"
    );
    assert!(
        !is_active_search_match(&snap_bottom, &matches_bottom[0]),
        "passive before FindPrevious selects it"
    );

    // First `FindPrevious` selects `needle_wrapped_02` (making it the active Solar Amber match!),
    // second `FindPrevious` jumps up into offscreen scrollback history (`needle_top_01`)!
    {
        let mut target = HeadlessPointerTarget::new(&mut h, &rs, &mut pty_writes);
        pane.apply_search_action_on_target(SearchBarAction::FindPrevious, &mut target);
    }
    let snap_selected = rs.load();
    assert!(is_active_search_match(&snap_selected, &matches_bottom[0]));

    {
        let mut target = HeadlessPointerTarget::new(&mut h, &rs, &mut pty_writes);
        pane.apply_search_action_on_target(SearchBarAction::FindPrevious, &mut target);
    }
    let snap_scrolled = rs.load();
    assert!(
        snap_scrolled.display_offset > 0,
        "FindPrevious must scroll up into history to reveal `needle_top_01`"
    );
    assert_eq!(
        snap_scrolled.selection_text().as_deref(),
        Some("needle_top_01")
    );

    // 2. Live `PaneShaderSlot` cursor-jump `OnEvent` wake -> settle to 0 Hz + `OSC 4` 256-color palette!
    pane.update_shader_cursor_telemetry(480.0, 240.0, 1.5);
    let (_, _, cur_mark_opt) = pane.active_shader_marks();
    let cur_mark = cur_mark_opt.expect("active cursor_blaze mark");

    // Simulate a live cursor jump on `h`
    h.feed(b"\x1b[1;12H");
    let mut snap_moved = boxxy_vte::engine::term::RenderState::default();
    snap_moved.update_from(&mut h.term, snap_scrolled.generation + 1);
    assert_eq!(snap_moved.cursor_point, Point::new(Line(0), Column(11)));
    rs.store(Arc::new(snap_moved));

    pane.update_shader_cursor_telemetry(480.0, 240.0, 1.5);
    let t_wake = pane.shaders.elapsed_secs();
    let slot_active = pane
        .build_shader_slot(cur_mark, t_wake + 0.05)
        .expect("cursor shader slot");
    assert!(
        slot_active.should_animate(),
        "OnEvent cursor shader must wake immediately after cursor jump"
    );
    assert_ne!(
        slot_active.globals.i_current_cursor, slot_active.globals.i_previous_cursor,
        "previous_cursor_rect and current_cursor_rect must reflect the cursor jump"
    );
    // Verify OSC 4 override on ANSI index 2 (`#112233`) propagated into `GlobalsUbo::i_palette[2]`!
    let p2 = slot_active.globals.i_palette[2];
    assert!(
        (p2[0] - (0x11 as f32 / 255.0)).abs() < 0.02
            && (p2[1] - (0x22 as f32 / 255.0)).abs() < 0.02
            && (p2[2] - (0x33 as f32 / 255.0)).abs() < 0.02,
        "expected OSC 4 index 2 override in i_palette[2], got {p2:?}"
    );

    // Once `now_secs` advances past `settle_seconds`, `should_animate()` drops cleanly to 0 Hz!
    let slot_settled = pane
        .build_shader_slot(cur_mark, t_wake + 5.0)
        .expect("settled cursor shader slot");
    assert!(
        !slot_settled.should_animate(),
        "OnEvent shader must settle back to 0 Hz after settle_seconds"
    );

    // Unfocused or hidden pane immediately gates `should_animate()` to 0 Hz even mid-event!
    pane.set_effective_focus(false);
    let slot_unfocused = pane
        .build_shader_slot(cur_mark, t_wake + 0.05)
        .expect("unfocused slot");
    assert!(!slot_unfocused.should_animate());
}

#[test]
fn layout_tags_are_unique_per_tab_and_name_the_split() {
    let mut tab = TabTerminalState::new("tab-1", PaneState::new_blank("p1"));
    let root = tab.layout_tag("p1");
    assert!(tab.split_active(Direction::Down, PaneState::new_blank("p2")));
    let split = tab.layout_tag("p2");
    assert_eq!(crate::parse_layout_tag(&root).1, 0);
    assert_eq!(
        crate::parse_layout_tag(&split).0,
        crate::parse_layout_tag(&root).0
    );
    assert_eq!(crate::parse_layout_tag(&split).1, 1);
    assert_eq!(crate::parse_layout_tag(&split).2, Direction::Down);

    let other = TabTerminalState::new("tab-1", PaneState::new_blank("p1"));
    assert_ne!(other.layout_tag("p1"), root);
}

#[test]
fn a_closed_pane_keeps_its_title_and_screen() {
    let mut pane =
        PaneState::new_with_render_state("p1", boxxy_vte::view::demo_terminal_fixture(40, 6));
    pane.title = Some("build".to_string());
    pane.pid = Some(7);
    let closed = pane.close();
    assert_eq!((closed.pid, pane.pid), (Some(7), None));
    assert!(closed.snapshot.starts_with(b"\x1b]0;build\x07"));
    assert!(closed.snapshot.len() > 20);
}

#[test]
fn a_pane_runs_the_command_the_custom_command_or_the_shell() {
    use crate::pane::spawn::pane_argv;
    use boxxy_settings::Settings;
    let argv = |command: Option<&[&str]>, settings: &Settings| {
        let command = command.map(|c| c.iter().map(|s| (*s).to_string()).collect());
        pane_argv(command, settings, "/bin/zsh".to_string())
    };
    let mut settings = Settings {
        login_shell: false,
        custom_command: "fish -C 'echo hi there'".to_string(),
        ..Settings::default()
    };
    assert_eq!(argv(None, &settings), ["/bin/zsh"]);
    settings.login_shell = true;
    assert_eq!(argv(None, &settings), ["/bin/zsh", "-l"]);

    settings.use_custom_command = true;
    assert_eq!(argv(None, &settings), ["fish", "-C", "echo hi there"]);
    settings.custom_command = "echo 'open".to_string();
    assert_eq!(argv(None, &settings), ["/bin/sh", "-c", "echo 'open"]);
    settings.custom_command = "  ".to_string();
    assert_eq!(argv(None, &settings), ["/bin/zsh", "-l"]);

    settings.custom_command = "fish".to_string();
    assert_eq!(
        argv(Some(&["htop", "-d", "5"]), &settings),
        ["htop", "-d", "5"]
    );
    assert_eq!(
        argv(Some(&["make && echo done"]), &settings),
        ["/bin/zsh", "-c", "make && echo done"]
    );
}

#[test]
fn the_path_pattern_of_the_settings_finds_links() {
    use boxxy_settings::Settings;
    let mut pane = PaneState::new_blank("p");
    let is_link = |pane: &PaneState, text: &str| {
        let rules = &pane.view.pointer.match_rules;
        rules.iter().any(|rule| rule.regex.is_match(text))
    };
    let mut settings = Settings::default();
    pane.apply_settings(&settings, true);
    assert!(is_link(&pane, "/etc/hosts"));
    assert!(!is_link(&pane, "BUG-42"));

    settings.custom_regex = r"BUG-\d+".to_string();
    pane.apply_settings(&settings, true);
    assert!(is_link(&pane, "BUG-42"));
    assert!(is_link(&pane, "https://example.com"));
    assert!(!is_link(&pane, "/etc/hosts"));

    settings.custom_regex = Settings::default().custom_regex;
    pane.apply_settings(&settings, true);
    assert!(is_link(&pane, "/etc/hosts"));
}

#[test]
fn a_failed_command_stays_known_after_the_next_prompt() {
    let mut pane = PaneState::new_blank("failed-command");
    let mut send = |event| {
        let _ = pane.handle_vte_event(event, None);
        pane.shaders.osc133_command
    };
    send(VteEvent::Osc133C);
    let failed = send(VteEvent::Osc133D(Some(2)));
    assert_eq!((failed.0, failed.1), (3, 2));
    assert_eq!(send(VteEvent::Osc133A), failed);
    // Enter at an empty prompt reports the old result again, which is no new failure.
    assert_eq!(send(VteEvent::Osc133D(Some(2))), failed);
    assert_eq!(send(VteEvent::Osc133C).0, 1);
    assert_eq!(send(VteEvent::Osc133D(Some(0))).0, 2);
}

#[test]
fn shells_are_told_which_terminal_they_run_in() {
    use crate::pane::spawn::pane_env;
    let last = |env: &[(String, String)], name: &str| {
        let found = env.iter().rev().find(|(key, _)| key == name);
        found.map(|(_, value)| value.clone())
    };
    for is_flatpak in [false, true] {
        let env = pane_env(is_flatpak);
        assert_eq!(last(&env, "TERM").as_deref(), Some("xterm-256color"));
        assert_eq!(last(&env, "COLORTERM").as_deref(), Some("truecolor"));
        assert_eq!(last(&env, "TERM_PROGRAM").as_deref(), Some("Boxxy"));
        assert_eq!(last(&env, "PATH").is_some(), !is_flatpak);
    }
}
