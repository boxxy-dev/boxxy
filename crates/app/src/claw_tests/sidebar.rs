//! The Claw sidebar, its past conversations and reminders, notices, and the shortcuts around it.

use boxxy_claw_ui::{demo_commands, demo_sidebar_state};
use boxxy_db::Db;
use boxxy_db::store::Store;
use boxxy_settings::Settings;
use boxxy_terminal::{ClawEffect, OpenGoal};
use boxxy_window::{SoundCue, ToastKind};
use chrono::Utc;

use super::*;
use crate::sidebar_scene::demo_sessions;

const CTRL_SHIFT: Mods = Mods {
    ctrl: true,
    shift: true,
    ..Mods::NONE
};

/// Puts the demo conversations into the test's own database.
fn seed_sessions() {
    boxxy_sys_utils::runtime().block_on(async {
        let db = Db::new().await.expect("db");
        let store = Store::new(db.pool());
        // The newest is written last.
        for session in demo_sessions().iter().rev() {
            store.delete_session(&session.id).await.expect("delete");
            let id = &session.character_id;
            let title = session.title.as_deref().unwrap_or_default();
            store
                .upsert_session_state(
                    &session.id,
                    id,
                    id,
                    "",
                    title,
                    "[]",
                    "[]",
                    id,
                    "",
                    "",
                    session.pinned,
                    0,
                    0,
                    0.0,
                )
                .await
                .expect("session");
            store
                .add_claw_event(&session.id, "{}")
                .await
                .expect("event");
        }
    });
}

fn saved(id: &str) -> Option<boxxy_db::models::Session> {
    boxxy_sys_utils::runtime().block_on(async {
        let db = Db::new().await.expect("db");
        Store::new(db.pool()).get_session(id).await.expect("read")
    })
}

impl Harness {
    pub(super) fn wait_until(&mut self, what: &str, done: impl Fn(&mut Self) -> bool) {
        for _ in 0..400 {
            self.frame();
            if done(self) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("never happened: {what}");
    }

    /// Clicks once everything has stopped moving.
    pub(super) fn press(&mut self, key: &str) {
        self.wait(0.4);
        self.click(key);
        self.wait(0.4);
    }

    pub(super) fn has(&self, key: &str) -> bool {
        self.rt.find(key).is_some()
    }

    fn open_sidebar(&mut self) {
        {
            let mut win = self.rt.state.live.window.borrow_mut();
            win.sidebar_open = true;
            win.sidebar_tab = SidebarTab::Claw;
        }
        self.wait(0.5);
    }

    /// Answers the last request for a session.
    fn ready(&mut self) -> async_channel::Receiver<Outgoing> {
        let request = self.opened.borrow().last().expect("request").clone();
        let (outbox, sent) = async_channel::unbounded();
        self.send(ClawUpdate::Opened {
            pane_id: request.pane_id.clone(),
            attempt: request.attempt,
            result: Ok((
                OpenOutcome::Ready {
                    session_id: "s9".into(),
                    guard: SubscriptionGuard::new(|| {}),
                },
                outbox,
            )),
        });
        self.event(ClawEngineEvent::Identity {
            agent_name: "Levi".into(),
            character_id: "levi-kujo".into(),
            pinned: false,
            web_search_enabled: true,
            vibe_enabled: false,
            total_tokens: 1_200,
            context_tokens: 1_200,
            context_window: Some(10_000),
            total_cost_usd: 0.5,
        });
        sent
    }

    fn effect(&mut self, pane_id: &str, effect: ClawEffect) {
        let live = self.rt.state.live.clone();
        self.rt
            .update(|_, tx| live.run_claw_effect(pane_id, effect, tx));
        self.frame();
        self.frame();
    }

    fn toasts(&self) -> usize {
        let win = self.rt.state.live.window.borrow();
        let toasts = win.toast_region.queue.iter();
        toasts
            .filter(|t| matches!(t.kind, ToastKind::Character(_)))
            .count()
    }
}

fn past_harness(instance: &str) -> Harness {
    let (catalog, claims) = demo_characters();
    update_caches(catalog, claims, 1);
    let mut h = Harness::with_size(instance, (920.0, 900.0));
    seed_sessions();
    h.open_sidebar();
    h.wait_until("conversations are listed", |h| h.has("past-open-s5"));
    h
}

#[test]
fn past_conversations_are_renamed_pinned_and_deleted() {
    let _serial = serial();
    let mut h = past_harness("claw-sidebar-edit");
    assert!(h.shows("Port the sidebar to Rune"));
    assert!(!h.has("sb-context-panel"));

    // At rest it has nothing to redraw.
    h.wait(1.0);
    let live = h.rt.state.live.clone();
    h.rt.update(|_, tx| assert!(!live.sync_claw_sidebar(100.0, tx)));
    assert_eq!(live.sidebar.borrow().tick_due, None);

    h.press("past-menu-s3");
    h.press("past-menu-rename");
    h.wait(0.3);
    h.type_str("Nightly");
    h.key(Key::Enter, PLAIN);
    h.wait(0.4);
    assert!(!h.has("past-menu-rename"), "saving closes the menu");
    assert!(h.shows("Nightly") && !h.shows("Nightly build"));
    h.wait_until("the name is saved", |_| {
        saved("s3").is_some_and(|s| s.title.as_deref() == Some("Nightly"))
    });

    h.press("past-menu-s3");
    h.press("past-menu-pin");
    h.wait_until("the pin is saved", |_| {
        saved("s3").is_some_and(|s| s.pinned)
    });

    h.press("past-menu-s3");
    h.press("past-menu-delete");
    assert!(!h.has("past-open-s3"));
    let listed = |id: &str| {
        boxxy_sys_utils::runtime().block_on(async {
            let db = Db::new().await.expect("db");
            let list = Store::new(db.pool()).get_all_conversations(100).await;
            list.expect("list").iter().any(|s| s.id == id)
        })
    };
    h.wait_until("it is deleted", |_| !listed("s3"));
    let toast = {
        let win = h.rt.state.live.window.borrow();
        win.toast_region.shown().expect("toast").id.clone()
    };
    h.press(&format!("toast-action-{toast}"));
    h.wait_until("it is back", |h| h.has("past-open-s3"));
    assert!(listed("s3"));

    h.press("past-menu-s5");
    h.press("past-menu-archive");
    h.wait_until("it is in the archive", |h| {
        !h.has("past-open-s5") && h.has("history-archive-open")
    });
    h.press("history-archive-open");
    h.wait_until("the archive shows", |h| h.has("past-open-s5"));
    assert!(!h.has("past-open-s1"));
    h.press("past-menu-s5");
    h.press("past-menu-archive");
    h.press("history-archive-close");
    h.wait_until("it is out again", |h| h.has("past-open-s5"));

    // Escape closes the menu, not the sidebar.
    h.press("past-menu-s1");
    assert!(h.has("past-menu-pin"));
    h.key(Key::Escape, PLAIN);
    h.wait(0.3);
    assert!(!h.has("past-menu-pin") && h.has("past-open-s1"));
    h.assert_pty_silent();
}

#[test]
fn a_past_conversation_continues_in_the_pane() {
    let _serial = serial();
    let mut h = past_harness("claw-sidebar-resume");
    let goal = |h: &Harness| match &h.opened.borrow().last()?.goal {
        OpenGoal::Resume {
            session_id,
            character_id,
            ..
        } => Some((session_id.clone(), character_id.clone())),
        _ => None,
    };

    // Kuro is working somewhere else.
    h.press("past-open-s2");
    assert_eq!(goal(&h), None);

    // Someone else can take over.
    assert!(h.has("past-menu-go-to"));
    assert!(!h.has("past-menu-char-kuro"));
    h.press("past-menu-char-levi-kujo");
    assert_eq!(goal(&h), Some(("s2".into(), Some("levi-kujo".into()))));
    h.assert_drawer_open(true);

    let _sent = h.ready();
    assert!(h.has("claw-sidebar-hero") && h.has("sb-context-panel"));
    assert!(h.shows("1,200 tokens") && h.shows("12% used") && h.shows("$0.50"));

    // A branch goes on in its place.
    let live = h.rt.state.live.clone();
    let (id, session) = (h.pane_id(), {
        let win = live.window.borrow();
        let pane = win.pane(&h.pane_id()).expect("pane");
        let claw = pane.claw.as_ref().expect("claw");
        claw.session.id().expect("session").to_string()
    });
    boxxy_sys_utils::runtime().block_on(async {
        let db = Db::new().await.expect("db");
        let store = Store::new(db.pool());
        let saved = store.ensure_session_exists(&session, "levi-kujo", "Levi", "");
        saved.await.expect("session");
    });
    live.branch_session(&id, session.clone(), 0);
    h.wait_until("the branch is opened", |h| {
        goal(h).is_some_and(|(id, _)| id != "s2" && id != session)
    });
}

#[test]
fn the_last_conversation_continues_in_a_new_tab() {
    let _serial = serial();
    let mut h = past_harness("claw-continue");
    let archive = |ids: &[&str]| {
        boxxy_sys_utils::runtime().block_on(async {
            let db = Db::new().await.expect("db");
            for id in ids {
                let store = Store::new(db.pool());
                store.set_session_archived(id, true).await.expect("archive");
            }
        });
    };
    archive(&["s1", "s2", "s3", "s4"]);
    let dir = tempfile::tempdir().expect("tempdir");
    let cwd = dir.path().to_string_lossy().into_owned();
    let pane = h.pane_id();
    h.rt.state.live.continue_last(Some(cwd.clone()), false);
    h.wait_until("it has a tab", |h| h.pane_id() != pane);
    let goal = h.opened.borrow().last().expect("request").goal.clone();
    assert!(matches!(goal, OpenGoal::Resume { session_id, .. } if session_id == "s5"));

    archive(&["s5"]);
    let pane = h.pane_id();
    let opened = h.opened.borrow().len();
    h.rt.state.live.continue_last(Some(cwd), false);
    h.wait_until("the characters show", |h| h.pane_id() != pane);
    assert_eq!(h.opened.borrow().len(), opened);
    h.assert_drawer_open(true);
}

#[test]
fn the_first_screen_offers_the_last_four_conversations() {
    let _serial = serial();
    let mut h = past_harness("claw-recent");
    let live = h.rt.state.live.clone();
    live.window.borrow_mut().sidebar_open = false;
    // Saved within one second, they have no order in the database.
    live.resume_sessions.borrow_mut().preload(demo_sessions());
    h.open_drawer();
    h.wait_until("they are offered", |h| h.has("picker-recent-s1"));
    assert!(h.has("picker-recent-s2") && h.has("picker-recent-s4"));
    assert!(!h.has("picker-recent-s5"));

    // Kuro is busy, so someone else can go on with this one.
    h.press("picker-recent-s2");
    h.wait_until("the menu opens", |h| h.has("past-menu-char-levi-kujo"));
    assert!(h.opened.borrow().is_empty());
}

#[test]
fn the_last_conversations_have_the_menu_of_the_sidebar() {
    let _serial = serial();
    let mut h = past_harness("claw-recent-menu");
    let live = h.rt.state.live.clone();
    // Saved within one second, they have no order, so only four are left to offer.
    live.change_session(crate::live_history::SessionChange::Archive(
        "s5".into(),
        true,
    ));
    h.wait_until("one is archived", |h| !h.has("past-open-s5"));
    live.window.borrow_mut().sidebar_open = false;
    h.open_drawer();
    h.wait_until("they are offered", |h| h.has("picker-recent-s1"));
    let dots = |h: &Harness, id: &str| format!("picker-menu-{}-{id}", h.pane_id());

    // Escape closes the menu, not the drawer.
    let key = dots(&h, "s1");
    h.press(&key);
    assert!(h.has("past-menu-pin") && h.has("past-menu-delete"));
    assert!(live.window.borrow().keyboard_elsewhere);
    h.key(Key::Escape, PLAIN);
    h.wait(0.4);
    assert!(!h.has("past-menu-pin"));
    h.assert_drawer_open(true);

    h.press(&key);
    h.press("past-menu-rename");
    h.type_str("Sidebar");
    h.key(Key::Enter, PLAIN);
    h.wait_until("the new name shows", |h| h.shows("Sidebar"));
    assert!(!h.has("past-menu-pin"), "saving closes the menu");
    assert_eq!(
        saved("s1").and_then(|s| s.title).as_deref(),
        Some("Sidebar")
    );

    h.press(&key);
    h.press("past-menu-pin");
    h.wait_until("it is unpinned", |_| saved("s1").is_some_and(|s| !s.pinned));

    h.press(&key);
    h.press("past-menu-delete");
    h.wait_until("it is gone", |h| !h.has("picker-recent-s1"));

    // Someone else goes on with it, in this pane.
    let key = dots(&h, "s2");
    h.press(&key);
    h.press("past-menu-continue");
    h.press("past-menu-char-levi-kujo");
    let request = h.opened.borrow().last().expect("request").clone();
    assert_eq!(request.pane_id, h.pane_id());
    assert!(matches!(
        request.goal,
        OpenGoal::Resume { session_id, character_id, .. }
            if session_id == "s2" && character_id.as_deref() == Some("levi-kujo")
    ));
    assert!(!live.window.borrow().sidebar_open);
    h.assert_pty_silent();
}

#[test]
fn a_search_finds_names_and_what_was_said() {
    let _serial = serial();
    let mut h = past_harness("claw-sidebar-search");
    boxxy_sys_utils::runtime().block_on(async {
        let db = Db::new().await.expect("db");
        let event = r#"{"User":{"pane_id":"p","content":"Why is the nightly image so big?"}}"#;
        let store = Store::new(db.pool());
        store.add_claw_event("s5", event).await.expect("event");
    });
    h.press("history-search");
    h.type_str("nightly");
    h.wait_until("both are found", |h| {
        h.has("past-open-s3") && h.has("past-open-s5")
    });
    assert!(!h.has("past-open-s1"));
    assert!(h.shows("Why is the nightly image so big?"));
    h.key(Key::Escape, PLAIN);
    h.wait_until("all are back", |h| h.has("past-open-s1"));
    h.assert_pty_silent();
}

#[test]
fn the_history_shows_during_a_conversation() {
    let _serial = serial();
    let mut h = past_harness("claw-sidebar-pages");
    h.press("past-open-s1");
    let sent = h.ready();
    assert!(h.has("claw-sidebar-hero") && !h.has("past-open-s5"));
    h.press("claw-page-button");
    h.wait_until("conversations are listed", |h| h.has("past-open-s5"));
    assert!(!h.has("claw-sidebar-hero") && !h.has("sb-models-panel"));
    h.press("claw-page-button");
    assert!(h.has("claw-sidebar-hero") && !h.has("past-open-s5"));
    h.press("claw-page-button");
    h.wait_until("they are back", |h| h.has("past-open-s5"));

    // A turn is not interrupted for another conversation.
    let pane = h.pane_id();
    h.event(ClawEngineEvent::AgentThinking {
        is_thinking: true,
        agent_name: "Levi".into(),
        character_id: "levi-kujo".into(),
    });
    h.press("past-open-s5");
    h.wait_until("it has a tab of its own", |h| h.pane_id() != pane);
    let request = h.opened.borrow().last().expect("request").clone();
    assert_eq!(request.pane_id, h.pane_id());
    assert!(matches!(request.goal, OpenGoal::Resume { session_id, .. } if session_id == "s5"));
    drop(sent);
}

#[test]
fn project_rules_open_and_leave_with_their_setting() {
    let _serial = serial();
    let mut h = past_harness("claw-sidebar-rules");
    h.press("past-open-s1");
    let _sent = h.ready();
    assert!(!h.has("sb-rules-panel"));
    let rules = demo_sidebar_state(Utc::now()).project_rules;
    let path = rules.files[0].path.clone();
    h.event(ClawEngineEvent::ProjectRulesChanged(rules));
    h.press("sb-rule-0");
    let opened = h.rt.take_path_requests();
    assert!(format!("{opened:?}").contains(&path), "{opened:?}");

    let _ = Settings::update(|s| s.use_project_instructions = false);
    h.wait(0.2);
    let hidden = !h.has("sb-rules-panel");
    let _ = Settings::update(|s| s.use_project_instructions = true);
    assert!(hidden);
}

#[test]
fn the_sidebar_agrees_with_the_drawer_and_controls_reminders() {
    let _serial = serial();
    let mut h = past_harness("claw-sidebar-tasks");
    h.press("past-open-s1");
    let sent = h.ready();
    let tasks = demo_sidebar_state(Utc::now()).tasks;
    let (interval, single) = (tasks[0].id, tasks[1].id);
    h.event(ClawEngineEvent::TaskStatusChanged {
        agent_name: "Levi".into(),
        character_id: "levi-kujo".into(),
        tasks,
    });
    assert!(h.has(&format!("interval-card-{interval}")));

    h.press(&format!("iv-pause-{interval}"));
    h.press(&format!("task-x-{single}"));
    h.press("tasks-dismiss-all");
    let sent: Vec<_> = std::iter::from_fn(|| sent.try_recv().ok())
        .filter_map(|out| match out {
            Outgoing::Message(msg) => Some(msg),
            _ => None,
        })
        .collect();
    assert!(
        matches!(
            sent[..],
            [
                ClawMessage::TogglePauseTask { task_id: paused },
                ClawMessage::CancelTask { task_id: cancelled },
                ClawMessage::CancelAllTasks,
            ] if paused == interval && cancelled == single
        ),
        "{sent:?}"
    );

    // Countdowns tick only while they can be seen.
    let ticking = |h: &Harness| h.rt.state.live.sidebar.borrow().tick_due.is_some();
    assert!(ticking(&h));
    h.press("claw-page-button");
    assert!(!ticking(&h), "the conversations have no countdowns");
    h.press("claw-page-button");
    assert!(ticking(&h));
    h.rt.state.live.window.borrow_mut().sidebar_open = false;
    h.wait(0.5);
    assert!(!ticking(&h));
    h.open_sidebar();
    assert!(ticking(&h));
    h.event(ClawEngineEvent::TaskStatusChanged {
        agent_name: "Levi".into(),
        character_id: "levi-kujo".into(),
        tasks: Vec::new(),
    });
    assert!(!ticking(&h) && h.has("tasks-empty"));

    // `/clear` tidies the drawer only, so both still show the same usage.
    let composer = boxxy_claw_widget::composer_field_key(&h.pane_id());
    h.press(&composer);
    h.type_str("/clear");
    h.key(Key::Enter, PLAIN);
    h.frame();
    {
        let win = h.rt.state.live.window.borrow();
        let pane = win
            .active_tab()
            .and_then(|t| t.terminal.active_pane())
            .expect("pane");
        let usage = pane.claw.as_ref().expect("claw").usage;
        assert_eq!(win.claw_sidebar.usage, usage);
        assert_eq!(usage.total_tokens, 1_200);
    }

    // `/exit` brings the past conversations back.
    h.type_str("/exit");
    h.key(Key::Enter, PLAIN);
    h.wait_until("conversations are listed", |h| h.has("past-open-s5"));
    assert!(!h.has("claw-sidebar-hero") && !h.has("sb-context-panel"));
}

#[test]
fn running_commands_are_stopped_and_dismissed_and_tick_only_while_seen() {
    let _serial = serial();
    let mut h = past_harness("claw-sidebar-commands");
    h.press("past-open-s1");
    let sent = h.ready();
    let commands = demo_commands(Utc::now());
    h.event(ClawEngineEvent::CommandsChanged(commands.clone()));
    h.press("sb-command-stop-cmd-2");
    h.press("sb-command-x-cmd-1");
    let sent: Vec<_> = std::iter::from_fn(|| sent.try_recv().ok())
        .filter_map(|out| match out {
            Outgoing::Message(msg) => Some(msg),
            _ => None,
        })
        .collect();
    assert!(
        matches!(
            &sent[..],
            [
                ClawMessage::StopCommand { command_id: stopped },
                ClawMessage::DismissCommand { command_id: dismissed },
            ] if stopped == "cmd-2" && dismissed == "cmd-1"
        ),
        "{sent:?}"
    );

    let ticking = |h: &Harness| h.rt.state.live.sidebar.borrow().tick_due.is_some();
    assert!(ticking(&h));
    h.rt.state.live.window.borrow_mut().sidebar_open = false;
    h.wait(0.5);
    assert!(!ticking(&h));
    h.open_sidebar();
    assert!(ticking(&h));

    // With only a result left there is nothing to redraw.
    h.event(ClawEngineEvent::CommandsChanged(vec![commands[0].clone()]));
    assert!(h.shows("Finished Commands") && !ticking(&h));
    let live = h.rt.state.live.clone();
    h.rt.update(|_, tx| assert!(!live.sync_claw_sidebar(100.0, tx)));
    h.event(ClawEngineEvent::CommandsChanged(Vec::new()));
    assert!(!h.has("sb-commands-panel"));
}

#[test]
fn each_shortcut_does_its_own_thing() {
    let _serial = serial();
    let mut h = Harness::new("claw-shortcuts");
    let expanded = || Settings::load().always_show_code_blocks;
    let before = expanded();
    let key = |c: &str| Key::Text(c.into());

    // From the terminal.
    h.key(key("d"), CTRL_SHIFT);
    assert_ne!(expanded(), before);
    h.assert_drawer_open(false);
    h.key(key("/"), CTRL);
    h.assert_drawer_open(true);
    assert_ne!(expanded(), before);

    // From the drawer.
    h.type_str("hi");
    h.key(key("d"), CTRL_SHIFT);
    assert_eq!(expanded(), before);
    assert_eq!(h.text(), "hi");

    // Not behind a dialog.
    h.rt.state.live.window.borrow_mut().bg_shells_dialog.open = true;
    h.frame();
    h.key(key("d"), CTRL_SHIFT);
    h.key(key("b"), CTRL_SHIFT);
    assert_eq!(expanded(), before);
    let id = h.pane_id();
    assert!(
        !h.rt
            .state
            .live
            .window
            .borrow()
            .pane(&id)
            .expect("pane")
            .is_btw_open()
    );
    h.rt.state.live.window.borrow_mut().bg_shells_dialog.open = false;
    h.frame();
    h.key(key("b"), CTRL_SHIFT);
    assert!(
        h.rt.state
            .live
            .window
            .borrow()
            .pane(&id)
            .expect("pane")
            .is_btw_open()
    );

    // The Command Palette runs the same actions.
    let live = h.rt.state.live.clone();
    h.key(Key::Escape, PLAIN);
    h.run_command("win.toggle-claw-code-blocks", None);
    h.run_command("win.bookmarks", None);
    assert_ne!(expanded(), before);
    assert_eq!(live.window.borrow().sidebar_tab, SidebarTab::Bookmarks);
    let _ = Settings::update(|s| s.always_show_code_blocks = before);
}

#[test]
fn a_failed_command_is_diagnosed_only_when_asked() {
    let _serial = serial();
    let mut h = past_harness("claw-lazy-error");
    h.press("past-open-s1");
    let sent = h.ready();
    let id = h.pane_id();
    let failed = |visible| ClawEngineEvent::LazyErrorIndicator {
        visible,
        agent_name: "Levi".into(),
        character_id: "levi-kujo".into(),
    };
    let asked = || {
        std::iter::from_fn(|| sent.try_recv().ok())
            .any(|out| matches!(out, Outgoing::Message(ClawMessage::RequestLazyDiagnosis)))
    };
    let close = |h: &mut Harness| {
        h.rt.state
            .live
            .window
            .borrow_mut()
            .pane_mut(&id)
            .expect("pane")
            .close_claw_drawer();
        h.wait(0.5);
    };
    close(&mut h);
    let pill = format!("pane-{id}-lazy-error");
    h.event(failed(true));
    h.press(&format!("{pill}-dismiss"));
    assert!(!h.has(&format!("{pill}-pill")) && !asked());

    h.event(failed(true));
    h.press(&format!("{pill}-diagnose"));
    assert!(asked());
    h.assert_drawer_open(true);
    assert_eq!(h.overlay_state(), OverlayState::Thinking);
}

#[test]
fn reminders_always_show_and_finished_tasks_only_from_other_tabs() {
    let _serial = serial();
    let mut h = Harness::new("claw-notices");
    let id = h.pane_id();
    h.rt.state.live.window.borrow_mut().window_focused = true;
    let alert = |is_reminder| ClawEffect::Alert {
        agent_name: "Levi".into(),
        character_id: "levi-kujo".into(),
        summary: Some("Stretch".into()),
        is_reminder,
    };
    h.effect(&id, alert(false));
    assert_eq!(h.toasts(), 0);
    let played = |h: &Harness, cue| {
        h.rt.state
            .live
            .window
            .borrow()
            .sound_cues
            .is_initialized(cue)
    };
    assert!(played(&h, SoundCue::Task) && !played(&h, SoundCue::Timer));

    h.effect(&id, alert(true));
    assert_eq!(h.toasts(), 1);
    assert!(played(&h, SoundCue::Timer));
    h.wait(5.0);
    assert_eq!(h.toasts(), 1);
    h.wait(1.5);
    assert_eq!(h.toasts(), 0, "it leaves by itself");

    h.rt.state.live.window.borrow_mut().add_blank_tab();
    h.effect(&id, alert(false));
    assert_eq!(h.toasts(), 1);
}

#[test]
fn escape_belongs_to_whatever_has_the_keyboard_beside_the_sidebar() {
    let _serial = serial();
    let (mut h, _saved) = super::bookmarks::page("claw-sidebar-escape", &[("Tail", "true\n")]);
    h.rt.state.live.window.borrow_mut().hide_headerbar = true;
    h.open_sidebar();
    let open = |h: &Harness| h.rt.state.live.window.borrow().sidebar_open;
    let focused = |h: &mut Harness| {
        let within = std::cell::Cell::new(false);
        h.rt.update(|_, tx| {
            within
                .set(tx.focus_within("bookmarks-search") || tx.focus_within("sidebar-colors-pane"));
        });
        within.get()
    };

    // The shell gets it, and the sidebar stays.
    h.clear_pty();
    h.key(Key::Escape, PLAIN);
    assert_eq!(h.pty_text(), "\x1b");
    assert!(open(&h));

    for (tab, field) in [
        ("sidebar-tab-bookmarks", "bookmarks-search"),
        ("sidebar-tab-colors", "sidebar-colors-search"),
    ] {
        h.press(tab);
        for drawer in [false, true] {
            if drawer {
                h.open_drawer();
            }
            h.press(field);
            h.type_str("zz");
            h.clear_pty();
            h.key(Key::Escape, PLAIN);
            assert!(focused(&mut h), "{field}: the first one clears");
            h.key(Key::Escape, PLAIN);
            assert!(!focused(&mut h), "{field}: the second one lets go");
            h.assert_drawer_open(drawer);
            h.assert_pty_silent();
            assert!(open(&h));
            if drawer {
                h.key(Key::Escape, PLAIN);
                h.wait(0.5);
                h.assert_drawer_open(false);
            }
        }
    }
    h.clear_pty();
    h.key(Key::Text("x".into()), PLAIN);
    assert_eq!(h.pty_text(), "x");
}

#[test]
fn toggling_the_sidebar_resizes_the_terminal_once() {
    let _serial = serial();
    let mut h = Harness::new("claw-sidebar-resize-once");
    h.wait(0.5);
    let id = h.pane_id();
    let columns = |h: &Harness| {
        let win = h.rt.state.live.window.borrow();
        win.pane(&id)
            .expect("pane")
            .view
            .render_state
            .load()
            .columns
    };
    for _ in 0..2 {
        let mut seen = vec![columns(&h)];
        h.click("hdr-sidebar-toggle");
        for _ in 0..40 {
            h.frame();
            std::thread::sleep(std::time::Duration::from_millis(5));
            seen.push(columns(&h));
        }
        seen.dedup();
        assert_eq!(seen.len(), 2, "{seen:?}");
    }
}

#[test]
fn arrow_keys_move_through_the_palettes_and_save_on_release() {
    let _serial = serial();
    let mut h = Harness::new("claw-sidebar-palettes");
    let before = Settings::load().theme.clone();
    let names: Vec<_> = boxxy_themes::list_palettes()
        .iter()
        .map(|p| p.name)
        .collect();
    let active = |h: &Harness| {
        let win = h.rt.state.live.window.borrow();
        win.colors_sidebar.active_palette.clone()
    };
    let on_disk = || {
        let file = boxxy_sys_utils::get_config_dir().join("settings.json");
        let json: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(file).expect("settings")).expect("json");
        json["theme"].as_str().expect("theme").to_string()
    };
    let down = || KeyEvent {
        key: Key::Down,
        mods: PLAIN,
    };
    h.open_sidebar();
    h.press("sidebar-tab-colors");
    // From the top, whichever palette is in use.
    h.press("sidebar-colors-search");
    h.key(Key::Home, PLAIN);
    h.wait(0.5);
    h.clear_pty();

    let row = |i: usize| {
        let id = boxxy_themes::list_palettes()[i].id;
        format!(
            "sidebar-palette-{}",
            id.to_ascii_lowercase().replace(' ', "-")
        )
    };
    h.press(&row(2));
    assert_eq!(active(&h), names[2]);
    assert_eq!(on_disk(), names[2]);
    assert!(h.rt.state.live.window.borrow().keyboard_elsewhere);

    // Held far enough that the clicked row is no longer built.
    for _ in 0..60 {
        h.key(Key::Down, PLAIN);
    }
    assert_eq!(active(&h), names[62]);
    assert_eq!(on_disk(), names[2], "not while the key is held");
    h.rt.key_up(down());
    h.frame();
    assert_eq!(on_disk(), names[62]);
    h.wait(0.5);
    assert!(h.has(&row(62)), "it scrolled along");
    h.key(Key::Up, PLAIN);
    assert_eq!(active(&h), names[61]);

    // Typing searches, and the arrows go through what it finds.
    h.type_str("dracula");
    h.key(Key::Down, PLAIN);
    assert!(active(&h).to_lowercase().contains("dracula"));
    h.assert_pty_silent();

    // Enter goes back to the terminal.
    h.key(Key::Enter, PLAIN);
    h.frame();
    h.assert_pty_silent();
    assert!(!h.rt.state.live.window.borrow().keyboard_elsewhere);
    h.key(Key::Text("x".into()), PLAIN);
    assert_eq!(h.pty_text(), "x");
    let _ = Settings::update(|s| s.theme = before);
}
