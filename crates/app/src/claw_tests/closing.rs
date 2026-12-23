//! Closing panes, tabs and the window, and bringing detached shells back.

use std::collections::HashSet;
use std::io::Write as _;

use boxxy_claw_protocol::{PendingTaskInfo, TaskType};
use boxxy_settings::Settings;
use boxxy_terminal::{CloseFate, DetachedSessionInfo};
use boxxy_window::{CloseItem, CloseScope, CloseWork, TabBarAction, WindowAction, demo_close_work};

use super::*;
use crate::live_close::{CloseTargets, ShellUpdate, close_items, group_by_tab};
use crate::live_launch::ShellLaunch;

fn shell(pid: u32, tag: &str) -> DetachedSessionInfo {
    DetachedSessionInfo {
        pid,
        pane_id: tag.to_string(),
        idle_secs: 5,
        cwd: format!("/tmp/{pid}"),
        foreground_process: "cargo".to_string(),
        waiting_for_input: false,
        character_id: String::new(),
        character_name: String::new(),
        character_slug: String::new(),
        session_id: String::new(),
        pending_task_count: 0,
    }
}

const IDLE: CloseWork = CloseWork {
    daemon_alive: true,
    items: Vec::new(),
};

impl Harness {
    fn shell_update(&mut self, update: ShellUpdate) {
        let _ = self.rt.state.live.tx.try_send(LiveEvent::Shell(update));
        self.wait(0.4);
    }

    fn take_jobs(&self) -> Vec<ShellJob> {
        std::mem::take(&mut *self.shell_jobs.borrow_mut())
    }

    /// The daemon answers the only open question about what runs.
    fn answer_check(&mut self, work: CloseWork) -> (CloseScope, CloseTargets) {
        let mut jobs = self.take_jobs();
        let Some(ShellJob::Check { scope, targets }) = jobs.pop() else {
            panic!("no check in {jobs:?}");
        };
        assert_eq!(jobs, []);
        self.shell_update(ShellUpdate::Checked {
            scope: scope.clone(),
            work,
        });
        (scope, targets)
    }

    /// Answers a request to close the window as a daemon that finds nothing running in it.
    pub(super) fn close_idle_window(&mut self) {
        let (scope, _) = self.answer_check(IDLE);
        assert_eq!(scope, CloseScope::Window);
        let jobs = self.take_jobs();
        assert!(
            matches!(
                jobs[..],
                [ShellJob::Settle {
                    closes_window: true,
                    ..
                }]
            ),
            "{jobs:?}"
        );
        assert_eq!(self.rt.take_shell_request(), None, "the daemon comes first");
        self.shell_update(ShellUpdate::CloseWindow);
    }

    fn ask_to_close(&mut self) {
        self.rt.update(|s, tx| {
            let live = s.live.clone();
            live.desktop_asked_to_close(s, tx);
        });
        self.wait(0.3);
    }

    fn set_persistence(&self, on: bool) {
        self.rt.state.live.window.borrow_mut().pty_persistence = on;
    }

    pub(super) fn tab_count(&self) -> usize {
        self.rt.state.live.window.borrow().tabs.len()
    }

    pub(super) fn exits(&mut self, pane_id: &str) {
        let pane_id = pane_id.to_string();
        let _ = self
            .rt
            .state
            .live
            .tx
            .try_send(LiveEvent::PtyExited { pane_id });
        self.wait(0.4);
    }

    /// Puts a pane without a shell next to the first one.
    pub(super) fn add_split(&mut self) {
        let mut win = self.rt.state.live.window.borrow_mut();
        let tab = win.active_tab_mut().expect("tab");
        let pane = boxxy_terminal::PaneState::new_blank("other");
        tab.terminal.split_active(Direction::Right, pane);
    }

    fn has_pane(&self, pane_id: &str) -> bool {
        self.rt.state.live.window.borrow().pane(pane_id).is_some()
    }

    /// Opens a second tab, which has no shell, and returns the first one's id.
    pub(super) fn add_tab(&mut self) -> String {
        let mut win = self.rt.state.live.window.borrow_mut();
        let first = win.tabs[0].meta.id.clone();
        win.add_blank_tab();
        first
    }
}

#[test]
fn the_window_asks_and_sends_its_shells_to_the_background() {
    let _serial = serial();
    let mut h = Harness::new("close-window");
    h.set_persistence(false);
    let settings = (*Settings::load()).clone();
    let prefs = h.rt.state.live.prefs.clone();
    prefs.borrow_mut().open(settings, None, Vec::new());

    h.ask_to_close();
    h.ask_to_close();
    let (scope, targets) = h.answer_check(demo_close_work());
    assert_eq!(scope, CloseScope::Window);
    assert_eq!(targets.pids, [1234]);
    assert!(!prefs.borrow().is_open(), "it would cover the question");
    assert!(h.shows("Close Window?") && h.shows("Active AI Agent Session"));

    h.key(Key::Escape, PLAIN);
    h.wait(0.4);
    assert!(!h.has("close-dialog-card"));
    assert_eq!(h.take_jobs(), [], "Cancel leaves everything running");

    h.ask_to_close();
    h.answer_check(demo_close_work());
    h.press("close-background");
    let jobs = h.take_jobs();
    let [
        ShellJob::Settle {
            panes,
            fate: CloseFate::Background,
            closes_window: true,
        },
    ] = &jobs[..]
    else {
        panic!("{jobs:?}");
    };
    assert_eq!(panes[0].pid, Some(1234));
    assert_eq!(panes[0].pane_id, h.pane_id());
}

#[test]
fn a_tab_closes_without_asking_when_nothing_is_lost() {
    let _serial = serial();
    for (persistence, work, expected) in [
        (false, IDLE, CloseFate::Terminate),
        (true, demo_close_work(), CloseFate::Background),
    ] {
        let mut h = Harness::new("close-tab");
        let first = h.add_tab();
        h.set_persistence(persistence);
        let close = WindowAction::TabBar(TabBarAction::CloseTab(first));
        h.rt.state.live.handle_window_action(close);
        assert_eq!(h.tab_count(), 2, "it stays until the check is done");
        h.answer_check(work);
        assert!(!h.has("close-dialog-card"));
        assert_eq!(h.tab_count(), 1);
        assert!(matches!(
            &h.take_jobs()[..],
            [ShellJob::Settle { panes, fate, closes_window: false }]
                if *fate == expected && panes[0].pid == Some(1234)
        ));
    }
}

#[test]
fn a_conversation_in_the_background_is_not_ended_with_its_pane() {
    let _serial = serial();
    let mut h = Harness::new("close-claw");
    let pane_id = h.pane_id();
    let (outbox, _sent) = async_channel::unbounded();
    let attempt = {
        let mut win = h.rt.state.live.window.borrow_mut();
        win.pane_mut(&pane_id).expect("pane").expect_claw_session()
    };
    h.send(ClawUpdate::Reattached {
        pane_id: pane_id.clone(),
        attempt,
        session_id: Some("s1".into()),
        outbox,
    });
    h.assert_drawer_open(true);

    let first = h.add_tab();
    h.set_persistence(true);
    let close = WindowAction::TabBar(TabBarAction::CloseTab(first));
    h.rt.state.live.handle_window_action(close);
    let (_, targets) = h.answer_check(demo_close_work());
    assert_eq!(targets.agents, [(pane_id, "AI Agent".to_string())]);
    let jobs = h.take_jobs();
    assert!(
        matches!(&jobs[..], [ShellJob::Settle { panes, .. }] if panes[0].had_session),
        "{jobs:?}"
    );
}

#[test]
fn the_pill_opens_the_dialog_and_reattach_opens_a_tab() {
    let _serial = serial();
    let mut h = Harness::new("shells");
    assert!(!h.has("hdr-bg-shells"));
    h.shell_update(ShellUpdate::Listed {
        shells: vec![shell(7, "a::0::root"), shell(8, "b::0::root")],
        open: false,
    });
    h.press("hdr-bg-shells");
    assert_eq!(h.take_jobs(), [ShellJob::List { open: true }]);
    h.press("bg-reattach-7");
    assert!(h.has("bg-reattach-8") && !h.has("bg-reattach-7"));
    assert_eq!(h.tab_count(), 2);
    let jobs = h.take_jobs();
    let [ShellJob::Reattach(request)] = &jobs[..] else {
        panic!("{jobs:?}");
    };
    assert_eq!((request.pid, &request.pane_id), (7, &h.pane_id()));
    assert!(request.layout_tag.ends_with("::0::root"));

    h.press("bg-term-8");
    assert!(!h.has("bg-shells-card") && !h.has("hdr-bg-shells"));
    assert_eq!(h.take_jobs(), [ShellJob::Terminate(8)]);

    h.shell_update(ShellUpdate::Listed {
        shells: Vec::new(),
        open: true,
    });
    assert!(!h.has("bg-shells-card") && h.shows("No detached background shells."));
}

#[test]
fn restoring_all_shells_rebuilds_their_splits() {
    let _serial = serial();
    let mut h = Harness::new("restore-all");
    h.shell_update(ShellUpdate::ReattachAll(vec![
        shell(3, "a::1::h"),
        shell(5, "b::0::root"),
        shell(2, "a::0::root"),
    ]));
    assert_eq!(h.tab_count(), 3);
    let mut requests = Vec::new();
    for job in h.take_jobs() {
        let ShellJob::Reattach(request) = job else {
            panic!("{job:?}");
        };
        requests.push(request);
    }
    let pids: Vec<_> = requests.iter().map(|r| r.pid).collect();
    assert_eq!(pids, [2, 3, 5]);
    assert_eq!(requests[0].tab_id, requests[1].tab_id);
    assert_ne!(requests[0].tab_id, requests[2].tab_id);

    // They go back to the same places the next time.
    let again = requests.iter().map(|r| shell(r.pid, &r.layout_tag));
    let tabs = group_by_tab(again.collect());
    assert_eq!(tabs.len(), 2);
    assert_eq!(tabs[0][1].0, Direction::Down);
}

#[test]
fn an_agent_with_a_task_is_listed_once() {
    let task = |pane_id: &str, is_detached| PendingTaskInfo {
        id: uuid::Uuid::new_v4(),
        pane_id: pane_id.into(),
        session_id: String::new(),
        character_id: String::new(),
        character_name: "Kuro".into(),
        character_slug: String::new(),
        task_type: TaskType::Notification,
        payload: "Stretch".into(),
        due_at_unix: 0,
        remaining_secs: 0,
        is_detached,
        pid: None,
    };
    let targets = CloseTargets {
        pids: vec![1],
        pane_ids: HashSet::from(["p1".to_string(), "p2".to_string()]),
        agents: vec![("p1".into(), "Kuro".into()), ("p2".into(), "Levi".into())],
    };
    let tasks = vec![task("p1", false), task("p2", true), task("p9", false)];
    let item = |title: &str, detail: &str| CloseItem {
        title: title.into(),
        detail: detail.into(),
    };
    assert_eq!(
        close_items(vec![(42, "vim".into())], tasks, targets),
        [
            item("vim", "Process 42"),
            item("Stretch", "Reminder by Kuro"),
            item("Levi", "Active AI Agent Session"),
        ]
    );
}

#[test]
fn a_pane_closes_when_its_program_ends() {
    let _serial = serial();
    let mut h = Harness::new("exit-pane");
    h.set_persistence(false);
    let first = h.pane_id();
    h.add_split();
    h.exits(&first);
    assert!(!h.has_pane(&first) && h.has_pane("other"));
    assert_eq!((h.tab_count(), h.pane_id()), (1, "other".to_string()));
    let jobs = h.take_jobs();
    assert!(
        matches!(
            &jobs[..],
            [ShellJob::Settle { panes, fate: CloseFate::Terminate, closes_window: false }]
                if panes[0].pane_id == first && panes[0].pid.is_none()
        ),
        "nothing is asked, and no process is signalled: {jobs:?}"
    );
    h.exits(&first);
    assert_eq!(h.take_jobs(), []);
}

#[test]
fn the_last_pane_takes_its_tab_and_the_last_tab_the_window() {
    let _serial = serial();
    let mut h = Harness::new("exit-tab");
    let first = h.pane_id();
    h.add_tab();
    h.exits(&first);
    assert_eq!(h.tab_count(), 1);
    assert!(!h.has_pane(&first));
    assert_eq!(h.rt.take_shell_request(), None);

    let mut h = Harness::new("exit-window");
    let only = h.pane_id();
    h.exits(&only);
    h.exits(&only);
    let jobs = h.take_jobs();
    assert!(
        matches!(
            jobs[..],
            [ShellJob::Settle {
                closes_window: true,
                ..
            }]
        ),
        "{jobs:?}"
    );
    h.shell_update(ShellUpdate::CloseWindow);
    assert!(h.rt.take_shell_request().is_some());
}

#[test]
fn a_held_pane_keeps_its_output_and_can_still_be_closed() {
    let _serial = serial();
    let mut h = Harness::new("exit-hold");
    let first = h.pane_id();
    h.rt.state.live.set_first_shell(ShellLaunch {
        hold: true,
        ..ShellLaunch::default()
    });
    // The exit is reported before the last output has been read.
    h.exits(&first);
    h.pty.write_all(b"all tests passed").expect("output");
    std::thread::sleep(std::time::Duration::from_millis(100));
    h.wait(0.2);
    assert_eq!(h.take_jobs(), []);
    let snapshot = {
        let win = h.rt.state.live.window.borrow();
        let pane = win.pane(&first).expect("held");
        assert_eq!(pane.pid, None);
        pane.view.render_state.load().export_ansi_snapshot()
    };
    let shown = String::from_utf8_lossy(&snapshot).into_owned();
    assert!(shown.contains("all tests passed"), "{shown}");

    h.ask_to_close();
    h.close_idle_window();
}

#[test]
fn panes_close_with_the_agent_which_reports_no_exit() {
    let _serial = serial();
    let mut h = Harness::new("exit-agent");
    let first = h.pane_id();
    h.add_split();
    let ends = |h: &mut Harness, pane_id: &str| {
        let _ = h.rt.state.live.tx.try_send(LiveEvent::Vte {
            pane_id: pane_id.to_string(),
            event: boxxy_vte::engine::event::Event::Exit,
        });
        h.wait(0.4);
    };
    ends(&mut h, &first);
    assert!(!h.has_pane(&first) && h.has_pane("other"));
    assert!(matches!(&h.take_jobs()[..], [ShellJob::Settle { .. }]));

    // A held pane stays, and hears of its end only once when the agent reports it as well.
    let mut h = Harness::new("exit-agent-hold");
    let held = h.pane_id();
    h.rt.state.live.set_first_shell(ShellLaunch {
        hold: true,
        ..ShellLaunch::default()
    });
    ends(&mut h, &held);
    h.exits(&held);
    assert!(h.has_pane(&held));
    assert_eq!(h.take_jobs(), []);
}

#[test]
fn a_question_about_a_pane_goes_when_its_program_ends() {
    let _serial = serial();
    let mut h = Harness::new("exit-question");
    h.set_persistence(false);
    let first = h.pane_id();
    h.add_split();
    let ask = |h: &mut Harness, pane_id: &str| {
        let tab_id = h.rt.state.live.window.borrow().tabs[0].meta.id.clone();
        let pane_id = pane_id.to_string();
        let scope = CloseScope::Pane { tab_id, pane_id };
        h.rt.state.live.request_close(scope);
    };
    ask(&mut h, &first);
    h.answer_check(demo_close_work());
    assert!(h.shows("Close Pane?"));
    h.exits(&first);
    assert!(!h.has("close-dialog-card"));
    h.take_jobs();

    // The next request is not blocked by the one that went away. By now this is the last pane.
    ask(&mut h, "other");
    h.answer_check(demo_close_work());
    h.press("close-terminate");
    let jobs = h.take_jobs();
    assert!(
        matches!(
            jobs[..],
            [ShellJob::Settle {
                closes_window: true,
                ..
            }]
        ),
        "{jobs:?}"
    );
}

#[test]
fn a_check_that_answers_after_the_exit_opens_no_question() {
    let _serial = serial();
    let mut h = Harness::new("exit-check");
    h.set_persistence(false);
    let first = h.pane_id();
    h.add_split();
    let tab_id = h.rt.state.live.window.borrow().tabs[0].meta.id.clone();
    let pane_id = first.clone();
    h.rt.state
        .live
        .request_close(CloseScope::Pane { tab_id, pane_id });
    let check = h.take_jobs();
    h.exits(&first);
    h.take_jobs();
    let [ShellJob::Check { scope, .. }] = &check[..] else {
        panic!("{check:?}");
    };
    h.shell_update(ShellUpdate::Checked {
        scope: scope.clone(),
        work: demo_close_work(),
    });
    assert!(!h.has("close-dialog-card"));
    let win = h.rt.state.live.window.borrow();
    assert!(!win.close_guard.is_active());
}

#[test]
fn unsaved_bookmark_edits_outlast_the_last_shell() {
    let _serial = serial();
    let mut h = Harness::new("exit-bookmark");
    let only = h.pane_id();
    h.rt.update(|s, _| {
        let mut editor = boxxy_bookmarks::BookmarkEditorState::new_blank();
        editor.name.text = "Deploy".into();
        s.live_bookmark_editor = Some(editor);
    });
    h.frame();
    h.exits(&only);
    assert!(h.has_pane(&only));
    assert_eq!(h.take_jobs(), []);
}
