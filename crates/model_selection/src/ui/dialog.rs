//! Native Rune `GlobalModelSelectorDialog` MVU state & actions:
//! - **`Characters` tab**: mandatory 3-column `Default for all characters` selector gating `Done`
//!   and `Character Overrides`, plus master-detail character override list with `Default`/`Custom`/`Broken`
//!   badges, `PortraitImageCache` circular avatars, and `Use default model` `BoxxySwitch`.
//! - **`Dreams` tab**: `Use default character model` `BoxxySwitch` + vertical `dreams_selector`.

use crate::ui::selector::{
    SelectorAction, SelectorLayout, SelectorOptions, SingleModelSelectorState,
    resolve_provider_api_key,
};
use boxxy_core_widgets::PortraitImageCache;
use boxxy_models::{
    CharacterModelTarget, ModelAssignmentConfig, ModelProvider, OpenAiCompatibleEndpoint,
};
use boxxy_models::{LiveModelSource, LiveModelsCache};
use std::collections::HashMap;
use std::sync::Arc;

/// Active tab inside [`GlobalModelSelectorState`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ModelDialogTab {
    #[default]
    Characters,
    Dreams,
}

/// Visual status badge for a character row's model override.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OverrideBadgeState {
    Default,
    Custom,
    Broken,
}

/// Interactive actions emitted by [`crate::global_model_selector_view`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelDialogAction {
    SelectTab(ModelDialogTab),
    DefaultSelector(SelectorAction),
    SelectCharacter(String),
    ToggleCharacterUseDefault,
    CharacterSelector(SelectorAction),
    ResetAllOverrides,
    ToggleDreamsUseDefault,
    DreamsSelector(SelectorAction),
    OpenApisSettings,
    Done,
    Cancel,
}

/// Validated model assignments saved by [`GlobalModelSelectorState`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModelDialogSavePayload {
    pub default_claw: Option<ModelProvider>,
    pub character_models: HashMap<String, ModelProvider>,
    pub memory_model: Option<ModelProvider>,
}

///Final outcome emitted when the dialog closes or jumps to APIs & Subscriptions.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ModelDialogOutcome {
    Saved {
        default_claw: Option<ModelProvider>,
        character_models: HashMap<String, ModelProvider>,
        memory_model: Option<ModelProvider>,
    },
    OpenApis {
        saved: Option<ModelDialogSavePayload>,
    },
    Cancelled,
}

/// Lazy-mounted host for [`GlobalModelSelectorState`]: allocates zero dialog state at startup,
/// provides a direct `&mut GlobalModelSelectorState` lens for Rune `TextInput` & `Combobox`
/// controls while open, and drops the entire dialog allocation immediately on close.
#[derive(Clone, Default)]
pub struct GlobalModelSelectorHost {
    pub inner: Option<Box<GlobalModelSelectorState>>,
    scratch: Option<Box<GlobalModelSelectorState>>,
    pub avatar_cache: PortraitImageCache,
    pub live_cache: LiveModelsCache,
}

impl GlobalModelSelectorHost {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub fn is_open(&self) -> bool {
        self.inner.as_ref().is_some_and(|s| s.open)
    }

    #[must_use]
    pub fn any_dropdown_open(&self) -> bool {
        self.inner
            .as_ref()
            .is_some_and(|s| s.open && s.any_dropdown_open())
    }

    pub fn open(&mut self, state: GlobalModelSelectorState) {
        self.scratch = None;
        self.inner = Some(Box::new(state.with_avatar_cache(self.avatar_cache.clone())));
    }

    pub fn close(&mut self) {
        self.inner = None;
        self.scratch = None;
    }

    #[must_use]
    pub fn state(&self) -> Option<&GlobalModelSelectorState> {
        self.inner.as_deref().filter(|s| s.open)
    }

    pub fn state_mut_opt(&mut self) -> Option<&mut GlobalModelSelectorState> {
        self.inner.as_deref_mut().filter(|s| s.open)
    }

    /// Total `&mut GlobalModelSelectorState` accessor for Rune `TextInput` / `Combobox` lenses.
    pub fn state_mut(&mut self) -> &mut GlobalModelSelectorState {
        if let Some(ref mut st) = self.inner {
            return st;
        }
        self.scratch.get_or_insert_with(|| {
            Box::new(GlobalModelSelectorState::new(
                ModelAssignmentConfig::default(),
                Vec::new(),
                String::new(),
                HashMap::new(),
                Vec::new(),
            ))
        })
    }

    /// Applies an action to the open dialog; automatically drops the boxed dialog state when an
    /// outcome closes it.
    pub fn apply_action(&mut self, action: ModelDialogAction) -> Option<ModelDialogOutcome> {
        let out = self.inner.as_mut()?.apply_action(action);
        if out.is_some() || self.inner.as_ref().is_some_and(|s| !s.open) {
            self.close();
        }
        out
    }
}

/// Pure-Rust MVU state for the global Model Selection dialog.
#[derive(Clone)]
pub struct GlobalModelSelectorState {
    pub open: bool,
    pub active_tab: ModelDialogTab,
    pub default_selector: SingleModelSelectorState,
    pub char_selector: SingleModelSelectorState,
    pub dreams_selector: SingleModelSelectorState,
    pub characters: Vec<CharacterModelTarget>,
    pub draft_overrides: HashMap<String, ModelProvider>,
    pub selected_char_id: Option<String>,
    pub dreams_use_default: bool,
    pub broken_default_notice: Option<String>,
    pub avatar_cache: PortraitImageCache,
    pub shared_live_cache: LiveModelsCache,
    custom_endpoints: Vec<OpenAiCompatibleEndpoint>,
    pub last_outcome: Option<ModelDialogOutcome>,
}

impl GlobalModelSelectorState {
    #[must_use]
    pub fn new(
        config: ModelAssignmentConfig,
        characters: Vec<CharacterModelTarget>,
        ollama_url: String,
        api_keys: HashMap<String, String>,
        custom_endpoints: Vec<OpenAiCompatibleEndpoint>,
    ) -> Self {
        Self::new_with_live_cache(
            config,
            characters,
            ollama_url,
            api_keys,
            custom_endpoints,
            LiveModelsCache::new(),
        )
    }

    #[must_use]
    pub fn new_with_live_cache(
        config: ModelAssignmentConfig,
        characters: Vec<CharacterModelTarget>,
        ollama_url: String,
        api_keys: HashMap<String, String>,
        custom_endpoints: Vec<OpenAiCompatibleEndpoint>,
        shared_cache: LiveModelsCache,
    ) -> Self {
        let llama_cpp_url = if !config.llama_cpp_url.trim().is_empty() {
            config.llama_cpp_url.clone()
        } else {
            boxxy_sys_utils::env::llamacpp_api_base_url().unwrap_or_default()
        };

        let default_selector = SingleModelSelectorState::new(
            config.default_claw_model.clone(),
            ollama_url.clone(),
            api_keys.clone(),
            custom_endpoints.clone(),
            SelectorOptions {
                layout: SelectorLayout::Horizontal,
                allow_none: true,
                llama_cpp_url: llama_cpp_url.clone(),
                live_cache: Some(shared_cache.clone()),
                ollama_cache: None,
            },
        );

        let char_selector = SingleModelSelectorState::new(
            config.default_claw_model.clone(),
            ollama_url.clone(),
            api_keys.clone(),
            custom_endpoints.clone(),
            SelectorOptions {
                layout: SelectorLayout::Vertical,
                allow_none: false,
                llama_cpp_url: llama_cpp_url.clone(),
                live_cache: Some(shared_cache.clone()),
                ollama_cache: None,
            },
        );

        let dreams_has_custom = config.memory_model.is_some();
        let dreams_seed = config
            .memory_model
            .clone()
            .or_else(|| config.default_claw_model.clone());
        let mut dreams_selector = SingleModelSelectorState::new(
            dreams_seed,
            ollama_url,
            api_keys,
            custom_endpoints.clone(),
            SelectorOptions {
                layout: SelectorLayout::Vertical,
                allow_none: false,
                llama_cpp_url,
                live_cache: Some(shared_cache.clone()),
                ollama_cache: None,
            },
        );
        dreams_selector.sensitive = dreams_has_custom;

        let selected_char_id = config
            .initial_selected_character_id
            .filter(|wanted| characters.iter().any(|c| &c.id == wanted))
            .or_else(|| characters.first().map(|c| c.id.clone()));

        let mut st = Self {
            open: true,
            active_tab: ModelDialogTab::Characters,
            default_selector,
            char_selector,
            dreams_selector,
            characters,
            draft_overrides: config.character_models,
            selected_char_id,
            dreams_use_default: !dreams_has_custom,
            broken_default_notice: config.broken_default_notice,
            avatar_cache: PortraitImageCache::new(),
            shared_live_cache: shared_cache,
            custom_endpoints,
            last_outcome: None,
        };
        st.sync_detail_panel();
        st
    }

    /// Shares an existing [`PortraitImageCache`] with the dialog so pre-warmed character avatars
    /// render on Frame 1 with zero re-decodes.
    #[must_use]
    pub fn with_avatar_cache(mut self, cache: PortraitImageCache) -> Self {
        self.avatar_cache = cache;
        self
    }

    /// Switches the dialog's top-level view directly to the **Dreams** tab.
    pub fn select_dreams_tab(&mut self) {
        self.active_tab = ModelDialogTab::Dreams;
        self.close_all_dropdowns();
    }

    /// Schedules off-thread `boxxy-assets` avatar decoding for every character with an `avatar_path`,
    /// invoking `on_ready` on worker completion so Rune wakes with zero disk I/O in `view` or `poll`.
    pub fn request_avatar_loads(&self, on_ready: impl Fn() + Send + Sync + 'static) {
        let cb = Arc::new(on_ready);
        for ch in &self.characters {
            if let Some(ref path) = ch.avatar_path {
                let notify = Arc::clone(&cb);
                self.avatar_cache
                    .request_load(path.clone(), move || notify());
            }
        }
    }

    /// Returns all `(provider_name, LiveModelSource)` endpoints (`Ollama`, `llama.cpp`, and enabled
    /// auto-discovering custom endpoints) to pre-warm once when the dialog opens.
    #[must_use]
    pub fn live_discovery_sources(&self) -> Vec<(String, LiveModelSource)> {
        let mut sources = Vec::with_capacity(2 + self.custom_endpoints.len());
        sources.push((
            "Ollama".to_string(),
            LiveModelSource::ollama(&self.default_selector.ollama_url),
        ));
        let llama_key = self
            .default_selector
            .resolve_provider_key("llama.cpp", None);
        sources.push((
            "llama.cpp".to_string(),
            LiveModelSource::llama_cpp(&self.default_selector.llama_cpp_url, &llama_key),
        ));
        for ep in &self.custom_endpoints {
            if ep.enabled && ep.auto_discover_models && !ep.base_url.trim().is_empty() {
                let ep_key = resolve_provider_api_key(
                    &self.default_selector.api_keys,
                    &ep.name,
                    ep.api_key_env.as_deref(),
                );
                if !ep.requires_api_key || !ep_key.is_empty() {
                    sources.push((
                        ep.name.clone(),
                        LiveModelSource::openai_compatible(&ep.name, &ep.base_url, &ep_key),
                    ));
                }
            }
        }
        sources
    }

    /// Broadcasts a completed live discovery payload across all 3 selectors.
    pub fn apply_live_discovery(
        &mut self,
        provider_name: &str,
        result: Result<Vec<String>, String>,
    ) {
        let def_changed = self
            .default_selector
            .apply_action(SelectorAction::ApplyLiveDiscovery {
                provider_name: provider_name.to_string(),
                result: result.clone(),
            });
        let char_changed = self
            .char_selector
            .apply_action(SelectorAction::ApplyLiveDiscovery {
                provider_name: provider_name.to_string(),
                result: result.clone(),
            });
        let _ = self
            .dreams_selector
            .apply_action(SelectorAction::ApplyLiveDiscovery {
                provider_name: provider_name.to_string(),
                result,
            });
        if def_changed {
            self.sync_detail_panel();
            self.sync_dreams_mirror();
        } else if char_changed
            && !self.selected_character_uses_default()
            && let Some(id) = self.selected_char_id.clone()
            && let Some(mp) = self.char_selector.get_current_provider()
        {
            self.draft_overrides.insert(id, mp);
        }
    }

    /// Re-syncs any selector currently displaying `"ChatGPT"` after live account models load.
    pub fn refresh_chatgpt_models(&mut self) {
        self.default_selector.refresh_chatgpt_models_if_selected();
        self.char_selector.refresh_chatgpt_models_if_selected();
        self.dreams_selector.refresh_chatgpt_models_if_selected();
    }

    /// Re-syncs any selector currently displaying `"GitHub Copilot"` after live account models load.
    pub fn refresh_copilot_models(&mut self) {
        self.default_selector.refresh_copilot_models_if_selected();
        self.char_selector.refresh_copilot_models_if_selected();
        self.dreams_selector.refresh_copilot_models_if_selected();
    }

    /// Returns `true` when any dropdown/combobox popover inside the dialog is currently open.
    #[must_use]
    pub fn any_dropdown_open(&self) -> bool {
        match self.active_tab {
            ModelDialogTab::Characters => {
                self.default_selector.any_dropdown_open() || self.char_selector.any_dropdown_open()
            }
            ModelDialogTab::Dreams => self.dreams_selector.any_dropdown_open(),
        }
    }

    fn close_all_dropdowns(&mut self) {
        for sel in [
            &mut self.default_selector,
            &mut self.char_selector,
            &mut self.dreams_selector,
        ] {
            sel.provider_dropdown_open = false;
            sel.model_dropdown_open = false;
            sel.thinking_dropdown_open = false;
            sel.model_combo.close();
        }
    }

    /// Mandatory Default rule: `Done` and `Character Overrides` unlock only when a valid
    /// global default model is selected.
    #[must_use]
    pub fn can_confirm(&self) -> bool {
        self.default_selector.get_current_provider().is_some()
    }

    /// Collects the validated model assignment payload if a mandatory global Default model is set.
    #[must_use]
    pub fn collect_valid_payload(&self) -> Option<ModelDialogSavePayload> {
        let def = self.default_selector.get_current_provider()?;
        let mem = if self.dreams_use_default {
            None
        } else {
            self.dreams_selector.get_current_provider()
        };
        Some(ModelDialogSavePayload {
            default_claw: Some(def),
            character_models: self.draft_overrides.clone(),
            memory_model: mem,
        })
    }

    #[must_use]
    pub fn badge_for_character(&self, id: &str) -> OverrideBadgeState {
        match self.draft_overrides.get(id) {
            None => OverrideBadgeState::Default,
            Some(mp) if self.char_selector.has_provider_named(mp.provider_name()) => {
                OverrideBadgeState::Custom
            }
            Some(_) => OverrideBadgeState::Broken,
        }
    }

    #[must_use]
    pub fn selected_character(&self) -> Option<&CharacterModelTarget> {
        let id = self.selected_char_id.as_deref()?;
        self.characters.iter().find(|c| c.id == id)
    }

    #[must_use]
    pub fn selected_character_uses_default(&self) -> bool {
        let Some(id) = self.selected_char_id.as_deref() else {
            return true;
        };
        !self.draft_overrides.contains_key(id)
    }

    fn sync_detail_panel(&mut self) {
        let has_default = self.can_confirm();
        let Some(id) = self.selected_char_id.clone() else {
            self.char_selector.sensitive = false;
            return;
        };
        match self.draft_overrides.get(&id).cloned() {
            None => {
                self.char_selector
                    .set_model_provider(self.default_selector.get_current_provider());
                self.char_selector.sensitive = false;
            }
            Some(mp) => {
                self.char_selector.set_model_provider(Some(mp));
                self.char_selector.sensitive = has_default;
            }
        }
    }

    fn sync_dreams_mirror(&mut self) {
        if self.dreams_use_default {
            self.dreams_selector
                .set_model_provider(self.default_selector.get_current_provider());
            self.dreams_selector.sensitive = false;
        } else {
            self.dreams_selector.sensitive = true;
        }
    }

    /// Applies an interactive [`ModelDialogAction`] and returns `Some(ModelDialogOutcome)`
    /// when the dialog finishes.
    pub fn apply_action(&mut self, action: ModelDialogAction) -> Option<ModelDialogOutcome> {
        match action {
            ModelDialogAction::SelectTab(tab) => {
                if self.active_tab != tab {
                    self.active_tab = tab;
                    self.close_all_dropdowns();
                }
                None
            }
            ModelDialogAction::DefaultSelector(sel_act) => {
                let changed = self.default_selector.apply_action(sel_act);
                if changed {
                    self.sync_detail_panel();
                    self.sync_dreams_mirror();
                }
                None
            }
            ModelDialogAction::SelectCharacter(id) => {
                if self.characters.iter().any(|c| c.id == id) {
                    self.selected_char_id = Some(id);
                    self.sync_detail_panel();
                }
                None
            }
            ModelDialogAction::ToggleCharacterUseDefault => {
                if !self.can_confirm() {
                    return None;
                }
                let Some(id) = self.selected_char_id.clone() else {
                    return None;
                };
                if self.draft_overrides.contains_key(&id) {
                    self.draft_overrides.remove(&id);
                } else {
                    let seed = self
                        .default_selector
                        .get_current_provider()
                        .or_else(|| self.char_selector.get_current_provider());
                    self.char_selector.set_model_provider(seed);
                    if let Some(chosen) = self.char_selector.get_current_provider() {
                        self.draft_overrides.insert(id, chosen);
                    }
                }
                self.sync_detail_panel();
                None
            }
            ModelDialogAction::CharacterSelector(sel_act) => {
                if !self.can_confirm() || self.selected_character_uses_default() {
                    return None;
                }
                let changed = self.char_selector.apply_action(sel_act);
                if changed
                    && let Some(id) = self.selected_char_id.clone()
                    && let Some(mp) = self.char_selector.get_current_provider()
                {
                    self.draft_overrides.insert(id, mp);
                }
                None
            }
            ModelDialogAction::ResetAllOverrides => {
                self.draft_overrides.clear();
                self.sync_detail_panel();
                None
            }
            ModelDialogAction::ToggleDreamsUseDefault => {
                self.dreams_use_default = !self.dreams_use_default;
                if !self.dreams_use_default && self.dreams_selector.get_current_provider().is_none()
                {
                    self.dreams_selector
                        .set_model_provider(self.default_selector.get_current_provider());
                }
                self.sync_dreams_mirror();
                None
            }
            ModelDialogAction::DreamsSelector(sel_act) => {
                if !self.dreams_use_default {
                    let _ = self.dreams_selector.apply_action(sel_act);
                }
                None
            }
            ModelDialogAction::OpenApisSettings => {
                let saved = self.collect_valid_payload();
                self.close_all_dropdowns();
                self.open = false;
                let out = ModelDialogOutcome::OpenApis { saved };
                self.last_outcome = Some(out.clone());
                Some(out)
            }
            ModelDialogAction::Done => {
                let payload = self.collect_valid_payload()?;
                self.close_all_dropdowns();
                self.open = false;
                let out = ModelDialogOutcome::Saved {
                    default_claw: payload.default_claw,
                    character_models: payload.character_models,
                    memory_model: payload.memory_model,
                };
                self.last_outcome = Some(out.clone());
                Some(out)
            }
            ModelDialogAction::Cancel => {
                self.close_all_dropdowns();
                self.open = false;
                let out = ModelDialogOutcome::Cancelled;
                self.last_outcome = Some(out.clone());
                Some(out)
            }
        }
    }
}
