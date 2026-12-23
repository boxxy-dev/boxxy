//! What a pane knows about its side question.

use boxxy_viewer::{BlockId, StructuredViewerState, ViewerAction, ViewerEffect};
use uuid::Uuid;

use super::AskField;

/// The question and answer that a follow-up refers to.
pub type PriorExchange = (String, String);

/// Who answers.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BtwAgent {
    pub name: String,
    pub character_id: String,
}

/// The question in flight. Its answer so far is in [`BtwState::viewer`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BtwRequest {
    pub id: Uuid,
    pub question: String,
    pub prior: Option<PriorExchange>,
    /// What the character is doing.
    pub status: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum BtwStatus {
    #[default]
    Idle,
    Loading(BtwRequest),
    /// The last exchange has not been looked at.
    UnreadReady,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BtwExchange {
    pub agent: BtwAgent,
    pub question: String,
    pub answer: String,
    pub error: Option<String>,
    pub model_label: String,
    pub duration_ms: u64,
    pub prior: Option<PriorExchange>,
}

impl BtwExchange {
    /// The answer, unless the question failed.
    #[must_use]
    pub fn answered(&self) -> Option<&str> {
        (self.error.is_none() && !self.answer.is_empty()).then_some(self.answer.as_str())
    }
}

/// What the open dialog shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BtwPage {
    Ask,
    /// The question in flight, else the last exchange.
    Answer,
}

/// Actions of the BTW button and dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BtwAction {
    Open,
    Close,
    /// Give up the question in flight.
    Cancel,
    Copy,
    FollowUp,
    /// Ask without the exchange the question followed up on.
    DropFollowUp,
    NewQuestion,
    Retry,
    ShowLast,
    Viewer(ViewerAction),
}

/// Work that needs the pane's session or the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BtwEffect {
    Cancel(Uuid),
    Ask {
        question: String,
        prior: Option<PriorExchange>,
    },
    Viewer(ViewerEffect),
}

#[derive(Debug, Clone, Default)]
pub struct BtwState {
    pub status: BtwStatus,
    /// The open dialog's page, or `None` while it is closed.
    pub page: Option<BtwPage>,
    /// Who the next question goes to, or who answers the one in flight.
    pub agent: BtwAgent,
    pub last: Option<BtwExchange>,
    /// Sent along with the question being written.
    pub follow_up: Option<PriorExchange>,
    pub ask: AskField,
    pub viewer: StructuredViewerState,
    /// The host must empty the question field and focus it.
    pub reset_field: bool,
}

impl BtwState {
    #[must_use]
    pub const fn is_open(&self) -> bool {
        self.page.is_some()
    }

    #[must_use]
    pub const fn is_asking(&self) -> bool {
        matches!(self.page, Some(BtwPage::Ask))
    }

    #[must_use]
    pub const fn request(&self) -> Option<&BtwRequest> {
        match &self.status {
            BtwStatus::Loading(request) => Some(request),
            BtwStatus::Idle | BtwStatus::UnreadReady => None,
        }
    }

    #[must_use]
    pub const fn is_loading(&self) -> bool {
        self.request().is_some()
    }

    /// Whether there is something to come back to.
    #[must_use]
    pub const fn is_active_or_unread(&self) -> bool {
        !matches!(self.status, BtwStatus::Idle)
    }

    /// The copy button of the whole answer. No block of the answer has this id.
    fn copy_button() -> BlockId {
        BlockId::root(usize::MAX)
    }

    /// Whether the answer's copy button shows its tick.
    #[must_use]
    pub fn is_copied(&self) -> bool {
        self.viewer.copied == Some(Self::copy_button())
    }

    /// Starts a question and closes the dialog, so that nothing covers the conversation.
    pub fn start(&mut self, question: String, prior: Option<PriorExchange>) -> Uuid {
        let id = Uuid::new_v4();
        self.page = None;
        self.follow_up = None;
        self.viewer = StructuredViewerState::new();
        self.status = BtwStatus::Loading(BtwRequest {
            id,
            question,
            prior,
            status: "Thinking…".to_string(),
        });
        id
    }

    #[must_use]
    pub fn apply(&mut self, action: BtwAction) -> Option<BtwEffect> {
        match action {
            BtwAction::Open => match self.status {
                BtwStatus::Idle => self.show_ask(None),
                BtwStatus::Loading(_) => self.page = Some(BtwPage::Answer),
                BtwStatus::UnreadReady => {
                    self.status = BtwStatus::Idle;
                    self.show_last();
                }
            },
            BtwAction::Close => self.page = None,
            BtwAction::Cancel => {
                self.page = None;
                let id = self.request()?.id;
                self.status = BtwStatus::Idle;
                return Some(BtwEffect::Cancel(id));
            }
            BtwAction::FollowUp => {
                let prior = self.last.as_ref().and_then(|last| {
                    let answer = last.answered()?;
                    Some((last.question.clone(), answer.to_string()))
                });
                self.show_ask(prior);
            }
            BtwAction::DropFollowUp => self.follow_up = None,
            BtwAction::NewQuestion => self.show_ask(None),
            BtwAction::Retry => {
                let last = self.last.as_ref()?;
                return Some(BtwEffect::Ask {
                    question: last.question.clone(),
                    prior: last.prior.clone(),
                });
            }
            BtwAction::ShowLast => self.show_last(),
            BtwAction::Copy => {
                if self.is_loading() {
                    return None;
                }
                let answer = self.last.as_ref()?.answered()?.to_string();
                let copy = ViewerAction::Copy(Self::copy_button(), answer);
                return self.viewer.apply_action(copy).map(BtwEffect::Viewer);
            }
            BtwAction::Viewer(action) => {
                return self.viewer.apply_action(action).map(BtwEffect::Viewer);
            }
        }
        None
    }

    fn show_ask(&mut self, prior: Option<PriorExchange>) {
        self.follow_up = prior;
        self.ask = AskField::default();
        self.reset_field = true;
        self.page = Some(BtwPage::Ask);
    }

    fn show_last(&mut self) {
        let Some(last) = &self.last else {
            return self.show_ask(None);
        };
        let shown = last.error.as_ref().unwrap_or(&last.answer);
        self.viewer.set_markdown(shown);
        self.page = Some(BtwPage::Answer);
    }

    /// Shows progress of question `id`. `text` is the whole answer so far.
    pub fn on_progress(
        &mut self,
        id: Uuid,
        agent: BtwAgent,
        status: Option<String>,
        text: Option<&str>,
    ) {
        let BtwStatus::Loading(request) = &mut self.status else {
            return;
        };
        if request.id != id {
            return;
        }
        self.agent = agent;
        if let Some(status) = status.filter(|s| !s.is_empty()) {
            request.status = status;
        }
        if let Some(text) = text {
            self.viewer.set_streaming_markdown(text);
        }
    }

    /// Takes the answer or error of question `id`. Shows it if the dialog is open, and otherwise
    /// only marks it unread. Returns `true` when it was marked.
    pub fn on_complete(&mut self, id: Uuid, mut exchange: BtwExchange) -> bool {
        let BtwStatus::Loading(request) = &mut self.status else {
            return false;
        };
        if request.id != id {
            return false;
        }
        exchange.prior = request.prior.take();
        self.last = Some(exchange);
        if self.is_open() {
            self.status = BtwStatus::Idle;
            self.show_last();
            return false;
        }
        self.status = BtwStatus::UnreadReady;
        true
    }

    /// Ends the question in flight with an error, so that it can be asked again.
    pub fn fail(&mut self, message: &str) {
        let Some(request) = self.request() else {
            return;
        };
        let exchange = BtwExchange {
            agent: self.agent.clone(),
            question: request.question.clone(),
            error: Some(message.to_string()),
            ..BtwExchange::default()
        };
        self.on_complete(request.id, exchange);
    }

    /// Forgets the previous conversation's question and answer, and closes the dialog. Returns
    /// the id of a question still in flight, which should be cancelled.
    pub fn reset_session(&mut self) -> Option<Uuid> {
        std::mem::take(self).request().map(|request| request.id)
    }
}
