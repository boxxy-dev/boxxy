//! Unified AI credential container and zero-allocation key/endpoint resolution.

use boxxy_model_selection::{OpenAiCompatibleEndpoint, normalize_llamacpp_base_url};
use boxxy_sys_utils::env::PROVIDER_ENV_KEY_MAP;
use std::borrow::Cow;
use std::collections::HashMap;

/// Unified credential payload carrying provider API keys, the Ollama and `llama.cpp` base URLs,
/// and user-configured OpenAI-compatible endpoints.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct AiCredentials {
    pub api_keys: HashMap<String, String>,
    pub ollama_url: String,
    pub llama_cpp_url: String,
    pub openai_compatible_endpoints: Vec<OpenAiCompatibleEndpoint>,
}

impl AiCredentials {
    #[must_use]
    pub const fn new(api_keys: HashMap<String, String>, ollama_url: String) -> Self {
        Self {
            api_keys,
            ollama_url,
            llama_cpp_url: String::new(),
            openai_compatible_endpoints: Vec::new(),
        }
    }

    #[must_use]
    pub fn with_llama_cpp_url(mut self, url: String) -> Self {
        self.llama_cpp_url = url;
        self
    }

    #[must_use]
    pub fn with_custom_endpoints(mut self, endpoints: Vec<OpenAiCompatibleEndpoint>) -> Self {
        self.openai_compatible_endpoints = endpoints;
        self
    }

    /// Resolves the trimmed API key for a built-in provider without allocating when
    /// present in `self.api_keys`.
    ///
    /// Falls back to `PROVIDER_ENV_KEY_MAP` environment variables when `self.api_keys`
    /// has no non-empty entry.
    #[must_use]
    pub(super) fn resolve_api_key<'a>(&'a self, provider_name: &str) -> Cow<'a, str> {
        if let Some(trimmed) = self
            .api_keys
            .get(provider_name)
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            return Cow::Borrowed(trimmed);
        }

        for &(env_var, mapped_provider) in PROVIDER_ENV_KEY_MAP {
            if mapped_provider == provider_name
                && let Ok(val) = std::env::var(env_var)
            {
                let trimmed = val.trim();
                if !trimmed.is_empty() {
                    return Cow::Owned(trimmed.to_owned());
                }
            }
        }

        Cow::Borrowed("")
    }

    /// Looks up a configured [`OpenAiCompatibleEndpoint`] by trimmed provider name.
    #[must_use]
    pub(super) fn find_custom_endpoint(
        &self,
        provider_name: &str,
    ) -> Option<&OpenAiCompatibleEndpoint> {
        let target = provider_name.trim();
        self.openai_compatible_endpoints
            .iter()
            .find(|ep| ep.name.trim() == target)
    }

    /// Resolves the trimmed API key for a custom `OpenAI`-compatible endpoint.
    ///
    /// Consults `self.api_keys`, then `endpoint.api_key_env`. Returns `""` when no key is
    /// configured on an unauthenticated endpoint (`requires_api_key == false`) so
    /// `Auth::OptionalBearer` omits the `Authorization` header altogether.
    #[must_use]
    pub(super) fn resolve_custom_api_key<'a>(
        &'a self,
        provider_name: &str,
        endpoint: Option<&OpenAiCompatibleEndpoint>,
    ) -> Cow<'a, str> {
        let target = provider_name.trim();
        if let Some(trimmed) = self
            .api_keys
            .get(provider_name)
            .or_else(|| {
                self.api_keys
                    .iter()
                    .find_map(|(k, v)| (k.trim() == target).then_some(v))
            })
            .map(|s| s.trim())
            .filter(|s| !s.is_empty())
        {
            return Cow::Borrowed(trimmed);
        }

        if let Some(env_var) = endpoint
            .and_then(|e| e.api_key_env.as_deref())
            .map(str::trim)
            .filter(|v| !v.is_empty())
            && let Ok(val) = std::env::var(env_var)
        {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Cow::Owned(trimmed.to_owned());
            }
        }

        if endpoint.is_some_and(|e| !e.requires_api_key) {
            Cow::Borrowed("")
        } else {
            Cow::Borrowed("not-needed")
        }
    }

    /// Returns the normalized `llama.cpp` (`llama-server`) base URL, checking
    /// `self.llama_cpp_url`, then `LLAMACPP_API_BASE_URL`, and defaulting to
    /// `http://localhost:8080/v1` (with `/v1` normalization).
    #[must_use]
    pub(super) fn effective_llama_cpp_url(&self) -> String {
        if !self.llama_cpp_url.trim().is_empty() {
            normalize_llamacpp_base_url(&self.llama_cpp_url)
        } else if let Some(env_url) = boxxy_sys_utils::env::llamacpp_api_base_url() {
            normalize_llamacpp_base_url(&env_url)
        } else {
            normalize_llamacpp_base_url("")
        }
    }

    /// Returns the normalized Ollama base URL if configured and non-empty.
    ///
    /// Strips trailing slashes and any optional trailing `/v1` suffix so user-pasted
    /// OpenAI-style URLs never hit `/v1/api/chat` on native `OllamaConfig`, and returns
    /// `None` when empty so `OllamaConfig::new()` preserves its built-in
    /// `http://localhost:11434` default.
    #[must_use]
    pub(super) fn effective_ollama_url(&self) -> Option<&str> {
        let trimmed = self.ollama_url.trim().trim_end_matches('/');
        let root = trimmed
            .strip_suffix("/v1")
            .or_else(|| trimmed.strip_suffix("/V1"))
            .unwrap_or(trimmed)
            .trim_end_matches('/');
        (!root.is_empty()).then_some(root)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resolves_trimmed_borrowed_api_key_without_cloning() {
        let mut keys = HashMap::new();
        keys.insert("Gemini".to_string(), "  sk-test-key  ".to_string());
        let creds = AiCredentials::new(keys, String::new());

        let resolved = creds.resolve_api_key("Gemini");
        assert!(matches!(resolved, Cow::Borrowed("sk-test-key")));
    }

    #[test]
    fn empty_or_whitespace_ollama_url_falls_back_to_default() {
        let empty = AiCredentials::default();
        assert_eq!(empty.effective_ollama_url(), None);

        let spaces = AiCredentials::new(HashMap::new(), "   /  ".to_string());
        assert_eq!(spaces.effective_ollama_url(), None);

        let bare_v1 = AiCredentials::new(HashMap::new(), " /v1/ ".to_string());
        assert_eq!(bare_v1.effective_ollama_url(), None);

        let configured =
            AiCredentials::new(HashMap::new(), " http://127.0.0.1:11434/ ".to_string());
        assert_eq!(
            configured.effective_ollama_url(),
            Some("http://127.0.0.1:11434")
        );

        let with_v1 =
            AiCredentials::new(HashMap::new(), " http://127.0.0.1:11434/v1/ ".to_string());
        assert_eq!(
            with_v1.effective_ollama_url(),
            Some("http://127.0.0.1:11434")
        );
    }

    #[test]
    fn resolves_custom_endpoint_and_fallback_key() {
        let mut ep = OpenAiCompatibleEndpoint::preset_local_server();
        ep.name = "Local vLLM".to_string();
        let mut auth_ep = OpenAiCompatibleEndpoint::preset_litellm();
        auth_ep.name = "Cloud Proxy".to_string();
        auth_ep.api_key_env = None;
        let creds = AiCredentials::default().with_custom_endpoints(vec![ep, auth_ep]);

        let found = creds.find_custom_endpoint("  Local vLLM ");
        assert!(found.is_some());
        assert_eq!(
            creds.resolve_custom_api_key("Local vLLM", found).as_ref(),
            ""
        );

        let found_auth = creds.find_custom_endpoint("Cloud Proxy");
        assert_eq!(
            creds
                .resolve_custom_api_key("Cloud Proxy", found_auth)
                .as_ref(),
            "not-needed"
        );
    }

    #[test]
    fn effective_llama_cpp_url_normalizes_and_falls_back_to_default() {
        let configured =
            AiCredentials::default().with_llama_cpp_url(" http://127.0.0.1:9090/ ".to_string());
        assert_eq!(
            configured.effective_llama_cpp_url(),
            "http://127.0.0.1:9090/v1"
        );

        let with_v1 =
            AiCredentials::default().with_llama_cpp_url("http://127.0.0.1:9090/v1/".to_string());
        assert_eq!(
            with_v1.effective_llama_cpp_url(),
            "http://127.0.0.1:9090/v1"
        );

        if boxxy_sys_utils::env::llamacpp_api_base_url().is_none() {
            assert_eq!(
                AiCredentials::default().effective_llama_cpp_url(),
                "http://localhost:8080/v1"
            );
        }
    }
}
