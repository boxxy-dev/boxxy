//! Commands of `sys_shell_exec` that outlive their turn: who is told when they end, and who
//! stops them. A command waits for a file instead of real minutes.

use boxxy_claw_protocol::{AgentStatus, ClawEngineEvent, ClawMessage, CommandInfo, CommandState};
use boxxy_settings::Settings;
use scenario_runner::{MockStep, PaneDriver, TestWorkspace, TurnGate};
use serde_json::json;
use serial_test::serial;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(10);
/// Long enough for a wrong turn to show up.
const QUIET: Duration = Duration::from_millis(400);
/// Ends when the test creates the file `go`.
const BUILD: &str = "echo compiling; until [ -e go ]; do sleep 0.05; done; echo BUILD_DONE; exit 3";

async fn setup(pane_id: &str) -> (TestWorkspace, PaneDriver) {
    let mut ws = TestWorkspace::new().await.expect("workspace");
    Settings::update(|s| s.ask_before_shell = false);
    let mut pane = ws.spawn_pane(pane_id, 0).await.expect("pane");
    pane.wait_ready(TIMEOUT).await.expect("ready");
    (ws, pane)
}

async fn teardown(mut ws: TestWorkspace, mut pane: PaneDriver) {
    pane.shutdown().await;
    Settings::update(|s| s.ask_before_shell = true);
    ws.teardown().await;
}

fn build_step() -> MockStep {
    MockStep::tool_call(
        "sys_shell_exec",
        &json!({ "command": BUILD, "explanation": "Builds.", "timeout_secs": 1 }),
    )
}

/// The first turn: the build takes longer than the wait, and the character finishes its reply.
async fn start_build(ws: &TestWorkspace, pane: &mut PaneDriver) -> CommandInfo {
    ws.llm
        .push_steps([build_step(), MockStep::text("The build is running.")]);
    pane.send_query("Build it.").await.unwrap();
    let (reply, _) = pane.wait_for_diagnosis(TIMEOUT).await.expect("reply");
    assert_eq!(reply, "The build is running.");
    only_command(ws, pane.session_id()).await
}

async fn only_command(ws: &TestWorkspace, session_id: &str) -> CommandInfo {
    let commands = ws.env.list_commands(session_id.into()).await.unwrap();
    assert_eq!(commands.len(), 1, "{commands:?}");
    commands[0].clone()
}

async fn finish_build(ws: &TestWorkspace, command: &CommandInfo) {
    ws.write_file("go", "").await.unwrap();
    let ended = ws
        .env
        .wait_command(command.id.clone(), Some(TIMEOUT))
        .await
        .unwrap();
    assert_eq!(ended.state, CommandState::Exited);
}

async fn until(what: &str, mut done: impl AsyncFnMut() -> bool) {
    let start = std::time::Instant::now();
    while !done().await {
        assert!(start.elapsed() < TIMEOUT, "{what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

fn last_request(ws: &TestWorkspace) -> String {
    ws.llm.main_requests().last().unwrap().conversation_text()
}

fn assert_reports_build(text: &str, command: &CommandInfo) {
    for part in [
        "FINISHED COMMANDS",
        "ended with exit code 3",
        "BUILD_DONE",
        &command.log_path,
    ] {
        assert!(text.contains(part), "`{part}` is missing in:\n{text}");
    }
}

#[tokio::test]
#[serial(boxxy_e2e)]
async fn an_idle_character_comes_back_when_the_build_is_done() {
    let (ws, mut pane) = setup("pane-long-idle").await;
    let command = start_build(&ws, &mut pane).await;
    assert!(command.is_running() && command.background);
    let result = last_request(&ws);
    assert!(result.contains("compiling"), "{result}");
    assert!(result.contains(&command.id) && result.contains(&command.log_path));

    ws.llm.push_step(MockStep::text("The build failed."));
    finish_build(&ws, &command).await;
    let notice = pane
        .wait_for_next(TIMEOUT, |ev| match ev {
            ClawEngineEvent::SystemMessage { text } => Some(text.clone()),
            _ => None,
        })
        .await
        .expect("notice");
    assert!(notice.contains("exit code 3"), "{notice}");
    let (reply, _) = pane.wait_for_diagnosis(TIMEOUT).await.expect("woken");
    assert_eq!(reply, "The build failed.");
    assert_reports_build(&last_request(&ws), &command);

    // It stays in the history, but is not reported as news again.
    ws.llm.push_step(MockStep::text("You're welcome."));
    pane.send_query("Thanks.").await.unwrap();
    pane.wait_for_diagnosis(TIMEOUT).await.unwrap();
    assert_eq!(last_request(&ws).matches("FINISHED COMMANDS (").count(), 1);
    teardown(ws, pane).await;
}

#[tokio::test]
#[serial(boxxy_e2e)]
async fn a_busy_character_gets_all_results_together_after_its_turn() {
    let (ws, mut pane) = setup("pane-long-busy").await;
    let command = start_build(&ws, &mut pane).await;
    let gate = TurnGate::new();
    let second = json!({
        "command": "until [ -e go ]; do sleep 0.05; done; echo SECOND_DONE",
        "explanation": "Serves.",
        "background": true
    });
    ws.llm.push_steps([
        MockStep::tool_call("sys_shell_exec", &second),
        MockStep::gated(gate.clone(), MockStep::text("Still talking.")),
        MockStep::text("Both are done."),
    ]);
    pane.send_query("Start another one.").await.unwrap();
    gate.wait_entered().await;
    let requests = ws.llm.main_requests().len();
    finish_build(&ws, &command).await;
    until("second command", async || {
        let commands = ws.env.list_commands(pane.session_id().into()).await;
        commands.unwrap().iter().all(|c| !c.is_running())
    })
    .await;
    tokio::time::sleep(QUIET).await;
    assert_eq!(
        ws.llm.main_requests().len(),
        requests,
        "it must not interrupt"
    );

    gate.release();
    let (first, _) = pane.wait_for_diagnosis(TIMEOUT).await.unwrap();
    assert_eq!(first, "Still talking.");
    let (reply, _) = pane.wait_for_diagnosis(TIMEOUT).await.unwrap();
    assert_eq!(reply, "Both are done.");
    let text = last_request(&ws);
    assert_reports_build(&text, &command);
    assert!(text.contains("SECOND_DONE"));
    tokio::time::sleep(QUIET).await;
    assert_eq!(
        ws.llm.main_requests().len(),
        requests + 1,
        "one turn for both"
    );
    teardown(ws, pane).await;
}

#[tokio::test]
#[serial(boxxy_e2e)]
async fn a_queued_message_takes_the_result_along() {
    let (ws, mut pane) = setup("pane-long-queue").await;
    let command = start_build(&ws, &mut pane).await;
    let gate = TurnGate::new();
    ws.llm.push_steps([
        MockStep::gated(gate.clone(), MockStep::text("First.")),
        MockStep::text("Second."),
    ]);
    pane.send_query("Tell me something.").await.unwrap();
    gate.wait_entered().await;
    pane.send_query("QUEUED_QUESTION").await.unwrap();
    finish_build(&ws, &command).await;
    tokio::time::sleep(QUIET).await;
    let requests = ws.llm.main_requests().len();
    gate.release();
    pane.wait_for_diagnosis(TIMEOUT).await.unwrap();
    let (reply, _) = pane.wait_for_diagnosis(TIMEOUT).await.unwrap();
    assert_eq!(reply, "Second.");
    let text = last_request(&ws);
    assert!(text.contains("QUEUED_QUESTION"));
    assert_reports_build(&text, &command);
    tokio::time::sleep(QUIET).await;
    assert_eq!(ws.llm.main_requests().len(), requests + 1);
    teardown(ws, pane).await;
}

#[tokio::test]
#[serial(boxxy_e2e)]
async fn a_sleeping_or_stopped_character_is_not_woken() {
    for asleep in [true, false] {
        let (ws, mut pane) = setup("pane-long-quiet").await;
        let command = start_build(&ws, &mut pane).await;
        if asleep {
            pane.send(ClawMessage::SleepToggle(true)).await.unwrap();
            pane.wait_for_status(&AgentStatus::Sleep, TIMEOUT)
                .await
                .unwrap();
        } else {
            let gate = TurnGate::new();
            ws.llm
                .push_step(MockStep::gated(gate.clone(), MockStep::text("Never seen.")));
            pane.send_query("Think hard.").await.unwrap();
            gate.wait_entered().await;
            pane.send_query("/stop").await.unwrap();
            pane.wait_for_next(TIMEOUT, |ev| match ev {
                ClawEngineEvent::SystemMessage { text } if text.contains("Stopped") => Some(()),
                _ => None,
            })
            .await
            .unwrap();
            gate.release();
        }
        assert!(only_command(&ws, pane.session_id()).await.is_running());
        let requests = ws.llm.main_requests().len();
        finish_build(&ws, &command).await;
        tokio::time::sleep(QUIET).await;
        assert_eq!(ws.llm.main_requests().len(), requests, "asleep: {asleep}");

        if asleep {
            pane.send(ClawMessage::SleepToggle(false)).await.unwrap();
            pane.wait_for_status(&AgentStatus::Waiting, TIMEOUT)
                .await
                .unwrap();
        }
        ws.llm.push_step(MockStep::text("I see it now."));
        pane.send_query("And?").await.unwrap();
        let (reply, _) = pane.wait_for_diagnosis(TIMEOUT).await.unwrap();
        assert_eq!(reply, "I see it now.");
        assert_reports_build(&last_request(&ws), &command);
        teardown(ws, pane).await;
    }
}

#[tokio::test]
#[serial(boxxy_e2e)]
async fn a_command_stopped_on_purpose_wakes_nobody() {
    let (ws, mut pane) = setup("pane-long-stopped").await;
    let command = start_build(&ws, &mut pane).await;
    ws.llm.push_steps([
        MockStep::tool_call("stop_command", &json!({ "id": command.id })),
        MockStep::text("Stopped it."),
    ]);
    pane.send_query("Stop the build.").await.unwrap();
    pane.wait_for_diagnosis(TIMEOUT).await.unwrap();
    let stopped = only_command(&ws, pane.session_id()).await;
    assert_eq!(stopped.state, CommandState::Stopped);
    let requests = ws.llm.main_requests().len();
    tokio::time::sleep(QUIET).await;
    assert_eq!(ws.llm.main_requests().len(), requests);

    // The user stops one: no turn either, but the next one says so.
    ws.llm
        .push_steps([build_step(), MockStep::text("Running again.")]);
    pane.send_query("Build again.").await.unwrap();
    pane.wait_for_diagnosis(TIMEOUT).await.unwrap();
    let commands = ws
        .env
        .list_commands(pane.session_id().into())
        .await
        .unwrap();
    let running = commands.iter().find(|c| c.is_running()).unwrap();
    let requests = ws.llm.main_requests().len();
    ws.env.stop_command(running.id.clone()).await.unwrap();
    tokio::time::sleep(QUIET).await;
    assert_eq!(ws.llm.main_requests().len(), requests);
    ws.llm.push_step(MockStep::text("I know."));
    pane.send_query("I stopped it.").await.unwrap();
    pane.wait_for_diagnosis(TIMEOUT).await.unwrap();
    assert!(last_request(&ws).contains("was stopped after"));
    teardown(ws, pane).await;
}

#[tokio::test]
#[serial(boxxy_e2e)]
async fn stopping_the_turn_ends_only_the_command_it_waits_for() {
    for message in [None, Some(ClawMessage::Abort)] {
        let (ws, mut pane) = setup("pane-long-stop").await;
        let background = start_build(&ws, &mut pane).await;
        ws.llm.push_step(MockStep::tool_call(
            "sys_shell_exec",
            &json!({ "command": "sleep 100", "explanation": "Waits." }),
        ));
        pane.send_query("Wait for something.").await.unwrap();
        until("not started", async || {
            let commands = ws.env.list_commands(pane.session_id().into()).await;
            commands.unwrap().len() == 2
        })
        .await;
        match message {
            Some(message) => pane.send(message).await.unwrap(),
            None => pane.send_query("/stop").await.unwrap(),
        }
        until("still there", async || {
            let commands = ws.env.list_commands(pane.session_id().into()).await;
            commands.unwrap().len() == 1
        })
        .await;
        let left = only_command(&ws, pane.session_id()).await;
        assert!(left.id == background.id && left.is_running());
        ws.env.stop_command(left.id).await.unwrap();
        teardown(ws, pane).await;
    }
}

#[tokio::test]
#[serial(boxxy_e2e)]
async fn closing_the_pane_ends_its_commands_and_resuming_keeps_them() {
    let (mut ws, mut pane) = setup("pane-long-old").await;
    let command = start_build(&ws, &mut pane).await;
    let session_id = pane.session_id().to_string();

    let mut other = ws.spawn_pane("pane-long-new", 1).await.unwrap();
    other.wait_ready(TIMEOUT).await.unwrap();
    other
        .send(ClawMessage::ResumeSession {
            session_id: session_id.clone(),
            character_id: None,
        })
        .await
        .unwrap();
    pane.wait_for_next(TIMEOUT, |ev| {
        matches!(ev, ClawEngineEvent::Evicted).then_some(())
    })
    .await
    .expect("evicted");
    other.wait_ready(TIMEOUT).await.expect("resumed");
    assert!(only_command(&ws, &session_id).await.is_running());

    // The pane that has the conversation now is told.
    ws.llm.push_step(MockStep::text("Done over here."));
    finish_build(&ws, &command).await;
    let (reply, _) = other.wait_for_diagnosis(TIMEOUT).await.unwrap();
    assert_eq!(reply, "Done over here.");
    assert_reports_build(&last_request(&ws), &command);

    tokio::fs::remove_file(ws.file_path("go")).await.unwrap();
    ws.llm
        .push_steps([build_step(), MockStep::text("Running once more.")]);
    other.send_query("Again.").await.unwrap();
    other.wait_for_diagnosis(TIMEOUT).await.unwrap();
    let requests = ws.llm.main_requests().len();
    other.send(ClawMessage::Deactivate).await.unwrap();
    until("still running", async || {
        let commands = ws.env.list_commands(session_id.clone()).await.unwrap();
        commands.iter().all(|c| !c.is_running())
    })
    .await;
    assert_eq!(ws.llm.main_requests().len(), requests);
    other.shutdown().await;
    teardown(ws, pane).await;
}

/// A worker is gone after its reply, so it never leaves a command behind.
#[tokio::test]
#[serial(boxxy_e2e)]
async fn a_headless_worker_waits_and_then_stops_the_command() {
    let (ws, mut pane) = setup("pane-long-worker").await;
    let worker_command = json!({
        "command": "echo WORKER_OUTPUT; sleep 100",
        "explanation": "Waits.",
        "timeout_secs": 1,
        "background": true
    });
    // Both sessions share the mock model, so each answer depends on who asks.
    let step = MockStep::dynamic(move |request| {
        let text = request.flattened_message_text();
        if request
            .system_prompt_text()
            .contains("transient background worker")
        {
            if text.contains("WORKER_OUTPUT\\n") || text.contains("cannot wait longer") {
                assert!(text.contains("cannot wait longer"), "{text}");
                assert!(!text.contains("Still running in the background"), "{text}");
                MockStep::text("WORKER_REPORT")
            } else {
                MockStep::tool_call("sys_shell_exec", &worker_command)
            }
        } else if text.contains("Successfully summoned") {
            MockStep::text("A worker is on it.")
        } else {
            MockStep::tool_call(
                "summon_headless_worker",
                &json!({ "profile": "tester", "prompt": "Run it." }),
            )
        }
    });
    ws.llm
        .push_steps([step.clone(), step.clone(), step.clone(), step]);
    pane.send_query("Let a worker do it.").await.unwrap();
    pane.wait_for_diagnosis(TIMEOUT).await.unwrap();
    until("worker not done", async || {
        ws.llm.main_requests().iter().any(|r| {
            r.flattened_message_text()
                .contains("Stopped after 1 seconds")
        })
    })
    .await;
    teardown(ws, pane).await;
}

#[tokio::test]
#[serial(boxxy_e2e)]
async fn a_server_that_fails_to_start_is_seen_at_once() {
    let (ws, mut pane) = setup("pane-long-server").await;
    let serve = |command: &str| {
        MockStep::tool_call(
            "sys_shell_exec",
            &json!({ "command": command, "explanation": "Serves.", "background": true }),
        )
    };
    ws.llm.push_steps([
        serve("echo 'port 8080 is taken' >&2; exit 1"),
        MockStep::text("The port is taken."),
    ]);
    pane.send_query("Start the server.").await.unwrap();
    pane.wait_for_diagnosis(TIMEOUT).await.unwrap();
    let text = last_request(&ws);
    assert!(text.contains("port 8080 is taken") && !text.contains("Still running"));
    let commands = ws.env.list_commands(pane.session_id().into()).await;
    assert!(commands.unwrap().is_empty());

    // One that runs can be read, although its log changes all the time.
    ws.llm.push_steps([
        serve(
            "echo LISTENING; until [ -e go ]; do sleep 0.05; done; echo REQUEST_FAILED; sleep 100",
        ),
        MockStep::text("It runs."),
    ]);
    pane.send_query("Try again.").await.unwrap();
    pane.wait_for_diagnosis(TIMEOUT).await.unwrap();
    let server = only_command(&ws, pane.session_id()).await;
    ws.write_file("go", "").await.unwrap();
    until("no output", async || {
        only_command(&ws, pane.session_id()).await.last_line == "REQUEST_FAILED"
    })
    .await;
    ws.llm.push_steps([
        MockStep::tool_call("file_read", &json!({ "path": server.log_path })),
        MockStep::text("A request failed."),
    ]);
    pane.send_query("What does the log say?").await.unwrap();
    pane.wait_for_diagnosis(TIMEOUT).await.unwrap();
    let text = last_request(&ws);
    assert!(text.contains("COMMANDS STILL RUNNING") && text.contains("REQUEST_FAILED"));

    let log = std::fs::OpenOptions::new()
        .append(true)
        .open(&server.log_path);
    std::io::Write::write_all(&mut log.unwrap(), b"more\n").unwrap();
    ws.llm.push_step(MockStep::text("Fine."));
    pane.send_query("OK.").await.unwrap();
    pane.wait_for_diagnosis(TIMEOUT).await.unwrap();
    assert!(!last_request(&ws).contains("EXTERNALLY MODIFIED"));
    ws.env.stop_command(server.id).await.unwrap();
    teardown(ws, pane).await;
}

/// `background` is no way around the approval.
#[tokio::test]
#[serial(boxxy_e2e)]
async fn background_commands_wait_for_approval() {
    let (ws, mut pane) = setup("pane-long-ask").await;
    Settings::update(|s| s.ask_before_shell = true);
    ws.llm.push_step(MockStep::tool_call(
        "sys_shell_exec",
        &json!({ "command": "touch started", "explanation": "Starts.", "background": true }),
    ));
    pane.send_query("Start it.").await.unwrap();
    pane.wait_for_next(TIMEOUT, |ev| {
        matches!(ev, ClawEngineEvent::ProposeBackgroundCommand { .. }).then_some(())
    })
    .await
    .expect("asked");
    pane.send(ClawMessage::BackgroundCommandReply { approved: false })
        .await
        .unwrap();
    tokio::time::sleep(QUIET).await;
    assert!(!ws.file_path("started").exists());
    teardown(ws, pane).await;
}

async fn next_list(pane: &mut PaneDriver, wanted: impl Fn(&[CommandInfo]) -> bool) {
    pane.wait_for_next(TIMEOUT, |ev| match ev {
        ClawEngineEvent::CommandsChanged(commands) => wanted(commands).then_some(()),
        _ => None,
    })
    .await
    .expect("list of commands");
}

fn lists_since(pane: &PaneDriver, from: usize) -> usize {
    pane.events_since(from)
        .iter()
        .filter(|ev| matches!(ev, ClawEngineEvent::CommandsChanged(_)))
        .count()
}

#[tokio::test]
#[serial(boxxy_e2e)]
async fn the_ui_follows_background_commands_and_controls_them() {
    let (mut ws, mut pane) = setup("pane-long-ui").await;
    // A command the character waits for is not listed.
    let run = |command: &str| {
        MockStep::tool_call(
            "sys_shell_exec",
            &json!({ "command": command, "explanation": "Runs.", "background": true }),
        )
    };
    ws.llm.push_steps([run("true"), MockStep::text("Done.")]);
    let from = pane.all_events().len();
    pane.send_query("Quick one.").await.unwrap();
    pane.wait_for_diagnosis(TIMEOUT).await.unwrap();
    assert_eq!(lists_since(&pane, from), 0);

    ws.llm.push_steps([
        run("echo READY; until [ -e go ]; do sleep 0.05; done; echo MORE; sleep 100"),
        MockStep::text("It runs."),
    ]);
    pane.send_query("Serve it.").await.unwrap();
    next_list(&mut pane, |c| {
        c.len() == 1 && c[0].is_running() && c[0].last_line == "READY"
    })
    .await;
    let (_, trace) = pane.wait_for_diagnosis(TIMEOUT).await.unwrap();
    let command = only_command(&ws, pane.session_id()).await;
    assert!(
        trace.iter().any(|item| matches!(
            item,
            boxxy_claw_protocol::TurnTraceItem::Tool { label, command_id: Some(id), .. }
                if *id == command.id && label.starts_with("$ echo READY")
        )),
        "{trace:?}"
    );

    // Nothing is sent while there is no new output.
    let from = pane.all_events().len();
    tokio::time::sleep(Duration::from_millis(1_200)).await;
    assert_eq!(lists_since(&pane, from), 0);
    ws.write_file("go", "").await.unwrap();
    next_list(&mut pane, |c| c[0].last_line == "MORE").await;

    // Another pane that takes the conversation over learns them again.
    let mut other = ws.spawn_pane("pane-long-ui-2", 1).await.unwrap();
    other.wait_ready(TIMEOUT).await.unwrap();
    other
        .send(ClawMessage::ResumeSession {
            session_id: pane.session_id().to_string(),
            character_id: None,
        })
        .await
        .unwrap();
    next_list(&mut other, |c| c.len() == 1 && c[0].is_running()).await;

    // A command that runs cannot be dismissed, only stopped, and that starts no turn.
    let requests = ws.llm.main_requests().len();
    let command_id = command.id.clone();
    let dismiss = ClawMessage::DismissCommand { command_id };
    other.send(dismiss.clone()).await.unwrap();
    other
        .send(ClawMessage::StopCommand {
            command_id: command.id.clone(),
        })
        .await
        .unwrap();
    next_list(&mut other, |c| {
        c.len() == 1 && c[0].state == CommandState::Stopped
    })
    .await;
    other.send(dismiss).await.unwrap();
    next_list(&mut other, <[_]>::is_empty).await;
    tokio::time::sleep(QUIET).await;
    assert_eq!(ws.llm.main_requests().len(), requests);

    // The character is still told about it.
    ws.llm.push_step(MockStep::text("I know."));
    other.send_query("I stopped it.").await.unwrap();
    other.wait_for_diagnosis(TIMEOUT).await.unwrap();
    assert!(last_request(&ws).contains("was stopped after"));
    other.shutdown().await;
    teardown(ws, pane).await;
}

#[tokio::test]
#[serial(boxxy_e2e)]
async fn a_new_conversation_starts_with_an_empty_list() {
    let (ws, mut pane) = setup("pane-long-fresh").await;
    start_build(&ws, &mut pane).await;
    let from = pane.all_events().len();
    pane.send(ClawMessage::Initialize).await.unwrap();
    until("still there", async || {
        let commands = ws.env.list_commands(pane.session_id().into()).await;
        commands.unwrap().is_empty()
    })
    .await;
    tokio::time::sleep(QUIET).await;
    let lists: Vec<_> = pane
        .events_since(from)
        .into_iter()
        .filter_map(|ev| match ev {
            ClawEngineEvent::CommandsChanged(commands) => Some(commands),
            _ => None,
        })
        .collect();
    assert_eq!(lists, [Vec::new()]);
    teardown(ws, pane).await;
}
