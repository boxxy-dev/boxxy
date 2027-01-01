//! `OpenCode` Web Search, billed to the workspace of an `OpenCode` key, and whether that workspace
//! has it turned on.

use crate::search::{
    SearchDepth, SearchError, SearchOptions, SearchProvider, SearchResponse, SearchResult,
};
use parking_lot::Mutex;
use reqwest::StatusCode;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

const SEARCH_URL: &str = "https://opencode.ai/console/api/websearch";
const MAX_QUERY_CHARS: usize = 500;
/// A result can carry 16,000 characters, far more than an answer needs.
const BASIC_CONTENT_CHARS: usize = 2_000;
const ADVANCED_CONTENT_CHARS: usize = 6_000;

const CHECK_TIMEOUT: Duration = Duration::from_secs(3);
const RECHECK_AFTER: Duration = Duration::from_mins(5);
const RETRY_AFTER: Duration = Duration::from_mins(1);

static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
    reqwest::Client::builder()
        .user_agent(concat!("Boxxy-Claw/", env!("CARGO_PKG_VERSION")))
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(25))
        .build()
        .expect("Failed to initialize shared OpenCode search HTTP client")
});

#[derive(Clone, Copy)]
struct Known {
    enabled: bool,
    check_again: Instant,
}

/// What is known about each key.
static KNOWN: LazyLock<Mutex<HashMap<String, Known>>> = LazyLock::new(Mutex::default);
static REVISION: AtomicU64 = AtomicU64::new(0);

/// Whether the workspace of `key` had web search turned on when it was last checked.
#[must_use]
pub fn opencode_search_enabled(key: &str) -> bool {
    KNOWN.lock().get(key.trim()).is_some_and(|k| k.enabled)
}

/// Goes up whenever an answer of [`opencode_search_enabled`] changes.
#[must_use]
pub fn opencode_search_revision() -> u64 {
    REVISION.load(Ordering::Acquire)
}

/// Asks `OpenCode` whether the workspace of `key` has web search turned on, which costs nothing.
///
/// Waits only the first time. Later calls return what is known and renew it in the background.
pub async fn check_opencode_search(key: &str) -> bool {
    let key = key.trim();
    if key.is_empty() {
        return false;
    }
    let now = Instant::now();
    let stale = {
        let mut known = KNOWN.lock();
        match known.get_mut(key) {
            Some(k) if now < k.check_again => return k.enabled,
            Some(k) => {
                // Only one caller renews it.
                k.check_again = now + RETRY_AFTER;
                Some(k.enabled)
            }
            None => None,
        }
    };
    if let Some(enabled) = stale {
        let key = key.to_string();
        boxxy_sys_utils::runtime().spawn(async move {
            remember(&key, ask(SEARCH_URL, &key).await);
        });
        return enabled;
    }
    remember(key, ask(SEARCH_URL, key).await)
}

/// Stores an answer. Without one, the last answer stays and the next try comes sooner.
fn remember(key: &str, answer: Option<bool>) -> bool {
    let mut known = KNOWN.lock();
    let before = known.get(key).is_some_and(|k| k.enabled);
    let enabled = answer.unwrap_or(before);
    let wait = if answer.is_some() {
        RECHECK_AFTER
    } else {
        RETRY_AFTER
    };
    known.insert(
        key.to_string(),
        Known {
            enabled,
            check_again: Instant::now() + wait,
        },
    );
    if enabled != before {
        REVISION.fetch_add(1, Ordering::AcqRel);
    }
    enabled
}

async fn ask(url: &str, key: &str) -> Option<bool> {
    let response = CLIENT
        .get(format!("{url}/provider"))
        .bearer_auth(key)
        .timeout(CHECK_TIMEOUT)
        .send()
        .await
        .inspect_err(|e| log::debug!("OpenCode search check failed: {e}"))
        .ok()?;
    match response.status() {
        status if status.is_success() => Some(true),
        StatusCode::UNAUTHORIZED
        | StatusCode::FORBIDDEN
        | StatusCode::NOT_FOUND
        | StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS => Some(false),
        _ => None,
    }
}

pub struct OpenCodeSearchProvider {
    api_key: String,
    url: String,
}

impl OpenCodeSearchProvider {
    pub const NAME: &'static str = "OpenCode";

    #[must_use]
    pub fn new(api_key: String) -> Self {
        Self {
            api_key,
            url: SEARCH_URL.to_string(),
        }
    }
}

#[derive(Serialize)]
struct Request<'a> {
    query: &'a str,
}

#[derive(Deserialize)]
struct Response {
    results: Vec<Found>,
}

#[derive(Deserialize)]
struct Found {
    url: String,
    title: Option<String>,
    content: Option<String>,
}

fn clip(text: &str, max_chars: usize) -> &str {
    text.char_indices()
        .nth(max_chars)
        .map_or(text, |(end, _)| &text[..end])
}

fn explain(status: StatusCode) -> String {
    match status {
        StatusCode::UNAUTHORIZED => "The OpenCode API key is not valid.".to_string(),
        StatusCode::PAYMENT_REQUIRED => "The OpenCode workspace cannot pay for this search. Its balance and budgets are under Billing in the OpenCode Console.".to_string(),
        StatusCode::FORBIDDEN => "The OpenCode API key may not search. It needs the permission Models › Request.".to_string(),
        StatusCode::NOT_FOUND => "Web search is off for the OpenCode workspace. An owner or admin can turn it on in the OpenCode Console under Settings › Workspace.".to_string(),
        StatusCode::TOO_MANY_REQUESTS => "Too many searches at once. Wait a moment before searching again.".to_string(),
        StatusCode::UNAVAILABLE_FOR_LEGAL_REASONS => "OpenCode web search is not available in this region.".to_string(),
        _ => format!("OpenCode web search failed: HTTP {status}"),
    }
}

#[async_trait::async_trait]
impl SearchProvider for OpenCodeSearchProvider {
    fn name(&self) -> &'static str {
        Self::NAME
    }

    /// Never retries, because every search that succeeds is billed.
    async fn search(
        &self,
        query: &str,
        options: SearchOptions,
    ) -> Result<SearchResponse, SearchError> {
        let query = clip(query.trim(), MAX_QUERY_CHARS).trim_end();
        let response = CLIENT
            .post(&self.url)
            .bearer_auth(self.api_key.trim())
            .json(&Request { query })
            .send()
            .await
            .map_err(|e| SearchError::NetworkError(e.to_string()))?;

        let status = response.status();
        if !status.is_success() {
            return Err(SearchError::ApiError(explain(status)));
        }
        let response: Response = response
            .json()
            .await
            .map_err(|e| SearchError::ApiError(format!("Failed to parse JSON: {e}")))?;

        let max_chars = match options.search_depth {
            SearchDepth::Basic => BASIC_CONTENT_CHARS,
            SearchDepth::Advanced => ADVANCED_CONTENT_CHARS,
        };
        Ok(SearchResponse {
            query: query.to_string(),
            answer: None,
            results: response
                .results
                .into_iter()
                .take(options.max_results)
                .map(|found| SearchResult {
                    title: found.title.unwrap_or_else(|| found.url.clone()),
                    content: clip(found.content.as_deref().unwrap_or_default(), max_chars)
                        .to_string(),
                    url: found.url,
                    raw_content: None,
                    score: 0.0,
                })
                .collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    use tokio::net::TcpListener;

    /// Answers one request and returns what was sent.
    async fn serve(status: &str, body: String) -> (String, tokio::task::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}/websearch", listener.local_addr().unwrap());
        let head = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
            body.len()
        );
        let server = tokio::spawn(async move {
            let (mut socket, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            let mut chunk = [0_u8; 4096];
            loop {
                let n = socket.read(&mut chunk).await.unwrap();
                request.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&request);
                let done = text.split_once("\r\n\r\n").is_some_and(|(head, body)| {
                    head.starts_with("GET")
                        || serde_json::from_str::<serde_json::Value>(body).is_ok()
                });
                if done || n == 0 {
                    break;
                }
            }
            socket.write_all(head.as_bytes()).await.unwrap();
            socket.write_all(body.as_bytes()).await.unwrap();
            String::from_utf8(request).unwrap()
        });
        (url, server)
    }

    fn provider(url: String) -> OpenCodeSearchProvider {
        OpenCodeSearchProvider {
            api_key: "oc_sk_test".to_string(),
            url,
        }
    }

    #[tokio::test]
    async fn sends_a_short_query_and_clips_long_results() {
        let body = serde_json::json!({
            "providerID": "opencode",
            "results": [
                { "url": "https://example.com/a", "title": "A", "content": "é".repeat(16_000) },
                { "url": "https://example.com/b" },
                { "url": "https://example.com/c", "title": "C" }
            ]
        });
        let (url, server) = serve("200 OK", body.to_string()).await;
        let options = SearchOptions {
            max_results: 2,
            ..SearchOptions::default()
        };
        let found = provider(url)
            .search(&"é".repeat(600), options)
            .await
            .unwrap();

        assert_eq!(found.results.len(), 2);
        assert_eq!(
            found.results[0].content.chars().count(),
            BASIC_CONTENT_CHARS
        );
        assert_eq!(found.results[1].title, "https://example.com/b");
        let request = server.await.unwrap();
        let (head, body) = request.split_once("\r\n\r\n").unwrap();
        assert!(head.contains("Bearer oc_sk_test"), "{head}");
        let body: serde_json::Value = serde_json::from_str(body).unwrap();
        assert_eq!(body, serde_json::json!({ "query": "é".repeat(500) }));
    }

    #[tokio::test]
    async fn says_why_a_search_was_refused() {
        for (status, reason) in [
            ("404 Not Found", "Settings › Workspace"),
            ("402 Payment Required", "Billing"),
        ] {
            let (url, _server) = serve(status, String::new()).await;
            let error = provider(url)
                .search("rust", SearchOptions::default())
                .await
                .unwrap_err();
            assert!(error.to_string().contains(reason), "{error}");
        }
    }

    #[tokio::test]
    async fn asks_whether_the_workspace_may_search() {
        for (status, answer) in [
            ("200 OK", Some(true)),
            ("404 Not Found", Some(false)),
            ("503 Service Unavailable", None),
        ] {
            let (url, server) = serve(status, "[]".to_string()).await;
            assert_eq!(ask(&url, "oc_sk_test").await, answer, "{status}");
            let request = server.await.unwrap();
            assert!(request.starts_with("GET /websearch/provider "), "{request}");
        }
    }

    #[tokio::test]
    async fn keeps_the_last_answer_while_opencode_cannot_be_asked() {
        let key = "oc_sk_remembered";
        assert!(!opencode_search_enabled(key));
        let before = opencode_search_revision();
        assert!(remember(key, Some(true)));
        assert!(opencode_search_revision() > before);
        assert!(remember(key, None));
        assert!(opencode_search_enabled(key));
        assert!(check_opencode_search(&format!(" {key} ")).await);
        assert!(!remember(key, Some(false)));
        assert!(!check_opencode_search("  ").await);
    }
}
