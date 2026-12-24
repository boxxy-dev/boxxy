//! Live `GlobalModelSelectorDialog` orchestration for [`LiveSession`]:
//! - Lazy `GlobalModelSelectorHost` lifecycle (`Option<Box<GlobalModelSelectorState>>`, dropped on close)
//! - Character catalog hydration (`CHARACTER_CACHE` → `load_characters()` fallback, incognito filter,
//!   `resolve_character_avatar_path_in`, active pane `CLAIMS_CACHE` pre-selection)
//! - Single-flight `LiveModelsCache` pre-warm (`Ollama`, `llama.cpp`, auto-discovering custom endpoints)
//!   and OAuth account model refresh (`ChatGPT`, `GitHub Copilot`) resting at 0 Hz idle
//! - Bidirectional round-trip persistence with `Preferences → APIs & Subscriptions`.

#![forbid(unsafe_code)]

use boxxy_claw_protocol::character_loader::{
    get_characters_dir, load_characters, resolve_character_avatar_path_in,
};
use boxxy_claw_protocol::characters::{
    CHARACTER_CACHE, CLAIMS_CACHE, CharacterInfo, is_incognito_character,
};
use boxxy_claw_ui::resolve_character_display_name;
use boxxy_model_selection::{
    GlobalModelSelectorHost, GlobalModelSelectorState, ModelDialogAction, ModelDialogOutcome,
    SelectorAction, SingleModelSelectorState,
};
use boxxy_models::{CharacterModelTarget, ModelAssignmentConfig};
use boxxy_preferences::PreferencesLiveControls;
use boxxy_settings::Settings;
use boxxy_themes::app_theme::discover_community_themes;

use crate::live::{LiveEvent, LiveSession};
use crate::startup::TIER2_GIVE_BACK_UNUSED_DELAY;

impl LiveSession {
    /// Opens `PreferencesDialogHost` on an optional category slug (e.g. `Some("apis")`, `Some("mcp")`)
    /// and synchronizes `PreferencesLiveControls` immediately.
    pub(crate) fn open_preferences_category(
        &self,
        category: Option<&str>,
        prefs_controls: &mut PreferencesLiveControls,
        sys_dark: bool,
    ) {
        let settings = (*Settings::load()).clone();
        let community = discover_community_themes();
        let mut host = self.prefs.borrow_mut();
        host.open(settings, category, community);
        if let Some(ref st) = host.inner {
            prefs_controls.open(st, sys_dark);
        }
        drop(host);
        self.load_shader_catalog();
        let _ = self.sync_prefs_characters();
        self.sync_modal_toast_state(false);
    }

    /// Synchronizes `ToastRegionState::set_modal_open` across window modals, `Preferences`, and
    /// `GlobalModelSelectorDialog`.
    pub(crate) fn sync_modal_toast_state(&self, model_dialog_open: bool) {
        let prefs_open = self.prefs.borrow().is_open();
        let mut win = self.window.borrow_mut();
        win.sync_modal_toast_deferral();
        if prefs_open || model_dialog_open {
            win.toast_region.set_modal_open(true);
        }
    }

    /// Builds and opens [`GlobalModelSelectorState`] inside `model_host`, closing `Preferences`
    /// if open, pre-selecting `initial_character_id` (or the active pane's claimed character),
    /// and kicking off background live model discovery, OAuth account model refreshes, and avatar
    /// decodes (0 Hz once settled).
    pub(crate) fn open_model_selection(
        &self,
        model_host: &mut GlobalModelSelectorHost,
        initial_character_id: Option<String>,
        open_dreams: bool,
    ) {
        if self.prefs.borrow().is_open() {
            self.prefs.borrow_mut().close();
        }

        let cached_catalog = CHARACTER_CACHE.load();
        let catalog: Vec<CharacterInfo> = if cached_catalog.is_empty() {
            load_characters().unwrap_or_default()
        } else {
            (**cached_catalog).clone()
        };

        let chars_dir = get_characters_dir().ok();
        let characters: Vec<CharacterModelTarget> = catalog
            .into_iter()
            .filter(|c| !is_incognito_character(&c.config.id))
            .map(|info| {
                let avatar_path = chars_dir
                    .as_ref()
                    .and_then(|d| resolve_character_avatar_path_in(d, &info));
                let display_name = resolve_character_display_name(&info);
                CharacterModelTarget {
                    id: info.config.id,
                    display_name,
                    duties: info.config.duties,
                    color: info.config.color,
                    avatar_path,
                }
            })
            .collect();

        let active_pane_id = self
            .window
            .borrow()
            .active_tab()
            .map(|t| t.terminal.active_pane_id.clone());

        let active_char_id = initial_character_id
            .filter(|id| !id.is_empty() && !is_incognito_character(id))
            .or_else(|| {
                active_pane_id
                    .and_then(|pane_id| {
                        CLAIMS_CACHE
                            .load()
                            .iter()
                            .find(|claim| claim.holder_id == pane_id)
                            .map(|claim| claim.character_id.clone())
                    })
                    .filter(|id| !is_incognito_character(id))
            });

        let settings = Settings::load();
        let config = ModelAssignmentConfig {
            default_claw_model: settings.claw_model.clone(),
            character_models: settings.character_models.clone(),
            memory_model: settings.memory_model.clone(),
            broken_default_notice: settings.default_model_broken_reason(),
            initial_selected_character_id: active_char_id,
            llama_cpp_url: settings.effective_llama_cpp_base_url(),
        };

        let mut dlg = GlobalModelSelectorState::new_with_live_cache(
            config,
            characters,
            settings.ollama_base_url.clone(),
            settings.get_effective_api_keys(),
            settings.openai_compatible_endpoints.clone(),
            model_host.live_cache.clone(),
        );
        if open_dreams {
            dlg.select_dreams_tab();
        }

        model_host.open(dlg);
        self.sync_modal_toast_state(true);

        if let Some(open_dlg) = model_host.state() {
            // 1. Off-thread character avatar decoding (zero disk I/O in `view` or `poll`).
            {
                let tx = self.tx.clone();
                let waker = self.waker.borrow().clone();
                open_dlg.request_avatar_loads(move || {
                    let _ = tx.try_send(LiveEvent::ModelAvatarLoaded);
                    if let Some(ref w) = waker {
                        w();
                    }
                });
            }

            // 2. Pre-warm single-flight live model discovery (`Ollama`, `llama.cpp`, custom `/models`).
            let cache = open_dlg.shared_live_cache.clone();
            for (provider_name, source) in open_dlg.live_discovery_sources() {
                let tx = self.tx.clone();
                let waker = self.waker.borrow().clone();
                cache.fetch(source, move |result| {
                    let _ = tx.try_send(LiveEvent::ModelDiscoveryResult {
                        provider_name,
                        result,
                    });
                    if let Some(ref w) = waker {
                        w();
                    }
                });
            }
        }

        // 3. Background OAuth subscription account model refresh (`ChatGPT` & `GitHub Copilot`).
        if boxxy_ai_core::is_chatgpt_oauth_signed_in() {
            let tx = self.tx.clone();
            let waker = self.waker.borrow().clone();
            boxxy_sys_utils::runtime().spawn(async move {
                if boxxy_ai_core::refresh_chatgpt_account_models()
                    .await
                    .is_ok()
                {
                    let _ = tx.send(LiveEvent::ChatGptModelsRefreshed).await;
                    if let Some(ref w) = waker {
                        w();
                    }
                }
            });
        }
        if boxxy_ai_core::is_copilot_oauth_signed_in() {
            let tx = self.tx.clone();
            let waker = self.waker.borrow().clone();
            boxxy_sys_utils::runtime().spawn(async move {
                if boxxy_ai_core::refresh_copilot_account_models()
                    .await
                    .is_ok()
                {
                    let _ = tx.send(LiveEvent::CopilotModelsRefreshed).await;
                    if let Some(ref w) = waker {
                        w();
                    }
                }
            });
        }
    }

    fn ensure_live_fetch_for_selector(&self, sel: &SingleModelSelectorState) {
        let Some(provider_name) = sel.selected_provider_name().map(str::to_string) else {
            return;
        };
        let Some(source) = sel.live_source_for_selected_provider() else {
            return;
        };
        if sel.live_cache.get_cached(&source).is_some() {
            return;
        }
        let tx = self.tx.clone();
        let waker = self.waker.borrow().clone();
        sel.live_cache.fetch(source, move |result| {
            let _ = tx.try_send(LiveEvent::ModelDiscoveryResult {
                provider_name,
                result,
            });
            if let Some(ref w) = waker {
                w();
            }
        });
    }

    /// Applies an interactive [`ModelDialogAction`], persisting settings on `Done` or
    /// save-and-jumping to `Preferences → APIs & Subscriptions` on `OpenApisSettings`.
    pub(crate) fn apply_model_dialog_action(
        &self,
        model_host: &mut GlobalModelSelectorHost,
        prefs_controls: &mut PreferencesLiveControls,
        sys_dark: bool,
        action: ModelDialogAction,
    ) {
        let switched_provider = matches!(
            action,
            ModelDialogAction::DefaultSelector(SelectorAction::SelectProvider(_))
                | ModelDialogAction::CharacterSelector(SelectorAction::SelectProvider(_))
                | ModelDialogAction::DreamsSelector(SelectorAction::SelectProvider(_))
        );

        let outcome = model_host.apply_action(action);

        if switched_provider && let Some(dlg) = model_host.state() {
            self.ensure_live_fetch_for_selector(&dlg.default_selector);
            self.ensure_live_fetch_for_selector(&dlg.char_selector);
            self.ensure_live_fetch_for_selector(&dlg.dreams_selector);
        }

        let Some(outcome) = outcome else {
            return;
        };

        self.sync_modal_toast_state(false);
        boxxy_sys_utils::memory::schedule_idle_memory_trim(TIER2_GIVE_BACK_UNUSED_DELAY);

        match outcome {
            ModelDialogOutcome::Saved {
                default_claw,
                character_models,
                memory_model,
            } => {
                let _ = Settings::update(|s| {
                    s.claw_model.clone_from(&default_claw);
                    s.character_models.clone_from(&character_models);
                    s.memory_model.clone_from(&memory_model);
                });
            }
            ModelDialogOutcome::OpenApis { saved } => {
                if let Some(payload) = saved {
                    let _ = Settings::update(|s| {
                        s.claw_model.clone_from(&payload.default_claw);
                        s.character_models.clone_from(&payload.character_models);
                        s.memory_model.clone_from(&payload.memory_model);
                    });
                }
                self.open_preferences_category(Some("apis"), prefs_controls, sys_dark);
            }
            ModelDialogOutcome::Cancelled => {}
        }
    }
}
