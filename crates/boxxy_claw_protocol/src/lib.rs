//! Shared, GTK-free DTO and wire-protocol layer across the Boxxy UI ↔ `boxxy-agent` D-Bus boundary.

pub mod character_loader;
pub mod characters;
pub mod commands;
pub mod companion;
pub mod diff;
pub mod environment;
pub mod messages;
pub mod notification;
pub mod project;
pub mod rows;
pub mod skill_loader;
pub mod slash;
pub mod status;
mod str_utils;
pub mod tasks;
pub mod trace;
pub mod usage;

pub use commands::{CommandInfo, CommandMark, CommandState};
pub use companion::{
    CompanionArtifactChip, CompanionChatItem, CompanionSessionSnapshot,
    DEFAULT_MAX_COMPANION_ITEMS, MAX_COMPANION_TEXT_CHARS, build_companion_chat_items,
    is_internal_system_banner, strip_markdown_images_for_companion,
};
pub use diff::{
    DiffCell, DiffHunk, DiffKind, DiffLineKind, DiffPairRow, DiffSpan, DiffStats, FileDiff,
    MAX_DIFF_LINE_CHARS, MAX_DIFF_RENDER_ROWS,
};
pub use environment::{ClawEnvironment, ProcessSample, extract_last_command_from_snapshot};
pub use messages::{ClawEngineEvent, ClawMessage, ImageAttachmentMeta, QueuedPromptSummary};
pub use notification::{
    DaemonNotification, DaemonNotificationAction, DaemonNotificationLevel, DaemonNotificationTarget,
};
pub use project::{CommandRule, ProjectRuleFile, ProjectRules};
pub use rows::PersistentClawRow;
pub use slash::{SlashCommand, SlashSubmitEffect, classify_submit_effect};
pub use status::{
    AgentStatus, ClawEvent, ContextQuality, SpawnLocation, TransitionRequest, TriggerSource,
};
pub use tasks::{
    IntervalPhase, IntervalSchedule, PendingTaskInfo, ScheduledTask, TaskStatus, TaskType,
};
pub use trace::{
    ActivitySummary, TraceCategory, TurnTraceItem, busy_tool_label, coalesce_restored_history,
    extract_reasoning_summary, live_reasoning_title, tool_result_to_trace_item,
};
pub use usage::{
    PromptCache, SessionUsage, UsageWrapper, format_currency_amount, format_number_with_commas,
    format_usd,
};
