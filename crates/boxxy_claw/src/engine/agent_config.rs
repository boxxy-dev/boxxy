use boxxy_core_toolbox::{TavilyProvider, check_opencode_search, opencode_search_enabled};
use boxxy_models::ModelProvider;
use boxxy_settings::WebSearchEngine;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct AgentConfig {
    pub model: Option<ModelProvider>,
    pub character_creator_enabled: bool,
    pub web_search: WebSearchEngine,
    pub mcp_servers: Vec<boxxy_mcp::config::McpServerConfig>,
    pub openai_compatible_endpoints: Vec<boxxy_models::OpenAiCompatibleEndpoint>,
    /// Peer characters `(display_name, slug, provider_name)` in the active catalog whose
    /// resolved `ModelProvider` is ready and supports native image generation.
    pub image_capable_peers: Vec<(String, String, String)>,
    pub preamble: String,
    pub user_name: Option<String>,
    /// True when running inside a headless desktop companion surface (`HolderKind::Companion`),
    /// omitting interactive terminal/approval-popover tools until handed off to a terminal pane.
    pub companion_mode: bool,
    /// The `AGENTS.md` files of the project the pane is in.
    pub project_instructions: Option<crate::engine::project::ProjectInstructions>,
}

/// Returns `(display_name, slug, provider_name)` for every character in `catalog` (excluding
/// `exclude_character_id` and `/incognito`) whose resolved model is `Ready` and supports image generation.
#[must_use]
pub fn find_image_capable_characters_in_catalog(
    settings: &boxxy_settings::Settings,
    exclude_character_id: &str,
    catalog: &[boxxy_claw_protocol::characters::CharacterInfo],
) -> Vec<(String, String, String)> {
    let exclude = exclude_character_id.trim();
    catalog
        .iter()
        .filter(|c| {
            !c.config.id.is_empty()
                && c.config.id != exclude
                && !boxxy_claw_protocol::characters::is_incognito_character(&c.config.id)
        })
        .filter_map(|c| {
            let resolved = settings.resolve_character_model(&c.config.id);
            match settings.resolve_model_state(&resolved) {
                boxxy_settings::ModelConfigState::Ready(mp) if mp.supports_image_generation() => {
                    let display = crate::engine::session::roundtable::speaker_from_info(c, "", "")
                        .display_name;
                    Some((
                        display,
                        c.config.name.clone(),
                        mp.provider_name().to_string(),
                    ))
                }
                _ => None,
            }
        })
        .collect()
}

/// Returns `(display_name, slug, provider_name)` for all image-capable peer characters in the active catalog.
#[must_use]
pub fn find_image_capable_characters(
    settings: &boxxy_settings::Settings,
    exclude_character_id: &str,
) -> Vec<(String, String, String)> {
    let catalog = crate::engine::session::roundtable::get_active_catalog();
    find_image_capable_characters_in_catalog(settings, exclude_character_id, &catalog)
}

impl AgentConfig {
    #[must_use]
    pub fn from_env(
        settings: &boxxy_settings::Settings,
        web_search: WebSearchEngine,
        preamble: String,
    ) -> Self {
        Self::from_env_for_character(settings, None, web_search, preamble)
    }

    #[must_use]
    pub fn from_env_for_character(
        settings: &boxxy_settings::Settings,
        character_id: Option<&str>,
        web_search: WebSearchEngine,
        preamble: String,
    ) -> Self {
        let user_name = if settings.user_profile.display_name.trim().is_empty() {
            None
        } else {
            Some(settings.user_profile.display_name.trim().to_string())
        };

        let resolved_model = settings.resolve_character_model(character_id.unwrap_or_default());
        let self_supports_images = resolved_model
            .as_ref()
            .is_some_and(ModelProvider::supports_image_generation);
        let image_capable_peers = if self_supports_images {
            Vec::new()
        } else {
            find_image_capable_characters(settings, character_id.unwrap_or_default())
        };

        let character_creator_enabled = !boxxy_claw_protocol::skill_loader::is_skill_disabled(
            &settings.disabled_skills,
            boxxy_settings::BOXXY_CHARACTER_CREATOR_SLUG,
            "Boxxy Character Creator",
        );

        Self {
            model: resolved_model,
            character_creator_enabled,
            web_search,
            mcp_servers: settings
                .mcp_servers
                .iter()
                .filter(|s| s.enabled)
                .cloned()
                .collect(),
            openai_compatible_endpoints: settings.openai_compatible_endpoints.clone(),
            image_capable_peers,
            preamble,
            user_name,
            companion_mode: false,
            project_instructions: None,
        }
    }

    #[must_use]
    pub fn model_label(&self) -> String {
        self.model.as_ref().map_or_else(
            || "default".into(),
            boxxy_models::ModelProvider::format_label,
        )
    }
}

/// Which web search `model` uses in a pane whose switch is at `on_here`, with the keys in `creds`.
///
/// Asks `OpenCode` whether its search is turned on, when that decides it. This waits only the
/// first time, at most three seconds.
pub async fn resolve_web_search(
    settings: &boxxy_settings::Settings,
    model: Option<&ModelProvider>,
    on_here: bool,
    creds: &boxxy_ai_core::AiCredentials,
) -> WebSearchEngine {
    let key = |provider: &str| creds.api_keys.get(provider).map_or("", |key| key.trim());
    let has_tavily_key = !key(TavilyProvider::NAME).is_empty();
    let opencode_search = match settings.opencode_search_provider(model, on_here, has_tavily_key) {
        Some(provider) => check_opencode_search(key(provider)).await,
        None => false,
    };
    settings.web_search_engine(model, on_here, has_tavily_key, opencode_search)
}

/// Asks `OpenCode` whether its search is turned on, if [`resolve_active_search_label_for_model`]
/// has to know it for `model`.
pub async fn check_active_search(
    settings: &boxxy_settings::Settings,
    model: Option<&ModelProvider>,
    on_here: bool,
) {
    let has_tavily_key = has_tavily_key(settings);
    if let Some(provider) = settings.opencode_search_provider(model, on_here, has_tavily_key) {
        check_opencode_search(&settings.get_effective_api_key(provider)).await;
    }
}

fn has_tavily_key(settings: &boxxy_settings::Settings) -> bool {
    !settings
        .get_effective_api_key(TavilyProvider::NAME)
        .is_empty()
}

/// Dynamically resolves the active web search engine name for a specific `model`
/// based on the current settings and pane-local web search toggle.
#[must_use]
pub fn resolve_active_search_label_for_model(
    settings: &boxxy_settings::Settings,
    model: &Option<ModelProvider>,
    web_search_local_enabled: bool,
) -> &'static str {
    let model = model.as_ref();
    let has_tavily_key = has_tavily_key(settings);
    let opencode_search = settings
        .opencode_search_provider(model, web_search_local_enabled, has_tavily_key)
        .is_some_and(|provider| opencode_search_enabled(&settings.get_effective_api_key(provider)));
    settings
        .web_search_engine(
            model,
            web_search_local_enabled,
            has_tavily_key,
            opencode_search,
        )
        .label()
}

/// Dynamically resolves the active web search engine name for a Claw session
/// based on the global default model and pane-local web search toggle.
#[must_use]
pub fn resolve_active_search_label(
    settings: &boxxy_settings::Settings,
    web_search_local_enabled: bool,
) -> &'static str {
    resolve_active_search_label_for_model(settings, &settings.claw_model, web_search_local_enabled)
}

/// Formats the session status line displaying active character Claw model, system Dreams model, and Search engine.
#[must_use]
pub fn format_session_models_banner_for_character(
    settings: &boxxy_settings::Settings,
    character_id: &str,
    web_search_local_enabled: bool,
) -> String {
    let effective_claw = settings.resolve_character_model(character_id);
    let effective_memory = settings.effective_memory_model();
    let claw_label = effective_claw.as_ref().map_or_else(
        || "Default".to_string(),
        boxxy_models::ModelProvider::format_label,
    );
    let memory_label = effective_memory.as_ref().map_or_else(
        || "Default".to_string(),
        boxxy_models::ModelProvider::format_label,
    );
    let search_label =
        resolve_active_search_label_for_model(settings, &effective_claw, web_search_local_enabled);
    format!("Claw: {claw_label} ● Dreams: {memory_label} ● Search: {search_label}")
}

/// Formats the session status line displaying global Claw model, Dreams model, and Search engine.
#[must_use]
pub fn format_session_models_banner(
    settings: &boxxy_settings::Settings,
    web_search_local_enabled: bool,
) -> String {
    format_session_models_banner_for_character(settings, "", web_search_local_enabled)
}

/// Merges on-disk/environment API keys (`Settings::get_effective_api_keys`) with any
/// non-empty keys pushed to the session over IPC (`state.api_keys`), so per-character
/// model overrides and guest roundtable speakers always see keys for every configured provider.
#[must_use]
pub fn merge_session_credentials<S: std::hash::BuildHasher>(
    settings: &boxxy_settings::Settings,
    ipc_keys: &std::collections::HashMap<String, String, S>,
    ipc_ollama_url: &str,
) -> boxxy_ai_core::AiCredentials {
    let mut keys = settings.get_effective_api_keys();
    for (provider, key) in ipc_keys {
        if !key.trim().is_empty() {
            keys.insert(provider.clone(), key.clone());
        }
    }
    let ollama_url = if ipc_ollama_url.trim().is_empty() {
        settings.ollama_base_url.clone()
    } else {
        ipc_ollama_url.to_string()
    };
    boxxy_ai_core::AiCredentials::new(keys, ollama_url)
        .with_llama_cpp_url(settings.llama_cpp_base_url.clone())
        .with_custom_endpoints(settings.openai_compatible_endpoints.clone())
}

#[cfg(test)]
mod tests {
    use super::*;
    use boxxy_models::{GeminiModel, ModelProvider, ThinkingLevel};

    #[test]
    fn test_resolve_active_search_label_and_banner() {
        let mut settings = boxxy_settings::Settings::default();
        settings.claw_model = Some(ModelProvider::Gemini(
            GeminiModel::Flash3_8,
            Some(ThinkingLevel::Low),
        ));
        settings.memory_model = Some(ModelProvider::Gemini(
            GeminiModel::Flash3_8,
            Some(ThinkingLevel::Low),
        ));
        settings.enable_web_search = true;

        // Native search enabled on Gemini -> "Native"
        settings.use_native_search = true;
        assert_eq!(resolve_active_search_label(&settings, true), "Native");
        assert_eq!(
            format_session_models_banner(&settings, true),
            "Claw: Google/Gemini 3.8 Flash ● Dreams: Google/Gemini 3.8 Flash ● Search: Native"
        );

        // Native search on non-native provider (Ollama) falls back to Tavily if key exists
        settings.claw_model = Some(ModelProvider::Ollama("llama3.2".to_string()));
        settings
            .api_keys
            .insert("Tavily".to_string(), "tvly-test-key".to_string());
        assert_eq!(resolve_active_search_label(&settings, true), "Tavily");

        // OpenRouter bills every search, so a Tavily key goes first even with native search on
        let openrouter = Some(ModelProvider::OpenRouter(
            boxxy_models::OpenRouterConfig::new("meta/muse-ember"),
        ));
        assert_eq!(
            resolve_active_search_label_for_model(&settings, &openrouter, true),
            "Tavily"
        );

        // Native search disabled with Tavily key -> "Tavily"
        settings.use_native_search = false;
        assert_eq!(resolve_active_search_label(&settings, true), "Tavily");

        // Local web search toggle off -> "Off"
        assert_eq!(resolve_active_search_label(&settings, false), "Off");

        // Per-character override uses Gemini (Native search) even while global default is Ollama (Tavily)
        settings.use_native_search = true;
        settings.character_models.insert(
            "char-custom-1".to_string(),
            ModelProvider::Gemini(GeminiModel::Flash3_8, Some(ThinkingLevel::Medium)),
        );
        let custom_cfg = AgentConfig::from_env_for_character(
            &settings,
            Some("char-custom-1"),
            WebSearchEngine::Native,
            "preamble".into(),
        );
        assert_eq!(
            custom_cfg.model,
            Some(ModelProvider::Gemini(
                GeminiModel::Flash3_8,
                Some(ThinkingLevel::Medium)
            ))
        );
        assert_eq!(
            format_session_models_banner_for_character(&settings, "char-custom-1", true),
            "Claw: Google/Gemini 3.8 Flash ● Dreams: Google/Gemini 3.8 Flash ● Search: Native"
        );
        assert_eq!(
            format_session_models_banner_for_character(&settings, "char-unlisted", true),
            "Claw: Ollama/llama3.2 ● Dreams: Google/Gemini 3.8 Flash ● Search: Tavily"
        );
    }

    #[test]
    fn find_image_capable_characters_filters_ready_keys_and_excludes_self() {
        use boxxy_claw_protocol::characters::{CharacterConfig, CharacterInfo};
        use boxxy_models::{AnthropicModel, OpenAiModel};

        let catalog = vec![
            CharacterInfo::new(
                CharacterConfig {
                    id: "char-claude".to_string(),
                    name: "niko-una".to_string(),
                    display_name: "Niko Una".to_string(),
                    color: "#ff6699".to_string(),
                    duties: "Engineer".to_string(),
                    personality: "Direct".to_string(),
                    greetings: Vec::new(),
                },
                false,
            ),
            CharacterInfo::new(
                CharacterConfig {
                    id: "char-gemini".to_string(),
                    name: "levi-kujo".to_string(),
                    display_name: "Levi Kujo".to_string(),
                    color: "#3399ff".to_string(),
                    duties: "Architect".to_string(),
                    personality: "Calm".to_string(),
                    greetings: Vec::new(),
                },
                false,
            ),
            CharacterInfo::new(
                CharacterConfig {
                    id: "char-openai-nokey".to_string(),
                    name: "kuro".to_string(),
                    display_name: "Kuro".to_string(),
                    color: "#9966ff".to_string(),
                    duties: "Security".to_string(),
                    personality: "Dry".to_string(),
                    greetings: Vec::new(),
                },
                false,
            ),
        ];

        let mut settings = boxxy_settings::Settings::default();
        settings.claw_model = Some(ModelProvider::Anthropic(
            AnthropicModel::ClaudeSonnet5,
            None,
        ));
        settings
            .api_keys
            .insert("Anthropic".to_string(), "sk-ant-synthetic".to_string());
        settings
            .api_keys
            .insert("Gemini".to_string(), "gem-synthetic".to_string());
        settings.character_models.insert(
            "char-gemini".to_string(),
            ModelProvider::Gemini(GeminiModel::Flash3_8, Some(ThinkingLevel::Low)),
        );
        // Kuro is assigned OpenAI, but no OpenAI API key is configured -> must NOT be advertised as Ready
        settings.character_models.insert(
            "char-openai-nokey".to_string(),
            ModelProvider::OpenAi(OpenAiModel::Gpt6Astra, None),
        );

        let peers = find_image_capable_characters_in_catalog(&settings, "char-claude", &catalog);
        assert_eq!(
            peers,
            vec![(
                "Levi Kujo".to_string(),
                "levi-kujo".to_string(),
                "Gemini".to_string()
            )]
        );

        // Excluded when querying for Levi himself
        let self_peers =
            find_image_capable_characters_in_catalog(&settings, "char-gemini", &catalog);
        assert!(self_peers.is_empty());
    }

    #[test]
    fn character_creator_tool_flag_tracks_default_off_skill_toggle() {
        let default_settings = boxxy_settings::Settings::default();
        let cfg_default = AgentConfig::from_env_for_character(
            &default_settings,
            None,
            WebSearchEngine::Off,
            String::new(),
        );
        assert!(
            !cfg_default.character_creator_enabled,
            "boxxy-character-creator must be off by default"
        );

        let enabled_settings = boxxy_settings::Settings {
            disabled_skills: vec!["boxxy-theme-creator".to_string()],
            ..boxxy_settings::Settings::default()
        };
        let cfg_enabled = AgentConfig::from_env_for_character(
            &enabled_settings,
            None,
            WebSearchEngine::Off,
            String::new(),
        );
        assert!(cfg_enabled.character_creator_enabled);
    }

    #[test]
    fn merge_session_credentials_preserves_settings_keys_across_providers_and_skips_blanks() {
        let mut settings = boxxy_settings::Settings::default();
        settings
            .api_keys
            .insert("Gemini".to_string(), "gem-from-settings".to_string());
        settings
            .api_keys
            .insert("Anthropic".to_string(), "ant-from-settings".to_string());
        settings.ollama_base_url = "http://127.0.0.1:11434".to_string();

        let mut ipc_keys = std::collections::HashMap::new();
        ipc_keys.insert("Anthropic".to_string(), "ant-from-ipc".to_string());
        ipc_keys.insert("Gemini".to_string(), "   ".to_string());

        let merged = merge_session_credentials(&settings, &ipc_keys, "");
        assert_eq!(
            merged.api_keys.get("Anthropic").map(String::as_str),
            Some("ant-from-ipc")
        );
        assert_eq!(
            merged.api_keys.get("Gemini").map(String::as_str),
            Some("gem-from-settings")
        );
        assert_eq!(merged.ollama_url, "http://127.0.0.1:11434");
    }
}
