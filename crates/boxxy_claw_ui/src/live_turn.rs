//! Changes the engine makes to the timeline while a turn runs.

use crate::timeline::{
    ConversationTimelineState, LiveTurnState, QueuedPromptRow, QueuedRowStatus, RowId, TimelineRow,
    Typing,
};
use boxxy_claw_protocol::{
    ActivitySummary, PersistentClawRow, QueuedPromptSummary, TurnTraceItem, UsageWrapper,
};
use std::rc::Rc;

/// The finished text of a turn, replacing its live row.
#[derive(Debug, Clone, Default)]
pub struct FinishedTurn {
    pub agent_name: String,
    pub character_id: String,
    pub diagnosis: String,
    /// Command to propose; makes the row a `Suggested` one.
    pub command: Option<String>,
    pub trace: Vec<TurnTraceItem>,
    pub usage: Option<UsageWrapper>,
    /// Writes the answer out instead of showing it at once.
    pub typewriter: bool,
}

fn non_empty(s: &str) -> Option<String> {
    (!s.is_empty()).then(|| s.to_string())
}

impl LiveTurnState {
    fn is_empty(&self) -> bool {
        if self.pending_diff.is_some() || !self.streamed_prose.trim().is_empty() {
            return false;
        }
        let summary = ActivitySummary::summarize(&self.trace);
        !summary.has_steps() && summary.skills.is_empty()
    }
}

impl ConversationTimelineState {
    /// Returns the live row, creating it if needed, and marks it as working.
    pub fn ensure_live_turn(&mut self, agent_name: &str, character_id: &str) -> &mut LiveTurnState {
        self.version += 1;
        let live = &mut self.live_turn;
        if !live.active {
            *live = LiveTurnState {
                row: RowId::next(),
                active: true,
                active_status: Some("Thinking…".to_string()),
                ..LiveTurnState::default()
            };
        }
        live.working = true;
        if !agent_name.is_empty() {
            live.agent_name = agent_name.to_string();
        }
        if !character_id.is_empty() {
            live.character_id = character_id.to_string();
        }
        live
    }

    /// The live row, if there is one, for changes that must not create it.
    pub fn live_turn_mut(&mut self) -> Option<&mut LiveTurnState> {
        if !self.live_turn.active {
            return None;
        }
        self.version += 1;
        Some(&mut self.live_turn)
    }

    pub fn push_live_trace(&mut self, item: TurnTraceItem) {
        if let Some(live) = self.live_turn_mut() {
            if matches!(item, TurnTraceItem::Edit { .. }) {
                live.pending_diff = None;
            }
            live.trace.push(item);
        }
    }

    /// Stops the working state, dropping the row if it never showed anything.
    pub fn stop_live_turn(&mut self) {
        if let Some(live) = self.live_turn_mut() {
            live.working = false;
            live.active_status = None;
            if live.is_empty() {
                self.live_turn = LiveTurnState::default();
            }
        }
    }

    /// Ends an unfinished turn: keeps what it produced as a normal row, or drops it if empty.
    pub fn settle_live_turn(&mut self, pane_id: &str) {
        if !self.live_turn.active {
            return;
        }
        let mut live = std::mem::take(&mut self.live_turn);
        live.pending_diff = None;
        self.version += 1;
        if !live.is_empty() {
            self.push_row_as(
                live.row,
                PersistentClawRow::Diagnosis {
                    pane_id: pane_id.to_string(),
                    agent_name: non_empty(&live.agent_name),
                    character_id: non_empty(&live.character_id),
                    content: live.streamed_prose,
                    trace: live.trace,
                    usage: None,
                },
            );
        }
    }

    /// Replaces the live row with the finished answer.
    pub fn finish_turn(&mut self, pane_id: &str, turn: FinishedTurn) {
        let live = std::mem::take(&mut self.live_turn);
        // The row stays the same one, so nothing in it moves or closes.
        let row = if live.active { live.row } else { RowId::next() };
        if turn.typewriter && turn.command.is_none() {
            self.typing = Typing::new(row, &turn.diagnosis);
        }
        let trace = if turn.trace.is_empty() {
            live.trace
        } else {
            turn.trace
        };
        let pane_id = pane_id.to_string();
        let agent_name = Some(turn.agent_name);
        let character_id = Some(turn.character_id);
        self.push_row_as(
            row,
            match turn.command {
                Some(command) => PersistentClawRow::Suggested {
                    pane_id,
                    agent_name,
                    character_id,
                    diagnosis: turn.diagnosis,
                    command,
                    trace,
                    usage: turn.usage,
                },
                None => PersistentClawRow::Diagnosis {
                    pane_id,
                    agent_name,
                    character_id,
                    content: turn.diagnosis,
                    trace,
                    usage: turn.usage,
                },
            },
        );
    }

    /// Adds the user's message, taking the place of the queued prompt it came from.
    pub fn push_user_row(
        &mut self,
        pane_id: &str,
        content: String,
        images: Vec<String>,
        text_attachments: Vec<String>,
    ) {
        let queued = self
            .queued_prompts
            .first()
            .is_some_and(|q| q.text == content);
        let row = if queued {
            self.queued_prompts.remove(0).row
        } else {
            RowId::next()
        };
        self.push_row_as(
            row,
            PersistentClawRow::User {
                pane_id: pane_id.to_string(),
                content,
                images,
                text_attachments,
            },
        );
    }

    pub fn push_system_row(&mut self, pane_id: &str, content: impl Into<String>) {
        self.push_row(PersistentClawRow::SystemMessage {
            pane_id: pane_id.to_string(),
            content: content.into(),
        });
    }

    pub fn set_queue(&mut self, items: &[QueuedPromptSummary], paused: bool) {
        let status = if paused {
            QueuedRowStatus::Paused
        } else {
            QueuedRowStatus::Queued
        };
        self.queued_prompts = items
            .iter()
            .map(|item| QueuedPromptRow {
                row: self
                    .queued_prompts
                    .iter()
                    .find(|q| q.id == item.id)
                    .map_or_else(RowId::next, |q| q.row),
                id: item.id,
                text: item.display_text.clone(),
                images: item.images.clone(),
                text_attachments: item.text_attachments.clone(),
                status,
            })
            .collect();
        self.version += 1;
    }

    /// Replaces the whole conversation with a restored one.
    pub fn restore(&mut self, rows: Vec<PersistentClawRow>) {
        self.full_rows = rows
            .into_iter()
            .map(|data| {
                Rc::new(TimelineRow {
                    id: RowId::next(),
                    data,
                })
            })
            .collect();
        self.clear_offset = 0;
        self.live_turn = LiveTurnState::default();
        self.queued_prompts.clear();
        self.reset_reader_state();
        self.version += 1;
    }
}
