//! Commands the user always allows in a project.

use boxxy_claw_protocol::{ClawEngineEvent, ClawMessage, CommandRule};
use boxxy_settings::Settings;
use scenario_runner::{MockStep, PaneDriver, TestWorkspace};
use serde_json::json;
use serial_test::serial;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(10);

/// A project whose `make check` leaves a line in `ran`.
async fn setup(pane_id: &str) -> (TestWorkspace, PaneDriver) {
    let mut ws = TestWorkspace::new().await.expect("workspace");
    ws.write_file("Makefile", "check:\n\t@echo CHECKED >> ran\n")
        .await
        .unwrap();
    let mut pane = ws.spawn_pane(pane_id, 0).await.expect("pane");
    pane.wait_ready(TIMEOUT).await.expect("ready");
    (ws, pane)
}

fn project(ws: &TestWorkspace) -> String {
    let dir = ws.path().canonicalize().unwrap();
    dir.to_str().unwrap().to_string()
}

fn run(tool: &str, command: &str) -> MockStep {
    MockStep::tool_call(
        tool,
        &json!({ "command": command, "explanation": "Checks." }),
    )
}

async fn times_run(ws: &TestWorkspace) -> usize {
    let ran = ws.read_file("ran").await.unwrap_or_default();
    ran.lines().count()
}

/// Waits for the question about a command, and returns the command and what can be allowed.
async fn next_question(pane: &mut PaneDriver) -> (String, Option<CommandRule>) {
    pane.wait_for_next(TIMEOUT, |ev| match ev {
        ClawEngineEvent::ProposeBackgroundCommand { command, rule, .. }
        | ClawEngineEvent::ProposeTerminalCommand { command, rule, .. } => {
            Some((command.clone(), rule.clone()))
        }
        _ => None,
    })
    .await
    .expect("question")
}

/// Says no, which also ends the turn.
async fn refuse(pane: &mut PaneDriver) {
    pane.send(ClawMessage::CancelPending).await.unwrap();
    pane.wait_for_next(TIMEOUT, |ev| {
        matches!(ev, ClawEngineEvent::ProposalResolved { .. }).then_some(())
    })
    .await
    .expect("refused");
}

/// Lets the character run `command` and expects that nobody was asked.
async fn runs_unasked(ws: &TestWorkspace, pane: &mut PaneDriver, command: &str) {
    let before = times_run(ws).await;
    let start = pane.all_events().len();
    ws.llm
        .push_steps([run("sys_shell_exec", command), MockStep::text("Checked.")]);
    pane.send_query("Check it.").await.unwrap();
    pane.wait_for_diagnosis(TIMEOUT).await.unwrap();
    assert_eq!(times_run(ws).await, before + 1, "{command}");
    let asked = pane
        .events_since(start)
        .iter()
        .any(|ev| matches!(ev, ClawEngineEvent::ProposeBackgroundCommand { .. }));
    assert!(!asked, "{command}");
}

/// The character wants to run `command`, and the user says no.
async fn asks_first(
    ws: &TestWorkspace,
    pane: &mut PaneDriver,
    command: &str,
) -> Option<CommandRule> {
    ws.llm.push_step(run("sys_shell_exec", command));
    pane.send_query("Try it.").await.unwrap();
    let (asked, rule) = next_question(pane).await;
    assert_eq!(asked, command);
    refuse(pane).await;
    rule
}

#[tokio::test]
#[serial(boxxy_e2e)]
async fn an_allowed_command_runs_unasked_until_the_rule_is_removed() {
    let (mut ws, mut pane) = setup("pane-perm-allow").await;
    let rule = CommandRule {
        project: project(&ws),
        command: "make check".into(),
    };
    ws.llm.push_steps([
        run("sys_shell_exec", "make check"),
        MockStep::text("Checked."),
    ]);
    pane.send_query("Check it.").await.unwrap();
    assert_eq!(
        next_question(&mut pane).await,
        ("make check".to_string(), Some(rule.clone()))
    );
    assert_eq!(times_run(&ws).await, 0);

    // What the app does for "Always allow".
    Settings::try_update(|s| s.allow_command(&rule.project, &rule.command).unwrap()).unwrap();
    pane.send(ClawMessage::SettingsInvalidated).await.unwrap();
    pane.send(ClawMessage::BackgroundCommandReply { approved: true })
        .await
        .unwrap();
    pane.wait_for_diagnosis(TIMEOUT).await.unwrap();
    assert_eq!(times_run(&ws).await, 1);

    runs_unasked(&ws, &mut pane, "make check").await;
    runs_unasked(&ws, &mut pane, "make -s check").await;
    let mut other = ws.spawn_pane("pane-perm-other", 1).await.unwrap();
    other.wait_ready(TIMEOUT).await.unwrap();
    runs_unasked(&ws, &mut other, "make check").await;
    for command in ["cargo publish", "make check deploy", "make check; rm ran"] {
        assert_eq!(asks_first(&ws, &mut pane, command).await, None, "{command}");
    }

    // Preferences takes it back.
    Settings::update(|s| s.project_permissions.clear());
    pane.send(ClawMessage::SettingsInvalidated).await.unwrap();
    assert_eq!(asks_first(&ws, &mut pane, "make check").await, Some(rule));
    assert_eq!(times_run(&ws).await, 4);
    pane.shutdown().await;
    other.shutdown().await;
    ws.teardown().await;
}

#[tokio::test]
#[serial(boxxy_e2e)]
async fn a_terminal_command_follows_the_rules_too() {
    let (mut ws, mut pane) = setup("pane-perm-terminal").await;
    Settings::update(|s| s.allow_command(&project(&ws), "make check").unwrap());
    for (command, is_allowed) in [("make check", true), ("make lint", false)] {
        ws.llm.push_step(run("terminal_exec", command));
        pane.send_query("Go.").await.unwrap();
        let (approved, rule, cwd) = pane
            .wait_for_next(TIMEOUT, |ev| match ev {
                ClawEngineEvent::ProposeTerminalCommand {
                    auto_approve,
                    rule,
                    cwd,
                    ..
                } => Some((*auto_approve, rule.clone(), cwd.clone())),
                _ => None,
            })
            .await
            .expect("proposal");
        assert_eq!(approved, is_allowed);
        assert_eq!(rule.is_some(), !is_allowed);
        assert!(cwd.is_some());
        refuse(&mut pane).await;
    }
    pane.shutdown().await;
    ws.teardown().await;
}

#[tokio::test]
#[serial(boxxy_e2e)]
async fn a_worker_runs_what_is_always_allowed() {
    let (ws, mut pane) = setup("pane-perm-worker").await;
    Settings::update(|s| s.allow_command(&project(&ws), "make check").unwrap());
    let step = MockStep::dynamic(|request| {
        let text = request.flattened_message_text();
        let system = request.system_prompt_text();
        if system.contains("transient background worker") {
            if text.contains("[NOT RUN") {
                MockStep::text("WORKER_REPORT")
            } else if text.contains("exit_code") {
                run("sys_shell_exec", "make deploy")
            } else {
                run("sys_shell_exec", "make check")
            }
        } else if text.contains("Successfully summoned") {
            MockStep::text("A worker is on it.")
        } else {
            MockStep::tool_call(
                "summon_headless_worker",
                &json!({ "profile": "tester", "prompt": "Check it." }),
            )
        }
    });
    ws.llm.push_steps(vec![step; 5]);
    pane.send_query("Let a worker check it.").await.unwrap();
    pane.wait_for_diagnosis(TIMEOUT).await.unwrap();
    let start = std::time::Instant::now();
    while !ws
        .llm
        .main_requests()
        .iter()
        .any(|r| r.flattened_message_text().contains("[NOT RUN"))
    {
        assert!(start.elapsed() < TIMEOUT, "the worker did not finish");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(times_run(&ws).await, 1);
    pane.shutdown().await;
    let mut ws = ws;
    ws.teardown().await;
}
