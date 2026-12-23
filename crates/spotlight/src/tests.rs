use boxxy_claw_protocol::ClawEngineEvent;
use rune::{Env, Key, KeyEvent, Mods, TextEdit, Tx};

use crate::agent::{Command, Event};
use crate::demo::{assistant, conversation, online, opened, registry, user};
use crate::history::History;
use crate::service::{SpotlightAction, SpotlightRequest};
use crate::session::{Body, Session};
use crate::state::Spotlight;
use crate::surface::{SIZE, needs_window, window};
use crate::view::on_key;

fn sent(s: &mut Spotlight) -> Vec<Command> {
    std::mem::take(&mut s.unsent)
}

/// Whether the last request for a conversation was for a new one, by character.
fn last_open(commands: &[Command]) -> Option<(&str, bool)> {
    commands.iter().rev().find_map(|c| match c {
        Command::Open {
            character_id,
            force_new,
            ..
        } => Some((character_id.as_str(), *force_new)),
        _ => None,
    })
}

fn parks(commands: &[Command]) -> usize {
    commands
        .iter()
        .filter(|c| matches!(c, Command::Leave { park: true }))
        .count()
}

fn current(s: &Spotlight) -> &str {
    s.session.as_ref().map_or("", |s| &s.character_id)
}

fn event(s: &mut Spotlight, event: ClawEngineEvent) {
    let session_id = s.session.as_ref().expect("open").session_id.clone();
    s.apply(
        Event::Claw {
            session_id,
            event: Box::new(event),
        },
        &mut Tx::default(),
    );
}

fn thinking(is_thinking: bool) -> ClawEngineEvent {
    serde_json::from_value(serde_json::json!({
        "AgentThinking": { "agent_name": "Niko", "character_id": "id-niko-una", "is_thinking": is_thinking }
    }))
    .expect("parses")
}

fn answer(text: &str) -> ClawEngineEvent {
    serde_json::from_value(serde_json::json!({
        "DiagnosisComplete": { "agent_name": "Niko", "character_id": "id-niko-una", "diagnosis": text }
    }))
    .expect("parses")
}

fn press(s: &mut Spotlight, key: Key, mods: Mods) -> bool {
    on_key(s, &KeyEvent { key, mods }, &mut Tx::default())
}

/// Niko's conversation, open with one question and its answer.
fn chatting() -> Spotlight {
    let mut s = Spotlight::default();
    online(&mut s);
    opened(
        &mut s,
        conversation(vec![user("Hi"), assistant("Hello.", None)]),
    );
    sent(&mut s);
    s
}

#[test]
fn only_gnome_on_wayland_needs_a_window() {
    assert!(needs_window("GNOME", true));
    assert!(needs_window("ubuntu:GNOME", true));
    assert!(!needs_window("GNOME", false));
    assert!(!needs_window("KDE", true));
    assert!(!needs_window("COSMIC", true));
    assert!(!needs_window("", true));
}

#[test]
fn requests_may_leave_out_what_they_do_not_need() {
    let request: SpotlightRequest = serde_json::from_str("{}").expect("parses");
    assert_eq!(request, SpotlightRequest::default());
    assert!(request.options.always_new);
    let request: SpotlightRequest = serde_json::from_str(
        r#"{"action":"start","always_new":false,"default_character":"kuro","max_height":700}"#,
    )
    .expect("parses");
    assert_eq!(request.action, SpotlightAction::Start);
    assert!(!request.options.always_new);
    assert_eq!(request.options.default_character.as_deref(), Some("kuro"));
}

#[test]
fn waits_for_the_agent_and_then_opens_what_was_asked_for() {
    let mut s = Spotlight::default();
    s.present(Some("kuro".into()));
    assert!(matches!(
        sent(&mut s)[..],
        [Command::Refresh, Command::StartAgent]
    ));
    let mut tx = Tx::default();
    s.apply(Event::Online(true), &mut tx);
    s.apply(Event::Registry(registry(1)), &mut tx);
    assert_eq!(current(&s), "id-kuro");
    assert_eq!(last_open(&s.unsent), Some(("id-kuro", false)));
}

#[test]
fn starts_a_new_conversation_only_with_a_character_that_has_none() {
    let mut s = Spotlight::default();
    online(&mut s);
    assert_eq!(last_open(&s.unsent), Some(("id-niko-una", true)));
    s.open_character("id-kuro");
    assert_eq!(last_open(&s.unsent), Some(("id-kuro", false)));

    let mut s = Spotlight::default();
    s.options.always_new = false;
    online(&mut s);
    assert_eq!(last_open(&s.unsent), Some(("id-niko-una", false)));
}

#[test]
fn opens_the_default_character_and_else_the_last_one() {
    let mut s = Spotlight::default();
    s.apply(Event::LastCharacter("bee".into()), &mut Tx::default());
    s.apply(Event::Online(true), &mut Tx::default());
    s.apply(Event::Registry(registry(1)), &mut Tx::default());
    s.present(None);
    assert_eq!(current(&s), "id-bee");
    s.hidden();
    s.options.default_character = Some("ada".into());
    s.present(None);
    assert_eq!(current(&s), "id-ada");
}

#[test]
fn an_answer_to_an_older_request_is_dropped() {
    let mut s = Spotlight::default();
    online(&mut s);
    let old = s.session.as_ref().expect("opening").epoch;
    s.open_character("id-bee");
    s.apply(
        Event::Opened {
            epoch: old,
            result: Ok(conversation(vec![user("Hi")])),
        },
        &mut Tx::default(),
    );
    let session = s.session.as_ref().expect("opening");
    assert!(!session.ready && session.items.is_empty());
}

#[test]
fn sends_the_prompt_and_shows_it_once() {
    let mut s = chatting();
    s.prompt = TextEdit::new("  What now? ");
    s.prompt.focused = true;
    assert!(press(&mut s, Key::Enter, Mods::NONE));
    assert!(matches!(&sent(&mut s)[..], [Command::Send { text, .. }] if text == "What now?"));
    assert!(s.prompt.text.is_empty());
    let echo = serde_json::json!({ "UserMessage": { "content": "What now?" } });
    event(&mut s, serde_json::from_value(echo).expect("parses"));
    let session = s.session.as_ref().expect("open");
    assert_eq!(session.items.len(), 3);
    assert!(session.thinking);

    // Nothing can be sent while it works.
    s.prompt = TextEdit::new("More");
    s.prompt.focused = true;
    press(&mut s, Key::Enter, Mods::NONE);
    assert!(s.unsent.is_empty());
    assert_eq!(s.prompt.text, "More");
}

#[test]
fn a_running_turn_is_followed_while_hidden_and_announced() {
    let mut s = chatting();
    event(&mut s, thinking(true));
    s.hidden();
    assert_eq!(parks(&sent(&mut s)), 0);
    event(&mut s, answer("Done."));
    assert!(matches!(sent(&mut s)[..], [Command::ReplyReady]));
    s.present(None);
    assert_eq!(s.session.as_ref().expect("kept").items.len(), 3);
    s.hidden();
    assert_eq!(parks(&sent(&mut s)), 1);
    assert!(s.session.is_none());
}

#[test]
fn hiding_keeps_the_prompt() {
    let mut s = chatting();
    s.prompt = TextEdit::new("half a question");
    s.hidden();
    s.present(None);
    assert_eq!(s.prompt.text, "half a question");
    assert!(s.prompt.focused);
}

#[test]
fn follows_a_conversation_into_the_terminal_and_back() {
    let mut s = chatting();
    let mut tx = Tx::default();
    let mut taken = registry(2);
    taken.catalog[0].status = boxxy_claw_protocol::characters::CharacterStatus::Active {
        pane_id: "pane-9".into(),
    };
    let mut claim = taken.claims[0].clone();
    claim.character_id = "id-niko-una".into();
    claim.holder_id = "pane-9".into();
    claim.session_id = "session-1".into();
    taken.claims.push(claim);
    s.apply(Event::Registry(taken), &mut tx);
    let session = s.session.as_ref().expect("open");
    assert_eq!(session.pane_id.as_deref(), Some("pane-9"));
    assert!(!s.can_exit() && !s.can_start_new());

    // The pane closes, so Spotlight takes it over.
    sent(&mut s);
    s.apply(Event::Registry(registry(3)), &mut tx);
    assert_eq!(last_open(&s.unsent), Some(("id-niko-una", false)));
}

#[test]
fn an_old_registry_does_not_replace_a_newer_one() {
    let mut s = chatting();
    let mut old = registry(0);
    old.catalog.clear();
    s.apply(Event::Registry(old), &mut Tx::default());
    assert_eq!(s.catalog.len(), 6);
}

#[test]
fn an_agent_that_restarts_brings_the_conversation_back() {
    let mut s = chatting();
    let mut tx = Tx::default();
    s.apply(Event::Online(false), &mut tx);
    assert!(s.session.is_none() && s.catalog.is_empty());
    s.apply(Event::Online(true), &mut tx);
    s.apply(Event::Registry(registry(1)), &mut tx);
    assert_eq!(current(&s), "id-niko-una");
}

#[test]
fn keys_work_as_in_the_extension() {
    let mut s = chatting();
    assert!(press(&mut s, Key::Tab, Mods::CTRL));
    assert_eq!(current(&s), "id-levi-kujo");
    assert!(press(&mut s, Key::Tab, Mods::CTRL.union(Mods::SHIFT)));
    assert!(press(&mut s, Key::Text("5".into()), Mods::ALT));
    assert_eq!(current(&s), "id-bee");

    assert!(press(&mut s, Key::Command('k'), Mods::CTRL));
    assert_eq!(s.picked, Some(4));
    press(&mut s, Key::Down, Mods::NONE);
    assert_eq!(s.picked, Some(0));
    press(&mut s, Key::Right, Mods::NONE);
    press(&mut s, Key::Enter, Mods::NONE);
    assert_eq!(current(&s), "id-levi-kujo");
    assert!(s.picked.is_none() && s.prompt.focused);

    let mut s = chatting();
    assert!(press(&mut s, Key::Command('n'), Mods::CTRL));
    assert_eq!(last_open(&s.unsent), Some(("id-niko-una", true)));
    let mut s = chatting();
    assert!(press(&mut s, Key::Command('w'), Mods::CTRL));
    assert!(matches!(&sent(&mut s)[..], [.., Command::Close(id)] if id == "id-niko-una"));
}

#[test]
fn continuing_sends_what_is_typed_first() {
    let mut s = chatting();
    s.prompt = TextEdit::new("Go on");
    assert!(press(&mut s, Key::Enter, Mods::CTRL));
    assert!(matches!(
        sent(&mut s)[..],
        [
            Command::Send { .. },
            Command::Leave { park: false },
            Command::Continue { .. },
        ]
    ));
}

#[test]
fn history_goes_back_and_ends_with_the_draft() {
    let mut history = History::default();
    history.add("three");
    history.merge(vec!["one".into(), "two".into(), "two".into()]);
    assert_eq!(history.older("draft").as_deref(), Some("three"));
    assert_eq!(history.older("three").as_deref(), Some("two"));
    assert_eq!(history.older("two").as_deref(), Some("one"));
    assert_eq!(history.older("one").as_deref(), Some("one"));
    assert_eq!(history.newer().as_deref(), Some("two"));
    assert_eq!(history.newer().as_deref(), Some("three"));
    assert_eq!(history.newer().as_deref(), Some("draft"));
    assert_eq!(history.newer(), None);
}

#[test]
fn a_command_is_shown_as_code_whatever_it_contains() {
    let mut session = Session::default();
    session.opened(conversation(vec![assistant("Run:", Some("echo '```'"))]));
    let Body::Assistant {
        viewer,
        has_command,
        ..
    } = &session.items[0].body
    else {
        panic!("not an answer");
    };
    assert!(has_command);
    assert_eq!(viewer.raw_markdown, "Run:\n\n````shell\necho '```'\n````");
}

#[test]
fn draws_without_a_display() {
    let env = Env::new(true, 1.0);
    let mut rt = window().headless_runtime(SIZE, env);
    rt.frame(0.0);
}
