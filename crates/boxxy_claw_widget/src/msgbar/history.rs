//! Sent messages for Up/Down recall, with their attachments. All panes share one history, saved
//! in the database.

use std::sync::LazyLock;

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as BASE64;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use super::attachment::{Attachment, AttachmentContent, AttachmentKind};

const MAX_ENTRIES: usize = 100;
/// Older entries lose their images.
const MAX_WITH_IMAGES: usize = 20;
/// Saved entries pile up to the first number before all but the second are deleted.
const PRUNE_SAVED: (i64, i64) = (150, 100);

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HistoryEntry {
    pub text: String,
    pub attachments: Vec<Attachment>,
}

impl HistoryEntry {
    fn is_same(&self, other: &Self) -> bool {
        let content = |e: &Self| -> Vec<_> {
            e.attachments
                .iter()
                .map(|a| (a.token.clone(), a.content.clone()))
                .collect()
        };
        self.text == other.text && content(self) == content(other)
    }
}

#[derive(Default)]
struct Shared {
    load_started: bool,
    entries: Vec<HistoryEntry>,
}

impl Shared {
    /// Returns `false` for a repeat of the newest entry.
    fn push(&mut self, entry: HistoryEntry) -> bool {
        if self.entries.last().is_some_and(|last| last.is_same(&entry)) {
            return false;
        }
        self.entries.push(entry);
        self.prune();
        true
    }

    /// Puts saved entries before the ones sent since the start.
    fn prepend(&mut self, saved: Vec<HistoryEntry>) {
        let newer = std::mem::replace(&mut self.entries, saved);
        self.entries.extend(newer);
        self.entries.dedup_by(|b, a| b.is_same(a));
        self.prune();
    }

    fn prune(&mut self) {
        let excess = self.entries.len().saturating_sub(MAX_ENTRIES);
        self.entries.drain(..excess);
        let old = self.entries.len().saturating_sub(MAX_WITH_IMAGES);
        for entry in &mut self.entries[..old] {
            entry
                .attachments
                .retain(|a| a.content.kind() != AttachmentKind::Image);
        }
    }
}

static SHARED: LazyLock<Mutex<Shared>> = LazyLock::new(Mutex::default);

/// Reads the saved history in the background, once.
pub fn load() {
    if std::mem::replace(&mut SHARED.lock().load_started, true) {
        return;
    }
    boxxy_sys_utils::runtime().spawn(async {
        let saved = async {
            let db = boxxy_db::Db::new().await?;
            boxxy_db::store::Store::new(db.pool())
                .get_recent_msgbar_history(MAX_ENTRIES as i64)
                .await
        };
        match saved.await {
            Ok(records) => {
                let entries = records
                    .into_iter()
                    .map(|r| HistoryEntry {
                        text: r.text,
                        attachments: decode(&r.attachments_json),
                    })
                    .collect();
                SHARED.lock().prepend(entries);
            }
            Err(err) => log::warn!("Failed to load sent messages: {err:#}"),
        }
    });
}

fn save(entry: HistoryEntry) {
    boxxy_sys_utils::runtime().spawn(async move {
        let saved = async {
            let json = encode(&entry.attachments);
            let db = boxxy_db::Db::new().await?;
            let store = boxxy_db::store::Store::new(db.pool());
            store.insert_msgbar_history(&entry.text, &json).await?;
            store
                .prune_msgbar_history(PRUNE_SAVED.0, PRUNE_SAVED.1)
                .await
        };
        if let Err(err) = saved.await {
            log::warn!("Failed to save a sent message: {err:#}");
        }
    });
}

/// How an attachment is stored. The GTK app reads and writes the same rows.
#[derive(Serialize, Deserialize)]
struct Saved {
    id: String,
    #[serde(default)]
    token: String,
    label: String,
    /// Base64 for images.
    content: String,
    is_image: bool,
}

fn encode(attachments: &[Attachment]) -> String {
    let saved: Vec<Saved> = attachments
        .iter()
        .map(|a| Saved {
            id: a.id.clone(),
            token: a.token.clone(),
            label: a.label.clone(),
            content: match &a.content {
                AttachmentContent::Image(bytes) => BASE64.encode(bytes),
                AttachmentContent::File(text) | AttachmentContent::Snippet(text) => {
                    text.to_string()
                }
            },
            is_image: a.content.kind() == AttachmentKind::Image,
        })
        .collect();
    serde_json::to_string(&saved).unwrap_or_else(|_| "[]".to_string())
}

fn decode(json: &str) -> Vec<Attachment> {
    let saved: Vec<Saved> = serde_json::from_str(json).unwrap_or_default();
    saved
        .into_iter()
        // Without a token it has no place in the text.
        .filter(|s| !s.token.is_empty())
        .filter_map(|s| {
            let content = if s.is_image {
                AttachmentContent::Image(BASE64.decode(&s.content).ok()?.into())
            } else if s.token.starts_with("[File ") {
                AttachmentContent::File(s.content.into())
            } else {
                AttachmentContent::Snippet(s.content.into())
            };
            Some(Attachment::new(s.token, s.label, content))
        })
        .collect()
}

/// Walks the shared history from one composer. It does not move while other panes send.
#[derive(Debug, Clone, Default)]
pub struct MsgHistory {
    recall: Option<Recall>,
}

#[derive(Debug, Clone)]
struct Recall {
    entries: Vec<HistoryEntry>,
    at: usize,
    /// What was being written before the first Up.
    draft: HistoryEntry,
}

impl MsgHistory {
    pub fn push(&mut self, text: String, attachments: Vec<Attachment>) {
        self.reset();
        if text.trim().is_empty() {
            return;
        }
        let entry = HistoryEntry { text, attachments };
        let mut shared = SHARED.lock();
        // Before `load`, which tests never call, the history lives only in memory.
        if shared.push(entry.clone()) && shared.load_started {
            save(entry);
        }
    }

    pub fn reset(&mut self) {
        self.recall = None;
    }

    /// The next older entry. `draft` is what Down returns to in the end.
    pub fn navigate_up(&mut self, draft: impl FnOnce() -> HistoryEntry) -> Option<HistoryEntry> {
        if let Some(recall) = &mut self.recall {
            recall.at = recall.at.saturating_sub(1);
            return recall.entries.get(recall.at).cloned();
        }
        let entries = SHARED.lock().entries.clone();
        let at = entries.len().checked_sub(1)?;
        let entry = entries.get(at).cloned();
        self.recall = Some(Recall {
            entries,
            at,
            draft: draft(),
        });
        entry
    }

    /// The next newer entry, then the draft.
    pub fn navigate_down(&mut self) -> Option<HistoryEntry> {
        let recall = self.recall.as_mut()?;
        recall.at += 1;
        if let Some(entry) = recall.entries.get(recall.at) {
            return Some(entry.clone());
        }
        self.recall.take().map(|r| r.draft)
    }
}

#[cfg(test)]
mod tests;
