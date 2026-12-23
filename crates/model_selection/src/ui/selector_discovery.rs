//! Live `/models` discovery synchronization (`Ollama`, `llama.cpp`, and auto-discovering
//! custom OpenAI-compatible endpoints) for [`SingleModelSelectorState`].

use crate::ui::selector::{
    LiveDiscoveryStatus, SingleModelSelectorState, is_placeholder_model_label,
};
use boxxy_models::LiveModelSource;
use boxxy_models::ModelProvider;

impl SingleModelSelectorState {
    /// Returns the [`LiveModelSource`] when the currently selected provider uses live `/models`
    /// discovery (`Ollama`, `llama.cpp`, or an auto-discovering custom endpoint).
    #[must_use]
    pub fn live_source_for_selected_provider(&self) -> Option<LiveModelSource> {
        let p_idx = self.selected_provider_idx?;
        let p = &self.providers[p_idx];
        if p.name() == "Ollama" {
            Some(LiveModelSource::ollama(&self.ollama_url))
        } else if p.name() == "llama.cpp" {
            let key = self.resolve_provider_key("llama.cpp", None);
            Some(LiveModelSource::llama_cpp(&self.llama_cpp_url, &key))
        } else if let Some(ep) = p.auto_discover_endpoint() {
            let key = self.resolve_provider_key(&ep.name, ep.api_key_env.as_deref());
            Some(LiveModelSource::openai_compatible(
                &ep.name,
                &ep.base_url,
                &key,
            ))
        } else {
            None
        }
    }

    pub(super) fn sync_live_status_from_cache(&mut self, explicit_target: Option<&ModelProvider>) {
        let Some(src) = self.live_source_for_selected_provider() else {
            self.live_status = LiveDiscoveryStatus::Idle;
            return;
        };
        match self.live_cache.get_cached(&src) {
            Some(res) => self.apply_live_discovery_result(res, explicit_target),
            None => self.live_status = LiveDiscoveryStatus::Loading,
        }
    }

    pub(super) fn apply_live_discovery_result(
        &mut self,
        result: Result<Vec<String>, String>,
        explicit_target: Option<&ModelProvider>,
    ) {
        let Some(p_idx) = self.selected_provider_idx else {
            return;
        };
        let is_custom_auto = self.providers[p_idx].auto_discover_endpoint().is_some();
        if is_custom_auto {
            self.apply_custom_endpoint_live_models(p_idx, result, explicit_target);
        } else {
            let offline_label = match self.providers[p_idx].name() {
                "Ollama" => "Ollama Offline",
                "llama.cpp" => "llama.cpp Offline",
                _ => "Endpoint Offline",
            };
            self.apply_simple_live_models(offline_label, result, explicit_target);
        }
    }

    fn apply_simple_live_models(
        &mut self,
        offline_label: &str,
        result: Result<Vec<String>, String>,
        explicit_target: Option<&ModelProvider>,
    ) {
        let prov_name = self.selected_provider_name().unwrap_or_default();
        let current_model = match (prov_name, explicit_target) {
            ("Ollama", Some(ModelProvider::Ollama(target)))
            | ("llama.cpp", Some(ModelProvider::LlamaCpp(target))) => target.clone(),
            ("Ollama", _) if !self.last_selected_ollama_model.is_empty() => {
                self.last_selected_ollama_model.clone()
            }
            ("llama.cpp", _) if !self.last_selected_llamacpp_model.is_empty() => {
                self.last_selected_llamacpp_model.clone()
            }
            _ => self
                .selected_model_idx
                .and_then(|i| self.model_list.get(i))
                .filter(|s| !is_placeholder_model_label(s))
                .cloned()
                .unwrap_or_default(),
        };

        match result {
            Err(err) => {
                self.model_list = vec![offline_label.to_string()];
                self.selected_model_idx = Some(0);
                self.thinking_levels.clear();
                self.selected_thinking_idx = 0;
                self.live_status = LiveDiscoveryStatus::Offline(err);
            }
            Ok(fetched) if fetched.is_empty() => {
                self.model_list = vec!["No models found".to_string()];
                self.selected_model_idx = Some(0);
                self.thinking_levels.clear();
                self.selected_thinking_idx = 0;
                self.live_status = LiveDiscoveryStatus::Ready(0);
            }
            Ok(mut fetched) => {
                let count = fetched.len();
                let found_pos =
                    if !current_model.is_empty() && !is_placeholder_model_label(&current_model) {
                        if let Some(pos) = fetched.iter().position(|m| m == &current_model) {
                            pos
                        } else {
                            fetched.insert(0, current_model);
                            0
                        }
                    } else {
                        0
                    };
                self.model_list = fetched;
                self.selected_model_idx = Some(found_pos);
                self.live_status = LiveDiscoveryStatus::Ready(count);
                self.refresh_thinking_for_current_model();
            }
        }
    }

    fn apply_custom_endpoint_live_models(
        &mut self,
        p_idx: usize,
        result: Result<Vec<String>, String>,
        explicit_target: Option<&ModelProvider>,
    ) {
        let preserved = explicit_target
            .cloned()
            .or_else(|| self.get_current_provider());
        let has_static = self.providers[p_idx]
            .auto_discover_endpoint()
            .is_some_and(|ep| !ep.models.is_empty());

        match result {
            Ok(ids) => {
                let count = ids.len();
                self.providers[p_idx].apply_discovered_models(&ids);
                if !has_static && ids.is_empty() && preserved.is_none() {
                    self.model_list = vec!["No models found".to_string()];
                    self.selected_model_idx = Some(0);
                    self.thinking_levels.clear();
                    self.selected_thinking_idx = 0;
                } else {
                    let mut models = self.providers[p_idx].get_models();
                    if let Some(ref target) = preserved
                        && let Some(sync) =
                            self.providers[p_idx].resolve_selection(target, &mut models)
                    {
                        self.model_list = models;
                        self.selected_model_idx = Some(sync.model_idx as usize);
                        self.thinking_levels = sync.thinking_levels;
                        self.selected_thinking_idx = sync.thinking_idx.unwrap_or(0) as usize;
                    } else {
                        self.model_list = models;
                        self.selected_model_idx = (!self.model_list.is_empty()).then_some(0);
                        self.refresh_thinking_for_current_model();
                    }
                }
                self.live_status = LiveDiscoveryStatus::Ready(count);
            }
            Err(err) => {
                if !has_static && preserved.is_none() {
                    self.model_list = vec!["Endpoint Offline".to_string()];
                    self.selected_model_idx = Some(0);
                    self.thinking_levels.clear();
                    self.selected_thinking_idx = 0;
                }
                self.live_status = LiveDiscoveryStatus::Offline(err);
            }
        }
    }
}
