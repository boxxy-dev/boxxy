//! Copying an exchange: the prompt and everything answered to it.

use boxxy_claw_protocol::{FileDiff, PersistentClawRow, TurnTraceItem};
use boxxy_viewer::BlockId;

use super::{ConversationTimelineState, RowId, ViewerPart};
use crate::character_style::resolve_speaker;

/// How long a copy button shows its tick.
const TICK_SECS: f64 = 1.5;

/// A copy button of a row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CopyTarget {
    Exchange,
    Block(ViewerPart, BlockId),
}

/// Buttons that show a tick, and until when. No time means it was just pressed.
#[derive(Clone, Debug, Default)]
pub(crate) struct CopyTicks(Vec<(RowId, CopyTarget, Option<f64>)>);

impl CopyTicks {
    pub(crate) fn start(&mut self, row: RowId, target: CopyTarget) {
        self.0.retain(|(r, t, _)| *r != row || *t != target);
        self.0.push((row, target, None));
    }

    pub(crate) fn shows(&self, row: RowId) -> bool {
        self.of_row(row).any(|t| *t == CopyTarget::Exchange)
    }

    /// The block of a viewer that was copied last.
    pub(crate) fn block(&self, row: RowId, part: ViewerPart) -> Option<BlockId> {
        self.of_row(row)
            .filter_map(|t| match t {
                CopyTarget::Block(p, id) if *p == part => Some(id.clone()),
                _ => None,
            })
            .last()
    }

    fn of_row(&self, row: RowId) -> impl Iterator<Item = &CopyTarget> {
        self.0.iter().filter(move |t| t.0 == row).map(|t| &t.1)
    }

    /// Returns the rows with a tick that has been up long enough.
    pub(crate) fn tick(&mut self, now: f64) -> Vec<RowId> {
        let mut expired = Vec::new();
        self.0.retain_mut(|(row, _, until)| {
            let keep = now < *until.get_or_insert(now + TICK_SECS);
            if !keep {
                expired.push(*row);
            }
            keep
        });
        expired
    }

    pub(crate) fn next_due(&self) -> Option<f64> {
        self.0
            .iter()
            .map(|(_, _, until)| until.unwrap_or(0.0))
            .min_by(f64::total_cmp)
    }
}

fn is_user(row: &PersistentClawRow) -> bool {
    matches!(row, PersistentClawRow::User { .. })
}

fn is_system(row: &PersistentClawRow) -> bool {
    matches!(row, PersistentClawRow::SystemMessage { .. })
}

fn is_answer(row: &PersistentClawRow) -> bool {
    matches!(
        row,
        PersistentClawRow::Diagnosis { .. } | PersistentClawRow::Suggested { .. }
    )
}

/// Formats the full exchange (user prompt + agent response) around `row`, so copying either the
/// prompt or the response copies both.
#[must_use]
pub fn format_exchange_for_copy(timeline: &ConversationTimelineState, row: RowId) -> String {
    let rows = timeline.settled();
    let Some(pos) = rows.iter().position(|r| r.id == row) else {
        return String::new();
    };
    let start = if is_user(&rows[pos].data) {
        pos
    } else {
        // A system message right after an answer starts an exchange without a prompt, such as
        // `/debate`.
        (0..pos)
            .rev()
            .find(|&i| {
                is_user(&rows[i].data)
                    || (is_system(&rows[i].data) && i > 0 && is_answer(&rows[i - 1].data))
            })
            .unwrap_or(pos)
    };

    let mut sections = Vec::new();
    let mut answered = false;
    for (i, row) in rows.iter().enumerate().skip(start) {
        if i > start && (is_user(&row.data) || (is_system(&row.data) && answered)) {
            break;
        }
        if let Some((speaker, body)) = speaker_and_body(&row.data, &timeline.user.name) {
            answered |= is_answer(&row.data);
            sections.push(format!("{speaker}:\n{}", body.trim()));
        }
    }
    sections.join("\n\n")
}

fn describe_diff(diff: &FileDiff) -> String {
    format!(
        "File: `{}` (+{} -{})",
        diff.path, diff.stats.added_lines, diff.stats.removed_lines
    )
}

fn speaker_and_body(row: &PersistentClawRow, user: &str) -> Option<(String, String)> {
    let agent = |id: &Option<String>, name: &Option<String>| {
        resolve_speaker(id.as_deref(), name.as_deref()).map_or_else(|| "Agent".into(), |s| s.name)
    };
    let (speaker, body) = match row {
        PersistentClawRow::User { content, .. } => (user.to_string(), content.clone()),
        PersistentClawRow::Command { command, .. } => (user.to_string(), command.clone()),
        PersistentClawRow::Diagnosis {
            agent_name,
            character_id,
            content,
            trace,
            ..
        } => {
            let body = if content.trim().is_empty() {
                let edits: Vec<String> = trace
                    .iter()
                    .filter_map(|item| match item {
                        TurnTraceItem::Edit { diff, .. } => Some(describe_diff(diff)),
                        _ => None,
                    })
                    .collect();
                edits.join("\n")
            } else {
                content.clone()
            };
            (agent(character_id, agent_name), body)
        }
        PersistentClawRow::Suggested {
            agent_name,
            character_id,
            diagnosis,
            command,
            ..
        } => {
            let body = if diagnosis.trim().is_empty() {
                format!("```bash\n{command}\n```")
            } else if command.trim().is_empty() {
                diagnosis.clone()
            } else {
                format!("{diagnosis}\n\n```bash\n{command}\n```")
            };
            (agent(character_id, agent_name), body)
        }
        PersistentClawRow::FileDiff {
            agent_name,
            character_id,
            diff,
            ..
        } => (agent(character_id, agent_name), describe_diff(diff)),
        PersistentClawRow::SystemMessage { .. }
        | PersistentClawRow::ProcessList { .. }
        | PersistentClawRow::ToolCall { .. } => return None,
    };
    (!body.trim().is_empty()).then_some((speaker, body))
}
