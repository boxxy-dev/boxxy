use crate::utils::load_prompt_fallback;
use boxxy_db::Db;
use boxxy_db::store::Store;
use boxxy_models::ModelProvider;
use log::{debug, info};
use rig::message::Message;
use std::fmt::Write as _;
use std::sync::Arc;
use tokio::sync::Mutex;

#[derive(Clone)]
pub struct DemotionExtractor {
    pub db: Arc<Mutex<Option<Db>>>,
    pub claw_model: Option<ModelProvider>,
    pub creds: boxxy_ai_core::AiCredentials,
    pub project_path: String,
}

impl DemotionExtractor {
    pub fn on_demote(&self, session_id: &str, messages: Vec<Message>) {
        if messages.is_empty() {
            return;
        }

        let db_clone = self.db.clone();
        let session_id_owned = session_id.to_string();
        let claw_model_clone = self.claw_model.clone();
        let creds_clone = self.creds.clone();
        let project_path_clone = self.project_path.clone();

        tokio::spawn(async move {
            let _ = flush_history(
                db_clone,
                &session_id_owned,
                messages,
                &claw_model_clone,
                &creds_clone,
                &project_path_clone,
            )
            .await;
        });
    }
}

/// Strips dynamic context blocks (`## YOUR IDENTITY`, `## CURRENT TURN CONTEXT`, etc.)
/// outside code fences from a user message text so background memory flush calls don't waste tokens on snapshots.
pub(crate) fn clean_user_text_for_flush(raw: &str) -> &str {
    let trimmed_start = raw.trim_start();
    if trimmed_start.starts_with("[ROUNDTABLE TURN")
        || trimmed_start.starts_with("[COLLABORATIVE HANDOFF")
    {
        return "";
    }
    let end =
        crate::engine::turn::history::find_flush_cutoff_outside_fences(raw).unwrap_or(raw.len());
    crate::engine::turn::extract_user_authored_prompt(&raw[..end])
}

pub async fn flush_history(
    db: Arc<Mutex<Option<Db>>>,
    session_id: &str,
    evicted_messages: Vec<Message>,
    claw_model: &Option<ModelProvider>,
    creds: &boxxy_ai_core::AiCredentials,
    project_path: &str,
) -> anyhow::Result<()> {
    if evicted_messages.is_empty() {
        return Ok(());
    }

    info!("Processing evicted messages. Triggering Memory Extraction...");

    let mut text_to_summarize = String::new();
    for msg in evicted_messages {
        match msg {
            Message::System { content } => {
                let _ = writeln!(text_to_summarize, "SYSTEM: {content}");
            }
            Message::User { content } => {
                for part in &content {
                    match part {
                        rig::message::UserContent::Text(raw_text) => {
                            let cleaned = clean_user_text_for_flush(&raw_text.text).trim();
                            if !cleaned.is_empty()
                                && !cleaned.starts_with("[WHILE_YOU_SLEPT]")
                                && !cleaned.starts_with("[Roundtable handoff]")
                                && !cleaned.starts_with(
                                    crate::engine::turn::history::SESSION_CHECKPOINT_PREFIX,
                                )
                            {
                                let _ = writeln!(text_to_summarize, "USER: {cleaned}");
                            }
                        }
                        rig::message::UserContent::ToolResult(tr) => {
                            if let Some(steered) =
                                crate::engine::turn::history::extract_interruption_from_tool_result(
                                    tr,
                                )
                            {
                                let _ = writeln!(text_to_summarize, "USER: {steered}");
                            }
                        }
                        _ => {}
                    }
                }
            }
            Message::Assistant(turn) => {
                let mut wrote_prose = false;
                for raw_text in turn
                    .content
                    .iter()
                    .filter_map(rig::message::AssistantContent::as_text)
                {
                    let trimmed = crate::engine::turn::history::strip_speaker_tag(raw_text).trim();
                    if !trimmed.is_empty()
                        && trimmed != "[SILENT_ACK]"
                        && trimmed != "[Previous task was interrupted by the user]"
                        && trimmed != "[Completed tool step]"
                        && trimmed != "[Listening to the roundtable conversation]"
                        && trimmed != crate::engine::turn::history::SESSION_CHECKPOINT_ACK
                        && trimmed != crate::engine::turn::history::WHILE_YOU_SLEPT_ACK
                    {
                        wrote_prose = true;
                        if trimmed.starts_with("↩️ **Reverted file changes") {
                            let _ = writeln!(
                                text_to_summarize,
                                "ASSISTANT: [Reverted file changes from the previous turn]"
                            );
                        } else {
                            let _ = writeln!(text_to_summarize, "ASSISTANT: {trimmed}");
                        }
                    }
                }
                if !wrote_prose {
                    let mut tool_hints: Vec<String> = Vec::new();
                    for tc in turn
                        .content
                        .iter()
                        .filter_map(rig::message::AssistantContent::as_tool_call)
                    {
                        let name = &tc.function.name;
                        let hint = tc
                            .function
                            .arguments
                            .get("path")
                            .or_else(|| tc.function.arguments.get("resource"))
                            .or_else(|| tc.function.arguments.get("command"))
                            .or_else(|| tc.function.arguments.get("pattern"))
                            .and_then(serde_json::Value::as_str)
                            .map_or_else(
                                || name.to_string(),
                                |s| {
                                    let end = s.floor_char_boundary(48);
                                    if end < s.len() {
                                        format!("{name}({}...)", &s[..end])
                                    } else {
                                        format!("{name}({s})")
                                    }
                                },
                            );
                        if tool_hints.len() < 8 && !tool_hints.contains(&hint) {
                            tool_hints.push(hint);
                        }
                    }
                    if !tool_hints.is_empty() {
                        let _ = writeln!(
                            text_to_summarize,
                            "ASSISTANT_TOOLS: {}",
                            tool_hints.join(", ")
                        );
                    }
                }
            }
        }
    }

    if text_to_summarize.trim().is_empty() {
        return Ok(());
    }

    let flush_prompt_template = load_prompt_fallback(
        "/dev/boxxy/BoxxyTerminal/prompts/memory_flush.md",
        "memory_flush.md",
    );

    let flush_prompt =
        flush_prompt_template.replace("{{text_to_summarize}}", text_to_summarize.trim_end());

    let agent = boxxy_ai_core::create_agent(
        claw_model,
        creds,
        "You are a concise memory extraction system. Output only valid JSON.",
    );

    match agent.prompt(&flush_prompt).await {
        Ok(res) => {
            super::report_dreams_model_success();
            if persist_flushed_json(&db, session_id, project_path, &res.0)
                .await
                .unwrap_or(false)
            {
                let _ = crate::memories::db::sync_memories_to_markdown(db.clone()).await;
            }
        }
        Err(e) => {
            super::report_dreams_model_failure(
                "memory flush",
                &boxxy_ai_core::describe_prompt_error(&e),
            );
        }
    }

    info!("Memory Flush complete.");
    Ok(())
}

#[derive(Debug, Default, serde::Deserialize)]
struct FlushedMemoryPayload {
    #[serde(default)]
    facts: Vec<FlushedFact>,
    #[serde(default)]
    summary: Option<String>,
}

#[derive(Debug, Default, serde::Deserialize)]
struct FlushedFact {
    #[serde(default)]
    key: String,
    #[serde(default)]
    content: String,
}

pub(crate) async fn persist_flushed_json(
    db: &Arc<Mutex<Option<Db>>>,
    session_id: &str,
    project_path: &str,
    raw_response: &str,
) -> anyhow::Result<bool> {
    if let Ok(payload) = crate::utils::parse_llm_json::<FlushedMemoryPayload>(raw_response) {
        let db_opt = db.lock().await.clone();
        if let Some(db_val) = db_opt {
            let store = Store::new(db_val.pool());

            // 1. Save Facts
            for fact in &payload.facts {
                let key = fact.key.trim();
                let content = fact.content.trim();
                if !key.is_empty() && !content.is_empty() {
                    // Implicitly extracted facts are candidates and require reinforcement
                    let _ = crate::engine::context::upsert_candidate_deduped(
                        &store,
                        key,
                        Some(project_path),
                        content,
                        0.5,
                    )
                    .await;
                    debug!("Flushed Fact for project {project_path}: {key} -> {content}");
                }
            }

            // 2. Save Summary as an interaction (with 0-token local Jaccard deduplication)
            if let Some(summary) = payload.summary.as_deref() {
                let summary = summary.trim();
                if !summary.is_empty() && summary != "NO_TECHNICAL_CHANGE" {
                    let mut is_dup = false;
                    if let Ok(recent) = store.get_recent_interactions_by_path(project_path, 5).await
                    {
                        for r in &recent {
                            let sim =
                                crate::engine::context::jaccard_similarity(summary, &r.content);
                            if sim >= 0.70 {
                                debug!(
                                    "Local Jaccard duplicate found (ID: {}, sim: {sim:.2}). Touching timestamp.",
                                    r.id
                                );
                                let _ = store.touch_interaction(r.id).await;
                                is_dup = true;
                                break;
                            }
                        }
                    }

                    if !is_dup {
                        let effective_sid = if session_id.trim().is_empty() {
                            "global"
                        } else {
                            session_id
                        };
                        // Ensure the parent session row exists so the FOREIGN KEY(session_id)
                        // constraint on `interactions` never fails if flush runs before Turn 1 upsert.
                        let _ = store
                            .ensure_session_exists(effective_sid, "", "", project_path)
                            .await;
                        if let Err(e) = store
                            .add_interaction(
                                effective_sid,
                                Some(project_path),
                                summary,
                                Some("flush_summary"),
                                None,
                            )
                            .await
                        {
                            log::warn!(
                                "Failed to store flushed interaction for session {effective_sid}: {e}"
                            );
                        } else {
                            debug!("Flushed Summary for project {project_path}: {summary}");
                        }
                    }
                }
            }

            return Ok(true);
        }
    }

    Ok(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_clean_user_text_for_flush_strips_dynamic_blocks() {
        let prompt = "what files are in this directory?\n\n## YOUR IDENTITY\nAgent Name: **levi**\n\nTerminal Snapshot:\n```\nls\n```";
        assert_eq!(
            clean_user_text_for_flush(prompt),
            "what files are in this directory?"
        );

        let plain = "just a normal user prompt";
        assert_eq!(clean_user_text_for_flush(plain), plain);

        let debate = "[ROUNDTABLE DEBATE STARTED]\nTopic: Rust vs C++\nKick off the discussion in your character's voice!";
        assert_eq!(clean_user_text_for_flush(debate), "Rust vs C++");

        let drama = "[VISUAL NOVEL DRAMA MODE STARTED]\nTopic: Spaces vs tabs\nReply in ONLY 1 to 2 short, expressive spoken sentences!";
        assert_eq!(clean_user_text_for_flush(drama), "Spaces vs tabs");
    }

    #[tokio::test]
    async fn persist_flushed_json_creates_session_and_stores_interaction() {
        let db = Db::new_in_memory().await.unwrap();
        let db_arc = Arc::new(Mutex::new(Some(db.clone())));

        let payload = r#"Extracted from [Session: uncreated-session-id]:
        ```json
        {
            "facts": [
                { "key": "pkg_mgr", "content": "Uses bun instead of npm" }
            ],
            "summary": "Configured bun workspace and migrated scripts."
        }
        ```
        Trailing note {ignored}"#;

        persist_flushed_json(&db_arc, "uncreated-session-id", "/tmp/proj", payload)
            .await
            .unwrap();

        let store = Store::new(db.pool());
        let undreamed = store.get_undreamed_interactions().await.unwrap();
        assert_eq!(undreamed.len(), 1);
        assert_eq!(undreamed[0].session_id, "uncreated-session-id");
        assert_eq!(
            undreamed[0].content,
            "Configured bun workspace and migrated scripts."
        );

        let candidate = store
            .get_memory_by_key("pkg_mgr", Some("/tmp/proj"))
            .await
            .unwrap()
            .expect("candidate fact should exist");
        assert_eq!(candidate.content, "Uses bun instead of npm");
        assert_eq!(candidate.verified, Some(false));
    }
}
