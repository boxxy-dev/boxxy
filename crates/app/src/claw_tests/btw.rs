//! The side question's dialog, from each place that opens it.

use boxxy_claw_widget::{BtwPage, BtwState};

use super::composer::messages;
use super::*;

const CTRL_SHIFT: Mods = Mods {
    ctrl: true,
    shift: true,
    ..Mods::NONE
};

impl Harness {
    fn btw<R>(&self, f: impl FnOnce(&BtwState) -> R) -> R {
        let win = self.rt.state.live.window.borrow();
        f(win
            .pane(&self.pane_id())
            .and_then(|p| p.btw())
            .expect("btw"))
    }

    fn page(&self) -> Option<BtwPage> {
        self.btw(|b| b.page)
    }

    fn ask_text(&self) -> String {
        self.rt
            .state
            .live_claw
            .get(&self.pane_id())
            .expect("input")
            .ask
            .text
            .clone()
    }

    pub(super) fn event(&mut self, event: ClawEngineEvent) {
        let (pane_id, attempt) = {
            let opened = self.opened.borrow();
            let request = opened.last().expect("request");
            (request.pane_id.clone(), request.attempt)
        };
        self.send(ClawUpdate::Event {
            pane_id,
            attempt,
            event,
        });
    }

    fn answer(&mut self, answer: &str, error: Option<&str>) {
        let request_id = self.btw(|b| b.request().expect("question").id);
        self.event(ClawEngineEvent::BtwComplete {
            request_id,
            agent_name: "Levi".into(),
            character_id: "levi-kujo".into(),
            question: "why?".into(),
            answer: answer.into(),
            model_label: "Model X".into(),
            duration_ms: 1_500,
            usage: None,
            error: error.map(Into::into),
        });
    }
}

/// The text of each question sent, with what it follows up on.
fn questions(sent: &async_channel::Receiver<Outgoing>) -> Vec<(String, Option<(String, String)>)> {
    messages(sent)
        .into_iter()
        .filter_map(|m| match m {
            ClawMessage::BtwQuery {
                question,
                prior_exchange,
                ..
            } => Some((question, prior_exchange)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_question_goes_from_the_dialog_to_its_answer() {
    let _serial = serial();
    let mut h = Harness::new("claw-btw");
    h.open_drawer();
    h.type_str("draft");
    let mut drain = [0u8; 1024];
    let _ = h.pty.read(&mut drain);

    h.key(Key::Text("b".into()), CTRL_SHIFT);
    assert_eq!(h.page(), Some(BtwPage::Ask));
    h.type_str("why");
    h.key(Key::Enter, SHIFT);
    h.type_str("so?");
    assert_eq!(
        (h.ask_text().as_str(), h.text().as_str()),
        ("why\nso?", "draft")
    );
    h.key(Key::Text("t".into()), CTRL_SHIFT);
    assert_eq!(
        h.rt.state.live.window.borrow().tabs.len(),
        1,
        "no shortcuts behind it"
    );
    h.key(Key::Enter, PLAIN);
    assert_eq!(h.page(), None);
    let sent = h.connect();
    assert_eq!(questions(&sent), [("why\nso?".to_string(), None)]);

    // The keyboard is back in the composer.
    h.frame();
    h.type_str("ed");
    assert_eq!(h.text(), "drafted");
    assert!(h.shows("BTW…"));

    h.answer("Because of **this**.", None);
    assert_eq!(h.page(), None, "an answer waits while a message is written");
    assert!(h.shows("click BTW Ready"));
    assert!(h.shows("BTW Ready"));
    h.click("claw-btw-pill");
    assert!(h.shows("Because of") && h.shows("Model X · 1.5s"));
    h.type_str("c");
    assert!(h.shows("Copied"));
    h.wait(2.5);
    assert!(!h.shows("Copied"));

    h.click("btw-follow-up");
    h.frame();
    assert!(h.shows("Following up on"));
    h.type_str("more");
    h.click("btw-submit");
    let prior = ("why?".to_string(), "Because of **this**.".to_string());
    assert_eq!(questions(&sent), [("more".to_string(), Some(prior))]);
    h.assert_pty_silent();
}

#[test]
fn the_command_and_the_shortcut_ask_next_to_a_running_turn() {
    let _serial = serial();
    let mut h = Harness::new("claw-btw-entry");
    h.open_drawer();
    h.type_str("/btw why?");
    h.key(Key::Enter, PLAIN);
    let sent = h.connect();
    assert_eq!(questions(&sent), [("why?".to_string(), None)]);
    h.event(ClawEngineEvent::AgentThinking {
        agent_name: "Levi".into(),
        character_id: "levi-kujo".into(),
        is_thinking: true,
    });
    assert_eq!(h.overlay_state(), OverlayState::Thinking);

    // Escape closes the dialog without stopping either.
    h.click("claw-btw-pill");
    assert!(h.shows("Cancel Question"));
    h.key(Key::Escape, PLAIN);
    assert_eq!(h.page(), None);
    h.assert_drawer_open(true);
    assert!(h.btw(BtwState::is_loading));
    assert_eq!(h.overlay_state(), OverlayState::Thinking);

    h.click("claw-btw-pill");
    h.click("btw-cancel");
    assert!(!h.btw(BtwState::is_active_or_unread));
    assert!(matches!(
        messages(&sent)[..],
        [ClawMessage::CancelBtw {
            request_id: Some(_)
        }]
    ));
    assert_eq!(h.overlay_state(), OverlayState::Thinking);

    h.key(Key::Text("b".into()), CTRL_SHIFT);
    h.frame();
    assert_eq!(h.page(), Some(BtwPage::Ask));
}

#[test]
fn the_shortcut_opens_a_closed_drawer_and_keeps_early_keys() {
    let _serial = serial();
    let mut h = Harness::new("claw-btw-key");
    let (catalog, claims) = demo_characters();
    update_caches(catalog, claims, 1);
    let mut drain = [0u8; 1024];
    let _ = h.pty.read(&mut drain);
    h.key(Key::Text("b".into()), CTRL_SHIFT);
    h.type_str("quick?");
    let chosen = h.btw(|b| b.agent.character_id.clone());
    assert!(
        !chosen.is_empty(),
        "the picker's choice is named once it has loaded"
    );
    assert_eq!(h.ask_text(), "quick?");
    h.assert_drawer_open(true);
    h.key(Key::Escape, PLAIN);
    assert_eq!(h.page(), None);
    h.assert_drawer_open(true);
    h.assert_pty_silent();
}

#[test]
fn an_answer_opens_by_itself_when_nothing_is_being_written() {
    let _serial = serial();
    let mut h = Harness::new("claw-btw-opens");
    h.open_drawer();
    h.type_str("/btw why?");
    h.key(Key::Enter, PLAIN);
    let _sent = h.connect();
    assert_eq!(h.page(), None);
    h.answer("Because.", None);
    assert_eq!(h.page(), Some(BtwPage::Answer));
    assert!(h.shows("Because.") && !h.shows("BTW Ready"));

    // The keyboard goes back to the composer.
    h.key(Key::Escape, PLAIN);
    h.frame();
    assert_eq!(h.page(), None);
    h.assert_drawer_open(true);
    h.type_str("thanks");
    assert_eq!(h.text(), "thanks");
    h.assert_pty_silent();
}

#[test]
fn an_error_can_be_retried() {
    let _serial = serial();
    let mut h = Harness::new("claw-btw-retry");
    h.open_drawer();
    h.type_str("/btw why?");
    h.key(Key::Enter, PLAIN);
    let sent = h.connect();
    h.click("claw-btw-pill");
    h.answer("", Some("**offline**"));
    assert!(h.shows("offline") && !h.shows("Copy"));
    h.click("btw-retry");
    assert_eq!(h.page(), None);
    assert_eq!(questions(&sent).len(), 2);
    assert!(h.btw(BtwState::is_loading));
}

#[test]
fn files_are_suggested_in_the_question() {
    let _serial = serial();
    let mut h = Harness::new("claw-btw-files");
    let dir = tempfile::tempdir().expect("dir");
    std::fs::write(dir.path().join("notes.md"), "x").expect("file");
    h.set_cwd(dir.path());
    h.key(Key::Text("b".into()), CTRL_SHIFT);
    h.frame();
    h.type_str("read @no");
    for _ in 0..200 {
        h.frame();
        if h.btw(|b| b.ask.list.open) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(h.shows("notes.md"));
    h.key(Key::Escape, PLAIN);
    assert!(!h.btw(|b| b.ask.list.open));
    assert_eq!(h.page(), Some(BtwPage::Ask));
    h.type_str("t");
    h.key(Key::Enter, PLAIN);
    assert_eq!(h.ask_text(), "read @notes.md ");
    assert_eq!(h.page(), Some(BtwPage::Ask));
}

#[test]
fn a_long_answer_scrolls_inside_the_window() {
    let _serial = serial();
    let mut h = Harness::new("claw-btw-long");
    h.open_drawer();
    h.type_str(&format!("/btw {}", "why ".repeat(300)));
    h.key(Key::Enter, PLAIN);
    let _sent = h.connect();
    h.answer(&"A paragraph of the answer.\n\n".repeat(80), None);
    h.frame();
    let rect = |key: &str| {
        let elements = h.rt.elements();
        let found = elements.iter().find(|e| e.key.as_deref() == Some(key));
        found.unwrap_or_else(|| panic!("no {key}")).rect
    };
    let (dialog, close, answer) = (
        rect("btw-dialog"),
        rect("btw-done"),
        rect("btw-answer-scroll"),
    );
    assert!(
        dialog[1] >= 0.0 && dialog[1] + dialog[3] <= 600.0,
        "{dialog:?}"
    );
    assert!(
        close[1] + close[3] <= dialog[1] + dialog[3],
        "{close:?} in {dialog:?}"
    );
    assert!(
        answer[3] > 100.0 && answer[1] + answer[3] <= close[1],
        "{answer:?}"
    );
}

#[test]
fn input_methods_do_not_learn_from_incognito() {
    let _serial = serial();
    let mut h = Harness::new("claw-incognito-typing");
    h.open_drawer();
    h.type_str("hello");
    h.frame();
    assert!(!h.rt.core().ime_private());
    for _ in 0.."hello".len() {
        h.key(Key::Backspace, PLAIN);
    }
    h.type_str("/incognito my secret");
    h.frame();
    assert!(h.rt.core().ime_private(), "before it is sent");

    h.key(Key::Enter, PLAIN);
    h.frame();
    assert_eq!(h.text(), "");
    h.type_str("more");
    h.frame();
    assert!(h.rt.core().ime_private());

    h.key(Key::Text("b".into()), CTRL_SHIFT);
    h.frame();
    assert_eq!(h.page(), Some(BtwPage::Ask));
    h.type_str("why");
    h.frame();
    assert!(h.rt.core().ime_private(), "side questions too");
}
