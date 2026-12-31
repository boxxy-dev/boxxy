use anyhow::Result;
use boxxy_core_toolbox::ApprovalHandler;
use boxxy_db::Db;
use boxxy_db::store::Store;
use rig::tool::{Tool, ToolContext};
use serde::{Deserialize, Serialize};
use std::sync::Arc;
use tokio::sync::Mutex;

#[derive(Deserialize, Serialize)]
pub struct MemoryStoreArgs {
    pub key: String,
    pub content: String,
    pub category: Option<String>,
    pub project_path: Option<String>,
}

#[derive(Debug, thiserror::Error)]
pub enum MemoryToolError {
    #[error("Database not available")]
    DbUnavailable,
    #[error("Database error: {0}")]
    DbError(#[from] anyhow::Error),
}

pub struct MemoryStoreTool {
    pub db: Arc<Mutex<Option<Db>>>,
    pub current_dir: String,
    pub approval: Arc<crate::engine::tools::ClawApprovalHandler>,
}

impl Tool for MemoryStoreTool {
    const NAME: &'static str = "memory_store";

    type Args = MemoryStoreArgs;
    type Output = String;
    type Error = MemoryToolError;

    fn description(&self) -> String {
        "Store or update a durable fact, user preference, or command in long-term memory under a snake_case key (e.g., 'system_update_command', 'preferred_shell'). Call this immediately when the user asks you to remember, save, or note information. Defaults to 'global' scope unless `project_path` is specified for a project-specific fact."
            .to_string()
    }

    fn parameters(&self) -> serde_json::Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "key": {
                    "type": "string",
                    "description": "Unique snake_case key for this memory (e.g. 'system_update_command', 'preferred_shell', 'project_stack')"
                },
                "content": {
                    "type": "string",
                    "description": "The information to remember (include context/keywords, e.g. 'Always use cachy-update instead of pacman -Syu to update the system')"
                },
                "category": {
                    "type": "string",
                    "description": "Optional category: 'preference', 'system', 'project', etc. Defaults to 'preference'."
                },
                "project_path": {
                    "type": "string",
                    "description": "Optional: ONLY set this to a directory path if the memory is strictly specific to one codebase/project. Leave omitted or 'global' for system-wide preferences, OS tools, and user habits."
                }
            },
            "required": ["key", "content"]
        })
    }

    async fn call(
        &self,
        _context: &mut ToolContext,
        args: Self::Args,
    ) -> Result<Self::Output, Self::Error> {
        self.approval
            .report_tool_started(Self::NAME.to_string())
            .await;
        boxxy_telemetry::track_tool_use(Self::NAME).await;
        let live_cwd = self
            .approval
            .current_dir()
            .await
            .unwrap_or_else(|| self.current_dir.clone());
        let db_opt = self.db.lock().await.clone();
        if let Some(db) = db_opt {
            let store = Store::new(db.pool());
            // Default to 'global' unless the LLM explicitly passed a non-empty project_path
            // or explicitly set category == "project".
            let project_path = match args.project_path.as_deref().map(str::trim) {
                Some("" | "global") | None => {
                    if args.category.as_deref() == Some("project") && !live_cwd.is_empty() {
                        Some(live_cwd.as_str())
                    } else {
                        Some("global")
                    }
                }
                Some(path) => Some(path),
            };

            // Explicit memory stores via tool are automatically considered verified and NOT pinned by default
            match store
                .add_memory(
                    &args.key,
                    project_path,
                    &args.content,
                    args.category.as_deref(),
                    true,
                    false,
                )
                .await
            {
                Ok(()) => {
                    let _ = crate::memories::db::sync_memories_to_markdown(self.db.clone()).await;
                    let result = format!("Successfully stored memory: {}", args.key);
                    self.approval
                        .report_tool_result(Self::NAME.to_string(), result.clone())
                        .await;
                    Ok(result)
                }
                Err(e) => {
                    let result = format!("Error storing memory: {e}");
                    self.approval
                        .report_tool_result(Self::NAME.to_string(), result.clone())
                        .await;
                    Ok(result)
                }
            }
        } else {
            Err(MemoryToolError::DbUnavailable)
        }
    }
}

#[derive(Deserialize, Serialize)]
pub struct MemoryDeleteArgs {
    pub key: String,
    pub project_path: Option<String>,
}

pub struct MemoryDeleteTool {
    pub db: Arc<Mutex<Option<Db>>>,
    pub current_dir: String,
    pub approval: Arc<crate::engine::tools::ClawApprovalHandler>,
}

impl Tool for MemoryDeleteTool {
    const NAME: &'static str = "memory_delete";

    type Args = MemoryDeleteArgs;
    type Output = String;
    type Error = MemoryToolError;

    fn description(&self) -> String {
        "Delete a specific memory from the long-term database. \
        Use this to prune transient, incorrect, or outdated data (e.g. old git branches, temporary paths). \
        If project_path is not provided, it defaults to the current directory."
            .to_string()
    }

    fn parameters(&self) -> serde_json::Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "key": {
                    "type": "string",
                    "description": "The unique key of the memory to delete."
                },
                "project_path": {
                    "type": "string",
                    "description": "Optional: the project path scope of the memory. Use 'global' for global memories."
                }
            },
            "required": ["key"]
        })
    }

    async fn call(
        &self,
        _context: &mut ToolContext,
        args: Self::Args,
    ) -> Result<Self::Output, Self::Error> {
        self.approval
            .report_tool_started(Self::NAME.to_string())
            .await;
        boxxy_telemetry::track_tool_use(Self::NAME).await;
        let live_cwd = self
            .approval
            .current_dir()
            .await
            .unwrap_or_else(|| self.current_dir.clone());
        let db_opt = self.db.lock().await.clone();
        if let Some(db) = db_opt {
            let store = Store::new(db.pool());
            let project_path = args
                .project_path
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());

            // Delete from the requested scope (or both current_dir and global if unspecified)
            let res = if let Some(scope) = project_path {
                store.delete_memory(&args.key, Some(scope)).await
            } else {
                let _ = store.delete_memory(&args.key, Some(&live_cwd)).await;
                store.delete_memory(&args.key, Some("global")).await
            };

            match res {
                Ok(()) => {
                    let _ = crate::memories::db::sync_memories_to_markdown(self.db.clone()).await;
                    let result = format!("Successfully deleted memory: {}", args.key);
                    self.approval
                        .report_tool_result(Self::NAME.to_string(), result.clone())
                        .await;
                    Ok(result)
                }
                Err(e) => {
                    let result = format!("Error deleting memory: {e}");
                    self.approval
                        .report_tool_result(Self::NAME.to_string(), result.clone())
                        .await;
                    Ok(result)
                }
            }
        } else {
            Err(MemoryToolError::DbUnavailable)
        }
    }
}

#[derive(Deserialize, Serialize)]
pub struct ConversationSearchArgs {
    pub query: String,
}

/// Lets a character look up what was said in the user's past conversations.
pub struct ConversationSearchTool {
    pub db: Arc<Mutex<Option<Db>>>,
    pub approval: Arc<crate::engine::tools::ClawApprovalHandler>,
}

/// More would rarely help and costs context.
const MAX_CONVERSATIONS_FOUND: i64 = 10;

impl Tool for ConversationSearchTool {
    const NAME: &'static str = "search_conversations";

    type Args = ConversationSearchArgs;
    type Output = String;
    type Error = MemoryToolError;

    fn description(&self) -> String {
        "Search the user's past conversations with you and the other characters. Call this when the user refers to something discussed earlier that is not in this conversation or in your memories, such as 'the fix we found last week'. Returns the title, date, folder and an excerpt of each conversation in which one message has all the words."
            .to_string()
    }

    fn parameters(&self) -> serde_json::Value {
        serde_json::json!({
            "type": "object",
            "properties": {
                "query": {
                    "type": "string",
                    "description": "One to three distinctive words that were said, e.g. 'borrow checker'"
                }
            },
            "required": ["query"]
        })
    }

    async fn call(
        &self,
        _context: &mut ToolContext,
        args: Self::Args,
    ) -> Result<Self::Output, Self::Error> {
        self.approval
            .report_tool_started(Self::NAME.to_string())
            .await;
        boxxy_telemetry::track_tool_use(Self::NAME).await;
        let Some(db) = self.db.lock().await.clone() else {
            return Err(MemoryToolError::DbUnavailable);
        };
        let found = Store::new(db.pool())
            .search_conversations(&args.query, MAX_CONVERSATIONS_FOUND)
            .await?;
        let result = if found.is_empty() {
            format!("No past conversation has a message with: {}", args.query)
        } else {
            let lines = found.iter().map(|hit| {
                let title = hit.title.as_deref().map_or("", str::trim);
                format!(
                    "- \"{}\" with {}, {} UTC, in {}: {}",
                    if title.is_empty() { "Untitled" } else { title },
                    hit.character_display_name,
                    hit.updated_at.as_deref().unwrap_or("unknown date"),
                    hit.last_cwd
                        .as_deref()
                        .filter(|dir| !dir.is_empty())
                        .unwrap_or("an unknown folder"),
                    hit.excerpt,
                )
            });
            lines.collect::<Vec<_>>().join("\n")
        };
        self.approval
            .report_tool_result(Self::NAME.to_string(), result.clone())
            .await;
        Ok(result)
    }
}
