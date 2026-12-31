use std::cell::RefCell;
use std::io::Read;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::rc::Rc;

use boxxy_claw_protocol::characters::{CharacterClaim, CharacterInfo, update_caches};
use boxxy_claw_protocol::{ClawEngineEvent, ClawMessage};
use boxxy_claw_widget::{CharacterPickerState, OverlayState};
use boxxy_store::StoreClient;
use boxxy_terminal::{Direction, OpenOutcome, OpenRequest, Outgoing, SubscriptionGuard};
use boxxy_vte::terminal::TerminalBackend;
use boxxy_window::SidebarTab;
use rune::{Env, Key, KeyEvent, Mods, Runtime};

use crate::BootstrapState;
use crate::claw_scene::demo_characters;
use crate::live::LiveEvent;
use crate::live_claw::ClawUpdate;
use crate::live_close::ShellJob;
use crate::live_news::NewsJob;
use crate::startup_tests::LIVE_GLOBAL_STATE_LOCK;

mod bookmarks;
mod btw;
mod closing;
mod commands;
mod composer;
mod context_menu;
mod converse;
mod long_history;
mod media;
mod news;
mod palette;
mod proposals;
mod self_update;
mod shell_focus;
mod sidebar;
mod store;
mod store_skills;
mod tab_info;
mod tab_overview;
mod windows;
mod zoom;

const PLAIN: Mods = Mods::NONE;
const SHIFT: Mods = Mods {
    shift: true,
    ..Mods::NONE
};
const CTRL: Mods = Mods {
    ctrl: true,
    ..Mods::NONE
};

/// A live app whose shell is a socket, so tests can see every byte sent to the PTY.
struct Harness {
    rt: Runtime<BootstrapState>,
    pty: UnixStream,
    /// Sessions the app asked for, in place of a daemon.
    opened: Rc<RefCell<Vec<OpenRequest>>>,
    /// Work for the daemon that the app asked for.
    shell_jobs: Rc<RefCell<Vec<ShellJob>>>,
    news_jobs: Rc<RefCell<Vec<NewsJob>>>,
}

impl Harness {
    fn new(instance: &str) -> Self {
        Self::with_size(instance, (920.0, 600.0))
    }

    fn with_size(instance: &str, size: (f32, f32)) -> Self {
        boxxy_sys_utils::configure_dev_options(boxxy_sys_utils::CliDevOverrides {
            dev: true,
            ephemeral: true,
            instance: Some(instance.to_string()),
            ..Default::default()
        });
        let _ = std::fs::create_dir_all(boxxy_sys_utils::get_config_dir());
        let _tokio = boxxy_sys_utils::runtime().enter();
        let (master, pty) = UnixStream::pair().expect("socket pair");
        pty.set_nonblocking(true).expect("nonblocking");
        let (vte_tx, _vte_rx) = async_channel::unbounded();
        let backend = TerminalBackend::from_fd(vte_tx, OwnedFd::from(master));
        let rt = crate::build_app(None).headless_runtime(size, Env::new(true, 1.0));
        rt.state
            .live
            .window
            .borrow_mut()
            .active_tab_mut()
            .and_then(|t| t.terminal.active_pane_mut())
            .expect("pane")
            .attach_backend(1234, backend);
        let opened = Rc::new(RefCell::new(Vec::new()));
        let record = opened.clone();
        *rt.state.live.claw_opener.borrow_mut() =
            Rc::new(move |_, request| record.borrow_mut().push(request));
        let shell_jobs = Rc::new(RefCell::new(Vec::new()));
        let record = shell_jobs.clone();
        *rt.state.live.shell_runner.borrow_mut() =
            Rc::new(move |_, job| record.borrow_mut().push(job));
        let news_jobs = Rc::new(RefCell::new(Vec::new()));
        let record = news_jobs.clone();
        *rt.state.live.news_runner.borrow_mut() =
            Rc::new(move |_, job| record.borrow_mut().push(job));
        // Tests must not depend on the network.
        *rt.state.live.store.client.borrow_mut() = Some(StoreClient::with_paths(
            "file:///nonexistent",
            std::env::temp_dir(),
        ));
        let mut h = Self {
            rt,
            pty,
            opened,
            shell_jobs,
            news_jobs,
        };
        h.frame();
        h
    }

    fn frame(&mut self) {
        self.rt.frame(0.016);
    }

    fn wait(&mut self, secs: f64) {
        for _ in 0..(secs / 0.016) as usize {
            self.frame();
        }
    }

    fn key(&mut self, key: Key, mods: Mods) {
        self.rt.key(KeyEvent { key, mods });
        self.frame();
    }

    fn type_str(&mut self, s: &str) {
        for c in s.chars() {
            self.key(Key::Text(c.to_string()), PLAIN);
        }
    }

    fn open_drawer(&mut self) {
        self.rt.update(|s, _| {
            s.live
                .window
                .borrow_mut()
                .active_tab_mut()
                .and_then(|t| t.terminal.active_pane_mut())
                .expect("pane")
                .open_claw_with_extracted_text(None);
        });
        self.frame();
        self.frame();
    }

    fn pane_id(&self) -> String {
        let win = self.rt.state.live.window.borrow();
        win.active_tab()
            .expect("tab")
            .terminal
            .active_pane_id
            .clone()
    }

    fn text(&self) -> String {
        let id = self.pane_id();
        let input = self.rt.state.live_claw.get(&id).expect("composer");
        input.composer.text.clone()
    }

    fn send(&mut self, update: ClawUpdate) {
        let _ = self
            .rt
            .state
            .live
            .tx
            .try_send(LiveEvent::Claw(Box::new(update)));
        self.frame();
        self.frame();
    }

    fn overlay_state(&self) -> OverlayState {
        let win = self.rt.state.live.window.borrow();
        let pane = win.pane(&self.pane_id()).expect("pane");
        pane.aux
            .as_ref()
            .expect("aux")
            .claw_overlay
            .overlay_state
            .clone()
    }

    fn assert_drawer_open(&self, open: bool) {
        let win = self.rt.state.live.window.borrow();
        let pane = win.pane(&self.pane_id()).expect("pane");
        assert_eq!(pane.is_claw_drawer_visible(), open);
    }

    fn shows(&self, text: &str) -> bool {
        self.rt
            .elements()
            .iter()
            .any(|e| e.text.as_deref().is_some_and(|t| t.contains(text)))
    }

    fn assert_pty_silent(&mut self) {
        std::thread::sleep(std::time::Duration::from_millis(30));
        let mut buf = [0u8; 256];
        if let Ok(n) = self.pty.read(&mut buf) {
            panic!("PTY received {:?}", String::from_utf8_lossy(&buf[..n]));
        }
    }
}

fn serial() -> std::sync::MutexGuard<'static, ()> {
    LIVE_GLOBAL_STATE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[test]
fn composer_edits_natively_without_reaching_the_pty() {
    let _serial = serial();
    let mut h = Harness::new("claw-composer");
    let mut drain = [0u8; 1024];
    let _ = h.pty.read(&mut drain);
    h.open_drawer();

    // Middle of the text.
    h.type_str("helo");
    h.key(Key::Left, PLAIN);
    h.type_str("l");
    assert_eq!(h.text(), "hello");

    // Select and replace, then undo.
    h.key(Key::End, PLAIN);
    h.key(Key::Left, SHIFT);
    h.key(Key::Left, SHIFT);
    h.type_str("p");
    assert_eq!(h.text(), "help");
    h.key(Key::Text("z".into()), CTRL);
    assert_eq!(h.text(), "hello");

    // Newline, then a pill deleted by one Backspace.
    h.key(Key::End, PLAIN);
    h.key(Key::Enter, SHIFT);
    h.type_str("x");
    assert_eq!(h.text(), "hello\nx");
    let id = h.pane_id();
    h.rt.update(|s, _| {
        let mut win = s.live.window.borrow_mut();
        let aux = win.pane_mut(&id).expect("pane").aux_mut();
        let edit = &mut s.live_claw.get_mut(&id).expect("composer").composer;
        aux.claw_overlay
            .msgbar
            .insert_pasted_text(edit, "one\ntwo\nthree")
            .expect("paste");
    });
    h.frame();
    assert_eq!(h.text(), "hello\nx [Pasted ~3 lines] ");
    h.key(Key::Backspace, PLAIN);
    h.key(Key::Backspace, PLAIN);
    assert_eq!(h.text(), "hello\nx ");

    h.key(Key::Enter, PLAIN);
    assert_eq!(h.text(), "");
    h.assert_pty_silent();
}

#[test]
fn escape_closes_the_popup_before_the_drawer_then_keys_return_to_the_shell() {
    let _serial = serial();
    let mut h = Harness::new("claw-escape");
    h.open_drawer();
    h.type_str("/in");
    let open = |h: &Harness| {
        let id = h.pane_id();
        let win = h.rt.state.live.window.borrow();
        let aux = win.pane(&id).unwrap().aux.as_ref().unwrap();
        (
            aux.claw_drawer_open,
            aux.claw_overlay.msgbar.autocomplete.open,
        )
    };
    assert_eq!(open(&h), (true, true));
    h.key(Key::Escape, PLAIN);
    assert_eq!(open(&h), (true, false));
    h.key(Key::Escape, PLAIN);
    assert!(!open(&h).0);
    h.assert_pty_silent();

    h.frame();
    h.type_str("k");
    std::thread::sleep(std::time::Duration::from_millis(50));
    let mut buf = [0u8; 16];
    let n = h.pty.read(&mut buf).expect("shell input");
    assert_eq!(&buf[..n], b"k");
    assert_eq!(h.text(), "/in");
}

#[test]
fn composer_grows_then_scrolls() {
    let _serial = serial();
    let mut h = Harness::new("claw-grow");
    h.open_drawer();
    let height = |h: &Harness| {
        h.rt.elements()
            .iter()
            .find(|e| e.key.as_deref() == Some("msgbar-input-box"))
            .map(|e| e.rect[3])
            .expect("composer")
    };
    let settle = |h: &mut Harness| {
        for _ in 0..90 {
            h.frame();
        }
    };
    settle(&mut h);
    let one = height(&h);
    for _ in 0..4 {
        h.key(Key::Enter, SHIFT);
    }
    settle(&mut h);
    let five = height(&h);
    for _ in 0..20 {
        h.key(Key::Enter, SHIFT);
    }
    settle(&mut h);
    let many = height(&h);
    assert!(five > one * 2.0, "{one} -> {five}");
    assert!(many > five && many < one * 9.0, "{five} -> {many}");
}

#[test]
fn closing_or_switching_panes_mid_edit_is_safe() {
    let _serial = serial();
    let mut h = Harness::new("claw-close");
    let first = h.pane_id();
    h.rt.update(|s, _| s.live.split_active_pane(Direction::Right));
    h.frame();
    let second = h.pane_id();
    assert_ne!(first, second);
    h.open_drawer();
    h.type_str("abc");
    assert_eq!(h.text(), "abc");

    // Moving to the other pane takes focus off the composer but keeps the draft.
    h.rt.update(|s, _| {
        let mut win = s.live.window.borrow_mut();
        win.active_tab_mut().unwrap().terminal.focus_pane(&first);
    });
    h.frame();
    h.frame();
    h.type_str("q");
    let draft = |h: &Harness| {
        h.rt.state
            .live_claw
            .get(&second)
            .map(|i| i.composer.text.clone())
    };
    assert_eq!(draft(&h).as_deref(), Some("abc"));

    h.rt.update(|s, _| {
        let mut win = s.live.window.borrow_mut();
        win.active_tab_mut().unwrap().terminal.focus_pane(&second);
    });
    h.open_drawer();
    h.type_str("d");
    assert_eq!(h.text(), "abcd");
    h.rt.update(|s, _| {
        let mut win = s.live.window.borrow_mut();
        assert!(win.active_tab_mut().unwrap().terminal.close_pane(&second));
    });
    h.key(Key::Text("e".into()), PLAIN);
    h.frame();
    assert!(draft(&h).is_none());
}

#[test]
fn submit_shows_the_reply_and_returns_to_idle() {
    let _serial = serial();
    let mut h = Harness::new("claw-reply");
    h.open_drawer();
    h.type_str("first");
    h.key(Key::Enter, PLAIN);
    h.type_str("second");
    h.key(Key::Enter, PLAIN);
    assert_eq!(h.overlay_state(), OverlayState::Thinking);
    let request = {
        let opened = h.opened.borrow();
        assert_eq!(opened.len(), 1, "one session for both prompts");
        opened[0].clone()
    };

    let (outbox, sent) = async_channel::unbounded();
    let (pane_id, attempt) = (request.pane_id, request.attempt);
    h.send(ClawUpdate::Opened {
        pane_id: pane_id.clone(),
        attempt,
        result: Ok((
            OpenOutcome::Ready {
                session_id: "s1".into(),
                guard: SubscriptionGuard::new(|| {}),
            },
            outbox,
        )),
    });
    let queries: Vec<String> = std::iter::from_fn(|| sent.try_recv().ok())
        .filter_map(|out| match out {
            Outgoing::Prompt(p) => Some(p.text),
            _ => None,
        })
        .collect();
    assert_eq!(queries, ["first", "second"]);

    let agent = || ("Levi".to_string(), "levi".to_string());
    let events = [
        ClawEngineEvent::UserMessage {
            content: "first".into(),
            images: Vec::new(),
            text_attachments: Vec::new(),
        },
        ClawEngineEvent::AgentThinking {
            is_thinking: true,
            agent_name: agent().0,
            character_id: agent().1,
        },
        ClawEngineEvent::DiagnosisComplete {
            agent_name: agent().0,
            character_id: agent().1,
            diagnosis: "Hello from Levi".into(),
            trace: Vec::new(),
            usage: None,
            typewriter: false,
        },
    ];
    for event in events {
        h.send(ClawUpdate::Event {
            pane_id: pane_id.clone(),
            attempt,
            event,
        });
    }
    assert_eq!(h.overlay_state(), OverlayState::Idle);
    assert!(h.shows("Hello from Levi"));

    // Losing the daemon mid-turn gives the unanswered prompt back.
    h.send(ClawUpdate::LinkLost {
        pane_id,
        attempt,
        message: "boxxy-agent stopped".into(),
    });
    assert_eq!(h.text(), "second");
    h.assert_pty_silent();
}

#[test]
fn a_failed_claim_restores_the_prompt_and_can_be_retried() {
    let _serial = serial();
    let mut h = Harness::new("claw-fail");
    h.open_drawer();
    h.type_str("hello");
    h.key(Key::Enter, PLAIN);
    assert_eq!(h.text(), "");
    let first = h.opened.borrow()[0].clone();
    h.send(ClawUpdate::Opened {
        pane_id: first.pane_id,
        attempt: first.attempt,
        result: Err("no daemon".into()),
    });
    assert_eq!(h.overlay_state(), OverlayState::Idle);
    assert_eq!(h.text(), "hello");
    assert!(h.shows("Could not start the conversation"));

    h.key(Key::Enter, PLAIN);
    assert_eq!(h.opened.borrow().len(), 2);
    assert_ne!(h.opened.borrow()[1].attempt, first.attempt);
}

#[test]
fn spawned_agent_gets_its_own_pane_and_the_source_still_answers() {
    let _serial = serial();
    let mut h = Harness::new("claw-spawn");
    let source = h.pane_id();
    let (outbox, sent) = async_channel::unbounded();
    let attempt = {
        let mut win = h.rt.state.live.window.borrow_mut();
        win.pane_mut(&source).expect("pane").expect_claw_session()
    };
    h.send(ClawUpdate::Reattached {
        pane_id: source.clone(),
        attempt,
        session_id: Some("s1".into()),
        outbox,
    });
    h.send(ClawUpdate::Event {
        pane_id: source.clone(),
        attempt,
        event: ClawEngineEvent::RequestSpawnAgent {
            source_agent_name: "Levi".into(),
            location: boxxy_claw_protocol::SpawnLocation::VerticalSplit,
            intent: None,
            request_id: None,
        },
    });
    assert_ne!(h.pane_id(), source);
    let request_id = uuid::Uuid::new_v4();
    h.send(ClawUpdate::Event {
        pane_id: source,
        attempt,
        event: ClawEngineEvent::RequestScrollback {
            agent_name: "Levi".into(),
            character_id: "levi".into(),
            target_pane_id: None,
            max_lines: 10,
            offset_lines: 0,
            request_id,
        },
    });
    let reply = sent.try_recv().expect("scrollback reply");
    let reply = boxxy_sys_utils::runtime().block_on(reply.into_message());
    assert!(matches!(reply, ClawMessage::ScrollbackReply { request_id: r, .. } if r == request_id));
}

#[test]
fn two_escapes_interrupt_a_turn_and_one_expires() {
    let _serial = serial();
    let mut h = Harness::new("claw-escape-turn");
    h.open_drawer();
    h.type_str("hi");
    h.key(Key::Enter, PLAIN);
    assert_eq!(h.overlay_state(), OverlayState::Thinking);

    h.key(Key::Escape, PLAIN);
    h.frame();
    assert!(h.shows("Press Escape again to interrupt"));
    h.wait(3.4);
    assert!(!h.shows("Press Escape again to interrupt"));
    assert_eq!(h.overlay_state(), OverlayState::Thinking);

    h.key(Key::Escape, PLAIN);
    assert_eq!(h.overlay_state(), OverlayState::Thinking);
    h.key(Key::Escape, PLAIN);
    assert_eq!(h.overlay_state(), OverlayState::Idle);
    h.type_str("next");
    assert_eq!(h.text(), "next");
    h.key(Key::Escape, PLAIN);
    h.assert_drawer_open(false);
}

#[test]
fn an_idle_drawer_asks_for_no_frames() {
    let _serial = serial();
    let mut h = Harness::new("claw-idle");
    h.open_drawer();
    for _ in 0..120 {
        h.frame();
    }
    assert_eq!(h.rt.state.live.claw_timer_due.get(), None);
    let id = h.pane_id();
    let win = h.rt.state.live.window.borrow();
    let pane = win.pane(&id).expect("pane");
    assert!(pane.is_claw_drawer_visible());
    drop(win);
    // The drawer covers the pane.
    let rect = |key: &str| {
        h.rt.elements()
            .iter()
            .find(|e| e.key.as_deref() == Some(key))
            .map_or_else(|| panic!("no {key}"), |e| e.rect)
    };
    assert_eq!(rect("terminal-overlay"), rect(&format!("pane-{id}")));
    let (input, actions) = (rect("msgbar-root"), rect("overlay-action-row"));
    assert!(input[1] + input[3] <= actions[1]);
}

#[test]
fn action_buttons_start_left_and_the_bug_toggles_the_sidebar() {
    let _serial = serial();
    let mut h = Harness::new("claw-actions");
    h.open_drawer();
    h.type_str("/btw why?");
    h.key(Key::Enter, PLAIN);
    let left = |key: &str| {
        let elements = h.rt.elements();
        let found = elements.iter().find(|e| e.key.as_deref() == Some(key));
        found.unwrap_or_else(|| panic!("no {key}")).rect[0]
    };
    let row = left("overlay-action-row");
    let (bug, btw) = (left("overlay-open-sidebar"), left("claw-btw-pill"));
    assert!(bug - row < 1.0 && bug < btw, "{row} {bug} {btw}");
    assert!(!h.has("overlay-ok"), "nothing was said yet");

    let sidebar = |h: &Harness| {
        let win = h.rt.state.live.window.borrow();
        (win.sidebar_open, win.sidebar_tab)
    };
    h.click("overlay-open-sidebar");
    assert_eq!(sidebar(&h), (true, SidebarTab::Claw));
    h.wait(0.5);
    h.click("overlay-open-sidebar");
    assert!(!sidebar(&h).0);

    // From another page it switches to Claw first.
    h.wait(0.5);
    {
        let mut win = h.rt.state.live.window.borrow_mut();
        win.sidebar_open = true;
        win.sidebar_tab = SidebarTab::Colors;
    }
    h.wait(0.5);
    h.click("overlay-open-sidebar");
    assert_eq!(sidebar(&h), (true, SidebarTab::Claw));
}

/// Opens the drawer on the demo characters: Kuro works in another pane.
fn picker_harness(instance: &str) -> Harness {
    let (catalog, claims) = demo_characters();
    update_caches(catalog, claims, 1);
    let mut h = Harness::new(instance);
    // The last conversation would select its character.
    let sessions = &h.rt.state.live.resume_sessions;
    sessions.borrow_mut().preload(Vec::new());
    h.open_drawer();
    h
}

impl Harness {
    fn picker(&self) -> CharacterPickerState {
        let win = self.rt.state.live.window.borrow();
        let pane = win.pane(&self.pane_id()).expect("pane");
        pane.aux.as_ref().expect("aux").claw_overlay.picker.clone()
    }

    fn placeholder(&self) -> String {
        let win = self.rt.state.live.window.borrow();
        let pane = win.pane(&self.pane_id()).expect("pane");
        pane.aux.as_ref().expect("aux").claw_overlay.placeholder()
    }

    fn selected(&self) -> Option<String> {
        self.picker().selected_id
    }

    fn click(&mut self, key: &str) {
        let (x, y) = self.rt.find(key).unwrap_or_else(|| panic!("no {key}"));
        self.rt.pointer_down(x, y);
        self.rt.pointer_up(x, y);
        self.frame();
        self.frame();
    }

    fn registry_changed(&mut self, catalog: Vec<CharacterInfo>, claims: Vec<CharacterClaim>) {
        update_caches(catalog, claims, 2);
        let _ = self.rt.state.live.tx.try_send(LiveEvent::CharactersChanged);
        self.frame();
        self.frame();
    }
}

#[test]
fn picker_follows_claims_and_catalog() {
    let _serial = serial();
    let mut h = picker_harness("claw-picker");
    assert_eq!(h.picker().cards.len(), 5);
    assert_eq!(h.selected().as_deref(), Some("niko-una"));
    assert_eq!(h.placeholder(), "Message Niko Una...");
    assert!(h.shows("In use"));

    // A character working elsewhere cannot be picked.
    h.click("char-card-kuro");
    assert_eq!(h.selected().as_deref(), Some("niko-una"));

    // Picking one moves the cursor into the composer.
    h.click("char-card-levi-kujo");
    assert_eq!(h.selected().as_deref(), Some("levi-kujo"));
    assert_eq!(h.placeholder(), "Message Levi Kujo...");
    h.type_str("hi");
    assert_eq!(h.text(), "hi");

    // Another pane takes Levi, and Kuro becomes free.
    let (catalog, mut claims) = demo_characters();
    claims[0].character_id = "levi-kujo".into();
    h.registry_changed(catalog.clone(), claims.clone());
    assert_eq!(h.selected().as_deref(), Some("niko-una"));
    assert!(h.picker().cards.iter().any(|c| c.id == "kuro" && !c.in_use));

    // The chosen character is removed.
    h.registry_changed(catalog[1..].to_vec(), claims);
    assert_eq!(h.picker().cards.len(), 4);
    assert_eq!(h.selected().as_deref(), Some("kuro"));

    // Every character is taken: the choice stays, and no card can be picked.
    let taken: Vec<_> = catalog
        .iter()
        .map(|c| CharacterClaim {
            character_id: c.config.id.clone(),
            holder_id: format!("pane-of-{}", c.config.id),
            ..demo_characters().1.remove(0)
        })
        .collect();
    h.registry_changed(catalog, taken);
    assert!(h.picker().cards.iter().all(|c| c.in_use));
    assert_eq!(h.selected().as_deref(), Some("kuro"));
}

#[test]
fn picker_links_open_characters_and_the_store() {
    let _serial = serial();
    let mut h = picker_harness("claw-picker-links");
    h.rt.wheel(460.0, 300.0, -400.0);
    h.wait(1.0);
    h.click("picker-link-store");
    assert!(h.rt.state.live.window.borrow().store_dialog.is_open());

    let mut h = picker_harness("claw-picker-links-2");
    h.rt.wheel(460.0, 300.0, -400.0);
    h.wait(1.0);
    h.click("picker-link-characters");
    assert!(h.rt.state.live.prefs.borrow().is_open());
    assert!(h.shows("Characters"));
}

#[test]
fn picker_works_from_the_keyboard_and_leaves_when_rows_arrive() {
    let _serial = serial();
    let mut h = picker_harness("claw-picker-keys");
    for _ in 0..40 {
        let focused = h.rt.elements().into_iter().find(|e| e.focused);
        if focused.is_some_and(|e| e.key.as_deref() == Some("char-card-levi-kujo")) {
            break;
        }
        h.key(Key::Tab, PLAIN);
    }
    h.key(Key::Enter, PLAIN);
    assert_eq!(h.selected().as_deref(), Some("levi-kujo"));

    let pane_id = h.pane_id();
    h.rt.update(|s, _| {
        let mut win = s.live.window.borrow_mut();
        let pane = win.pane_mut(&pane_id).expect("pane");
        let _ = boxxy_terminal::reduce(
            pane,
            ClawEngineEvent::UserMessage {
                content: "hello".into(),
                images: Vec::new(),
                text_attachments: Vec::new(),
            },
        );
    });
    h.frame();
    h.frame();
    assert!(h.rt.find("character-picker").is_none());
    assert!(h.picker().cards.is_empty());
}
