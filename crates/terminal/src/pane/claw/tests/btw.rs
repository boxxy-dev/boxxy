//! Side questions next to the conversation.

use boxxy_claw_widget::{BtwAction, BtwPage, BtwStatus};

use super::*;

/// The question in flight.
pub(super) fn btw_id(pane: &PaneState) -> Uuid {
    pane.btw().and_then(|b| b.request()).expect("question").id
}

fn act(pane: &mut PaneState, action: BtwAction) -> Vec<ClawEffect> {
    pane.apply_claw_action(OverlayAction::Btw(action), false)
}

fn complete(request_id: Uuid, answer: &str, error: Option<&str>) -> Ev {
    Ev::BtwComplete {
        request_id,
        agent_name: NAME.into(),
        character_id: ID.into(),
        question: "why?".into(),
        answer: answer.into(),
        model_label: "Model X".into(),
        duration_ms: 1_500,
        usage: None,
        error: error.map(Into::into),
    }
}

/// The questions sent, with what they follow up on.
fn questions(rx: &async_channel::Receiver<Outgoing>) -> Vec<(String, Option<(String, String)>)> {
    std::iter::from_fn(|| rx.try_recv().ok())
        .filter_map(|out| match out {
            Outgoing::Btw {
                question, prior, ..
            } => Some((question, prior)),
            _ => None,
        })
        .collect()
}

#[test]
fn a_question_leaves_the_running_turn_alone() {
    let (mut pane, rx) = active();
    pane.open_claw_with_extracted_text(None);
    reduce(&mut pane, user("work"));
    reduce(&mut pane, thinking(true));
    let rows = pane.claw_timeline().unwrap().total_virtual_rows();

    assert!(pane.submit_claw(submission("/btw why?"), false).is_empty());
    assert!(!pane.is_btw_open(), "asking does not open the dialog");
    let id = btw_id(&pane);
    assert_eq!(questions(&rx), [("why?".to_string(), None)]);
    reduce(&mut pane, complete(Uuid::new_v4(), "stale", None));
    assert_eq!(btw_id(&pane), id);
    assert!(reduce(&mut pane, complete(id, "Because.", None)).is_empty());
    assert_eq!(pane.btw().unwrap().status, BtwStatus::UnreadReady);
    assert!(
        !pane.is_btw_open(),
        "the window decides whether it may open"
    );
    assert!(matches!(
        &pane.present_btw_answer(false)[..],
        [ClawEffect::Notify { title, .. }] if title.contains("click BTW Ready")
    ));
    assert_eq!(pane.btw().unwrap().status, BtwStatus::UnreadReady);

    assert_eq!(overlay(&pane), OverlayState::Thinking);
    assert_eq!(pane.claw_timeline().unwrap().total_virtual_rows(), rows);

    assert!(pane.present_btw_answer(true).is_empty());
    assert_eq!(pane.btw().unwrap().page, Some(BtwPage::Answer));
    act(&mut pane, BtwAction::FollowUp);
    pane.submit_btw("  and then? ", false);
    let prior = ("why?".to_string(), "Because.".to_string());
    assert_eq!(questions(&rx), [("and then?".to_string(), Some(prior))]);
}

#[test]
fn a_second_question_opens_the_first_and_stays_in_the_composer() {
    let (mut pane, rx) = active();
    pane.submit_claw(submission("/btw one"), false);
    let id = btw_id(&pane);
    pane.submit_claw(submission("/btw two"), false);
    assert_eq!(btw_id(&pane), id);
    assert_eq!(pane.btw().unwrap().page, Some(BtwPage::Answer));
    let mut edit = TextEdit::new("");
    pane.overlay_mut().msgbar.apply_pending(&mut edit);
    assert_eq!(edit.text, "/btw two");
    assert_eq!(questions(&rx).len(), 1);

    assert!(matches!(
        act(&mut pane, BtwAction::Cancel)[..],
        [ClawEffect::Post(ClawMessage::CancelBtw { request_id: Some(r) })] if r == id
    ));
    assert!(!pane.is_btw_open());
}

#[test]
fn without_a_session_the_character_is_claimed_first() {
    let mut pane = PaneState::new_blank("p1");
    let request = open_request(pane.submit_claw(submission("/btw why?"), false));
    let id = btw_id(&pane);
    let (tx, rx) = async_channel::unbounded();
    pane.claw_opened(request.attempt, ready("s1"), tx);
    assert_eq!(btw_id(&pane), id);
    assert_eq!(questions(&rx).len(), 1);
    assert_eq!(overlay(&pane), OverlayState::Idle);

    // Losing the session ends the question, which can then be asked again.
    pane.claw_link_lost(request.attempt, "gone".into());
    let last = pane.btw().unwrap().last.clone().expect("exchange");
    assert_eq!(last.error.as_deref(), Some("gone"));
    act(&mut pane, BtwAction::Open);
    let request = open_request(act(&mut pane, BtwAction::Retry));
    assert!(!pane.is_btw_open());
    pane.claw_open_failed(request.attempt, "no daemon".into());
    let btw = pane.btw().unwrap();
    assert_eq!(btw.status, BtwStatus::UnreadReady);
    assert_eq!(btw.last.as_ref().unwrap().question, "why?");
}

#[test]
fn a_failed_resume_keeps_the_question_already_asked() {
    let (mut pane, _rx) = active();
    pane.submit_claw(submission("/btw why?"), false);
    let id = btw_id(&pane);
    let request = open_request(pane.submit_claw(submission("/resume old"), false));
    pane.claw_open_failed(request.attempt, "no".into());
    assert_eq!(btw_id(&pane), id);
}

#[test]
fn a_closed_drawer_announces_the_answer() {
    let (mut pane, _rx) = active();
    pane.submit_claw(submission("/btw why?"), false);
    let id = btw_id(&pane);
    let effects = reduce(&mut pane, complete(id, "", Some("offline")));
    assert!(matches!(
        &effects[..],
        [ClawEffect::Notify { title, .. }] if title.starts_with("Levi answered your /btw question")
    ));
    assert!(pane.present_btw_answer(true).is_empty(), "told only once");
    assert!(!drawer_open(&pane) && !pane.is_btw_open());
}

#[test]
fn leaving_the_conversation_cancels_the_question() {
    let (mut pane, rx) = active();
    pane.submit_claw(submission("/btw why?"), false);
    pane.open_btw();
    let effects = reduce(&mut pane, Ev::RestoreHistory(Vec::new()));
    assert!(matches!(
        effects[..],
        [ClawEffect::Post(ClawMessage::CancelBtw { .. })]
    ));
    assert!(!pane.is_btw_open());

    pane.submit_claw(submission("/btw again"), false);
    let _ = questions(&rx);
    pane.submit_claw(submission("/exit"), false);
    assert!(matches!(
        rx.try_recv(),
        Ok(Outgoing::Message(ClawMessage::CancelBtw { .. }))
    ));
    assert!(!pane.btw().unwrap().is_active_or_unread());
}
