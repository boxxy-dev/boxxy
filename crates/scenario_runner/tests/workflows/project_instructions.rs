//! E2E Workflow: a project's `AGENTS.md` files in the system prompt.

use boxxy_claw_protocol::{ClawEngineEvent, ClawMessage, ProjectRules};
use boxxy_db::store::Store;
use boxxy_settings::Settings;
use scenario_runner::{MockStep, PaneDriver, TestWorkspace};
use serde_json::{Value, json};
use serial_test::serial;
use std::path::Path;
use std::time::Duration;

const TIMEOUT: Duration = Duration::from_secs(5);
const SECTION: &str = "[PROJECT INSTRUCTIONS]";

/// Sends `query` from `cwd` and returns the system prompt of its first request.
async fn ask(ws: &TestWorkspace, pane: &mut PaneDriver, cwd: &Path, query: &str) -> String {
    let before = ws.llm.main_requests().len();
    ws.llm.push_step(MockStep::text("Done."));
    pane.send(ClawMessage::ClawQuery {
        prompt_id: None,
        query: query.to_string(),
        snapshot: String::new(),
        cwd: cwd.to_string_lossy().into_owned(),
        image_attachments: Vec::new(),
        image_attachment_meta: Vec::new(),
        from_companion: false,
    })
    .await
    .expect("send");
    pane.wait_for_diagnosis(TIMEOUT).await.expect("reply");
    ws.llm.main_requests()[before].system_prompt_text()
}

#[tokio::test]
#[serial(boxxy_e2e)]
async fn rules_follow_the_folder_and_edits_reach_the_next_turn() {
    let mut ws = TestWorkspace::new().await.expect("workspace");
    let git = ws.file_path("app/.git");
    tokio::fs::create_dir_all(&git).await.expect("git dir");
    ws.write_file("app/AGENTS.md", "ROOT_RULE_1\n")
        .await
        .expect("root rules");
    ws.write_file("app/ui/AGENTS.md", "UI_RULE\n")
        .await
        .expect("ui rules");
    ws.write_file("app/src/main.rs", "fn main() {}\n")
        .await
        .expect("source");
    ws.write_file("other/AGENTS.md", "OTHER_RULE\n")
        .await
        .expect("other rules");

    let app = ws.file_path("app");
    let other = ws.file_path("other");
    let mut pane = ws
        .spawn_pane_in_dir("pane-rules-1", 0, app.clone())
        .await
        .expect("pane 1");
    pane.wait_ready(TIMEOUT).await.expect("ready 1");
    let mut second = ws
        .spawn_pane_in_dir("pane-rules-2", 1, other.clone())
        .await
        .expect("pane 2");
    second.wait_ready(TIMEOUT).await.expect("ready 2");

    let first = ask(&ws, &mut pane, &app, "Hello").await;
    assert!(first.contains(SECTION) && first.contains("ROOT_RULE_1"));
    assert!(!first.contains("UI_RULE") && !first.contains("OTHER_RULE"));

    let foreign = ask(&ws, &mut second, &other, "Hello").await;
    assert!(foreign.contains("OTHER_RULE") && !foreign.contains("ROOT_RULE_1"));

    // A subfolder without its own file changes nothing.
    let same = ask(&ws, &mut pane, &app.join("src"), "And now?").await;
    assert_eq!(first, same);

    let deeper = ask(&ws, &mut pane, &app.join("ui"), "And here?").await;
    let root_at = deeper.find("ROOT_RULE_1").expect("root rule");
    let ui_at = deeper.find("UI_RULE").expect("ui rule");
    assert!(root_at < ui_at);

    ws.write_file("app/AGENTS.md", "ROOT_RULE_2\n")
        .await
        .expect("edit rules");
    let edited = ask(&ws, &mut pane, &app, "Again").await;
    assert!(edited.contains("ROOT_RULE_2") && !edited.contains("ROOT_RULE_1"));

    // A side question keeps the rules of the conversation, and so its cached prompt.
    ws.write_file("app/AGENTS.md", "ROOT_RULE_3\n")
        .await
        .expect("edit rules again");
    ws.llm.push_btw_step(MockStep::text("Side answer."));
    pane.send_btw("Quick question?").await.expect("btw");
    pane.wait_for_next(TIMEOUT, |ev| {
        matches!(ev, ClawEngineEvent::BtwComplete { .. }).then_some(())
    })
    .await
    .expect("btw reply");
    let btw = ws.llm.btw_requests();
    assert_eq!(
        btw.last().expect("btw request").system_prompt_text(),
        edited
    );

    pane.shutdown().await;
    second.shutdown().await;
    ws.teardown().await;
}

#[tokio::test]
#[serial(boxxy_e2e)]
async fn guests_and_headless_workers_get_the_rules() {
    let mut ws = TestWorkspace::new().await.expect("workspace");
    ws.write_file("AGENTS.md", "SHARED_RULE\n")
        .await
        .expect("rules");
    let mut pane = ws.spawn_pane("pane-rules-3", 0).await.expect("pane");
    pane.wait_ready(TIMEOUT).await.expect("ready");

    ws.llm.push_steps([
        MockStep::text("Opening, @levi-kujo!"),
        MockStep::text("Guest answer."),
    ]);
    pane.send_query("/debate :levi-kujo Tabs or spaces for 1 turns")
        .await
        .expect("debate");
    for _ in 0..2 {
        pane.wait_for_diagnosis(TIMEOUT)
            .await
            .expect("debate reply");
    }

    let worker_seen = ws.llm.main_requests().len();
    ws.llm.push_steps([
        MockStep::tool_call(
            "summon_headless_worker",
            &json!({ "profile": "AUDITOR_PROFILE", "prompt": "Audit it." }),
        ),
        MockStep::dynamic(|req| {
            // The worker and its parent ask at the same time, in either order.
            if req.system_prompt_text().contains("AUDITOR_PROFILE") {
                return MockStep::text("Audit done.");
            }
            await_worker(&req.messages)
        }),
        MockStep::dynamic(|req| {
            if req.system_prompt_text().contains("AUDITOR_PROFILE") {
                return MockStep::text("Audit done.");
            }
            await_worker(&req.messages)
        }),
        MockStep::text("All done."),
    ]);
    pane.send_query("Summon an auditor.").await.expect("summon");
    pane.wait_for_diagnosis(TIMEOUT).await.expect("summary");

    let requests = ws.llm.main_requests();
    assert!(
        requests[worker_seen..]
            .iter()
            .any(|r| r.system_prompt_text().contains("AUDITOR_PROFILE"))
    );
    for request in &requests {
        assert!(request.system_prompt_text().contains("SHARED_RULE"));
    }

    pane.shutdown().await;
    ws.teardown().await;
}

fn await_worker(messages: &[Value]) -> MockStep {
    let task_id = messages
        .iter()
        .rev()
        .filter_map(|m| m.get("content").and_then(Value::as_str))
        .filter_map(|text| serde_json::from_str::<Value>(text).ok())
        .find_map(|v| v.get("task_id").and_then(Value::as_str).map(str::to_string))
        .expect("task_id of the worker");
    MockStep::tool_call("await_tasks", &json!({ "task_ids": [task_id] }))
}

#[tokio::test]
#[serial(boxxy_e2e)]
async fn private_and_companion_chats_stay_without_rules() {
    let mut ws = TestWorkspace::new().await.expect("workspace");
    ws.write_file("AGENTS.md", "PROJECT_RULE\n")
        .await
        .expect("rules");
    let cwd = ws.path().to_path_buf();

    let mut private = ws.spawn_incognito_pane("pane-rules-4").await;
    private.wait_ready(TIMEOUT).await.expect("incognito ready");
    let mut companion = ws
        .spawn_companion_session("companion:rules", 0)
        .await
        .expect("companion");
    companion
        .wait_ready(TIMEOUT)
        .await
        .expect("companion ready");

    for pane in [&mut private, &mut companion] {
        let prompt = ask(&ws, pane, &cwd, "Hello").await;
        assert!(!prompt.contains(SECTION) && !prompt.contains("PROJECT_RULE"));
    }

    private.shutdown().await;
    companion.shutdown().await;
    ws.teardown().await;
}

/// Every list of rules the UI was sent since event `from`.
fn announced(pane: &PaneDriver, from: usize) -> Vec<ProjectRules> {
    pane.events_since(from)
        .into_iter()
        .filter_map(|ev| match ev {
            ClawEngineEvent::ProjectRulesChanged(rules) => Some(rules),
            _ => None,
        })
        .collect()
}

async fn next_rules(pane: &mut PaneDriver) -> ProjectRules {
    pane.wait_for_next(TIMEOUT, |ev| match ev {
        ClawEngineEvent::ProjectRulesChanged(rules) => Some(rules.clone()),
        _ => None,
    })
    .await
    .expect("rules")
}

#[tokio::test]
#[serial(boxxy_e2e)]
async fn the_ui_hears_of_rules_when_they_change_and_when_it_reconnects() {
    let mut ws = TestWorkspace::new().await.expect("workspace");
    tokio::fs::create_dir_all(ws.file_path("app/.git"))
        .await
        .expect("git dir");
    ws.write_file("app/AGENTS.md", "ROOT_RULE\n")
        .await
        .expect("root rules");
    ws.write_file("app/ui/AGENTS.md", "UI_RULE\n")
        .await
        .expect("ui rules");
    let app = ws.file_path("app").canonicalize().expect("app");
    let file = |rel: &str| app.join(rel).display().to_string();

    let mut pane = ws
        .spawn_pane_in_dir("pane-rules-5", 0, app.clone())
        .await
        .expect("pane");
    pane.wait_ready(TIMEOUT).await.expect("ready");

    ask(&ws, &mut pane, &app, "Hello").await;
    let first = announced(&pane, 0);
    assert_eq!(first.len(), 1, "{first:?}");
    assert_eq!(first[0].root, app.display().to_string());
    assert_eq!(first[0].files[0].path, file("AGENTS.md"));
    assert_eq!(first[0].files[0].size_bytes, 10);

    // The same list is not sent twice.
    let seen = pane.all_events().len();
    ask(&ws, &mut pane, &app, "Again").await;
    assert!(announced(&pane, seen).is_empty());
    ask(&ws, &mut pane, &app.join("ui"), "And here?").await;
    let deeper = announced(&pane, seen);
    assert_eq!(deeper.len(), 1);
    assert_eq!(deeper[0].files[1].path, file("ui/AGENTS.md"));

    pane.advance_cursor_to_end();
    ws.rebind_pane_claim("pane-rules-5", "pane-rules-6");
    pane.send(ClawMessage::RebindPane {
        new_pane_id: "pane-rules-6".to_string(),
    })
    .await
    .expect("rebind");
    pane.set_local_pane_id("pane-rules-6");
    assert_eq!(next_rules(&mut pane).await, deeper[0]);

    // Another pane resumes it and learns them before its first turn.
    let session_id = pane.session_id().to_string();
    let store = Store::new(ws.db.pool());
    let deadline = tokio::time::Instant::now() + TIMEOUT;
    while !store
        .get_session(&session_id)
        .await
        .ok()
        .flatten()
        .is_some_and(|s| s.last_cwd.is_some_and(|dir| dir.ends_with("ui")))
    {
        assert!(tokio::time::Instant::now() < deadline, "not saved");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let mut second = ws.spawn_pane("pane-rules-7", 1).await.expect("pane 2");
    second.wait_ready(TIMEOUT).await.expect("ready 2");
    second
        .send(ClawMessage::ResumeSession {
            session_id,
            character_id: None,
        })
        .await
        .expect("resume");
    assert_eq!(next_rules(&mut second).await, deeper[0]);

    pane.shutdown().await;
    second.shutdown().await;
    ws.teardown().await;
}

#[tokio::test]
#[serial(boxxy_e2e)]
async fn switching_the_rules_off_removes_them_from_the_next_turn() {
    let mut ws = TestWorkspace::new().await.expect("workspace");
    ws.write_file("AGENTS.md", "PROJECT_RULE\n")
        .await
        .expect("rules");
    let cwd = ws.path().to_path_buf();
    let mut pane = ws.spawn_pane("pane-rules-8", 0).await.expect("pane");
    pane.wait_ready(TIMEOUT).await.expect("ready");
    let on = ask(&ws, &mut pane, &cwd, "Hello").await;

    Settings::update(|s| s.use_project_instructions = false);
    pane.send(ClawMessage::SettingsInvalidated)
        .await
        .expect("settings");
    let seen = pane.all_events().len();
    let off = ask(&ws, &mut pane, &cwd, "And now?").await;
    Settings::update(|s| s.use_project_instructions = true);

    assert!(on.contains("PROJECT_RULE"));
    assert!(!off.contains(SECTION) && !off.contains("PROJECT_RULE"));
    assert_eq!(announced(&pane, seen), [ProjectRules::default()]);

    pane.shutdown().await;
    ws.teardown().await;
}
