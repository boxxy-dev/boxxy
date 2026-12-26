//! E2E Workflow 7: Real Linux PTY + `/bin/bash` `OSC 7` / `OSC 133` shell integration,
//! `PtyRegistry` detach / 4 MB ring-buffer capture / reattach lifecycle, and headless
//! `boxxy-cli` `+doctor` & `+env` verification against an isolated `--config-dir`.

use boxxy_agent::pty::registry::DetachOutcome;
use boxxy_claw::engine::ClawMessage;
use boxxy_cli::{ParseOutcome, parse_and_dispatch};
use scenario_runner::{MockStep, TestWorkspace};
use serial_test::serial;
use std::process::ExitCode;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(5);

#[tokio::test]
#[serial(boxxy_e2e)]
async fn real_pty_shell_integration_detach_ring_buffer_and_reattach_workflow() {
    let mut ws = TestWorkspace::new().await.expect("workspace");
    let mut pty = ws
        .spawn_pty_bash("pane-pty-e2e", ":1.pty_owner")
        .await
        .expect("spawn PTY bash");

    // 1. Wait for interactive prompt and verify Boxxy's zero-config Bash integration
    //    emits `OSC 133;A` semantic prompt markers and `OSC 7` CWD reporting!
    pty.send_line("printf 'READY_MARKER_%d\\n' 1")
        .expect("send initial command");
    let initial_out = pty
        .wait_for_output("READY_MARKER_1", TIMEOUT)
        .await
        .expect("receive initial PTY output");
    assert!(
        initial_out.contains("\x1b]133;"),
        "expected OSC 133 semantic shell integration markers in PTY stream, got:\n{initial_out:?}"
    );
    assert!(
        initial_out.contains("\x1b]7;file://"),
        "expected OSC 7 CWD reporting marker in PTY stream"
    );

    // 2. Enable persistence, wait until a child job is demonstrably running (`shell_has_active_process`),
    //    and then simulate UI disconnect so `PtyRegistry` detaches rather than reaping an idle shell!
    pty.set_persistence(true).await;
    pty.send_line(
        "bash -c 'printf \"CHILD_%s\\n\" RUNNING_NOW; sleep 0.25; printf \"DETACHED_RING_%s\\n\" 9001'",
    )
    .expect("start active child job");
    pty.wait_for_output("CHILD_RUNNING_NOW", TIMEOUT)
        .await
        .expect("child process actively running before disconnect");

    let outcomes = pty.simulate_ui_disconnect().await;
    assert_eq!(outcomes, vec![(pty.pid(), DetachOutcome::Detached)]);

    let detached_list = ws.agent_state.pty_registry.list_detached().await;
    assert!(
        detached_list.iter().any(|(pid, _, _)| *pid == pty.pid()),
        "detached session must be listed in PtyRegistry"
    );

    // Allow the background command inside the detached shell to emit into the 4 MB ring buffer.
    tokio::time::sleep(Duration::from_millis(350)).await;

    // 3. Reattach and verify the detached output was preserved in `RingBuffer` AND live I/O resumes!
    let replayed = pty.reattach().await.expect("reattach to detached PTY");
    assert!(
        replayed.contains("DETACHED_RING_9001"),
        "ring buffer must replay output produced while UI was disconnected; got:\n{replayed:?}"
    );

    pty.send_line("printf 'LIVE_AFTER_REATTACH_%d\\n' 2")
        .expect("send post-reattach command");
    pty.wait_for_output("LIVE_AFTER_REATTACH_2", TIMEOUT)
        .await
        .expect("live I/O works after reattach");

    drop(pty);
    ws.teardown().await;
}

#[tokio::test]
#[serial(boxxy_e2e)]
async fn cli_doctor_and_env_actions_succeed_against_isolated_config_dir() {
    let mut ws = TestWorkspace::new().await.expect("workspace");
    let cfg_dir = ws.config_root().to_string_lossy().into_owned();
    let cwd = ws.path().to_path_buf();

    // `parse_and_dispatch` creates its own lightweight single-threaded Tokio runtime internally
    // inside `ActionContext::run_async`, so invoke it on `spawn_blocking` just like process startup.
    let cfg_for_doctor = cfg_dir.clone();
    let cwd_for_doctor = cwd.clone();
    let doctor_outcome = tokio::task::spawn_blocking(move || {
        parse_and_dispatch(
            [
                "boxxy-terminal",
                "--dev",
                "--ephemeral",
                "--instance=e2e",
                "+doctor",
                "--json",
                "--config-dir",
                &cfg_for_doctor,
            ],
            Some(&cwd_for_doctor),
        )
    })
    .await
    .expect("join +doctor");
    assert!(
        matches!(doctor_outcome, ParseOutcome::Exit(code) if code == ExitCode::SUCCESS || code == ExitCode::from(1)),
        "+doctor must exit cleanly without panicking or touching GTK"
    );

    let env_outcome = tokio::task::spawn_blocking(move || {
        parse_and_dispatch(
            [
                "boxxy-terminal",
                "--dev",
                "--ephemeral",
                "--instance=e2e",
                "+env",
                "--config-dir",
                &cfg_dir,
            ],
            Some(&cwd),
        )
    })
    .await
    .expect("join +env");
    assert!(
        matches!(env_outcome, ParseOutcome::Exit(code) if code == ExitCode::SUCCESS),
        "+env must exit with ExitCode::SUCCESS"
    );
    assert!(
        boxxy_sys_utils::is_dev_instance() && boxxy_sys_utils::is_ephemeral_mode(),
        "CLI +actions in E2E suite must keep isolated dev/ephemeral overrides intact"
    );

    ws.teardown().await;
}

#[tokio::test]
#[serial(boxxy_e2e)]
async fn ten_tab_pty_and_registry_spawn_close_loop_leaves_zero_leaked_entries_or_buffers() {
    let mut ws = TestWorkspace::new().await.expect("workspace");
    let char_registry = boxxy_agent::claw::CharacterRegistry::load_or_default(&ws.db).await;
    let first_char_id = char_registry
        .snapshot()
        .await
        .catalog
        .first()
        .expect("seeded character catalog")
        .config
        .id
        .clone();
    let workspace_reg = boxxy_claw::registry::workspace::global_workspace().await;

    let mut spawned_pids = Vec::with_capacity(10);
    let mut pane_ids = Vec::with_capacity(10);

    for idx in 0..10 {
        let pane_id = format!("pane-scale-loop-{idx}");
        let owner = format!(":1.scale_{idx}");

        // 1. Spawn a real PTY + bash session and verify prompt readiness.
        let pty = ws
            .spawn_pty_bash(&pane_id, &owner)
            .await
            .expect("spawn loop PTY");
        let pid = pty.pid();
        pty.send_line(&format!("printf 'TAB_READY_%d\\n' {idx}"))
            .expect("write ready marker");
        pty.wait_for_output(&format!("TAB_READY_{idx}"), TIMEOUT)
            .await
            .expect("observe tab output");

        // 2. Register in WorkspaceRegistry and claim + release a character on CharacterRegistry.
        workspace_reg
            .update_pane_state(
                pane_id.clone(),
                None,
                None,
                ws.path().to_string_lossy().into_owned(),
                Some("printf".to_string()),
                Some(format!("TAB_READY_{idx}")),
            )
            .await;
        let claimed = char_registry
            .try_claim(
                pane_id.clone(),
                boxxy_claw_protocol::characters::HolderKind::Pane,
                first_char_id.clone(),
                owner,
            )
            .await
            .expect("claim character in loop");
        assert!(!claimed.session_id.is_empty());

        // 3. Close the pane cleanly (release claim, unregister workspace pane, remove PTY).
        assert!(char_registry.release_holder(&pane_id).await.is_some());
        workspace_reg.unregister_pane(pane_id.clone()).await;
        drop(pty);
        ws.agent_state.pty_registry.remove(pid).await;

        spawned_pids.push(pid);
        pane_ids.push(pane_id);
    }

    assert!(
        workspace_reg.get_all_agents().await.is_empty(),
        "WorkspaceRegistry must return to 0 panes after closing all 10 tabs"
    );
    assert!(
        char_registry.snapshot().await.claims.is_empty(),
        "CharacterRegistry must hold 0 claims after closing all 10 tabs"
    );
    assert!(
        ws.agent_state.pty_registry.list_detached().await.is_empty(),
        "PtyRegistry must retain 0 detached RingBuffers after closing all 10 tabs"
    );
    for (pane_id, pid) in pane_ids.iter().zip(spawned_pids) {
        assert!(
            ws.agent_state
                .pty_registry
                .find_pid_by_pane_id(pane_id)
                .await
                .is_none(),
            "PtyRegistry must not leak closed pane {pane_id}"
        );
        assert!(
            ws.agent_state
                .pty_registry
                .process_state(pid)
                .await
                .is_none(),
            "PtyRegistry must not retain removed pid {pid}"
        );
    }

    ws.teardown().await;
}

#[tokio::test]
#[serial(boxxy_e2e)]
async fn a_program_that_just_ended_is_not_reported_as_running() {
    let mut ws = TestWorkspace::new().await.expect("workspace");
    let mut pane = ws.spawn_pane("pane-live-fg", 1).await.expect("spawn pane");
    pane.wait_ready(TIMEOUT).await.expect("pane ready");
    let pty = ws
        .spawn_pty_bash("pane-live-fg", ":1.fg_owner")
        .await
        .expect("spawn PTY bash");
    pty.send_line("printf 'PROMPT_%d\\n' 1").expect("send");
    pty.wait_for_output("PROMPT_1", TIMEOUT)
        .await
        .expect("shell ready");

    // The poll reported a program that is gone by now.
    pane.send(ClawMessage::ForegroundProcessChanged {
        process_name: "ended-program".to_string(),
    })
    .await
    .expect("stale status");
    tokio::time::sleep(Duration::from_millis(200)).await;
    ws.llm.push_step(MockStep::text("At the prompt."));
    pane.send_query("What is running?").await.expect("query");
    pane.wait_for_diagnosis(TIMEOUT).await.expect("reply");
    let requests = ws.llm.main_requests();
    let conversation = requests.last().expect("request").conversation_text();
    assert!(
        !conversation.contains("TUI WARNING") && !conversation.contains("ended-program"),
        "{conversation}"
    );

    // One that still runs is reported.
    pty.send_line("bash -c 'printf \"NOW_%s\\n\" RUNNING; sleep 20; true'")
        .expect("start program");
    pty.wait_for_output("NOW_RUNNING", TIMEOUT)
        .await
        .expect("program runs");
    ws.llm.push_step(MockStep::text("Something runs."));
    pane.send_query("And now?").await.expect("query");
    pane.wait_for_diagnosis(TIMEOUT).await.expect("reply");
    let requests = ws.llm.main_requests();
    let conversation = requests.last().expect("request").conversation_text();
    assert!(
        conversation.contains("--- TUI WARNING ---")
            && conversation.contains("`sys_shell_exec` still works"),
        "{conversation}"
    );

    pane.shutdown().await;
    ws.teardown().await;
}
