//! Reads the event stream of a model turn for everything that shows a reply while it is written.

use crate::error::provider_failure;
use futures_util::{Stream, StreamExt as _};
use rig::agent::{MultiTurnStreamItem, PromptResponse};
use rig::completion::PromptError;
use rig::message::AssistantContent;
use rig::streaming::{Item, PartKind, StreamEvent};
use std::collections::HashMap;
use std::time::{Duration, Instant};

const TEXT_INTERVAL: Duration = Duration::from_millis(45);

/// What changed in a reply that is being written.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReplyUpdate<'a> {
    /// A reasoning block began.
    ReasoningStarted,
    /// The whole text so far of the reasoning block that grew.
    Reasoning(&'a str),
    /// A reasoning block is complete.
    ReasoningDone { text: &'a str, duration_ms: u64 },
    /// The whole answer so far, at most every 45 ms and once more at the end. It is empty when
    /// the model starts over and text that was already reported no longer counts.
    Text(&'a str),
}

struct ReasoningPart {
    started: Instant,
    text: String,
}

/// Reads `stream` to its end, reports what changes to `on_update` and returns the final response.
///
/// # Errors
/// Returns the stream's own error, or a [`PromptError`] when it ends without a final response.
#[expect(
    clippy::result_large_err,
    reason = "PromptError is Rig's canonical error type returned across async turn boundaries"
)]
pub async fn read_reply<S, F>(
    mut stream: S,
    mut on_update: F,
) -> Result<PromptResponse, PromptError>
where
    S: Stream<Item = Result<MultiTurnStreamItem, PromptError>> + Send + Unpin,
    F: FnMut(ReplyUpdate<'_>) + Send,
{
    let mut reasoning: HashMap<usize, ReasoningPart> = HashMap::new();
    let mut text = String::new();
    let mut reported_len = 0;
    let mut last_report: Option<Instant> = None;
    let mut response = None;

    while let Some(item) = stream.next().await {
        match item.inspect_err(log_debug_error)? {
            MultiTurnStreamItem::StreamAssistantItem(Item::Event(event)) => match event {
                StreamEvent::Start {
                    part,
                    kind: PartKind::Reasoning,
                    ..
                } => {
                    reasoning.insert(part.index(), start_reasoning(&mut on_update));
                }
                StreamEvent::Reasoning { part, text } => {
                    // Some providers send reasoning without a start event.
                    let block = reasoning
                        .entry(part.index())
                        .or_insert_with(|| start_reasoning(&mut on_update));
                    block.text.push_str(&text);
                    on_update(ReplyUpdate::Reasoning(&block.text));
                }
                StreamEvent::End {
                    part,
                    content: AssistantContent::Reasoning(done),
                } => {
                    let duration_ms = reasoning.remove(&part.index()).map_or(0, |block| {
                        u64::try_from(block.started.elapsed().as_millis()).unwrap_or(u64::MAX)
                    });
                    on_update(ReplyUpdate::ReasoningDone {
                        text: &done.text,
                        duration_ms,
                    });
                }
                StreamEvent::Text { text: delta, .. } => {
                    text.push_str(&delta);
                    if last_report.is_none_or(|at| at.elapsed() >= TEXT_INTERVAL) {
                        last_report = Some(Instant::now());
                        reported_len = text.len();
                        on_update(ReplyUpdate::Text(&text));
                    }
                }
                _ => {}
            },
            MultiTurnStreamItem::ModelTurnRetried { .. } => {
                reasoning.clear();
                text.clear();
                if reported_len > 0 {
                    reported_len = 0;
                    on_update(ReplyUpdate::Text(""));
                }
            }
            MultiTurnStreamItem::FinalResponse(res) => response = Some(res),
            _ => {}
        }
    }

    let response = response
        .ok_or_else(|| provider_failure("Model stream ended before FinalResponse"))
        .inspect_err(log_debug_error)?;
    if text.len() > reported_len {
        on_update(ReplyUpdate::Text(&text));
    }
    Ok(response)
}

fn start_reasoning(on_update: &mut impl FnMut(ReplyUpdate<'_>)) -> ReasoningPart {
    on_update(ReplyUpdate::ReasoningStarted);
    ReasoningPart {
        started: Instant::now(),
        text: String::new(),
    }
}

pub(crate) fn log_debug_error(err: &PromptError) {
    if boxxy_sys_utils::env::debug_context() {
        log::info!(
            target: "model-context",
            "\n=== MODEL ERROR ===\n{err:?}\n===================\n"
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rig::message::Reasoning;
    use rig::streaming::Part;

    fn event(event: StreamEvent) -> MultiTurnStreamItem {
        MultiTurnStreamItem::StreamAssistantItem(Item::Event(event))
    }

    fn text(text: &str) -> MultiTurnStreamItem {
        event(StreamEvent::Text {
            part: Part::new(1),
            text: text.into(),
        })
    }

    fn final_response() -> MultiTurnStreamItem {
        MultiTurnStreamItem::FinalResponse(
            serde_json::from_value(serde_json::json!({
                "content": [{ "type": "text", "text": "Done" }],
                "usage": {},
                "completion_calls": [],
                "messages": []
            }))
            .expect("valid PromptResponse fixture"),
        )
    }

    async fn read(items: Vec<MultiTurnStreamItem>) -> (Vec<String>, bool) {
        let mut updates = Vec::new();
        let stream = futures_util::stream::iter(items.into_iter().map(Ok));
        let result = read_reply(stream, |update| {
            updates.push(match update {
                ReplyUpdate::ReasoningStarted => "started".to_owned(),
                ReplyUpdate::Reasoning(text) => format!("reasoning {text}"),
                ReplyUpdate::ReasoningDone { text, .. } => format!("done {text}"),
                ReplyUpdate::Text(text) => format!("text {text}"),
            });
        })
        .await;
        (updates, result.is_ok())
    }

    #[tokio::test]
    async fn reports_reasoning_without_a_start_event_and_flushes_the_last_text() {
        let part = Part::new(0);
        let reasoning = |text: &str| {
            event(StreamEvent::Reasoning {
                part,
                text: text.into(),
            })
        };
        let (updates, ok) = read(vec![
            reasoning("Look "),
            reasoning("first"),
            event(StreamEvent::End {
                part,
                content: AssistantContent::Reasoning(Reasoning::new("Look first")),
            }),
            text("Hello "),
            text("world"),
            final_response(),
        ])
        .await;
        assert!(ok);
        assert_eq!(
            updates,
            [
                "started",
                "reasoning Look ",
                "reasoning Look first",
                "done Look first",
                "text Hello ",
                "text Hello world",
            ]
        );
    }

    #[tokio::test]
    async fn takes_reported_text_back_when_the_model_starts_over() {
        let retried = || MultiTurnStreamItem::ModelTurnRetried { turn: 1 };
        let (updates, ok) = read(vec![
            retried(),
            text("Wrong"),
            retried(),
            text("Right"),
            final_response(),
        ])
        .await;
        assert!(ok);
        assert_eq!(updates, ["text Wrong", "text ", "text Right"]);
    }

    #[tokio::test]
    async fn fails_when_the_stream_ends_without_a_final_response() {
        let (updates, ok) = read(vec![text("Half")]).await;
        assert!(!ok);
        assert_eq!(updates, ["text Half"]);
    }
}
