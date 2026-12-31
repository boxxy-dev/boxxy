//! The conversation and what the reader opened, copied or scrolled in it.

use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::atomic::{AtomicU64, Ordering};

use boxxy_claw_protocol::{CommandInfo, FileDiff, PersistentClawRow, TurnTraceItem};
use boxxy_viewer::{
    ContentBlock, LinkSafetyPolicy, StructuredViewerState, ViewerAction, ViewerEffect, ViewerUi,
    always_expand_code_blocks,
};
use uuid::Uuid;

use super::copy::{CopyTarget, CopyTicks, format_exchange_for_copy};
use super::typing::Typing;
use crate::character_style::Speaker;

static NEXT_ROW_ID: AtomicU64 = AtomicU64::new(1);

/// Names a row for as long as it exists, in every pane. A turn keeps its id when it finishes, and
/// a queued prompt keeps its id when it is sent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub struct RowId(u64);

impl RowId {
    #[must_use]
    pub fn next() -> Self {
        Self(NEXT_ROW_ID.fetch_add(1, Ordering::Relaxed))
    }

    /// The row's element key.
    #[must_use]
    pub fn key(self) -> String {
        format!("claw-row-{}", self.0)
    }
}

/// A finished row. It never changes, so sharing it is enough.
#[derive(Clone, Debug)]
pub struct TimelineRow {
    pub id: RowId,
    pub data: PersistentClawRow,
}

/// Status of a trailing FIFO follow-up prompt row.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum QueuedRowStatus {
    /// Agent is actively `Thinking`; prompt will run automatically when the turn finishes.
    Queued,
    /// Turn was interrupted via `/stop` or errored; user can Send, Edit, or Cancel.
    Paused,
}

/// A trailing follow-up prompt waiting in the session's FIFO queue.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QueuedPromptRow {
    pub row: RowId,
    pub id: Uuid,
    pub text: String,
    pub images: Vec<String>,
    pub text_attachments: Vec<String>,
    pub status: QueuedRowStatus,
}

/// Live in-flight assistant turn row shown at the tail of settled rows while `Thinking`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LiveTurnState {
    pub row: RowId,
    /// The row exists.
    pub active: bool,
    /// The agent is busy, as opposed to waiting for an approval.
    pub working: bool,
    pub agent_name: String,
    pub character_id: String,
    pub active_status: Option<String>,
    /// Edit shown in full while it waits for approval.
    pub pending_diff: Option<FileDiff>,
    pub streamed_prose: String,
    pub trace: Vec<TurnTraceItem>,
}

/// What a step says about the command it left in the background.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum CommandStatus {
    Running,
    Ended { label: String, failed: bool },
}

/// A part of a row that opens and closes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Disclosure {
    /// The steps of a turn.
    Trace,
    /// One step, named by its first item in the trace.
    Step(usize),
    /// Lookups shown as one line, named by the first of them.
    Group(usize),
    /// The rest of a long prompt.
    Prompt,
}

/// The viewers one row can hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ViewerPart {
    Body,
    PendingDiff,
    /// The edit at this position in the trace.
    Edit(usize),
    /// The thoughts starting at this position in the trace.
    Thought(usize),
}

/// Actions emitted by interactive elements inside the virtualized conversation timeline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TimelineAction {
    Toggle(RowId, Disclosure),
    Viewer(RowId, ViewerPart, ViewerAction),
    /// Copy the exchange this row belongs to.
    Copy(RowId),
    /// Go on from this answer in a copy of the conversation.
    Branch(RowId),
    /// The view moved more than a screen above the end, or came back.
    FarFromEnd(bool),
    SendQueued(Uuid),
    EditQueued(Uuid),
    CancelQueued(Uuid),
}

/// What an action needs from the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TimelineEffect {
    Copy(String),
    /// Copy the conversation without its last prompts, this many, and their answers.
    Branch {
        later_prompts: usize,
    },
    Viewer(ViewerEffect),
}

/// Backing state for the virtualized conversation timeline.
///
/// Row builders keep an `Rc` of it, so changing it copies it. Rows are `Rc` to keep that cheap.
#[derive(Clone, Debug, Default)]
pub struct ConversationTimelineState {
    pub full_rows: Vec<Rc<TimelineRow>>,
    /// Temporary `/clear` tail slice offset (preserves underlying session history).
    pub clear_offset: usize,
    pub live_turn: LiveTurnState,
    pub queued_prompts: Vec<QueuedPromptRow>,
    pub user: Speaker,
    /// Changes with every change that shows.
    pub version: u64,
    /// Whether to offer a way back to the end.
    pub far_from_end: bool,
    pub(crate) typing: Option<Typing>,
    pub(crate) copied: CopyTicks,
    commands: HashMap<String, CommandStatus>,
    open: HashSet<(RowId, Disclosure)>,
    viewers: HashMap<(RowId, ViewerPart), ViewerUi>,
    /// Counts what the reader changed in a row, as the row itself does not change.
    touched: HashMap<RowId, u64>,
}

impl ConversationTimelineState {
    #[must_use]
    pub fn new(user: Speaker) -> Self {
        Self {
            user,
            version: 1,
            ..Self::default()
        }
    }

    pub fn set_user(&mut self, user: Speaker) {
        self.user = user;
        self.version += 1;
    }

    pub fn push_row(&mut self, data: PersistentClawRow) {
        self.push_row_as(RowId::next(), data);
    }

    pub(crate) fn push_row_as(&mut self, id: RowId, data: PersistentClawRow) {
        self.full_rows.push(Rc::new(TimelineRow { id, data }));
        self.version += 1;
    }

    /// Temporarily clears visible rows without destroying session history.
    pub fn temporary_clear(&mut self) {
        self.clear_offset = self.full_rows.len();
        self.version += 1;
    }

    /// Restores all cleared rows.
    pub fn restore_cleared(&mut self) {
        self.clear_offset = 0;
        self.version += 1;
    }

    /// Finished rows that `/clear` has not hidden.
    #[must_use]
    pub fn settled(&self) -> &[Rc<TimelineRow>] {
        self.full_rows.get(self.clear_offset..).unwrap_or_default()
    }

    #[must_use]
    pub fn total_virtual_rows(&self) -> usize {
        self.settled().len() + usize::from(self.live_turn.active) + self.queued_prompts.len()
    }

    #[must_use]
    pub fn is_open(&self, row: RowId, part: Disclosure) -> bool {
        self.open.contains(&(row, part))
    }

    /// Changes whenever the reader changes something in `row`.
    pub(crate) fn touches(&self, row: RowId) -> u64 {
        self.touched.get(&row).copied().unwrap_or_default()
    }

    pub(crate) fn touch(&mut self, row: RowId) {
        *self.touched.entry(row).or_default() += 1;
        self.version += 1;
    }

    /// What the steps would say with this list of commands, if that differs from now. A result
    /// stays when its command leaves the list.
    fn new_command_status(
        &self,
        commands: &[CommandInfo],
    ) -> Option<HashMap<String, CommandStatus>> {
        let mut status = self.commands.clone();
        status.retain(|_, s| *s != CommandStatus::Running);
        for command in commands {
            let now = command
                .result_label()
                .map_or(CommandStatus::Running, |label| CommandStatus::Ended {
                    label,
                    failed: command.failed(),
                });
            status.insert(command.id.clone(), now);
        }
        (status != self.commands).then_some(status)
    }

    /// Whether [`Self::set_commands`] would change a step. New output does not.
    #[must_use]
    pub fn commands_differ(&self, commands: &[CommandInfo]) -> bool {
        self.new_command_status(commands).is_some()
    }

    /// Updates the steps that left a command in the background.
    pub fn set_commands(&mut self, commands: &[CommandInfo]) {
        let Some(status) = self.new_command_status(commands) else {
            return;
        };
        let old = std::mem::replace(&mut self.commands, status);
        let changed = |item: &TurnTraceItem| match item {
            TurnTraceItem::Tool {
                command_id: Some(id),
                ..
            } => old.get(id) != self.commands.get(id),
            _ => false,
        };
        let rows: Vec<RowId> = self
            .full_rows
            .iter()
            .filter(|row| row.data.trace().iter().any(changed))
            .map(|row| row.id)
            .collect();
        for row in rows {
            self.touch(row);
        }
        self.version += 1;
    }

    pub(crate) fn command_status(&self, id: &str) -> Option<&CommandStatus> {
        self.commands.get(id)
    }

    /// Forgets what the reader did in rows that no longer exist.
    pub(crate) fn reset_reader_state(&mut self) {
        self.open.clear();
        self.viewers.clear();
        self.touched.clear();
        self.typing = None;
        self.copied = CopyTicks::default();
    }

    /// Applies a `TimelineAction`. The queue belongs to the engine, so its actions do nothing here.
    pub fn apply_action(&mut self, action: TimelineAction) -> Option<TimelineEffect> {
        match action {
            TimelineAction::Toggle(row, part) => {
                if !self.open.remove(&(row, part)) {
                    self.open.insert((row, part));
                }
                self.touch(row);
            }
            TimelineAction::Viewer(row, part, action) => {
                let key = (row, part);
                let mut ui = self.viewers.get(&key).cloned().unwrap_or_default();
                if ui.apply(&action) {
                    self.viewers.insert(key, ui);
                    self.touch(row);
                    return None;
                }
                if let ViewerAction::Copy(id, _) = &action {
                    self.copied.start(row, CopyTarget::Block(part, id.clone()));
                    self.touch(row);
                }
                return action
                    .into_effect(LinkSafetyPolicy::LocalAndWeb)
                    .map(TimelineEffect::Viewer);
            }
            TimelineAction::Copy(row) => {
                let text = format_exchange_for_copy(self, row);
                if text.is_empty() {
                    return None;
                }
                self.copied.start(row, CopyTarget::Exchange);
                self.touch(row);
                return Some(TimelineEffect::Copy(text));
            }
            TimelineAction::Branch(row) => {
                let at = self.full_rows.iter().position(|r| r.id == row)?;
                let later = self.full_rows[at..].iter();
                let later_prompts = later
                    .filter(|r| matches!(r.data, PersistentClawRow::User { .. }))
                    .count();
                return Some(TimelineEffect::Branch { later_prompts });
            }
            TimelineAction::FarFromEnd(far) => {
                if self.far_from_end != far {
                    self.far_from_end = far;
                    self.version += 1;
                }
            }
            TimelineAction::SendQueued(_)
            | TimelineAction::EditQueued(_)
            | TimelineAction::CancelQueued(_) => {}
        }
        None
    }

    /// Runs the copy ticks and the typewriter. Returns `true` when the view must redraw.
    pub fn tick(&mut self, now: f64, reduced_motion: bool) -> bool {
        let expired = self.copied.tick(now);
        for row in &expired {
            self.touch(*row);
        }
        let typed = self.typing.as_mut().and_then(|typing| {
            let row = typing.row;
            let (moved, done) = typing.tick(now, reduced_motion);
            moved.then_some((row, done))
        });
        if let Some((row, done)) = typed {
            if done {
                self.typing = None;
            }
            self.touch(row);
        }
        !expired.is_empty() || typed.is_some()
    }

    /// Whether [`Self::tick`] has work at `now`, so callers need not copy the state to find out.
    #[must_use]
    pub fn needs_tick(&self, now: f64) -> bool {
        self.next_due().is_some_and(|due| now >= due)
    }

    /// When [`Self::tick`] must run next.
    #[must_use]
    pub fn next_due(&self) -> Option<f64> {
        self.copied
            .next_due()
            .into_iter()
            .chain(self.typing.as_ref().map(Typing::due))
            .min_by(f64::total_cmp)
    }

    fn row_data(&self, id: RowId) -> Option<&PersistentClawRow> {
        self.full_rows
            .iter()
            .rev()
            .find(|r| r.id == id)
            .map(|r| &r.data)
    }

    fn trace_of(&self, row: RowId) -> &[TurnTraceItem] {
        if self.live_turn.active && self.live_turn.row == row {
            return &self.live_turn.trace;
        }
        match self.row_data(row) {
            Some(
                PersistentClawRow::Diagnosis { trace, .. }
                | PersistentClawRow::Suggested { trace, .. },
            ) => trace,
            _ => &[],
        }
    }

    /// Builds a viewer of a row, as the reader left it.
    #[must_use]
    pub fn viewer(&self, row: RowId, part: ViewerPart) -> Option<StructuredViewerState> {
        let is_live = self.live_turn.active && self.live_turn.row == row;
        let mut viewer = StructuredViewerState::new();
        match part {
            ViewerPart::Body if is_live => {
                viewer.set_streaming_markdown(&self.live_turn.streamed_prose);
            }
            ViewerPart::Body => match self.row_data(row)? {
                PersistentClawRow::Diagnosis { content, .. } => {
                    match self.typing.as_ref().filter(|t| t.row == row) {
                        Some(typing) => viewer.set_streaming_markdown(typing.shown(content)),
                        None => viewer.set_markdown(content),
                    }
                }
                PersistentClawRow::Suggested {
                    diagnosis: content, ..
                }
                | PersistentClawRow::User { content, .. }
                | PersistentClawRow::SystemMessage { content, .. }
                | PersistentClawRow::Command {
                    command: content, ..
                } => viewer.set_markdown(content),
                PersistentClawRow::FileDiff {
                    diff,
                    auto_approved,
                    ..
                } => {
                    let folded = if *auto_approved {
                        "file_diff_compact"
                    } else {
                        "file_diff_collapsed"
                    };
                    viewer.set_blocks(diff_blocks(diff, folded));
                }
                PersistentClawRow::ProcessList { .. } | PersistentClawRow::ToolCall { .. } => {
                    return None;
                }
            },
            ViewerPart::PendingDiff => {
                let diff = self.live_turn.pending_diff.as_ref().filter(|_| is_live)?;
                viewer.set_blocks(diff_blocks(diff, "file_diff"));
            }
            ViewerPart::Edit(at) => {
                let Some(TurnTraceItem::Edit { diff, .. }) = self.trace_of(row).get(at) else {
                    return None;
                };
                viewer.set_blocks(diff_blocks(diff, "file_diff_collapsed"));
            }
            ViewerPart::Thought(at) => {
                viewer.set_markdown(&crate::trace::group::thoughts_markdown(
                    self.trace_of(row).get(at..)?,
                ));
            }
        }
        if let Some(ui) = self.viewers.get(&(row, part)) {
            viewer.ui.clone_from(ui);
        }
        viewer.copied = self.copied.block(row, part);
        Some(viewer)
    }
}

/// `folded` is how the diff starts unless code blocks are set to always show.
fn diff_blocks(diff: &FileDiff, folded: &str) -> Vec<ContentBlock> {
    let schema = if always_expand_code_blocks() {
        "file_diff"
    } else {
        folded
    };
    serde_json::to_string(diff)
        .map(|raw_payload| ContentBlock::Custom {
            schema: schema.to_string(),
            raw_payload,
        })
        .into_iter()
        .collect()
}
