use boxxy_viewer::ViewerEffect;
use uuid::Uuid;

use super::view::{answer_meta, single_line_preview};
use super::*;

fn agent() -> BtwAgent {
    BtwAgent {
        name: "Levi".into(),
        character_id: "levi".into(),
    }
}

fn exchange(answer: &str, error: Option<&str>) -> BtwExchange {
    BtwExchange {
        agent: agent(),
        question: "why?".into(),
        answer: answer.into(),
        error: error.map(Into::into),
        ..BtwExchange::default()
    }
}

#[test]
fn labels_match_gtk() {
    assert_eq!(answer_meta("", 0), "Side question");
    assert_eq!(answer_meta("GPT-6.1 Terra", 1_850), "GPT-6.1 Terra · 1.8s");
    assert_eq!(answer_meta("Claude Sonnet", 14_600), "Claude Sonnet · 15s");
    assert_eq!(answer_meta("Model X", 75_000), "Model X · 1m 15s");
    assert_eq!(answer_meta("", 2_000), "2.0s");
    assert_eq!(
        single_line_preview("  why   did\n  src/parser.rs  fail? ", 40),
        "why did src/parser.rs fail?"
    );
    assert_eq!(single_line_preview("abcdefghij", 5), "abcde…");
}

#[test]
fn an_answer_waits_until_it_is_opened() {
    let mut btw = BtwState::default();
    let id = btw.start("why?".into(), None);
    assert!(!btw.on_complete(Uuid::new_v4(), exchange("wrong", None)));
    btw.on_progress(Uuid::new_v4(), agent(), Some("Wrong".into()), Some("wrong"));
    assert_eq!(btw.request().map(|r| r.status.as_str()), Some("Thinking…"));
    assert!(btw.viewer.blocks.is_empty());

    btw.on_progress(id, agent(), Some("Reading".into()), Some("Be"));
    btw.on_progress(id, agent(), None, Some("Because"));
    assert_eq!(btw.viewer.raw_markdown, "Because", "text replaces text");
    assert_eq!(btw.request().map(|r| r.status.as_str()), Some("Reading"));

    assert!(btw.on_complete(id, exchange("Because.", None)));
    assert!(!btw.is_open());
    assert_eq!(btw.status, BtwStatus::UnreadReady);
    assert_eq!(btw.apply(BtwAction::Open), None);
    assert_eq!(
        (btw.page, &btw.status),
        (Some(BtwPage::Answer), &BtwStatus::Idle)
    );
    assert_eq!(btw.viewer.raw_markdown, "Because.");
    assert!(!btw.on_complete(id, exchange("again", None)), "only once");

    let copy = btw.apply(BtwAction::Copy);
    let copied = ViewerEffect::Copy("Because.".into());
    assert_eq!(copy, Some(BtwEffect::Viewer(copied)));
    assert!(btw.is_copied());
}

#[test]
fn an_open_dialog_turns_into_the_answer() {
    let mut btw = BtwState::default();
    let id = btw.start("why?".into(), None);
    let _ = btw.apply(BtwAction::Open);
    assert_eq!(btw.page, Some(BtwPage::Answer));
    assert!(!btw.on_complete(id, exchange("Because.", None)));
    assert_eq!(
        (btw.page, &btw.status),
        (Some(BtwPage::Answer), &BtwStatus::Idle)
    );

    let _ = btw.apply(BtwAction::FollowUp);
    assert!(btw.is_asking() && btw.reset_field);
    assert_eq!(btw.follow_up, Some(("why?".into(), "Because.".into())));
    let _ = btw.apply(BtwAction::DropFollowUp);
    assert_eq!(btw.follow_up, None);
    let _ = btw.apply(BtwAction::ShowLast);
    assert_eq!(btw.page, Some(BtwPage::Answer));
}

#[test]
fn a_failed_question_is_retried_with_its_context() {
    let mut btw = BtwState::default();
    let prior = Some(("before".to_string(), "answer".to_string()));
    btw.start("why?".into(), prior.clone());
    btw.fail("offline");
    assert_eq!(btw.status, BtwStatus::UnreadReady);
    let _ = btw.apply(BtwAction::Open);
    assert_eq!(btw.viewer.raw_markdown, "offline");
    assert_eq!(btw.apply(BtwAction::Copy), None);
    let question = "why?".to_string();
    assert_eq!(
        btw.apply(BtwAction::Retry),
        Some(BtwEffect::Ask { question, prior })
    );
    let _ = btw.apply(BtwAction::FollowUp);
    assert_eq!(btw.follow_up, None, "an error is no context");
}

#[test]
fn cancelling_and_resetting_name_the_question() {
    let mut btw = BtwState::default();
    assert_eq!(btw.apply(BtwAction::Cancel), None);
    let id = btw.start("why?".into(), None);
    assert_eq!(btw.apply(BtwAction::Cancel), Some(BtwEffect::Cancel(id)));
    assert!(!btw.is_active_or_unread());
    assert!(!btw.on_complete(id, exchange("late", None)));

    let id = btw.start("why?".into(), None);
    assert_eq!(btw.reset_session(), Some(id));
    assert_eq!(btw.reset_session(), None);
}
