//! Tabs that move between windows.

use boxxy_vte::engine::event::Event as VteEvent;
use boxxy_window::{TabBarAction, TabDragPayload, TornOffTab, WindowAction, WindowTab};

use super::*;
use crate::live::LiveSession;
use crate::windows;

const FIRST_TAB: &str = "tab-1";

/// A second window, as the app opens it for a tab that left `h`.
fn second_window(h: &Harness) -> (Harness, String) {
    let live = &h.rt.state.live;
    let tab_id = live.window.borrow_mut().add_blank_tab();
    let tab = live.window.borrow_mut().take_tab(&tab_id).expect("tab");
    let pane_id = tab.terminal.active_pane_id.clone();
    let opened = live.window_for(TornOffTab {
        source_window_id: "main".to_string(),
        tab,
        screen: None,
    });
    let mut other = Harness::new("windows");
    windows::closed(&other.rt.state.live);
    other.rt.state.live = opened.clone();
    windows::opened(&opened);
    other.frame();
    (other, pane_id)
}

fn title(live: &LiveSession, pane_id: &str) -> Option<String> {
    let win = live.window.borrow();
    let tab = win.tabs.iter();
    let mut tab = tab.filter(|t| t.terminal.panes.contains_key(pane_id));
    tab.next()
        .and_then(|t: &WindowTab| t.title_input().raw_title)
}

fn title_event(pane_id: &str, title: &str) -> LiveEvent {
    LiveEvent::Vte {
        pane_id: pane_id.to_string(),
        event: VteEvent::Title(title.to_string()),
    }
}

#[test]
fn a_dropped_tab_brings_its_shell_its_events_and_its_draft() {
    let _guard = serial();
    let mut from = Harness::new("windows");
    from.open_drawer();
    from.type_str("Half a thought");
    let pane_id = from.pane_id();
    let (mut to, _) = second_window(&from);
    let from_updates = from.rt.state.live.updates();
    let (from_live, to_live) = (from.rt.state.live.clone(), to.rt.state.live.clone());

    // One event waits in the old window, and one comes later from a task that knows only it.
    let _ = from_live.tx.try_send(title_event(&pane_id, "before"));
    to_live.handle_window_action(WindowAction::TabBar(TabBarAction::DropTab {
        payload: TabDragPayload {
            window_id: "main".to_string(),
            tab_id: FIRST_TAB.to_string(),
        },
        slot: Some(0),
    }));
    to.frame();
    assert_eq!(title(&to_live, &pane_id).as_deref(), Some("before"));
    from_updates.send(title_event(&pane_id, "after"));
    from.frame();
    to.frame();
    to.frame();
    assert_eq!(title(&to_live, &pane_id).as_deref(), Some("after"));

    {
        let win = to_live.window.borrow();
        assert_eq!(win.tabs.len(), 2);
        assert_eq!(win.active_tab().unwrap().meta.id, FIRST_TAB);
        assert_eq!(win.pane(&pane_id).unwrap().pid, Some(1234));
    }
    let draft = to.rt.state.live_claw.get(&pane_id).expect("composer");
    assert_eq!(draft.composer.text, "Half a thought");
    assert!(from.rt.state.live_claw.get(&pane_id).is_none());

    // The old window had no other tab.
    assert!(from_live.window.borrow().tabs.is_empty());
    assert!(from.rt.take_shell_request().is_some());
    windows::closed(&from_live);
    from_updates.send(title_event(&pane_id, "still here"));
    to.frame();
    assert_eq!(title(&to_live, &pane_id).as_deref(), Some("still here"));
    windows::closed(&to_live);
}

#[test]
fn agents_reach_panes_in_other_windows() {
    let _guard = serial();
    let mut h = Harness::new("windows");
    let live = h.rt.state.live.clone();
    let (_to, far_pane) = second_window(&h);
    assert!(live.window.borrow().pane(&far_pane).is_none());
    let owner = live.window_of_pane(&far_pane);
    assert!(owner.window.borrow().pane(&far_pane).is_some());

    assert!(windows::is_first(&live));
    assert!(!windows::is_first(&owner));
    windows::closed(&live);
    assert!(windows::is_first(&owner));
    windows::closed(&owner);
    h.frame();
}

#[test]
fn a_tab_dragged_onto_the_strip_of_another_window_moves_there() {
    let _guard = serial();
    let mut from = Harness::new("windows");
    let main = from.rt.state.live.clone();
    let (mut to, _) = second_window(&from);
    let second = to.rt.state.live.clone();
    main.window.borrow_mut().add_blank_tab();
    from.wait(0.5);
    let tabs = |live: &LiveSession| live.window.borrow().tabs.len();
    let incoming = |live: &LiveSession| live.window.borrow().tab_bar.incoming;

    let (x, y) = from.rt.find("tab-tab-1").expect("tab");
    let (strip_x, strip_y) = to.rt.find("boxxy-tab-strip").expect("strip");
    // Rune sends the pointer to the window that is under it, also during a drag.
    let drag_over = |from: &mut Harness, to: &mut Harness| {
        from.rt.pointer_move(x, y);
        from.rt.pointer_down(x, y);
        from.rt.pointer_move(x + 14.0, y);
        from.wait(0.2);
        to.rt.pointer_move(strip_x, strip_y);
        to.wait(0.2);
    };
    drag_over(&mut from, &mut to);
    assert!(incoming(&second).is_some(), "the strip makes room");
    from.key(Key::Escape, PLAIN);
    from.wait(0.2);
    to.wait(0.2);
    assert_eq!(incoming(&second), None);
    from.rt.pointer_up(x, y);
    from.wait(0.2);
    assert_eq!((tabs(&main), tabs(&second)), (2, 1));

    drag_over(&mut from, &mut to);
    to.rt.pointer_up(strip_x, strip_y);
    to.wait(0.2);
    from.wait(0.2);
    assert_eq!((tabs(&main), tabs(&second)), (1, 2));
    assert_eq!(incoming(&second), None);
    assert!(main.window.borrow().tab_bar.drag.is_none());
    assert_eq!(
        second.window.borrow().active_tab().unwrap().meta.id,
        FIRST_TAB
    );
    windows::closed(&main);
    windows::closed(&second);
}

#[test]
fn a_later_launch_opens_its_tab_in_the_window_used_last() {
    use boxxy_cli::{LaunchRequest, LaunchTarget};
    let _guard = serial();
    let mut main = Harness::new("windows");
    let (mut second, _) = second_window(&main);
    let (first, last) = (main.rt.state.live.clone(), second.rt.state.live.clone());
    let tabs = |live: &LiveSession| live.window.borrow().tabs.len();
    let launch = || {
        windows::launch(crate::single_instance::ActivationPayload {
            request: LaunchRequest {
                target: LaunchTarget::NewTab,
                title: Some("Build".to_string()),
                ..LaunchRequest::default()
            },
            activation_token: None,
        })
    };

    windows::focused(&last);
    assert!(launch());
    main.frame();
    second.frame();
    assert_eq!((tabs(&first), tabs(&last)), (1, 2));
    let title = |live: &LiveSession| {
        let win = live.window.borrow();
        win.active_tab().and_then(|t| t.meta.custom_title.clone())
    };
    assert_eq!(title(&last).as_deref(), Some("Build"));

    windows::focused(&first);
    windows::closed(&last);
    assert!(launch());
    main.frame();
    assert_eq!((tabs(&first), tabs(&last)), (2, 2));
    windows::closed(&first);
}
