//! The Tabs Overview: where the keys go in it and after it, and how tabs fly to their cards.

use boxxy_window::WindowTab;

use super::*;

const BUTTON: &str = "hdr-tab-overview";

impl Harness {
    fn overview_open(&self) -> bool {
        self.rt.state.live.window.borrow().tab_overview.open
    }

    fn active_tab(&self) -> usize {
        self.rt.state.live.window.borrow().active_tab_idx
    }

    fn tab_query(&self) -> String {
        let win = self.rt.state.live.window.borrow();
        win.tab_overview.search_query.clone()
    }

    pub(super) fn space(&mut self) {
        self.key(Key::Text(" ".into()), PLAIN);
    }

    fn card(&self, idx: usize) -> String {
        let win = self.rt.state.live.window.borrow();
        boxxy_window::overview_card_key(&win.tabs[idx].meta.id)
    }

    fn add_tabs(&mut self, titles: &[&str]) {
        self.rt.update(|s, _| {
            let mut win = s.live.window.borrow_mut();
            for title in titles {
                let mut tab = WindowTab::new(
                    format!("extra-{title}"),
                    boxxy_terminal::PaneState::new_blank(*title),
                );
                tab.meta.custom_title = Some((*title).to_string());
                win.tabs.push(tab);
            }
        });
        self.frame();
    }
}

#[test]
fn space_types_in_the_shell_after_the_overview_and_never_leaves_it() {
    let _serial = serial();
    let mut h = Harness::new("overview-space");
    #[allow(clippy::type_complexity)]
    let ways_out: [(&str, fn(&mut Harness)); 4] = [
        ("Escape", |h| h.key(Key::Escape, PLAIN)),
        ("the close button", |h| h.press("ov-close")),
        ("a card", |h| {
            let card = h.card(0);
            h.press(&card);
        }),
        ("Enter", |h| h.key(Key::Enter, PLAIN)),
    ];
    for (name, leave) in ways_out {
        h.press(BUTTON);
        h.wait(0.6);
        assert!(h.overview_open());
        h.space();
        assert!(h.overview_open(), "{name}: Space stays");
        h.assert_pty_silent();
        leave(&mut h);
        h.wait(0.6);
        assert!(!h.overview_open(), "{name}");
        h.clear_pty();
        h.space();
        assert!(!h.overview_open(), "{name}: Space opened it again");
        assert_eq!(h.pty_text(), " ", "{name}");
    }
}

#[test]
fn the_keyboard_picks_and_searches_tabs() {
    let _serial = serial();
    let mut h = Harness::new("overview-keys");
    h.add_tabs(&["alpha", "beta", "gamma"]);
    h.press(BUTTON);
    h.key(Key::Right, PLAIN);
    h.key(Key::Right, PLAIN);
    h.key(Key::Enter, PLAIN);
    assert!(!h.overview_open());
    assert_eq!(h.active_tab(), 2);

    // Typing searches, and Escape ends the search before the overview.
    h.press(BUTTON);
    h.type_str("gam ma");
    assert_eq!(h.tab_query(), "gam ma");
    h.key(Key::Escape, PLAIN);
    assert!(h.overview_open());
    assert_eq!(h.tab_query(), "");
    h.key(Key::Text("f".into()), CTRL);
    h.frame();
    h.type_str("gamma");
    assert_eq!(h.tab_query(), "gamma");
    h.key(Key::Enter, PLAIN);
    assert!(!h.overview_open());
    assert_eq!(h.active_tab(), 3);

    // The next search starts empty.
    h.press(BUTTON);
    assert_eq!(h.tab_query(), "");
    h.key(Key::Escape, PLAIN);
    h.wait(0.6);
}

#[test]
fn a_tab_flies_between_the_window_and_its_card() {
    let _serial = serial();
    let mut h = Harness::new("overview-flight");
    h.add_tabs(&["alpha"]);
    let id = h.rt.state.live.window.borrow().tabs[0].meta.id.clone();
    let preview = format!("tab-preview-{id}");
    h.press(BUTTON);
    // `press` has waited for the flight; go back and watch one frame by frame.
    h.wait(1.0);
    let width = |h: &Harness, key: &str| {
        let shown = h.rt.elements().into_iter();
        let mut found = shown.filter(|e| e.key.as_deref() == Some(key));
        found.next_back().map(|e| e.rect[2])
    };
    let card = width(&h, &preview).expect("preview");
    let key = h.card(0);
    h.click(&key);
    h.wait(0.08);
    let flying = width(&h, "window-terminal-stage").expect("stage");
    h.wait(1.0);
    let window = width(&h, "window-terminal-stage").expect("stage");
    assert!(card < window / 2.0);
    assert!(card < flying && flying < window, "{card} {flying} {window}");
    assert_eq!(width(&h, &preview), None);
    assert!(!h.overview_open());
}

#[test]
fn the_flight_includes_the_header_bar_and_ends_on_time() {
    let _serial = serial();
    let mut h = Harness::new("overview-header-flight");
    h.add_tabs(&["alpha"]);
    let rect = |h: &Harness, key: &str| {
        let shown = h.rt.elements().into_iter();
        let mut found = shown.filter(|e| e.key.as_deref() == Some(key));
        found.next_back().map(|e| e.rect)
    };
    let header = rect(&h, "window-header").expect("header");
    let stage = rect(&h, "window-terminal-stage").expect("stage");
    h.press(BUTTON);
    h.wait(1.0);
    assert_eq!(rect(&h, "window-header"), None, "it is in the card");

    let key = h.card(0);
    h.click(&key);
    h.wait(0.08);
    let flying = rect(&h, "window-header").expect("header");
    let below = rect(&h, "window-terminal-stage").expect("stage");
    assert!(flying[2] < header[2] && flying[1] > header[1], "{flying:?}");
    // The tab stays right below its header.
    assert!((flying[1] + flying[3] - below[1]).abs() < 1.5);
    // A slow end would let the text of the terminal flicker.
    h.wait(0.2);
    assert_eq!(rect(&h, "window-header"), Some(header));
    assert_eq!(rect(&h, "window-terminal-stage"), Some(stage));
}

#[test]
fn switching_tabs_shows_the_other_terminal_at_once() {
    let _serial = serial();
    let mut h = Harness::new("tab-switch");
    h.add_tabs(&["alpha"]);
    let ids: Vec<String> = {
        let win = h.rt.state.live.window.borrow();
        win.tabs.iter().map(|t| t.terminal.id.clone()).collect()
    };
    h.wait(1.0);
    for (to, from) in [(1, 0), (0, 1)] {
        let key = format!("tab-{}", h.rt.state.live.window.borrow().tabs[to].meta.id);
        h.click(&key);
        h.frame();
        assert_eq!(h.active_tab(), to);

        let elements = h.rt.elements();
        let mut motion = Vec::new();
        h.rt.motion_elements(&mut motion);
        let within = |root: &str| -> Vec<f32> {
            let root = elements.iter().position(|e| e.key.as_deref() == Some(root));
            let inside = |mut i: usize| loop {
                if Some(i) == root {
                    return true;
                }
                match motion[i].parent {
                    Some(parent) => i = parent as usize,
                    None => return false,
                }
            };
            (0..motion.len())
                .filter(|&i| root.is_some() && inside(i))
                .map(|i| motion[i].opacity)
                .collect()
        };
        let shown = within(&format!("tab-term-{}", ids[to]));
        assert!(shown.len() > 1, "the terminal is there");
        assert!(shown.iter().all(|o| *o == 1.0), "it fades in: {shown:?}");
        let left = within(&format!("tab-term-{}", ids[from]));
        assert!(left.iter().all(|o| *o == 0.0), "it fades out: {left:?}");
    }
}
