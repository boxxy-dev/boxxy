//! Dragging tabs, and the menu of a tab.

use std::cell::RefCell;
use std::rc::Rc;

use boxxy_claw_widget::{ClawInputBinding, ClawInputHost};
use boxxy_terminal::PaneState;
use boxxy_themes::build_boxxy_kit;
use rune::{Env, Ime, Key, KeyEvent, Mods, PointerButton, Runtime};

use crate::shell_view::app_window_view_with_tx;
use crate::{AppWindowState, TabColor, WindowAction, WindowTab};

const SIZE: (f32, f32) = (1000.0, 640.0);

struct Harness {
    win: Rc<RefCell<AppWindowState>>,
    inputs: ClawInputHost,
    /// How often the window was asked to maximize or restore.
    maximized: usize,
}

fn window(id: &str, tabs: &[&str]) -> AppWindowState {
    let tab = |id: &str| WindowTab::new(id, PaneState::new_blank(format!("pane-of-{id}")));
    let mut win = AppWindowState::new(id, tab(tabs[0]));
    for id in &tabs[1..] {
        win.add_tab(tab(id));
    }
    win.select_tab(0);
    win
}

fn run(win: AppWindowState) -> Runtime<Harness> {
    let state = Harness {
        win: Rc::new(RefCell::new(win)),
        inputs: ClawInputHost::default(),
        maximized: 0,
    };
    let mut rt = Runtime::new(
        state,
        |s: &Harness, _| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, true);
            let inputs = ClawInputBinding::new(
                &s.inputs,
                |s: &mut Harness| &mut s.inputs,
                |_, _, _, _| false,
            );
            app_window_view_with_tx(
                &mut s.win.borrow_mut(),
                SIZE.0,
                SIZE.1,
                1.0,
                &kit,
                Some(&inputs),
                |s: &mut Harness, act| s.win.borrow_mut().apply_action(act),
                |s: &mut Harness, act, _| {
                    s.maximized += usize::from(matches!(act, WindowAction::MaximizeWindow));
                    s.win.borrow_mut().apply_action(act);
                },
            )
        },
        SIZE,
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt
}

fn rect(rt: &Runtime<Harness>, key: &str) -> Option<[f32; 4]> {
    let suffix = format!("/{key}");
    let found = rt
        .elements()
        .into_iter()
        .find(|e| e.path.ends_with(&suffix));
    found.map(|e| e.rect)
}

fn center(rt: &Runtime<Harness>, key: &str) -> (f32, f32) {
    let [x, y, w, h] = rect(rt, key).unwrap_or_else(|| panic!("{key} is shown"));
    (x + w * 0.5, y + h * 0.5)
}

fn order(rt: &Runtime<Harness>) -> Vec<String> {
    let win = rt.state.win.borrow();
    win.tabs.iter().map(|t| t.meta.id.clone()).collect()
}

struct Clock(f64);

impl Clock {
    /// Long enough for everything that moves to arrive.
    fn settle(&mut self, rt: &mut Runtime<Harness>) {
        for _ in 0..3 {
            self.0 += 1.0;
            rt.frame(self.0);
        }
    }

    fn click(&mut self, rt: &mut Runtime<Harness>, key: &str) {
        let (x, y) = center(rt, key);
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        self.settle(rt);
    }

    /// Takes the tab `id` and moves it to `to`, without letting go.
    fn drag(&mut self, rt: &mut Runtime<Harness>, id: &str, to: (f32, f32)) {
        let (x, y) = center(rt, &format!("tab-{id}"));
        rt.pointer_move(x, y);
        rt.pointer_down(x, y);
        rt.pointer_move(x + 12.0, y);
        self.settle(rt);
        rt.pointer_move(to.0, to.1);
        self.settle(rt);
    }
}

fn escape() -> KeyEvent {
    KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    }
}

#[test]
fn a_dragged_tab_takes_the_places_it_passes_and_escape_brings_it_back() {
    let mut rt = run(window("win", &["a", "b", "c"]));
    let mut clock = Clock(0.0);
    let third = center(&rt, "tab-c");
    clock.drag(&mut rt, "a", third);
    assert_eq!(order(&rt), ["b", "c", "a"]);
    assert_eq!(rt.state.win.borrow().active_tab_idx, 2);

    rt.key(escape());
    clock.settle(&mut rt);
    assert_eq!(order(&rt), ["a", "b", "c"]);
    assert!(rt.state.win.borrow().tab_bar.drag.is_none());
    rt.pointer_up(third.0, third.1);
    clock.settle(&mut rt);

    clock.drag(&mut rt, "a", third);
    rt.pointer_up(third.0, third.1);
    clock.settle(&mut rt);
    assert_eq!(order(&rt), ["b", "c", "a"]);
    assert!(rt.state.win.borrow().tab_bar.drag.is_none());
}

#[test]
fn a_tab_dropped_away_from_the_strip_gets_its_own_window() {
    let mut rt = run(window("win", &["a", "b", "c"]));
    let mut clock = Clock(0.0);
    clock.drag(&mut rt, "b", (500.0, 60.0));
    assert!(!rt.state.win.borrow().tab_bar.is_dragged_outside());
    rt.pointer_move(500.0, 300.0);
    clock.settle(&mut rt);
    assert!(rt.state.win.borrow().tab_bar.is_dragged_outside());
    assert!(rect(&rt, "tab-b").is_none(), "its place closes");

    // It can come back before it is let go.
    let first = center(&rt, "tab-a");
    rt.pointer_move(first.0, first.1);
    clock.settle(&mut rt);
    assert_eq!(order(&rt), ["b", "a", "c"]);

    rt.pointer_move(500.0, 300.0);
    clock.settle(&mut rt);
    rt.pointer_up(500.0, 300.0);
    clock.settle(&mut rt);
    let mut win = rt.state.win.borrow_mut();
    assert_eq!(win.tabs.len(), 2);
    let torn = win.pending_tear_offs.pop().expect("waits for a window");
    assert_eq!(torn.tab.meta.id, "b");
    assert!(win.tab_bar.drag.is_none());
}

#[test]
fn the_only_tab_of_a_window_stays() {
    let mut rt = run(window("win", &["a"]));
    let mut clock = Clock(0.0);
    clock.drag(&mut rt, "a", (500.0, 300.0));
    rt.pointer_up(500.0, 300.0);
    clock.settle(&mut rt);
    assert_eq!(order(&rt), ["a"]);
    assert!(rt.state.win.borrow().pending_tear_offs.is_empty());
    assert!(rect(&rt, "tab-a").is_some());
}

#[test]
fn a_tab_that_leaves_keeps_the_shown_one_and_ids_stay_unique() {
    let mut from = window("main", &["tab-1", "tab-2", "tab-3"]);
    from.select_tab(2);
    let tab = from.take_tab("tab-1").unwrap();
    assert_eq!(from.active_tab().unwrap().meta.id, "tab-3");

    let mut to = window("window-2", &["x"]);
    to.insert_tab(0, tab);
    assert_eq!(to.active_tab().unwrap().meta.id, "tab-1");
    let new = to.add_blank_tab();
    assert_ne!(new, from.add_blank_tab());

    assert!(from.take_tab("tab-2").is_some());
    assert!(from.take_tab("tab-3").is_some());
    assert!(from.take_tab("tab-9").is_none());
}

#[test]
fn right_click_opens_the_menu_with_title_and_colors() {
    let mut rt = run(window("win", &["a", "b"]));
    let mut clock = Clock(0.0);
    let open = |rt: &mut Runtime<Harness>, clock: &mut Clock| {
        let (x, y) = center(rt, "tab-b");
        rt.pointer_move(x, y);
        rt.secondary_down(x, y);
        rt.secondary_up(x, y);
        clock.settle(rt);
        assert!(rt.state.win.borrow().is_context_menu_open());
    };
    let tab_b = |rt: &Runtime<Harness>| rt.state.win.borrow().tabs[1].meta.clone();

    open(&mut rt, &mut clock);
    clock.click(&mut rt, "tab-menu-title");
    rt.ime(Ime::Commit("Deploy".into()));
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    clock.settle(&mut rt);
    assert_eq!(tab_b(&rt).custom_title.as_deref(), Some("Deploy"));
    assert!(!rt.state.win.borrow().is_context_menu_open());

    // The field starts with the title, and its button takes the title away.
    open(&mut rt, &mut clock);
    assert_eq!(rt.state.inputs.rename.text, "Deploy");
    clock.click(&mut rt, "tab-menu-title-clear");
    assert_eq!(tab_b(&rt).custom_title, None);
    clock.click(&mut rt, "tab-menu-color-Red");
    assert_eq!(tab_b(&rt).color, Some(TabColor::Red));

    open(&mut rt, &mut clock);
    clock.click(&mut rt, "tab-menu-color-custom");
    clock.click(&mut rt, "tab-menu-picker");
    assert!(matches!(tab_b(&rt).color, Some(TabColor::Custom(_))));
    assert!(rt.state.win.borrow().is_context_menu_open());
    rt.key(escape());
    clock.settle(&mut rt);
    assert!(!rt.state.win.borrow().is_context_menu_open());

    open(&mut rt, &mut clock);
    clock.click(&mut rt, "tab-menu-new-window");
    assert_eq!(order(&rt), ["a"]);
}

#[test]
fn middle_click_asks_to_close_the_tab() {
    let mut rt = run(window("win", &["a", "b"]));
    let (x, y) = center(&rt, "tab-b");
    rt.pointer_move(x, y);
    rt.button_down(x, y, PointerButton::Middle);
    rt.button_up(x, y, PointerButton::Middle);
    rt.frame(1.0);
    let request = rt.state.win.borrow_mut().take_close_request();
    let tab_id = "b".to_string();
    assert_eq!(request, Some(crate::CloseScope::Tab { tab_id }));
}

#[test]
fn a_double_click_on_a_tab_maximizes_and_restores_the_window() {
    let mut rt = run(window("w", &["a", "b", "c"]));
    let mut clock = Clock(0.0);
    let click = |rt: &mut Runtime<Harness>, key: &str| {
        let (x, y) = center(rt, key);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
    };

    // On a tab in the back, which it also selects.
    for times in 1..=2 {
        click(&mut rt, "tab-b");
        click(&mut rt, "tab-b");
        clock.settle(&mut rt);
        assert_eq!(rt.state.maximized, times);
        assert_eq!(rt.state.win.borrow().active_tab_idx, 1);
    }

    // Going from tab to tab quickly, or clicking one now and then, is no double click.
    click(&mut rt, "tab-a");
    click(&mut rt, "tab-c");
    clock.settle(&mut rt);
    click(&mut rt, "tab-c");
    clock.settle(&mut rt);
    // Neither is closing two tabs in a row.
    let (x, y) = center(&rt, "tab-close-b");
    for _ in 0..2 {
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        clock.0 += 0.05;
        rt.frame(clock.0);
    }
    clock.settle(&mut rt);
    assert_eq!(rt.state.maximized, 2);
}
