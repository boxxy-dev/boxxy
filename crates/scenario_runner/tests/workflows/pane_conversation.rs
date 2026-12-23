//! E2E Workflow: whole conversations through a pane, from what the user presses to the engine and
//! back into the drawer. Only the D-Bus link between them is replaced.

use std::io::Cursor;
use std::time::{Duration, Instant};

use boxxy_claw_protocol::{ClawMessage, PersistentClawRow};
use boxxy_claw_ui::{QueuedRowStatus, TimelineAction};
use boxxy_claw_widget::{
    AttachmentContent, IndicatorAction, OverlayAction, OverlayState, Proposal,
};
use boxxy_terminal::{
    ClawEffect, OpenGoal, OpenOutcome, Outgoing, PaneState, SubscriptionGuard, reduce,
};
use image::{ImageFormat, Rgb, RgbImage};
use rune::TextEdit;
use scenario_runner::{MockStep, PaneDriver, TestWorkspace, TurnGate};
use serde_json::json;
use serial_test::serial;

const TIMEOUT: Duration = Duration::from_secs(5);

/// A pane whose messages go to a real engine.
struct UiPane {
    pane: PaneState,
    driver: PaneDriver,
    composer: TextEdit,
    outgoing: Option<async_channel::Receiver<Outgoing>>,
    attempt: u64,
    applied: usize,
    notices: Vec<String>,
}

impl UiPane {
    async fn new(ws: &mut TestWorkspace, id: &str, character: usize) -> Self {
        let mut driver = ws.spawn_pane(id, character).await.expect("pane");
        driver.wait_ready(TIMEOUT).await.expect("ready");
        let mut pane = PaneState::new_blank(id);
        pane.working_dir = Some(ws.path().to_string_lossy().into_owned());
        Self {
            pane,
            applied: driver.all_events().len(),
            driver,
            composer: TextEdit::new(""),
            outgoing: None,
            attempt: 0,
            notices: Vec::new(),
        }
    }

    /// Sends what is in the composer.
    async fn enter(&mut self) {
        let sent = self
            .pane
            .aux_mut()
            .claw_overlay
            .msgbar
            .take_submission(&mut self.composer, true)
            .expect("something to send");
        let effects = self.pane.submit_claw(sent, false);
        self.run(effects).await;
    }

    async fn say(&mut self, text: &str) {
        self.composer.insert(text);
        self.enter().await;
    }

    async fn press(&mut self, action: OverlayAction) {
        let effects = self.pane.apply_claw_action(action, false);
        self.run(effects).await;
    }

    async fn run(&mut self, effects: Vec<ClawEffect>) {
        for effect in effects {
            match effect {
                ClawEffect::Open(request) => {
                    let mut session_id = self.driver.session_id().to_string();
                    if let OpenGoal::Resume {
                        session_id: past,
                        character_id,
                        ..
                    } = request.goal
                    {
                        session_id.clone_from(&past);
                        let resume = ClawMessage::ResumeSession {
                            session_id: past,
                            character_id,
                        };
                        self.driver.send(resume).await.expect("resume");
                    }
                    let (outbox, outgoing) = async_channel::unbounded();
                    self.outgoing = Some(outgoing);
                    self.attempt = request.attempt;
                    let ready = OpenOutcome::Ready {
                        session_id,
                        guard: SubscriptionGuard::new(|| {}),
                    };
                    let more = self.pane.claw_opened(request.attempt, ready, outbox);
                    assert!(more.is_empty(), "{more:?}");
                }
                ClawEffect::Post(msg) => self.pane.send_claw(Outgoing::Message(msg)),
                ClawEffect::Notify { title, .. } => self.notices.push(title),
                _ => {}
            }
        }
        self.pump().await;
    }

    /// Carries messages both ways once.
    async fn pump(&mut self) {
        while let Some(out) = self.outgoing.as_ref().and_then(|rx| rx.try_recv().ok()) {
            let msg = out.into_message().await;
            self.driver.send(msg).await.expect("engine");
        }
        let events = self.driver.events_since(self.applied);
        self.applied += events.len();
        for event in events {
            for effect in reduce(&mut self.pane, event) {
                match effect {
                    ClawEffect::Post(msg) => self.pane.send_claw(Outgoing::Message(msg)),
                    ClawEffect::Notify { title, .. } => self.notices.push(title),
                    _ => {}
                }
            }
        }
        self.pane
            .aux_mut()
            .claw_overlay
            .msgbar
            .apply_pending(&mut self.composer);
    }

    async fn until(&mut self, what: &str, done: impl Fn(&PaneState) -> bool) {
        let start = Instant::now();
        loop {
            self.pump().await;
            if done(&self.pane) {
                return;
            }
            assert!(
                start.elapsed() < TIMEOUT,
                "never happened: {what}; {:?}, rows {:?}",
                state(&self.pane),
                self.pane.claw_timeline().map(|t| &t.full_rows)
            );
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }

    async fn until_replied(&mut self, text: &str) {
        self.until(text, |p| replied(p, text) && state(p) == OverlayState::Idle)
            .await;
    }
}

fn state(pane: &PaneState) -> OverlayState {
    pane.aux
        .as_ref()
        .map(|a| a.claw_overlay.overlay_state.clone())
        .unwrap_or_default()
}

fn rows(pane: &PaneState) -> Vec<PersistentClawRow> {
    pane.claw_timeline()
        .map(|t| t.full_rows.iter().map(|r| r.data.clone()).collect())
        .unwrap_or_default()
}

fn replied(pane: &PaneState, text: &str) -> bool {
    rows(pane).iter().any(
        |r| matches!(r, PersistentClawRow::Diagnosis { content, .. } if content.contains(text)),
    )
}

fn asked(pane: &PaneState, text: &str) -> usize {
    rows(pane)
        .iter()
        .filter(|r| matches!(r, PersistentClawRow::User { content, .. } if content.contains(text)))
        .count()
}

fn queue(pane: &PaneState) -> Vec<(uuid::Uuid, bool)> {
    pane.claw_timeline()
        .map(|t| {
            t.queued_prompts
                .iter()
                .map(|q| (q.id, q.status == QueuedRowStatus::Paused))
                .collect()
        })
        .unwrap_or_default()
}

#[tokio::test]
#[serial(boxxy_e2e)]
async fn a_new_chat_starts_with_an_image() {
    let mut ws = TestWorkspace::new().await.expect("workspace");
    let mut ui = UiPane::new(&mut ws, "ui-image", 0).await;
    ws.llm.push_step(MockStep::text("A blue square."));

    let mut png = Cursor::new(Vec::new());
    RgbImage::from_pixel(4, 4, Rgb([40, 120, 220]))
        .write_to(&mut png, ImageFormat::Png)
        .expect("png");
    ui.composer.insert("What is in ");
    ui.pane
        .aux_mut()
        .claw_overlay
        .msgbar
        .attachments
        .attach(
            &mut ui.composer,
            "chart.png",
            AttachmentContent::Image(png.into_inner().into()),
        )
        .expect("attached");
    ui.enter().await;
    assert_eq!(state(&ui.pane), OverlayState::Thinking);
    assert_eq!(ui.composer.text, "");
    ui.until_replied("A blue square.").await;

    assert_eq!(ws.llm.main_requests()[0].image_part_count(), 1);
    assert!(
        rows(&ui.pane).iter().any(|r| matches!(
            r,
            PersistentClawRow::User { images, .. } if images.len() == 1
        )),
        "{:?}",
        rows(&ui.pane)
    );
    ui.driver.shutdown().await;
    ws.teardown().await;
}

#[tokio::test]
#[serial(boxxy_e2e)]
async fn an_edit_is_written_only_once_approved() {
    let mut ws = TestWorkspace::new().await.expect("workspace");
    ws.write_file("port.rs", "const PORT: u16 = 80;\n")
        .await
        .expect("write");
    let mut ui = UiPane::new(&mut ws, "ui-edit", 0).await;
    ws.llm.push_steps([
        MockStep::tool_call("file_read", &json!({ "path": "port.rs" })),
        MockStep::tool_call(
            "replace_in_file",
            &json!({ "path": "port.rs", "old_string": "80", "new_string": "8080" }),
        ),
        MockStep::text("The port is 8080 now."),
    ]);
    ui.say("Use port 8080").await;
    ui.until("the edit is proposed", |p| {
        matches!(state(p), OverlayState::Action(Proposal::FileWrite { .. }))
    })
    .await;
    assert!(
        ws.read_file("port.rs")
            .await
            .expect("read")
            .contains("= 80;")
    );

    ui.press(OverlayAction::AcceptProposal).await;
    ui.until_replied("The port is 8080 now.").await;
    assert!(
        ws.read_file("port.rs")
            .await
            .expect("read")
            .contains("= 8080;")
    );
    ui.driver.shutdown().await;
    ws.teardown().await;
}

#[tokio::test]
#[serial(boxxy_e2e)]
async fn an_interrupted_turn_parks_the_queue_until_it_is_sent() {
    let mut ws = TestWorkspace::new().await.expect("workspace");
    let mut ui = UiPane::new(&mut ws, "ui-queue", 0).await;
    let gate = TurnGate::new();
    ws.llm.push_steps([
        MockStep::gated(gate.clone(), MockStep::text("Never shown")),
        MockStep::text("Deployed."),
    ]);
    ui.say("Analyse everything").await;
    gate.wait_entered().await;
    ui.say("Then deploy").await;
    ui.until("the prompt is queued", |p| {
        matches!(queue(p)[..], [(_, false)])
    })
    .await;

    ui.press(OverlayAction::Indicator(IndicatorAction::CancelThinking))
        .await;
    gate.release();
    ui.until("the queue is parked", |p| {
        matches!(queue(p)[..], [(_, true)]) && state(p) == OverlayState::Idle
    })
    .await;
    assert_eq!(asked(&ui.pane, "Then deploy"), 0);

    let id = queue(&ui.pane)[0].0;
    let effects = ui
        .pane
        .apply_claw_timeline_action(TimelineAction::SendQueued(id));
    ui.run(effects).await;
    ui.until_replied("Deployed.").await;
    assert!(queue(&ui.pane).is_empty());
    assert_eq!(asked(&ui.pane, "Then deploy"), 1);
    assert!(!replied(&ui.pane, "Never shown"));
    ui.driver.shutdown().await;
    ws.teardown().await;
}

#[tokio::test]
#[serial(boxxy_e2e)]
async fn a_side_question_is_answered_while_the_turn_runs() {
    let mut ws = TestWorkspace::new().await.expect("workspace");
    let mut ui = UiPane::new(&mut ws, "ui-btw", 0).await;
    let gate = TurnGate::new();
    ws.llm.push_step(MockStep::gated(
        gate.clone(),
        MockStep::text("The main answer."),
    ));
    ws.llm.push_btw_step(MockStep::text("The side answer."));
    ui.say("A long task").await;
    gate.wait_entered().await;
    ui.say("/btw what is this?").await;
    ui.until("the side question is answered", |p| {
        p.btw()
            .and_then(|b| b.last.as_ref())
            .and_then(|a| a.answered())
            .is_some_and(|a| a.contains("The side answer."))
    })
    .await;
    assert_eq!(state(&ui.pane), OverlayState::Thinking, "the turn goes on");
    assert!(!ui.pane.is_btw_open(), "nothing takes the focus");

    gate.release();
    ui.until_replied("The main answer.").await;
    assert_eq!(asked(&ui.pane, "what is this"), 0);
    assert!(!replied(&ui.pane, "The side answer."));
    ui.driver.shutdown().await;
    ws.teardown().await;
}

#[tokio::test]
#[serial(boxxy_e2e)]
async fn a_conversation_moves_to_another_pane() {
    let mut ws = TestWorkspace::new().await.expect("workspace");
    let mut first = UiPane::new(&mut ws, "ui-first", 0).await;
    ws.llm.push_step(MockStep::text("The build passes."));
    first.say("Check the build").await;
    first.until_replied("The build passes.").await;
    let session_id = first.driver.session_id().to_string();

    // From the sidebar, with someone else.
    let mut second = UiPane::new(&mut ws, "ui-second", 1).await;
    let levi = second.driver.character_id().to_string();
    let effects = second
        .pane
        .resume_claw_session(&session_id, Some(levi.clone()));
    second.run(effects).await;
    second
        .until("the conversation is there", |p| {
            replied(p, "The build passes.") && asked(p, "Check the build") == 1
        })
        .await;
    first
        .until("the first pane lets go", |p| !p.is_claw_active)
        .await;
    assert!(
        matches!(
            &rows(&first.pane)[..],
            [PersistentClawRow::SystemMessage { content, .. }] if content.contains("another pane")
        ),
        "{:?}",
        rows(&first.pane)
    );

    ws.llm.push_step(MockStep::text("Continuing as Levi."));
    second.say("Go on").await;
    second.until_replied("Continuing as Levi.").await;
    let picker = &second.pane.aux_mut().claw_overlay.picker;
    assert_eq!(picker.selected_id.as_deref(), Some(levi.as_str()));
    first.driver.shutdown().await;
    second.driver.shutdown().await;
    ws.teardown().await;
}

#[tokio::test]
#[serial(boxxy_e2e)]
async fn a_daemon_restart_during_a_turn_loses_nothing() {
    let mut ws = TestWorkspace::new().await.expect("workspace");
    let mut ui = UiPane::new(&mut ws, "ui-restart", 0).await;
    ws.llm.push_step(MockStep::text("The first answer."));
    ui.say("First question").await;
    ui.until_replied("The first answer.").await;
    let session_id = ui.driver.session_id().to_string();

    let gate = TurnGate::new();
    ws.llm
        .push_step(MockStep::gated(gate.clone(), MockStep::text("Too late")));
    ui.say("Second question").await;
    gate.wait_entered().await;
    ui.pump().await;
    ui.composer.insert("a draft");
    ui.driver.shutdown().await;
    let lost = ui
        .pane
        .claw_link_lost(ui.attempt, "boxxy-agent stopped".into());
    ui.outgoing = None;
    ui.run(lost).await;
    assert_eq!(state(&ui.pane), OverlayState::Idle);
    assert!(!ui.pane.is_claw_active);
    assert_eq!(ui.notices, ["Conversation interrupted"]);
    assert!(ui.composer.text.ends_with("a draft"));
    assert!(replied(&ui.pane, "The first answer."), "it stays readable");

    // The new daemon knows the conversation.
    let again = UiPane::new(&mut ws, "ui-restart", 0).await;
    ui.driver = again.driver;
    ui.applied = again.applied;
    ui.composer = again.composer;
    let effects = ui.pane.resume_claw_session(&session_id, None);
    ui.run(effects).await;
    ui.until("the conversation is there", |p| {
        replied(p, "The first answer.") && asked(p, "First question") == 1
    })
    .await;
    ws.llm.push_step(MockStep::text("Back again."));
    ui.say("Are you there?").await;
    ui.until_replied("Back again.").await;
    // The stopped daemon's request is held until now; a real one ends with its process.
    gate.release();
    ui.driver.shutdown().await;
    ws.teardown().await;
}
