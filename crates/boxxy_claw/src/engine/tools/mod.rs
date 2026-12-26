pub mod character_creator;
pub mod image;
pub mod orchestration;
pub mod scrollback;
pub mod skills;
pub mod sys_shell;
pub mod tasks;
pub mod terminal;
pub mod workspace;

use crate::engine::ClawEngineEvent;
use crate::engine::session::SessionState;
use boxxy_core_toolbox::{ApprovalHandler, ApprovalOutcome};
use serde::Serialize;
use std::sync::Arc;
use tokio::sync::Mutex;

use boxxy_db::Db;
pub use sys_shell::{StopCommandTool, SysShellArgs, SysShellOutput, SysShellTool};

#[derive(Clone)]
pub struct ClawApprovalHandler {
    pub tx_ui: async_channel::Sender<ClawEngineEvent>,
    pub state: Arc<Mutex<SessionState>>,
    pub db: Arc<Mutex<Option<Db>>>,
    pub session_id: String,
    pub pane_id: String,
}

impl ClawApprovalHandler {
    pub async fn begin_tool(&self, tool_name: &'static str) {
        self.report_tool_started(tool_name.to_string()).await;
        boxxy_telemetry::track_tool_use(tool_name).await;
    }

    pub async fn finish_tool<T: Serialize + Sync + ?Sized>(
        &self,
        tool_name: &'static str,
        output: &T,
    ) {
        let json = serde_json::to_string(output).unwrap_or_default();
        self.report_tool_result(tool_name.to_string(), json).await;
    }

    /// Asks whether to run a command outside the terminal. `rule` is offered as "Always allow", and
    /// `trust_folder` as "Trust this folder".
    pub async fn propose_command(
        &self,
        command: String,
        explanation: String,
        rule: Option<boxxy_claw_protocol::CommandRule>,
        trust_folder: Option<String>,
    ) -> ApprovalOutcome {
        if self.state.lock().await.effective_companion_mode() {
            return ApprovalOutcome::Rejected;
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        let (agent_name, character_id) = {
            let state = self.state.lock().await;
            state.effective_speaker()
        };

        {
            let mut state = self.state.lock().await;
            state.pending_background_reply = Some(tx);
            state.pending_proposal_summary =
                Some(format!("background command `{command}` ({explanation})"));
        }

        let event = ClawEngineEvent::ProposeBackgroundCommand {
            agent_name,
            character_id,
            command,
            explanation,
            rule,
            trust_folder,
            usage: None,
        };

        crate::engine::persist_visual_event(
            self.db.clone(),
            self.session_id.clone(),
            self.live_pane_id().await,
            &event,
        );

        if self.tx_ui.send(event).await.is_err() {
            return ApprovalOutcome::Rejected;
        }

        rx.await.unwrap_or(ApprovalOutcome::Rejected)
    }

    async fn live_pane_id(&self) -> String {
        let state_pid = self.state.lock().await.pane_id.clone();
        if state_pid.is_empty() {
            self.pane_id.clone()
        } else {
            state_pid
        }
    }
}

#[async_trait::async_trait]
impl ApprovalHandler for ClawApprovalHandler {
    async fn propose_file_write(
        &self,
        path: String,
        content: String,
        diff: boxxy_claw_protocol::FileDiff,
    ) -> ApprovalOutcome {
        let (agent_name, character_id, vibe_enabled, cwd, is_companion) = {
            let state = self.state.lock().await;
            let (name, cid) = state.effective_speaker();
            (
                name,
                cid,
                state.vibe_enabled,
                state.current_dir.clone(),
                state.effective_companion_mode(),
            )
        };
        if is_companion {
            return ApprovalOutcome::Rejected;
        }

        let settings = boxxy_settings::Settings::load();
        let auto_approve =
            crate::engine::permissions::may_write_file(&settings, &path, &cwd, vibe_enabled);

        if auto_approve {
            {
                let mut state = self.state.lock().await;
                state
                    .current_turn_trace
                    .push(boxxy_claw_protocol::TurnTraceItem::Edit {
                        diff: diff.clone(),
                        auto_approved: true,
                    });
            }
            let event = ClawEngineEvent::ProposeFileWrite {
                agent_name,
                character_id,
                path,
                // In auto-approve (/vibe) mode, the write is executed immediately by the tool
                // and the UI only renders `diff`; omit full file `content` to avoid cloning
                // multi-megabyte strings across the event channel during long sessions.
                content: String::new(),
                diff: Some(diff),
                trust_folder: None,
                auto_approve: true,
                usage: None,
            };

            crate::engine::persist_visual_event(
                self.db.clone(),
                self.session_id.clone(),
                self.live_pane_id().await,
                &event,
            );

            let _ = self.tx_ui.send(event).await;
            return ApprovalOutcome::Approved;
        }

        let trust_folder =
            crate::engine::permissions::folder_for_file(&settings, &path, &cwd, vibe_enabled);
        let (tx, rx) = tokio::sync::oneshot::channel();
        {
            let mut state = self.state.lock().await;
            state.pending_file_reply = Some(tx);
            state.pending_proposal_summary = Some(format!(
                "file edit on `{path}` (+{} / -{} lines)",
                diff.stats.added_lines, diff.stats.removed_lines
            ));
        }

        let event = ClawEngineEvent::ProposeFileWrite {
            agent_name: agent_name.clone(),
            character_id: character_id.clone(),
            path,
            content,
            diff: Some(diff.clone()),
            trust_folder,
            auto_approve: false,
            usage: None,
        };

        crate::engine::persist_visual_event(
            self.db.clone(),
            self.session_id.clone(),
            self.live_pane_id().await,
            &event,
        );

        if self.tx_ui.send(event).await.is_err() {
            return ApprovalOutcome::Rejected;
        }

        let outcome = rx.await.unwrap_or(ApprovalOutcome::Rejected);
        if matches!(outcome, ApprovalOutcome::Approved) {
            let edit_item = boxxy_claw_protocol::TurnTraceItem::Edit {
                diff,
                auto_approved: false,
            };
            self.state
                .lock()
                .await
                .current_turn_trace
                .push(edit_item.clone());
            let _ = self
                .tx_ui
                .send(ClawEngineEvent::TurnTraceProgress {
                    agent_name,
                    character_id,
                    item: Some(edit_item),
                    active_status: None,
                })
                .await;
        }
        outcome
    }

    async fn propose_file_delete(&self, path: String) -> ApprovalOutcome {
        if self.state.lock().await.effective_companion_mode() {
            return ApprovalOutcome::Rejected;
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        let (agent_name, character_id) = {
            let state = self.state.lock().await;
            state.effective_speaker()
        };

        {
            let mut state = self.state.lock().await;
            state.pending_file_delete_reply = Some(tx);
            state.pending_proposal_summary = Some(format!("file_delete `{path}`"));
        }

        let event = ClawEngineEvent::ProposeFileDelete {
            agent_name,
            character_id,
            path,
            usage: None,
        };

        crate::engine::persist_visual_event(
            self.db.clone(),
            self.session_id.clone(),
            self.live_pane_id().await,
            &event,
        );

        if self.tx_ui.send(event).await.is_err() {
            return ApprovalOutcome::Rejected;
        }

        rx.await.unwrap_or(ApprovalOutcome::Rejected)
    }

    async fn propose_kill_process(&self, pid: u32, process_name: String) -> ApprovalOutcome {
        if self.state.lock().await.effective_companion_mode() {
            return ApprovalOutcome::Rejected;
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        let (agent_name, character_id) = {
            let state = self.state.lock().await;
            state.effective_speaker()
        };

        {
            let mut state = self.state.lock().await;
            state.pending_kill_process_reply = Some(tx);
            state.pending_proposal_summary =
                Some(format!("kill_process PID {pid} ({process_name})"));
        }

        let event = ClawEngineEvent::ProposeKillProcess {
            agent_name,
            character_id,
            pid,
            process_name,
            usage: None,
        };

        crate::engine::persist_visual_event(
            self.db.clone(),
            self.session_id.clone(),
            self.live_pane_id().await,
            &event,
        );

        if self.tx_ui.send(event).await.is_err() {
            return ApprovalOutcome::Rejected;
        }

        rx.await.unwrap_or(ApprovalOutcome::Rejected)
    }

    async fn propose_background_command(
        &self,
        command: String,
        explanation: String,
    ) -> ApprovalOutcome {
        self.propose_command(command, explanation, None, None).await
    }

    async fn propose_get_clipboard(&self) -> ApprovalOutcome {
        if self.state.lock().await.effective_companion_mode() {
            return ApprovalOutcome::Rejected;
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        let (agent_name, character_id) = {
            let state = self.state.lock().await;
            state.effective_speaker()
        };

        {
            let mut state = self.state.lock().await;
            state.pending_get_clipboard_reply = Some(tx);
            state.pending_proposal_summary = Some("get_clipboard".to_string());
        }

        let event = ClawEngineEvent::ProposeGetClipboard {
            agent_name,
            character_id,
            usage: None,
        };

        crate::engine::persist_visual_event(
            self.db.clone(),
            self.session_id.clone(),
            self.live_pane_id().await,
            &event,
        );

        if self.tx_ui.send(event).await.is_err() {
            return ApprovalOutcome::Rejected;
        }

        rx.await.unwrap_or(ApprovalOutcome::Rejected)
    }

    async fn propose_set_clipboard(&self, text: String) -> ApprovalOutcome {
        if self.state.lock().await.effective_companion_mode() {
            return ApprovalOutcome::Rejected;
        }
        let (tx, rx) = tokio::sync::oneshot::channel();
        let (agent_name, character_id) = {
            let state = self.state.lock().await;
            state.effective_speaker()
        };

        {
            let mut state = self.state.lock().await;
            state.pending_set_clipboard_reply = Some(tx);
            state.pending_proposal_summary = Some("set_clipboard".to_string());
        }

        let event = ClawEngineEvent::ProposeSetClipboard {
            agent_name,
            character_id,
            text,
            usage: None,
        };

        crate::engine::persist_visual_event(
            self.db.clone(),
            self.session_id.clone(),
            self.live_pane_id().await,
            &event,
        );

        if self.tx_ui.send(event).await.is_err() {
            return ApprovalOutcome::Rejected;
        }

        rx.await.unwrap_or(ApprovalOutcome::Rejected)
    }

    async fn report_tool_result(&self, tool_name: String, result: String) {
        let trace_item = boxxy_claw_protocol::tool_result_to_trace_item(&tool_name, &result);
        let (agent_name, character_id, is_headless) = {
            let mut state = self.state.lock().await;
            if let Some(ref item) = trace_item {
                state.current_turn_trace.push(item.clone());
            }
            let (name, cid) = state.effective_speaker();
            (name, cid, state.is_headless)
        };

        if let Some(item) = trace_item {
            let _ = self
                .tx_ui
                .send(ClawEngineEvent::TurnTraceProgress {
                    agent_name: agent_name.clone(),
                    character_id: character_id.clone(),
                    item: Some(item),
                    active_status: None,
                })
                .await;
        }

        let event = ClawEngineEvent::ToolResult {
            agent_name,
            character_id,
            tool_name,
            result,
            usage: None,
        };

        if !is_headless {
            crate::engine::persist_visual_event(
                self.db.clone(),
                self.session_id.clone(),
                self.live_pane_id().await,
                &event,
            );
        }

        let _ = self.tx_ui.send(event).await;
    }

    async fn report_tool_started(&self, tool_name: String) {
        let (agent_name, character_id) = {
            let state = self.state.lock().await;
            state.effective_speaker()
        };
        let _ = self
            .tx_ui
            .send(ClawEngineEvent::ToolCallStarted {
                agent_name,
                character_id,
                tool_name,
            })
            .await;
    }

    async fn set_thinking(&self, thinking: bool) {
        let (agent_name, character_id) = {
            let state = self.state.lock().await;
            state.effective_speaker()
        };
        let _ = self
            .tx_ui
            .send(ClawEngineEvent::AgentThinking {
                agent_name,
                character_id,
                is_thinking: thinking,
            })
            .await;
    }

    async fn current_dir(&self) -> Option<String> {
        let dir = self.state.lock().await.current_dir.clone();
        if dir.is_empty() { None } else { Some(dir) }
    }

    async fn record_file_read(&self, path: String, content_hash: u64) {
        let mut state = self.state.lock().await;
        state.read_file_hashes.insert(path, content_hash);
    }

    async fn check_stale_file_before_write(
        &self,
        path: &str,
        disk_content: Option<&str>,
    ) -> Option<String> {
        let disk = disk_content?;
        let known_hash = *self.state.lock().await.read_file_hashes.get(path)?;
        let current_hash = boxxy_core_toolbox::hash_file_content(disk);
        if current_hash == known_hash {
            None
        } else {
            Some(format!(
                "File `{path}` has been modified on disk since you last read or edited it. Call `file_read` on `{path}` first so you do not overwrite manual user changes."
            ))
        }
    }

    async fn record_file_snapshot_before_write(
        &self,
        path: String,
        previous_content: Option<String>,
        new_content_hash: u64,
    ) {
        const MAX_SNAPSHOT_BYTES: usize = 8 * 1024 * 1024;
        let mut state = self.state.lock().await;
        state
            .read_file_hashes
            .insert(path.clone(), new_content_hash);

        // Only capture the pre-turn state of `path` the first time it is modified in a turn
        // so multiple edits to the same file within one turn roll back all the way to the
        // pre-turn baseline on `/undo`.
        if !state.current_turn_snapshots.iter().any(|(p, _)| p == &path) {
            let current_bytes: usize = state
                .current_turn_snapshots
                .iter()
                .map(|(_, c)| c.as_ref().map_or(0, String::len))
                .sum();
            let add_bytes = previous_content.as_ref().map_or(0, String::len);
            if current_bytes.saturating_add(add_bytes) <= MAX_SNAPSHOT_BYTES {
                state.current_turn_snapshots.push((path, previous_content));
            }
        }
    }

    async fn record_file_deleted(&self, path: String, previous_content: Option<String>) {
        const MAX_SNAPSHOT_BYTES: usize = 8 * 1024 * 1024;
        let mut state = self.state.lock().await;
        state.read_file_hashes.remove(&path);

        if let Some(pos) = state
            .current_turn_snapshots
            .iter()
            .position(|(p, _)| p == &path)
        {
            // If `path` was newly created earlier in this same turn (`None`) and then deleted,
            // its net disk state matches the pre-turn baseline, so drop the no-op entry.
            if state.current_turn_snapshots[pos].1.is_none() {
                state.current_turn_snapshots.remove(pos);
            }
            return;
        }

        if let Some(prev) = previous_content {
            let current_bytes: usize = state
                .current_turn_snapshots
                .iter()
                .map(|(_, c)| c.as_ref().map_or(0, String::len))
                .sum();
            if current_bytes.saturating_add(prev.len()) <= MAX_SNAPSHOT_BYTES {
                state.current_turn_snapshots.push((path, Some(prev)));
            }
        }
    }
}

#[async_trait::async_trait]
impl boxxy_mcp::rig_bridge::tool::McpToolObserver for ClawApprovalHandler {
    async fn on_tool_started(&self, tool_name: String) {
        boxxy_telemetry::track_tool_use(&tool_name).await;
        self.report_tool_started(tool_name).await;
    }

    async fn on_tool_result(&self, tool_name: String, result: String) {
        self.report_tool_result(tool_name, result).await;
    }
}

pub mod set_state;
pub mod summon_headless;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::ClawEnvironment;
    use crate::engine::session::ClawSession;
    use boxxy_claw_protocol::{CommandInfo, CommandState};
    use rig::tool::{Tool, ToolContext};

    fn finished(session_id: String, command: String) -> CommandInfo {
        CommandInfo {
            id: "cmd-1".into(),
            session_id,
            command,
            cwd: String::new(),
            state: CommandState::Exited,
            exit_code: Some(0),
            started_at: chrono::Utc::now(),
            finished_at: Some(chrono::Utc::now()),
            log_path: String::new(),
            last_line: String::new(),
            background: false,
            reported: false,
            hidden: false,
        }
    }

    struct CaptureCmdEnv {
        commands: std::sync::Mutex<Vec<String>>,
    }

    #[async_trait::async_trait]
    impl ClawEnvironment for CaptureCmdEnv {
        async fn exec_shell(&self, _: String) -> anyhow::Result<(i32, String, String)> {
            Err(anyhow::anyhow!("not used"))
        }
        async fn start_command(
            &self,
            session_id: String,
            command: String,
            cwd: String,
        ) -> anyhow::Result<CommandInfo> {
            let info = finished(session_id, format!("{cwd}$ {command}"));
            self.commands.lock().unwrap().push(info.command.clone());
            Ok(info)
        }
        async fn wait_command(
            &self,
            _: String,
            _: Option<std::time::Duration>,
        ) -> anyhow::Result<CommandInfo> {
            Ok(finished(String::new(), String::new()))
        }
        async fn command_output(&self, _: String, _: usize) -> anyhow::Result<String> {
            Ok("ok".to_string())
        }
        async fn spawn_detached(&self, _: String, _: String) -> anyhow::Result<u32> {
            Ok(1)
        }
        async fn read_file(&self, _: String, _: u32, _: u32) -> anyhow::Result<String> {
            Ok(String::new())
        }
        async fn write_file(&self, _: String, _: String) -> anyhow::Result<()> {
            Ok(())
        }
        async fn list_directory(&self, _: String) -> anyhow::Result<Vec<(String, bool, u64)>> {
            Ok(vec![])
        }
        async fn delete_file(&self, _: String) -> anyhow::Result<()> {
            Ok(())
        }
        async fn kill_process(&self, _: u32, _: i32) -> anyhow::Result<()> {
            Ok(())
        }
        async fn get_clipboard(&self) -> anyhow::Result<String> {
            Ok(String::new())
        }
        async fn set_clipboard(&self, _: String) -> anyhow::Result<()> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn sys_shell_tool_follows_live_session_cwd() {
        let (session, _tx, _rx_ui) = ClawSession::new("pane_cwd".to_string());
        let state = session.state.clone();
        let approval = Arc::new(ClawApprovalHandler {
            tx_ui: session.tx_ui.clone(),
            state: state.clone(),
            db: Arc::new(Mutex::new(None)),
            session_id: session.session_id.clone(),
            pane_id: "pane_cwd".to_string(),
        });

        let env = Arc::new(CaptureCmdEnv {
            commands: std::sync::Mutex::new(Vec::new()),
        });

        let tool = SysShellTool {
            env: env.clone(),
            current_dir: "/initial/dir".to_string(),
            approval,
        };

        let mut ctx = ToolContext::default();
        // Turn 1: live CWD in SessionState is "/turn1/dir"
        state.lock().await.current_dir = "/turn1/dir".to_string();
        tool.call(
            &mut ctx,
            SysShellArgs {
                command: "git status".to_string(),
                explanation: String::new(),
                timeout_secs: None,
                background: false,
            },
        )
        .await
        .unwrap();

        // Turn 2: user cd'd to "/turn2/new_dir" without rebuilding SysShellTool
        state.lock().await.current_dir = "/turn2/new_dir".to_string();
        tool.call(
            &mut ctx,
            SysShellArgs {
                command: "git diff".to_string(),
                explanation: String::new(),
                timeout_secs: Some(60),
                background: false,
            },
        )
        .await
        .unwrap();

        let recorded = env.commands.lock().unwrap().clone();
        assert_eq!(
            recorded,
            vec![
                "/turn1/dir$ git status".to_string(),
                "/turn2/new_dir$ git diff".to_string(),
            ]
        );
    }

    #[tokio::test]
    async fn commands_that_change_things_wait_for_approval() {
        let (session, _tx, _rx) = ClawSession::new("pane_ask".to_string());
        let state = session.state.clone();
        let (tx_ui, rx_ui) = async_channel::unbounded();
        let env = Arc::new(CaptureCmdEnv {
            commands: std::sync::Mutex::new(Vec::new()),
        });
        let tool = SysShellTool {
            env: env.clone(),
            current_dir: String::new(),
            approval: Arc::new(ClawApprovalHandler {
                tx_ui,
                state: state.clone(),
                db: Arc::new(Mutex::new(None)),
                session_id: session.session_id.clone(),
                pane_id: "pane_ask".to_string(),
            }),
        };
        let run = || SysShellArgs {
            command: "make install".to_string(),
            explanation: "Installs it.".to_string(),
            timeout_secs: None,
            background: false,
        };
        let ran = || env.commands.lock().unwrap().len();

        for approved in [false, true] {
            let answer = async {
                loop {
                    if let ClawEngineEvent::ProposeBackgroundCommand { command, .. } =
                        rx_ui.recv().await.unwrap()
                    {
                        assert_eq!(command, "make install");
                        assert_eq!(ran(), 0);
                        break;
                    }
                }
                let reply = state.lock().await.pending_background_reply.take().unwrap();
                let _ = reply.send(if approved {
                    ApprovalOutcome::Approved
                } else {
                    ApprovalOutcome::Rejected
                });
            };
            let mut ctx = ToolContext::default();
            let (out, ()) = tokio::join!(tool.call(&mut ctx, run()), answer);
            let out = out.unwrap();
            assert_eq!(out.output.contains("[USER_EXPLICIT_REJECT]"), !approved);
            assert_eq!(ran(), usize::from(approved));
        }

        // Nobody could answer a worker without a pane.
        state.lock().await.is_headless = true;
        let mut ctx = ToolContext::default();
        let out = tool.call(&mut ctx, run()).await.unwrap();
        assert_eq!(out.exit_code, Some(126));
        assert!(!out.output.contains("[USER_EXPLICIT_REJECT]"));
        assert_eq!(ran(), 1);
    }

    #[tokio::test]
    async fn stale_file_guard_and_snapshot_ledger_preserve_baseline() {
        let (session, _tx, _rx_ui) = ClawSession::new("pane_undo".to_string());
        let state = session.state.clone();
        let (tx_ui, _rx) = async_channel::unbounded();
        let approval = ClawApprovalHandler {
            tx_ui,
            state: state.clone(),
            db: Arc::new(Mutex::new(None)),
            session_id: session.session_id.clone(),
            pane_id: "pane_undo".to_string(),
        };

        let path = "/tmp/example_project/main.rs".to_string();
        let v1 = "fn main() { println!(\"v1\"); }";
        let v2 = "fn main() { println!(\"v2\"); }";
        let v3 = "fn main() { println!(\"v3\"); }";

        // 1. Agent reads v1
        approval
            .record_file_read(path.clone(), boxxy_core_toolbox::hash_file_content(v1))
            .await;

        // 2. Disk still has v1 -> not stale
        assert!(
            approval
                .check_stale_file_before_write(&path, Some(v1))
                .await
                .is_none()
        );

        // 3. User externally edits file to "manual edit" -> stale!
        let stale_err = approval
            .check_stale_file_before_write(&path, Some("fn main() { /* manual */ }"))
            .await;
        assert!(stale_err.is_some());

        // 4. Agent edits v1 -> v2, then v2 -> v3 in the same turn; snapshot must keep v1 as baseline
        approval
            .record_file_snapshot_before_write(
                path.clone(),
                Some(v1.to_string()),
                boxxy_core_toolbox::hash_file_content(v2),
            )
            .await;
        approval
            .record_file_snapshot_before_write(
                path.clone(),
                Some(v2.to_string()),
                boxxy_core_toolbox::hash_file_content(v3),
            )
            .await;

        let lock = state.lock().await;
        assert_eq!(lock.current_turn_snapshots.len(), 1);
        assert_eq!(lock.current_turn_snapshots[0].0, path);
        assert_eq!(lock.current_turn_snapshots[0].1.as_deref(), Some(v1));
    }

    #[test]
    fn claw_tool_footprints_parallelize_pane_reads_and_serialize_shell_and_terminal_proposals() {
        use crate::engine::tools::scrollback::ReadScrollbackTool;
        use crate::engine::tools::skills::ActivateSkillTool;
        use crate::engine::tools::tasks::ListTasksTool;
        use crate::engine::tools::terminal::TerminalCommandTool;
        use crate::engine::tools::workspace::{ListActiveAgentsTool, ReadPaneTool};
        use serde_json::json;

        let (session, _tx, _rx_ui) = ClawSession::new("pane_fp".to_string());
        let state = session.state.clone();
        let db = Arc::new(Mutex::new(None));
        let approval = Arc::new(ClawApprovalHandler {
            tx_ui: session.tx_ui.clone(),
            state: state.clone(),
            db: db.clone(),
            session_id: session.session_id.clone(),
            pane_id: "pane_fp".to_string(),
        });
        let env: Arc<dyn ClawEnvironment> = Arc::new(CaptureCmdEnv {
            commands: std::sync::Mutex::new(Vec::new()),
        });

        let read_pane = ReadPaneTool {
            tx_ui: session.tx_ui.clone(),
            state: state.clone(),
            approval: approval.clone(),
        }
        .footprint(&serde_json::from_value(json!({ "agent_name": "pane-2" })).unwrap());

        let read_scrollback = ReadScrollbackTool {
            tx_ui: session.tx_ui.clone(),
            state: state.clone(),
            approval: approval.clone(),
        }
        .footprint(
            &serde_json::from_value(json!({ "max_lines": 100, "offset_lines": 100 })).unwrap(),
        );

        let list_agents = ListActiveAgentsTool {
            tx_ui: session.tx_ui.clone(),
            state: state.clone(),
            approval: approval.clone(),
        }
        .footprint(&serde_json::from_value(json!({})).unwrap());

        let list_tasks = ListTasksTool {
            state: state.clone(),
            tx_ui: session.tx_ui.clone(),
            approval: approval.clone(),
        }
        .footprint(&serde_json::from_value(json!({})).unwrap());

        let activate_skill = ActivateSkillTool {
            pane_id: "pane_fp".to_string(),
            approval: approval.clone(),
        }
        .footprint(&serde_json::from_value(json!({ "name": "demo-skill" })).unwrap());

        let terminal_exec = TerminalCommandTool {
            tx_ui: session.tx_ui.clone(),
            state: state.clone(),
            db,
            session_id: session.session_id,
            pane_id: "pane_fp".to_string(),
        }
        .footprint(
            &serde_json::from_value(
                json!({ "command": "cargo check", "explanation": "Verify workspace" }),
            )
            .unwrap(),
        );

        let prepare_char = crate::engine::tools::character_creator::PrepareCharacterAssetsTool {
            current_dir: "/workspace".to_string(),
            state,
            approval: approval.clone(),
            characters_dir_override: None,
        }
        .footprint(&serde_json::from_value(json!({ "slug": "sora-dev" })).unwrap());

        let sys_shell = SysShellTool {
            env,
            current_dir: "/workspace".to_string(),
            approval,
        }
        .footprint(&serde_json::from_value(json!({ "command": "uname -a" })).unwrap());

        assert!(!read_pane.conflicts_with(&read_scrollback));
        assert!(!read_pane.conflicts_with(&list_agents));
        assert!(!list_tasks.conflicts_with(&activate_skill));
        assert!(read_pane.conflicts_with(&terminal_exec));
        assert!(read_scrollback.conflicts_with(&sys_shell));
        assert!(terminal_exec.conflicts_with(&sys_shell));
        assert!(read_pane.conflicts_with(&prepare_char));
    }
}
