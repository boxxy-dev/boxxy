//! The conversation on screen, and how the agent's events change it.

use boxxy_claw_protocol::{
    ActivitySummary, ClawEngineEvent, CompanionArtifactChip, CompanionChatItem,
    CompanionSessionSnapshot, DEFAULT_MAX_COMPANION_ITEMS, TurnTraceItem,
    is_internal_system_banner, strip_markdown_images_for_companion,
};
use boxxy_viewer::StructuredViewerState;

const THINKING: &str = "Thinking…";

pub(crate) enum Body {
    User {
        text: String,
        attachments: Vec<String>,
    },
    Assistant {
        viewer: StructuredViewerState,
        chips: Vec<CompanionArtifactChip>,
        /// Ends with a command that only runs in the terminal.
        has_command: bool,
    },
}

pub(crate) struct Item {
    pub(crate) id: u64,
    pub(crate) body: Body,
}

#[derive(Default)]
pub(crate) struct Session {
    /// Names the request that opened it, so that late answers to others are dropped.
    pub(crate) epoch: u64,
    pub(crate) character_id: String,
    pub(crate) holder_id: String,
    pub(crate) session_id: String,
    /// The terminal pane that has the character. Spotlight then only follows along.
    pub(crate) pane_id: Option<String>,
    pub(crate) ready: bool,
    pub(crate) thinking: bool,
    pub(crate) status: String,
    pub(crate) items: Vec<Item>,
    pub(crate) total: usize,
    pub(crate) error: String,
    /// The answer as far as it was written.
    pub(crate) live: Option<StructuredViewerState>,
    /// The registry has listed this conversation.
    pub(crate) listed: bool,
    /// A sent prompt that the agent will repeat.
    echo: Option<String>,
    next_id: u64,
}

/// What an event means to the rest of Spotlight.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Nothing,
    Changed,
    Replied,
    Evicted,
}

fn viewer(markdown: &str) -> StructuredViewerState {
    let mut viewer = StructuredViewerState::new();
    viewer.set_markdown(markdown);
    viewer
}

/// `command` as a code block, whatever backticks it has.
fn fenced(command: &str) -> String {
    let mut fence = "```".to_string();
    while command.contains(&fence) {
        fence.push('`');
    }
    format!("{fence}shell\n{command}\n{fence}")
}

fn chips(trace: &[TurnTraceItem], images: usize) -> Vec<CompanionArtifactChip> {
    let summary = ActivitySummary::summarize(trace);
    let trace = summary
        .has_steps()
        .then(|| ("trace", summary.format_label()));
    let images = match images {
        0 => None,
        1 => Some(("image", "Generated image".to_string())),
        n => Some(("image", format!("{n} generated images"))),
    };
    trace
        .into_iter()
        .chain(images)
        .map(|(kind, label)| CompanionArtifactChip {
            kind: kind.to_string(),
            label,
        })
        .collect()
}

/// The line under a running turn.
fn trace_status(item: Option<&TurnTraceItem>, active: Option<&str>) -> String {
    if let Some(active) = active.map(str::trim).filter(|s| !s.is_empty()) {
        return active.to_string();
    }
    match item {
        Some(TurnTraceItem::Tool { label, .. }) if !label.is_empty() => format!("{label}…"),
        Some(TurnTraceItem::Skill { name }) if !name.is_empty() => format!("Using {name}…"),
        Some(TurnTraceItem::Thought {
            summary: Some(summary),
            ..
        }) if !summary.is_empty() => summary.clone(),
        _ => THINKING.to_string(),
    }
}

impl Session {
    pub(crate) fn new(epoch: u64, character_id: String, pane_id: Option<String>) -> Self {
        Self {
            epoch,
            character_id,
            pane_id,
            ..Self::default()
        }
    }

    /// Whether there is a conversation that closing would end.
    pub(crate) fn has_activity(&self) -> bool {
        self.thinking || !self.items.is_empty()
    }

    pub(crate) fn opened(&mut self, snapshot: CompanionSessionSnapshot) {
        self.holder_id = snapshot.holder_id;
        self.session_id = snapshot.session_id;
        self.pane_id = snapshot
            .pane_id
            .filter(|_| snapshot.surface_owner == "pane");
        self.thinking = snapshot.is_thinking;
        self.status = snapshot
            .active_status
            .unwrap_or_else(|| if self.thinking { THINKING } else { "" }.to_string());
        self.items.clear();
        for item in snapshot.items {
            match item {
                CompanionChatItem::User {
                    content,
                    attachments,
                } => self.push_user(content, attachments),
                CompanionChatItem::Assistant {
                    content,
                    suggested_command,
                    artifacts,
                    ..
                } => self.push_assistant(&content, suggested_command.as_deref(), artifacts),
            }
        }
        self.total = snapshot.total_items.max(self.items.len());
        self.error.clear();
        self.ready = true;
    }

    pub(crate) fn sent(&mut self, text: &str) {
        self.echo = Some(text.to_string());
        self.error.clear();
        self.thinking = true;
        self.status = THINKING.to_string();
        self.live = None;
        self.push_user(text.to_string(), Vec::new());
    }

    pub(crate) fn failed(&mut self, error: impl Into<String>) {
        self.echo = None;
        self.stop();
        self.error = error.into();
    }

    fn stop(&mut self) {
        self.thinking = false;
        self.status.clear();
        self.live = None;
    }

    fn push(&mut self, body: Body) {
        let id = self.next_id;
        self.next_id += 1;
        self.items.push(Item { id, body });
        self.total += 1;
        if self.items.len() > DEFAULT_MAX_COMPANION_ITEMS {
            self.items.remove(0);
        }
    }

    fn push_user(&mut self, text: String, attachments: Vec<String>) {
        self.push(Body::User { text, attachments });
    }

    fn push_assistant(
        &mut self,
        content: &str,
        command: Option<&str>,
        chips: Vec<CompanionArtifactChip>,
    ) {
        let command = command.map(str::trim).filter(|c| !c.is_empty());
        let markdown = match command {
            Some(command) if content.is_empty() => fenced(command),
            Some(command) => format!("{content}\n\n{}", fenced(command)),
            None => content.to_string(),
        };
        self.push(Body::Assistant {
            viewer: viewer(&markdown),
            chips,
            has_command: command.is_some(),
        });
    }

    pub(crate) fn viewer_mut(&mut self, id: u64) -> Option<&mut StructuredViewerState> {
        self.items.iter_mut().find_map(|item| match &mut item.body {
            Body::Assistant { viewer, .. } if item.id == id => Some(viewer),
            _ => None,
        })
    }

    pub(crate) fn viewers_mut(&mut self) -> impl Iterator<Item = &mut StructuredViewerState> {
        self.items
            .iter_mut()
            .filter_map(|item| match &mut item.body {
                Body::Assistant { viewer, .. } => Some(viewer),
                Body::User { .. } => None,
            })
    }

    pub(crate) fn apply(&mut self, event: ClawEngineEvent) -> Outcome {
        use ClawEngineEvent as Ev;
        match event {
            Ev::UserMessage {
                content,
                images,
                text_attachments,
            } => {
                let content = content.trim();
                let echo = self.echo.take();
                if content.is_empty() || echo.as_deref() == Some(content) {
                    return Outcome::Nothing;
                }
                let images = match images.len() {
                    0 => None,
                    1 => Some("1 image".to_string()),
                    n => Some(format!("{n} images")),
                };
                let attachments = images.into_iter().chain(text_attachments).collect();
                self.push_user(content.to_string(), attachments);
            }
            Ev::AgentThinking { is_thinking, .. } => {
                if is_thinking {
                    self.live = None;
                }
                self.thinking = is_thinking;
                self.status = if is_thinking { THINKING } else { "" }.to_string();
            }
            Ev::TurnTraceProgress {
                item,
                active_status,
                ..
            } => self.status = trace_status(item.as_ref(), active_status.as_deref()),
            Ev::AssistantTextDelta { text, .. } => {
                if !self.thinking {
                    return Outcome::Nothing;
                }
                if self.status == THINKING {
                    self.status = "Replying…".to_string();
                }
                let (text, _) = strip_markdown_images_for_companion(&text);
                self.live
                    .get_or_insert_default()
                    .set_streaming_markdown(&text);
            }
            Ev::ProposeFileWrite {
                auto_approve: false,
                ..
            }
            | Ev::ProposeTerminalCommand {
                auto_approve: false,
                ..
            }
            | Ev::ProposeFileDelete { .. }
            | Ev::ProposeKillProcess { .. }
            | Ev::ProposeBackgroundCommand { .. }
            | Ev::ProposeGetClipboard { .. }
            | Ev::ProposeSetClipboard { .. } => {
                self.thinking = true;
                self.status = "Awaiting approval in Boxxy…".to_string();
            }
            Ev::ProposalResolved { approved, .. } => {
                self.thinking = approved;
                self.status = if approved { "Working…" } else { "" }.to_string();
            }
            Ev::DismissDrawer => self.stop(),
            Ev::DiagnosisComplete {
                diagnosis, trace, ..
            } => return self.replied(&diagnosis, None, &trace),
            Ev::InjectCommand {
                diagnosis,
                command,
                trace,
                ..
            } => return self.replied(&diagnosis, Some(&command), &trace),
            Ev::SystemMessage { text } => {
                if is_internal_system_banner(&text) {
                    return Outcome::Nothing;
                }
                self.stop();
                self.error = text.trim().to_string();
            }
            Ev::Evicted => return Outcome::Evicted,
            _ => return Outcome::Nothing,
        }
        Outcome::Changed
    }

    fn replied(&mut self, answer: &str, command: Option<&str>, trace: &[TurnTraceItem]) -> Outcome {
        self.stop();
        self.error.clear();
        let (text, images) = strip_markdown_images_for_companion(answer);
        let chips = chips(trace, images);
        let command = command.filter(|c| !c.trim().is_empty());
        if text.is_empty() && chips.is_empty() && command.is_none() {
            return Outcome::Changed;
        }
        self.push_assistant(&text, command, chips);
        Outcome::Replied
    }
}
