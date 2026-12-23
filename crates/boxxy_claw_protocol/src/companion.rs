//! Bounded, lightweight session view DTOs for external desktop companions (GNOME Shell Spotlight & Quick Chat).
//!
//! Summarizes `PersistentClawRow` transcripts into compact `CompanionChatItem` bubbles and
//! structured `CompanionArtifactChip`s so compositor overlays never load multi-megabyte diffs,
//! tool payloads, or unbounded scrollback into memory.

use crate::{
    ActivitySummary, PersistentClawRow, coalesce_restored_history, str_utils::truncate_chars_cow,
};
use serde::{Deserialize, Serialize};
use std::path::Path;

/// Default maximum number of recent conversation items returned to external desktop companions.
pub const DEFAULT_MAX_COMPANION_ITEMS: usize = 12;

/// Maximum Unicode scalar values retained per companion message body.
pub const MAX_COMPANION_TEXT_CHARS: usize = 4_000;

/// Compact summary badge representing a terminal-rendered artifact (`FileDiff`, `Command`, image, or tool trace).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CompanionArtifactChip {
    /// `"diff"`, `"command"`, `"image"`, or `"trace"`.
    pub kind: String,
    pub label: String,
}

/// A single bounded conversation row rendered inside an external companion overlay.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "role", rename_all = "snake_case")]
pub enum CompanionChatItem {
    User {
        content: String,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        attachments: Vec<String>,
    },
    Assistant {
        #[serde(default, skip_serializing_if = "String::is_empty")]
        agent_name: String,
        #[serde(default, skip_serializing_if = "String::is_empty")]
        character_id: String,
        content: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        suggested_command: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        artifacts: Vec<CompanionArtifactChip>,
    },
}

/// Authoritative snapshot returned by `OpenCompanionSession` on D-Bus.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CompanionSessionSnapshot {
    pub holder_id: String,
    pub session_id: String,
    pub character_id: String,
    /// `"companion"` when owned/parked by the companion, or `"pane"` when synced to a live terminal pane.
    pub surface_owner: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pane_id: Option<String>,
    pub is_thinking: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_status: Option<String>,
    pub total_items: usize,
    pub items: Vec<CompanionChatItem>,
}

/// Strips inline Markdown image embeds (`![caption](path)`) that cannot render inside `St.Label`,
/// returning cleaned prose alongside the number of stripped image embeds.
#[must_use]
pub fn strip_markdown_images_for_companion(raw: &str) -> (String, usize) {
    if !raw.contains("![") {
        return (raw.trim().to_string(), 0);
    }

    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    let mut count = 0usize;

    while let Some(start) = rest.find("![") {
        out.push_str(&rest[..start]);
        let after_bang = &rest[start + 2..];
        if let Some(close_bracket) = after_bang.find("](") {
            let after_open_paren = &after_bang[close_bracket + 2..];
            if let Some(close_paren) = after_open_paren.find(')') {
                count += 1;
                rest = &after_open_paren[close_paren + 1..];
                continue;
            }
        }
        out.push_str("![");
        rest = after_bang;
    }
    out.push_str(rest);

    (out.trim().to_string(), count)
}

fn short_filename(path: &str) -> String {
    Path::new(path.trim())
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .map_or_else(|| path.trim().to_string(), str::to_string)
}

fn short_command_label(cmd: &str) -> String {
    let first_line = cmd
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("");
    truncate_chars_cow(first_line, 44).into_owned()
}

/// Returns `true` when a `SystemMessage` is an internal engine/mode status banner that should
/// not be displayed as an assistant chat bubble inside desktop companion overlays.
#[must_use]
pub fn is_internal_system_banner(text: &str) -> bool {
    let t = text.trim();
    t.is_empty()
        || t.starts_with("Claw:")
        || t.starts_with("🎭")
        || t.starts_with("🕵️")
        || t.starts_with("Character Switch:")
}

/// Converts raw `PersistentClawRow` records into a bounded `(items, total_items)` companion view.
#[must_use]
pub fn build_companion_chat_items(
    raw_rows: Vec<PersistentClawRow>,
    max_items: usize,
) -> (Vec<CompanionChatItem>, usize) {
    if raw_rows.is_empty() || max_items == 0 {
        return (Vec::new(), 0);
    }

    let coalesced = coalesce_restored_history(raw_rows);
    let mut all_items: Vec<CompanionChatItem> = Vec::with_capacity(coalesced.len());
    let mut pending_artifacts: Vec<CompanionArtifactChip> = Vec::new();

    let flush_orphan_artifacts =
        |items: &mut Vec<CompanionChatItem>, pending: &mut Vec<CompanionArtifactChip>| {
            if pending.is_empty() {
                return;
            }
            items.push(CompanionChatItem::Assistant {
                agent_name: String::new(),
                character_id: String::new(),
                content: String::new(),
                suggested_command: None,
                artifacts: std::mem::take(pending),
            });
        };

    for row in coalesced {
        match row {
            PersistentClawRow::User {
                content,
                images,
                text_attachments,
                ..
            } => {
                flush_orphan_artifacts(&mut all_items, &mut pending_artifacts);
                let mut attachments = Vec::new();
                if !images.is_empty() {
                    attachments.push(if images.len() == 1 {
                        "1 image".to_string()
                    } else {
                        format!("{} images", images.len())
                    });
                }
                for label in text_attachments {
                    let trimmed = label.trim();
                    if !trimmed.is_empty() {
                        attachments.push(truncate_chars_cow(trimmed, 36).into_owned());
                    }
                }
                let clean =
                    truncate_chars_cow(content.trim(), MAX_COMPANION_TEXT_CHARS).into_owned();
                if !clean.is_empty() || !attachments.is_empty() {
                    all_items.push(CompanionChatItem::User {
                        content: clean,
                        attachments,
                    });
                }
            }
            PersistentClawRow::FileDiff { diff, .. } => {
                let name = short_filename(&diff.path);
                pending_artifacts.push(CompanionArtifactChip {
                    kind: "diff".to_string(),
                    label: format!("Edited {name}"),
                });
            }
            PersistentClawRow::Command { command, exit_code } => {
                let short = short_command_label(&command);
                if !short.is_empty() {
                    let label = if exit_code == 0 {
                        short
                    } else {
                        format!("{short} (exit {exit_code})")
                    };
                    pending_artifacts.push(CompanionArtifactChip {
                        kind: "command".to_string(),
                        label,
                    });
                }
            }
            PersistentClawRow::Diagnosis {
                agent_name,
                character_id,
                content,
                trace,
                ..
            } => {
                let mut artifacts = std::mem::take(&mut pending_artifacts);
                let summary = ActivitySummary::summarize(&trace);
                if summary.has_steps() {
                    artifacts.push(CompanionArtifactChip {
                        kind: "trace".to_string(),
                        label: summary.format_label(),
                    });
                }
                let (stripped, img_count) = strip_markdown_images_for_companion(&content);
                if img_count > 0 {
                    artifacts.push(CompanionArtifactChip {
                        kind: "image".to_string(),
                        label: if img_count == 1 {
                            "Generated image".to_string()
                        } else {
                            format!("{img_count} generated images")
                        },
                    });
                }
                let clean = truncate_chars_cow(&stripped, MAX_COMPANION_TEXT_CHARS).into_owned();
                if !clean.is_empty() || !artifacts.is_empty() {
                    all_items.push(CompanionChatItem::Assistant {
                        agent_name: agent_name.unwrap_or_default(),
                        character_id: character_id.unwrap_or_default(),
                        content: clean,
                        suggested_command: None,
                        artifacts,
                    });
                }
            }
            PersistentClawRow::Suggested {
                agent_name,
                character_id,
                diagnosis,
                command,
                trace,
                ..
            } => {
                let mut artifacts = std::mem::take(&mut pending_artifacts);
                let summary = ActivitySummary::summarize(&trace);
                if summary.has_steps() {
                    artifacts.push(CompanionArtifactChip {
                        kind: "trace".to_string(),
                        label: summary.format_label(),
                    });
                }
                let (stripped, img_count) = strip_markdown_images_for_companion(&diagnosis);
                if img_count > 0 {
                    artifacts.push(CompanionArtifactChip {
                        kind: "image".to_string(),
                        label: "Generated image".to_string(),
                    });
                }
                let clean = truncate_chars_cow(&stripped, MAX_COMPANION_TEXT_CHARS).into_owned();
                let cmd = command.trim();
                all_items.push(CompanionChatItem::Assistant {
                    agent_name: agent_name.unwrap_or_default(),
                    character_id: character_id.unwrap_or_default(),
                    content: clean,
                    suggested_command: (!cmd.is_empty())
                        .then(|| truncate_chars_cow(cmd, 500).into_owned()),
                    artifacts,
                });
            }
            PersistentClawRow::SystemMessage { content, .. } => {
                if !is_internal_system_banner(&content) {
                    let clean =
                        truncate_chars_cow(content.trim(), MAX_COMPANION_TEXT_CHARS).into_owned();
                    all_items.push(CompanionChatItem::Assistant {
                        agent_name: String::new(),
                        character_id: String::new(),
                        content: clean,
                        suggested_command: None,
                        artifacts: Vec::new(),
                    });
                }
            }
            PersistentClawRow::ToolCall { .. } | PersistentClawRow::ProcessList { .. } => {}
        }
    }

    flush_orphan_artifacts(&mut all_items, &mut pending_artifacts);

    let total = all_items.len();
    let bounded = if total > max_items {
        all_items.split_off(total - max_items)
    } else {
        all_items
    };

    (bounded, total)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::FileDiff;

    #[test]
    fn companion_items_filter_model_banners_and_summarize_artifacts() {
        let rows = vec![
            PersistentClawRow::SystemMessage {
                pane_id: "p1".to_string(),
                content: "Claw: OpenRouter/model-x ● Dreams: OpenRouter/model-x ● Search: Off"
                    .to_string(),
            },
            PersistentClawRow::User {
                pane_id: "p1".to_string(),
                content: "update parser".to_string(),
                images: vec!["thumb.png".to_string()],
                text_attachments: Vec::new(),
            },
            PersistentClawRow::FileDiff {
                pane_id: "p1".to_string(),
                agent_name: Some("Alpha".to_string()),
                character_id: Some("char-1".to_string()),
                diff: FileDiff::compute(
                    "src/parser.rs",
                    Some("fn old() {}\n"),
                    "fn updated() {}\n",
                ),
                auto_approved: true,
                usage: None,
            },
            PersistentClawRow::Diagnosis {
                pane_id: "p1".to_string(),
                agent_name: Some("Alpha".to_string()),
                character_id: Some("char-1".to_string()),
                content: "Updated the parser.\n\n![chart](/tmp/synthetic_chart.png)".to_string(),
                trace: Vec::new(),
                usage: None,
            },
        ];

        let (items, total) = build_companion_chat_items(rows, 12);
        assert_eq!(total, 2);
        assert_eq!(items.len(), 2);

        assert_eq!(
            items[0],
            CompanionChatItem::User {
                content: "update parser".to_string(),
                attachments: vec!["1 image".to_string()],
            }
        );

        match &items[1] {
            CompanionChatItem::Assistant {
                content, artifacts, ..
            } => {
                assert_eq!(content, "Updated the parser.");
                assert!(
                    artifacts
                        .iter()
                        .any(|a| a.kind == "trace" && a.label == "1 edit")
                );
                assert!(artifacts.iter().any(|a| a.kind == "image"));
            }
            CompanionChatItem::User { .. } => panic!("expected assistant item"),
        }
    }

    #[test]
    fn companion_items_cap_to_tail_and_report_total() {
        let mut rows = Vec::new();
        for idx in 0..5 {
            rows.push(PersistentClawRow::User {
                pane_id: "p1".to_string(),
                content: format!("question {idx}"),
                images: Vec::new(),
                text_attachments: Vec::new(),
            });
            rows.push(PersistentClawRow::Diagnosis {
                pane_id: "p1".to_string(),
                agent_name: Some("Alpha".to_string()),
                character_id: Some("char-1".to_string()),
                content: format!("answer {idx}"),
                trace: Vec::new(),
                usage: None,
            });
        }

        let (items, total) = build_companion_chat_items(rows, 4);
        assert_eq!(total, 10);
        assert_eq!(items.len(), 4);
        assert_eq!(
            items[0],
            CompanionChatItem::User {
                content: "question 3".to_string(),
                attachments: Vec::new(),
            }
        );
    }
}
