//! E2E Workflow: a real engine turn, applied to a pane the way the app does it.

use boxxy_claw_protocol::PersistentClawRow;
use boxxy_claw_widget::OverlayState;
use boxxy_terminal::{PaneState, reduce};
use scenario_runner::{MockStep, TestWorkspace, TurnGate};
use serde_json::json;
use serial_test::serial;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(5);

fn overlay(pane: &PaneState) -> OverlayState {
    pane.aux
        .as_ref()
        .map(|a| a.claw_overlay.overlay_state.clone())
        .unwrap_or_default()
}

#[tokio::test]
#[serial(boxxy_e2e)]
async fn engine_turn_drives_the_drawer_from_thinking_to_a_reply_and_idle() {
    let mut ws = TestWorkspace::new().await.expect("workspace");
    ws.write_file("a.txt", "hello\n").await.expect("write");
    let mut driver = ws.spawn_pane("pane-reducer", 0).await.expect("pane");
    driver.wait_ready(TIMEOUT).await.expect("ready");
    let gate = TurnGate::new();
    ws.llm.push_steps([
        MockStep::tool_call("file_read", &json!({ "path": "a.txt" })),
        MockStep::gated(gate.clone(), MockStep::text("It says hello.")),
    ]);

    let mut pane = PaneState::new_blank("pane-reducer");
    let mut applied = 0;
    let mut apply = |pane: &mut PaneState, driver: &scenario_runner::PaneDriver| {
        let events = driver.events_since(applied);
        applied += events.len();
        for event in events {
            let _ = reduce(pane, event);
        }
    };

    driver.send_query("Read a.txt").await.expect("query");
    gate.wait_entered().await;
    apply(&mut pane, &driver);
    assert_eq!(overlay(&pane), OverlayState::Thinking);
    let timeline = pane.claw_timeline().expect("rows");
    assert!(timeline.live_turn.active && timeline.live_turn.working);
    assert!(
        matches!(&timeline.full_rows.last().expect("row").data, PersistentClawRow::User { content, .. } if content == "Read a.txt"),
        "{:?}",
        timeline.full_rows
    );
    let before = timeline.full_rows.len();

    gate.release();
    driver.wait_for_diagnosis(TIMEOUT).await.expect("reply");
    apply(&mut pane, &driver);
    assert_eq!(overlay(&pane), OverlayState::Idle);
    let timeline = pane.claw_timeline().expect("rows");
    assert!(!timeline.live_turn.active);
    assert_eq!(timeline.full_rows.len(), before + 1);
    assert!(
        matches!(&timeline.full_rows.last().expect("row").data, PersistentClawRow::Diagnosis { content, trace, .. } if content.contains("It says hello.") && !trace.is_empty()),
        "{:?}",
        timeline.full_rows
    );

    driver.shutdown().await;
    ws.teardown().await;
}
