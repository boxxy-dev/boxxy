//! Where the keyboard is after something over the terminal closes: in the shell, on no button.

use boxxy_terminal::SearchBarAction;

use super::*;

impl Harness {
    fn assert_space_reaches_the_shell(&mut self, after: &str) {
        assert!(!self.rt.has_focus(), "{after}: a control has the focus");
        self.clear_pty();
        self.space();
        assert!(
            self.shell_jobs.borrow().is_empty(),
            "{after}: Space pressed Close"
        );
        assert_eq!(self.pty_text(), " ", "{after}");
    }
}

#[test]
fn space_types_in_the_shell_after_the_drawer_closes() {
    let _serial = serial();
    let mut h = Harness::new("drawer-space");
    h.wait(0.5);
    for _ in 0..2 {
        h.key(Key::Text("/".into()), CTRL);
        h.wait(0.6);
        h.assert_drawer_open(true);
        h.key(Key::Escape, PLAIN);
        h.wait(0.6);
        h.assert_drawer_open(false);
        h.assert_space_reaches_the_shell("the drawer");
    }
}

#[test]
fn space_types_in_the_shell_after_the_search_bar_closes() {
    let _serial = serial();
    let mut h = Harness::new("search-space");
    h.rt.update(|s, _| {
        let mut win = s.live.window.borrow_mut();
        let tab = win.active_tab_mut().expect("tab");
        tab.terminal
            .active_pane_mut()
            .expect("pane")
            .open_search_bar();
    });
    h.wait(0.6);
    h.rt.update(|s, _| {
        let mut win = s.live.window.borrow_mut();
        let tab = win.active_tab_mut().expect("tab");
        let pane = tab.terminal.active_pane_mut().expect("pane");
        pane.apply_search_action(SearchBarAction::Dismiss);
    });
    h.wait(0.6);
    h.assert_space_reaches_the_shell("the search bar");
}

/// Every control around the terminal that can have the focus, clicked in a fresh window each.
#[test]
fn clicked_controls_leave_the_keyboard_to_the_shell() {
    let _serial = serial();
    // These work with the arrow keys or typing after a click.
    let takes_keys = ["sidebar-colors-search", "sidebar-colors-scroll"];
    let sidebar = |h: &mut Harness, tab| {
        h.rt.update(|s, _| {
            let mut win = s.live.window.borrow_mut();
            win.sidebar_open = true;
            win.sidebar_tab = tab;
        });
    };
    type Setup<'a> = (&'a str, &'a dyn Fn(&mut Harness), &'a str);
    let setups: [Setup<'_>; 7] = [
        ("window", &|_| {}, "win-close"),
        (
            "claw",
            &|h| sidebar(h, SidebarTab::Claw),
            "sidebar-tab-claw",
        ),
        (
            "bookmarks",
            &|h| sidebar(h, SidebarTab::Bookmarks),
            "bookmarks-new",
        ),
        (
            "colors",
            &|h| sidebar(h, SidebarTab::Colors),
            "sidebar-tab-colors",
        ),
        ("drawer", &|h| h.open_drawer(), "overlay-open-sidebar"),
        (
            "search",
            &|h| {
                let find = Mods {
                    shift: true,
                    ..CTRL
                };
                h.key(Key::Text("F".into()), find);
            },
            "pane-PANE-search-close",
        ),
        (
            "toast",
            &|h| h.rt.update(|s, _| s.live.notify("Hello".to_string(), None)),
            "toast-item-toast-1-close",
        ),
    ];
    let mut seen = std::collections::HashSet::new();
    for (name, setup, expected) in setups {
        let fresh = |n: usize| {
            let mut h = Harness::with_size(&format!("focus-{name}-{n}"), (1300.0, 800.0));
            setup(&mut h);
            h.wait(0.6);
            h
        };
        // Pane ids differ from window to window.
        let first = fresh(0);
        let (id, shown) = (first.pane_id(), first.rt.elements());
        let keys: Vec<String> = shown
            .into_iter()
            .filter(|e| e.focusable && !e.disabled && !e.exiting && e.role != "textbox")
            .filter_map(|e| Some(e.key?.replace(&id, "PANE")))
            .collect();
        assert!(keys.iter().any(|k| k == expected), "{name}: {keys:?}");
        for (n, key) in keys.iter().enumerate() {
            if takes_keys.contains(&key.as_str()) || !seen.insert(key.clone()) {
                continue;
            }
            let mut h = fresh(n + 1);
            let here = key.replace("PANE", &h.pane_id());
            h.click(&here);
            let kept = |e: rune::ElementInfo| e.focused && e.key.as_ref() == Some(&here);
            assert!(!h.rt.elements().into_iter().any(kept), "{name}: {key}");
        }
    }
}

#[test]
fn space_types_in_the_shell_after_the_sidebar_was_used() {
    let _serial = serial();
    let mut h = Harness::with_size("sidebar-space", (1300.0, 800.0));
    h.rt.state.live.window.borrow_mut().sidebar_open = true;
    for tab in [
        "sidebar-tab-bookmarks",
        "sidebar-tab-colors",
        "sidebar-tab-claw",
    ] {
        h.press(tab);
        h.assert_space_reaches_the_shell(tab);
    }
    h.press("sidebar-tab-claw");
    assert!(!h.rt.state.live.window.borrow().sidebar_open);
    h.assert_space_reaches_the_shell("closing the sidebar");
    h.rt.state.live.window.borrow_mut().sidebar_open = true;
    h.wait(0.5);
    h.press("sb-models-claw-row");
    assert!(h.rt.state.live_model_selector.is_open());
    h.key(Key::Escape, PLAIN);
    h.wait(0.6);
    assert!(!h.rt.state.live_model_selector.is_open());
    h.assert_space_reaches_the_shell("Model Selection");
}

#[test]
fn clearing_the_palette_search_keeps_the_keyboard_there() {
    let _serial = serial();
    let mut h = Harness::with_size("palette-search-clear", (1300.0, 800.0));
    h.rt.state.live.window.borrow_mut().sidebar_open = true;
    h.press("sidebar-tab-colors");
    h.press("sidebar-colors-search");
    h.clear_pty();
    h.type_str("nord");
    h.press("sidebar-colors-search-clear");
    h.type_str("zz");
    h.assert_pty_silent();
    let win = h.rt.state.live.window.borrow();
    assert_eq!(win.colors_sidebar.query, "zz");
}
