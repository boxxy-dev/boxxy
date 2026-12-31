use boxxy_claw_protocol::{
    AgentStatus, ClawEngineEvent as Ev, ClawMessage, DiffKind, FileDiff, PersistentClawRow,
    QueuedPromptSummary, SpawnLocation, TurnTraceItem, UsageWrapper,
};
use boxxy_claw_ui::TimelineAction;
use boxxy_claw_widget::{
    AttachmentContent, AttachmentPayload, ComposerDraft, ComposerSubmission, EscapeOutcome,
    IndicatorAction, MsgBarAction, OverlayAction, OverlayState, Proposal, VibePrompt,
};
use rune::TextEdit;
use uuid::Uuid;

use super::*;
use crate::agent_manager::SubscriptionGuard;

mod btw;

use btw::btw_id;

const NAME: &str = "Levi";
const ID: &str = "levi";

fn submission(text: &str) -> ComposerSubmission {
    ComposerSubmission {
        payload: AttachmentPayload {
            text: text.into(),
            images: Vec::new(),
            image_meta: Vec::new(),
        },
        draft: ComposerDraft {
            edit: TextEdit::new(text),
            attachments: Default::default(),
        },
    }
}

fn open_request(effects: Vec<ClawEffect>) -> OpenRequest {
    match effects.into_iter().next() {
        Some(ClawEffect::Open(request)) => request,
        other => panic!("expected Open, got {other:?}"),
    }
}

fn ready(id: &str) -> OpenOutcome {
    OpenOutcome::Ready {
        session_id: id.into(),
        guard: SubscriptionGuard::new(|| {}),
    }
}

/// A pane with session `s1` open.
fn active() -> (PaneState, async_channel::Receiver<Outgoing>) {
    let mut pane = PaneState::new_blank("p1");
    let attempt = pane.expect_claw_session();
    let (tx, rx) = async_channel::unbounded();
    pane.claw_opened(attempt, ready("s1"), tx);
    (pane, rx)
}

fn overlay(pane: &PaneState) -> OverlayState {
    let aux = pane.aux.as_ref().expect("aux");
    aux.claw_overlay.overlay_state.clone()
}

fn drawer_open(pane: &PaneState) -> bool {
    pane.is_claw_drawer_visible()
}

fn thinking(is_thinking: bool) -> Ev {
    Ev::AgentThinking {
        is_thinking,
        agent_name: NAME.into(),
        character_id: ID.into(),
    }
}

fn user(content: &str) -> Ev {
    Ev::UserMessage {
        content: content.into(),
        images: Vec::new(),
        text_attachments: Vec::new(),
    }
}

fn delta(text: &str) -> Ev {
    Ev::AssistantTextDelta {
        agent_name: NAME.into(),
        character_id: ID.into(),
        text: text.into(),
    }
}

fn done(text: &str) -> Ev {
    Ev::DiagnosisComplete {
        agent_name: NAME.into(),
        character_id: ID.into(),
        diagnosis: text.into(),
        trace: Vec::new(),
        usage: None,
        typewriter: false,
    }
}

fn command(target: Option<&str>, auto_approve: bool) -> Ev {
    Ev::ProposeTerminalCommand {
        agent_name: NAME.into(),
        character_id: ID.into(),
        command: "ls".into(),
        explanation: "List files".into(),
        rule: None,
        trust_folder: None,
        cwd: None,
        target_pane_id: target.map(Into::into),
        target_pane_label: None,
        auto_approve,
        usage: None,
    }
}

/// The composer text once everything waiting to go back into it is there.
fn restored(pane: &mut PaneState) -> String {
    let mut edit = TextEdit::new("");
    pane.overlay_mut().msgbar.apply_pending(&mut edit);
    edit.text.clone()
}

fn prompts(rx: &async_channel::Receiver<Outgoing>) -> Vec<String> {
    std::iter::from_fn(|| rx.try_recv().ok())
        .filter_map(|out| match out {
            Outgoing::Prompt(p) => Some(p.text),
            _ => None,
        })
        .collect()
}

#[test]
fn submitting_twice_while_claiming_opens_one_session_in_order() {
    let mut pane = PaneState::new_blank("p1");
    let request = open_request(pane.submit_claw(submission("one"), false));
    assert!(pane.submit_claw(submission("two"), false).is_empty());
    assert_eq!(overlay(&pane), OverlayState::Thinking);

    let (tx, rx) = async_channel::unbounded();
    pane.claw_opened(request.attempt, ready("s1"), tx);
    assert_eq!(prompts(&rx), ["one", "two"]);
    assert_eq!(pane.claw_mut().session.id(), Some("s1"));
    assert!(pane.claw_mut().session.accepts(request.attempt));
    assert!(!pane.claw_mut().session.accepts(request.attempt + 1));
}

#[test]
fn a_failed_claim_restores_every_prompt_and_leaves_thinking() {
    let mut pane = PaneState::new_blank("p1");
    let request = open_request(pane.submit_claw(submission("one"), false));
    pane.submit_claw(submission("two"), false);
    // A result for some other attempt changes nothing.
    assert!(pane.claw_open_failed(99, "old".into()).is_empty());
    assert_eq!(overlay(&pane), OverlayState::Thinking);

    let effects = pane.claw_open_failed(request.attempt, "no daemon".into());
    assert!(matches!(effects[..], [ClawEffect::Notify { .. }]));
    assert_eq!(overlay(&pane), OverlayState::Idle);
    assert!(!pane.is_claw_active);
    assert_eq!(restored(&mut pane), "one\n\ntwo");
}

#[test]
fn losing_the_daemon_restores_only_what_was_not_started() {
    let (mut pane, _rx) = active();
    pane.submit_claw(submission("/undo"), false);
    pane.submit_claw(submission("one"), false);
    pane.submit_claw(submission("two"), false);
    reduce(&mut pane, user("one"));
    reduce(&mut pane, delta("Partial"));
    let attempt = pane.claw_mut().last_attempt;
    pane.claw_link_lost(attempt, "gone".into());
    assert_eq!(restored(&mut pane), "two");
    assert_eq!(overlay(&pane), OverlayState::Idle);
    let timeline = pane.claw_timeline().expect("rows");
    assert!(!timeline.live_turn.active);
    assert_eq!(timeline.full_rows.len(), 2, "the partial answer is kept");
    // The next message starts over.
    open_request(pane.submit_claw(submission("again"), false));
}

#[test]
fn incognito_needs_a_fresh_pane_and_sends_no_context() {
    let mut pane = PaneState::new_blank("p1");
    pane.working_dir = Some("/secret".into());
    let request = open_request(pane.submit_claw(submission("/incognito hi"), true));
    assert_eq!(request.goal, OpenGoal::Incognito);
    assert!(!request.vibe);
    let (tx, rx) = async_channel::unbounded();
    pane.claw_opened(request.attempt, ready("s1"), tx);
    pane.submit_claw(submission("more"), false);
    for expected in ["hi", "more"] {
        let Ok(Outgoing::Prompt(p)) = rx.try_recv() else {
            panic!("expected a prompt");
        };
        assert_eq!((p.text.as_str(), p.cwd.as_str()), (expected, ""));
        assert!(p.snapshot.is_none());
    }

    let effects = pane.submit_claw(submission("/incognito again"), false);
    assert!(matches!(effects[..], [ClawEffect::Notify { .. }]));
    assert_eq!(restored(&mut pane), "/incognito again");
}

#[test]
fn resume_keeps_the_old_session_unless_the_new_one_opens() {
    let (mut pane, _rx) = active();
    let first = pane.claw_mut().last_attempt;
    let request = open_request(pane.submit_claw(submission("/resume s2"), false));
    assert_eq!(
        request.goal,
        OpenGoal::Resume {
            session_id: "s2".into(),
            current: Some("s1".into()),
            character_id: None,
        }
    );
    pane.claw_open_failed(request.attempt, "no".into());
    assert_eq!(pane.claw_mut().session.id(), Some("s1"));
    assert!(pane.claw_mut().session.accepts(first));
    assert!(pane.is_claw_active);
    assert_eq!(restored(&mut pane), "/resume s2");

    // Open in a detached shell: that shell is brought back instead.
    let request = open_request(pane.submit_claw(submission("/resume s2"), false));
    let (tx, _out) = async_channel::unbounded();
    let outcome = OpenOutcome::RestoreShell {
        pid: 7,
        cwd: "/x".into(),
    };
    let effects = pane.claw_opened(request.attempt, outcome, tx);
    assert!(matches!(
        effects[..],
        [ClawEffect::ReattachShell { pid: 7, .. }]
    ));
    assert_eq!(pane.claw_mut().session.id(), Some("s1"));

    // From the sidebar, the drawer opens for it, and closes when it is shown somewhere else.
    pane.close_claw_drawer();
    let request = open_request(pane.resume_claw_session("s2", Some("kuro".into())));
    assert!(matches!(
        &request.goal,
        OpenGoal::Resume { character_id: Some(id), .. } if id == "kuro"
    ));
    assert!(pane.is_claw_drawer_visible());
    let (tx, _out) = async_channel::unbounded();
    pane.claw_opened(request.attempt, OpenOutcome::FocusedElsewhere, tx);
    assert!(!pane.is_claw_drawer_visible());

    let request = open_request(pane.submit_claw(submission("/resume s3"), false));
    let (tx, _out) = async_channel::unbounded();
    pane.claw_opened(request.attempt, ready("s3"), tx);
    assert_eq!(pane.claw_mut().session.id(), Some("s3"));
    assert!(!pane.claw_mut().session.accepts(first));
}

#[test]
fn identity_and_status_events_update_the_pane() {
    let (mut pane, _rx) = active();
    reduce(
        &mut pane,
        Ev::Identity {
            agent_name: NAME.into(),
            character_id: ID.into(),
            pinned: true,
            web_search_enabled: true,
            vibe_enabled: false,
            total_tokens: 10,
            context_tokens: 5,
            context_window: Some(0),
            total_cost_usd: f64::NAN,
        },
    );
    let usage = pane.claw_mut().usage;
    assert_eq!((usage.total_tokens, usage.context_tokens), (10, 5));
    assert_eq!((usage.context_window, usage.cost_usd), (None, 0.0));
    assert!(pane.is_pinned && pane.is_web_search && !pane.is_vibe);
    assert_eq!(pane.passive_badge.character_name.as_deref(), Some(NAME));

    reduce(&mut pane, Ev::PinStatusChanged(false));
    reduce(&mut pane, Ev::WebSearchStatusChanged(false));
    reduce(&mut pane, Ev::VibeStatusChanged(true));
    let bar = &pane.aux.as_ref().unwrap().claw_overlay.msgbar;
    assert!(!bar.is_pinned && !bar.is_web_search && bar.is_vibe);

    reduce(
        &mut pane,
        Ev::UsageUpdated {
            total_tokens: 20,
            context_tokens: 8,
            context_window: Some(100),
            total_cost_usd: 0.5,
        },
    );
    assert_eq!(pane.claw_mut().usage.context_window, Some(100));
    reduce(
        &mut pane,
        Ev::SessionStateChanged {
            agent_name: NAME.into(),
            character_id: ID.into(),
            status: AgentStatus::Sleep,
        },
    );
    assert_eq!(pane.session_status, AgentStatus::Sleep);
    assert!(pane.aux.as_ref().unwrap().claw_overlay.msgbar.is_sleep);
}

#[test]
fn the_cache_share_survives_clear_and_follows_a_resumed_conversation() {
    let mut pane = PaneState::new_blank("p1");
    let answer = |cached| PersistentClawRow::Diagnosis {
        pane_id: "p".into(),
        agent_name: Some(NAME.into()),
        character_id: Some(ID.into()),
        content: "Done.".into(),
        trace: Vec::new(),
        usage: Some(UsageWrapper::from_raw(
            Some(1_000),
            Some(10),
            None,
            None,
            cached,
            None,
        )),
    };
    let label = |pane: &mut PaneState| pane.claw_mut().usage.cache_label();

    reduce(
        &mut pane,
        Ev::RestoreHistory(vec![answer(None), answer(Some(900))]),
    );
    assert_eq!(label(&mut pane).as_deref(), Some("90% cached"));
    reduce(&mut pane, Ev::RestoreHistory(Vec::new()));
    assert_eq!(label(&mut pane).as_deref(), Some("90% cached"));
    reduce(&mut pane, Ev::RestoreHistory(vec![answer(None)]));
    assert_eq!(label(&mut pane), None);
}

#[test]
fn a_turn_streams_then_settles_into_one_row() {
    let (mut pane, _rx) = active();
    reduce(&mut pane, user("hi"));
    reduce(&mut pane, thinking(true));
    assert_eq!(overlay(&pane), OverlayState::Thinking);
    assert!(drawer_open(&pane));
    reduce(
        &mut pane,
        Ev::ToolCallStarted {
            agent_name: NAME.into(),
            character_id: ID.into(),
            tool_name: "file_read".into(),
        },
    );
    // Deltas carry the whole text so far.
    reduce(&mut pane, delta("Hel"));
    reduce(&mut pane, delta("Hello"));
    let live = &pane.claw_timeline().unwrap().live_turn;
    assert_eq!(live.streamed_prose, "Hello");
    assert!(live.working);

    let effects = reduce(&mut pane, done("Hello!"));
    assert!(matches!(effects[..], [ClawEffect::Bell]));
    reduce(&mut pane, thinking(false));
    assert_eq!(overlay(&pane), OverlayState::Idle);
    let timeline = pane.claw_timeline().unwrap();
    assert_eq!(timeline.full_rows.len(), 2);
    assert!(!timeline.live_turn.active);
}

#[test]
fn a_running_program_keeps_the_drawer_closed_and_the_badge_stands_in() {
    let (mut pane, _rx) = active();
    pane.foreground_process = Some("vim".into());
    reduce(&mut pane, thinking(true));
    assert!(!drawer_open(&pane));
    assert!(pane.passive_badge.visible);
    assert!(pane.passive_badge.active_tool.is_some());
    reduce(&mut pane, done("ok"));
    assert!(!drawer_open(&pane));
    assert!(pane.passive_badge.active_tool.is_none());
}

#[test]
fn cancelling_ignores_late_events_until_the_engine_confirms() {
    let (mut pane, _rx) = active();
    reduce(&mut pane, user("hi"));
    reduce(&mut pane, thinking(true));
    let effects = pane.apply_claw_action(
        OverlayAction::Indicator(IndicatorAction::CancelThinking),
        false,
    );
    assert!(matches!(
        effects[..],
        [ClawEffect::Post(ClawMessage::Abort)]
    ));
    assert_eq!(overlay(&pane), OverlayState::Idle);
    reduce(&mut pane, delta("late"));
    reduce(
        &mut pane,
        Ev::TurnTraceProgress {
            agent_name: NAME.into(),
            character_id: ID.into(),
            item: Some(TurnTraceItem::Skill {
                name: "late".into(),
            }),
            active_status: Some("Late…".into()),
        },
    );
    assert!(!pane.claw_timeline().unwrap().live_turn.active);
    reduce(&mut pane, thinking(true));
    assert!(reduce(&mut pane, command(None, true)).is_empty());
    assert_eq!(overlay(&pane), OverlayState::Idle);
    assert_eq!(pane.claw_timeline().unwrap().full_rows.len(), 1);

    reduce(&mut pane, thinking(false));
    reduce(&mut pane, thinking(true));
    assert_eq!(overlay(&pane), OverlayState::Thinking);
}

#[test]
fn proposed_commands_wait_for_an_answer() {
    let (mut pane, _rx) = active();
    let effects = reduce(&mut pane, command(None, false));
    assert!(matches!(effects[..], [ClawEffect::Bell]));
    assert!(matches!(
        overlay(&pane),
        OverlayState::Action(Proposal::Command { .. })
    ));
    // The end of thinking does not remove a waiting proposal.
    reduce(&mut pane, thinking(false));
    assert!(matches!(overlay(&pane), OverlayState::Action(_)));

    let effects = pane.apply_claw_action(OverlayAction::AcceptProposal, false);
    let [
        ClawEffect::RunCommand {
            target: None,
            line,
            engine_waits: true,
        },
    ] = &effects[..]
    else {
        panic!("{effects:?}");
    };
    assert_eq!(line, "ls");
    assert!(!drawer_open(&pane));
    assert_eq!(overlay(&pane), OverlayState::Idle);
    // A second click has nothing left to accept.
    assert!(
        pane.apply_claw_action(OverlayAction::AcceptProposal, false)
            .is_empty()
    );

    reduce(&mut pane, command(Some("p2"), false));
    let effects = pane.apply_claw_action(OverlayAction::AcceptProposal, false);
    assert!(matches!(&effects[0], ClawEffect::RunCommand { target: Some(t), .. } if t == "p2"));
    assert_eq!(overlay(&pane), OverlayState::Thinking);

    reduce(&mut pane, command(None, false));
    let effects = pane.apply_claw_action(OverlayAction::RejectProposal, false);
    assert!(matches!(
        effects[..],
        [ClawEffect::Post(ClawMessage::CancelPending)]
    ));

    let effects = reduce(&mut pane, command(None, true));
    assert!(matches!(effects[0], ClawEffect::RunCommand { .. }));
}

type IsReply = fn(&ClawMessage, bool) -> bool;

fn write(kind: DiffKind, auto_approve: bool) -> Ev {
    let diff = match kind {
        DiffKind::Created => FileDiff::fallback_new("a.rs", "x\n"),
        _ => FileDiff::compute("a.rs", Some("y\n"), "x\n"),
    };
    assert_eq!(diff.kind, kind);
    Ev::ProposeFileWrite {
        agent_name: NAME.into(),
        character_id: ID.into(),
        path: "a.rs".into(),
        content: "x\n".into(),
        diff: Some(diff),
        trust_folder: None,
        auto_approve,
        usage: None,
    }
}

/// Every proposal that is answered with a yes or a no, with its button.
fn yes_or_no_proposals() -> Vec<(&'static str, Ev, IsReply)> {
    let (agent_name, character_id) = (NAME.to_string(), ID.to_string());
    let is_write: IsReply =
        |m, yes| matches!(m, ClawMessage::FileWriteReply { approved } if *approved == yes);
    vec![
        (
            "Approve & Create",
            write(DiffKind::Created, false),
            is_write,
        ),
        (
            "Approve & Apply",
            write(DiffKind::Modified, false),
            is_write,
        ),
        (
            "Approve & Delete",
            Ev::ProposeFileDelete {
                agent_name: agent_name.clone(),
                character_id: character_id.clone(),
                path: "a.rs".into(),
                usage: None,
            },
            |m, yes| matches!(m, ClawMessage::FileDeleteReply { approved } if *approved == yes),
        ),
        (
            "Approve",
            Ev::ProposeKillProcess {
                agent_name: agent_name.clone(),
                character_id: character_id.clone(),
                pid: 1,
                process_name: "x".into(),
                usage: None,
            },
            |m, yes| matches!(m, ClawMessage::KillProcessReply { approved } if *approved == yes),
        ),
        (
            "Approve",
            Ev::ProposeGetClipboard {
                agent_name: agent_name.clone(),
                character_id: character_id.clone(),
                usage: None,
            },
            |m, yes| matches!(m, ClawMessage::GetClipboardReply { approved } if *approved == yes),
        ),
        (
            "Approve",
            Ev::ProposeSetClipboard {
                agent_name: agent_name.clone(),
                character_id: character_id.clone(),
                text: "t".into(),
                usage: None,
            },
            |m, yes| matches!(m, ClawMessage::SetClipboardReply { approved } if *approved == yes),
        ),
        (
            "Approve & Launch",
            Ev::ProposeBackgroundCommand {
                agent_name,
                character_id,
                command: "make".into(),
                explanation: String::new(),
                rule: None,
                trust_folder: None,
                usage: None,
            },
            |m, yes| matches!(m, ClawMessage::BackgroundCommandReply { approved } if *approved == yes),
        ),
    ]
}

fn resolved(approved: bool) -> Ev {
    Ev::ProposalResolved {
        agent_name: NAME.into(),
        character_id: ID.into(),
        approved,
    }
}

#[test]
fn every_proposal_can_be_approved_rejected_escaped_or_answered_elsewhere() {
    let answers = |effects: &[ClawEffect], is_reply: IsReply, yes| {
        assert!(
            matches!(effects, [ClawEffect::Post(m)] if is_reply(m, yes)),
            "{effects:?}"
        );
    };
    let offer = |pane: &mut PaneState, label: &str, event: Ev| {
        reduce(pane, event);
        let OverlayState::Action(proposal) = overlay(pane) else {
            panic!("no card for {label}");
        };
        assert_eq!(proposal.approve_label(), label);
        assert_eq!(proposal.reject_label(), "Reject");
        assert!(drawer_open(pane));
    };
    for (label, event, is_reply) in yes_or_no_proposals() {
        let (mut pane, _rx) = active();
        offer(&mut pane, label, event.clone());
        answers(
            &pane.apply_claw_action(OverlayAction::AcceptProposal, false),
            is_reply,
            true,
        );
        let waits = if label == "Approve & Launch" {
            OverlayState::Pending
        } else {
            OverlayState::Thinking
        };
        assert_eq!(overlay(&pane), waits, "{label}");
        let live = &pane.claw_timeline().unwrap().live_turn;
        assert!(live.working && live.active_status.is_none());
        for again in [OverlayAction::AcceptProposal, OverlayAction::RejectProposal] {
            assert!(
                pane.apply_claw_action(again, false).is_empty(),
                "one answer"
            );
        }

        offer(&mut pane, label, event.clone());
        answers(
            &pane.apply_claw_action(OverlayAction::RejectProposal, false),
            is_reply,
            false,
        );
        assert_eq!(overlay(&pane), OverlayState::Idle);
        assert!(drawer_open(&pane));

        offer(&mut pane, label, event.clone());
        let action = pane.press_claw_escape(1.0, false).expect("rejects");
        answers(&pane.apply_claw_action(action, false), is_reply, false);

        for approved in [true, false] {
            offer(&mut pane, label, event.clone());
            assert!(reduce(&mut pane, resolved(approved)).is_empty());
            assert_eq!(overlay(&pane), OverlayState::Idle);
            let live = &pane.timeline_mut().live_turn;
            assert!(live.pending_diff.is_none());
            assert_eq!(live.working, approved);
            assert!(
                pane.apply_claw_action(OverlayAction::AcceptProposal, false)
                    .is_empty()
            );
        }
    }
}

#[test]
fn a_command_can_be_escaped_edited_or_answered_elsewhere() {
    let (mut pane, _rx) = active();
    reduce(&mut pane, command(None, false));
    let action = pane.press_claw_escape(1.0, false).expect("rejects");
    let effects = pane.apply_claw_action(action, false);
    assert!(matches!(
        effects[..],
        [ClawEffect::Post(ClawMessage::CancelPending)]
    ));

    reduce(&mut pane, command(None, false));
    reduce(&mut pane, resolved(false));
    assert_eq!(overlay(&pane), OverlayState::Idle);

    reduce(&mut pane, command(None, false));
    pane.overlay_mut().proposal_text = " ".into();
    assert!(
        pane.apply_claw_action(OverlayAction::AcceptProposal, false)
            .is_empty()
    );
    assert!(
        matches!(overlay(&pane), OverlayState::Action(_)),
        "nothing to run"
    );
    pane.overlay_mut().proposal_text = "ls -la".into();
    let effects = pane.apply_claw_action(OverlayAction::AcceptProposal, false);
    assert!(matches!(&effects[..], [ClawEffect::RunCommand { line, .. }] if line == "ls -la"));
}

#[test]
fn a_closed_target_pane_ends_the_turn() {
    let (mut pane, _rx) = active();
    reduce(&mut pane, command(Some("gone"), false));
    pane.apply_claw_action(OverlayAction::AcceptProposal, false);
    let effects = pane.command_target_gone();
    assert!(matches!(
        effects[..],
        [ClawEffect::Post(ClawMessage::CancelPending)]
    ));
    assert_eq!(overlay(&pane), OverlayState::Idle);
    assert!(drawer_open(&pane));
    let rows = &pane.claw_timeline().unwrap().full_rows;
    assert!(
        rows.iter()
            .any(|r| format!("{r:?}").contains("did not run"))
    );
}

#[test]
fn a_pending_edit_settles_into_the_trace() {
    let (mut pane, _rx) = active();
    let live = |pane: &PaneState| {
        let live = &pane.claw_timeline().unwrap().live_turn;
        (live.pending_diff.is_some(), live.trace.len())
    };
    reduce(&mut pane, write(DiffKind::Modified, false));
    assert_eq!(live(&pane), (true, 0));
    pane.apply_claw_action(OverlayAction::AcceptProposal, false);
    let edit = TurnTraceItem::Edit {
        diff: FileDiff::compute("a.rs", Some("y\n"), "x\n"),
        auto_approved: false,
    };
    reduce(
        &mut pane,
        Ev::TurnTraceProgress {
            agent_name: NAME.into(),
            character_id: ID.into(),
            item: Some(edit),
            active_status: None,
        },
    );
    assert_eq!(live(&pane), (false, 1));
    // An edit approved in advance goes straight there.
    assert!(reduce(&mut pane, write(DiffKind::Created, true)).is_empty());
    assert_eq!(live(&pane), (false, 2));
}

#[test]
fn a_background_command_waits_for_its_launch() {
    let (mut pane, _rx) = active();
    let (_, launch, _) = yes_or_no_proposals().pop().unwrap();
    reduce(&mut pane, launch);
    pane.apply_claw_action(OverlayAction::AcceptProposal, false);
    reduce(
        &mut pane,
        Ev::ToolResult {
            agent_name: NAME.into(),
            character_id: ID.into(),
            tool_name: "run_background_command".into(),
            result: r#"{"success":true,"message":"Started"}"#.into(),
            usage: None,
        },
    );
    assert_eq!(overlay(&pane), OverlayState::Idle);
    assert_eq!(pane.claw_mut().usage.tools_used, 1);
}

#[test]
fn a_bookmark_runs_with_its_template_values() {
    let mut pane = PaneState::new_blank("p1");
    let offer = |pane: &mut PaneState| {
        let names = vec!["env".to_string(), "note".to_string()];
        let script = "deploy {{{env}}} -m '{{{note}}}' {{{env}}}";
        pane.offer_bookmark("deploy.sh".into(), script.into(), names)
    };
    assert!(offer(&mut pane));
    let OverlayState::Action(proposal) = overlay(&pane) else {
        panic!("no card");
    };
    assert_eq!(proposal.approve_label(), "Accept & Run");
    assert_eq!(proposal.reject_label(), "Close");
    pane.overlay_mut().proposal_text = "prod, one, two".into();
    let effects = pane.apply_claw_action(OverlayAction::AcceptProposal, false);
    assert!(
        matches!(&effects[..], [ClawEffect::RunScript { filename, script }]
            if filename == "deploy.sh" && script == "deploy prod -m 'one, two' prod"),
        "{effects:?}"
    );
    assert!(!drawer_open(&pane));

    assert!(offer(&mut pane));
    let action = pane.press_claw_escape(1.0, false).expect("closes");
    assert!(pane.apply_claw_action(action, false).is_empty());
    assert!(!drawer_open(&pane));

    // It must not take the place of a question from the agent.
    let (mut pane, _rx) = active();
    reduce(&mut pane, command(None, false));
    assert!(!offer(&mut pane));
    assert_eq!(run_script_command("/a b/it's.sh"), " '/a b/it'\\''s.sh'\r");
}

#[test]
fn queue_events_keep_drafts_until_a_prompt_starts_or_comes_back() {
    let (mut pane, rx) = active();
    for text in ["one", "two", "three"] {
        pane.submit_claw(submission(text), false);
    }
    let ids: Vec<Uuid> = std::iter::from_fn(|| rx.try_recv().ok())
        .filter_map(|out| match out {
            Outgoing::Prompt(p) => Some(p.id),
            _ => None,
        })
        .collect();
    reduce(&mut pane, user("one"));
    let item = |i: usize, text: &str| QueuedPromptSummary {
        id: ids[i],
        display_text: text.into(),
        images: Vec::new(),
        text_attachments: Vec::new(),
    };
    let queue = |items| Ev::QueueUpdated {
        items,
        paused: false,
    };
    reduce(&mut pane, queue(vec![item(1, "two"), item(2, "three")]));
    assert_eq!(pane.claw_timeline().unwrap().queued_prompts.len(), 2);

    let effects = pane.apply_claw_timeline_action(TimelineAction::EditQueued(ids[2]));
    assert!(matches!(
        effects[..],
        [ClawEffect::Post(ClawMessage::RemoveQueuedPrompt {
            recall_to_input: true,
            ..
        })]
    ));
    reduce(
        &mut pane,
        Ev::QueuedPromptRecalled {
            id: ids[2],
            fallback_text: "fallback".into(),
        },
    );
    reduce(&mut pane, queue(vec![item(1, "two")]));
    assert_eq!(restored(&mut pane), "three");

    reduce(&mut pane, queue(Vec::new()));
    reduce(&mut pane, user("two"));
    assert!(pane.claw_mut().sent.is_empty());
    reduce(
        &mut pane,
        Ev::QueuedPromptRecalled {
            id: ids[1],
            fallback_text: "fallback".into(),
        },
    );
    assert_eq!(restored(&mut pane), "fallback");

    assert!(
        pane.apply_claw_timeline_action(TimelineAction::SendQueued(ids[1]))
            .is_empty()
    );
    assert!(matches!(rx.try_recv(), Ok(Outgoing::SendQueued { .. })));
}

#[test]
fn a_queued_prompt_comes_back_with_its_image() {
    let (mut pane, rx) = active();
    pane.submit_claw(submission("one"), false);
    let mut with_image = submission("look ");
    with_image
        .draft
        .attachments
        .attach(
            &mut with_image.draft.edit,
            "a.png",
            AttachmentContent::Image(b"\x89PNG\r\n\x1a\n....".as_slice().into()),
        )
        .expect("png");
    let sent_text = with_image.draft.edit.text.clone();
    pane.submit_claw(with_image, false);
    let id = std::iter::from_fn(|| rx.try_recv().ok())
        .filter_map(|out| match out {
            Outgoing::Prompt(p) => Some(p.id),
            _ => None,
        })
        .last()
        .expect("prompt");
    reduce(&mut pane, user("one"));
    reduce(
        &mut pane,
        Ev::QueueUpdated {
            items: vec![QueuedPromptSummary {
                id,
                display_text: "look".into(),
                images: vec!["a.png".into()],
                text_attachments: Vec::new(),
            }],
            paused: false,
        },
    );
    assert_eq!(
        pane.claw_timeline().unwrap().queued_prompts[0].images,
        ["a.png"]
    );
    reduce(
        &mut pane,
        Ev::QueuedPromptRecalled {
            id,
            fallback_text: "look".into(),
        },
    );
    let mut edit = TextEdit::new("");
    let msgbar = &mut pane.overlay_mut().msgbar;
    msgbar.apply_pending(&mut edit);
    assert_eq!(edit.text, sent_text);
    assert_eq!(msgbar.attachments.build_payload(&edit).images.len(), 1);
}

#[test]
fn clearing_hides_rows_and_drops_the_side_question() {
    let (mut pane, _rx) = active();
    reduce(&mut pane, user("one"));
    pane.submit_claw(submission("/btw why?"), false);
    let id = btw_id(&pane);
    let effects = pane.submit_claw(submission("/clear"), false);
    assert!(matches!(
        effects[..],
        [ClawEffect::Post(ClawMessage::CancelBtw { request_id: Some(r) })] if r == id
    ));
    assert!(pane.claw_timeline().is_none(), "nothing left to show");
    assert_eq!(pane.claw_mut().timeline.full_rows.len(), 1);
}

#[test]
fn history_eviction_and_dismissal() {
    let (mut pane, _rx) = active();
    reduce(&mut pane, delta("old"));
    reduce(
        &mut pane,
        Ev::RestoreHistory(vec![PersistentClawRow::User {
            pane_id: "p1".into(),
            content: "restored".into(),
            images: Vec::new(),
            text_attachments: Vec::new(),
        }]),
    );
    let timeline = pane.claw_timeline().unwrap();
    assert_eq!(timeline.full_rows.len(), 1);
    assert!(!timeline.live_turn.active);

    pane.reveal_claw_drawer();
    reduce(&mut pane, Ev::DismissDrawer);
    assert!(!drawer_open(&pane));

    let attempt = pane.claw_mut().last_attempt;
    reduce(&mut pane, Ev::Evicted);
    assert!(!pane.is_claw_active);
    assert!(pane.passive_badge.is_evicted);
    assert!(!pane.claw_mut().session.accepts(attempt));
    assert_eq!(pane.claw_timeline().unwrap().full_rows.len(), 2);
    // Writing again starts a new session.
    open_request(pane.submit_claw(submission("hello"), false));
}

#[test]
fn notices_and_tasks() {
    let (mut pane, _rx) = active();
    reduce(
        &mut pane,
        Ev::SystemMessage {
            text: "note".into(),
        },
    );
    assert_eq!(pane.claw_timeline().unwrap().full_rows.len(), 1);
    let lazy = |visible| Ev::LazyErrorIndicator {
        visible,
        agent_name: NAME.into(),
        character_id: ID.into(),
    };
    reduce(&mut pane, lazy(true));
    assert!(pane.passive_badge.lazy_error);
    reduce(&mut pane, lazy(false));
    assert!(!pane.passive_badge.lazy_error);

    pane.close_claw_drawer();
    reduce(&mut pane, lazy(true));
    let effects = pane.diagnose_lazy_error();
    assert!(matches!(
        effects[..],
        [ClawEffect::Post(ClawMessage::RequestLazyDiagnosis)]
    ));
    assert!(!pane.passive_badge.lazy_error && pane.is_claw_drawer_visible());
    pane.apply_claw_action(
        OverlayAction::Indicator(IndicatorAction::CancelThinking),
        false,
    );

    let effects = reduce(
        &mut pane,
        Ev::TaskCompleted {
            agent_name: NAME.into(),
            task_id: Uuid::new_v4(),
            character_id: ID.into(),
            message: Some("Tea".into()),
        },
    );
    assert!(matches!(
        effects[..],
        [
            ClawEffect::Bell,
            ClawEffect::Alert {
                is_reminder: true,
                ..
            }
        ]
    ));
    let effects = reduce(
        &mut pane,
        Ev::LongTaskCompleted {
            agent_name: NAME.into(),
            character_id: ID.into(),
            duration_secs: 60,
            message: "Built".into(),
        },
    );
    assert!(matches!(
        effects[1],
        ClawEffect::Alert {
            is_reminder: false,
            ..
        }
    ));
}

#[test]
fn window_requests_become_effects() {
    let (mut pane, _rx) = active();
    let mut one = |event| reduce(&mut pane, event).pop().expect("effect");
    let id = Uuid::new_v4();
    assert!(matches!(one(Ev::FocusPane), ClawEffect::FocusPane));
    assert!(matches!(
        one(Ev::RequestCwdSwitch { path: "/x".into() }),
        ClawEffect::CheckFolder(p) if p == "/x"
    ));
    assert!(matches!(
        one(Ev::RequestScrollback {
            agent_name: NAME.into(),
            character_id: ID.into(),
            target_pane_id: Some("p1".into()),
            max_lines: 5,
            offset_lines: 0,
            request_id: id,
        }),
        ClawEffect::Scrollback { target: None, .. }
    ));
    assert!(matches!(
        one(Ev::RequestSpawnAgent {
            source_agent_name: NAME.into(),
            location: SpawnLocation::NewTab,
            intent: Some("go".into()),
            request_id: Some(id),
        }),
        ClawEffect::SpawnAgent { .. }
    ));
    assert!(matches!(
        one(Ev::RequestCloseAgent {
            target_agent_name: "Mia".into(),
            target_pane_id: None,
        }),
        ClawEffect::CloseAgent { .. }
    ));
    assert!(matches!(
        one(Ev::InjectKeystrokes {
            target_agent_name: "Mia".into(),
            target_pane_id: None,
            keys: "q".into(),
        }),
        ClawEffect::InjectKeys { .. }
    ));
    assert!(matches!(
        one(Ev::RequestReattachShell { pid: 0, cwd: None }),
        ClawEffect::ReattachShell { pid: 0, .. }
    ));
    let reply = Ev::DelegatedTaskReply {
        request_id: id,
        result: String::new(),
    };
    assert!(reduce(&mut pane, reply).is_empty());
}

#[test]
fn vibe_asks_before_running_in_a_new_folder() {
    let (mut pane, _rx) = active();
    let vibe = || OverlayAction::MsgBar(MsgBarAction::ToggleVibe);
    let prompt = |pane: &mut PaneState| pane.overlay_mut().vibe_prompt.clone();

    // These can never be trusted.
    pane.working_dir = Some("/etc".into());
    assert!(pane.apply_claw_action(vibe(), false).is_empty());
    assert!(matches!(prompt(&mut pane), Some(VibePrompt::Refused(_))));
    assert_eq!(
        pane.overlay_mut().press_escape(0.0, false),
        EscapeOutcome::ClosedPopup
    );
    assert_eq!(prompt(&mut pane), None);

    let dir = "/tmp/example-workspace";
    pane.working_dir = Some(dir.into());
    pane.apply_claw_action(vibe(), false);
    assert_eq!(prompt(&mut pane), Some(VibePrompt::Trust(dir.into())));
    let no = OverlayAction::AnswerVibePrompt(false);
    assert!(pane.apply_claw_action(no, false).is_empty());
    assert!(!pane.overlay_mut().msgbar.is_vibe);

    // The question was about this folder, even if the shell has moved on.
    pane.apply_claw_action(vibe(), false);
    pane.working_dir = Some("/tmp/elsewhere".into());
    let effects = pane.apply_claw_action(OverlayAction::AnswerVibePrompt(true), false);
    assert!(matches!(&effects[..], [ClawEffect::TrustVibeFolder(d)] if d == dir));
    assert!(pane.overlay_mut().msgbar.is_vibe);
    assert_eq!(prompt(&mut pane), None);

    let effects = pane.apply_claw_action(vibe(), false);
    assert!(matches!(
        effects[..],
        [ClawEffect::Post(ClawMessage::ToggleVibe(false))]
    ));
    let effects = pane.apply_claw_action(vibe(), true);
    assert!(matches!(
        effects[..],
        [ClawEffect::Post(ClawMessage::ToggleVibe(true))]
    ));
}

#[test]
fn switches_set_before_a_session_apply_when_it_opens() {
    let mut pane = PaneState::new_blank("p1");
    let web = OverlayAction::MsgBar(MsgBarAction::ToggleWebSearch);
    assert!(pane.apply_claw_action(web, true).is_empty());
    let vibe = OverlayAction::MsgBar(MsgBarAction::ToggleVibe);
    assert!(pane.apply_claw_action(vibe, true).is_empty());
    let request = open_request(pane.submit_claw(submission("hi"), true));
    assert!(request.web_search && request.vibe);
}

#[test]
fn a_closed_shell_ends_the_session_but_keeps_the_conversation() {
    let (mut pane, rx) = active();
    reduce(&mut pane, done("answer"));
    pane.end_claw_session();
    assert!(!pane.is_claw_active);
    assert!(rx.is_closed(), "the outbox task can end");
    assert!(pane.claw_timeline().is_some());
}

#[test]
fn paths_and_keys_are_escaped() {
    assert_eq!(cd_command("-a'b"), "cd -- '-a'\\''b'\r");
    assert_eq!(unescape_keys("\\u001b:q\\r"), "\x1b:q\r");
}

#[test]
fn every_command_does_something_or_nothing_but_is_never_sent_as_text_by_mistake() {
    use boxxy_claw_protocol::SlashCommand;
    // What each does without a session, and with one.
    for cmd in SlashCommand::ALL {
        let text = format!("/{}", cmd.name());
        let mut pane = PaneState::new_blank("p1");
        let fresh = pane.submit_claw(submission(&text), true);
        let opens = matches!(fresh[..], [ClawEffect::Open(_)]);
        let expected = matches!(
            cmd,
            SlashCommand::Incognito | SlashCommand::Debate | SlashCommand::Drama
        );
        assert_eq!(opens, expected, "{text}: {fresh:?}");

        let (mut pane, rx) = active();
        let effects = pane.submit_claw(submission(&text), true);
        let sent = prompts(&rx);
        let to_engine = matches!(
            cmd,
            SlashCommand::Debate | SlashCommand::Drama | SlashCommand::Stop | SlashCommand::Undo
        );
        assert_eq!(sent.len(), usize::from(to_engine), "{text}");
        let ok = match cmd {
            SlashCommand::Models => matches!(effects[..], [ClawEffect::OpenModels]),
            SlashCommand::Store => matches!(effects[..], [ClawEffect::OpenStore]),
            SlashCommand::Code => matches!(effects[..], [ClawEffect::ToggleCodeBlocks]),
            SlashCommand::Vibe => {
                matches!(
                    effects[..],
                    [ClawEffect::Post(ClawMessage::ToggleVibe(true))]
                )
            }
            SlashCommand::Sleep => {
                matches!(
                    effects[..],
                    [ClawEffect::Post(ClawMessage::SleepToggle(true))]
                )
            }
            SlashCommand::Pin => {
                matches!(
                    effects[..],
                    [ClawEffect::Post(ClawMessage::TogglePin(true))]
                )
            }
            SlashCommand::Web => {
                matches!(
                    effects[..],
                    [ClawEffect::Post(ClawMessage::ToggleWebSearch(true))]
                )
            }
            // Refused: the pane is taken.
            SlashCommand::Incognito => matches!(effects[..], [ClawEffect::Notify { .. }]),
            SlashCommand::Btw => effects.is_empty() && pane.is_btw_open(),
            _ => effects.is_empty(),
        };
        assert!(ok, "{text}: {effects:?}");
    }

    let (mut pane, rx) = active();
    pane.submit_claw(submission("/etc/hosts"), false);
    assert_eq!(prompts(&rx), ["/etc/hosts"]);
}

#[test]
fn stop_and_undo_settle_and_clear_keeps_the_history() {
    let (mut pane, _rx) = active();
    reduce(&mut pane, user("hi"));
    reduce(&mut pane, thinking(true));
    pane.submit_claw(submission("/stop"), false);
    assert_eq!(overlay(&pane), OverlayState::Idle);

    pane.submit_claw(submission("/clear"), false);
    assert!(pane.claw_timeline().is_none());
    assert!(!pane.claw_mut().timeline.full_rows.is_empty());
    assert!(pane.is_claw_active);
}

#[test]
fn exit_withdraws_the_character_and_forgets_the_conversation() {
    let (mut pane, rx) = active();
    reduce(&mut pane, user("hi"));
    reduce(&mut pane, done("Hello"));
    pane.submit_claw(submission("/pin"), false);
    pane.submit_claw(submission("/exit"), false);
    assert!(!drawer_open(&pane) && !pane.is_claw_active);
    assert!(pane.claw_mut().timeline.full_rows.is_empty());
    let drawer = &pane.aux.as_ref().expect("aux").claw_overlay;
    assert!(drawer.shows_picker() && !drawer.msgbar.is_pinned);
    while rx.try_recv().is_ok() {}
    assert!(rx.is_closed());

    // Leaving while the session opens leaves nothing behind either.
    let request = open_request(pane.submit_claw(submission("again"), false));
    pane.submit_claw(submission("/exit"), false);
    let (tx, _out) = async_channel::unbounded();
    pane.claw_opened(request.attempt, ready("s2"), tx);
    assert!(!pane.has_claw_session());
}

#[test]
fn project_rules_belong_to_the_session_that_sent_them() {
    let rules = |file: &str| boxxy_claw_protocol::ProjectRules {
        root: "/work".into(),
        files: vec![boxxy_claw_protocol::ProjectRuleFile {
            path: file.into(),
            size_bytes: 10,
            truncated: false,
        }],
    };
    let (mut pane, _rx) = active();
    reduce(&mut pane, Ev::ProjectRulesChanged(rules("/work/AGENTS.md")));
    assert_eq!(pane.claw_mut().project_rules, rules("/work/AGENTS.md"));

    // They stay when another conversation could not be opened.
    let request = open_request(pane.submit_claw(submission("/resume s2"), false));
    pane.claw_open_failed(request.attempt, "no".into());
    assert_eq!(pane.claw_mut().project_rules, rules("/work/AGENTS.md"));

    let request = open_request(pane.submit_claw(submission("/resume s2"), false));
    let (tx, _out) = async_channel::unbounded();
    pane.claw_opened(request.attempt, ready("s2"), tx);
    assert!(pane.claw_mut().project_rules.files.is_empty());

    reduce(
        &mut pane,
        Ev::ProjectRulesChanged(rules("/work/b/AGENTS.md")),
    );
    reduce(&mut pane, Ev::Evicted);
    assert!(pane.claw_mut().project_rules.files.is_empty());
}

#[test]
fn running_commands_show_on_the_badge_and_belong_to_their_session() {
    let commands = boxxy_claw_ui::demo_commands(std::time::SystemTime::now().into());
    let badge = |pane: &PaneState| pane.passive_badge.active_tool.clone();
    let (mut pane, _rx) = active();
    reduce(&mut pane, Ev::CommandsChanged(commands.clone()));
    assert_eq!(pane.claw_mut().commands, commands);
    assert_eq!(badge(&pane).as_deref(), Some("Running 2 commands"));
    reduce(&mut pane, Ev::CommandsChanged(commands[..2].to_vec()));
    assert_eq!(badge(&pane).as_deref(), Some("Running a command"));

    // Only a result is left.
    reduce(&mut pane, Ev::CommandsChanged(commands[..1].to_vec()));
    assert_eq!(badge(&pane), None);

    // New output does not touch the conversation.
    reduce(&mut pane, Ev::CommandsChanged(commands.clone()));
    let version = pane.claw_mut().timeline.version;
    let mut talking = commands.clone();
    talking[1].last_line = "more".into();
    reduce(&mut pane, Ev::CommandsChanged(talking));
    assert_eq!(pane.claw_mut().timeline.version, version);

    let request = open_request(pane.submit_claw(submission("/resume s2"), false));
    let (tx, _out) = async_channel::unbounded();
    pane.claw_opened(request.attempt, ready("s2"), tx);
    assert!(pane.claw_mut().commands.is_empty() && badge(&pane).is_none());

    reduce(&mut pane, Ev::CommandsChanged(commands.clone()));
    reduce(&mut pane, Ev::Evicted);
    assert!(pane.claw_mut().commands.is_empty() && badge(&pane).is_none());

    let (mut pane, _rx) = active();
    reduce(&mut pane, Ev::CommandsChanged(commands));
    pane.end_claw_session();
    assert!(pane.claw_mut().commands.is_empty());
}
