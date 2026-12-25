//! The right-click menu over the terminal, the Claw drawer and the sidebar, and how dialogs open.

use boxxy_store::StoreOpenRequest;
use boxxy_window::WindowAction;
use rune::PointerButton;

use super::*;

const SIZE: (f32, f32) = (920.0, 600.0);

impl Harness {
    fn right_click(&mut self, x: f32, y: f32) {
        self.rt.button_down(x, y, PointerButton::Secondary);
        self.rt.button_up(x, y, PointerButton::Secondary);
        self.frame();
    }

    /// The open menu's key prefix, frame and opacity.
    fn menu(&self) -> Option<(String, [f32; 4], f32)> {
        self.rt.elements().into_iter().find_map(|e| {
            let key = e.key.as_deref()?.strip_suffix("-menu-popover")?.to_string();
            Some((key, e.rect, e.opacity))
        })
    }

    fn has_item(&self, item: &str) -> bool {
        let (prefix, ..) = self.menu().expect("menu");
        self.rt.find(&format!("{prefix}-menu-{item}")).is_some()
    }

    fn element(&self, key: &str) -> Option<([f32; 4], f32)> {
        let e = self
            .rt
            .elements()
            .into_iter()
            .find(|e| e.key.as_deref() == Some(key))?;
        Some((e.rect, e.opacity))
    }
}

#[test]
fn it_opens_whole_and_at_once_wherever_the_terminal_is_clicked() {
    let _serial = serial();
    let mut h = Harness::with_size("menu-edges", SIZE);
    for x in [30.0, 460.0, 700.0, 910.0] {
        for y in [70.0, 300.0, 450.0, 565.0] {
            h.right_click(x, y);
            let (_, [mx, my, mw, mh], opacity) = h.menu().unwrap_or_else(|| panic!("at {x}, {y}"));
            assert_eq!(opacity, 1.0);
            assert!(
                mx >= 7.9 && my >= 7.9 && mx + mw <= SIZE.0 - 7.9 && my + mh <= SIZE.1 - 7.9,
                "at {x}, {y}: {:?}",
                [mx, my, mw, mh]
            );
            h.key(Key::Escape, PLAIN);
            assert!(h.menu().is_none(), "Escape closes it at once");
        }
    }
    h.assert_pty_silent();
}

#[test]
fn it_scrolls_in_a_window_shorter_than_the_menu() {
    let _serial = serial();
    let mut h = Harness::with_size("menu-short", (420.0, 260.0));
    h.right_click(200.0, 150.0);
    let (prefix, [x, y, w, height], _) = h.menu().expect("menu");
    assert!(
        x >= 7.9 && y >= 7.9 && x + w <= 412.1 && y + height <= 252.1,
        "{y} {height}"
    );
    let last = format!("{prefix}-menu-preferences");
    h.rt.wheel(x + 50.0, y + 50.0, -400.0);
    h.wait(0.5);
    let ([_, item_y, _, item_h], _) = h.element(&last).expect("last item");
    assert!(
        item_y + item_h <= y + height,
        "{item_y} is still below the menu"
    );
}

#[test]
fn a_right_click_outside_only_closes_it() {
    let _serial = serial();
    let mut h = Harness::with_size("menu-outside", SIZE);
    h.right_click(100.0, 100.0);
    assert!(h.menu().is_some());
    h.right_click(700.0, 500.0);
    assert!(h.menu().is_none());
    h.right_click(700.0, 500.0);
    assert!(h.menu().is_some(), "the next one opens it again");
    h.rt.pointer_down(100.0, 100.0);
    h.rt.pointer_up(100.0, 100.0);
    h.frame();
    assert!(h.menu().is_none());
}

#[test]
fn it_opens_on_the_press_and_stays_whatever_happens_before_the_release() {
    let _serial = serial();
    let mut h = Harness::with_size("menu-press", SIZE);
    let interruptions: [fn(&mut Harness); 4] = [
        |_| {},
        |h| {
            h.rt.window_focus(false);
            h.frame();
            h.rt.window_focus(true);
        },
        |h| h.rt.pointer_move(340.0, 330.0),
        |h| {
            h.rt.update(|s, _| s.live.window.borrow_mut().sidebar_open = true);
            h.wait(0.5);
        },
    ];
    for (i, interrupt) in interruptions.into_iter().enumerate() {
        h.rt.button_down(300.0, 300.0, PointerButton::Secondary);
        h.frame();
        let opened = h.menu().expect("open while the button is down");
        interrupt(&mut h);
        h.frame();
        h.rt.button_up(340.0, 330.0, PointerButton::Secondary);
        h.wait(0.1);
        assert_eq!(h.menu(), Some(opened), "interruption {i}");
        h.key(Key::Escape, PLAIN);
        assert!(h.menu().is_none());
    }
    h.assert_pty_silent();
}

#[test]
fn a_right_click_for_a_full_screen_program_still_shows_which_pane_is_active() {
    let _serial = serial();
    let mut h = Harness::with_size("menu-mouse-mode", SIZE);
    let first = h.pane_id();
    h.rt.update(|s, _| {
        let mut win = s.live.window.borrow_mut();
        let tab = win.active_tab_mut().expect("tab");
        let pane = boxxy_terminal::PaneState::new_blank("other");
        tab.terminal.split_active(Direction::Right, pane);
        let mut program = boxxy_vte::terminal::HeadlessTerminal::new(40, 8);
        program.feed(b"\x1b[?1000;1006h");
        let state = std::sync::Arc::new(program.render_state());
        let pane = tab.terminal.panes.get_mut(&first).expect("pane");
        pane.backend = None;
        pane.view.render_state = std::sync::Arc::new(state.into());
    });
    h.wait(0.5);
    let shade = |h: &Harness| h.rt.find(&format!("pane-{}-dim", h.pane_id())).is_some();
    let old = h.pane_id();
    assert_eq!(old, "other");
    h.right_click(100.0, 300.0);
    h.wait(0.5);
    assert_ne!(h.pane_id(), old);
    assert!(h.menu().is_none(), "the program gets the click");
    assert!(!shade(&h), "the active pane is not shaded");
    assert!(h.rt.find("pane-other-dim").is_some());
}

#[test]
fn the_drawer_and_sidebar_offer_only_what_applies_there() {
    let _serial = serial();
    let mut h = Harness::with_size("menu-surfaces", SIZE);
    h.right_click(400.0, 300.0);
    assert!(h.has_item("paste") && h.has_item("open-in-files"));
    h.key(Key::Escape, PLAIN);

    h.open_drawer();
    h.wait(0.5);
    let key = format!("pane-{}-claw-pos", h.pane_id());
    let ([x, y, w, _], _) = h.element(&key).expect("drawer");
    h.right_click(x + w - 30.0, y + 60.0);
    assert!(!h.has_item("paste"));
    for item in ["open-in-files", "command-palette", "preferences"] {
        assert!(h.has_item(item), "{item}");
    }
    h.rt.click(&format!("{}-menu-preferences", h.menu().expect("menu").0));
    h.frame();
    assert!(h.menu().is_none());
    assert!(h.rt.find("pref-dialog-card").is_some());
    h.key(Key::Escape, PLAIN);
    h.wait(0.5);

    h.rt.update(|s, _| {
        let mut win = s.live.window.borrow_mut();
        win.sidebar_open = true;
        win.sidebar_tab = SidebarTab::Colors;
    });
    h.wait(0.5);
    h.right_click(200.0, 560.0);
    assert!(!h.has_item("paste") && !h.has_item("open-in-files"));
    assert!(h.has_item("command-palette") && h.has_item("preferences"));
}

#[test]
fn dialogs_zoom_in_over_a_dimmed_window_and_zoom_out() {
    let _serial = serial();
    let mut h = Harness::with_size("dialog-motion", SIZE);
    h.key(Key::Text(",".into()), CTRL);
    let (first, _) = h.element("pref-dialog-card").expect("dialog");
    h.wait(0.6);
    let (full, _) = h.element("pref-dialog-card").expect("dialog");
    assert!(first[2] < full[2] * 0.95, "{first:?} grows to {full:?}");
    let (scrim, opacity) = h.element("dialog-scrim").expect("dimming");
    assert_eq!(opacity, 1.0);
    assert!(scrim[0] <= 0.0 && scrim[2] >= SIZE.0);

    h.key(Key::Escape, PLAIN);
    h.wait(0.3);
    assert!(h.element("pref-dialog-card").is_none());
    assert!(!h.rt.frame(0.016), "nothing moves afterwards");
}

#[test]
fn glass_dialogs_blur_the_window_from_their_first_frame() {
    let _serial = serial();
    let set_style = |style| {
        let _ = boxxy_settings::Settings::update(|s| s.interface_style = style);
    };
    // What opens these is a press, whose changes animate.
    type Open = fn(&mut Harness);
    let dialogs: [(&str, Open); 5] = [
        ("pref-dialog-card", |h| h.key(Key::Text(",".into()), CTRL)),
        ("pref-confirm-reset-everything-modal", |h| {
            h.key(Key::Text(",".into()), CTRL);
            h.wait(0.6);
            h.rt.update(|s, tx| {
                tx.animated();
                let mut prefs = s.live.prefs.borrow_mut();
                prefs.inner.as_mut().expect("open").confirm_reset_everything = true;
            });
        }),
        ("model-selector-dialog", |h| {
            h.rt.update(|s, tx| {
                tx.animated();
                let live = s.live.clone();
                live.open_model_selection(&mut s.live_model_selector, None, false);
            });
        }),
        ("boxxy-store-dialog", |h| {
            h.rt.update(|s, tx| {
                tx.animated();
                s.live
                    .handle_window_action(WindowAction::OpenStore(StoreOpenRequest::Default));
            });
        }),
        ("bm-editor", |h| {
            h.rt.update(|s, tx| {
                tx.animated();
                let live = s.live.clone();
                live.open_bookmark_editor(&mut s.live_bookmark_editor, None, tx);
            });
        }),
    ];
    for (card, open) in dialogs {
        let mut h = Harness::with_size("dialog-glass", (1200.0, 800.0));
        set_style(boxxy_settings::InterfaceStyle::Glass);
        h.wait(0.1);
        open(&mut h);
        let mut fades = false;
        for frame in 0..40 {
            h.frame();
            let elements = h.rt.elements();
            let Some(dialog) = elements.iter().find(|e| e.key.as_deref() == Some(card)) else {
                assert_eq!(frame, 0, "{card} is open");
                continue;
            };
            assert!(dialog.backdrop_blur > 0.0, "{card}");
            fades |= dialog.opacity < 0.9;
            let mut above = dialog.parent;
            while let Some(parent) = above.map(|i| &elements[i]) {
                assert_eq!(
                    parent.opacity, 1.0,
                    "{card} can't blur past {} in frame {frame}",
                    parent.path
                );
                above = parent.parent;
            }
        }
        assert!(fades, "{card} fades in itself");
    }
    set_style(boxxy_settings::InterfaceStyle::Theme);
}

#[test]
fn the_window_behind_a_dialog_takes_no_mouse_input() {
    let _serial = serial();
    for (dialog, card) in [
        ("preferences", "pref-dialog-card"),
        ("models", "model-selector-dialog"),
    ] {
        let mut h = Harness::with_size("dialog-behind", (1400.0, 800.0));
        h.rt.state.live.window.borrow_mut().pty_persistence = false;
        let ([x, y, w, height], _) = h.element("win-close").expect("close button");
        let close = (x + w / 2.0, y + height / 2.0);
        h.rt.pointer_move(60.0, 400.0);
        h.frame();
        let over_terminal = h.rt.cursor();
        h.rt.update(|s, _| {
            let live = s.live.clone();
            if dialog == "preferences" {
                live.open_preferences_category(Some("themes"), &mut s.live_prefs_controls, true);
            } else {
                live.open_model_selection(&mut s.live_model_selector, None, false);
            }
        });
        h.wait(0.6);
        assert!(h.element(card).is_some(), "{dialog}");

        h.right_click(60.0, 400.0);
        assert!(h.menu().is_none(), "{dialog}: context menu");

        h.rt.pointer_move(61.0, 401.0);
        h.frame();
        assert_ne!(h.rt.cursor(), over_terminal, "{dialog}: hover");

        if dialog == "preferences" {
            h.rt.pointer_down(60.0, 400.0);
            h.rt.pointer_move(150.0, 500.0);
            h.frame();
            h.rt.pointer_up(150.0, 500.0);
            h.frame();
            let selected = {
                let win = h.rt.state.live.window.borrow();
                let pane = win.pane(&h.pane_id()).expect("pane");
                pane.has_copyable_selection()
            };
            assert!(!selected, "selection");

            h.rt.pointer_down(close.0, close.1);
            h.rt.pointer_up(close.0, close.1);
            h.frame();
            assert!(h.shell_jobs.borrow().is_empty(), "close button");
            assert!(h.element(card).is_some(), "a click beside it keeps it open");

            // What is in the dialog still works, and Escape closes it.
            h.rt.click("pref-cat-advanced");
            h.wait(0.3);
            assert!(h.rt.find("pref-page-advanced").is_some());
            h.key(Key::Escape, PLAIN);
            h.wait(0.5);
            assert!(h.element(card).is_none());
            h.right_click(60.0, 400.0);
            assert!(h.menu().is_some(), "the terminal takes clicks again");
        }
    }
}

#[test]
fn without_a_header_bar_it_opens_and_closes_the_sidebar() {
    let _serial = serial();
    let mut h = Harness::with_size("menu-sidebar", SIZE);
    let open = |h: &Harness| h.rt.state.live.window.borrow().sidebar_open;
    h.right_click(700.0, 300.0);
    assert!(!h.has_item("toggle-sidebar"));
    h.key(Key::Escape, PLAIN);

    // The switch in Preferences takes effect at once.
    let mut controls = std::mem::take(&mut h.rt.state.live_prefs_controls);
    h.rt.state
        .live
        .open_preferences_category(Some("terminal"), &mut controls, true);
    h.rt.state.live_prefs_controls = controls;
    h.wait(0.5);
    h.rt.update(|_, tx| tx.scroll_into_view("pref-hide-headerbar"));
    h.wait(0.5);
    h.rt.click("pref-hide-headerbar");
    h.wait(0.3);
    assert!(h.rt.state.live.window.borrow().hide_headerbar);
    h.key(Key::Escape, PLAIN);
    h.wait(0.5);
    assert!(h.rt.find("boxxy-headerbar").is_none());

    // From the terminal, then from the sidebar itself.
    for close_at in [700.0, 200.0] {
        for (x, label, opens) in [
            (700.0, "Open Sidebar", true),
            (close_at, "Close Sidebar", false),
        ] {
            h.right_click(x, 560.0);
            assert!(h.shows(label), "{label} at {x}");
            let (prefix, ..) = h.menu().expect("menu");
            h.rt.click(&format!("{prefix}-menu-toggle-sidebar"));
            h.wait(0.5);
            assert_eq!(open(&h), opens);
        }
    }
    let _ = boxxy_settings::Settings::update(|s| s.hide_headerbar = false);
}
