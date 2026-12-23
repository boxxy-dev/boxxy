//! The API keys and models that are in effect.

use crate::settings::Settings;
use crate::types::ModelConfigState;
use boxxy_models::ModelProvider;
use parking_lot::RwLock;
use std::collections::HashMap;
use std::sync::LazyLock;

static ENV_API_KEYS: LazyLock<RwLock<HashMap<String, String>>> =
    LazyLock::new(|| RwLock::new(HashMap::new()));

impl Settings {
    /// Stores host/process environment API keys discovered during startup hydration.
    pub fn set_env_api_keys(keys: HashMap<String, String>) {
        *ENV_API_KEYS.write() = keys;
    }

    #[must_use]
    pub fn get_env_api_key(key_name: &str) -> Option<String> {
        ENV_API_KEYS.read().get(key_name).cloned()
    }

    /// Removes any hydrated environment API key entries for `provider` from `ENV_API_KEYS`.
    pub fn remove_env_api_key(provider: &str) {
        let mut env_keys = ENV_API_KEYS.write();
        env_keys.remove(provider);
        for &(env_var, mapped_provider) in boxxy_sys_utils::env::PROVIDER_ENV_KEY_MAP {
            if mapped_provider == provider {
                env_keys.remove(env_var);
            }
        }
    }

    /// Resolves an API key for `provider` from `self.api_keys`, hydrated `ENV_API_KEYS`,
    /// process environment variables (`PROVIDER_ENV_KEY_MAP`), OAuth sessions, or
    /// custom endpoint `api_key_env`.
    #[must_use]
    pub fn get_effective_api_key(&self, provider: &str) -> String {
        if let Some(k) = self.api_keys.get(provider)
            && !k.trim().is_empty()
        {
            return k.trim().to_string();
        }
        if let Some(k) = Self::get_env_api_key(provider)
            && !k.trim().is_empty()
        {
            return k.trim().to_string();
        }
        for &(env_var, mapped_provider) in boxxy_sys_utils::env::PROVIDER_ENV_KEY_MAP {
            if mapped_provider == provider {
                if let Some(k) = Self::get_env_api_key(env_var).filter(|k| !k.trim().is_empty()) {
                    return k.trim().to_string();
                }
                if let Ok(val) = std::env::var(env_var)
                    && !val.trim().is_empty()
                {
                    return val.trim().to_string();
                }
            }
        }
        if provider == "ChatGPT" && boxxy_ai_core::is_chatgpt_oauth_signed_in() {
            return boxxy_ai_core::CHATGPT_OAUTH_SENTINEL.to_string();
        }
        if provider == "GitHub Copilot" && boxxy_ai_core::is_copilot_oauth_signed_in() {
            return boxxy_ai_core::COPILOT_OAUTH_SENTINEL.to_string();
        }
        if let Some(ep) = self
            .openai_compatible_endpoints
            .iter()
            .find(|e| e.name == provider)
            && let Some(env_var) = ep
                .api_key_env
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
        {
            if let Some(k) = Self::get_env_api_key(env_var).filter(|k| !k.trim().is_empty()) {
                return k.trim().to_string();
            }
            if let Ok(val) = std::env::var(env_var)
                && !val.trim().is_empty()
            {
                return val.trim().to_string();
            }
        }
        String::new()
    }

    #[must_use]
    pub fn get_effective_api_keys(&self) -> HashMap<String, String> {
        let mut keys = self.api_keys.clone();
        {
            let env_keys = ENV_API_KEYS.read();
            for (provider, key) in env_keys.iter() {
                if !key.trim().is_empty() && keys.get(provider).is_none_or(|k| k.trim().is_empty())
                {
                    keys.insert(provider.clone(), key.clone());
                }
            }
        }
        for &(_, provider_name) in boxxy_sys_utils::env::PROVIDER_ENV_KEY_MAP {
            if keys.get(provider_name).is_none_or(|k| k.trim().is_empty()) {
                let resolved = self.get_effective_api_key(provider_name);
                if !resolved.is_empty() {
                    keys.insert(provider_name.to_string(), resolved);
                }
            }
        }
        for ep in &self.openai_compatible_endpoints {
            if keys.get(&ep.name).is_none_or(|k| k.trim().is_empty()) {
                let resolved = self.get_effective_api_key(&ep.name);
                if !resolved.is_empty() {
                    keys.insert(ep.name.clone(), resolved);
                }
            }
        }
        keys
    }

    /// Resolves the effective model for a character UUID.
    #[must_use]
    pub fn resolve_character_model(&self, character_id: &str) -> Option<ModelProvider> {
        let trimmed = character_id.trim();
        if !trimmed.is_empty()
            && !boxxy_claw_protocol::characters::is_incognito_character(trimmed)
            && let Some(custom) = self.character_models.get(trimmed)
        {
            return Some(custom.clone());
        }
        self.claw_model.clone()
    }

    /// Returns `true` when `character_id` has an explicit custom model override.
    #[must_use]
    pub fn has_custom_character_model(&self, character_id: &str) -> bool {
        let trimmed = character_id.trim();
        !trimmed.is_empty()
            && !boxxy_claw_protocol::characters::is_incognito_character(trimmed)
            && self.character_models.contains_key(trimmed)
    }

    /// Resolves the system-wide model for Memories and Dreams (`memory_model`, falling
    /// back to the mandatory global `claw_model` when `None`).
    #[must_use]
    pub fn effective_memory_model(&self) -> Option<ModelProvider> {
        self.memory_model
            .clone()
            .or_else(|| self.claw_model.clone())
    }

    pub fn revert_non_default_invalid_models(&mut self) -> usize {
        if !matches!(
            self.resolve_model_state(&self.memory_model),
            ModelConfigState::Ready(_)
        ) {
            self.memory_model = None;
        }
        let before = self.character_models.len();
        let invalid_ids: Vec<String> = self
            .character_models
            .iter()
            .filter(|(_, mp)| {
                !matches!(
                    self.resolve_model_state(&Some((*mp).clone())),
                    ModelConfigState::Ready(_)
                )
            })
            .map(|(char_id, _)| char_id.clone())
            .collect();
        for id in invalid_ids {
            self.character_models.remove(&id);
        }
        before.saturating_sub(self.character_models.len())
    }

    pub fn check_and_unset_invalid_models(&mut self) {
        let _ = self.revert_non_default_invalid_models();
    }

    pub fn sanitize_unconfigured_models(&mut self) {
        if matches!(
            self.resolve_model_state(&self.claw_model),
            ModelConfigState::Unconfigured
                | ModelConfigState::OllamaOffline
                | ModelConfigState::LlamaCppOffline
        ) {
            self.claw_model = None;
        }
        if matches!(
            self.resolve_model_state(&self.memory_model),
            ModelConfigState::Unconfigured
                | ModelConfigState::OllamaOffline
                | ModelConfigState::LlamaCppOffline
        ) {
            self.memory_model = None;
        }
        let invalid_ids: Vec<String> = self
            .character_models
            .iter()
            .filter(|(_, mp)| {
                matches!(
                    self.resolve_model_state(&Some((*mp).clone())),
                    ModelConfigState::Unconfigured
                        | ModelConfigState::OllamaOffline
                        | ModelConfigState::LlamaCppOffline
                )
            })
            .map(|(char_id, _)| char_id.clone())
            .collect();
        for id in invalid_ids {
            self.character_models.remove(&id);
        }
    }

    #[must_use]
    pub fn effective_llama_cpp_base_url(&self) -> String {
        if !self.llama_cpp_base_url.trim().is_empty() {
            boxxy_models::normalize_llamacpp_base_url(&self.llama_cpp_base_url)
        } else if let Some(env_url) = boxxy_sys_utils::env::llamacpp_api_base_url() {
            boxxy_models::normalize_llamacpp_base_url(&env_url)
        } else {
            boxxy_models::DEFAULT_LLAMACPP_BASE_URL.to_string()
        }
    }

    #[must_use]
    pub fn resolve_model_state(&self, model: &Option<ModelProvider>) -> ModelConfigState {
        let Some(m) = model else {
            return ModelConfigState::Unconfigured;
        };

        if let ModelProvider::Ollama(name) = m {
            return if name.is_empty()
                || name == "Loading..."
                || name == "Ollama Offline"
                || name == "No models found"
            {
                ModelConfigState::OllamaOffline
            } else {
                ModelConfigState::Ready(m.clone())
            };
        }

        if let ModelProvider::LlamaCpp(name) = m {
            return if name.is_empty()
                || name == "Loading..."
                || name == "llama.cpp Offline"
                || name == "No models found"
            {
                ModelConfigState::LlamaCppOffline
            } else {
                ModelConfigState::Ready(m.clone())
            };
        }

        if let ModelProvider::OpenRouter(cfg) = m
            && cfg.model.trim().is_empty()
        {
            return ModelConfigState::Unconfigured;
        }

        if let ModelProvider::OpenAiCompatible {
            provider_name,
            model_id,
            ..
        } = m
        {
            if model_id.trim().is_empty()
                || model_id == "Loading..."
                || model_id == "Endpoint Offline"
                || model_id == "No models found"
            {
                return ModelConfigState::Unconfigured;
            }
            let Some(ep) = self
                .openai_compatible_endpoints
                .iter()
                .find(|e| e.name == *provider_name)
            else {
                return ModelConfigState::ProviderUnavailable {
                    provider_name: provider_name.clone(),
                };
            };
            if !ep.enabled || ep.base_url.trim().is_empty() {
                return ModelConfigState::ProviderUnavailable {
                    provider_name: provider_name.clone(),
                };
            }
            if !ep.requires_api_key || !self.get_effective_api_key(provider_name).is_empty() {
                return ModelConfigState::Ready(m.clone());
            }
            return ModelConfigState::MissingApiKey {
                provider_name: provider_name.clone(),
            };
        }

        let provider_name = m.provider_name();
        let requires_key =
            boxxy_models::get_providers_with_custom(&self.openai_compatible_endpoints)
                .iter()
                .any(|p| p.name() == provider_name && p.requires_api_key());

        if !requires_key || !self.get_effective_api_key(provider_name).is_empty() {
            ModelConfigState::Ready(m.clone())
        } else {
            ModelConfigState::MissingApiKey {
                provider_name: provider_name.to_string(),
            }
        }
    }

    #[must_use]
    pub fn default_model_broken_reason(&self) -> Option<String> {
        match self.resolve_model_state(&self.claw_model) {
            ModelConfigState::Ready(_) => None,
            ModelConfigState::Unconfigured => {
                if self.character_models.is_empty() {
                    None
                } else {
                    Some("No default model is set (required for all characters).".to_string())
                }
            }
            ModelConfigState::MissingApiKey { provider_name } => {
                if matches!(provider_name.as_str(), "ChatGPT" | "GitHub Copilot") {
                    Some(format!(
                        "{provider_name} is signed out. Reconnect under Preferences -> APIs & Subscriptions."
                    ))
                } else {
                    Some(format!(
                        "{provider_name} API key was removed or is missing."
                    ))
                }
            }
            ModelConfigState::ProviderUnavailable { provider_name } => {
                Some(format!("{provider_name} provider was removed or disabled."))
            }
            ModelConfigState::OllamaOffline => {
                Some("Ollama is offline for the default model.".to_string())
            }
            ModelConfigState::LlamaCppOffline => {
                Some("llama.cpp is offline for the default model.".to_string())
            }
        }
    }

    #[must_use]
    pub fn secondary_model_broken_reason(&self) -> Option<String> {
        if self.memory_model.is_some() {
            match self.resolve_model_state(&self.memory_model) {
                ModelConfigState::MissingApiKey { provider_name } => {
                    if matches!(provider_name.as_str(), "ChatGPT" | "GitHub Copilot") {
                        return Some(format!("Dreams model: {provider_name} is signed out."));
                    }
                    return Some(format!("Dreams model: {provider_name} API key is missing."));
                }
                ModelConfigState::ProviderUnavailable { provider_name } => {
                    return Some(format!(
                        "Dreams model: {provider_name} provider is unavailable."
                    ));
                }
                ModelConfigState::OllamaOffline => {
                    return Some("Dreams model: Ollama is offline.".to_string());
                }
                ModelConfigState::LlamaCppOffline => {
                    return Some("Dreams model: llama.cpp is offline.".to_string());
                }
                ModelConfigState::Ready(_) | ModelConfigState::Unconfigured => {}
            }
        }
        for mp in self.character_models.values() {
            match self.resolve_model_state(&Some(mp.clone())) {
                ModelConfigState::MissingApiKey { provider_name } => {
                    if matches!(provider_name.as_str(), "ChatGPT" | "GitHub Copilot") {
                        return Some(format!(
                            "Character override: {provider_name} is signed out."
                        ));
                    }
                    return Some(format!(
                        "Character override: {provider_name} API key is missing."
                    ));
                }
                ModelConfigState::ProviderUnavailable { provider_name } => {
                    return Some(format!(
                        "Character override: {provider_name} provider is unavailable."
                    ));
                }
                ModelConfigState::OllamaOffline => {
                    return Some("Character override: Ollama is offline.".to_string());
                }
                ModelConfigState::LlamaCppOffline => {
                    return Some("Character override: llama.cpp is offline.".to_string());
                }
                ModelConfigState::Ready(_) | ModelConfigState::Unconfigured => {}
            }
        }
        None
    }

    #[must_use]
    pub fn is_models_selection_complete(&self) -> bool {
        if !matches!(
            self.resolve_model_state(&self.claw_model),
            ModelConfigState::Ready(_)
        ) {
            return false;
        }
        if self.memory_model.is_some()
            && !matches!(
                self.resolve_model_state(&self.memory_model),
                ModelConfigState::Ready(_)
            )
        {
            return false;
        }
        self.character_models.values().all(|mp| {
            matches!(
                self.resolve_model_state(&Some(mp.clone())),
                ModelConfigState::Ready(_)
            )
        })
    }
}
