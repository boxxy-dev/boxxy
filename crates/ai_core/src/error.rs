//! Readable text for failed model calls.
//!
//! Rig's own error text names only the kind of failure and the HTTP status, so that replies do not
//! end up in logs. What the provider said is in the preserved reply, which is read here for
//! messages shown to the user and for recognizing errors.

use rig::completion::PromptError;
use rig::error::{ErrorReport, ProviderError};
use serde_json::Value;
use std::borrow::Cow;

const MAX_DETAIL_CHARS: usize = 1_000;

/// A failure Boxxy itself found in a model call, with `message` as its text.
#[must_use]
pub fn provider_failure(message: &str) -> PromptError {
    PromptError::Provider(ProviderError::provider(std::io::Error::other(
        message.to_owned(),
    )))
}

/// The structured report of a failed turn, or `None` when no model call failed (such as a reached
/// turn limit).
#[must_use]
pub fn prompt_error_report(err: &PromptError) -> Option<Cow<'_, ErrorReport>> {
    match err {
        PromptError::Provider(provider) => Some(Cow::Owned(provider.report())),
        PromptError::Report(report) => Some(Cow::Borrowed(report)),
        _ => None,
    }
}

/// What the provider said about the failure, or rig's description when it left no reply.
#[must_use]
pub fn describe_error_report(report: &ErrorReport) -> String {
    let Some(detail) = report.provider_response_body().and_then(reply_detail) else {
        return match report.source_chain.last() {
            Some(cause) if !report.message.contains(cause.as_str()) => {
                format!("{}: {cause}", report.message)
            }
            _ => report.message.clone(),
        };
    };
    report.http_status.map_or_else(
        || detail.clone(),
        |status| format!("HTTP {status}: {detail}"),
    )
}

/// [`describe_error_report`] for a failed turn.
#[must_use]
pub fn describe_prompt_error(err: &PromptError) -> String {
    prompt_error_report(err).map_or_else(|| err.to_string(), |r| describe_error_report(&r))
}

/// [`describe_error_report`] for a provider call outside a turn.
#[must_use]
pub fn describe_provider_error(err: &ProviderError) -> String {
    describe_error_report(&err.report())
}

/// The message in a provider's error reply, or the reply itself when it has another shape.
fn reply_detail(body: &str) -> Option<String> {
    let json = serde_json::from_str::<Value>(body).ok();
    let message = json.as_ref().and_then(|json| {
        [
            "/error/message",
            "/message",
            "/error",
            "/detail",
            "/0/error/message",
        ]
        .iter()
        .find_map(|path| json.pointer(path)?.as_str())
    });
    let text = message.unwrap_or(body).trim();
    (!text.is_empty()).then(|| text.chars().take(MAX_DETAIL_CHARS).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use rig::http_client::StatusCode;

    #[test]
    fn describes_what_the_provider_said() {
        let describe = |body: &str| {
            describe_provider_error(&ProviderError::from_http_response(
                StatusCode::BAD_REQUEST,
                body,
            ))
        };
        assert_eq!(
            describe(r#"{"error":{"message":"gemma2 does not support tools","code":400}}"#),
            "HTTP 400: gemma2 does not support tools"
        );
        assert_eq!(
            describe(r#"{"error":"model not found"}"#),
            "HTTP 400: model not found"
        );
        assert_eq!(describe("upstream is down"), "HTTP 400: upstream is down");
        assert!(describe("").contains("400"));
        assert!(describe(&"x".repeat(5_000)).len() < 1_100);
    }

    #[test]
    fn keeps_boxxys_own_message() {
        assert!(
            describe_prompt_error(&provider_failure("No AI model selected"))
                .contains("No AI model selected")
        );
    }

    #[tokio::test]
    async fn names_the_cause_of_a_failed_connection() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        drop(listener);
        let model = rig::providers::openai::OpenAIConfig::new("synthetic")
            .with_base_url(format!("http://{addr}/v1"))
            .client()
            .chat("synthetic");
        let err = rig::agent::AgentBuilder::new(model)
            .build()
            .prompt("hi")
            .await
            .unwrap_err();
        let text = describe_prompt_error(&err);
        assert!(text.to_lowercase().contains("connection refused"), "{text}");
    }
}
