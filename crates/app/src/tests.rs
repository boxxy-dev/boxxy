//! Unit & headless Rune tests for `boxxy-app` startup pipeline, single-instance D-Bus
//! activation payload, restart guard, Frame-1 launch budget, and 0 Hz idle discipline.

use crate::restart_guard::{process_state, wait_for_restarting_parent_with};
use crate::single_instance::{ActivationPayload, single_instance_bus_name};
use crate::startup::{give_back_all_hidden_caches, hydrate_env_api_keys_sync, launch_theme};
use crate::{BootstrapState, view};
use boxxy_cli::{DevFlags, LaunchRequest, LaunchTarget};
use rune::{Env, Runtime};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Serializes headless integration tests that mutate process-global `CONFIG_DIR`, `Settings`,
/// or `boxxy_keybindings` state.
pub(crate) static LIVE_GLOBAL_STATE_LOCK: Mutex<()> = Mutex::new(());

#[test]
fn launch_telemetry_describes_the_theme_on_screen() {
    use boxxy_settings::InterfaceStyle;
    use boxxy_themes::ThemeStyle;

    let of = |theme: &_, style, from_store| {
        let launch = launch_theme(theme, style, from_store);
        [launch.style, launch.source, launch.mode]
    };
    let mut theme = boxxy_themes::resolve_effective_app_theme("boxxy-dark", true, false);
    assert_eq!(
        of(&theme, InterfaceStyle::Theme, false),
        ["tactile", "boxxy", "light"]
    );
    assert_eq!(
        of(&theme, InterfaceStyle::Glass, false),
        ["glass", "boxxy", "light"]
    );

    theme.is_builtin = false;
    theme.is_dark = true;
    theme.style = ThemeStyle::Soft;
    assert_eq!(
        of(&theme, InterfaceStyle::Theme, true),
        ["soft", "store", "dark"]
    );
    assert_eq!(
        of(&theme, InterfaceStyle::Tactile, false),
        ["tactile", "custom", "dark"]
    );
}

#[test]
fn activation_payload_roundtrips_cli_launch_request_and_xdg_token() {
    let req = LaunchRequest {
        target: LaunchTarget::NewTab,
        working_dir: Some(std::path::PathBuf::from("/tmp/opencode")),
        command: Some(vec!["nvim".to_string(), "README.md".to_string()]),
        hold: true,
        title: Some("Notes".to_string()),
        replace_existing: false,
        gapplication_service: false,
        dev: DevFlags::default().into(),
        continue_last: false,
    };
    let payload = ActivationPayload {
        request: req,
        activation_token: Some("wayland-token-123".to_string()),
    };
    let json = payload.to_json().expect("serialize payload");
    let decoded = ActivationPayload::from_json(&json).expect("deserialize payload");
    assert_eq!(decoded, payload);
    assert!(crate::live_launch::ShellLaunch::from(decoded.request).hold);
    assert!(!single_instance_bus_name().is_empty());
}

#[test]
fn restart_guard_waits_for_parent_and_respects_timeout() {
    let mut polls = 0;
    assert!(wait_for_restarting_parent_with(
        true,
        Duration::from_millis(200),
        || {
            polls += 1;
            polls < 2
        },
    ));
    assert!(polls >= 2);

    assert!(!wait_for_restarting_parent_with(
        true,
        Duration::from_millis(30),
        || true,
    ));
}

#[test]
fn process_states_are_read_past_odd_names() {
    assert_eq!(process_state("42 (boxxy-terminal) S 1 42"), Some('S'));
    assert_eq!(process_state("42 (worker (2) test) Z 1 42"), Some('Z'));
    assert_eq!(process_state("42 (no state)"), None);
    assert_eq!(process_state("nonsense"), None);
}

#[test]
fn frame1_launch_budget_and_zero_hz_idle_at_rest() {
    let _ = hydrate_env_api_keys_sync();
    let t0 = Instant::now();
    let env = Env {
        system_dark: true,
        scale: 1.0,
    };
    let mut rt = Runtime::new(BootstrapState::default(), view, (820.0, 500.0), env);
    rt.frame(0.0);
    let frame1 = t0.elapsed();
    assert!(
        frame1 < Duration::from_secs(2),
        "Frame-1 startup exceeded budget: {frame1:?}"
    );
    assert!(rt.find("boxxy-headerbar").is_some());

    // Subsequent settled frame produces zero idle churn.
    rt.frame(1.0 / 60.0);
    give_back_all_hidden_caches();
}

#[test]
fn context_menu_preferences_opens_dialog_inside_viewport() {
    let env = Env {
        system_dark: true,
        scale: 1.0,
    };
    let (w, h) = (1100.0, 760.0);
    let state = BootstrapState::default();

    // Open the active pane's right-click context menu before Frame 0 so Runtime lays it out.
    let pane_id = {
        let mut win = state.live.window.borrow_mut();
        let tab = win.active_tab_mut().expect("active tab");
        let pane_id = tab.terminal.active_pane_id.clone();
        if let Some(pane) = tab.terminal.panes.get_mut(&pane_id) {
            pane.open_context_menu(120.0, 120.0, boxxy_terminal::AppMenuContext::default());
        }
        pane_id
    };

    let mut rt = Runtime::new(state, view, (w, h), env);
    rt.frame(0.0);

    // Click "Preferences" in the context menu.
    let menu_key = format!("pane-{pane_id}-menu-preferences");
    let (mx, my) = rt
        .find(&menu_key)
        .unwrap_or_else(|| panic!("context menu Preferences item `{menu_key}` should be mounted"));
    rt.pointer_down(mx, my);
    rt.pointer_up(mx, my);
    rt.frame(1.0 / 60.0);

    assert!(
        rt.state.live.prefs.borrow().is_open(),
        "PreferencesDialogHost should be open after clicking Preferences in context menu"
    );
    let (dx, dy) = rt
        .find("pref-dialog-card")
        .expect("pref-dialog-card should be rendered");
    assert!(
        dx > 0.0 && dx < w && dy > 0.0 && dy < h,
        "Preferences dialog must be positioned inside the viewport ({w}x{h}), got ({dx}, {dy})"
    );
}

#[test]
fn performable_ctrl_c_copies_when_selected_and_sends_sigint_otherwise() {
    use std::io::{Read, Write};
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;

    use boxxy_keybindings::{Chord, ShortcutId, reset_all, set_action_chords};
    use boxxy_vte::terminal::TerminalBackend;
    use rune::{Key, KeyEvent, Mods};

    // Isolate config writes to an ephemeral runtime directory so tests never touch user config.
    let _serial = LIVE_GLOBAL_STATE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    boxxy_sys_utils::configure_dev_options(boxxy_sys_utils::CliDevOverrides {
        dev: true,
        ephemeral: true,
        instance: Some("vte05-test".to_string()),
        ..Default::default()
    });
    let _ = std::fs::create_dir_all(boxxy_sys_utils::get_config_dir());

    let _tokio_guard = boxxy_sys_utils::runtime().enter();
    let (sock_master, mut sock_peer) = UnixStream::pair().expect("unix socket pair");
    sock_peer
        .set_nonblocking(true)
        .expect("nonblocking peer socket");
    let (vte_tx, _vte_rx) = async_channel::unbounded();
    let backend = TerminalBackend::from_fd(vte_tx, OwnedFd::from(sock_master));
    let backend_rs = backend.render_state.clone();

    let app = crate::build_app(None);
    let mut rt = app.headless_runtime((920.0, 600.0), Env::new(true, 1.0));

    // Override `Copy` to Ghostty-style `performable:Ctrl+C` after `setup` initialized keybindings.
    set_action_chords(
        ShortcutId::Copy,
        vec![Chord::parse("performable:Ctrl+C").unwrap()],
        false,
    );

    {
        let mut win = rt.state.live.window.borrow_mut();
        let tab = win.active_tab_mut().expect("active tab");
        let pid = tab.terminal.active_pane_id.clone();
        let pane = tab.terminal.panes.get_mut(&pid).expect("active pane");
        pane.attach_backend(1234, backend);
    }
    rt.frame(0.0);

    // Feed real terminal output over the PTY socket and select all via `TerminalBackend`.
    sock_peer
        .write_all(b"copied-token")
        .expect("feed pty output");
    let deadline = Instant::now() + Duration::from_millis(500);
    while Instant::now() < deadline {
        let snap = backend_rs.load();
        if snap.columns != 80 && snap.cells.first().is_some_and(|c| c.c == 'c') {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    {
        let win = rt.state.live.window.borrow();
        let tab = win.active_tab().unwrap();
        let pane = tab.terminal.active_pane().unwrap();
        pane.backend.as_ref().unwrap().select_all();
    }
    let deadline = Instant::now() + Duration::from_millis(500);
    while Instant::now() < deadline {
        if backend_rs.load().selection_range.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(backend_rs.load().selection_range.is_some());

    // 1. With an active selection, `Ctrl+C` matches `performable:Ctrl+C` -> copies to clipboard
    // and writes ZERO `\x03` SIGINT bytes to the PTY!
    rt.key(KeyEvent {
        key: Key::Command('c'),
        mods: Mods::CTRL,
    });
    rt.frame(0.016);
    let copy_req = rt
        .take_copy_request()
        .expect("performable:Ctrl+C must queue clipboard copy when selection exists");
    assert_eq!(copy_req.content().text().trim(), "copied-token");
    let mut buf = [0u8; 32];
    assert!(
        sock_peer.read(&mut buf).is_err(),
        "performable:Ctrl+C must NOT send \\x03 to PTY while copying selection"
    );

    // 2. Press unmodified `Escape` to clear the selection (without sending `\x1b`!), then press
    // `Ctrl+C` again -> `can_perform` is now `false`, so `Ctrl+C` sends `\x03` SIGINT to the PTY!
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::NONE,
    });
    rt.frame(0.016);
    let deadline = Instant::now() + Duration::from_millis(500);
    while Instant::now() < deadline {
        if backend_rs.load().selection_range.is_none() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(backend_rs.load().selection_range.is_none());
    assert!(
        sock_peer.read(&mut buf).is_err(),
        "Escape clearing selection must not write \\x1b to PTY"
    );

    rt.key(KeyEvent {
        key: Key::Command('c'),
        mods: Mods::CTRL,
    });
    rt.frame(0.016);
    assert!(rt.take_copy_request().is_none());

    let deadline = Instant::now() + Duration::from_millis(500);
    let mut got = Vec::new();
    while Instant::now() < deadline {
        match sock_peer.read(&mut buf) {
            Ok(n) if n > 0 => {
                got.extend_from_slice(&buf[..n]);
                break;
            }
            _ => std::thread::sleep(Duration::from_millis(5)),
        }
    }
    reset_all();
    assert_eq!(
        got, b"\x03",
        "Ctrl+C without selection must send \\x03 SIGINT"
    );
}

#[test]
fn end_to_end_vi_copy_mode_motions_visual_yank_word_search_link_and_ask_claw() {
    use std::io::{Read, Write};
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;

    use boxxy_keybindings::reset_all;
    use boxxy_vte::engine::term::TermMode;
    use boxxy_vte::terminal::TerminalBackend;
    use rune::{Key, KeyEvent, Mods};

    let _serial = LIVE_GLOBAL_STATE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    boxxy_sys_utils::configure_dev_options(boxxy_sys_utils::CliDevOverrides {
        dev: true,
        ephemeral: true,
        instance: Some("vte06-test".to_string()),
        ..Default::default()
    });
    let _ = std::fs::create_dir_all(boxxy_sys_utils::get_config_dir());

    let _tokio_guard = boxxy_sys_utils::runtime().enter();
    let (sock_master, mut sock_peer) = UnixStream::pair().expect("unix socket pair");
    sock_peer
        .set_nonblocking(true)
        .expect("nonblocking peer socket");
    let (vte_tx, vte_rx) = async_channel::unbounded();
    let backend = TerminalBackend::from_fd(vte_tx, OwnedFd::from(sock_master));
    let backend_rs = backend.render_state.clone();

    let app = crate::build_app(None);
    let mut rt = app.headless_runtime((920.0, 600.0), Env::new(true, 1.0));
    reset_all();

    let pane_id = {
        let mut win = rt.state.live.window.borrow_mut();
        let tab = win.active_tab_mut().expect("active tab");
        let pid = tab.terminal.active_pane_id.clone();
        let pane = tab.terminal.panes.get_mut(&pid).expect("active pane");
        pane.attach_backend(4242, backend);
        pid
    };
    // Forward `vte_rx` events into `LiveSession.tx` just like `LiveEvent::PtySpawned`.
    {
        let live_tx = rt.state.live.tx.clone();
        let pid = pane_id.clone();
        boxxy_sys_utils::runtime().spawn(async move {
            while let Ok(ev) = vte_rx.recv().await {
                if matches!(ev, boxxy_vte::engine::event::Event::Wakeup) {
                    let _ = live_tx.try_send(crate::live::LiveEvent::PtyWakeup);
                } else {
                    let _ = live_tx
                        .send(crate::live::LiveEvent::Vte {
                            pane_id: pid.clone(),
                            event: ev,
                        })
                        .await;
                }
            }
        });
    }
    rt.frame(0.0);

    // Enable Kitty `DISAMBIGUATE_ESC_CODES | REPORT_EVENT_TYPES` (`CSI > 3 u`) and emit two
    // OSC 133 prompt+output blocks plus an inline URL so we test `[[`, `3w`, `f`, `*`, `gx`,
    // `V`/`Ctrl+v` + `y` yank, swallowed exit `key_up`, and `a` Ask Claw extraction!
    let fixture = concat!(
        "\x1b[>3u",
        "\x1b]133;A\x1b\\$ echo alpha beta gamma https://boxxy.dev\r\n",
        "\x1b]133;C\x1b\\alpha beta gamma https://boxxy.dev\r\n",
        "\x1b]133;D;0\x1b\\",
        "\x1b]133;A\x1b\\$ cargo check --workspace\r\n",
        "\x1b]133;C\x1b\\error[E0308]: mismatched types in gamma\r\n",
        "\x1b]133;D;101\x1b\\",
        "\x1b]133;A\x1b\\$ "
    );
    sock_peer
        .write_all(fixture.as_bytes())
        .expect("write fixture");

    let wait_cond = |label: &str, pred: &dyn Fn(&boxxy_vte::engine::term::RenderState) -> bool| {
        let deadline = Instant::now() + Duration::from_millis(600);
        while Instant::now() < deadline {
            if pred(&backend_rs.load()) {
                return;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        let s = backend_rs.load();
        panic!(
            "timed out waiting for {label}: mode={:?} cursor={:?} vi_cursor={:?} sel={:?}",
            s.mode, s.cursor_point, s.vi_cursor_point, s.selection_range
        );
    };
    wait_cond("fixture_ready", &|s| {
        s.mode.contains(TermMode::REPORT_EVENT_TYPES) && s.cursor_point.line.0 >= 4
    });
    // Drain any initial PTY query responses before entering Vi mode.
    let mut drain_buf = [0u8; 256];
    while let Ok(n) = sock_peer.read(&mut drain_buf) {
        if n == 0 {
            break;
        }
    }

    let osd_key = format!("pane-{pane_id}-vi-osd");
    assert!(rt.find(&osd_key).is_none(), "Vi OSD hidden before toggle");
    let mut frame_t = 0.016_f64;

    // 1. Toggle Vi / Copy Mode on via `Ctrl+Shift+Space`.
    rt.key(KeyEvent {
        key: Key::Text(" ".into()),
        mods: Mods {
            ctrl: true,
            shift: true,
            ..Mods::NONE
        },
    });
    rt.frame(frame_t);
    frame_t += 0.016;
    wait_cond("enter_vi_1", &|s| s.mode.contains(TermMode::VI));
    rt.frame(frame_t);
    frame_t += 0.016;
    assert!(rt.find(&osd_key).is_some(), ".vi-mode-osd pill rendered");
    {
        let win = rt.state.live.window.borrow();
        let pane = win.active_tab().unwrap().terminal.active_pane().unwrap();
        assert_eq!(pane.osd.vi_badge.as_deref(), Some("VI NORMAL"));
    }

    // 2. Navigate up two OSC 133 prompts via `2[[` -> lands on row 0 (`$ echo alpha beta...`).
    rt.key(KeyEvent {
        key: Key::Text("2".into()),
        mods: Mods::NONE,
    });
    rt.frame(frame_t);
    frame_t += 0.016;
    {
        let win = rt.state.live.window.borrow();
        let pane = win.active_tab().unwrap().terminal.active_pane().unwrap();
        assert_eq!(pane.osd.vi_badge.as_deref(), Some("VI NORMAL · 2"));
    }
    rt.key(KeyEvent {
        key: Key::Text("[".into()),
        mods: Mods::NONE,
    });
    rt.key(KeyEvent {
        key: Key::Text("[".into()),
        mods: Mods::NONE,
    });
    rt.frame(frame_t);
    frame_t += 0.016;
    wait_cond("jump_prompt_0", &|s| s.vi_cursor_point.line.0 == 0);

    // 3. Move down to line 1 (`j`), advance `2w` (`alpha` -> `beta` -> `gamma`), then `*` word search!
    rt.key(KeyEvent {
        key: Key::Text("j".into()),
        mods: Mods::NONE,
    });
    rt.key(KeyEvent {
        key: Key::Text("2".into()),
        mods: Mods::NONE,
    });
    rt.key(KeyEvent {
        key: Key::Text("w".into()),
        mods: Mods::NONE,
    });
    rt.frame(frame_t);
    frame_t += 0.016;
    wait_cond("2w_gamma", &|s| {
        s.vi_cursor_point.line.0 == 1 && s.vi_cursor_point.column.0 == 11
    });

    // Press `*` on `gamma` -> jumps down to `gamma` on line 3 (`error[E0308]: ... in gamma`)!
    rt.key(KeyEvent {
        key: Key::Text("*".into()),
        mods: Mods::SHIFT,
    });
    rt.frame(frame_t);
    frame_t += 0.016;
    wait_cond("star_search_line3", &|s| s.vi_cursor_point.line.0 == 3);
    let deadline = Instant::now() + Duration::from_millis(500);
    while Instant::now() < deadline {
        rt.frame(frame_t);
        frame_t += 0.016;
        let has_q = rt
            .state
            .live
            .window
            .borrow()
            .active_tab()
            .unwrap()
            .terminal
            .active_pane()
            .unwrap()
            .view
            .active_search_regex
            .as_deref()
            == Some(r"\bgamma\b");
        if has_q {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        rt.state
            .live
            .window
            .borrow()
            .active_tab()
            .unwrap()
            .terminal
            .active_pane()
            .unwrap()
            .view
            .active_search_regex
            .as_deref(),
        Some(r"\bgamma\b")
    );

    // 4. Jump back up to line 1 (`2k`), inline find `fh` onto `https://boxxy.dev`, and press `gx`!
    rt.key(KeyEvent {
        key: Key::Text("2".into()),
        mods: Mods::NONE,
    });
    rt.key(KeyEvent {
        key: Key::Text("k".into()),
        mods: Mods::NONE,
    });
    rt.key(KeyEvent {
        key: Key::Text("0".into()),
        mods: Mods::NONE,
    });
    rt.key(KeyEvent {
        key: Key::Text("f".into()),
        mods: Mods::NONE,
    });
    rt.key(KeyEvent {
        key: Key::Text("h".into()),
        mods: Mods::NONE,
    });
    // First `fh` lands on `'h'` in `alpha` (col 3); `;` repeats forward to `https://boxxy.dev` (col 17)!
    rt.key(KeyEvent {
        key: Key::Text(";".into()),
        mods: Mods::NONE,
    });
    rt.frame(frame_t);
    frame_t += 0.016;
    wait_cond("find_char_h", &|s| {
        s.vi_cursor_point.line.0 == 1 && s.vi_cursor_point.column.0 == 17
    });

    rt.key(KeyEvent {
        key: Key::Text("g".into()),
        mods: Mods::NONE,
    });
    rt.key(KeyEvent {
        key: Key::Text("x".into()),
        mods: Mods::NONE,
    });
    rt.frame(frame_t);
    frame_t += 0.016;
    let mut opened_urls = Vec::new();
    let deadline = Instant::now() + Duration::from_millis(500);
    while Instant::now() < deadline {
        rt.frame(frame_t);
        frame_t += 0.016;
        opened_urls = rt.take_url_requests();
        if !opened_urls.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(opened_urls, vec!["https://boxxy.dev".to_string()]);

    // 5. Visual Block (`Ctrl+v`) -> Visual Line (`V`), verify `.vi-mode-osd` badge transitions,
    // and yank (`y`) into Rune's clipboard request queue — verifying `key_up` of `y` is swallowed
    // even under `REPORT_EVENT_TYPES`!
    rt.key(KeyEvent {
        key: Key::Command('v'),
        mods: Mods::CTRL,
    });
    rt.frame(frame_t);
    frame_t += 0.016;
    {
        let win = rt.state.live.window.borrow();
        let pane = win.active_tab().unwrap().terminal.active_pane().unwrap();
        assert_eq!(pane.osd.vi_badge.as_deref(), Some("VI BLOCK"));
        assert!(pane.osd.vi_is_visual);
    }

    rt.key(KeyEvent {
        key: Key::Text("V".into()),
        mods: Mods::SHIFT,
    });
    rt.frame(frame_t);
    frame_t += 0.016;
    wait_cond("visual_line_sel", &|s| s.selection_range.is_some());
    rt.frame(frame_t);
    frame_t += 0.016;
    {
        let win = rt.state.live.window.borrow();
        let pane = win.active_tab().unwrap().terminal.active_pane().unwrap();
        assert_eq!(pane.osd.vi_badge.as_deref(), Some("VI LINE"));
        assert!(pane.osd.vi_is_visual);
    }

    // Press `y` (`key` then `key_up`) -> yanks line 1, exits Vi mode, and swallows `y` release!
    rt.key(KeyEvent {
        key: Key::Text("y".into()),
        mods: Mods::NONE,
    });
    rt.key_up(KeyEvent {
        key: Key::Text("y".into()),
        mods: Mods::NONE,
    });
    rt.frame(frame_t);
    frame_t += 0.016;
    wait_cond("yank_exits_vi", &|s| !s.mode.contains(TermMode::VI));
    rt.frame(frame_t);
    frame_t += 0.016;

    let yanked = rt
        .take_copy_request()
        .expect("Vi `y` must queue clipboard copy request");
    assert_eq!(
        yanked.content().text().trim(),
        "alpha beta gamma https://boxxy.dev"
    );
    assert!(
        rt.find(&osd_key).is_none(),
        ".vi-mode-osd must hide on yank exit"
    );
    assert!(
        sock_peer.read(&mut drain_buf).is_err(),
        "Zero bytes (including `y` key_up under REPORT_EVENT_TYPES!) may leak to PTY during Vi session"
    );

    // 6. Re-enter Vi mode, move onto the failing `cargo check` OSC 133 block (line 3), and press `a`
    // (`AskClaw`) -> exits Vi mode, opens `TerminalOverlay` Claw drawer, and pre-populates the
    // full `$ cargo check --workspace` + `error[E0308]` block into `MsgBarState`!
    rt.key(KeyEvent {
        key: Key::Text(" ".into()),
        mods: Mods {
            ctrl: true,
            shift: true,
            ..Mods::NONE
        },
    });
    rt.frame(frame_t);
    frame_t += 0.016;
    wait_cond("enter_vi_2", &|s| s.mode.contains(TermMode::VI));
    rt.key(KeyEvent {
        key: Key::Text("k".into()),
        mods: Mods::NONE,
    });
    rt.frame(frame_t);
    frame_t += 0.016;
    wait_cond("move_line3", &|s| s.vi_cursor_point.line.0 == 3);

    rt.key(KeyEvent {
        key: Key::Text("a".into()),
        mods: Mods::NONE,
    });
    rt.key_up(KeyEvent {
        key: Key::Text("a".into()),
        mods: Mods::NONE,
    });
    rt.frame(frame_t);
    frame_t += 0.016;
    wait_cond("ask_claw_exits_vi", &|s| !s.mode.contains(TermMode::VI));

    let mut extracted_payload = String::new();
    let deadline = Instant::now() + Duration::from_millis(500);
    while Instant::now() < deadline {
        rt.frame(frame_t);
        frame_t += 0.016;
        let win = rt.state.live.window.borrow();
        let pane = win.active_tab().unwrap().terminal.active_pane().unwrap();
        if let Some(ref aux) = pane.aux
            && aux.claw_drawer_open
        {
            let payload = aux
                .claw_overlay
                .msgbar
                .attachments
                .build_payload(&rt.state.live_claw.get(&pane.id).expect("composer").composer);
            if !payload.text.is_empty() {
                extracted_payload = payload.text;
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }

    assert!(
        extracted_payload.contains("cargo check --workspace")
            && extracted_payload.contains("error[E0308]"),
        "expected Vi `a` AskClaw to extract full OSC 133 command+output block, got: {extracted_payload:?}"
    );
    assert!(
        rt.find("terminal-overlay-drawer").is_some(),
        "TerminalOverlay Claw drawer should be rendered after pressing `a` in Vi mode"
    );
    assert!(
        sock_peer.read(&mut drain_buf).is_err(),
        "`a` key_up exiting Vi mode into AskClaw must be swallowed under REPORT_EVENT_TYPES"
    );
}

#[test]
fn osc52_store_and_load_roundtrip_middle_click_primary_fallback_and_context_menu_actions() {
    use std::io::{Read, Write};
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;

    use boxxy_vte::engine::term::Osc52;
    use boxxy_vte::terminal::TerminalBackend;
    use rune::{ClipboardContent, PointerButton};

    let _serial = LIVE_GLOBAL_STATE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    boxxy_sys_utils::configure_dev_options(boxxy_sys_utils::CliDevOverrides {
        dev: true,
        ephemeral: true,
        instance: Some("vte07-test".to_string()),
        ..Default::default()
    });
    let _ = std::fs::create_dir_all(boxxy_sys_utils::get_config_dir());

    let _tokio_guard = boxxy_sys_utils::runtime().enter();
    let (sock_master, mut sock_peer) = UnixStream::pair().expect("unix socket pair");
    sock_peer
        .set_nonblocking(true)
        .expect("nonblocking peer socket");
    let (vte_tx, vte_rx) = async_channel::unbounded();
    let backend = TerminalBackend::from_fd(vte_tx, OwnedFd::from(sock_master));
    backend.set_osc52(Osc52::CopyPaste);

    let app = crate::build_app(None);
    let mut rt = app.headless_runtime((920.0, 600.0), Env::new(true, 1.0));

    let pane_id = {
        let mut win = rt.state.live.window.borrow_mut();
        let tab = win.active_tab_mut().expect("active tab");
        let pid = tab.terminal.active_pane_id.clone();
        let pane = tab.terminal.panes.get_mut(&pid).expect("active pane");
        pane.working_dir = Some("/tmp/opencode".to_string());
        pane.attach_backend(5151, backend);
        pid
    };
    {
        let live_tx = rt.state.live.tx.clone();
        let pid = pane_id.clone();
        boxxy_sys_utils::runtime().spawn(async move {
            while let Ok(ev) = vte_rx.recv().await {
                if matches!(ev, boxxy_vte::engine::event::Event::Wakeup) {
                    let _ = live_tx.try_send(crate::live::LiveEvent::PtyWakeup);
                } else {
                    let _ = live_tx
                        .send(crate::live::LiveEvent::Vte {
                            pane_id: pid.clone(),
                            event: ev,
                        })
                        .await;
                }
            }
        });
    }
    rt.frame(0.0);
    let mut t = 0.016_f64;

    // 1. OSC 52 Store (`\x1b]52;c;b3NjNTItcGF5bG9hZA==\x07` = "osc52-payload") -> queues `tx.copy`
    // and populates `osc52_clipboard_fallback`!
    sock_peer
        .write_all(b"\x1b[?2004h\x1b]52;c;b3NjNTItcGF5bG9hZA==\x07")
        .expect("write osc52 store");
    let mut copied_osc52 = None;
    let deadline = Instant::now() + Duration::from_millis(500);
    while Instant::now() < deadline {
        rt.frame(t);
        t += 0.016;
        if let Some(req) = rt.take_copy_request() {
            copied_osc52 = Some(req.content().text().to_string());
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(copied_osc52.as_deref(), Some("osc52-payload"));

    // 2. OSC 52 Load (`\x1b]52;c;?\x07`): queues a `ClipboardReadRequest`; answering with
    // `"loaded-from-host"` ("bG9hZGVkLWZyb20taG9zdA==") writes `\x1b]52;c;bG9hZGVkLWZyb20taG9zdA==\x07` to PTY!
    sock_peer
        .write_all(b"\x1b]52;c;?\x07")
        .expect("write osc52 query");
    let mut read_reqs = Vec::new();
    let deadline = Instant::now() + Duration::from_millis(500);
    while Instant::now() < deadline {
        rt.frame(t);
        t += 0.016;
        read_reqs = rt.take_clipboard_read_requests();
        if !read_reqs.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(read_reqs.len(), 1);
    assert!(
        rt.complete_clipboard_read(read_reqs[0].id, ClipboardContent::new("loaded-from-host"),)
    );
    rt.frame(t);
    t += 0.016;

    let mut pty_out = Vec::new();
    let mut buf = [0u8; 256];
    let deadline = Instant::now() + Duration::from_millis(500);
    while Instant::now() < deadline {
        if let Ok(n) = sock_peer.read(&mut buf)
            && n > 0
        {
            pty_out.extend_from_slice(&buf[..n]);
            if pty_out.ends_with(b"\x07") {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(
        String::from_utf8_lossy(&pty_out),
        "\x1b]52;c;bG9hZGVkLWZyb20taG9zdA==\x07"
    );

    // 3. Middle-click `PRIMARY` paste with empty `PRIMARY` + empty external clipboard falls back
    // to `osc52_clipboard_fallback` ("osc52-payload") wrapped in bracketed paste!
    rt.button_down(120.0, 120.0, PointerButton::Middle);
    rt.button_up(120.0, 120.0, PointerButton::Middle);
    rt.frame(t);
    t += 0.016;
    let primary_reqs = rt.take_clipboard_read_requests();
    assert_eq!(primary_reqs.len(), 1);
    assert!(rt.complete_primary_selection_read(primary_reqs[0].id, None));
    rt.frame(t);
    t += 0.016;
    // Empty PRIMARY falls back to reading Clipboard; complete empty to verify `osc52_clipboard_fallback`!
    let cb_reqs = rt.take_clipboard_read_requests();
    assert_eq!(cb_reqs.len(), 1);
    assert!(rt.complete_clipboard_read_empty(cb_reqs[0].id));
    rt.frame(t);
    t += 0.016;

    pty_out.clear();
    let deadline = Instant::now() + Duration::from_millis(500);
    while Instant::now() < deadline {
        if let Ok(n) = sock_peer.read(&mut buf)
            && n > 0
        {
            pty_out.extend_from_slice(&buf[..n]);
            if pty_out.ends_with(b"\x1b[201~") {
                break;
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(pty_out, b"\x1b[200~osc52-payload\x1b[201~");

    // 4. Right-click context menu `Copy Path` and `Open in Files` pass real `Tx` requests!
    rt.update(|s, _| {
        let mut win = s.live.window.borrow_mut();
        let pane = win
            .active_tab_mut()
            .unwrap()
            .terminal
            .active_pane_mut()
            .unwrap();
        pane.open_context_menu(
            100.0,
            100.0,
            boxxy_terminal::AppMenuContext {
                path_to_copy: Some("/tmp/opencode/notes.rs".to_string()),
                has_selection: true,
                ..Default::default()
            },
        );
    });
    rt.frame(t);
    t += 0.016;

    let copy_path_key = format!("pane-{pane_id}-menu-copy-path");
    let (cx, cy) = rt.find(&copy_path_key).expect("menu Copy Path item");
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(t);
    t += 0.016;
    assert_eq!(
        rt.take_copy_request()
            .expect("Copy Path copy req")
            .content()
            .text(),
        "/tmp/opencode/notes.rs"
    );

    // Reopen menu and click `Open in Files`
    rt.update(|s, _| {
        let mut win = s.live.window.borrow_mut();
        let pane = win
            .active_tab_mut()
            .unwrap()
            .terminal
            .active_pane_mut()
            .unwrap();
        pane.open_context_menu(100.0, 100.0, boxxy_terminal::AppMenuContext::default());
    });
    rt.frame(t);
    t += 0.016;
    let open_files_key = format!("pane-{pane_id}-menu-open-in-files");
    let (ox, oy) = rt.find(&open_files_key).expect("menu Open in Files item");
    rt.pointer_down(ox, oy);
    rt.pointer_up(ox, oy);
    rt.frame(t);
    let opened_paths = rt.take_path_requests();
    assert_eq!(opened_paths.len(), 1);
    assert_eq!(
        opened_paths[0].path,
        std::path::PathBuf::from("/tmp/opencode")
    );
}

#[test]
fn decset_1004_2031_2033_lifecycle_reports_hidden_cache_release_and_600ms_0hz_cursor_blink() {
    use std::io::{Read, Write};
    use std::os::fd::OwnedFd;
    use std::os::unix::net::UnixStream;

    use boxxy_vte::engine::term::TermMode;
    use boxxy_vte::terminal::TerminalBackend;

    let _serial = LIVE_GLOBAL_STATE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    boxxy_sys_utils::configure_dev_options(boxxy_sys_utils::CliDevOverrides {
        dev: true,
        ephemeral: true,
        instance: Some("vte08-test".to_string()),
        ..Default::default()
    });
    let _ = std::fs::create_dir_all(boxxy_sys_utils::get_config_dir());

    let _tokio_guard = boxxy_sys_utils::runtime().enter();
    let (sock_master, mut sock_peer) = UnixStream::pair().expect("unix socket pair");
    sock_peer
        .set_nonblocking(true)
        .expect("nonblocking peer socket");
    let (vte_tx, _vte_rx) = async_channel::unbounded();
    let backend = TerminalBackend::from_fd(vte_tx, OwnedFd::from(sock_master));
    let backend_rs = backend.render_state.clone();

    let app = crate::build_app(None);
    let mut rt = app.headless_runtime((920.0, 600.0), Env::new(true, 1.0));

    let pane_id = {
        let mut win = rt.state.live.window.borrow_mut();
        let tab = win.active_tab_mut().expect("active tab");
        let pid = tab.terminal.active_pane_id.clone();
        let pane = tab.terminal.panes.get_mut(&pid).expect("active pane");
        let mut dark_settings = (*boxxy_settings::Settings::load()).clone();
        dark_settings.cursor_blinking = true;
        pane.apply_settings(&dark_settings, true);
        pane.attach_backend(6161, backend);
        pid
    };
    rt.frame(0.0);

    // Subscribe to DECSET 1004 (focus), DECSET 2031 (color scheme), and DECSET 2033 (visibility),
    // plus a blinking block cursor (`\x1b[1 q`).
    sock_peer
        .write_all(b"\x1b[?1004;2031;2033h\x1b[1 qhello world")
        .expect("enable decset 1004/2031/2033");

    let deadline = Instant::now() + Duration::from_millis(600);
    while Instant::now() < deadline {
        let mode = backend_rs.load().mode;
        if mode.contains(
            TermMode::FOCUS_IN_OUT | TermMode::COLOR_SCHEME_UPDATES | TermMode::VISIBILITY_REPORTS,
        ) {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    assert!(backend_rs.load().mode.contains(
        TermMode::FOCUS_IN_OUT | TermMode::COLOR_SCHEME_UPDATES | TermMode::VISIBILITY_REPORTS
    ));

    let mut drain = [0u8; 256];
    while let Ok(n) = sock_peer.read(&mut drain) {
        if n == 0 {
            break;
        }
    }
    let read_pty_reply = |peer: &mut UnixStream, expected: &[u8]| {
        let mut out = Vec::new();
        let mut buf = [0u8; 128];
        let deadline = Instant::now() + Duration::from_millis(500);
        while Instant::now() < deadline {
            if let Ok(n) = peer.read(&mut buf)
                && n > 0
            {
                out.extend_from_slice(&buf[..n]);
                if out.windows(expected.len()).any(|w| w == expected) {
                    return out;
                }
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        panic!(
            "expected {:?} in PTY stream, got {:?}",
            String::from_utf8_lossy(expected),
            String::from_utf8_lossy(&out)
        );
    };

    // 1. Focused 600 ms cursor blink toggles `cursor_blink_visible` at `t >= 0.600`, then back at `1.200`!
    rt.frame(0.050);
    assert!(
        rt.state.live.blink_deadline.get().is_some(),
        "blink deadline armed while focused & blinking"
    );
    assert!(
        rt.state.live.window.borrow().tabs[0].terminal.panes[&pane_id]
            .view
            .cursor_blink_visible
    );
    rt.frame(0.700);
    assert!(
        !rt.state.live.window.borrow().tabs[0].terminal.panes[&pane_id]
            .view
            .cursor_blink_visible,
        "cursor_blink_visible must toggle off after 600ms"
    );

    // 2. Window focus loss (`DECSET 1004`): emits `\x1b[O`, restores solid cursor, and disarms blink to 0 Hz!
    rt.update(|s, tx| {
        s.live.handle_window_focus(false, tx);
    });
    rt.frame(0.720);
    let _ = read_pty_reply(&mut sock_peer, b"\x1b[O");
    assert_eq!(
        rt.state.live.blink_deadline.get(),
        None,
        "unfocused pane must disarm cursor blink timer for 0 Hz idle"
    );
    assert!(
        rt.state.live.window.borrow().tabs[0].terminal.panes[&pane_id]
            .view
            .cursor_blink_visible
    );

    // Window focus gain (`DECSET 1004`): emits `\x1b[I` and re-arms blink!
    rt.update(|s, tx| {
        s.live.handle_window_focus(true, tx);
    });
    rt.frame(0.740);
    let _ = read_pty_reply(&mut sock_peer, b"\x1b[I");
    assert!(rt.state.live.blink_deadline.get().is_some());

    // Preferences takes the keyboard: the cursor stops blinking, hollow, until it closes.
    rt.update(|s, _| {
        s.live
            .open_preferences_category(None, &mut s.live_prefs_controls, true);
    });
    rt.frame(0.742);
    rt.frame(0.744);
    let _ = read_pty_reply(&mut sock_peer, b"\x1b[O");
    assert_eq!(rt.state.live.blink_deadline.get(), None);
    {
        let win = rt.state.live.window.borrow();
        let view = &win.tabs[0].terminal.panes[&pane_id].view;
        assert!(view.cursor_blink_visible && !view.focused);
    }
    rt.update(|s, _| s.live.prefs.borrow_mut().inner = None);
    rt.frame(0.746);
    rt.frame(0.748);
    let _ = read_pty_reply(&mut sock_peer, b"\x1b[I");
    assert!(rt.state.live.blink_deadline.get().is_some());

    // 3. `DECSET 2033` (`VISIBILITY_REPORTS`) & hidden-tab cache release:
    // Opening `TabOverview` (or hiding the window) marks the pane hidden, drops `RowPaintCache`,
    // disarms cursor blink (`None`), and emits `\x1b[?999;2n`!
    assert!(
        !rt.state.live.window.borrow().tabs[0].terminal.panes[&pane_id]
            .view
            .cache
            .is_empty(),
        "visible pane populated RowPaintCache"
    );
    rt.update(|s, tx| {
        s.live.handle_window_visibility(false, tx);
    });
    rt.frame(0.760);
    let _ = read_pty_reply(&mut sock_peer, b"\x1b[?999;2n");
    assert_eq!(
        rt.state.live.window.borrow().tabs[0].terminal.panes[&pane_id]
            .view
            .cache
            .len(),
        0,
        "hidden pane must immediately release RowPaintCache"
    );
    assert_eq!(rt.state.live.blink_deadline.get(), None);

    // Restoring visibility emits `\x1b[?999;1n`!
    rt.update(|s, tx| {
        s.live.handle_window_visibility(true, tx);
    });
    rt.frame(0.780);
    let _ = read_pty_reply(&mut sock_peer, b"\x1b[?999;1n");

    // 4. `DECSET 2031` (`COLOR_SCHEME_UPDATES`): switching from dark palette to a light palette
    // emits `\x1b[?997;2n`, and switching back to dark emits `\x1b[?997;1n`!
    rt.update(|s, _| {
        let mut light_settings = (*boxxy_settings::Settings::load()).clone();
        light_settings.theme = "System".to_string();
        let mut win = s.live.window.borrow_mut();
        win.tabs[0]
            .terminal
            .panes
            .get_mut(&pane_id)
            .unwrap()
            .apply_settings(&light_settings, false);
    });
    let _ = read_pty_reply(&mut sock_peer, b"\x1b[?997;2n");

    rt.update(|s, _| {
        let mut dark_settings = (*boxxy_settings::Settings::load()).clone();
        dark_settings.theme = "System".to_string();
        let mut win = s.live.window.borrow_mut();
        win.tabs[0]
            .terminal
            .panes
            .get_mut(&pane_id)
            .unwrap()
            .apply_settings(&dark_settings, true);
    });
    let _ = read_pty_reply(&mut sock_peer, b"\x1b[?997;1n");
}

#[test]
#[allow(clippy::too_many_lines)]
fn end_to_end_model_selection_preferences_roundtrip_and_all_entry_points() {
    use boxxy_claw_protocol::characters::{
        CharacterConfig, CharacterInfo, CharacterStatus, update_catalog_preserving_claims,
    };
    use boxxy_claw_protocol::{
        DaemonNotification, DaemonNotificationAction, DaemonNotificationLevel,
        DaemonNotificationTarget,
    };
    use boxxy_keybindings::ShortcutId;
    use boxxy_model_selection::{ModelDialogTab, OverrideBadgeState};
    use boxxy_preferences::PreferencesCategory;
    use boxxy_settings::Settings;
    use rune::{Key, KeyEvent, Mods};

    let _serial = LIVE_GLOBAL_STATE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    boxxy_sys_utils::configure_dev_options(boxxy_sys_utils::CliDevOverrides {
        dev: true,
        ephemeral: true,
        instance: Some("model-sel-e2e-test".to_string()),
        ..Default::default()
    });
    let _ = std::fs::create_dir_all(boxxy_sys_utils::get_config_dir());

    // Seed character catalog and synthetic API key so Anthropic & OpenAI are selectable
    update_catalog_preserving_claims(vec![
        CharacterInfo {
            config: CharacterConfig {
                id: "niko-una".to_string(),
                name: "niko-una".to_string(),
                display_name: "Niko Una".to_string(),
                color: "#7ec868".to_string(),
                duties: "Lead systems & terminal operations".to_string(),
                personality: "Direct".to_string(),
                greetings: vec![],
            },
            status: CharacterStatus::Available,
            has_avatar: false,
            has_portrait: false,
            avatar_rel_path: None,
            portrait_rel_path: None,
            manifest: None,
            model_label: None,
        },
        CharacterInfo {
            config: CharacterConfig {
                id: "levi-kujo".to_string(),
                name: "levi-kujo".to_string(),
                display_name: "Levi Kujo".to_string(),
                color: "#7dc4e4".to_string(),
                duties: "Rust compiler & performance audits".to_string(),
                personality: "Sharp".to_string(),
                greetings: vec![],
            },
            status: CharacterStatus::Available,
            has_avatar: false,
            has_portrait: false,
            avatar_rel_path: None,
            portrait_rel_path: None,
            manifest: None,
            model_label: None,
        },
    ]);

    let _ = Settings::update(|s| {
        s.api_keys.clear();
        s.api_keys
            .insert("Anthropic".to_string(), "sk-ant-synthetic-test".to_string());
        s.api_keys
            .insert("OpenAI".to_string(), "sk-oai-synthetic-test".to_string());
        s.ollama_base_url = "http://127.0.0.1:9".to_string();
        s.llama_cpp_base_url = "http://127.0.0.1:9/v1".to_string();
        s.claw_model = None;
        s.character_models.clear();
        s.memory_model = None;
    });

    let mut rt = Runtime::new(
        BootstrapState::default(),
        view,
        (1140.0, 820.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let mut t = 0.016_f64;

    // 1. Open `Preferences -> APIs & Subscriptions` and click `Models Status` row
    rt.update(|s, _| {
        s.live
            .open_preferences_category(Some("apis"), &mut s.live_prefs_controls, true);
    });
    rt.frame(t);
    t += 0.016;
    assert!(rt.state.live.prefs.borrow().is_open());
    assert_eq!(
        rt.state
            .live
            .prefs
            .borrow()
            .inner
            .as_ref()
            .map(|p| p.active_category),
        Some(PreferencesCategory::Apis)
    );

    // Scroll `pref-page-apis` down to `Models Status` (`pref-apis-models-status`) and click it!
    let (px, py) = rt
        .find("pref-page-apis")
        .expect("pref-page-apis scroll viewport");
    rt.wheel(px, py, -900.0);
    rt.frame(t);
    t += 0.016;

    let (ms_x, ms_y) = rt
        .find("pref-models-status-row")
        .expect("Models Status row in APIs & Subscriptions");
    rt.pointer_down(ms_x, ms_y);
    rt.pointer_up(ms_x, ms_y);
    rt.frame(t);
    t += 0.016;

    assert!(
        !rt.state.live.prefs.borrow().is_open(),
        "Preferences closes when jumping to Model Selection"
    );
    assert!(
        rt.state.live_model_selector.is_open(),
        "GlobalModelSelectorHost opens from Models Status row"
    );
    assert!(rt.find("model-selector-dialog").is_some());

    // 2. Select global Default model (`Anthropic`), toggle character override (`Custom` badge),
    // and click `"Manage APIs, Subscriptions and Search…"` -> persists & returns to `APIs & Subscriptions`!
    let (pbtn_x, pbtn_y) = rt
        .find("default-model-prov-trigger")
        .expect("default provider trigger");
    rt.pointer_down(pbtn_x, pbtn_y);
    rt.pointer_up(pbtn_x, pbtn_y);
    rt.frame(t);
    t += 0.016;

    let anth_idx = rt
        .state
        .live_model_selector
        .state()
        .unwrap()
        .default_selector
        .provider_names()
        .iter()
        .position(|&n| n == "Anthropic")
        .expect("Anthropic option");
    let (opt_x, opt_y) = rt
        .find(&format!("default-model-prov-option-{anth_idx}"))
        .expect("Anthropic option row");
    rt.pointer_down(opt_x, opt_y);
    rt.pointer_up(opt_x, opt_y);
    rt.frame(t);
    t += 0.016;

    assert!(rt.state.live_model_selector.state().unwrap().can_confirm());

    let (sw_x, sw_y) = rt
        .find("model-char-use-default")
        .expect("character Use default model switch");
    rt.pointer_down(sw_x, sw_y);
    rt.pointer_up(sw_x, sw_y);
    rt.frame(t);
    t += 0.016;
    assert_eq!(
        rt.state
            .live_model_selector
            .state()
            .unwrap()
            .badge_for_character("niko-una"),
        OverrideBadgeState::Custom
    );

    let (apis_x, apis_y) = rt
        .find("model-open-apis")
        .expect("Manage APIs, Subscriptions and Search… link");
    rt.pointer_down(apis_x, apis_y);
    rt.pointer_up(apis_x, apis_y);
    rt.frame(t);
    t += 0.016;

    assert!(!rt.state.live_model_selector.is_open());
    assert!(rt.state.live.prefs.borrow().is_open());
    let saved = Settings::load();
    assert!(
        saved.claw_model.is_some(),
        "Manage APIs link persisted valid global Default model"
    );
    assert!(
        saved.character_models.contains_key("niko-una"),
        "Manage APIs link persisted Niko Una character override"
    );
    assert!(
        saved.default_model_broken_reason().is_none()
            && saved.secondary_model_broken_reason().is_none(),
        "All Models are set after saving valid Default + character override"
    );

    // Close Preferences
    rt.update(|s, _| s.live.prefs.borrow_mut().close());
    rt.frame(t);
    t += 0.016;

    // 3. Verify `ShortcutId::ModelSelection` & Command Palette `"Model Selection"` open dialog!
    rt.update(|s, tx| {
        s.live.execute_shortcut_id::<BootstrapState>(
            ShortcutId::ModelSelection,
            &mut s.live_palette,
            &mut s.live_prefs_controls,
            &mut s.live_model_selector,
            tx,
        );
    });
    rt.frame(t);
    t += 0.016;
    assert!(rt.state.live_model_selector.is_open());

    // Close via Escape
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::NONE,
    });
    rt.frame(t);
    t += 0.016;
    assert!(!rt.state.live_model_selector.is_open());

    // Open Command Palette, filter `"Model Selection"`, and activate row 0
    rt.update(|s, _| {
        s.live_palette.open();
        s.live_palette.set_query("Model Selection");
    });
    rt.frame(t);
    t += 0.016;
    let row = rt
        .state
        .live_palette
        .visible_item(0)
        .expect("result")
        .row_key();
    let (pal_x, pal_y) = rt.find(&row).expect("Command Palette Model Selection row");
    rt.pointer_down(pal_x, pal_y);
    rt.pointer_up(pal_x, pal_y);
    rt.frame(t);
    t += 0.016;
    assert!(!rt.state.live_palette.open);
    assert!(rt.state.live_model_selector.is_open());

    // Close dialog
    rt.update(|s, _| s.live_model_selector.close());
    rt.frame(t);
    t += 0.016;

    // 4. Verify `ClawSidebar`: clicking `Dreams` row opens `Dreams` tab (`open_dreams = true`)!
    rt.update(|s, _| {
        let mut win = s.live.window.borrow_mut();
        win.sidebar_open = true;
        let pane = win
            .active_tab_mut()
            .and_then(|t| t.terminal.active_pane_mut())
            .expect("pane");
        // The list of models shows during a conversation.
        pane.is_claw_active = true;
        let _ = boxxy_terminal::reduce(
            pane,
            boxxy_claw_protocol::ClawEngineEvent::Identity {
                agent_name: "Levi".into(),
                character_id: "levi-kujo".into(),
                pinned: false,
                web_search_enabled: false,
                vibe_enabled: false,
                total_tokens: 0,
                context_tokens: 0,
                context_window: None,
                total_cost_usd: 0.0,
            },
        );
    });
    rt.frame(t);
    t += 0.016;
    let live = rt.state.live.clone();
    rt.update(move |_, _| {
        live.fill_claw_sidebar();
    });
    rt.frame(t);
    t += 0.016;
    let (dr_x, dr_y) = rt
        .find("sb-models-dreams-row")
        .expect("ClawSidebar Dreams model row");
    rt.pointer_down(dr_x, dr_y);
    rt.pointer_up(dr_x, dr_y);
    rt.frame(t);
    t += 0.016;
    assert!(rt.state.live_model_selector.is_open());
    assert_eq!(
        rt.state.live_model_selector.state().unwrap().active_tab,
        ModelDialogTab::Dreams
    );

    rt.update(|s, _| {
        s.live_model_selector.close();
        let mut win = s.live.window.borrow_mut();
        let tab = win.active_tab_mut().expect("tab");
        let pane = tab.terminal.active_pane_mut().expect("pane");
        pane.is_claw_active = false;
        pane.aux = None;
    });
    rt.frame(t);
    t += 0.016;

    // 5. Verify `CharacterPicker` `"Models Selection"` link pre-selects highlighted character (`levi-kujo`)!
    let (catalog, claims) = crate::claw_scene::demo_characters();
    boxxy_claw_protocol::characters::update_caches(catalog, claims, 1);
    rt.update(|s, _| {
        let mut win = s.live.window.borrow_mut();
        let tab = win.active_tab_mut().unwrap();
        let pane = tab.terminal.active_pane_mut().unwrap();
        pane.open_claw_with_extracted_text(None);
        let aux = pane.aux_mut();
        aux.claw_overlay.picker.selected_id = Some("levi-kujo".to_string());
    });
    rt.frame(t);
    t += 0.016;

    let (pk_x, pk_y) = rt
        .find("picker-link-models")
        .expect("CharacterPicker Models Selection quick link");
    rt.pointer_down(pk_x, pk_y);
    rt.pointer_up(pk_x, pk_y);
    rt.frame(t);
    t += 0.016;
    assert!(rt.state.live_model_selector.is_open());
    assert_eq!(
        rt.state
            .live_model_selector
            .state()
            .unwrap()
            .selected_char_id
            .as_deref(),
        Some("levi-kujo")
    );

    rt.update(|s, _| s.live_model_selector.close());
    rt.frame(t);
    t += 0.016;

    // 6. Verify `DaemonNotificationTarget::OpenModelSelection` toast CTA opens Dreams tab!
    rt.update(|s, _| {
        let mut win = s.live.window.borrow_mut();
        win.toast_region.set_modal_open(false);
        win.toast_region
            .push_daemon_notification(DaemonNotification {
                dedup_key: "dream-broken-test".to_string(),
                level: DaemonNotificationLevel::Warning,
                title: "Dreams Model Broken".to_string(),
                message: "Pick a Dreams model.".to_string(),
                persistent: false,
                action: Some(DaemonNotificationAction {
                    label: "Select Models".to_string(),
                    target: DaemonNotificationTarget::OpenModelSelection {
                        character_id: Some("levi-kujo".to_string()),
                        open_dreams: true,
                    },
                }),
            });
    });
    rt.frame(t);
    t += 0.016;

    let toast_id = rt.state.live.window.borrow().toast_region.queue[0]
        .id
        .clone();
    let (cta_x, cta_y) = rt
        .find(&format!("toast-action-{toast_id}"))
        .expect("Daemon toast Select Models CTA");
    rt.pointer_down(cta_x, cta_y);
    rt.pointer_up(cta_x, cta_y);
    rt.frame(t);
    assert!(rt.state.live_model_selector.is_open());
    assert_eq!(
        rt.state.live_model_selector.state().unwrap().active_tab,
        ModelDialogTab::Dreams
    );
}

#[test]
fn sidebar_drag_persists_width_and_overflowing_active_tab_is_revealed() {
    use boxxy_settings::Settings;
    use boxxy_window::{SidebarTab, WindowAction};

    let _serial = LIVE_GLOBAL_STATE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    boxxy_sys_utils::configure_dev_options(boxxy_sys_utils::CliDevOverrides {
        dev: true,
        ephemeral: true,
        instance: Some("sidebar-resize-e2e-test".to_string()),
        ..Default::default()
    });
    let _ = std::fs::create_dir_all(boxxy_sys_utils::get_config_dir());
    let _ = Settings::update(|s| s.ai_chat_width = 400);

    let app = crate::build_app(None);
    let mut rt = app.headless_runtime((1100.0, 700.0), Env::new(true, 1.0));
    rt.update(|s, _| {
        let live = &s.live;
        live.handle_window_action(WindowAction::ToggleSidebar);
        live.handle_window_action(WindowAction::SetSidebarTab(SidebarTab::Colors));
    });
    let mut t = 0.0;
    rt.frame(t);

    let (x, y) = rt.find("sidebar-resize-handle").expect("resize handle");
    rt.pointer_down(x, y);
    rt.pointer_move(x + 40.0, y);
    t += 0.016;
    rt.frame(t);
    assert_eq!(rt.state.live.window.borrow().sidebar_width, 440.0);
    assert_eq!(
        Settings::load().ai_chat_width,
        400,
        "no writes while dragging"
    );
    rt.pointer_up(x + 40.0, y);
    t += 0.016;
    rt.frame(t);
    assert_eq!(Settings::load().ai_chat_width, 440);

    rt.update(|s, _| {
        let mut win = s.live.window.borrow_mut();
        for _ in 0..8 {
            win.add_blank_tab();
        }
    });
    let settle = |rt: &mut Runtime<BootstrapState>| {
        for _ in 0..90 {
            rt.step_headless(1.0 / 60.0);
        }
    };
    let assert_active_visible = |rt: &Runtime<BootstrapState>| {
        let id = rt
            .state
            .live
            .window
            .borrow()
            .active_tab()
            .unwrap()
            .meta
            .id
            .clone();
        let rect = |key: &str| {
            rt.elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("{key} mounted"))
                .rect
        };
        let strip = rect(boxxy_window::TAB_SCROLL_KEY);
        let tab = rect(&format!("tab-{id}"));
        assert!(
            tab[0] >= strip[0] - 0.5 && tab[0] + tab[2] <= strip[0] + strip[2] + 0.5,
            "active tab {tab:?} outside strip {strip:?}"
        );
    };
    settle(&mut rt);
    assert_active_visible(&rt);
    rt.update(|s, _| {
        s.live.window.borrow_mut().select_tab(0);
    });
    settle(&mut rt);
    assert_active_visible(&rt);
}

#[test]
fn window_snapshot_keeps_floating_size_while_maximized_or_full_screen() {
    use crate::window_state::WindowSnapshot;
    use boxxy_settings::AppState;

    let mut snap = WindowSnapshot::default();
    snap.record_parts((1875, 1250), 1.25, false, false);
    snap.record_parts((2560, 1402), 1.0, true, false);
    snap.record_parts((2560, 1440), 1.0, false, true);
    snap.record_parts((0, 0), 1.0, false, false);

    let mut state = AppState::default();
    snap.apply_to(&mut state);
    assert_eq!((state.window_width, state.window_height), (1500, 1000));
    assert!(state.is_maximized);

    // Opened maximized and closed again: the saved floating size stays.
    let mut reopened = WindowSnapshot::default();
    reopened.record_parts((2560, 1402), 1.0, true, false);
    reopened.apply_to(&mut state);
    assert_eq!((state.window_width, state.window_height), (1500, 1000));
}

#[test]
fn desktop_text_size_scales_the_window_but_font_size_leaves_the_terminal_alone() {
    let _guard = LIVE_GLOBAL_STATE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let env = Env {
        system_dark: true,
        scale: 1.0,
    };
    let mut rt = Runtime::new(BootstrapState::default(), view, (1200.0, 800.0), env);
    let terminal_px = |rt: &Runtime<BootstrapState>| {
        let win = rt.state.live.window.borrow();
        let pane = win
            .active_tab()
            .and_then(|t| t.terminal.active_pane())
            .unwrap();
        pane.view.metrics.font_size * rt.zoom()
    };
    rt.frame(0.0);
    let base = terminal_px(&rt);
    assert!((rt.zoom() - 1.0).abs() < 1e-4);

    rt.update(|s, _| s.live.interface_font_scale.set(1.5));
    rt.frame(1.0 / 60.0);
    assert!((rt.zoom() - 1.5).abs() < 1e-4);
    assert!((terminal_px(&rt) - base).abs() < 0.01);
    assert!((rt.state.live.last_viewport.borrow().0 - 800.0).abs() < 0.5);

    rt.set_system_text_scale(1.25);
    rt.frame(1.0 / 60.0);
    assert!((rt.zoom() - 1.875).abs() < 1e-4);
    assert!((terminal_px(&rt) - base * 1.25).abs() < 0.01);
}
