use crate::models::{
    AnthropicModel, ChatGptModel, CopilotModel, CustomModelConfig, DEFAULT_COPILOT_MODEL,
    DeepSeekModel, GeminiModel, GroqModel, MiniMaxModel, MistralModel, ModelProvider,
    MoonshotModel, OpenAiApiRoute, OpenAiCompatibleEndpoint, OpenAiModel, OpenCodeGoModel,
    OpenCodeZenModel, OpenRouterConfig, ThinkingLevel, XaiModel, ZaiModel,
    catalog_thinking_levels_for_any_slug,
};
use std::cell::RefCell;

/// UI-toolkit-agnostic result of syncing a [`ModelProvider`] against a provider's model list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProviderSelectionSync {
    pub model_idx: u32,
    pub thinking_levels: Vec<String>,
    pub thinking_idx: Option<u32>,
}

// --- Provider Abstraction Trait ---

pub trait AiProvider {
    fn name(&self) -> &str;

    /// Returns true if this provider requires an API key or OAuth sign-in in settings.
    fn requires_api_key(&self) -> bool {
        true
    }

    /// Returns true if this provider authenticates via OAuth subscription sign-in rather than a static API key.
    fn uses_oauth(&self) -> bool {
        false
    }

    /// Returns true if this provider represents a flat-rate subscription plan (OAuth or subscription key).
    fn is_subscription(&self) -> bool {
        self.uses_oauth()
    }

    /// Returns true if this provider uses a free-form text entry instead of a fixed dropdown.
    fn uses_custom_entry(&self) -> bool {
        false
    }

    /// Returns `Some(&OpenAiCompatibleEndpoint)` when this provider is a custom endpoint
    /// configured to auto-discover models from `GET {base_url}/models`.
    fn auto_discover_endpoint(&self) -> Option<&OpenAiCompatibleEndpoint> {
        None
    }

    /// Merges live-discovered `/models` IDs with any user-configured static models.
    fn apply_discovered_models(&self, _discovered_ids: &[String]) {}

    /// Returns a list of model display names.
    fn get_models(&self) -> Vec<String>;

    /// Returns the `ModelProvider` enum for a given selection.
    fn create_model_provider(
        &self,
        model_idx: u32,
        model_name: Option<String>,
        thinking_idx: Option<u32>,
    ) -> ModelProvider;

    /// Returns thinking levels if supported for the model.
    fn get_thinking_levels(&self, _model_idx: u32) -> Vec<String> {
        vec![]
    }

    /// Returns the recommended default index in `get_thinking_levels(model_idx)`.
    fn default_thinking_idx(&self, _model_idx: u32) -> u32 {
        0
    }

    /// Whether to show the thinking options for this model.
    fn supports_thinking(&self, _model_idx: u32) -> bool {
        false
    }

    /// Resolves the model & thinking indices matching a specific `ModelProvider` instance.
    ///
    /// For dynamically populated providers (`Ollama`, `llama.cpp`, auto-discovering
    /// `OpenAiCompatible`), `model_list` may be appended with a previously saved model ID
    /// when it is not yet present in the current list.
    fn resolve_selection(
        &self,
        provider: &ModelProvider,
        model_list: &mut Vec<String>,
    ) -> Option<ProviderSelectionSync>;
}

macro_rules! impl_catalog_provider {
    ($struct_name:ident, $provider_name:literal, $model_type:ident, $variant:ident, $fallback_id:literal) => {
        struct $struct_name;
        impl AiProvider for $struct_name {
            fn name(&self) -> &str {
                $provider_name
            }
            fn get_models(&self) -> Vec<String> {
                $model_type::all()
                    .into_iter()
                    .map(|m| m.to_string())
                    .collect()
            }
            fn supports_thinking(&self, model_idx: u32) -> bool {
                let am = $model_type::all();
                am.get(model_idx as usize)
                    .is_some_and($model_type::supports_thinking)
            }
            fn get_thinking_levels(&self, model_idx: u32) -> Vec<String> {
                let am = $model_type::all();
                if let Some(m) = am.get(model_idx as usize) {
                    return m
                        .available_thinking_levels()
                        .into_iter()
                        .map(|l| l.to_string())
                        .collect();
                }
                vec![]
            }
            fn default_thinking_idx(&self, model_idx: u32) -> u32 {
                let am = $model_type::all();
                if let Some(m) = am.get(model_idx as usize) {
                    let levels = m.available_thinking_levels();
                    if let Some(def) = m.default_thinking_level()
                        && let Some(pos) = levels.iter().position(|l| *l == def)
                    {
                        return pos as u32;
                    }
                }
                0
            }
            fn create_model_provider(
                &self,
                model_idx: u32,
                _name: Option<String>,
                thinking_idx: Option<u32>,
            ) -> ModelProvider {
                let am = $model_type::all();
                let model = am
                    .get(model_idx as usize)
                    .cloned()
                    .unwrap_or_else(|| $model_type::new($fallback_id));
                let levels = model.available_thinking_levels();
                let thinking = thinking_idx
                    .and_then(|idx| levels.get(idx as usize))
                    .copied();
                ModelProvider::$variant(model, thinking)
            }
            fn resolve_selection(
                &self,
                provider: &ModelProvider,
                _model_list: &mut Vec<String>,
            ) -> Option<ProviderSelectionSync> {
                if let ModelProvider::$variant(m, t) = provider {
                    let am = $model_type::all();
                    if let Some(pos) = am.iter().position(|x| x.api_name() == m.api_name()) {
                        let levels = am[pos].available_thinking_levels();
                        let thinking_levels = levels.iter().map(ToString::to_string).collect();
                        let thinking_idx = if let Some(think) = t
                            && let Some(t_pos) = levels.iter().position(|l| l == think)
                        {
                            Some(t_pos as u32)
                        } else if !levels.is_empty() {
                            Some(self.default_thinking_idx(pos as u32))
                        } else {
                            None
                        };
                        return Some(ProviderSelectionSync {
                            model_idx: pos as u32,
                            thinking_levels,
                            thinking_idx,
                        });
                    }
                }
                None
            }
        }
    };
}

impl_catalog_provider!(
    GeminiProviderImpl,
    "Gemini",
    GeminiModel,
    Gemini,
    "gemini-3.8-flash"
);
impl_catalog_provider!(
    AnthropicProviderImpl,
    "Anthropic",
    AnthropicModel,
    Anthropic,
    "claude-sonnet-5-5"
);
impl_catalog_provider!(
    OpenAiProviderImpl,
    "OpenAI",
    OpenAiModel,
    OpenAi,
    "gpt-6.1-sol"
);

struct ChatGptProviderImpl;
impl AiProvider for ChatGptProviderImpl {
    fn name(&self) -> &'static str {
        "ChatGPT"
    }
    fn uses_oauth(&self) -> bool {
        true
    }
    fn get_models(&self) -> Vec<String> {
        ChatGptModel::all()
            .into_iter()
            .map(|m| m.to_string())
            .collect()
    }
    fn supports_thinking(&self, model_idx: u32) -> bool {
        let am = ChatGptModel::all();
        am.get(model_idx as usize)
            .is_some_and(ChatGptModel::supports_thinking)
    }
    fn get_thinking_levels(&self, model_idx: u32) -> Vec<String> {
        let am = ChatGptModel::all();
        if let Some(m) = am.get(model_idx as usize) {
            return m
                .available_thinking_levels()
                .into_iter()
                .map(|l| l.to_string())
                .collect();
        }
        vec![]
    }
    fn default_thinking_idx(&self, model_idx: u32) -> u32 {
        let am = ChatGptModel::all();
        if let Some(m) = am.get(model_idx as usize) {
            let levels = m.available_thinking_levels();
            if let Some(def) = m.default_thinking_level()
                && let Some(pos) = levels.iter().position(|l| *l == def)
            {
                return pos as u32;
            }
        }
        0
    }
    fn create_model_provider(
        &self,
        model_idx: u32,
        _name: Option<String>,
        thinking_idx: Option<u32>,
    ) -> ModelProvider {
        let am = ChatGptModel::all();
        let model = am
            .get(model_idx as usize)
            .cloned()
            .unwrap_or_else(|| ChatGptModel::new(rig::providers::chatgpt::DEFAULT_MODEL));
        let levels = model.available_thinking_levels();
        let thinking = thinking_idx
            .and_then(|idx| levels.get(idx as usize))
            .copied();
        ModelProvider::ChatGpt(model, thinking)
    }
    fn resolve_selection(
        &self,
        provider: &ModelProvider,
        _model_list: &mut Vec<String>,
    ) -> Option<ProviderSelectionSync> {
        if let ModelProvider::ChatGpt(m, t) = provider {
            let am = ChatGptModel::all();
            if let Some(pos) = am.iter().position(|x| x.api_name() == m.api_name()) {
                let levels = am[pos].available_thinking_levels();
                let thinking_levels = levels.iter().map(ToString::to_string).collect();
                let thinking_idx = if let Some(think) = t
                    && let Some(t_pos) = levels.iter().position(|l| l == think)
                {
                    Some(t_pos as u32)
                } else if !levels.is_empty() {
                    Some(self.default_thinking_idx(pos as u32))
                } else {
                    None
                };
                return Some(ProviderSelectionSync {
                    model_idx: pos as u32,
                    thinking_levels,
                    thinking_idx,
                });
            }
        }
        None
    }
}

struct CopilotProviderImpl;
impl AiProvider for CopilotProviderImpl {
    fn name(&self) -> &'static str {
        "GitHub Copilot"
    }
    fn uses_oauth(&self) -> bool {
        true
    }
    fn get_models(&self) -> Vec<String> {
        CopilotModel::all()
            .into_iter()
            .map(|m| m.to_string())
            .collect()
    }
    fn supports_thinking(&self, model_idx: u32) -> bool {
        let am = CopilotModel::all();
        am.get(model_idx as usize)
            .is_some_and(CopilotModel::supports_thinking)
    }
    fn get_thinking_levels(&self, model_idx: u32) -> Vec<String> {
        let am = CopilotModel::all();
        if let Some(m) = am.get(model_idx as usize) {
            return m
                .available_thinking_levels()
                .into_iter()
                .map(|l| l.to_string())
                .collect();
        }
        vec![]
    }
    fn default_thinking_idx(&self, model_idx: u32) -> u32 {
        let am = CopilotModel::all();
        if let Some(m) = am.get(model_idx as usize) {
            let levels = m.available_thinking_levels();
            if let Some(def) = m.default_thinking_level()
                && let Some(pos) = levels.iter().position(|l| *l == def)
            {
                return pos as u32;
            }
        }
        0
    }
    fn create_model_provider(
        &self,
        model_idx: u32,
        _name: Option<String>,
        thinking_idx: Option<u32>,
    ) -> ModelProvider {
        let am = CopilotModel::all();
        let model = am
            .get(model_idx as usize)
            .cloned()
            .unwrap_or_else(|| CopilotModel::new(DEFAULT_COPILOT_MODEL));
        let levels = model.available_thinking_levels();
        let thinking = thinking_idx
            .and_then(|idx| levels.get(idx as usize))
            .copied();
        ModelProvider::Copilot(model, thinking)
    }
    fn resolve_selection(
        &self,
        provider: &ModelProvider,
        _model_list: &mut Vec<String>,
    ) -> Option<ProviderSelectionSync> {
        if let ModelProvider::Copilot(m, t) = provider {
            let am = CopilotModel::all();
            if let Some(pos) = am.iter().position(|x| x.api_name() == m.api_name()) {
                let levels = am[pos].available_thinking_levels();
                let thinking_levels = levels.iter().map(ToString::to_string).collect();
                let thinking_idx = if let Some(think) = t
                    && let Some(t_pos) = levels.iter().position(|l| l == think)
                {
                    Some(t_pos as u32)
                } else if !levels.is_empty() {
                    Some(self.default_thinking_idx(pos as u32))
                } else {
                    None
                };
                return Some(ProviderSelectionSync {
                    model_idx: pos as u32,
                    thinking_levels,
                    thinking_idx,
                });
            }
        }
        None
    }
}

impl_catalog_provider!(
    MoonshotProviderImpl,
    "Moonshot",
    MoonshotModel,
    Moonshot,
    "kimi-k3"
);
impl_catalog_provider!(XaiProviderImpl, "xAI", XaiModel, Xai, "grok-4.7");
impl_catalog_provider!(ZaiProviderImpl, "Z.ai", ZaiModel, Zai, "glm-5.3");
impl_catalog_provider!(
    MistralProviderImpl,
    "Mistral",
    MistralModel,
    Mistral,
    "mistral-large-latest"
);
impl_catalog_provider!(
    MiniMaxProviderImpl,
    "MiniMax",
    MiniMaxModel,
    MiniMax,
    "MiniMax-M3"
);
impl_catalog_provider!(
    GroqProviderImpl,
    "Groq",
    GroqModel,
    Groq,
    "openai/gpt-oss-120b"
);

macro_rules! impl_catalog_subscription_provider {
    ($struct_name:ident, $provider_name:literal, $model_type:ident, $variant:ident, $fallback_id:literal) => {
        struct $struct_name;
        impl AiProvider for $struct_name {
            fn name(&self) -> &str {
                $provider_name
            }
            fn is_subscription(&self) -> bool {
                true
            }
            fn get_models(&self) -> Vec<String> {
                $model_type::all()
                    .into_iter()
                    .map(|m| m.to_string())
                    .collect()
            }
            fn supports_thinking(&self, model_idx: u32) -> bool {
                let am = $model_type::all();
                am.get(model_idx as usize)
                    .is_some_and($model_type::supports_thinking)
            }
            fn get_thinking_levels(&self, model_idx: u32) -> Vec<String> {
                let am = $model_type::all();
                if let Some(m) = am.get(model_idx as usize) {
                    return m
                        .available_thinking_levels()
                        .into_iter()
                        .map(|l| l.to_string())
                        .collect();
                }
                vec![]
            }
            fn default_thinking_idx(&self, model_idx: u32) -> u32 {
                let am = $model_type::all();
                if let Some(m) = am.get(model_idx as usize) {
                    let levels = m.available_thinking_levels();
                    if let Some(def) = m.default_thinking_level()
                        && let Some(pos) = levels.iter().position(|l| *l == def)
                    {
                        return pos as u32;
                    }
                }
                0
            }
            fn create_model_provider(
                &self,
                model_idx: u32,
                _name: Option<String>,
                thinking_idx: Option<u32>,
            ) -> ModelProvider {
                let am = $model_type::all();
                let model = am
                    .get(model_idx as usize)
                    .cloned()
                    .unwrap_or_else(|| $model_type::new($fallback_id));
                let levels = model.available_thinking_levels();
                let thinking = thinking_idx
                    .and_then(|idx| levels.get(idx as usize))
                    .copied();
                ModelProvider::$variant(model, thinking)
            }
            fn resolve_selection(
                &self,
                provider: &ModelProvider,
                _model_list: &mut Vec<String>,
            ) -> Option<ProviderSelectionSync> {
                if let ModelProvider::$variant(m, t) = provider {
                    let am = $model_type::all();
                    if let Some(pos) = am.iter().position(|x| x.api_name() == m.api_name()) {
                        let levels = am[pos].available_thinking_levels();
                        let thinking_levels = levels.iter().map(ToString::to_string).collect();
                        let thinking_idx = if let Some(think) = t
                            && let Some(t_pos) = levels.iter().position(|l| l == think)
                        {
                            Some(t_pos as u32)
                        } else if !levels.is_empty() {
                            Some(self.default_thinking_idx(pos as u32))
                        } else {
                            None
                        };
                        return Some(ProviderSelectionSync {
                            model_idx: pos as u32,
                            thinking_levels,
                            thinking_idx,
                        });
                    }
                }
                None
            }
        }
    };
}

impl_catalog_provider!(
    OpenCodeZenProviderImpl,
    "OpenCode Zen",
    OpenCodeZenModel,
    OpenCodeZen,
    "claude-sonnet-5-5"
);
impl_catalog_subscription_provider!(
    OpenCodeGoProviderImpl,
    "OpenCode Go",
    OpenCodeGoModel,
    OpenCodeGo,
    "glm-5.3"
);
impl_catalog_subscription_provider!(
    ZaiCodingProviderImpl,
    "Z.ai Coding Plan",
    ZaiModel,
    ZaiCoding,
    "glm-5.3"
);

struct OllamaProviderImpl;
impl AiProvider for OllamaProviderImpl {
    fn name(&self) -> &'static str {
        "Ollama"
    }
    fn requires_api_key(&self) -> bool {
        false
    }
    fn get_models(&self) -> Vec<String> {
        vec!["Loading...".to_string()]
    }
    fn create_model_provider(
        &self,
        _idx: u32,
        name: Option<String>,
        _think: Option<u32>,
    ) -> ModelProvider {
        ModelProvider::Ollama(name.unwrap_or_default())
    }
    fn resolve_selection(
        &self,
        provider: &ModelProvider,
        model_list: &mut Vec<String>,
    ) -> Option<ProviderSelectionSync> {
        if let ModelProvider::Ollama(m) = provider {
            if let Some(pos) = model_list.iter().position(|item| item == m) {
                return Some(ProviderSelectionSync {
                    model_idx: pos as u32,
                    thinking_levels: Vec::new(),
                    thinking_idx: None,
                });
            }
            if !m.is_empty() && m != "Loading..." && m != "Ollama Offline" && m != "No models found"
            {
                model_list.push(m.clone());
                return Some(ProviderSelectionSync {
                    model_idx: (model_list.len() - 1) as u32,
                    thinking_levels: Vec::new(),
                    thinking_idx: None,
                });
            }
        }
        None
    }
}

struct LlamaCppProviderImpl;
impl AiProvider for LlamaCppProviderImpl {
    fn name(&self) -> &'static str {
        "llama.cpp"
    }
    fn requires_api_key(&self) -> bool {
        false
    }
    fn get_models(&self) -> Vec<String> {
        vec!["Loading...".to_string()]
    }
    fn create_model_provider(
        &self,
        _idx: u32,
        name: Option<String>,
        _think: Option<u32>,
    ) -> ModelProvider {
        ModelProvider::LlamaCpp(name.unwrap_or_default())
    }
    fn resolve_selection(
        &self,
        provider: &ModelProvider,
        model_list: &mut Vec<String>,
    ) -> Option<ProviderSelectionSync> {
        if let ModelProvider::LlamaCpp(m) = provider {
            if let Some(pos) = model_list.iter().position(|item| item == m) {
                return Some(ProviderSelectionSync {
                    model_idx: pos as u32,
                    thinking_levels: Vec::new(),
                    thinking_idx: None,
                });
            }
            if !m.is_empty()
                && m != "Loading..."
                && m != "llama.cpp Offline"
                && m != "No models found"
            {
                model_list.push(m.clone());
                return Some(ProviderSelectionSync {
                    model_idx: (model_list.len() - 1) as u32,
                    thinking_levels: Vec::new(),
                    thinking_idx: None,
                });
            }
        }
        None
    }
}

struct OpenRouterProviderImpl;
impl AiProvider for OpenRouterProviderImpl {
    fn name(&self) -> &'static str {
        "OpenRouter"
    }
    fn uses_custom_entry(&self) -> bool {
        true
    }
    fn get_models(&self) -> Vec<String> {
        vec![]
    }
    fn supports_thinking(&self, _model_idx: u32) -> bool {
        true
    }
    fn get_thinking_levels(&self, _model_idx: u32) -> Vec<String> {
        OpenRouterConfig::thinking_dropdown_labels()
    }
    fn default_thinking_idx(&self, _model_idx: u32) -> u32 {
        0
    }
    fn create_model_provider(
        &self,
        _idx: u32,
        name: Option<String>,
        think: Option<u32>,
    ) -> ModelProvider {
        let thinking = OpenRouterConfig::thinking_from_dropdown_idx(think);
        ModelProvider::OpenRouter(
            OpenRouterConfig::new(name.unwrap_or_default()).with_thinking(thinking),
        )
    }
    fn resolve_selection(
        &self,
        _provider: &ModelProvider,
        _model_list: &mut Vec<String>,
    ) -> Option<ProviderSelectionSync> {
        // Custom text entry selection is handled directly by the OpenRouter UI.
        None
    }
}

struct DeepSeekProviderImpl;
impl AiProvider for DeepSeekProviderImpl {
    fn name(&self) -> &'static str {
        "DeepSeek"
    }
    fn get_models(&self) -> Vec<String> {
        DeepSeekModel::all()
            .into_iter()
            .map(|m| m.to_string())
            .collect()
    }
    fn create_model_provider(
        &self,
        model_idx: u32,
        _name: Option<String>,
        _thinking: Option<u32>,
    ) -> ModelProvider {
        let am = DeepSeekModel::all();
        let model = am
            .get(model_idx as usize)
            .cloned()
            .unwrap_or_else(|| DeepSeekModel::new("deepseek-flash"));
        ModelProvider::DeepSeek(model)
    }
    fn resolve_selection(
        &self,
        provider: &ModelProvider,
        _model_list: &mut Vec<String>,
    ) -> Option<ProviderSelectionSync> {
        if let ModelProvider::DeepSeek(m) = provider {
            let am = DeepSeekModel::all();
            if let Some(pos) = am.iter().position(|x| x.api_name() == m.api_name()) {
                return Some(ProviderSelectionSync {
                    model_idx: pos as u32,
                    thinking_levels: Vec::new(),
                    thinking_idx: None,
                });
            }
        }
        None
    }
}

struct OpenAiCompatibleProviderImpl {
    endpoint: OpenAiCompatibleEndpoint,
    effective_models: RefCell<Vec<CustomModelConfig>>,
}

impl OpenAiCompatibleProviderImpl {
    fn new(endpoint: OpenAiCompatibleEndpoint) -> Self {
        let initial = endpoint.models.clone();
        Self {
            endpoint,
            effective_models: RefCell::new(initial),
        }
    }
}

impl AiProvider for OpenAiCompatibleProviderImpl {
    fn name(&self) -> &str {
        self.endpoint.name.as_str()
    }

    fn requires_api_key(&self) -> bool {
        self.endpoint.requires_api_key
    }

    fn uses_custom_entry(&self) -> bool {
        self.endpoint.models.is_empty() && !self.endpoint.auto_discover_models
    }

    fn auto_discover_endpoint(&self) -> Option<&OpenAiCompatibleEndpoint> {
        self.endpoint.auto_discover_models.then_some(&self.endpoint)
    }

    fn apply_discovered_models(&self, discovered_ids: &[String]) {
        if !self.endpoint.auto_discover_models {
            return;
        }
        let mut merged = self.endpoint.models.clone();
        for raw_id in discovered_ids {
            let trimmed = raw_id.trim();
            if !trimmed.is_empty() && !merged.iter().any(|m| m.id.trim() == trimmed) {
                let route = OpenAiApiRoute::infer_for_model(&self.endpoint.base_url, trimmed);
                merged.push(CustomModelConfig::new(trimmed.to_string()).with_route(route));
            }
        }
        *self.effective_models.borrow_mut() = merged;
    }

    fn get_models(&self) -> Vec<String> {
        let list = self.effective_models.borrow();
        if list.is_empty() && self.endpoint.auto_discover_models {
            vec!["Loading...".to_string()]
        } else {
            list.iter()
                .map(CustomModelConfig::effective_display_name)
                .collect()
        }
    }

    fn supports_thinking(&self, model_idx: u32) -> bool {
        self.effective_models
            .borrow()
            .get(model_idx as usize)
            .is_some_and(CustomModelConfig::supports_thinking)
    }

    fn get_thinking_levels(&self, model_idx: u32) -> Vec<String> {
        if let Some(m) = self.effective_models.borrow().get(model_idx as usize) {
            m.effective_thinking_levels()
                .into_iter()
                .map(|l| l.to_string())
                .collect()
        } else {
            vec![]
        }
    }

    fn default_thinking_idx(&self, model_idx: u32) -> u32 {
        if let Some(m) = self.effective_models.borrow().get(model_idx as usize) {
            let levels = m.effective_thinking_levels();
            if let Some(def) = m.default_thinking_level()
                && let Some(pos) = levels.iter().position(|l| *l == def)
            {
                return pos as u32;
            }
        }
        0
    }

    fn create_model_provider(
        &self,
        model_idx: u32,
        model_name: Option<String>,
        thinking_idx: Option<u32>,
    ) -> ModelProvider {
        if let Some(m) = self.effective_models.borrow().get(model_idx as usize) {
            let levels = m.effective_thinking_levels();
            let thinking = thinking_idx
                .and_then(|idx| levels.get(idx as usize))
                .copied();
            ModelProvider::OpenAiCompatible {
                provider_name: self.endpoint.name.clone(),
                model_id: m.id.clone(),
                thinking,
            }
        } else {
            let slug = model_name.unwrap_or_default();
            let levels: Vec<ThinkingLevel> = catalog_thinking_levels_for_any_slug(&slug);
            let thinking = thinking_idx
                .and_then(|idx| levels.get(idx as usize))
                .copied();
            ModelProvider::OpenAiCompatible {
                provider_name: self.endpoint.name.clone(),
                model_id: slug,
                thinking,
            }
        }
    }

    fn resolve_selection(
        &self,
        provider: &ModelProvider,
        model_list: &mut Vec<String>,
    ) -> Option<ProviderSelectionSync> {
        let ModelProvider::OpenAiCompatible {
            model_id, thinking, ..
        } = provider
        else {
            return None;
        };
        let trimmed_id = model_id.trim();
        let found_pos = self
            .effective_models
            .borrow()
            .iter()
            .position(|x| x.id.trim() == trimmed_id);

        let pos = if let Some(p) = found_pos {
            Some(p)
        } else if self.endpoint.auto_discover_models
            && !trimmed_id.is_empty()
            && trimmed_id != "Loading..."
            && trimmed_id != "Endpoint Offline"
            && trimmed_id != "No models found"
        {
            // Preserve a previously saved auto-discovered model ID even if currently unloaded.
            let route = OpenAiApiRoute::infer_for_model(&self.endpoint.base_url, trimmed_id);
            let fallback_cfg = CustomModelConfig::new(trimmed_id.to_string()).with_route(route);
            let label = fallback_cfg.effective_display_name();
            let new_idx = {
                let mut list = self.effective_models.borrow_mut();
                list.push(fallback_cfg);
                list.len() - 1
            };
            if model_list.len() == 1 && model_list[0] == "Loading..." {
                model_list[0] = label;
            } else {
                model_list.push(label);
            }
            Some(new_idx)
        } else {
            None
        }?;

        let levels = self.effective_models.borrow()[pos].effective_thinking_levels();
        let thinking_levels = levels.iter().map(ToString::to_string).collect();
        let thinking_idx = if let Some(think) = thinking
            && let Some(t_pos) = levels.iter().position(|l| l == think)
        {
            Some(t_pos as u32)
        } else if !levels.is_empty() {
            Some(self.default_thinking_idx(pos as u32))
        } else {
            None
        };

        Some(ProviderSelectionSync {
            model_idx: pos as u32,
            thinking_levels,
            thinking_idx,
        })
    }
}

#[must_use]
pub fn get_providers() -> Vec<Box<dyn AiProvider>> {
    get_providers_with_custom(&[])
}

#[must_use]
pub fn get_providers_with_custom(
    custom_endpoints: &[OpenAiCompatibleEndpoint],
) -> Vec<Box<dyn AiProvider>> {
    let mut providers: Vec<Box<dyn AiProvider>> = vec![
        Box::new(ChatGptProviderImpl),
        Box::new(CopilotProviderImpl),
        Box::new(GeminiProviderImpl),
        Box::new(OllamaProviderImpl),
        Box::new(LlamaCppProviderImpl),
        Box::new(AnthropicProviderImpl),
        Box::new(OpenAiProviderImpl),
        Box::new(OpenRouterProviderImpl),
        Box::new(DeepSeekProviderImpl),
        Box::new(MoonshotProviderImpl),
        Box::new(XaiProviderImpl),
        Box::new(ZaiProviderImpl),
        Box::new(ZaiCodingProviderImpl),
        Box::new(MistralProviderImpl),
        Box::new(MiniMaxProviderImpl),
        Box::new(GroqProviderImpl),
        Box::new(OpenCodeZenProviderImpl),
        Box::new(OpenCodeGoProviderImpl),
    ];

    for ep in custom_endpoints {
        let trimmed_name = ep.name.trim();
        let collides_with_builtin = providers
            .iter()
            .any(|p| p.name().eq_ignore_ascii_case(trimmed_name));
        if ep.enabled
            && !trimmed_name.is_empty()
            && !ep.base_url.trim().is_empty()
            && !collides_with_builtin
        {
            providers.push(Box::new(OpenAiCompatibleProviderImpl::new(ep.clone())));
        }
    }

    providers
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_providers_count_is_18() {
        let providers = get_providers();
        assert_eq!(providers.len(), 18);
        assert!(
            providers
                .iter()
                .any(|p| p.name() == "ChatGPT" && p.uses_oauth())
        );
        assert!(
            providers
                .iter()
                .any(|p| p.name() == "GitHub Copilot" && p.uses_oauth())
        );
        assert!(
            providers
                .iter()
                .any(|p| p.name() == "OpenCode Go" && p.is_subscription())
        );
        assert!(
            providers
                .iter()
                .any(|p| p.name() == "Z.ai Coding Plan" && p.is_subscription())
        );
        assert!(
            providers
                .iter()
                .any(|p| p.name() == "llama.cpp" && !p.requires_api_key())
        );
    }

    #[test]
    fn custom_endpoint_appends_when_enabled_and_non_colliding() {
        let mut ep = OpenAiCompatibleEndpoint::preset_local_server();
        ep.name = "My vLLM".to_string();
        ep.enabled = true;
        let providers = get_providers_with_custom(&[ep]);
        assert_eq!(providers.len(), 19);
        assert_eq!(providers[18].name(), "My vLLM");
        assert!(providers[18].auto_discover_endpoint().is_some());
    }
}
