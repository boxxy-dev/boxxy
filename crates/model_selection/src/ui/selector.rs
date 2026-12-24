//! Native Rune `SingleModelSelector` supporting `Vertical` & `Horizontal` (3-column) layouts,
//! `BoxxySelect` (`Provider`, `Thinking Level`), searchable virtualized `BoxxyFilterDropdown`
//! (`Model` with active green trigger, `🔍 Search…` field, keyboard navigation, trailing `✓`,
//! and automatic `Escape` / click-outside close), `OpenRouter` free-form slug + `Provider Routing`
//! row below `Thinking Level`, `allow_none` guard, live account refresh, and `LiveModelsCache` status.

use boxxy_core_widgets::{ComboboxOption, ComboboxState};
use boxxy_models::{AiProvider, get_providers_with_custom};
use boxxy_models::{LiveModelsCache, OllamaTagsCache};
use boxxy_models::{
    ModelProvider, OpenAiCompatibleEndpoint, OpenRouterConfig, ThinkingLevel,
    catalog_thinking_levels_for_any_slug,
};
use rune::TextEdit;
use std::collections::HashMap;
use std::rc::Rc;

const NON_SELECTABLE_PLACEHOLDERS: &[&str] = &[
    "Loading...",
    "Ollama Offline",
    "llama.cpp Offline",
    "Endpoint Offline",
    "No models found",
    "—",
];

pub(super) fn is_placeholder_model_label(label: &str) -> bool {
    NON_SELECTABLE_PLACEHOLDERS.contains(&label)
}

/// Resolves an effective API key for `provider_name` from `api_keys`, optional `env_fallback`,
/// and `boxxy_sys_utils::env::PROVIDER_ENV_KEY_MAP`.
#[must_use]
#[allow(clippy::implicit_hasher)]
pub fn resolve_provider_api_key(
    api_keys: &HashMap<String, String>,
    provider_name: &str,
    env_fallback: Option<&str>,
) -> String {
    if let Some(val) = api_keys
        .get(provider_name)
        .map(|s| s.trim())
        .filter(|s| !s.is_empty())
    {
        return val.to_string();
    }
    if let Some(var_name) = env_fallback.map(str::trim).filter(|s| !s.is_empty())
        && let Ok(val) = std::env::var(var_name)
    {
        let trimmed = val.trim();
        if !trimmed.is_empty() {
            return trimmed.to_string();
        }
    }
    for &(env_var, mapped_provider) in boxxy_sys_utils::env::PROVIDER_ENV_KEY_MAP {
        if mapped_provider == provider_name
            && let Ok(val) = std::env::var(env_var)
        {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    String::new()
}

/// Visual arrangement of the Provider, Model, and Thinking Level controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum SelectorLayout {
    /// Stacked vertically (used in Character Override detail cards and Dreams tab).
    #[default]
    Vertical,
    /// Side-by-side 3-column bar (used for "Default for all characters").
    Horizontal,
}

/// Configuration options for [`SingleModelSelectorState`].
#[derive(Clone)]
pub struct SelectorOptions {
    pub layout: SelectorLayout,
    /// When `true`, prepends `"Select a provider…"` so `None` can be represented.
    /// When `false`, only real providers appear (used when an explicit `"Use default model"`
    /// switch owns the `None` state).
    pub allow_none: bool,
    /// Configured `llama.cpp` (`llama-server`) base URL.
    pub llama_cpp_url: String,
    /// Shared single-flight live discovery cache across selectors in a dialog session.
    pub live_cache: Option<LiveModelsCache>,
    /// Legacy compatibility cache wrapper for `Ollama`.
    pub ollama_cache: Option<OllamaTagsCache>,
}

impl Default for SelectorOptions {
    fn default() -> Self {
        Self {
            layout: SelectorLayout::Vertical,
            allow_none: true,
            llama_cpp_url: String::new(),
            live_cache: None,
            ollama_cache: None,
        }
    }
}

/// Status badge for live model discovery (`Ollama`, `llama.cpp`, or auto-discovering custom endpoints).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum LiveDiscoveryStatus {
    #[default]
    Idle,
    Loading,
    Ready(usize),
    Offline(String),
}

/// Actions emitted by [`single_model_selector_view`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SelectorAction {
    ToggleProviderDropdown,
    CloseProviderDropdown,
    SelectProvider(Option<usize>),
    ToggleModelDropdown,
    ModelFilterChanged(String),
    SelectModel(usize),
    ToggleThinkingDropdown,
    CloseThinkingDropdown,
    SelectThinking(usize),
    CustomModelChanged(String),
    OpenRouterRoutingChanged(String),
    ApplyLiveDiscovery {
        provider_name: String,
        result: Result<Vec<String>, String>,
    },
}

/// Pure-Rust MVU state for a single Provider + Model + Thinking Level selector.
#[derive(Clone)]
pub struct SingleModelSelectorState {
    pub layout: SelectorLayout,
    pub allow_none: bool,
    pub sensitive: bool,
    pub(super) providers: Rc<Vec<Box<dyn AiProvider>>>,
    pub selected_provider_idx: Option<usize>,
    pub model_list: Vec<String>,
    pub selected_model_idx: Option<usize>,
    pub model_filter: String,
    pub model_filter_edit: TextEdit,
    pub model_combo: ComboboxState,
    pub thinking_levels: Vec<String>,
    pub selected_thinking_idx: usize,
    pub custom_model_slug: String,
    pub custom_model_edit: TextEdit,
    pub openrouter_routing: String,
    pub openrouter_routing_edit: TextEdit,
    pub provider_dropdown_open: bool,
    pub model_dropdown_open: bool,
    pub thinking_dropdown_open: bool,
    pub live_status: LiveDiscoveryStatus,
    pub live_cache: LiveModelsCache,
    pub ollama_url: String,
    pub llama_cpp_url: String,
    pub api_keys: HashMap<String, String>,
    custom_endpoint_envs: HashMap<String, String>,
    pub(super) last_selected_ollama_model: String,
    pub(super) last_selected_llamacpp_model: String,
    last_selected_openrouter_model: String,
    last_selected_openrouter_thinking: Option<ThinkingLevel>,
    last_selected_openrouter_routing: String,
}

impl SingleModelSelectorState {
    #[must_use]
    pub fn new(
        initial: Option<ModelProvider>,
        ollama_url: String,
        api_keys: HashMap<String, String>,
        custom_endpoints: Vec<OpenAiCompatibleEndpoint>,
        options: SelectorOptions,
    ) -> Self {
        let mut custom_endpoint_envs = HashMap::new();
        for ep in &custom_endpoints {
            if let Some(ref env_var) = ep.api_key_env
                && !env_var.trim().is_empty()
            {
                custom_endpoint_envs.insert(ep.name.clone(), env_var.trim().to_string());
            }
        }

        let providers: Vec<Box<dyn AiProvider>> = get_providers_with_custom(&custom_endpoints)
            .into_iter()
            .filter(|p| {
                if !p.requires_api_key() {
                    return true;
                }
                let env_fb = custom_endpoint_envs.get(p.name()).map(String::as_str);
                !resolve_provider_api_key(&api_keys, p.name(), env_fb).is_empty()
            })
            .collect();

        let live_cache = options
            .live_cache
            .or_else(|| {
                options
                    .ollama_cache
                    .as_ref()
                    .map(|c| c.live_cache().clone())
            })
            .unwrap_or_default();
        let llama_cpp_url = if options.llama_cpp_url.trim().is_empty() {
            boxxy_sys_utils::env::llamacpp_api_base_url().unwrap_or_default()
        } else {
            options.llama_cpp_url
        };

        let last_selected_ollama_model = match &initial {
            Some(ModelProvider::Ollama(m)) => m.clone(),
            _ => String::new(),
        };
        let last_selected_llamacpp_model = match &initial {
            Some(ModelProvider::LlamaCpp(m)) => m.clone(),
            _ => String::new(),
        };
        let last_selected_openrouter_model = match &initial {
            Some(ModelProvider::OpenRouter(cfg)) => cfg.model.clone(),
            Some(ModelProvider::OpenAiCompatible { model_id, .. }) => model_id.clone(),
            _ => String::new(),
        };
        let last_selected_openrouter_thinking = match &initial {
            Some(ModelProvider::OpenRouter(cfg)) => cfg.thinking,
            _ => None,
        };
        let last_selected_openrouter_routing = match &initial {
            Some(ModelProvider::OpenRouter(cfg)) => {
                cfg.provider_routing.clone().unwrap_or_default()
            }
            _ => String::new(),
        };

        let mut st = Self {
            layout: options.layout,
            allow_none: options.allow_none,
            sensitive: true,
            providers: Rc::new(providers),
            selected_provider_idx: None,
            model_list: Vec::new(),
            selected_model_idx: None,
            model_filter: String::new(),
            model_filter_edit: TextEdit::new(""),
            model_combo: ComboboxState::default(),
            thinking_levels: Vec::new(),
            selected_thinking_idx: 0,
            custom_model_slug: String::new(),
            custom_model_edit: TextEdit::new(""),
            openrouter_routing: String::new(),
            openrouter_routing_edit: TextEdit::new(""),
            provider_dropdown_open: false,
            model_dropdown_open: false,
            thinking_dropdown_open: false,
            live_status: LiveDiscoveryStatus::Idle,
            live_cache,
            ollama_url,
            llama_cpp_url,
            api_keys,
            custom_endpoint_envs,
            last_selected_ollama_model,
            last_selected_llamacpp_model,
            last_selected_openrouter_model,
            last_selected_openrouter_thinking,
            last_selected_openrouter_routing,
        };

        st.set_model_provider(initial);
        st
    }

    /// Constructs a selector with an empty provider catalog (renders the empty-providers hint).
    #[must_use]
    pub fn empty(layout: SelectorLayout) -> Self {
        Self {
            layout,
            allow_none: true,
            sensitive: true,
            providers: Rc::new(Vec::new()),
            selected_provider_idx: None,
            model_list: Vec::new(),
            selected_model_idx: None,
            model_filter: String::new(),
            model_filter_edit: TextEdit::new(""),
            model_combo: ComboboxState::default(),
            thinking_levels: Vec::new(),
            selected_thinking_idx: 0,
            custom_model_slug: String::new(),
            custom_model_edit: TextEdit::new(""),
            openrouter_routing: String::new(),
            openrouter_routing_edit: TextEdit::new(""),
            provider_dropdown_open: false,
            model_dropdown_open: false,
            thinking_dropdown_open: false,
            live_status: LiveDiscoveryStatus::Idle,
            live_cache: LiveModelsCache::default(),
            ollama_url: String::new(),
            llama_cpp_url: String::new(),
            api_keys: HashMap::new(),
            custom_endpoint_envs: HashMap::new(),
            last_selected_ollama_model: String::new(),
            last_selected_llamacpp_model: String::new(),
            last_selected_openrouter_model: String::new(),
            last_selected_openrouter_thinking: None,
            last_selected_openrouter_routing: String::new(),
        }
    }

    #[must_use]
    pub fn resolve_provider_key(&self, provider_name: &str, env_fallback: Option<&str>) -> String {
        let fb = env_fallback.or_else(|| {
            self.custom_endpoint_envs
                .get(provider_name)
                .map(String::as_str)
        });
        resolve_provider_api_key(&self.api_keys, provider_name, fb)
    }

    #[must_use]
    pub fn has_providers(&self) -> bool {
        !self.providers.is_empty()
    }

    #[must_use]
    pub fn has_provider_named(&self, name: &str) -> bool {
        self.providers.iter().any(|p| p.name() == name)
    }

    #[must_use]
    pub fn provider_names(&self) -> Vec<&str> {
        self.providers.iter().map(|p| p.name()).collect()
    }

    #[must_use]
    pub fn selected_provider_name(&self) -> Option<&str> {
        self.selected_provider_idx
            .and_then(|idx| self.providers.get(idx))
            .map(|p| p.name())
    }

    #[must_use]
    pub fn uses_custom_entry(&self) -> bool {
        self.selected_provider_idx
            .and_then(|idx| self.providers.get(idx))
            .is_some_and(|p| p.uses_custom_entry())
    }

    #[must_use]
    pub fn is_openrouter(&self) -> bool {
        self.selected_provider_name() == Some("OpenRouter")
    }

    #[must_use]
    pub fn any_dropdown_open(&self) -> bool {
        self.provider_dropdown_open
            || self.model_dropdown_open
            || self.thinking_dropdown_open
            || self.model_combo.is_open()
    }

    /// Re-syncs the model dropdown when live `ChatGPT` account models finish loading
    /// while `"ChatGPT"` is the active provider on this selector.
    pub fn refresh_chatgpt_models_if_selected(&mut self) {
        let current = self.get_current_provider();
        if matches!(current, Some(ModelProvider::ChatGpt(_, _))) {
            self.set_model_provider(current);
        }
    }

    /// Re-syncs the model dropdown when live GitHub Copilot account models finish loading
    /// while `"GitHub Copilot"` is the active provider on this selector.
    pub fn refresh_copilot_models_if_selected(&mut self) {
        let current = self.get_current_provider();
        if matches!(current, Some(ModelProvider::Copilot(_, _))) {
            self.set_model_provider(current);
        }
    }

    /// Returns `(original_model_idx, label)` pairs matching `self.model_filter`
    /// (case-insensitive substring match).
    #[must_use]
    pub fn filtered_models(&self) -> Vec<(usize, &str)> {
        let q = self.model_filter.trim().to_lowercase();
        self.model_list
            .iter()
            .enumerate()
            .filter(|(_, m)| q.is_empty() || m.to_lowercase().contains(&q))
            .map(|(i, m)| (i, m.as_str()))
            .collect()
    }

    /// Builds `ComboboxOption` entries for `self.model_list` (keyed by index string).
    #[must_use]
    pub fn combobox_model_options(&self) -> Vec<ComboboxOption> {
        self.model_list
            .iter()
            .enumerate()
            .map(|(idx, label)| {
                ComboboxOption::new(idx.to_string(), label.as_str())
                    .disabled(is_placeholder_model_label(label))
            })
            .collect()
    }

    /// Resolves the currently configured [`ModelProvider`], or `None` if incomplete.
    #[must_use]
    pub fn get_current_provider(&self) -> Option<ModelProvider> {
        let p_idx = self.selected_provider_idx?;
        let p = self.providers.get(p_idx)?;

        if p.uses_custom_entry() {
            let slug = self.custom_model_slug.trim();
            if slug.is_empty() {
                return None;
            }
            if p.name() == "OpenRouter" {
                let thinking = OpenRouterConfig::thinking_from_dropdown_idx(Some(
                    self.selected_thinking_idx as u32,
                ));
                let provider_routing =
                    OpenRouterConfig::normalize_routing(&self.openrouter_routing);
                return Some(ModelProvider::OpenRouter(OpenRouterConfig {
                    model: slug.to_string(),
                    thinking,
                    provider_routing,
                }));
            }
            let t_idx =
                (!self.thinking_levels.is_empty()).then_some(self.selected_thinking_idx as u32);
            return Some(p.create_model_provider(0, Some(slug.to_string()), t_idx));
        }

        let m_idx = self.selected_model_idx?;
        let label = self.model_list.get(m_idx)?;
        if is_placeholder_model_label(label) {
            return None;
        }
        let t_idx = (!self.thinking_levels.is_empty()).then_some(self.selected_thinking_idx as u32);
        Some(p.create_model_provider(m_idx as u32, Some(label.clone()), t_idx))
    }

    /// Programmatically loads a [`ModelProvider`] into the selector controls.
    pub fn set_model_provider(&mut self, wanted: Option<ModelProvider>) {
        self.provider_dropdown_open = false;
        self.model_dropdown_open = false;
        self.thinking_dropdown_open = false;
        self.model_filter.clear();
        self.model_filter_edit = TextEdit::new("");
        self.model_combo.close();

        if self.providers.is_empty() {
            self.selected_provider_idx = None;
            return;
        }

        let Some(mp) = wanted else {
            if self.allow_none {
                self.select_provider_internal(None);
            } else {
                self.select_provider_internal(Some(0));
            }
            return;
        };

        let target_name = mp.provider_name();
        let Some(p_idx) = self.providers.iter().position(|p| p.name() == target_name) else {
            if self.allow_none {
                self.select_provider_internal(None);
            } else {
                self.select_provider_internal(Some(0));
            }
            return;
        };

        self.selected_provider_idx = Some(p_idx);
        let p = &self.providers[p_idx];
        if p.uses_custom_entry() {
            self.model_list.clear();
            self.selected_model_idx = None;
            match &mp {
                ModelProvider::OpenRouter(cfg) => {
                    self.custom_model_slug.clone_from(&cfg.model);
                    self.custom_model_edit = TextEdit::new(&cfg.model);
                    self.openrouter_routing = cfg.provider_routing.clone().unwrap_or_default();
                    self.openrouter_routing_edit = TextEdit::new(&self.openrouter_routing);
                    self.last_selected_openrouter_model.clone_from(&cfg.model);
                    self.last_selected_openrouter_thinking = cfg.thinking;
                    self.last_selected_openrouter_routing = self.openrouter_routing.clone();
                    self.sync_openrouter_thinking(cfg.thinking);
                }
                ModelProvider::OpenAiCompatible {
                    model_id, thinking, ..
                } => {
                    self.custom_model_slug.clone_from(model_id);
                    self.custom_model_edit = TextEdit::new(model_id);
                    self.openrouter_routing.clear();
                    self.openrouter_routing_edit = TextEdit::new("");
                    self.last_selected_openrouter_model.clone_from(model_id);
                    self.sync_custom_slug_thinking(*thinking);
                }
                _ => {
                    self.thinking_levels.clear();
                    self.selected_thinking_idx = 0;
                }
            }
            self.live_status = LiveDiscoveryStatus::Idle;
            return;
        }

        self.openrouter_routing.clear();
        self.openrouter_routing_edit = TextEdit::new("");

        let mut models = p.get_models();
        let sync = p.resolve_selection(&mp, &mut models);
        self.model_list = models;
        if let Some(sync) = sync {
            self.selected_model_idx = Some(sync.model_idx as usize);
            self.thinking_levels = sync.thinking_levels;
            self.selected_thinking_idx = sync.thinking_idx.unwrap_or(0) as usize;
        } else {
            self.selected_model_idx = (!self.model_list.is_empty()).then_some(0);
            self.refresh_thinking_for_current_model();
        }
        self.sync_live_status_from_cache(Some(&mp));
    }

    fn select_provider_internal(&mut self, p_idx: Option<usize>) {
        self.selected_provider_idx = p_idx;
        self.provider_dropdown_open = false;
        self.model_dropdown_open = false;
        self.thinking_dropdown_open = false;
        self.model_filter.clear();
        self.model_filter_edit = TextEdit::new("");
        self.model_combo.close();

        let Some(idx) = p_idx.filter(|&i| i < self.providers.len()) else {
            self.model_list.clear();
            self.selected_model_idx = None;
            self.thinking_levels.clear();
            self.selected_thinking_idx = 0;
            self.openrouter_routing.clear();
            self.openrouter_routing_edit = TextEdit::new("");
            self.live_status = LiveDiscoveryStatus::Idle;
            return;
        };

        let is_openrouter = self.providers[idx].name() == "OpenRouter";
        if self.providers[idx].uses_custom_entry() {
            self.model_list.clear();
            self.selected_model_idx = None;
            self.custom_model_slug = self.last_selected_openrouter_model.clone();
            self.custom_model_edit = TextEdit::new(&self.custom_model_slug);
            if is_openrouter {
                self.openrouter_routing = self.last_selected_openrouter_routing.clone();
                self.openrouter_routing_edit = TextEdit::new(&self.openrouter_routing);
                self.sync_openrouter_thinking(self.last_selected_openrouter_thinking);
            } else {
                self.openrouter_routing.clear();
                self.openrouter_routing_edit = TextEdit::new("");
                self.sync_custom_slug_thinking(None);
            }
            self.live_status = LiveDiscoveryStatus::Idle;
            return;
        }

        self.openrouter_routing.clear();
        self.openrouter_routing_edit = TextEdit::new("");
        self.model_list = self.providers[idx].get_models();
        self.selected_model_idx = (!self.model_list.is_empty()).then_some(0);
        self.refresh_thinking_for_current_model();
        self.sync_live_status_from_cache(None);
    }

    fn sync_openrouter_thinking(&mut self, wanted: Option<ThinkingLevel>) {
        self.thinking_levels = OpenRouterConfig::thinking_dropdown_labels();
        self.selected_thinking_idx = OpenRouterConfig::dropdown_idx_from_thinking(wanted) as usize;
    }

    fn sync_custom_slug_thinking(&mut self, wanted: Option<ThinkingLevel>) {
        let levels = catalog_thinking_levels_for_any_slug(&self.custom_model_slug);
        self.thinking_levels = levels.iter().map(ToString::to_string).collect();
        self.selected_thinking_idx = wanted
            .and_then(|w| levels.iter().position(|l| *l == w))
            .unwrap_or(0);
    }

    pub(super) fn refresh_thinking_for_current_model(&mut self) {
        let Some(p_idx) = self.selected_provider_idx else {
            self.thinking_levels.clear();
            self.selected_thinking_idx = 0;
            return;
        };
        let Some(m_idx) = self.selected_model_idx else {
            self.thinking_levels.clear();
            self.selected_thinking_idx = 0;
            return;
        };
        let p = &self.providers[p_idx];
        if p.supports_thinking(m_idx as u32) {
            self.thinking_levels = p.get_thinking_levels(m_idx as u32);
            self.selected_thinking_idx = p.default_thinking_idx(m_idx as u32) as usize;
        } else {
            self.thinking_levels.clear();
            self.selected_thinking_idx = 0;
        }
    }

    /// Applies a [`SelectorAction`] and returns `true` if the resolved [`ModelProvider`] changed.
    pub fn apply_action(&mut self, action: SelectorAction) -> bool {
        if !self.sensitive && !matches!(action, SelectorAction::ApplyLiveDiscovery { .. }) {
            return false;
        }
        let before = self.get_current_provider();
        match action {
            SelectorAction::ToggleProviderDropdown => {
                self.provider_dropdown_open = !self.provider_dropdown_open;
                self.model_dropdown_open = false;
                self.thinking_dropdown_open = false;
                self.model_combo.close();
            }
            SelectorAction::CloseProviderDropdown => {
                self.provider_dropdown_open = false;
            }
            SelectorAction::SelectProvider(p_idx) => {
                if let Some(cur_name) = self.selected_provider_name() {
                    if cur_name == "Ollama"
                        && let Some(m) = self
                            .selected_model_idx
                            .and_then(|i| self.model_list.get(i))
                            .filter(|s| !is_placeholder_model_label(s))
                    {
                        self.last_selected_ollama_model = m.clone();
                    } else if cur_name == "llama.cpp"
                        && let Some(m) = self
                            .selected_model_idx
                            .and_then(|i| self.model_list.get(i))
                            .filter(|s| !is_placeholder_model_label(s))
                    {
                        self.last_selected_llamacpp_model = m.clone();
                    }
                }
                self.select_provider_internal(p_idx);
            }
            SelectorAction::ToggleModelDropdown => {
                self.model_dropdown_open = !self.model_dropdown_open;
                self.provider_dropdown_open = false;
                self.thinking_dropdown_open = false;
                if self.model_dropdown_open {
                    self.model_filter.clear();
                    self.model_filter_edit = TextEdit::new("");
                }
            }
            SelectorAction::ModelFilterChanged(q) => {
                self.model_filter.clone_from(&q);
                if self.model_filter_edit.text != q {
                    self.model_filter_edit = TextEdit::new(&q);
                    let end = self.model_filter_edit.text.len();
                    self.model_filter_edit.set_caret(end);
                }
            }
            SelectorAction::SelectModel(m_idx) => {
                if m_idx < self.model_list.len()
                    && !is_placeholder_model_label(&self.model_list[m_idx])
                {
                    self.selected_model_idx = Some(m_idx);
                    self.model_dropdown_open = false;
                    self.model_combo.close();
                    self.refresh_thinking_for_current_model();
                    if let Some(cur_name) = self.selected_provider_name() {
                        if cur_name == "Ollama" {
                            self.last_selected_ollama_model = self.model_list[m_idx].clone();
                        } else if cur_name == "llama.cpp" {
                            self.last_selected_llamacpp_model = self.model_list[m_idx].clone();
                        }
                    }
                }
            }
            SelectorAction::ToggleThinkingDropdown => {
                if !self.thinking_levels.is_empty() {
                    self.thinking_dropdown_open = !self.thinking_dropdown_open;
                    self.provider_dropdown_open = false;
                    self.model_dropdown_open = false;
                    self.model_combo.close();
                }
            }
            SelectorAction::CloseThinkingDropdown => {
                self.thinking_dropdown_open = false;
            }
            SelectorAction::SelectThinking(t_idx) => {
                if t_idx < self.thinking_levels.len() {
                    self.selected_thinking_idx = t_idx;
                    self.thinking_dropdown_open = false;
                    if self.is_openrouter() {
                        self.last_selected_openrouter_thinking =
                            OpenRouterConfig::thinking_from_dropdown_idx(Some(t_idx as u32));
                    }
                }
            }
            SelectorAction::CustomModelChanged(slug) => {
                self.custom_model_slug = slug.clone();
                if self.custom_model_edit.text != slug {
                    self.custom_model_edit = TextEdit::new(&slug);
                }
                self.last_selected_openrouter_model = slug;
                if !self.is_openrouter() && self.uses_custom_entry() {
                    self.sync_custom_slug_thinking(None);
                }
            }
            SelectorAction::OpenRouterRoutingChanged(routing) => {
                self.openrouter_routing = routing.clone();
                if self.openrouter_routing_edit.text != routing {
                    self.openrouter_routing_edit = TextEdit::new(&routing);
                }
                self.last_selected_openrouter_routing = routing;
            }
            SelectorAction::ApplyLiveDiscovery {
                provider_name,
                result,
            } => {
                if self.selected_provider_name() == Some(provider_name.as_str()) {
                    self.apply_live_discovery_result(result, None);
                }
            }
        }
        self.get_current_provider() != before
    }
}
