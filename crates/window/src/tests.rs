use std::cell::RefCell;
use std::rc::Rc;

use boxxy_agent::ipc::pty::DetachedSessionInfo;
use boxxy_settings::PaneMoveHandleMode;
use boxxy_terminal::{CloseFate, Direction, PaneState};
use boxxy_themes::{ThemeStyle, boxxy_tokens, build_boxxy_kit, build_boxxy_kit_styled};
use rune::{App, AppSpec, Cx, Env, Runtime};

use crate::*;

#[test]
fn application_detector_classifies_all_categories_and_ignores_shells() {
    assert_eq!(
        classify_executable("nvim", true),
        ApplicationCategory::Editor
    );
    assert_eq!(
        classify_executable("btop", true),
        ApplicationCategory::Monitor
    );
    assert_eq!(
        classify_executable("opencode", true),
        ApplicationCategory::AiAgent
    );
    assert_eq!(
        classify_executable("lazygit", true),
        ApplicationCategory::Git
    );
    assert_eq!(
        classify_executable("yazi", true),
        ApplicationCategory::FileManager
    );
    assert_eq!(
        classify_executable("less", false),
        ApplicationCategory::Pager
    );
    assert_eq!(
        classify_executable("tmux", true),
        ApplicationCategory::Multiplexer
    );
    assert_eq!(
        classify_executable("ssh", false),
        ApplicationCategory::Remote
    );
    assert_eq!(
        classify_executable("my-tui", true),
        ApplicationCategory::GenericTui
    );
    assert_eq!(
        classify_executable("cargo", false),
        ApplicationCategory::RunningCommand
    );

    let shell_state = detect_application_state(Some("-fish"), None, false);
    assert_eq!(shell_state.application_category, ApplicationCategory::Idle);
    assert!(shell_state.foreground_process.is_none());
}

#[test]
fn smart_tab_naming_disambiguates_collisions_and_preserves_full_path_tooltip() {
    let tabs = vec![
        TabTitleInput {
            cwd: Some("/users/demo/projects/boxxy-rune/src".to_string()),
            ..TabTitleInput::default()
        },
        TabTitleInput {
            cwd: Some("/users/demo/projects/boxxy-agent/src".to_string()),
            ..TabTitleInput::default()
        },
        TabTitleInput {
            cwd: Some("/users/demo/projects/boxxy-rune".to_string()),
            foreground_process: Some("nvim".to_string()),
            alternate_screen_active: true,
            ..TabTitleInput::default()
        },
        TabTitleInput {
            raw_title: Some("ops@prod-01: /var/log/nginx".to_string()),
            foreground_process: Some("ssh".to_string()),
            ..TabTitleInput::default()
        },
        TabTitleInput {
            custom_title: Some("Pinned Deploy".to_string()),
            cwd: Some("/users/demo/projects/boxxy-rune/src".to_string()),
            ..TabTitleInput::default()
        },
    ];

    let resolved = resolve_tab_titles(&tabs, true, Some("/users/demo"), Some("workstation"));
    assert_eq!(resolved[0].title, "src · boxxy-rune");
    assert_eq!(resolved[0].tooltip, "/users/demo/projects/boxxy-rune/src");
    assert_eq!(resolved[1].title, "src · boxxy-agent");
    assert_eq!(resolved[2].title, "nvim");
    assert_eq!(
        resolved[2].app_state.application_category,
        ApplicationCategory::Editor
    );
    assert_eq!(resolved[3].title, "prod-01 · nginx");
    assert_eq!(
        resolved[3].app_state.application_category,
        ApplicationCategory::Remote
    );
    assert_eq!(resolved[4].title, "Pinned Deploy");
}

#[test]
fn tabs_share_the_strip_and_a_dragged_one_swaps_at_the_middle_of_its_neighbor() {
    assert!((TabBarState::compute_tab_width(900.0, 2, 4.0) - TAB_MAX_WIDTH).abs() < 0.01);
    assert!((TabBarState::compute_tab_width(500.0, 12, 4.0) - TAB_MIN_WIDTH).abs() < 0.01);

    let slot = |left| TabBarState::slot_at(left, 160.0, 3, 4.0);
    assert_eq!(slot(-40.0), 0);
    assert_eq!(slot(81.0), 0);
    assert_eq!(slot(83.0), 1);
    assert_eq!(slot(900.0), 2);
}

fn tab_scope(tab_id: &str) -> CloseScope {
    CloseScope::Tab {
        tab_id: tab_id.to_string(),
    }
}

#[test]
fn closing_asks_only_when_work_would_be_lost() {
    let busy = demo_close_work();
    let idle = CloseWork {
        daemon_alive: true,
        items: Vec::new(),
    };
    let offline = CloseWork {
        daemon_alive: false,
        ..busy.clone()
    };
    assert_eq!(decide_close(&offline, true), Some(CloseFate::Terminate));
    assert_eq!(decide_close(&idle, true), Some(CloseFate::Terminate));
    assert_eq!(decide_close(&busy, true), Some(CloseFate::Background));
    assert_eq!(decide_close(&busy, false), None);
}

#[test]
fn a_close_request_waits_for_the_host_and_blocks_others() {
    let mut win = demo_window_state();
    win.pty_persistence = false;
    win.request_close(tab_scope("tab-3"));
    assert_eq!(win.tabs.len(), 4, "nothing closes before the check");
    win.request_close(CloseScope::Window);
    let scope = win.take_close_request().expect("request");
    assert_eq!(scope, tab_scope("tab-3"));
    assert!(win.take_close_request().is_none());

    assert_eq!(win.close_checked(scope, demo_close_work()), None);
    assert_eq!(win.close_dialog.as_ref().expect("dialog").items.len(), 2);
    assert_eq!(win.resolve_close_dialog(CloseDecision::Cancel), None);
    assert!(!win.close_guard.is_active());
    assert_eq!(win.tabs.len(), 4);
}

#[test]
fn closing_keeps_the_active_tab_and_returns_every_pane() {
    let mut win = demo_window_state();
    win.select_tab(2);
    let split_panes = win.tabs[0].terminal.panes.len();
    assert!(split_panes > 1);
    assert_eq!(win.close(&tab_scope("tab-1")).len(), split_panes);
    assert_eq!(win.active_tab().expect("tab").meta.id, "tab-3");

    let others = CloseScope::OtherTabs {
        keep_id: "tab-2".to_string(),
    };
    assert_eq!(win.close(&others).len(), 2);
    assert_eq!(win.active_tab().expect("tab").meta.id, "tab-2");

    // The last tab takes the window with it.
    win.request_close(tab_scope("tab-2"));
    assert_eq!(win.take_close_request(), Some(CloseScope::Window));
}

#[test]
fn background_shell_rows_say_what_waits_there() {
    let mut shell = background_shell(7);
    shell.foreground_process = "Kuro (AI Agent)".to_string();
    shell.character_name = "Kuro".to_string();
    shell.idle_secs = 60;
    let (title, subtitle) = background_shell_text(&shell);
    assert_eq!(title, "Kuro (AI Agent)");
    assert_eq!(subtitle, "/tmp/work • 1m idle");

    shell.foreground_process = "python".to_string();
    shell.waiting_for_input = true;
    shell.pending_task_count = 2;
    shell.idle_secs = 7200;
    let (title, subtitle) = background_shell_text(&shell);
    assert_eq!(title, "python — Waiting for input");
    assert_eq!(subtitle, "/tmp/work • 2h idle • Kuro • 2 reminders");
}

fn background_shell(pid: u32) -> DetachedSessionInfo {
    DetachedSessionInfo {
        pid,
        pane_id: format!("d-{pid}"),
        idle_secs: 42,
        cwd: "/tmp/work".to_string(),
        foreground_process: "pytest".to_string(),
        waiting_for_input: false,
        character_id: String::new(),
        character_name: String::new(),
        character_slug: String::new(),
        session_id: String::new(),
        pending_task_count: 0,
    }
}

#[test]
fn background_shells_dialog_closes_with_its_last_row() {
    let mut dialog = BackgroundShellsDialogState::default();
    dialog.set_sessions(vec![background_shell(1), background_shell(2)]);
    dialog.open = true;
    dialog.apply(&BackgroundShellsAction::Terminate(1));
    assert!(dialog.open);
    dialog.apply(&BackgroundShellsAction::Terminate(2));
    assert!(!dialog.open);
}

#[test]
fn secondary_shared_window_tear_off() {
    let mut win_a = demo_window_state();
    let initial_count = win_a.tabs.len();

    // Tear off `tab-3` from win_a and adopt it into a newly created secondary window `win_b`.
    win_a.apply_action(WindowAction::TabBar(TabBarAction::MoveTabToNewWindow(
        "tab-3".to_string(),
    )));
    assert_eq!(win_a.tabs.len(), initial_count - 1);
    let torn = win_a.pending_tear_offs.pop().expect("torn off tab queued");
    assert_eq!(torn.source_window_id, "win-main");
    assert_eq!(torn.tab.meta.id, "tab-3");

    let mut win_b = AppWindowState::new(
        "win-secondary",
        WindowTab::new("tab-b1", PaneState::new_blank("pb1")),
    );
    win_b.adopt_torn_off_tab(torn);
    assert_eq!(win_b.tabs.len(), 2);
    assert_eq!(win_b.active_tab().unwrap().meta.id, "tab-3");
}

#[test]
fn headless_runtime_verifies_multitab_color_dots_reorder_and_dialogs() {
    struct Harness {
        win: Rc<RefCell<AppWindowState>>,
    }

    let app = App::new(AppSpec::new(
        "Window Shell Harness",
        (1080.0, 640.0),
        || Harness {
            win: Rc::new(RefCell::new(demo_window_state())),
        },
        |s: &Harness, cx: &mut Cx<Harness>| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, true);
            let scale = cx.env().scale;
            let mut win = s.win.borrow_mut();
            app_window_view(
                &mut win,
                1080.0,
                640.0,
                scale,
                &kit,
                |h: &mut Harness, act| {
                    h.win.borrow_mut().apply_action(act);
                },
            )
        },
    ));

    let mut rt = app.headless_runtime((1080.0, 640.0), Env::new(true, 1.0));
    rt.frame(0.0);

    // 1. Add a new tab and assign a color dot.
    rt.state
        .win
        .borrow_mut()
        .apply_action(WindowAction::TabBar(TabBarAction::NewTab));
    let added_id = rt.state.win.borrow().active_tab().unwrap().meta.id.clone();
    rt.state
        .win
        .borrow_mut()
        .apply_action(WindowAction::TabBar(TabBarAction::SetTabColor(
            added_id,
            Some(TabColor::Purple),
        )));
    assert_eq!(rt.state.win.borrow().tabs.len(), 5);
    rt.frame(1.0 / 60.0);

    // 2. FLIP reorder tab 4 -> index 1.
    assert!(rt.state.win.borrow_mut().reorder_tab(4, 1));
    assert_eq!(rt.state.win.borrow().active_tab_idx, 1);
    rt.frame(2.0 / 60.0);

    // 3. Open Background Shells dialog and render.
    rt.state
        .win
        .borrow_mut()
        .apply_action(WindowAction::OpenBackgroundShells);
    assert!(rt.state.win.borrow().bg_shells_dialog.open);
    rt.frame(3.0 / 60.0);

    // 4. Dismiss Background Shells and trigger Close Protection modal on running tab.
    rt.state
        .win
        .borrow_mut()
        .apply_action(WindowAction::BackgroundShells(
            BackgroundShellsAction::Dismiss,
        ));
    {
        let mut win = rt.state.win.borrow_mut();
        win.pty_persistence = false;
        let _ = win.close_checked(CloseScope::Window, demo_close_work());
    }
    assert!(rt.state.win.borrow().close_dialog.is_some());
    rt.frame(4.0 / 60.0);
}

#[test]
fn tab_overview_multi_token_search_and_2d_navigation() {
    use crate::TabOverviewState;
    use boxxy_terminal::Direction;

    // 1. Every word has to match something that is known of the tab.
    let mut win = crate::demo_window_state();
    let pane = win.tabs[2].terminal.active_pane_mut().expect("pane");
    pane.is_claw_active = true;
    pane.passive_badge.character_name = Some("Niko".to_string());
    let cards = win.overview_cards();
    let found = |query: &str| -> Vec<usize> {
        let cards = cards.iter().enumerate();
        cards
            .filter(|(_, card)| card.matches(query))
            .map(|(idx, _)| idx)
            .collect()
    };
    assert_eq!(found("rune src"), [0]);
    assert_eq!(found("rune kuro"), [0usize; 0]);
    assert_eq!(found("NVIM"), [2]);
    assert_eq!(found("niko editor orange"), [2]);
    assert_eq!(cards[2].folder.as_deref(), Some("~/projects/boxxy-rune"));
    assert_eq!(cards[0].panes, 4);

    // 2. Adaptive 1-4 columns & 2D arrow navigation.
    assert_eq!(TabOverviewState::grid_columns(1280.0, 6), 4);
    assert_eq!(TabOverviewState::grid_columns(900.0, 6), 3);
    assert_eq!(TabOverviewState::grid_columns(600.0, 6), 2);
    assert_eq!(TabOverviewState::grid_columns(400.0, 6), 1);

    let mut ov = TabOverviewState::default();
    ov.navigate_2d(Direction::Right, 6, 3);
    assert_eq!(ov.selected_index, 1);
    ov.navigate_2d(Direction::Down, 6, 3);
    assert_eq!(ov.selected_index, 4);
    ov.navigate_2d(Direction::Left, 6, 3);
    assert_eq!(ov.selected_index, 3);
    ov.navigate_2d(Direction::Up, 6, 3);
    assert_eq!(ov.selected_index, 0);
}

#[test]
fn chromeless_hide_headerbar_tab_overview_and_frosted_glass() {
    use crate::TabOverviewAction;

    struct Harness {
        win: Rc<RefCell<AppWindowState>>,
    }

    let app = App::new(AppSpec::new(
        "Phase 5 Step 18 Harness",
        (1040.0, 600.0),
        || {
            let mut w = demo_window_state();
            w.tab_overview.pinned_bookmarks = vec!["Deploy".to_string(), "Logs".to_string()];
            Harness {
                win: Rc::new(RefCell::new(w)),
            }
        },
        |s: &Harness, cx: &mut Cx<Harness>| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, true);
            let scale = cx.env().scale;
            let mut win = s.win.borrow_mut();
            app_window_view(
                &mut win,
                1040.0,
                600.0,
                scale,
                &kit,
                |h: &mut Harness, act| {
                    h.win.borrow_mut().apply_action(act);
                },
            )
        },
    ));

    let mut rt = app.headless_runtime((1040.0, 600.0), Env::new(true, 1.0));
    rt.frame(0.0);

    // 1. Open TabOverview + multi-token filter
    rt.state
        .win
        .borrow_mut()
        .apply_action(WindowAction::ToggleTabOverview);
    assert!(rt.state.win.borrow().tab_overview.open);
    rt.state
        .win
        .borrow_mut()
        .apply_action(WindowAction::TabOverview(
            TabOverviewAction::SetSearchQuery("boxxy".to_string()),
        ));
    rt.frame(1.0 / 60.0);

    // 2. Dismiss TabOverview, enable hide_headerbar
    rt.state
        .win
        .borrow_mut()
        .apply_action(WindowAction::TabOverview(TabOverviewAction::Dismiss));
    rt.state
        .win
        .borrow_mut()
        .apply_action(WindowAction::ToggleHeaderBar);
    assert!(!rt.state.win.borrow().is_headerbar_visible());
    rt.frame(2.0 / 60.0);

    // Non-terminal tab (Bookmarks) auto-reveals HeaderBar even when hide_headerbar is true
    {
        let mut w = rt.state.win.borrow_mut();
        w.tabs[0].is_non_terminal = true;
        assert!(w.is_headerbar_visible());
        w.tabs[0].is_non_terminal = false;
    }

    // 3. Enable Frosted Glass mode and render cleanly
    rt.state.win.borrow_mut().glass_tint = Some(rune::Color::srgba_u8(20, 20, 26, 200));
    rt.frame(3.0 / 60.0);
}

#[test]
fn welcome_dialog_and_sound_cues_initialize_lazily_and_teardown_instantly() {
    let mut cues = SoundCuePlayer::new();
    assert!(!cues.is_initialized(SoundCue::Timer));
    assert!(!cues.is_initialized(SoundCue::Task));
    cues.play(SoundCue::Timer);
    assert!(cues.is_initialized(SoundCue::Timer));
    assert!(!cues.is_initialized(SoundCue::Task));

    let mut welcome = WelcomeDialogState::new();
    assert!(!welcome.open);
    assert!(!welcome.has_active_player());
    welcome.open();
    assert!(welcome.open);
    assert!(welcome.has_active_player());
    welcome.apply(WelcomeAction::PlayAgain);
    assert_eq!(welcome.play_count, 2);
    welcome.apply(WelcomeAction::Dismiss);
    assert!(!welcome.open);
    assert!(!welcome.has_active_player());
}

#[test]
fn welcome_dialog_closes_only_from_a_click_beside_it() {
    let mut welcome = WelcomeDialogState::new();
    welcome.open();
    let mut rt = Runtime::new(
        welcome,
        |s: &WelcomeDialogState, _| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, true);
            welcome_dialog_view(s, 1100.0, 800.0, &kit, |s: &mut WelcomeDialogState, act| {
                s.apply(act);
            })
            .unwrap_or_else(rune::el)
        },
        (1100.0, 800.0),
        Env::new(true, 1.0),
    );
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    let click = |rt: &mut Runtime<WelcomeDialogState>, (x, y): (f32, f32)| {
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
    };
    let center = rt.find("welcome-dialog-card").expect("card");
    click(&mut rt, center);
    assert!(rt.state.open);
    click(&mut rt, (8.0, 8.0));
    assert!(!rt.state.open);
}

#[test]
fn the_welcome_styles_slide_in_where_the_video_was() {
    let mut welcome = WelcomeDialogState::new();
    welcome.open();
    let mut rt = Runtime::new(
        welcome,
        |s: &WelcomeDialogState, _| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, true);
            welcome_dialog_view(s, 1100.0, 800.0, &kit, |s: &mut WelcomeDialogState, act| {
                s.apply(act);
            })
            .unwrap_or_else(rune::el)
        },
        (1100.0, 800.0),
        Env::new(true, 1.0),
    );
    let at = |rt: &mut Runtime<WelcomeDialogState>, frames: usize, key: &str| {
        for _ in 0..frames {
            rt.frame(1.0 / 60.0);
        }
        rt.find(key).map(|(x, _)| x)
    };
    let card = at(&mut rt, 60, "welcome-dialog-card").expect("card");
    let (x, y) = rt.find("welcome-lets-go-btn").expect("button");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    let early = at(&mut rt, 4, "welcome-styles").expect("sliding");
    let later = at(&mut rt, 4, "welcome-styles").expect("sliding");
    let there = at(&mut rt, 60, "welcome-styles").expect("there");
    assert!(early > later && later > there, "{early} {later} {there}");
    assert!((there - card).abs() < 1.0, "{there} in {card}");
    assert_eq!(rt.find("welcome-dialog-card").expect("card").0, card);
    assert!(rt.find("welcome-lets-go-btn").is_none());
}

#[test]
fn the_welcome_styles_fit_into_small_windows() {
    for (w, h) in [(1100.0, 800.0), (1000.0, 360.0), (440.0, 500.0)] {
        let mut welcome = WelcomeDialogState::new();
        welcome.open();
        welcome.apply(WelcomeAction::ChooseStyle);
        let mut rt = Runtime::new(
            welcome,
            |s: &WelcomeDialogState, cx| {
                let kit = build_boxxy_kit("boxxy-dark", false, None, true);
                let [_, _, w, h] = cx.visible_viewport();
                welcome_dialog_view(s, w, h, &kit, |s: &mut WelcomeDialogState, act| {
                    s.apply(act);
                })
                .unwrap_or_else(rune::el)
            },
            (w, h),
            Env::new(true, 1.0),
        );
        for _ in 0..30 {
            rt.frame(1.0 / 60.0);
        }
        let elements = rt.elements();
        let rect = |key: &str| {
            let found = elements.iter().find(|e| e.key.as_deref() == Some(key));
            found.unwrap_or_else(|| panic!("no {key}")).rect
        };
        for key in ["welcome-dialog-card", "welcome-start-btn"] {
            let [x, y, width, height] = rect(key);
            assert!(
                x >= 0.0 && y >= 0.0 && x + width <= w && y + height <= h,
                "{key} in {w}x{h}: {:?}",
                [x, y, width, height]
            );
        }
        let (tactile, glass) = (rect("welcome-style-tactile"), rect("welcome-style-glass"));
        assert!(tactile[2] > 150.0, "{tactile:?}");
        assert_eq!(tactile[1] == glass[1], w > 700.0, "side by side in {w}");
        rt.click("welcome-start-btn");
        assert!(!rt.state.open);
    }
}

#[test]
fn window_button_layout_parses_gnome_kde_and_left_handed_layouts() {
    use crate::{WindowButtonLayout, WindowControlButton};

    let gnome = WindowButtonLayout::parse("'appmenu:close'");
    assert!(gnome.leading.is_empty());
    assert_eq!(gnome.trailing, vec![WindowControlButton::Close]);

    let kde = WindowButtonLayout::parse("appmenu:minimize,maximize,close");
    assert!(kde.leading.is_empty());
    assert_eq!(
        kde.trailing,
        vec![
            WindowControlButton::Minimize,
            WindowControlButton::Maximize,
            WindowControlButton::Close,
        ]
    );

    let left = WindowButtonLayout::parse("close,minimize,maximize:appmenu");
    assert_eq!(
        left.leading,
        vec![
            WindowControlButton::Close,
            WindowControlButton::Minimize,
            WindowControlButton::Maximize,
        ]
    );
    assert!(left.trailing.is_empty());

    let fallback = WindowButtonLayout::parse("appmenu:");
    assert_eq!(fallback, WindowButtonLayout::gnome_default());
}

#[test]
fn sidebar_colors_tab_filters_and_applies_889_terminal_palettes_headlessly() {
    let mut win = demo_window_state();
    win.sidebar_open = true;
    assert_eq!(
        win.colors_sidebar.filtered_palettes().len(),
        boxxy_themes::list_palettes().len()
    );
    let initial_rev = win
        .active_tab()
        .unwrap()
        .terminal
        .active_pane()
        .unwrap()
        .view
        .palette
        .revision;

    let mut rt = Runtime::new(
        win,
        |s: &AppWindowState, _cx| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, true);
            let mut cloned = AppWindowState::new(
                s.window_id.clone(),
                WindowTab::new("t1", boxxy_terminal::PaneState::new_blank("p1")),
            );
            cloned.sidebar_open = s.sidebar_open;
            cloned.sidebar_width = s.sidebar_width;
            cloned.sidebar_tab = s.sidebar_tab;
            cloned.colors_sidebar = s.colors_sidebar.clone();
            app_window_view(
                &mut cloned,
                1080.0,
                720.0,
                1.0,
                &kit,
                |st: &mut AppWindowState, act| {
                    st.apply_action(act);
                },
            )
        },
        (1080.0, 720.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // Switch sidebar to `Colors` tab
    let (cx, cy) = rt.find("sidebar-tab-colors").expect("Colors sidebar tab");
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.sidebar_tab, crate::SidebarTab::Colors);
    assert!(rt.find("sidebar-colors-search").is_some());

    // Focus `sidebar-colors-search` and type "dracula" via real keyboard events
    let (sx, sy) = rt
        .find("sidebar-colors-search")
        .expect("Colors search box mounted");
    rt.pointer_down(sx, sy);
    rt.pointer_up(sx, sy);
    rt.frame(1.0 / 60.0);

    for ch in ["d", "r", "a", "c", "u", "l", "a"] {
        rt.key(rune::KeyEvent {
            key: rune::Key::Text(ch.into()),
            mods: rune::Mods::default(),
        });
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.colors_sidebar.query, "dracula");
    assert!(
        rt.state
            .colors_sidebar
            .filtered_palettes()
            .iter()
            .any(|p| p.name == "Dracula")
    );

    let (px, py) = rt
        .find("sidebar-palette-dracula")
        .expect("Dracula palette row mounted");
    rt.pointer_down(px, py);
    rt.pointer_up(px, py);
    rt.frame(1.0 / 60.0);

    assert_eq!(rt.state.colors_sidebar.active_palette, "Dracula");
    let after_rev = rt
        .state
        .active_tab()
        .unwrap()
        .terminal
        .active_pane()
        .unwrap()
        .view
        .palette
        .revision;
    assert!(
        after_rev > initial_rev,
        "selecting palette updates live VTE pane palette"
    );
}

fn sidebar_harness(win: AppWindowState, size: (f32, f32)) -> Runtime<Rc<RefCell<AppWindowState>>> {
    let mut rt = Runtime::new(
        Rc::new(RefCell::new(win)),
        |s: &Rc<RefCell<AppWindowState>>, cx| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, true);
            let [_, _, w, h] = cx.visible_viewport();
            app_window_view(
                &mut s.borrow_mut(),
                w,
                h,
                1.0,
                &kit,
                |st: &mut Rc<RefCell<AppWindowState>>, act| st.borrow_mut().apply_action(act),
            )
        },
        size,
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt
}

fn settle<S: 'static>(rt: &mut Runtime<S>) {
    for _ in 0..90 {
        rt.frame(1.0 / 60.0);
    }
}

fn element_rect<S: 'static>(rt: &Runtime<S>, key: &str) -> [f32; 4] {
    let suffix = format!("/{key}");
    rt.elements()
        .into_iter()
        .find(|e| e.path == key || e.path.ends_with(&suffix))
        .unwrap_or_else(|| panic!("{key} mounted"))
        .rect
}

#[test]
fn docked_sidebar_spans_full_height_beside_the_headerbar() {
    let mut win = demo_window_state();
    win.sidebar_open = true;
    let rt = sidebar_harness(win, (1200.0, 700.0));

    let sidebar = element_rect(&rt, "window-sidebar");
    assert_eq!(sidebar, [0.0, 0.0, SIDEBAR_DEFAULT_WIDTH, 700.0]);
    let separator = element_rect(&rt, "sidebar-separator");
    assert_eq!(separator[0], SIDEBAR_DEFAULT_WIDTH);
    assert_eq!(separator[2], 2.0);
    let header = element_rect(&rt, "boxxy-headerbar");
    assert_eq!(header[0], SIDEBAR_DEFAULT_WIDTH + 2.0);
    assert_eq!(header[1], 0.0);
    assert_eq!(header[0] + header[2], 1200.0);

    // Its icons line up with the buttons of the HeaderBar.
    let toggle = element_rect(&rt, "hdr-sidebar-toggle");
    for tab in ["claw", "bookmarks", "colors"] {
        let icon = element_rect(&rt, &format!("sidebar-tab-{tab}"));
        assert_eq!([icon[1], icon[3]], [toggle[1], toggle[3]], "{tab}");
    }
}

#[test]
fn a_closed_sidebar_leaves_the_tabs_clickable() {
    let mut win = demo_window_state();
    win.sidebar_open = true;
    let mut rt = sidebar_harness(win, (1200.0, 700.0));
    let (x, y) = rt.find("hdr-sidebar-toggle").expect("toggle");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    let tabs = element_rect(&rt, "boxxy-tab-bar");
    let tab = (tabs[0] + tabs[2] * 0.375, tabs[1] + tabs[3] * 0.5);
    assert!(tab.0 < SIDEBAR_DEFAULT_WIDTH + 100.0);
    rt.pointer_down(tab.0, tab.1);
    rt.pointer_up(tab.0, tab.1);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.borrow().active_tab_idx, 1);
}

#[test]
fn the_icon_of_the_shown_page_closes_the_sidebar() {
    let mut win = demo_window_state();
    win.sidebar_open = true;
    win.sidebar_tab = SidebarTab::Claw;
    let mut rt = sidebar_harness(win, (1200.0, 700.0));
    for (key, open) in [("sidebar-tab-colors", true), ("sidebar-tab-colors", false)] {
        let (x, y) = rt.find(key).expect("icon");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        settle(&mut rt);
        let win = rt.state.borrow();
        assert_eq!(
            (win.sidebar_open, win.sidebar_tab),
            (open, SidebarTab::Colors)
        );
    }
}

#[test]
fn a_card_about_the_conversation_below_the_pointer_shows_beside_the_sidebar() {
    let mut win = demo_window_state();
    win.sidebar_open = true;
    win.sidebar_tab = SidebarTab::Claw;
    win.claw_sidebar = boxxy_claw_ui::demo_sidebar_state(chrono::Utc::now());
    win.claw_sidebar.history_open = true;
    let ids: Vec<String> = win.claw_sidebar.past_sessions[..2]
        .iter()
        .map(|s| s.session_id.clone())
        .collect();
    let mut rt = sidebar_harness(win, (1200.0, 700.0));
    for id in &ids {
        let (x, y) = rt.find(&format!("past-sess-{id}")).expect("row");
        rt.pointer_move(x, y);
        settle(&mut rt);
        let card = element_rect(&rt, &format!("past-card-{id}"));
        assert!(card[0] >= SIDEBAR_DEFAULT_WIDTH, "{card:?}");
    }
    assert!(!has_element(&rt, &format!("past-card-{}", ids[0])));

    // Not over the menu button, but again beside it.
    let card = format!("past-card-{}", ids[1]);
    let row = rt.find(&format!("past-sess-{}", ids[1])).expect("row");
    let (x, y) = rt.find(&format!("past-menu-{}", ids[1])).expect("button");
    rt.pointer_move(x, y);
    settle(&mut rt);
    assert!(!has_element(&rt, &card));
    rt.pointer_move(row.0, row.1);
    settle(&mut rt);
    assert!(has_element(&rt, &card));

    rt.pointer_move(900.0, 600.0);
    settle(&mut rt);
    assert!(!has_element(&rt, &format!("past-card-{}", ids[1])));
}

fn past_conversations() -> (Runtime<Rc<RefCell<AppWindowState>>>, String, String) {
    let mut win = demo_window_state();
    win.sidebar_open = true;
    win.sidebar_tab = SidebarTab::Claw;
    win.claw_sidebar = boxxy_claw_ui::demo_sidebar_state(chrono::Utc::now());
    win.claw_sidebar.history_open = true;
    let item = &mut win.claw_sidebar.past_sessions[0];
    item.status = None;
    item.age = "19h ago".into();
    let id = item.session_id.clone();
    (
        sidebar_harness(win, (1200.0, 700.0)),
        id,
        "19h ago".to_string(),
    )
}

#[test]
fn opening_a_conversation_menu_never_flashes_its_button_or_the_age_behind_it() {
    let (mut rt, id, age) = past_conversations();
    let opacity = |rt: &Runtime<_>, what: &str| {
        let mut elements = rt.elements().into_iter();
        let found = elements
            .find(|e| e.text.as_deref() == Some(what) || e.path.ends_with(&format!("/{what}")));
        found.expect("element").opacity
    };
    let button = format!("past-menu-{id}");
    assert!(opacity(&rt, &age) > 0.99);
    let (x, y) = rt.find(&button).expect("button");
    rt.pointer_move(x, y);
    settle(&mut rt);
    assert!(opacity(&rt, &age) < 0.01);
    // The circle and the dots.
    let look = |rt: &Runtime<_>| -> Vec<_> {
        let inside = format!("/{button}/");
        let parts = rt.elements().into_iter();
        parts
            .filter(|e| e.path.contains(&inside))
            .map(|e| (e.opacity, e.effective_fill, e.text_color))
            .collect()
    };
    let hovered = look(&rt);
    assert!(hovered.len() >= 2 && hovered.iter().all(|part| part.0 > 0.99));

    rt.pointer_down(x, y);
    rt.frame(1.0 / 60.0);
    assert_eq!(look(&rt), hovered);
    rt.pointer_up(x, y);
    for frame in 0..60 {
        rt.frame(1.0 / 60.0);
        let (age, dots) = (opacity(&rt, &age), opacity(&rt, &button));
        assert!(age < 0.01 && dots > 0.99, "frame {frame}: {age} {dots}");
        assert_eq!(look(&rt), hovered, "frame {frame}");
    }
    assert!(has_element(&rt, "past-menu-pin"));
}

#[test]
fn the_scroll_bar_of_past_conversations_is_beside_their_rows() {
    let (rt, id, age) = past_conversations();
    let list = element_rect(&rt, "past-sessions-scroll");
    assert_eq!(list[0] + list[2], SIDEBAR_DEFAULT_WIDTH);
    // The widest it gets, while the pointer is on it.
    let bar = SIDEBAR_DEFAULT_WIDTH - boxxy_themes::BOXXY_SCROLLBAR_END_INSET - 12.0;
    let button = element_rect(&rt, &format!("past-menu-{id}"));
    assert!(button[0] + button[2] <= bar, "{button:?}");
    let mut elements = rt.elements().into_iter();
    let age = elements.find(|e| e.text.as_deref() == Some(age.as_str()));
    let age = age.expect("age").rect;
    assert!(age[0] + age[2] <= bar, "{age:?}");
}

#[test]
fn a_narrow_sidebar_keeps_its_page_icons_beside_the_toggle() {
    let mut win = demo_window_state();
    win.sidebar_open = true;
    win.sidebar_width = SIDEBAR_MIN_WIDTH;
    let rt = sidebar_harness(win, (1200.0, 700.0));
    let toggle = element_rect(&rt, "hdr-sidebar-toggle");
    let claw = element_rect(&rt, "sidebar-tab-claw");
    let colors = element_rect(&rt, "sidebar-tab-colors");
    assert!(toggle[0] + toggle[2] <= claw[0], "{toggle:?} {claw:?}");
    assert!(colors[0] + colors[2] <= SIDEBAR_MIN_WIDTH, "{colors:?}");
}

#[test]
fn hiding_the_headerbar_leaves_the_sidebar_docked() {
    let mut win = demo_window_state();
    win.sidebar_open = true;
    let mut rt = sidebar_harness(win, (1200.0, 700.0));
    let sidebar = element_rect(&rt, "window-sidebar");
    rt.update(|s, _| s.borrow_mut().apply_action(WindowAction::ToggleHeaderBar));
    settle(&mut rt);
    assert!(!has_element(&rt, "boxxy-headerbar"));
    assert_eq!(element_rect(&rt, "window-sidebar"), sidebar);
    let left = SIDEBAR_DEFAULT_WIDTH + 2.0;
    assert_eq!(
        element_rect(&rt, "window-terminal-stage"),
        [left, 0.0, 1200.0 - left, 700.0]
    );

    let (x, y) = rt.find("pane-pane-1").expect("pane");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    assert!(rt.state.borrow().sidebar_open);
}

#[test]
fn the_sidebar_slides_with_the_content_beside_it() {
    let mut win = demo_window_state();
    win.sidebar_open = false;
    let mut rt = sidebar_harness(win, (1200.0, 700.0));
    for opening in [true, false] {
        let (x, y) = rt.find("hdr-sidebar-toggle").expect("toggle");
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        let (mut moving, mut headers) = (0, 0);
        let mut last_tabs = element_rect(&rt, "boxxy-tab-bar")[0];
        for _ in 0..12 {
            rt.frame(1.0 / 60.0);
            let dock = element_rect(&rt, "window-sidebar-dock");
            let content = element_rect(&rt, "window-content");
            assert!(
                (dock[0] + dock[2] - content[0]).abs() < 1.0,
                "{dock:?} {content:?}"
            );
            moving += usize::from(dock[0] < -1.0);
            // Nothing crosses the toggle, whose left edge stays.
            let toggle = element_rect(&rt, "hdr-sidebar-toggle");
            let end = toggle[0] + toggle[2];
            assert!((toggle[0] - 8.0).abs() < 0.1, "{toggle:?}");
            assert!((39.9..56.1).contains(&toggle[2]), "{toggle:?}");
            let tabs = element_rect(&rt, "boxxy-tab-bar");
            assert!(end <= tabs[0] + 0.5, "{toggle:?} {tabs:?}");
            let step = tabs[0] - last_tabs;
            assert!(if opening { step > -0.1 } else { step < 0.1 }, "{step}");
            assert!(step.abs() < 90.0, "a jump of {step}");
            last_tabs = tabs[0];
            // The page's name stays in place while its icons keep to the sidebar's edge.
            if has_element(&rt, "sidebar-switcher") {
                let title = element_rect(&rt, "sidebar-title");
                assert!((title[0] - end).abs() < 1.0, "{title:?} {toggle:?}");
                let icon = element_rect(&rt, "sidebar-tab-colors");
                let gap = dock[0] + dock[2] - icon[0] - icon[2];
                assert!((13.0..31.0).contains(&gap), "{gap}");
                headers += 1;
            }
        }
        assert!(moving > 5 && headers > 5, "{moving} {headers}");
        settle(&mut rt);
        assert_eq!(has_element(&rt, "window-sidebar"), opening);
        assert_eq!(has_element(&rt, "sidebar-switcher"), opening);
        let toggle = element_rect(&rt, "hdr-sidebar-toggle");
        let width = if opening { 56.0 } else { 40.0 };
        assert_eq!(toggle, [8.0, 6.0, width, 32.0]);
    }
}

#[test]
fn sidebar_resize_drag_snaps_clamps_and_restores_on_cancel() {
    let mut win = demo_window_state();
    win.sidebar_open = true;
    let mut rt = sidebar_harness(win, (1400.0, 700.0));
    let drag = |rt: &mut Runtime<Rc<RefCell<AppWindowState>>>, dx: f32| {
        let (x, y) = rt.find("sidebar-resize-handle").expect("resize handle");
        rt.pointer_down(x, y);
        for step in 1..=4 {
            rt.pointer_move(x + dx * step as f32 / 4.0, y);
            rt.frame(1.0 / 60.0);
        }
        rt.pointer_up(x + dx, y);
        rt.frame(1.0 / 60.0);
        rt.state.borrow().sidebar_width
    };

    assert_eq!(drag(&mut rt, 57.0), 450.0);
    assert_eq!(element_rect(&rt, "window-sidebar")[2], 450.0);
    assert_eq!(drag(&mut rt, -900.0), SIDEBAR_MIN_WIDTH);
    assert_eq!(drag(&mut rt, 1100.0), SIDEBAR_MAX_WIDTH);

    let (x, y) = rt.find("sidebar-resize-handle").expect("resize handle");
    rt.pointer_down(x, y);
    rt.pointer_move(x - 200.0, y);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.borrow().sidebar_width, SIDEBAR_MAX_WIDTH - 200.0);
    rt.key(rune::KeyEvent {
        key: rune::Key::Escape,
        mods: rune::Mods::default(),
    });
    rt.pointer_up(x - 200.0, y);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.borrow().sidebar_width, SIDEBAR_MAX_WIDTH);
}

#[test]
fn narrow_window_clips_the_sidebar_without_changing_its_saved_width() {
    let mut win = demo_window_state();
    win.sidebar_open = true;
    let mut rt = sidebar_harness(win, (640.0, 500.0));
    assert_eq!(
        element_rect(&rt, "window-sidebar")[2],
        640.0 - 2.0 - CONTENT_MIN_WIDTH
    );
    let (x, y) = rt.find("sidebar-resize-handle").expect("resize handle");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.borrow().sidebar_width, SIDEBAR_DEFAULT_WIDTH);
}

#[test]
fn overflowing_tabs_scroll_instead_of_covering_header_controls() {
    let mut win = demo_window_state();
    win.sidebar_open = true;
    let rt = sidebar_harness(win, (1040.0, 600.0));
    let strip = element_rect(&rt, TAB_SCROLL_KEY);
    let add = element_rect(&rt, "tab-bar-add");
    let controls = element_rect(&rt, "hdr-right-controls");
    assert!(strip[0] + strip[2] <= add[0]);
    assert!(add[0] + add[2] <= controls[0], "{add:?} vs {controls:?}");
}

fn has_element<S: 'static>(rt: &Runtime<S>, key: &str) -> bool {
    let suffix = format!("/{key}");
    rt.elements().iter().any(|e| e.path.ends_with(&suffix))
}

/// Tabs `one` (panes `a` and `b`, side by side) and `two` (pane `c`), with `one` showing.
fn split_window() -> AppWindowState {
    let mut one = WindowTab::new("one", PaneState::new_blank("a"));
    one.terminal
        .split_pane("a", Direction::Right, PaneState::new_blank("b"));
    let mut win = AppWindowState::new("win", one);
    win.add_tab(WindowTab::new("two", PaneState::new_blank("c")));
    win.select_tab(0);
    win
}

/// Takes the handle of `pane` and moves it to the point `at` of the element `target`.
fn drag_pane(
    rt: &mut Runtime<Rc<RefCell<AppWindowState>>>,
    pane: &str,
    target: &str,
    at: (f32, f32),
) {
    let [x, y, w, _] = element_rect(rt, &format!("pane-{pane}"));
    let handle = format!("pane-{pane}-drag-handle");
    rt.pointer_move(x + w * 0.5, y + 10.0);
    rt.frame(0.1);
    assert!(has_element(rt, &handle));
    rt.pointer_down(x + w * 0.5, y + 10.0);
    rt.pointer_move(x + w * 0.5 + 12.0, y + 24.0);
    rt.frame(0.2);
    let [tx, ty, tw, th] = element_rect(rt, target);
    rt.pointer_move(tx + tw * at.0, ty + th * at.1);
    rt.frame(0.3);
}

#[test]
fn move_handle_shows_near_the_top_edge_and_obeys_the_setting() {
    let mut rt = sidebar_harness(split_window(), (1000.0, 640.0));
    let [x, y, w, h] = element_rect(&rt, "pane-b");
    let handle = "pane-b-drag-handle";
    let mut now = 0.0;
    let mut hover = |rt: &mut Runtime<Rc<RefCell<AppWindowState>>>, dy: f32| {
        rt.pointer_move(x + w * 0.5, y + dy);
        rt.frame(now + 0.1);
        now += 1.0;
        rt.frame(now);
        has_element(rt, handle)
    };
    assert!(!hover(&mut rt, h * 0.5));
    assert!(hover(&mut rt, 10.0));
    assert!(hover(&mut rt, 21.0));
    assert!(!hover(&mut rt, 40.0));

    for (mode, splits, single) in [
        (PaneMoveHandleMode::Always, true, true),
        (PaneMoveHandleMode::SplitPanesOnly, true, false),
        (PaneMoveHandleMode::Never, false, false),
    ] {
        for (tab, pane, shown) in [(0, "b", splits), (1, "c", single)] {
            let mut win = split_window();
            for item in &mut win.tabs {
                item.terminal.pane_move_handle = mode;
            }
            win.select_tab(tab);
            let mut rt = sidebar_harness(win, (1000.0, 640.0));
            let [x, y, w, _] = element_rect(&rt, &format!("pane-{pane}"));
            rt.pointer_move(x + w * 0.5, y + 10.0);
            rt.frame(0.1);
            let handle = format!("pane-{pane}-drag-handle");
            assert_eq!(has_element(&rt, &handle), shown, "{mode:?} {pane}");
        }
    }
}

#[test]
fn dragging_the_handle_drops_a_pane_on_the_side_under_the_pointer() {
    let mut rt = sidebar_harness(split_window(), (1000.0, 640.0));
    drag_pane(&mut rt, "b", "pane-a", (0.5, 0.95));
    {
        let win = rt.state.borrow();
        let drag = win.tabs[0].terminal.active_drag.as_ref().unwrap();
        assert_eq!(drag.hover_target, Some(("a".to_string(), Direction::Down)));
    }
    let [x, y, w, h] = element_rect(&rt, "pane-a");
    rt.pointer_up(x + w * 0.5, y + h * 0.95);
    rt.frame(0.4);
    rt.frame(2.0);
    assert!(rt.state.borrow().tabs[0].terminal.active_drag.is_none());
    let above = element_rect(&rt, "pane-a");
    let below = element_rect(&rt, "pane-b");
    assert_eq!(above[0], below[0]);
    assert!(below[1] > above[1]);
}

#[test]
fn a_pane_dropped_on_a_tab_moves_there_and_its_empty_tab_closes() {
    let mut rt = sidebar_harness(split_window(), (1000.0, 640.0));
    drag_pane(&mut rt, "b", "tab-two", (0.5, 0.5));
    let [x, y, w, h] = element_rect(&rt, "tab-two");
    assert_eq!(
        rt.state.borrow().tab_bar.pane_drag_hover_tab.as_deref(),
        Some("two")
    );
    rt.pointer_up(x + w * 0.5, y + h * 0.5);
    rt.frame(0.4);
    {
        let mut win = rt.state.borrow_mut();
        assert_eq!(win.active_tab().unwrap().meta.id, "two");
        assert_eq!(win.tabs[1].terminal.active_pane_id, "b");
        assert!(win.tabs.iter().all(|t| t.terminal.active_drag.is_none()));
        assert!(!win.tabs[1].terminal.panes["b"].drag_lane_hovered);
        assert_eq!(win.tab_bar.pane_drag_hover_tab, None);

        assert!(win.move_pane("a", "c", Direction::Up));
        assert_eq!(win.tabs.len(), 1);
        assert_eq!(win.active_tab().unwrap().terminal.pane_count(), 3);
    }
    rt.frame(0.5);
}

#[test]
fn escape_cancels_a_pane_drag() {
    let mut rt = sidebar_harness(split_window(), (1000.0, 640.0));
    drag_pane(&mut rt, "b", "pane-a", (0.5, 0.95));
    rt.key(rune::KeyEvent {
        key: rune::Key::Escape,
        mods: rune::Mods::default(),
    });
    rt.frame(0.4);
    let win = rt.state.borrow();
    assert!(win.tabs[0].terminal.active_drag.is_none());
    assert_eq!(win.tabs[0].terminal.tree.pane_ids(), ["a", "b"]);
}

#[test]
fn a_split_divider_follows_the_pointer_and_resets_on_double_click() {
    let mut rt = sidebar_harness(split_window(), (1000.0, 640.0));
    let split_id = {
        let win = rt.state.borrow();
        let (_, dividers) = win.tabs[0].terminal.tree.layout(1000.0, 640.0, 4.0);
        dividers[0].split_id
    };
    let key = format!("split-divider-{split_id}");
    let mut now = 0.0;
    let mut frame = |rt: &mut Runtime<Rc<RefCell<AppWindowState>>>| {
        now += 1.0;
        rt.frame(now);
    };
    let [x, y, w, h] = element_rect(&rt, &key);
    let (px, py) = (x + w * 0.5, y + h * 0.5);

    rt.pointer_down(px, py);
    frame(&mut rt);
    assert_eq!(element_rect(&rt, &key)[0], x, "a press alone keeps it");
    for step in [40.0, 90.0, 150.0] {
        rt.pointer_move(px + step, py);
        frame(&mut rt);
        assert!((element_rect(&rt, &key)[0] - x - step).abs() <= 1.0);
    }
    rt.pointer_up(px + 150.0, py);
    frame(&mut rt);
    assert!((element_rect(&rt, &key)[0] - x - 150.0).abs() <= 1.0);

    // Escape puts it back where the drag started.
    rt.pointer_down(px + 150.0, py);
    rt.pointer_move(px, py);
    frame(&mut rt);
    rt.key(rune::KeyEvent {
        key: rune::Key::Escape,
        mods: rune::Mods::default(),
    });
    frame(&mut rt);
    assert!((element_rect(&rt, &key)[0] - x - 150.0).abs() <= 1.0);
    rt.pointer_up(px, py);
    frame(&mut rt);

    for _ in 0..2 {
        rt.pointer_down(px + 150.0, py);
        rt.pointer_up(px + 150.0, py);
    }
    frame(&mut rt);
    assert_eq!(element_rect(&rt, &key)[0], x);
}

#[test]
fn the_soft_header_bar_matches_the_terminal_or_the_claw_drawer_over_it() {
    type State = (RefCell<AppWindowState>, rune_kit::Kit);
    fn view((win, kit): &State, cx: &mut Cx<State>) -> rune::El {
        let scale = cx.env().scale;
        let act = |s: &mut State, act| {
            s.0.borrow_mut().apply_action(act);
        };
        app_window_view(&mut win.borrow_mut(), 1040.0, 600.0, scale, kit, act)
    }
    fn header(rt: &Runtime<State>) -> rune::Color {
        let all = rt.elements();
        let is_header = |key: &str| key.ends_with("window-header");
        let header = all.iter().find(|e| e.key.as_deref().is_some_and(is_header));
        header.expect("header bar").fill
    }
    let terminal = rune::Color::srgb(0x26_2427);
    for style in [ThemeStyle::Soft, ThemeStyle::Glass, ThemeStyle::Tactile] {
        let kit = build_boxxy_kit_styled("boxxy-light", false, None, Some(style), false);
        let tok = boxxy_tokens(&kit).into_owned();
        let mut win = demo_window_state();
        for pane in win.tabs[win.active_tab_idx].terminal.panes.values_mut() {
            pane.view.palette.background = terminal;
        }
        let env = Env::new(true, 1.0);
        let mut rt = Runtime::new((RefCell::new(win), kit), view, (1040.0, 600.0), env);
        rt.frame(0.0);
        let continues = style != ThemeStyle::Tactile;
        let expected = if continues {
            terminal
        } else {
            tok.headerbar_bg
        };
        assert_eq!(header(&rt), expected);

        let show_drawer = |rt: &mut Runtime<State>, show: bool| {
            rt.update(|s: &mut State, _| {
                let mut win = s.0.borrow_mut();
                let pane = win.active_tab_mut().unwrap().terminal.active_pane_mut();
                let pane = pane.unwrap();
                if show {
                    pane.reveal_claw_drawer();
                } else {
                    pane.close_claw_drawer();
                }
            });
            rt.frame(1.0);
        };
        show_drawer(&mut rt, true);
        let expected = if continues {
            tok.window_bg
        } else {
            tok.headerbar_bg
        };
        assert_eq!(header(&rt), expected);
        show_drawer(&mut rt, false);
        let expected = if continues {
            terminal
        } else {
            tok.headerbar_bg
        };
        assert_eq!(header(&rt), expected);
    }
}
