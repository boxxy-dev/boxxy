//! Branches a conversation: a copy that ends at one of its answers and goes on in the same pane,
//! while the original stays in the history.

#![forbid(unsafe_code)]

use boxxy_claw_protocol::PersistentClawRow;
use boxxy_db::Db;
use boxxy_db::store::Store;
use boxxy_window::AppWindowState;
use rune::Tx;
use serde_json::{Value, json};
use uuid::Uuid;

use crate::live::LiveSession;
use crate::live_claw::ClawUpdate;
use crate::live_sidebar::SidebarUpdate;

impl LiveSession {
    /// Copies the pane's conversation without its last `later` prompts and their answers.
    pub(crate) fn branch_session(&self, pane_id: &str, session_id: String, later: usize) {
        let (pane_id, updates) = (pane_id.to_string(), self.updates());
        boxxy_sys_utils::runtime().spawn(async move {
            let branch = copy_session(&session_id, later)
                .await
                .map_err(|err| format!("{err:#}"));
            updates.claw(ClawUpdate::Sidebar(SidebarUpdate::Branched {
                pane_id,
                from: session_id,
                branch,
            }));
        });
    }

    pub(crate) fn branched(
        &self,
        pane_id: &str,
        from: &str,
        branch: Result<String, String>,
        tx: &mut Tx,
    ) {
        let branch = match branch {
            Ok(branch) => branch,
            Err(err) => {
                self.notify("Could not branch the conversation".to_string(), Some(err));
                return;
            }
        };
        // The pane may show something else by now. The branch is in the history then.
        if session_in(&self.window.borrow(), pane_id) != Some(from) {
            return;
        }
        self.with_claw_pane(pane_id, tx, |pane| pane.resume_claw_session(&branch, None));
        self.notify(
            "Branched the conversation".to_string(),
            Some("The original is in the history.".to_string()),
        );
    }
}

fn session_in<'a>(win: &'a AppWindowState, pane_id: &str) -> Option<&'a str> {
    win.pane(pane_id)?.claw.as_ref()?.session.id()
}

async fn copy_session(id: &str, later: usize) -> anyhow::Result<String> {
    let db = Db::new().await?;
    let store = Store::new(db.pool());
    let session = store
        .get_session(id)
        .await?
        .ok_or_else(|| anyhow::anyhow!("It has not been saved yet."))?;
    let events = store.get_claw_events(id).await?;
    let (kept, history) = cut(
        &events,
        session.history_json.as_deref().unwrap_or("[]"),
        later,
    );
    let title = session.title.as_deref().unwrap_or_default().trim();
    let title = match title {
        "" => String::new(),
        title if title.ends_with(" (branch)") => title.to_string(),
        title => format!("{title} (branch)"),
    };
    let branch = Uuid::new_v4().to_string();
    store
        .branch_session(id, &branch, &title, &history, kept)
        .await?;
    Ok(branch)
}

fn prompt_of(event: &str) -> Option<String> {
    match serde_json::from_str(event) {
        Ok(PersistentClawRow::User { content, .. }) => Some(content),
        _ => None,
    }
}

/// The events before the last `later` prompts, and what the model remembers of them.
fn cut<'a>(events: &'a [String], history: &str, later: usize) -> (&'a [String], String) {
    if later == 0 {
        return (events, history.to_string());
    }
    let prompts: Vec<(usize, String)> = events
        .iter()
        .enumerate()
        .filter_map(|(at, event)| Some((at, prompt_of(event)?)))
        .collect();
    let removed = &prompts[prompts.len().saturating_sub(later)..];
    let Some((end, first)) = removed.first() else {
        return (events, history.to_string());
    };
    let kept = &events[..*end];
    let same = removed.iter().filter(|(_, text)| text == first).count();
    let history = cut_history(history, first, same).unwrap_or_else(|| history_from(kept));
    (kept, history)
}

/// The history before the `nth` last message that has `prompt` in it. `None` if it is not there,
/// as when older messages were summed up.
fn cut_history(history: &str, prompt: &str, nth: usize) -> Option<String> {
    let prompt = prompt.trim();
    if prompt.is_empty() {
        return None;
    }
    let mut messages: Vec<Value> = serde_json::from_str(history).ok()?;
    let says = |message: &Value| {
        message["role"] == "user"
            && message["content"].as_array().is_some_and(|parts| {
                parts.iter().any(|part| {
                    part["type"] == "text"
                        && part["text"].as_str().is_some_and(|t| t.contains(prompt))
                })
            })
    };
    let found = messages.iter().enumerate().rev().filter(|(_, m)| says(m));
    let (at, _) = found.take(nth).last()?;
    messages.truncate(at);
    serde_json::to_string(&messages).ok()
}

/// A history of only what was said.
fn history_from(events: &[String]) -> String {
    let mut messages: Vec<(&str, String)> = Vec::new();
    for event in events {
        let (role, text) = match serde_json::from_str(event) {
            Ok(PersistentClawRow::User { content, .. }) => ("user", content),
            Ok(PersistentClawRow::Diagnosis { content, .. }) => ("assistant", content),
            _ => continue,
        };
        if text.trim().is_empty() {
            continue;
        }
        match messages.last_mut() {
            Some((last, said)) if *last == role => {
                said.push_str("\n\n");
                said.push_str(&text);
            }
            _ => messages.push((role, text)),
        }
    }
    let messages: Vec<Value> = messages
        .into_iter()
        .map(|(role, text)| json!({"role": role, "content": [{"type": "text", "text": text}]}))
        .collect();
    Value::from(messages).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn events() -> Vec<String> {
        let user = |text: &str| json!({"User": {"pane_id": "p", "content": text}}).to_string();
        let agent = |text: &str| {
            json!({"Diagnosis": {"pane_id": "p", "agent_name": null, "character_id": null,
                "content": text, "usage": null}})
            .to_string()
        };
        vec![
            user("One"),
            agent("First"),
            user("Again"),
            agent("Second"),
            user("Again"),
            agent("Third"),
        ]
    }

    #[test]
    fn a_branch_ends_before_the_next_prompt() {
        let events = events();
        let message = |role: &str, text: &str| json!({"role": role, "content": [{"type": "text", "text": text}]});
        let history = Value::from(vec![
            message("user", "[context]\nOne"),
            message("assistant", "First"),
            message("user", "[context]\nAgain"),
            message("assistant", "Second"),
            message("user", "[context]\nAgain"),
            message("assistant", "Third"),
        ])
        .to_string();
        for (later, kept) in [(0, 6), (1, 4), (2, 2)] {
            let (rows, history) = cut(&events, &history, later);
            let messages: Vec<Value> = serde_json::from_str(&history).expect("history");
            assert_eq!((rows.len(), messages.len()), (kept, kept), "{later}");
        }
    }

    #[test]
    fn what_was_summed_up_is_taken_from_the_messages() {
        let events = events();
        let (rows, history) = cut(&events, "[]", 1);
        assert_eq!(rows.len(), 4);
        let messages: Vec<Value> = serde_json::from_str(&history).expect("history");
        assert_eq!(messages.len(), 4);
        assert_eq!(messages[3]["content"][0]["text"], "Second");
    }
}
