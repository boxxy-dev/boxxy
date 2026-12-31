//! The window's toasts: which ones wait, which one is on show, and for how long. `toast_view`
//! draws it.
//!
//! One toast shows at a time. Toasts that leave by themselves go before the ones that stay until
//! they are answered, so that a news message never holds up a reminder. No toast starts while a
//! dialog is open, and time stands still for the one under the pointer.
//!
//! `boxxy-agent` posts the desktop's own notifications about reminders and finished tasks.

#![forbid(unsafe_code)]

use boxxy_claw_protocol::{
    DaemonNotification, DaemonNotificationAction, DaemonNotificationLevel, DaemonNotificationTarget,
};

use crate::update_dialog::UpdateOffer;

/// Reason a toast went away. Only an explicit `×` counts as having dismissed a news article.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToastExitReason {
    UserDismissed,
    ActionInvoked,
}

/// A reminder, or a task that took a while and is finished.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CharacterAlert {
    pub character_id: String,
    pub name: String,
    /// Empty when the character has no colour.
    pub color: String,
    pub message: String,
    pub tab_id: String,
    pub pane_id: String,
    pub is_reminder: bool,
    /// The user was looking at the tab, so there is nowhere to go.
    pub in_view: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToastKind {
    Character(CharacterAlert),
    /// Something needs attention, with a button that leads to where it can be put right.
    Daemon {
        level: DaemonNotificationLevel,
        title: String,
        body: String,
        action_label: Option<String>,
        target: Option<DaemonNotificationTarget>,
    },
    News {
        article_id: String,
        title: String,
    },
    /// A new version of Boxxy.
    Update(UpdateOffer),
    Info {
        title: String,
        body: Option<String>,
    },
    /// A conversation was deleted, which can be undone while this shows.
    Deleted {
        session_id: String,
        title: String,
    },
}

impl ToastKind {
    const fn secs(&self) -> f64 {
        match self {
            Self::Info { body: None, .. } => 3.0,
            Self::Info { .. } | Self::Character(_) => 6.0,
            Self::Daemon { .. } | Self::News { .. } | Self::Update(_) | Self::Deleted { .. } => 7.0,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ToastItem {
    pub id: String,
    /// A new toast takes the place of the one with the same key.
    pub dedup_key: Option<String>,
    /// Stays until it is answered.
    pub persistent: bool,
    pub kind: ToastKind,
}

/// Actions dispatched from [`crate::toast_region_view`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ToastAction {
    Dismiss {
        id: String,
        reason: ToastExitReason,
    },
    /// The pointer came over the toast, or left it.
    Hover {
        id: String,
        over: bool,
    },
    JumpToTabPane {
        toast_id: String,
        tab_id: String,
        pane_id: String,
    },
    DaemonTarget {
        toast_id: String,
        target: DaemonNotificationTarget,
    },
    OpenNewsArticle {
        toast_id: String,
        article_id: String,
    },
    OpenUpdate(UpdateOffer),
    /// Bring a deleted conversation back.
    RestoreConversation {
        toast_id: String,
        session_id: String,
    },
}

/// The toasts of a window, oldest first.
#[derive(Clone, Debug, Default)]
pub struct ToastRegionState {
    pub queue: Vec<ToastItem>,
    pub modal_open: bool,
    next_seq: u64,
    /// The toast under the pointer.
    hovered: Option<String>,
    /// When the toast on show leaves, with its id.
    leaves: Option<(String, f64)>,
}

pub(crate) const UPDATE_KEY: &str = "boxxy-update";

/// Wakes can come a hair early.
const EARLY_WAKE: f64 = 1e-4;

impl ToastRegionState {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    fn next(&self) -> Option<&ToastItem> {
        let mut queue = self.queue.iter();
        queue.find(|t| !t.persistent).or_else(|| self.queue.first())
    }

    /// The toast on show.
    #[must_use]
    pub fn shown(&self) -> Option<&ToastItem> {
        self.next().filter(|_| !self.modal_open)
    }

    /// Takes down a toast that was up long enough. Returns `true` when it left.
    pub fn tick(&mut self, now: f64) -> bool {
        let next = self
            .next()
            .filter(|t| !t.persistent && self.hovered.as_ref() != Some(&t.id))
            .map(|t| (t.id.clone(), t.kind.secs()));
        let Some((id, secs)) = next else {
            self.leaves = None;
            return false;
        };
        let due = match &self.leaves {
            Some((of, due)) if *of == id => *due,
            // A dialog covers it, so it has not been seen yet.
            _ if self.modal_open => {
                self.leaves = None;
                return false;
            }
            _ => now + secs,
        };
        if now + EARLY_WAKE < due {
            self.leaves = Some((id, due));
            return false;
        }
        self.dismiss(&id);
        self.tick(now);
        true
    }

    /// When [`Self::tick`] has something to do next.
    #[must_use]
    pub fn due(&self) -> Option<f64> {
        self.leaves.as_ref().map(|(_, due)| *due)
    }

    pub const fn set_modal_open(&mut self, open: bool) {
        self.modal_open = open;
    }

    pub fn push(&mut self, item: ToastItem) {
        let same = item.dedup_key.as_ref().and_then(|key| {
            let mut queue = self.queue.iter();
            queue.position(|t| t.dedup_key.as_ref() == Some(key))
        });
        match same {
            Some(at) => self.queue[at] = item,
            None => self.queue.push(item),
        }
    }

    fn push_kind(&mut self, kind: ToastKind, dedup_key: Option<String>, persistent: bool) {
        self.next_seq += 1;
        self.push(ToastItem {
            id: format!("toast-{}", self.next_seq),
            dedup_key,
            persistent,
            kind,
        });
    }

    /// Says `title` for a moment.
    pub fn push_info(&mut self, title: String, body: Option<String>, dedup_key: Option<&str>) {
        let key = dedup_key.map(str::to_string);
        self.push_kind(ToastKind::Info { title, body }, key, false);
    }

    /// Offers to undo the deletion of a conversation.
    pub fn push_deleted(&mut self, session_id: String, title: String) {
        self.push_kind(ToastKind::Deleted { session_id, title }, None, false);
    }

    /// Tells about a reminder or a finished task, unless the user has just seen the task finish.
    pub fn push_character_alert(&mut self, alert: CharacterAlert) {
        if alert.is_reminder || !alert.in_view {
            self.push_kind(ToastKind::Character(alert), None, false);
        }
    }

    pub fn push_daemon_notification(&mut self, notif: DaemonNotification) {
        let (action_label, target) = match notif.action {
            Some(DaemonNotificationAction { label, target }) => (Some(label), Some(target)),
            None => (None, None),
        };
        let kind = ToastKind::Daemon {
            level: notif.level,
            title: notif.title,
            body: notif.message,
            action_label,
            target,
        };
        self.push_kind(kind, Some(notif.dedup_key), notif.persistent);
    }

    /// Tells about a new version, or that it is ready now.
    pub fn push_update(&mut self, offer: UpdateOffer) {
        let same = |t: &ToastItem| matches!(&t.kind, ToastKind::Update(o) if *o == offer);
        if !self.queue.iter().any(same) {
            self.push_kind(ToastKind::Update(offer), Some(UPDATE_KEY.to_string()), true);
        }
    }

    /// The article that a toast tells about.
    #[must_use]
    pub fn news(&self) -> Option<&str> {
        self.queue.iter().find_map(|t| match &t.kind {
            ToastKind::News { article_id, .. } => Some(article_id.as_str()),
            _ => None,
        })
    }

    /// Tells about the article with this id and title, or about none. Returns `true` when that
    /// changed something.
    pub fn show_news(&mut self, article: Option<(&str, &str)>) -> bool {
        if self.news() == article.map(|(id, _)| id) {
            return false;
        }
        self.queue
            .retain(|t| !matches!(t.kind, ToastKind::News { .. }));
        if let Some((id, title)) = article {
            let kind = ToastKind::News {
                article_id: id.to_string(),
                title: title.to_string(),
            };
            self.push_kind(kind, None, true);
        }
        true
    }

    pub fn hover(&mut self, id: String, over: bool) {
        if over {
            self.hovered = Some(id);
        } else if self.hovered.as_ref() == Some(&id) {
            self.hovered = None;
        }
    }

    pub fn dismiss(&mut self, id: &str) -> Option<ToastItem> {
        let at = self.queue.iter().position(|t| t.id == id)?;
        if self.hovered.as_deref() == Some(id) {
            self.hovered = None;
        }
        Some(self.queue.remove(at))
    }

    /// Takes the toast with this key down. Returns `true` if there was one.
    pub fn withdraw(&mut self, dedup_key: &str) -> bool {
        let before = self.queue.len();
        self.queue
            .retain(|t| t.dedup_key.as_deref() != Some(dedup_key));
        self.queue.len() != before
    }
}

/// One toast of every kind, for headless `--snap` scenes.
#[must_use]
pub fn demo_toast_region() -> ToastRegionState {
    let mut toasts = ToastRegionState::new();
    toasts.push_character_alert(CharacterAlert {
        character_id: "niko-una".to_string(),
        name: "Niko".to_string(),
        color: "#7ec868".to_string(),
        message: "The workspace is built in 14 seconds, without a single warning.".to_string(),
        tab_id: "tab-2".to_string(),
        pane_id: "pane-2".to_string(),
        is_reminder: false,
        in_view: false,
    });
    toasts.push_daemon_notification(DaemonNotification {
        dedup_key: "demo-mcp".to_string(),
        level: DaemonNotificationLevel::Warning,
        title: "MCP Server Reconnecting".to_string(),
        message: "github-mcp exited unexpectedly; check credentials.".to_string(),
        persistent: false,
        action: Some(DaemonNotificationAction {
            label: "MCP Settings".to_string(),
            target: DaemonNotificationTarget::OpenPreferencesPage("mcp".to_string()),
        }),
    });
    toasts.push_info("Reloaded custom shaders".to_string(), None, None);
    toasts.show_news(Some(("demo-article", "Boxxy is moving to Rune")));
    toasts
}
