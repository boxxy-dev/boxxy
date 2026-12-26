pub mod agent;
pub mod agent_config;
pub(crate) mod commands;
pub mod context;
pub mod dispatcher;
pub mod fsm;
pub mod permissions;
pub mod project;
pub mod session;
pub mod summarization;
pub mod tools;
pub mod turn;
pub mod vibe_guard;

pub use boxxy_claw_protocol::{
    ClawEngineEvent, ClawEnvironment, ClawEvent, ClawMessage, PersistentClawRow, ScheduledTask,
    SpawnLocation, TaskStatus, TaskType,
};
pub use fsm::state::*;

use boxxy_db::Db;
pub use session::ClawSession;
use std::sync::Arc;
use tokio::sync::Mutex;

pub fn persist_visual_event(
    db_cell: Arc<Mutex<Option<Db>>>,
    session_id: String,
    pane_id: String,
    event: &ClawEngineEvent,
) {
    if let Some(row) = PersistentClawRowExt::from_engine_event(pane_id, event) {
        tokio::spawn(async move {
            let db_val = {
                let db_guard = db_cell.lock().await;
                db_guard.as_ref().cloned()
            };
            if let Some(db) = db_val {
                let store = boxxy_db::store::Store::new(db.pool());
                if let Ok(json) = serde_json::to_string(&row) {
                    let _ = store.add_claw_event(&session_id, &json).await;
                }
            }
        });
    }
}

/// Extension trait to keep the `from_engine_event` logic in the engine crate for now
pub struct PersistentClawRowExt;

impl PersistentClawRowExt {
    #[must_use]
    #[allow(clippy::too_many_lines)]
    pub fn from_engine_event(
        pane_id: String,
        event: &ClawEngineEvent,
    ) -> Option<PersistentClawRow> {
        match event {
            ClawEngineEvent::UserMessage {
                content,
                images,
                text_attachments,
            } => Some(PersistentClawRow::User {
                pane_id,
                content: content.clone(),
                images: images.clone(),
                text_attachments: text_attachments.clone(),
            }),
            ClawEngineEvent::DiagnosisComplete {
                agent_name,
                character_id,
                diagnosis,
                trace,
                usage,
                ..
            } => Some(PersistentClawRow::Diagnosis {
                pane_id,
                agent_name: Some(agent_name.clone()),
                character_id: Some(character_id.clone()),
                content: diagnosis.clone(),
                trace: trace.clone(),
                usage: usage.clone(),
            }),
            ClawEngineEvent::InjectCommand {
                agent_name,
                character_id,
                command,
                diagnosis,
                trace,
                usage,
                ..
            } => Some(PersistentClawRow::Suggested {
                pane_id,
                agent_name: Some(agent_name.clone()),
                character_id: Some(character_id.clone()),
                diagnosis: diagnosis.clone(),
                command: command.clone(),
                trace: trace.clone(),
                usage: usage.clone(),
            }),
            ClawEngineEvent::ProposeFileWrite {
                agent_name,
                character_id,
                path,
                content,
                diff,
                auto_approve,
                usage,
                ..
            } => {
                let resolved_diff = diff
                    .clone()
                    .unwrap_or_else(|| boxxy_claw_protocol::FileDiff::fallback_new(path, content));
                Some(PersistentClawRow::FileDiff {
                    pane_id,
                    agent_name: Some(agent_name.clone()),
                    character_id: Some(character_id.clone()),
                    diff: resolved_diff,
                    auto_approved: *auto_approve,
                    usage: usage.clone(),
                })
            }
            ClawEngineEvent::ProposeFileDelete {
                agent_name,
                character_id,
                path,
                usage,
                ..
            } => Some(PersistentClawRow::Diagnosis {
                pane_id,
                agent_name: Some(agent_name.clone()),
                character_id: Some(character_id.clone()),
                content: format!("Proposed file deletion: `{path}`"),
                trace: Vec::new(),
                usage: usage.clone(),
            }),
            ClawEngineEvent::ProposeKillProcess {
                agent_name,
                character_id,
                pid,
                process_name,
                usage,
                ..
            } => Some(PersistentClawRow::Diagnosis {
                pane_id,
                agent_name: Some(agent_name.clone()),
                character_id: Some(character_id.clone()),
                content: format!("Proposed killing process: {process_name} (PID: {pid})"),
                trace: Vec::new(),
                usage: usage.clone(),
            }),
            ClawEngineEvent::ProposeGetClipboard {
                agent_name,
                character_id,
                usage,
            } => Some(PersistentClawRow::Diagnosis {
                pane_id,
                agent_name: Some(agent_name.clone()),
                character_id: Some(character_id.clone()),
                content: "Proposed reading from clipboard.".to_string(),
                trace: Vec::new(),
                usage: usage.clone(),
            }),
            ClawEngineEvent::ProposeSetClipboard {
                agent_name,
                character_id,
                text,
                usage,
            } => Some(PersistentClawRow::Diagnosis {
                pane_id,
                agent_name: Some(agent_name.clone()),
                character_id: Some(character_id.clone()),
                content: format!("Proposed writing to clipboard:\n```\n{text}\n```"),
                trace: Vec::new(),
                usage: usage.clone(),
            }),
            ClawEngineEvent::ProposeTerminalCommand {
                command,
                explanation,
                agent_name,
                character_id,
                usage,
                ..
            } => Some(PersistentClawRow::Suggested {
                pane_id,
                agent_name: Some(agent_name.clone()),
                character_id: Some(character_id.clone()),
                diagnosis: explanation.clone(),
                command: command.clone(),
                trace: Vec::new(),
                usage: usage.clone(),
            }),
            ClawEngineEvent::ToolResult {
                agent_name,
                character_id,
                tool_name,
                result,
                usage,
            } => {
                if tool_name == "list_processes" {
                    Some(PersistentClawRow::ProcessList {
                        pane_id,
                        agent_name: Some(agent_name.clone()),
                        character_id: Some(character_id.clone()),
                        result_json: result.clone(),
                        usage: usage.clone(),
                    })
                } else {
                    Some(PersistentClawRow::ToolCall {
                        pane_id,
                        agent_name: Some(agent_name.clone()),
                        character_id: Some(character_id.clone()),
                        tool_name: tool_name.clone(),
                        result: result.clone(),
                        usage: usage.clone(),
                    })
                }
            }
            ClawEngineEvent::SystemMessage { text } => Some(PersistentClawRow::SystemMessage {
                pane_id,
                content: text.clone(),
            }),
            _ => None,
        }
    }
}
