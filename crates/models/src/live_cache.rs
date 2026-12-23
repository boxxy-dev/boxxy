use crate::models::{
    fetch_llamacpp_models, fetch_openai_compatible_models, normalize_llamacpp_base_url,
};
use parking_lot::Mutex;
use std::collections::HashMap;
use std::sync::{Arc, LazyLock};
use std::time::Duration;

const OLLAMA_DISCOVERY_TIMEOUT: Duration = Duration::from_secs(5);
const DEFAULT_OLLAMA_BASE_URL: &str = "http://localhost:11434";

static OLLAMA_HTTP_CLIENT: LazyLock<Result<reqwest::Client, String>> = LazyLock::new(|| {
    reqwest::Client::builder()
        .connect_timeout(OLLAMA_DISCOVERY_TIMEOUT)
        .timeout(OLLAMA_DISCOVERY_TIMEOUT)
        .build()
        .map_err(|e| format!("Failed to build HTTP client: {e}"))
});

fn normalize_ollama_base_url(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    let root = trimmed
        .strip_suffix("/v1")
        .or_else(|| trimmed.strip_suffix("/V1"))
        .unwrap_or(trimmed)
        .trim_end_matches('/');
    if root.is_empty() {
        DEFAULT_OLLAMA_BASE_URL.to_string()
    } else {
        root.to_string()
    }
}

/// Canonical cache key for live model discovery across `Ollama`, `llama.cpp`,
/// and auto-discovering `OpenAI`-compatible endpoints.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum LiveModelSource {
    Ollama {
        url: String,
    },
    LlamaCpp {
        url: String,
        api_key: String,
    },
    OpenAiCompatible {
        provider_name: String,
        base_url: String,
        api_key: String,
    },
}

impl LiveModelSource {
    #[must_use]
    pub fn ollama(raw_url: &str) -> Self {
        Self::Ollama {
            url: normalize_ollama_base_url(raw_url),
        }
    }

    #[must_use]
    pub fn llama_cpp(raw_url: &str, api_key: &str) -> Self {
        Self::LlamaCpp {
            url: normalize_llamacpp_base_url(raw_url),
            api_key: api_key.trim().to_string(),
        }
    }

    #[must_use]
    pub fn openai_compatible(provider_name: &str, base_url: &str, api_key: &str) -> Self {
        Self::OpenAiCompatible {
            provider_name: provider_name.trim().to_string(),
            base_url: base_url.trim().trim_end_matches('/').to_string(),
            api_key: api_key.trim().to_string(),
        }
    }
}

type DiscoveryWaiter = Box<dyn FnOnce(Result<Vec<String>, String>) + Send + 'static>;

#[derive(Default)]
struct CacheEntry {
    fetched: Option<Result<Vec<String>, String>>,
    in_flight: bool,
    generation: u64,
    waiters: Vec<DiscoveryWaiter>,
}

/// Shared thread-safe single-flight model discovery cache scoped to a selector session
/// so concurrent selectors (`Default`, `Character Overrides`, `Dreams`) coalesce into
/// at most **one** HTTP request per active live source.
#[derive(Clone, Default)]
pub struct LiveModelsCache {
    entries: Arc<Mutex<HashMap<LiveModelSource, CacheEntry>>>,
}

impl LiveModelsCache {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns the cached result for `source`, if already fetched.
    #[must_use]
    pub fn get_cached(&self, source: &LiveModelSource) -> Option<Result<Vec<String>, String>> {
        self.entries
            .lock()
            .get(source)
            .and_then(|entry| entry.fetched.clone())
    }

    /// Invalidates a cached live source so the next `fetch` issues a fresh network probe.
    pub fn invalidate(&self, source: &LiveModelSource) {
        let mut map = self.entries.lock();
        if let Some(entry) = map.get_mut(source) {
            entry.fetched = None;
            entry.in_flight = false;
            entry.generation = entry.generation.wrapping_add(1);
        }
    }

    /// Clears all cached live model results.
    pub fn clear(&self) {
        let mut map = self.entries.lock();
        for entry in map.values_mut() {
            entry.fetched = None;
            entry.in_flight = false;
            entry.generation = entry.generation.wrapping_add(1);
        }
    }

    /// Queries `source` (returning immediately if already cached, or coalescing into
    /// the single in-flight background request on the global Tokio runtime).
    pub fn fetch<F>(&self, source: LiveModelSource, cb: F)
    where
        F: FnOnce(Result<Vec<String>, String>) + Send + 'static,
    {
        let cached = {
            let mut map = self.entries.lock();
            let entry = map.entry(source.clone()).or_default();
            if let Some(ref res) = entry.fetched {
                Some(res.clone())
            } else {
                entry.waiters.push(Box::new(cb));
                if !entry.in_flight {
                    entry.in_flight = true;
                    let req_gen = entry.generation;
                    let entries = Arc::clone(&self.entries);
                    let source_bg = source.clone();

                    boxxy_sys_utils::runtime().spawn(async move {
                        let outcome = fetch_live_source(source_bg).await;

                        let waiters = {
                            let mut map = entries.lock();
                            if let Some(slot) = map.get_mut(&source) {
                                if slot.generation == req_gen {
                                    slot.in_flight = false;
                                    slot.fetched = Some(outcome.clone());
                                }
                                std::mem::take(&mut slot.waiters)
                            } else {
                                Vec::new()
                            }
                        };
                        for waiter in waiters {
                            waiter(outcome.clone());
                        }
                    });
                }
                return;
            }
        };

        if let Some(res) = cached {
            cb(res);
        }
    }

    /// Async variant of [`Self::fetch`] that awaits the single-flight discovery outcome.
    pub async fn fetch_async(&self, source: LiveModelSource) -> Result<Vec<String>, String> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.fetch(source, move |res| {
            let _ = tx.send(res);
        });
        rx.await
            .unwrap_or_else(|_| Err("Model discovery waiter dropped".to_string()))
    }
}

async fn fetch_live_source(source: LiveModelSource) -> Result<Vec<String>, String> {
    match source {
        LiveModelSource::Ollama { url } => fetch_ollama_models_checked(&url).await,
        LiveModelSource::LlamaCpp { url, api_key } => fetch_llamacpp_models(&url, &api_key).await,
        LiveModelSource::OpenAiCompatible {
            base_url, api_key, ..
        } => fetch_openai_compatible_models(&base_url, &api_key).await,
    }
}

async fn fetch_ollama_models_checked(base_url: &str) -> Result<Vec<String>, String> {
    let client = OLLAMA_HTTP_CLIENT.as_ref().map_err(Clone::clone)?;

    let endpoint = format!("{}/api/tags", base_url.trim_end_matches('/'));
    let resp = client
        .get(&endpoint)
        .send()
        .await
        .map_err(|e| format!("Failed to reach Ollama at {endpoint}: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!(
            "Ollama returned HTTP {} at {endpoint}",
            resp.status()
        ));
    }
    let json: serde_json::Value = resp
        .json()
        .await
        .map_err(|e| format!("Invalid Ollama /api/tags JSON: {e}"))?;

    let mut fetched = Vec::new();
    if let Some(arr) = json.get("models").and_then(serde_json::Value::as_array) {
        for item in arr {
            if let Some(name) = item
                .get("name")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .filter(|s| !s.is_empty())
            {
                fetched.push(name.to_string());
            }
        }
    }
    Ok(fetched)
}

/// Thin compatibility wrapper around [`LiveModelsCache`] for `GET {ollama_url}/api/tags`.
#[derive(Clone)]
pub struct OllamaTagsCache {
    live_cache: LiveModelsCache,
    url: String,
}

impl OllamaTagsCache {
    #[must_use]
    pub fn new(ollama_url: String) -> Self {
        Self {
            live_cache: LiveModelsCache::new(),
            url: ollama_url,
        }
    }

    #[must_use]
    pub const fn live_cache(&self) -> &LiveModelsCache {
        &self.live_cache
    }

    pub fn with_models<F: FnOnce(Vec<String>) + Send + 'static>(&self, cb: F) {
        let source = LiveModelSource::ollama(&self.url);
        self.live_cache.fetch(source, move |res| {
            cb(res.unwrap_or_default());
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalize_ollama_url_strips_v1_suffix() {
        assert_eq!(
            LiveModelSource::ollama("http://localhost:11434/v1/"),
            LiveModelSource::Ollama {
                url: "http://localhost:11434".to_string()
            }
        );
        assert_eq!(
            LiveModelSource::ollama("   "),
            LiveModelSource::Ollama {
                url: "http://localhost:11434".to_string()
            }
        );
    }

    #[test]
    fn cache_invalidation_and_clear_reset_entries() {
        let cache = LiveModelsCache::new();
        let src = LiveModelSource::ollama("http://127.0.0.1:11434");
        {
            let mut map = cache.entries.lock();
            map.insert(
                src.clone(),
                CacheEntry {
                    fetched: Some(Ok(vec!["qwen3:8b".to_string()])),
                    in_flight: false,
                    generation: 1,
                    waiters: Vec::new(),
                },
            );
        }
        assert_eq!(
            cache.get_cached(&src),
            Some(Ok(vec!["qwen3:8b".to_string()]))
        );
        cache.invalidate(&src);
        assert_eq!(cache.get_cached(&src), None);
    }
}
