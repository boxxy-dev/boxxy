//! Shared Dreams/Memory model health classifier and daemon-reporter hook.
//!
//! Centralizes non-transient failure detection across all callers of `effective_memory_model()`
//! (Turn-1 session title generation, batch memory flush, wake summarization, and the Ghost-Mode
//! Dream Cycle) so `boxxy-agent` can surface an edge-triggered toast notification (`Select Models`)
//! via `NotificationHub` without coupling `boxxy-claw` to D-Bus or GTK.

use std::sync::{Arc, LazyLock, RwLock};

/// Stable `DaemonNotification.dedup_key` shared by all Dreams model failure paths.
pub const DREAM_CONFIG_FAULT_KEY: &str = "dreaming:config-fault";

/// Health transition reported whenever a Dreams/Memory model call fails or recovers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DreamsModelHealthEvent {
    Failed { summary: String },
    Healthy,
}

type HealthReporter = Arc<dyn Fn(DreamsModelHealthEvent) + Send + Sync>;

static REPORTER: LazyLock<RwLock<Option<HealthReporter>>> = LazyLock::new(|| RwLock::new(None));

/// Registers (or clears) the process-wide Dreams model health reporter.
/// `boxxy-agent` installs this once at daemon startup to bridge into `NotificationHub`.
pub fn set_dreams_model_health_reporter(reporter: Option<HealthReporter>) {
    if let Ok(mut guard) = REPORTER.write() {
        *guard = reporter;
    }
}

/// Classifies non-transient credential, billing, authorization, endpoint, or invalid-model
/// failures for the configured Dreams model while ignoring transient network blips, rate
/// limits (`429`), upstream `5xx` outages, and JSON parse retries.
#[must_use]
pub fn classify_dreams_model_error(err_msg: &str) -> Option<String> {
    let lower = err_msg.to_ascii_lowercase();
    if lower.contains("429")
        || lower.contains("rate limit")
        || lower.contains("timed out")
        || lower.contains("timeout")
        || lower.contains("json parse")
        || lower.contains("connection reset")
        || lower.contains("502")
        || lower.contains("503")
        || lower.contains("504")
        || lower.contains("temporarily unavailable")
        || lower.contains("overloaded")
    {
        return None;
    }

    if lower.contains("401")
        || lower.contains("unauthorized")
        || lower.contains("invalid api key")
        || lower.contains("api key not valid")
        || lower.contains("invalid_api_key")
        || lower.contains("authentication")
        || lower.contains("missing api key")
        || lower.contains("api key is missing")
    {
        return Some(
            "Authentication failed for the configured Dreams model. Check your API key or model selection."
                .to_string(),
        );
    }

    if lower.contains("402")
        || lower.contains("insufficient credits")
        || lower.contains("insufficient_quota")
        || lower.contains("payment required")
    {
        return Some(
            "Insufficient credits or quota for the configured Dreams model. Check billing or select another model."
                .to_string(),
        );
    }

    if lower.contains("403") || lower.contains("permission_denied") || lower.contains("forbidden") {
        return Some(
            "Access denied (403) for the configured Dreams model. Check permissions or select another model."
                .to_string(),
        );
    }

    if lower.contains("model_not_found")
        || lower.contains("model not found")
        || lower.contains("not a valid model")
        || lower.contains("invalid model")
        || lower.contains("unknown model")
        || lower.contains("does not exist")
        || lower.contains("no endpoints found")
        || lower.contains("no ai model selected")
        || lower.contains("no model configured")
        || lower.contains("404")
        || lower.contains("400")
        || lower.contains("bad request")
    {
        return Some(
            "The configured Dreams model is invalid or unavailable. Select a valid Dreams model."
                .to_string(),
        );
    }

    if lower.contains("connection refused") {
        return Some(
            "Could not reach the configured Dreams model endpoint. Ensure the server is running or select another model."
                .to_string(),
        );
    }

    None
}

/// Logs a Dreams model failure and emits a [`DreamsModelHealthEvent::Failed`] notification
/// when the error indicates a non-transient configuration, credential, or model fault.
pub fn report_dreams_model_failure(context: &str, err_msg: &str) {
    log::warn!("Dreams model failed ({context}): {err_msg}");
    let Some(summary) = classify_dreams_model_error(err_msg) else {
        return;
    };
    let reporter = REPORTER.read().ok().and_then(|g| g.clone());
    if let Some(cb) = reporter {
        cb(DreamsModelHealthEvent::Failed { summary });
    }
}

/// Clears any latched Dreams model fault after a Dreams model call succeeds.
pub fn report_dreams_model_success() {
    let reporter = REPORTER.read().ok().and_then(|g| g.clone());
    if let Some(cb) = reporter {
        cb(DreamsModelHealthEvent::Healthy);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Mutex;

    #[test]
    fn classifies_permanent_vs_transient_dreams_errors() {
        assert!(classify_dreams_model_error("HTTP 401 Unauthorized: invalid_api_key").is_some());
        assert!(
            classify_dreams_model_error("402 Payment Required: insufficient credits").is_some()
        );
        assert!(classify_dreams_model_error("403 Forbidden: permission_denied").is_some());
        assert!(classify_dreams_model_error("Error: model_not_found").is_some());
        assert!(
            classify_dreams_model_error(
                "HTTP 400 Bad Request: vendor/model@bad is not a valid model ID"
            )
            .is_some()
        );
        assert!(classify_dreams_model_error("HTTP 404 No endpoints found for slug").is_some());
        assert!(classify_dreams_model_error("No AI model selected.").is_some());
        assert!(classify_dreams_model_error("tcp connect error: Connection refused").is_some());

        // Transient blips must not trigger persistent config-fault toasts.
        assert!(classify_dreams_model_error("HTTP 429 rate limit exceeded").is_none());
        assert!(classify_dreams_model_error("request timed out after 30s").is_none());
        assert!(classify_dreams_model_error("HTTP 503 Service Temporarily Unavailable").is_none());
        assert!(classify_dreams_model_error("JSON parse error: expected object").is_none());
    }

    #[test]
    fn reporter_receives_failure_and_recovery_events() {
        let events: Arc<Mutex<Vec<DreamsModelHealthEvent>>> = Arc::new(Mutex::new(Vec::new()));
        let sink = events.clone();
        set_dreams_model_health_reporter(Some(Arc::new(move |ev| {
            sink.lock().unwrap().push(ev);
        })));

        report_dreams_model_failure("session title", "HTTP 400: model is not a valid model ID");
        report_dreams_model_failure("session title", "HTTP 429 rate limit exceeded");
        report_dreams_model_success();

        set_dreams_model_health_reporter(None);

        let recorded = events.lock().unwrap();
        assert_eq!(recorded.len(), 2);
        assert!(matches!(recorded[0], DreamsModelHealthEvent::Failed { .. }));
        assert_eq!(recorded[1], DreamsModelHealthEvent::Healthy);
    }
}
