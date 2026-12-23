//! Dragging panes the way a hand does it: slowly, with frames in between.

use std::cell::RefCell;
use std::rc::Rc;

use boxxy_terminal::{Direction, PaneState};
use boxxy_themes::build_boxxy_kit;
use rune::{Env, Runtime};

use crate::{AppWindowState, WindowTab, app_window_view};

const SIZE: (f32, f32) = (1000.0, 640.0);
type Win = Rc<RefCell<AppWindowState>>;

/// Tabs `one` (panes `a` and `b`, side by side) and `two` (pane `c`), with `one` showing.
fn run() -> Runtime<Win> {
    let mut one = WindowTab::new("one", PaneState::new_blank("a"));
    one.terminal
        .split_pane("a", Direction::Right, PaneState::new_blank("b"));
    let mut win = AppWindowState::new("win", one);
    win.add_tab(WindowTab::new("two", PaneState::new_blank("c")));
    win.select_tab(0);
    let mut rt = Runtime::new(
        Rc::new(RefCell::new(win)),
        |s: &Win, _| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, true);
            app_window_view(
                &mut s.borrow_mut(),
                SIZE.0,
                SIZE.1,
                1.0,
                &kit,
                |s: &mut Win, act| s.borrow_mut().apply_action(act),
            )
        },
        SIZE,
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt
}

fn rect(rt: &Runtime<Win>, key: &str) -> [f32; 4] {
    let suffix = format!("/{key}");
    let found = rt
        .elements()
        .into_iter()
        .find(|e| e.path.ends_with(&suffix));
    found.unwrap_or_else(|| panic!("{key} is shown")).rect
}

struct Hand {
    at: (f32, f32),
    now: f64,
}

impl Hand {
    fn slide(&mut self, rt: &mut Runtime<Win>, to: (f32, f32)) {
        let from = self.at;
        let steps = (to.0 - from.0).abs().max((to.1 - from.1).abs()).ceil();
        for step in 1..=steps as u32 {
            let t = step as f32 / steps;
            self.at = (from.0 + (to.0 - from.0) * t, from.1 + (to.1 - from.1) * t);
            rt.pointer_move(self.at.0, self.at.1);
            self.now += 1.0 / 60.0;
            rt.frame(self.now);
        }
    }

    /// Takes the handle of `pane`, `grab` points below its top edge.
    fn grab(rt: &mut Runtime<Win>, pane: &str, grab: f32) -> Self {
        let [x, y, w, _] = rect(rt, &format!("pane-{pane}"));
        let mut hand = Self {
            at: (x + w * 0.5, y + 60.0),
            now: 0.0,
        };
        hand.slide(rt, (x + w * 0.5, y + 10.0));
        hand.slide(rt, (x + w * 0.5, y + grab));
        rt.pointer_down(hand.at.0, hand.at.1);
        hand
    }
}

fn is_dragging(rt: &Runtime<Win>) -> bool {
    let win = rt.state.borrow();
    rt.is_app_dragging() && win.tabs[0].terminal.active_drag.is_some()
}

#[test]
fn the_handle_stays_in_hand_wherever_it_is_grabbed() {
    for grab in [4.0, 10.0, 18.0] {
        for away in [-30.0, 80.0] {
            let mut rt = run();
            let mut hand = Hand::grab(&mut rt, "b", grab);
            let to = (hand.at.0, hand.at.1 + away);
            hand.slide(&mut rt, to);
            assert!(is_dragging(&rt), "from {grab} by {away}");
            rt.cancel_pointer();
        }
    }
}

#[test]
fn staying_over_a_tab_shows_it_and_the_pane_drops_next_to_a_pane_in_there() {
    let mut rt = run();
    let mut hand = Hand::grab(&mut rt, "b", 10.0);
    let [x, y, w, h] = rect(&rt, "tab-two");
    hand.slide(&mut rt, (x + w * 0.5, y + h * 0.5));
    let due = rt.state.borrow().tab_bar.pane_drag_switch_at;
    let due = due.expect("waits over the tab");
    assert!(!rt.state.borrow_mut().tick_pane_drag(due - 0.01));
    assert!(rt.state.borrow_mut().tick_pane_drag(due));
    assert_eq!(rt.state.borrow().active_tab_idx, 1);
    rt.invalidate();
    hand.now += 1.0;
    rt.frame(hand.now);

    let [x, y, w, h] = rect(&rt, "pane-c");
    hand.slide(&mut rt, (x + w * 0.5, y + h * 0.9));
    let target = ("c".to_string(), Direction::Down);
    {
        let win = rt.state.borrow();
        let drag = win.tabs[1].terminal.active_drag.as_ref();
        assert_eq!(drag.unwrap().hover_target, Some(target));
    }
    rt.pointer_up(hand.at.0, hand.at.1);
    rt.frame(hand.now + 1.0);
    let win = rt.state.borrow();
    assert_eq!(win.tabs[0].terminal.tree.pane_ids(), ["a"]);
    assert_eq!(win.tabs[1].terminal.tree.pane_ids(), ["c", "b"]);
    assert!(win.tabs.iter().all(|t| t.terminal.active_drag.is_none()));
}

#[test]
fn a_dragged_pane_is_a_thumbnail_under_the_pointer_and_lights_up_half_of_its_target() {
    let mut rt = run();
    let [_, _, pane_w, pane_h] = rect(&rt, "pane-b");
    let mut hand = Hand::grab(&mut rt, "b", 10.0);
    let [x, y, w, h] = rect(&rt, "pane-a");
    hand.slide(&mut rt, (x + w * 0.5, y + h * 0.9));

    let preview = rt.app_drag_preview_rect().expect("the thumbnail is shown");
    let near = |a: f32, b: f32| (a - b).abs() < 1.5;
    assert!(near(preview[2] / preview[3], pane_w / pane_h));
    assert!(preview[2] < pane_w * 0.3);
    assert!(near(preview[0] + preview[2] * 0.5, hand.at.0));
    assert!(near(preview[1] + preview[3] * 0.5, hand.at.1));

    let zone = rect(&rt, "pane-a-drop-zone-Down");
    for (side, expected) in zone.into_iter().zip([x, y + h * 0.5, w, h * 0.5]) {
        assert!(near(side, expected), "{zone:?}");
    }
}
