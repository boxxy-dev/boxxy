use crate::models::{
    ModelProvider, OpenAiCompatibleEndpoint, OpenRouterConfig, ThinkingLevel,
    catalog_thinking_levels_for_any_slug,
};
use crate::registry::{AiProvider, get_providers_with_custom};
use crate::ui::live_cache::{LiveModelSource, LiveModelsCache, OllamaTagsCache};
use gtk4 as gtk;
use gtk4::prelude::*;
use std::cell::{Cell, RefCell};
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

fn is_placeholder_model_label(label: &str) -> bool {
    NON_SELECTABLE_PLACEHOLDERS.contains(&label)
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

/// Configuration options for [`SingleModelSelector`].
#[derive(Clone)]
pub struct SelectorOptions {
    pub layout: SelectorLayout,
    /// When `true`, prepends `"Select a provider…"` at index 0 so `None` can be represented.
    /// When `false`, only real providers appear in the dropdown (used when an explicit
    /// `"Use default model"` switch already owns the `None` state).
    pub allow_none: bool,
    /// Configured `llama.cpp` (`llama-server`) base URL (falls back to `http://localhost:8080/v1` when blank).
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

#[derive(Clone)]
pub struct SingleModelSelector {
    widget: gtk::Box,
    updating: Rc<Cell<bool>>,
    inner: Rc<RefCell<SingleModelSelectorInner>>,
}

struct SingleModelSelectorInner {
    layout: SelectorLayout,
    allow_none: bool,
    provider_dropdown: gtk::DropDown,
    model_col: gtk::Box,
    model_dropdown: gtk::DropDown,
    model_entry: gtk::Entry,
    options_vbox: gtk::Box,
    thinking_dropdown: gtk::DropDown,
    openrouter_routing_col: gtk::Box,
    provider_routing_entry: gtk::Entry,
    model_list: gtk::StringList,
    thinking_list: gtk::StringList,
    live_cache: LiveModelsCache,
    ollama_url: String,
    llama_cpp_url: String,
    api_keys: HashMap<String, String>,
    discovery_gen: Rc<Cell<u64>>,
    providers: Vec<Box<dyn AiProvider>>,
    last_selected_ollama_model: String,
    last_selected_llamacpp_model: String,
    last_selected_openrouter_model: String,
    last_selected_openrouter_thinking: Option<ThinkingLevel>,
    last_selected_openrouter_routing: String,
    on_change_callback: Option<Rc<dyn Fn()>>,
}

impl SingleModelSelectorInner {
    fn bump_discovery_gen(&self) -> u64 {
        let next = self.discovery_gen.get().wrapping_add(1);
        self.discovery_gen.set(next);
        next
    }

    fn resolve_provider_key(&self, provider_name: &str, env_fallback: Option<&str>) -> String {
        if let Some(val) = self
            .api_keys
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

    fn selected_provider_index(&self) -> Option<usize> {
        let raw = self.provider_dropdown.selected();
        if raw == gtk::INVALID_LIST_POSITION {
            return None;
        }
        if self.allow_none {
            if raw == 0 {
                None
            } else {
                let idx = (raw - 1) as usize;
                (idx < self.providers.len()).then_some(idx)
            }
        } else {
            let idx = raw as usize;
            (idx < self.providers.len()).then_some(idx)
        }
    }

    const fn provider_dropdown_pos(&self, p_idx: usize) -> u32 {
        if self.allow_none {
            (p_idx + 1) as u32
        } else {
            p_idx as u32
        }
    }

    fn apply_empty_selection_ui(&self) {
        self.model_list.splice(0, self.model_list.n_items(), &[]);
        self.thinking_list
            .splice(0, self.thinking_list.n_items(), &[]);
        self.model_entry.set_visible(false);
        self.openrouter_routing_col.set_visible(false);

        if self.layout == SelectorLayout::Horizontal {
            self.model_col.set_visible(true);
            self.model_dropdown.set_visible(true);
            self.model_list.append("—");
            self.model_dropdown.set_selected(0);
            self.model_dropdown.set_sensitive(false);

            self.options_vbox.set_visible(true);
            self.thinking_list.append("—");
            self.thinking_dropdown.set_selected(0);
            self.thinking_dropdown.set_sensitive(false);
        } else {
            self.model_col.set_visible(false);
            self.options_vbox.set_visible(false);
        }
    }

    fn apply_thinking_levels(&self, levels: &[String], selected_idx: u32) {
        self.thinking_list
            .splice(0, self.thinking_list.n_items(), &[]);
        if levels.is_empty() {
            self.thinking_list.append("Default");
            self.thinking_dropdown.set_selected(0);
            self.thinking_dropdown.set_sensitive(false);
            self.options_vbox.set_visible(true);
        } else {
            for level in levels {
                self.thinking_list.append(level);
            }
            let safe_idx = selected_idx.min(levels.len().saturating_sub(1) as u32);
            self.thinking_dropdown.set_selected(safe_idx);
            self.thinking_dropdown.set_sensitive(true);
            self.options_vbox.set_visible(true);
        }
    }
}

impl SingleModelSelector {
    pub fn new<F: Fn(Option<ModelProvider>) + 'static>(
        initial: Option<ModelProvider>,
        ollama_url: String,
        api_keys: HashMap<String, String>,
        on_change: F,
    ) -> Self {
        Self::new_with_custom(initial, ollama_url, api_keys, Vec::new(), on_change)
    }

    pub fn new_with_custom<F: Fn(Option<ModelProvider>) + 'static>(
        initial: Option<ModelProvider>,
        ollama_url: String,
        api_keys: HashMap<String, String>,
        custom_endpoints: Vec<OpenAiCompatibleEndpoint>,
        on_change: F,
    ) -> Self {
        Self::new_with_options(
            initial,
            ollama_url,
            api_keys,
            custom_endpoints,
            SelectorOptions::default(),
            on_change,
        )
    }

    #[allow(clippy::too_many_lines)]
    pub fn new_with_options<F: Fn(Option<ModelProvider>) + 'static>(
        initial: Option<ModelProvider>,
        ollama_url: String,
        api_keys: HashMap<String, String>,
        custom_endpoints: Vec<OpenAiCompatibleEndpoint>,
        options: SelectorOptions,
        on_change: F,
    ) -> Self {
        let providers: Vec<Box<dyn AiProvider>> = get_providers_with_custom(&custom_endpoints)
            .into_iter()
            .filter(|p| {
                !p.requires_api_key()
                    || api_keys
                        .get(p.name())
                        .map(|k| !k.is_empty())
                        .unwrap_or(false)
            })
            .collect();

        let live_cache = options
            .live_cache
            .or_else(|| options.ollama_cache.map(|c| c.live_cache().clone()))
            .unwrap_or_default();
        let llama_cpp_url = if !options.llama_cpp_url.trim().is_empty() {
            options.llama_cpp_url
        } else {
            boxxy_sys_utils::env::llamacpp_api_base_url().unwrap_or_default()
        };
        let updating = Rc::new(Cell::new(false));
        let discovery_gen = Rc::new(Cell::new(0_u64));

        let columns_orientation = match options.layout {
            SelectorLayout::Vertical => gtk::Orientation::Vertical,
            SelectorLayout::Horizontal => gtk::Orientation::Horizontal,
        };
        let main_box = gtk::Box::new(gtk::Orientation::Vertical, 10);
        main_box.set_hexpand(true);

        if providers.is_empty() {
            let empty_label = gtk::Label::new(Some(
                "No configured AI providers found. Add an API key or sign in below.",
            ));
            empty_label.set_justify(gtk::Justification::Center);
            empty_label.set_wrap(true);
            empty_label.add_css_class("dim-label");
            empty_label.set_margin_top(12);
            empty_label.set_margin_bottom(12);
            empty_label.set_hexpand(true);
            main_box.append(&empty_label);

            return Self {
                widget: main_box,
                updating,
                inner: Rc::new(RefCell::new(SingleModelSelectorInner {
                    layout: options.layout,
                    allow_none: options.allow_none,
                    provider_dropdown: gtk::DropDown::new(
                        None::<gtk::StringList>,
                        None::<&gtk::Expression>,
                    ),
                    model_col: gtk::Box::new(gtk::Orientation::Vertical, 4),
                    model_dropdown: gtk::DropDown::new(
                        None::<gtk::StringList>,
                        None::<&gtk::Expression>,
                    ),
                    model_entry: gtk::Entry::new(),
                    options_vbox: gtk::Box::new(gtk::Orientation::Vertical, 4),
                    thinking_dropdown: gtk::DropDown::new(
                        None::<gtk::StringList>,
                        None::<&gtk::Expression>,
                    ),
                    openrouter_routing_col: gtk::Box::new(gtk::Orientation::Vertical, 4),
                    provider_routing_entry: gtk::Entry::new(),
                    model_list: gtk::StringList::new(&[]),
                    thinking_list: gtk::StringList::new(&[]),
                    live_cache,
                    ollama_url,
                    llama_cpp_url,
                    api_keys,
                    discovery_gen,
                    providers: vec![],
                    last_selected_ollama_model: String::new(),
                    last_selected_llamacpp_model: String::new(),
                    last_selected_openrouter_model: String::new(),
                    last_selected_openrouter_thinking: None,
                    last_selected_openrouter_routing: String::new(),
                    on_change_callback: None,
                })),
            };
        }

        // 1. Provider Column
        let provider_col = gtk::Box::new(gtk::Orientation::Vertical, 4);
        provider_col.set_hexpand(true);
        let provider_label = gtk::Label::new(Some("Provider"));
        provider_label.set_halign(gtk::Align::Start);
        provider_label.add_css_class("caption");
        provider_label.add_css_class("dim-label");

        let mut provider_names = Vec::with_capacity(providers.len() + 1);
        if options.allow_none {
            provider_names.push("Select a provider…".to_string());
        }
        provider_names.extend(providers.iter().map(|p| p.name().to_string()));
        let provider_names_refs: Vec<&str> = provider_names.iter().map(String::as_str).collect();
        let provider_list = gtk::StringList::new(&provider_names_refs);
        let provider_dropdown = gtk::DropDown::new(Some(provider_list), None::<&gtk::Expression>);
        provider_dropdown.set_hexpand(true);
        provider_col.append(&provider_label);
        provider_col.append(&provider_dropdown);

        // 2. Model Column
        let model_col = gtk::Box::new(gtk::Orientation::Vertical, 4);
        model_col.set_hexpand(true);
        let model_label = gtk::Label::new(Some("Model"));
        model_label.set_halign(gtk::Align::Start);
        model_label.add_css_class("caption");
        model_label.add_css_class("dim-label");
        let model_list = gtk::StringList::new(&[]);
        let model_expr = gtk::PropertyExpression::new(
            gtk::StringObject::static_type(),
            None::<&gtk::Expression>,
            "string",
        );
        let model_dropdown = gtk::DropDown::new(Some(model_list.clone()), Some(model_expr));
        model_dropdown.set_enable_search(true);
        model_dropdown.set_search_match_mode(gtk::StringFilterMatchMode::Substring);
        model_dropdown.set_hexpand(true);

        let model_entry = gtk::Entry::builder()
            .placeholder_text("e.g. anthropic/claude-sonnet-4.6")
            .hexpand(true)
            .visible(false)
            .build();

        model_col.append(&model_label);
        model_col.append(&model_dropdown);
        model_col.append(&model_entry);

        // 3. Thinking Level Column
        let options_vbox = gtk::Box::new(gtk::Orientation::Vertical, 4);
        options_vbox.set_hexpand(true);
        let thinking_label = gtk::Label::new(Some("Thinking Level"));
        thinking_label.set_halign(gtk::Align::Start);
        thinking_label.add_css_class("caption");
        thinking_label.add_css_class("dim-label");
        let thinking_list = gtk::StringList::new(&[]);
        let thinking_dropdown =
            gtk::DropDown::new(Some(thinking_list.clone()), None::<&gtk::Expression>);
        thinking_dropdown.set_hexpand(true);

        options_vbox.append(&thinking_label);
        options_vbox.append(&thinking_dropdown);

        let columns_box = gtk::Box::new(columns_orientation, 10);
        columns_box.set_hexpand(true);
        columns_box.append(&provider_col);
        columns_box.append(&model_col);
        columns_box.append(&options_vbox);

        // 4. Optional OpenRouter Upstream Provider Routing Row (shown strictly when OpenRouter is selected)
        let openrouter_routing_col = gtk::Box::new(gtk::Orientation::Vertical, 4);
        openrouter_routing_col.set_hexpand(true);
        openrouter_routing_col.set_visible(false);
        let routing_label = gtk::Label::new(Some("Provider Routing (Optional)"));
        routing_label.set_halign(gtk::Align::Start);
        routing_label.add_css_class("caption");
        routing_label.add_css_class("dim-label");
        let provider_routing_entry = gtk::Entry::builder()
            .placeholder_text("Auto (e.g. google-vertex, fireworks)")
            .hexpand(true)
            .build();
        openrouter_routing_col.append(&routing_label);
        openrouter_routing_col.append(&provider_routing_entry);

        main_box.append(&columns_box);
        main_box.append(&openrouter_routing_col);

        let inner = Rc::new(RefCell::new(SingleModelSelectorInner {
            layout: options.layout,
            allow_none: options.allow_none,
            provider_dropdown: provider_dropdown.clone(),
            model_col,
            model_dropdown: model_dropdown.clone(),
            model_entry: model_entry.clone(),
            options_vbox,
            thinking_dropdown: thinking_dropdown.clone(),
            openrouter_routing_col,
            provider_routing_entry: provider_routing_entry.clone(),
            model_list,
            thinking_list,
            live_cache,
            ollama_url,
            llama_cpp_url,
            api_keys,
            discovery_gen,
            providers,
            last_selected_ollama_model: if let Some(ModelProvider::Ollama(ref m)) = initial {
                m.clone()
            } else {
                String::new()
            },
            last_selected_llamacpp_model: if let Some(ModelProvider::LlamaCpp(ref m)) = initial {
                m.clone()
            } else {
                String::new()
            },
            last_selected_openrouter_model: match &initial {
                Some(ModelProvider::OpenRouter(cfg)) => cfg.model.clone(),
                Some(ModelProvider::OpenAiCompatible { model_id, .. }) => model_id.clone(),
                _ => String::new(),
            },
            last_selected_openrouter_thinking: match &initial {
                Some(ModelProvider::OpenRouter(cfg)) => cfg.thinking,
                _ => None,
            },
            last_selected_openrouter_routing: match &initial {
                Some(ModelProvider::OpenRouter(cfg)) => {
                    cfg.provider_routing.clone().unwrap_or_default()
                }
                _ => String::new(),
            },
            on_change_callback: None,
        }));

        let self_ = Self {
            widget: main_box,
            updating: updating.clone(),
            inner,
        };

        let on_change = Rc::new(on_change);
        let update_state: Rc<dyn Fn()> = {
            let s_clone = self_.clone();
            let on_change = on_change.clone();
            Rc::new(move || {
                if s_clone.updating.get() {
                    return;
                }
                let current = s_clone.get_current_provider();
                if let Some(ref prov) = current {
                    match prov {
                        ModelProvider::Ollama(name) if name.is_empty() => return,
                        ModelProvider::Ollama(name) => {
                            if let Ok(mut inner_mut) = s_clone.inner.try_borrow_mut() {
                                inner_mut.last_selected_ollama_model.clone_from(name);
                            }
                        }
                        ModelProvider::LlamaCpp(name) if name.is_empty() => return,
                        ModelProvider::LlamaCpp(name) => {
                            if let Ok(mut inner_mut) = s_clone.inner.try_borrow_mut() {
                                inner_mut.last_selected_llamacpp_model.clone_from(name);
                            }
                        }
                        ModelProvider::OpenRouter(cfg) => {
                            if cfg.model.is_empty() {
                                return;
                            }
                            if let Ok(mut inner_mut) = s_clone.inner.try_borrow_mut() {
                                inner_mut
                                    .last_selected_openrouter_model
                                    .clone_from(&cfg.model);
                                inner_mut.last_selected_openrouter_thinking = cfg.thinking;
                                inner_mut.last_selected_openrouter_routing =
                                    cfg.provider_routing.clone().unwrap_or_default();
                            }
                        }
                        ModelProvider::OpenAiCompatible { model_id: name, .. } => {
                            if name.is_empty() {
                                return;
                            }
                            if let Ok(mut inner_mut) = s_clone.inner.try_borrow_mut() {
                                inner_mut.last_selected_openrouter_model.clone_from(name);
                            }
                        }
                        _ => {}
                    }
                }
                on_change(current);
            })
        };

        if let Ok(mut inner) = self_.inner.try_borrow_mut() {
            inner.on_change_callback = Some(update_state.clone());
        }

        self_.updating.set(true);
        self_.set_model_provider_internal(initial);
        self_.updating.set(false);

        provider_dropdown.connect_selected_notify({
            let s_clone = self_.clone();
            let update_state = Rc::clone(&update_state);
            move |_| {
                if !s_clone.updating.get() && s_clone.on_provider_changed() {
                    update_state();
                }
            }
        });

        model_dropdown.connect_selected_notify({
            let s_clone = self_.clone();
            let update_state = Rc::clone(&update_state);
            move |_| {
                if !s_clone.updating.get() && s_clone.on_model_changed() {
                    update_state();
                }
            }
        });

        model_entry.connect_changed({
            let update_state = Rc::clone(&update_state);
            let s_clone = self_.clone();
            move |entry| {
                if s_clone.updating.get() {
                    return;
                }
                if let Ok(mut inner) = s_clone.inner.try_borrow_mut() {
                    let slug = entry.text().to_string();
                    inner.last_selected_openrouter_model.clone_from(&slug);
                    let is_custom_openai = inner
                        .selected_provider_index()
                        .and_then(|idx| inner.providers.get(idx))
                        .is_some_and(|p| p.uses_custom_entry() && p.name() != "OpenRouter");
                    if is_custom_openai {
                        s_clone.updating.set(true);
                        let levels: Vec<String> = catalog_thinking_levels_for_any_slug(&slug)
                            .into_iter()
                            .map(|l| l.to_string())
                            .collect();
                        inner.apply_thinking_levels(&levels, 0);
                        s_clone.updating.set(false);
                    }
                    drop(inner);
                    update_state();
                }
            }
        });

        thinking_dropdown.connect_selected_notify({
            let update_state = Rc::clone(&update_state);
            let s_clone = self_.clone();
            move |dropdown| {
                if s_clone.updating.get() {
                    return;
                }
                if let Ok(mut inner) = s_clone.inner.try_borrow_mut() {
                    let is_openrouter = inner
                        .selected_provider_index()
                        .and_then(|idx| inner.providers.get(idx))
                        .is_some_and(|p| p.name() == "OpenRouter");
                    if is_openrouter {
                        inner.last_selected_openrouter_thinking =
                            OpenRouterConfig::thinking_from_dropdown_idx(Some(dropdown.selected()));
                    }
                }
                update_state();
            }
        });

        provider_routing_entry.connect_changed({
            let update_state = Rc::clone(&update_state);
            let s_clone = self_.clone();
            move |entry| {
                if s_clone.updating.get() {
                    return;
                }
                if let Ok(mut inner) = s_clone.inner.try_borrow_mut() {
                    inner.last_selected_openrouter_routing = entry.text().to_string();
                }
                update_state();
            }
        });

        self_
    }

    fn apply_simple_live_models(
        inner: &SingleModelSelectorInner,
        updating: &Cell<bool>,
        provider_name: &str,
        offline_label: &str,
        result: Result<Vec<String>, String>,
        explicit_target: Option<&ModelProvider>,
    ) -> Option<Rc<dyn Fn()>> {
        let is_selected = inner
            .selected_provider_index()
            .and_then(|idx| inner.providers.get(idx))
            .is_some_and(|p| p.name() == provider_name);
        if !is_selected {
            return None;
        }

        updating.set(true);
        let current_model = match (provider_name, explicit_target) {
            ("Ollama", Some(ModelProvider::Ollama(target)))
            | ("llama.cpp", Some(ModelProvider::LlamaCpp(target))) => target.clone(),
            ("Ollama", _) if !inner.last_selected_ollama_model.is_empty() => {
                inner.last_selected_ollama_model.clone()
            }
            ("llama.cpp", _) if !inner.last_selected_llamacpp_model.is_empty() => {
                inner.last_selected_llamacpp_model.clone()
            }
            _ => {
                let m_idx = inner.model_dropdown.selected();
                inner
                    .model_list
                    .item(m_idx)
                    .and_then(|o| o.downcast::<gtk::StringObject>().ok())
                    .map(|item| item.string().to_string())
                    .unwrap_or_default()
            }
        };

        inner.model_list.splice(0, inner.model_list.n_items(), &[]);
        match result {
            Err(_) => {
                inner.model_list.append(offline_label);
                inner.model_dropdown.set_selected(0);
                inner.model_dropdown.set_sensitive(false);
            }
            Ok(fetched) if fetched.is_empty() => {
                inner.model_list.append("No models found");
                inner.model_dropdown.set_selected(0);
                inner.model_dropdown.set_sensitive(false);
            }
            Ok(fetched) => {
                inner.model_dropdown.set_sensitive(true);
                let mut items: Vec<&str> = Vec::with_capacity(fetched.len() + 1);
                let mut found_pos = None;
                for (i, f) in fetched.iter().enumerate() {
                    items.push(f.as_str());
                    if f == &current_model {
                        found_pos = Some(i as u32);
                    }
                }
                if found_pos.is_none() {
                    if !current_model.is_empty() && !is_placeholder_model_label(&current_model) {
                        items.insert(0, current_model.as_str());
                        found_pos = Some(0);
                    } else {
                        found_pos = Some(0);
                    }
                }
                inner
                    .model_list
                    .splice(0, inner.model_list.n_items(), &items);
                inner.model_dropdown.set_selected(found_pos.unwrap_or(0));
            }
        }
        inner.apply_thinking_levels(&[], 0);
        updating.set(false);
        inner.on_change_callback.clone()
    }

    fn apply_custom_endpoint_live_models(
        inner: &SingleModelSelectorInner,
        updating: &Cell<bool>,
        endpoint_name: &str,
        has_static_models: bool,
        result: Result<Vec<String>, String>,
        explicit_target: Option<&ModelProvider>,
    ) -> Option<Rc<dyn Fn()>> {
        let Some(p_idx) = inner.selected_provider_index() else {
            return None;
        };
        let Some(prov_def) = inner.providers.get(p_idx) else {
            return None;
        };
        if prov_def.name() != endpoint_name {
            return None;
        }

        // Capture any currently selected valid model before replacing `model_list` so user/initial
        // selection survives background `/models` completion.
        let preserved_target = explicit_target.cloned().or_else(|| {
            let m_idx = inner.model_dropdown.selected();
            let t_idx = inner.thinking_dropdown.selected();
            let item = inner
                .model_list
                .item(m_idx)
                .and_then(|o| o.downcast::<gtk::StringObject>().ok())?;
            let label = item.string();
            if is_placeholder_model_label(label.as_str()) {
                None
            } else {
                Some(prov_def.create_model_provider(
                    m_idx,
                    Some(label.to_string()),
                    Some(t_idx),
                ))
            }
        });

        updating.set(true);
        match result {
            Ok(ids) => {
                prov_def.apply_discovered_models(&ids);
                if !has_static_models && ids.is_empty() && preserved_target.is_none() {
                    inner
                        .model_list
                        .splice(0, inner.model_list.n_items(), &["No models found"]);
                    inner.model_dropdown.set_selected(0);
                    inner.model_dropdown.set_sensitive(false);
                    inner.apply_thinking_levels(&[], 0);
                } else {
                    let models = prov_def.get_models();
                    let refs: Vec<&str> = models.iter().map(String::as_str).collect();
                    inner
                        .model_list
                        .splice(0, inner.model_list.n_items(), &refs);
                    inner.model_dropdown.set_sensitive(true);

                    if let Some(ref target) = preserved_target {
                        prov_def.sync_ui(
                            target,
                            &inner.model_dropdown,
                            &inner.thinking_dropdown,
                            &inner.model_list,
                            &inner.thinking_list,
                        );
                        let m_idx = inner.model_dropdown.selected();
                        if !prov_def.supports_thinking(m_idx) {
                            inner.apply_thinking_levels(&[], 0);
                        } else {
                            inner.thinking_dropdown.set_sensitive(true);
                            inner.options_vbox.set_visible(true);
                        }
                    } else {
                        inner.model_dropdown.set_selected(0);
                        let levels = prov_def.get_thinking_levels(0);
                        let def_idx = prov_def.default_thinking_idx(0);
                        inner.apply_thinking_levels(&levels, def_idx);
                    }
                }
            }
            Err(_) => {
                if !has_static_models && preserved_target.is_none() {
                    inner
                        .model_list
                        .splice(0, inner.model_list.n_items(), &["Endpoint Offline"]);
                    inner.model_dropdown.set_selected(0);
                    inner.model_dropdown.set_sensitive(false);
                    inner.apply_thinking_levels(&[], 0);
                }
            }
        }
        updating.set(false);
        inner.on_change_callback.clone()
    }

    fn spawn_simple_live_fetch(
        &self,
        req_gen: u64,
        cache: &LiveModelsCache,
        source: LiveModelSource,
        provider_name: &'static str,
        offline_label: &'static str,
        explicit_target: Option<ModelProvider>,
    ) {
        let inner_weak = Rc::downgrade(&self.inner);
        let updating_weak = Rc::downgrade(&self.updating);
        cache.fetch(source, move |res| {
            let (Some(inner_rc), Some(updating_rc)) =
                (inner_weak.upgrade(), updating_weak.upgrade())
            else {
                return;
            };
            let cb_opt = if let Ok(inner) = inner_rc.try_borrow() {
                if inner.discovery_gen.get() != req_gen {
                    return;
                }
                Self::apply_simple_live_models(
                    &inner,
                    &updating_rc,
                    provider_name,
                    offline_label,
                    res,
                    explicit_target.as_ref(),
                )
            } else {
                None
            };
            if let Some(cb) = cb_opt {
                cb();
            }
        });
    }

    fn spawn_custom_endpoint_live_fetch(
        &self,
        req_gen: u64,
        cache: &LiveModelsCache,
        source: LiveModelSource,
        endpoint_name: String,
        has_static_models: bool,
        explicit_target: Option<ModelProvider>,
    ) {
        let inner_weak = Rc::downgrade(&self.inner);
        let updating_weak = Rc::downgrade(&self.updating);
        cache.fetch(source, move |res| {
            let (Some(inner_rc), Some(updating_rc)) =
                (inner_weak.upgrade(), updating_weak.upgrade())
            else {
                return;
            };
            let cb_opt = if let Ok(inner) = inner_rc.try_borrow() {
                if inner.discovery_gen.get() != req_gen {
                    return;
                }
                Self::apply_custom_endpoint_live_models(
                    &inner,
                    &updating_rc,
                    &endpoint_name,
                    has_static_models,
                    res,
                    explicit_target.as_ref(),
                )
            } else {
                None
            };
            if let Some(cb) = cb_opt {
                cb();
            }
        });
    }

    #[must_use]
    pub fn has_providers(&self) -> bool {
        !self.inner.borrow().providers.is_empty()
    }

    #[must_use]
    pub fn has_provider_named(&self, provider_name: &str) -> bool {
        self.inner
            .borrow()
            .providers
            .iter()
            .any(|p| p.name() == provider_name)
    }

    #[must_use]
    pub fn get_current_provider(&self) -> Option<ModelProvider> {
        let inner = self.inner.borrow();
        let p_idx = inner.selected_provider_index()?;
        let m_idx = inner.model_dropdown.selected();
        let t_idx = inner.thinking_dropdown.selected();

        inner.providers.get(p_idx).and_then(|prov_def| {
            let mut m_name = None;
            if prov_def.uses_custom_entry() {
                let text = inner.model_entry.text().trim().to_string();
                if text.is_empty() {
                    return None;
                }
                m_name = Some(text);
            } else if let Some(item) = inner
                .model_list
                .item(m_idx)
                .and_then(|o| o.downcast::<gtk::StringObject>().ok())
            {
                let s = item.string().to_string();
                if is_placeholder_model_label(&s) {
                    if prov_def.name() == "Ollama"
                        || prov_def.name() == "llama.cpp"
                        || prov_def.auto_discover_endpoint().is_some()
                    {
                        return None;
                    }
                } else {
                    m_name = Some(s);
                }
            }
            let mut created = prov_def.create_model_provider(m_idx, m_name, Some(t_idx));
            if let ModelProvider::OpenRouter(ref mut cfg) = created {
                cfg.provider_routing = OpenRouterConfig::normalize_routing(
                    inner.provider_routing_entry.text().as_str(),
                );
            }
            Some(created)
        })
    }

    #[allow(clippy::too_many_lines)]
    pub fn on_provider_changed(&self) -> bool {
        let mut should_update = false;
        if let Ok(inner) = self.inner.try_borrow() {
            if self.updating.get() {
                return false;
            }
            self.updating.set(true);
            let req_gen = inner.bump_discovery_gen();

            let Some(p_idx) = inner.selected_provider_index() else {
                inner.apply_empty_selection_ui();
                self.updating.set(false);
                return true;
            };

            inner.model_col.set_visible(true);
            inner.model_list.splice(0, inner.model_list.n_items(), &[]);

            if let Some(prov_def) = inner.providers.get(p_idx) {
                let is_ollama = prov_def.name() == "Ollama";
                let is_llamacpp = prov_def.name() == "llama.cpp";
                let is_openrouter = prov_def.name() == "OpenRouter";
                let auto_ep = prov_def.auto_discover_endpoint().cloned();
                let uses_entry = prov_def.uses_custom_entry();

                inner.openrouter_routing_col.set_visible(is_openrouter);
                if is_openrouter {
                    inner
                        .provider_routing_entry
                        .set_text(&inner.last_selected_openrouter_routing);
                } else {
                    inner.provider_routing_entry.set_text("");
                }

                if uses_entry {
                    inner.model_dropdown.set_visible(false);
                    inner.model_entry.set_visible(true);
                    let seed = if !inner.last_selected_openrouter_model.is_empty() {
                        inner.last_selected_openrouter_model.clone()
                    } else {
                        prov_def.get_models().into_iter().next().unwrap_or_default()
                    };
                    inner.model_entry.set_text(&seed);
                    if is_openrouter {
                        let levels = prov_def.get_thinking_levels(0);
                        let sel = OpenRouterConfig::dropdown_idx_from_thinking(
                            inner.last_selected_openrouter_thinking,
                        );
                        inner.apply_thinking_levels(&levels, sel);
                    } else {
                        let levels: Vec<String> = if !seed.is_empty() {
                            catalog_thinking_levels_for_any_slug(&seed)
                                .into_iter()
                                .map(|l| l.to_string())
                                .collect()
                        } else {
                            Vec::new()
                        };
                        inner.apply_thinking_levels(&levels, 0);
                    }
                    should_update = true;
                } else if is_ollama || is_llamacpp {
                    inner.model_dropdown.set_visible(true);
                    inner.model_dropdown.set_sensitive(false);
                    inner.model_entry.set_visible(false);
                    inner.model_list.append("Loading...");
                    inner.model_dropdown.set_selected(0);
                    inner.apply_thinking_levels(&[], 0);

                    let cache = inner.live_cache.clone();
                    let (source, prov_label, offline_label) = if is_ollama {
                        (
                            LiveModelSource::ollama(&inner.ollama_url),
                            "Ollama",
                            "Ollama Offline",
                        )
                    } else {
                        let key = inner.resolve_provider_key("llama.cpp", None);
                        (
                            LiveModelSource::llama_cpp(&inner.llama_cpp_url, &key),
                            "llama.cpp",
                            "llama.cpp Offline",
                        )
                    };
                    self.updating.set(false);
                    drop(inner);
                    self.spawn_simple_live_fetch(
                        req_gen,
                        &cache,
                        source,
                        prov_label,
                        offline_label,
                        None,
                    );
                    return true;
                } else if let Some(ep) = auto_ep {
                    inner.model_dropdown.set_visible(true);
                    inner.model_entry.set_visible(false);
                    let has_static = !ep.models.is_empty();
                    let models = prov_def.get_models();
                    let model_refs: Vec<&str> = models.iter().map(String::as_str).collect();
                    inner
                        .model_list
                        .splice(0, inner.model_list.n_items(), &model_refs);
                    inner.model_dropdown.set_selected(0);
                    inner.model_dropdown.set_sensitive(has_static);
                    if has_static {
                        let levels = prov_def.get_thinking_levels(0);
                        let def_idx = prov_def.default_thinking_idx(0);
                        inner.apply_thinking_levels(&levels, def_idx);
                    } else {
                        inner.apply_thinking_levels(&[], 0);
                    }

                    let cache = inner.live_cache.clone();
                    let key = inner.resolve_provider_key(&ep.name, ep.api_key_env.as_deref());
                    let source = LiveModelSource::openai_compatible(&ep.name, &ep.base_url, &key);
                    self.updating.set(false);
                    drop(inner);
                    self.spawn_custom_endpoint_live_fetch(
                        req_gen,
                        &cache,
                        source,
                        ep.name,
                        has_static,
                        None,
                    );
                    return true;
                } else {
                    inner.model_dropdown.set_visible(true);
                    inner.model_dropdown.set_sensitive(true);
                    inner.model_entry.set_visible(false);
                    let models = prov_def.get_models();
                    let model_refs: Vec<&str> = models.iter().map(String::as_str).collect();
                    inner
                        .model_list
                        .splice(0, inner.model_list.n_items(), &model_refs);
                    inner.model_dropdown.set_selected(0);
                    let levels = prov_def.get_thinking_levels(0);
                    let def_idx = prov_def.default_thinking_idx(0);
                    inner.apply_thinking_levels(&levels, def_idx);
                    should_update = true;
                }
            }
            self.updating.set(false);
        }
        should_update
    }

    pub fn on_model_changed(&self) -> bool {
        let mut should_update = false;
        if let Ok(inner) = self.inner.try_borrow() {
            if self.updating.get() {
                return false;
            }
            let Some(prov_idx) = inner.selected_provider_index() else {
                return false;
            };
            if let Some(prov) = inner.providers.get(prov_idx) {
                if prov.name() != "Ollama" && prov.name() != "llama.cpp" {
                    self.updating.set(true);
                    let m_idx = inner.model_dropdown.selected();
                    let levels = prov.get_thinking_levels(m_idx);
                    let def_idx = prov.default_thinking_idx(m_idx);
                    inner.apply_thinking_levels(&levels, def_idx);
                    self.updating.set(false);
                }
                should_update = true;
            }
        }
        should_update
    }

    pub fn set_model_provider(&self, provider: Option<ModelProvider>) {
        if provider.is_some() && self.get_current_provider() == provider {
            return;
        }
        self.updating.set(true);
        self.set_model_provider_internal(provider);
        self.updating.set(false);
    }

    #[allow(clippy::too_many_lines)]
    fn set_model_provider_internal(&self, provider: Option<ModelProvider>) {
        let Ok(inner) = self.inner.try_borrow() else {
            return;
        };
        if inner.providers.is_empty() {
            return;
        }
        let req_gen = inner.bump_discovery_gen();

        let target = match provider {
            Some(p)
                if inner
                    .providers
                    .iter()
                    .any(|cand| cand.name() == p.provider_name()) =>
            {
                Some(p)
            }
            _ if !inner.allow_none => Some(inner.providers[0].create_model_provider(
                0,
                inner.providers[0].get_models().into_iter().next(),
                Some(inner.providers[0].default_thinking_idx(0)),
            )),
            _ => None,
        };

        let Some(provider) = target else {
            inner.provider_dropdown.set_selected(0);
            inner.apply_empty_selection_ui();
            return;
        };

        let prov_name = provider.provider_name();
        let Some(p_idx) = inner.providers.iter().position(|p| p.name() == prov_name) else {
            inner.provider_dropdown.set_selected(0);
            inner.apply_empty_selection_ui();
            return;
        };

        inner
            .provider_dropdown
            .set_selected(inner.provider_dropdown_pos(p_idx));
        inner.model_col.set_visible(true);
        let prov_def = &inner.providers[p_idx];
        let is_ollama = prov_name == "Ollama";
        let is_llamacpp = prov_name == "llama.cpp";
        let is_openrouter = prov_name == "OpenRouter";
        let auto_ep = prov_def.auto_discover_endpoint().cloned();
        let uses_entry = prov_def.uses_custom_entry();

        inner.openrouter_routing_col.set_visible(is_openrouter);
        if !is_openrouter {
            inner.provider_routing_entry.set_text("");
        }

        if uses_entry {
            inner.model_dropdown.set_visible(false);
            inner.model_entry.set_visible(true);
            match provider {
                ModelProvider::OpenRouter(ref cfg) => {
                    inner.model_entry.set_text(&cfg.model);
                    inner
                        .provider_routing_entry
                        .set_text(cfg.provider_routing.as_deref().unwrap_or(""));
                    let levels = prov_def.get_thinking_levels(0);
                    let sel = OpenRouterConfig::dropdown_idx_from_thinking(cfg.thinking);
                    inner.apply_thinking_levels(&levels, sel);
                }
                ModelProvider::OpenAiCompatible {
                    ref model_id,
                    thinking,
                    ..
                } => {
                    inner.model_entry.set_text(model_id);
                    let raw_levels = catalog_thinking_levels_for_any_slug(model_id);
                    let level_strs: Vec<String> =
                        raw_levels.iter().map(ToString::to_string).collect();
                    let sel = thinking
                        .and_then(|t| raw_levels.iter().position(|l| *l == t))
                        .unwrap_or(0) as u32;
                    inner.apply_thinking_levels(&level_strs, sel);
                }
                _ => {
                    inner.apply_thinking_levels(&[], 0);
                }
            }
        } else if is_ollama || is_llamacpp {
            inner.model_dropdown.set_visible(true);
            inner.model_entry.set_visible(false);
            inner.model_list.splice(0, inner.model_list.n_items(), &[]);
            inner.model_list.append("Loading...");
            inner.model_dropdown.set_selected(0);
            inner.model_dropdown.set_sensitive(false);
            inner.apply_thinking_levels(&[], 0);

            let cache = inner.live_cache.clone();
            let (source, prov_label, offline_label) = if is_ollama {
                (
                    LiveModelSource::ollama(&inner.ollama_url),
                    "Ollama",
                    "Ollama Offline",
                )
            } else {
                let key = inner.resolve_provider_key("llama.cpp", None);
                (
                    LiveModelSource::llama_cpp(&inner.llama_cpp_url, &key),
                    "llama.cpp",
                    "llama.cpp Offline",
                )
            };
            drop(inner);
            self.spawn_simple_live_fetch(
                req_gen,
                &cache,
                source,
                prov_label,
                offline_label,
                Some(provider),
            );
        } else if let Some(ep) = auto_ep {
            inner.model_dropdown.set_visible(true);
            inner.model_entry.set_visible(false);
            let models = prov_def.get_models();
            let model_refs: Vec<&str> = models.iter().map(String::as_str).collect();
            inner
                .model_list
                .splice(0, inner.model_list.n_items(), &model_refs);
            prov_def.sync_ui(
                &provider,
                &inner.model_dropdown,
                &inner.thinking_dropdown,
                &inner.model_list,
                &inner.thinking_list,
            );
            let has_selectable = inner
                .model_list
                .item(inner.model_dropdown.selected())
                .and_then(|o| o.downcast::<gtk::StringObject>().ok())
                .is_some_and(|s| !is_placeholder_model_label(s.string().as_str()));
            inner.model_dropdown.set_sensitive(has_selectable);
            let m_idx = inner.model_dropdown.selected();
            if !has_selectable || !prov_def.supports_thinking(m_idx) {
                inner.apply_thinking_levels(&[], 0);
            } else {
                inner.thinking_dropdown.set_sensitive(true);
                inner.options_vbox.set_visible(true);
            }

            let cache = inner.live_cache.clone();
            let key = inner.resolve_provider_key(&ep.name, ep.api_key_env.as_deref());
            let has_static = !ep.models.is_empty();
            let source = LiveModelSource::openai_compatible(&ep.name, &ep.base_url, &key);
            drop(inner);
            self.spawn_custom_endpoint_live_fetch(
                req_gen,
                &cache,
                source,
                ep.name,
                has_static,
                Some(provider),
            );
        } else {
            inner.model_dropdown.set_visible(true);
            inner.model_dropdown.set_sensitive(true);
            inner.model_entry.set_visible(false);
            let models = prov_def.get_models();
            let model_refs: Vec<&str> = models.iter().map(String::as_str).collect();
            inner
                .model_list
                .splice(0, inner.model_list.n_items(), &model_refs);
            prov_def.sync_ui(
                &provider,
                &inner.model_dropdown,
                &inner.thinking_dropdown,
                &inner.model_list,
                &inner.thinking_list,
            );
            let m_idx = inner.model_dropdown.selected();
            if !prov_def.supports_thinking(m_idx) {
                inner.apply_thinking_levels(&[], 0);
            } else {
                inner.thinking_dropdown.set_sensitive(true);
                inner.options_vbox.set_visible(true);
            }
        }
    }

    pub fn set_sensitive(&self, sensitive: bool) {
        self.widget.set_sensitive(sensitive);
    }

    /// Re-syncs the model dropdown when live ChatGPT account models finish loading
    /// while `"ChatGPT"` is the active provider on this selector.
    pub fn refresh_chatgpt_models_if_selected(&self) {
        let current = self.get_current_provider();
        if matches!(current, Some(ModelProvider::ChatGpt(_, _))) {
            self.updating.set(true);
            self.set_model_provider_internal(current);
            self.updating.set(false);
        }
    }

    /// Re-syncs the model dropdown when live GitHub Copilot account models finish loading
    /// while `"GitHub Copilot"` is the active provider on this selector.
    pub fn refresh_copilot_models_if_selected(&self) {
        let current = self.get_current_provider();
        if matches!(current, Some(ModelProvider::Copilot(_, _))) {
            self.updating.set(true);
            self.set_model_provider_internal(current);
            self.updating.set(false);
        }
    }

    pub fn widget(&self) -> &gtk::Box {
        &self.widget
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::models::{CustomModelConfig, GeminiModel, OpenAiModel, ThinkingLevel};
    use std::collections::HashMap;

    #[test]
    fn model_dropdown_enables_substring_search_for_claw_and_dreams_selectors() {
        if gtk::init().is_err() {
            return;
        }

        let mut api_keys = HashMap::new();
        api_keys.insert("OpenAI".to_string(), "sk-synthetic-test".to_string());
        api_keys.insert("Gemini".to_string(), "ai-synthetic-test".to_string());

        let shared_live = LiveModelsCache::new();

        // 1. Horizontal Default Claw selector (`allow_none = true`)
        let claw_sel = SingleModelSelector::new_with_options(
            Some(ModelProvider::OpenAi(
                OpenAiModel::new("gpt-6.1-terra"),
                Some(ThinkingLevel::Medium),
            )),
            "http://127.0.0.1:11434".to_string(),
            api_keys.clone(),
            Vec::new(),
            SelectorOptions {
                layout: SelectorLayout::Horizontal,
                allow_none: true,
                llama_cpp_url: "http://127.0.0.1:8080/v1".to_string(),
                live_cache: Some(shared_live.clone()),
                ollama_cache: None,
            },
            |_| {},
        );

        // 2. Vertical Dreams / Character Override selector (`allow_none = false`)
        let dreams_sel = SingleModelSelector::new_with_options(
            Some(ModelProvider::Gemini(
                GeminiModel::new("gemini-4-neon"),
                Some(ThinkingLevel::Medium),
            )),
            "http://127.0.0.1:11434".to_string(),
            api_keys,
            Vec::new(),
            SelectorOptions {
                layout: SelectorLayout::Vertical,
                allow_none: false,
                llama_cpp_url: "http://127.0.0.1:8080/v1".to_string(),
                live_cache: Some(shared_live),
                ollama_cache: None,
            },
            |_| {},
        );

        for sel in [&claw_sel, &dreams_sel] {
            let inner = sel.inner.borrow();
            assert!(inner.model_dropdown.enables_search());
            assert_eq!(
                inner.model_dropdown.search_match_mode(),
                gtk::StringFilterMatchMode::Substring
            );
            assert!(inner.model_dropdown.expression().is_some());
            assert!(inner.model_list.n_items() > 1);
            // `llama.cpp` is registered alongside `Ollama` without requiring an API key
            assert!(inner.providers.iter().any(|p| p.name() == "llama.cpp"));
        }

        assert_eq!(
            claw_sel.get_current_provider(),
            Some(ModelProvider::OpenAi(
                OpenAiModel::new("gpt-6.1-terra"),
                Some(ThinkingLevel::Medium),
            ))
        );
        assert!(matches!(
            dreams_sel.get_current_provider(),
            Some(ModelProvider::Gemini(ref m, _)) if m.api_name() == "gemini-4-neon"
        ));
    }

    #[test]
    fn openrouter_selector_supports_thinking_dropdown_and_provider_routing() {
        if gtk::init().is_err() {
            return;
        }

        let mut api_keys = HashMap::new();
        api_keys.insert("OpenAI".to_string(), "sk-synthetic-test".to_string());
        api_keys.insert("OpenRouter".to_string(), "or-synthetic-test".to_string());

        let initial_or = ModelProvider::OpenRouter(
            OpenRouterConfig::new("vendor/reasoning-model")
                .with_thinking(Some(ThinkingLevel::Medium))
                .with_provider_routing(Some("google-vertex".to_string())),
        );

        let sel = SingleModelSelector::new_with_options(
            Some(initial_or.clone()),
            "http://127.0.0.1:11434".to_string(),
            api_keys,
            Vec::new(),
            SelectorOptions {
                layout: SelectorLayout::Vertical,
                allow_none: false,
                ..SelectorOptions::default()
            },
            |_| {},
        );

        {
            let inner = sel.inner.borrow();
            assert!(inner.openrouter_routing_col.is_visible());
            assert!(inner.thinking_dropdown.is_sensitive());
            assert_eq!(inner.thinking_list.n_items(), 7);
            assert_eq!(inner.thinking_dropdown.selected(), 4); // Medium
            assert_eq!(inner.provider_routing_entry.text(), "google-vertex");
        }
        assert_eq!(sel.get_current_provider(), Some(initial_or));

        // Switching to OpenAI hides the OpenRouter routing row cleanly
        sel.set_model_provider(Some(ModelProvider::OpenAi(
            OpenAiModel::new("gpt-6.1-terra"),
            Some(ThinkingLevel::Low),
        )));
        {
            let inner = sel.inner.borrow();
            assert!(!inner.openrouter_routing_col.is_visible());
            assert_eq!(inner.provider_routing_entry.text(), "");
        }

        // Switching back to OpenRouter with Default thinking (`None`) and blank routing
        let default_or = ModelProvider::OpenRouter(OpenRouterConfig::new("vendor/other-model"));
        sel.set_model_provider(Some(default_or.clone()));
        {
            let inner = sel.inner.borrow();
            assert!(inner.openrouter_routing_col.is_visible());
            assert!(inner.thinking_dropdown.is_sensitive());
            assert_eq!(inner.thinking_dropdown.selected(), 0); // Default
            assert_eq!(inner.provider_routing_entry.text(), "");
        }
        assert_eq!(sel.get_current_provider(), Some(default_or));
    }

    #[test]
    fn custom_endpoint_auto_discovery_merges_with_static_overrides_and_handles_offline() {
        if gtk::init().is_err() {
            return;
        }

        let mut ep = OpenAiCompatibleEndpoint::preset_local_server();
        ep.name = "Local Router".to_string();
        ep.base_url = "http://127.0.0.1:9/v1".to_string();
        ep.models.push(CustomModelConfig {
            id: "override-model".to_string(),
            display_name: "Pinned Override".to_string(),
            route: crate::models::OpenAiApiRoute::ChatCompletions,
            context_window: Some(131_072),
            thinking_levels: vec![ThinkingLevel::Low, ThinkingLevel::High],
            input_cost_per_1m: None,
            output_cost_per_1m: None,
        });

        let sel = SingleModelSelector::new_with_options(
            None,
            "http://127.0.0.1:11434".to_string(),
            HashMap::new(),
            vec![ep],
            SelectorOptions {
                layout: SelectorLayout::Vertical,
                allow_none: true,
                ..SelectorOptions::default()
            },
            |_| {},
        );

        // Select "Local Router" and simulate `/models` completion merging discovered IDs
        {
            let inner = sel.inner.borrow();
            let p_idx = inner
                .providers
                .iter()
                .position(|p| p.name() == "Local Router")
                .expect("Local Router registered");
            inner
                .provider_dropdown
                .set_selected(inner.provider_dropdown_pos(p_idx));
            let _ = SingleModelSelector::apply_custom_endpoint_live_models(
                &inner,
                &sel.updating,
                "Local Router",
                true,
                Ok(vec![
                    "override-model".to_string(),
                    "discovered-model-b".to_string(),
                ]),
                None,
            );
            assert_eq!(inner.model_list.n_items(), 2);
            // Static override keeps its custom display name & thinking levels at index 0
            assert_eq!(inner.thinking_list.n_items(), 2);
        }
        assert_eq!(
            sel.get_current_provider(),
            Some(ModelProvider::OpenAiCompatible {
                provider_name: "Local Router".to_string(),
                model_id: "override-model".to_string(),
                thinking: Some(ThinkingLevel::Low),
            })
        );

        // Selecting the newly discovered model at index 1 yields its exact raw ID
        {
            let inner = sel.inner.borrow();
            inner.model_dropdown.set_selected(1);
        }
        let _ = sel.on_model_changed();
        assert_eq!(
            sel.get_current_provider(),
            Some(ModelProvider::OpenAiCompatible {
                provider_name: "Local Router".to_string(),
                model_id: "discovered-model-b".to_string(),
                thinking: None,
            })
        );
    }
}
