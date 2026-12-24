//! What a tab tells about its panes: their titles, folders and programs, and its bell.

use std::time::{Duration, Instant};

use boxxy_vte::engine::event::Event as VteEvent;
use boxxy_window::TabTitleInput;

use super::*;

impl Harness {
    fn vte(&mut self, pane_id: &str, event: VteEvent) {
        let pane_id = pane_id.to_string();
        let event = LiveEvent::Vte { pane_id, event };
        let _ = self.rt.state.live.tx.try_send(event);
        self.frame();
    }

    fn foreground(&mut self, pane_id: &str, process: &str) {
        let event = LiveEvent::ForegroundChanged {
            pane_id: pane_id.to_string(),
            process: process.to_string(),
        };
        let _ = self.rt.state.live.tx.try_send(event);
        self.frame();
    }

    fn info(&self) -> TabTitleInput {
        self.rt.state.live.window.borrow().tabs[0].title_input()
    }

    /// Whether the first tab has a bell, and whether that one moves.
    fn bell(&self) -> (bool, bool) {
        let bell = self.rt.state.live.window.borrow().tabs[0].meta.bell;
        (bell.is_some(), bell.is_some_and(|bell| bell.is_ringing()))
    }

    fn show_tab(&mut self, idx: usize) {
        self.rt.update(move |s, _| {
            s.live.window.borrow_mut().select_tab(idx);
        });
        self.frame();
    }

    /// Lets the running command of a pane be older than it is.
    fn age_command(&mut self, pane_id: &str, secs: u64) {
        let mut win = self.rt.state.live.window.borrow_mut();
        let pane = win.pane_mut(pane_id).expect("pane");
        let command = pane.running_command.as_mut().expect("a running command");
        command.since = Instant::now()
            .checked_sub(Duration::from_secs(secs))
            .expect("uptime");
    }
}

#[test]
fn a_bell_rings_in_the_tabs_that_do_not_show_and_then_rests() {
    let _serial = serial();
    let mut h = Harness::new("tab-bell");
    let pane = h.pane_id();
    h.vte(&pane, VteEvent::Bell);
    assert_eq!(h.bell(), (false, false), "the user is looking at it");

    h.add_tab();
    h.frame();
    h.vte(&pane, VteEvent::Bell);
    assert_eq!(h.bell(), (true, true));
    h.wait(1.0);
    // Another one keeps it going.
    h.vte(&pane, VteEvent::Bell);
    h.wait(1.0);
    assert_eq!(h.bell(), (true, true));
    h.wait(1.0);
    assert_eq!(h.bell(), (true, false), "unread, but at rest");
    h.wait(1.0);
    assert!(!h.rt.animating());

    h.show_tab(0);
    assert_eq!(h.bell(), (false, false));
}

#[test]
fn long_commands_ring_when_they_end_in_another_tab() {
    let _serial = serial();
    let mut h = Harness::new("tab-long-command");
    let pane = h.pane_id();
    h.add_tab();
    let ends = VteEvent::Osc133D(Some(0));

    h.vte(&pane, VteEvent::Osc133C);
    h.vte(&pane, ends.clone());
    assert!(!h.bell().0, "it was quick");

    h.vte(&pane, VteEvent::Osc133C);
    h.age_command(&pane, 6);
    h.vte(&pane, ends.clone());
    assert!(h.bell().0);

    // Programs that someone was using, known by their name or by taking the whole terminal.
    for program in ["ssh", "some-tui"] {
        h.show_tab(0);
        h.show_tab(1);
        h.vte(&pane, VteEvent::Osc133C);
        h.foreground(&pane, program);
        if program == "some-tui" {
            h.vte(&pane, VteEvent::AltScreenChanged(true));
            h.vte(&pane, VteEvent::AltScreenChanged(false));
        }
        h.age_command(&pane, 60);
        h.vte(&pane, ends.clone());
        assert!(!h.bell().0, "{program}");
    }

    // A shell without integration.
    h.foreground(&pane, "cargo");
    h.age_command(&pane, 6);
    h.foreground(&pane, "");
    assert!(h.bell().0);

    // A program that ran instead of a shell, in a pane that stays.
    h.show_tab(0);
    h.show_tab(1);
    h.foreground(&pane, "make");
    h.age_command(&pane, 6);
    {
        let mut win = h.rt.state.live.window.borrow_mut();
        win.pane_mut(&pane).expect("pane").hold_on_exit = true;
    }
    h.exits(&pane);
    assert!(h.bell().0);
}

#[test]
fn a_tab_is_called_after_its_active_pane() {
    let _serial = serial();
    let mut h = Harness::new("tab-info");
    let first = h.pane_id();
    h.vte(&first, VteEvent::CwdChanged("/srv/one".into()));
    h.add_split();
    // A split starts where its neighbor is.
    assert_eq!(h.info().cwd.as_deref(), Some("/srv/one"));

    h.vte("other", VteEvent::CwdChanged("/srv/two".into()));
    h.vte(&first, VteEvent::CwdChanged("/srv/three".into()));
    h.vte(&first, VteEvent::Title("first".into()));
    h.foreground(&first, "nvim");
    let info = h.info();
    assert_eq!(info.cwd.as_deref(), Some("/srv/two"));
    assert_eq!((info.raw_title, info.foreground_process), (None, None));

    {
        let mut win = h.rt.state.live.window.borrow_mut();
        win.tabs[0].terminal.focus_pane(&first);
    }
    let info = h.info();
    assert_eq!(info.cwd.as_deref(), Some("/srv/three"));
    assert_eq!(info.raw_title.as_deref(), Some("first"));
    assert_eq!(info.foreground_process.as_deref(), Some("nvim"));
}

#[test]
fn a_program_takes_its_title_along() {
    let _serial = serial();
    let mut h = Harness::new("tab-stale-title");
    let pane = h.pane_id();
    #[allow(clippy::type_complexity)]
    let ways_out: [(&str, fn(&mut Harness, &str)); 3] = [
        ("the next prompt", |h, pane| {
            h.vte(pane, VteEvent::Osc133D(None));
        }),
        ("leaving the full screen", |h, pane| {
            h.vte(pane, VteEvent::AltScreenChanged(false));
        }),
        ("the agent", |h, pane| h.foreground(pane, "")),
    ];
    for (way, leave) in ways_out {
        h.foreground(&pane, "nvim");
        h.vte(&pane, VteEvent::Title("notes.md - NVIM".into()));
        assert!(h.info().raw_title.is_some());
        leave(&mut h, &pane);
        assert_eq!(h.info().raw_title, None, "{way}");
        // What the shell says afterwards stays.
        h.vte(&pane, VteEvent::Title("~/src".into()));
        assert_eq!(h.info().raw_title.as_deref(), Some("~/src"), "{way}");
    }
}

#[test]
fn a_new_shell_has_a_folder_before_it_tells_one() {
    let _serial = serial();
    let mut h = Harness::new("tab-folder");
    let pane = h.pane_id();
    h.vte(&pane, VteEvent::CwdChanged("/srv/one".into()));
    h.rt.update(|s, _| s.live.split_active_pane(Direction::Right));
    h.frame();
    assert_ne!(h.pane_id(), pane);
    assert_eq!(h.info().cwd.as_deref(), Some("/srv/one"));
}

#[test]
fn the_character_badge_can_be_hidden_until_it_matters() {
    let _serial = serial();
    let mut h = Harness::new("hide-badge");
    let id = h.pane_id();
    let set = |h: &mut Harness, hide: bool, error: bool| {
        let mut win = h.rt.state.live.window.borrow_mut();
        let pane = win.pane_mut(&id).expect("pane");
        pane.passive_badge.visible = true;
        pane.passive_badge.lazy_error = error;
        pane.passive_badge.character_name = Some("Niko".into());
        pane.hide_character_badge = hide;
        drop(win);
        h.rt.update(|_, _| ());
        h.frame();
        let elements = h.rt.elements();
        let keys = elements.iter().filter_map(|e| e.key.as_deref());
        keys.filter(|key| key.ends_with("-corner-anchor")).count()
    };
    assert_eq!(set(&mut h, false, false), 1);
    assert_eq!(set(&mut h, true, false), 0);
    assert_eq!(set(&mut h, true, true), 1);
}
