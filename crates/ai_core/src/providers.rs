//! Provider model factory mapping [`ModelProvider`] + [`AiCredentials`] into [`ProviderModelBackend`].

use crate::catalog::ollama_context_tokens;
use crate::chatgpt_auth::{
    CHATGPT_OAUTH_SENTINEL, build_chatgpt_model_spec, explicit_token_chatgpt_authenticator,
    shared_chatgpt_authenticator,
};
use crate::copilot_auth::{
    COPILOT_OAUTH_SENTINEL, build_copilot_model_spec, explicit_token_copilot_authenticator,
    shared_copilot_authenticator,
};
use crate::credentials::AiCredentials;
use crate::reasoning::{
    recommended_max_tokens_for_reasoning, resolve_model_reasoning_with_endpoints,
};
use boxxy_models::{ModelProvider, OpenAiApiRoute, OpenAiCompatibleEndpoint, ThinkingLevel};
pub use boxxy_models::{fetch_llamacpp_models, fetch_openai_compatible_models};
use rig::completion::Reasoning;

/// Type-erased completion model or live signed-in credential handler (`SignedInModel`).
#[expect(
    clippy::large_enum_variant,
    reason = "built once per agent and consumed right away"
)]
pub enum ProviderModelBackend {
    Static(rig::DynModel<rig::operation::Completion>),
    SignedIn(rig::serve::ErasedHandler),
}

impl ProviderModelBackend {
    /// Constructs a [`rig::agent::AgentBuilder`] wired to this model backend.
    pub fn into_agent_builder(self) -> rig::agent::AgentBuilder {
        match self {
            Self::Static(dyn_model) => rig::agent::AgentBuilder::new(dyn_model),
            Self::SignedIn(handler) => {
                let handlers = rig::handlers::Handlers::default();
                let model_key = rig::effect::HandlerKey::from("boxxy/model:default");
                let _ = handlers.register_erased(model_key.clone(), handler);
                rig::agent::AgentBuilder::over_handlers(handlers, "boxxy", model_key)
            }
        }
    }
}

/// Type-erased completion backend paired with its telemetry provider label, model identifier,
/// and resolved [`Reasoning`] option.
pub type BuiltProviderModel = (ProviderModelBackend, String, String, Option<Reasoning>);

const DEFAULT_CUSTOM_BASE_URL: &str = "http://localhost:8000/v1";

fn finish_provider_model(
    dyn_model: rig::DynModel<rig::operation::Completion>,
    provider_label: &str,
    model_id: &str,
    provider: &ModelProvider,
    thinking: Option<ThinkingLevel>,
    creds: &AiCredentials,
) -> BuiltProviderModel {
    let reasoning = resolve_model_reasoning_with_endpoints(
        provider,
        thinking,
        &creds.openai_compatible_endpoints,
    );
    (
        ProviderModelBackend::Static(dyn_model),
        provider_label.to_owned(),
        model_id.to_owned(),
        reasoning,
    )
}

fn build_chatgpt_model(
    provider: &ModelProvider,
    model_id: &str,
    thinking: Option<ThinkingLevel>,
    creds: &AiCredentials,
) -> BuiltProviderModel {
    let spec = build_chatgpt_model_spec(model_id);
    let key = creds.resolve_api_key("ChatGPT");
    let auth = if !key.is_empty() && key.as_ref() != CHATGPT_OAUTH_SENTINEL {
        explicit_token_chatgpt_authenticator(key.into_owned())
    } else {
        shared_chatgpt_authenticator()
    };
    let http = rig::rig_reqwest::shared();
    let backend = rig::client::signed_in::SignedInModel::new(spec, auth, http).map_or_else(
        |_| {
            let fallback = rig::providers::chatgpt::new("").completion(model_id);
            ProviderModelBackend::Static(fallback.into())
        },
        |signed_in| ProviderModelBackend::SignedIn(rig::serve::ErasedHandler::new(signed_in)),
    );
    let reasoning = resolve_model_reasoning_with_endpoints(
        provider,
        thinking,
        &creds.openai_compatible_endpoints,
    );
    (
        backend,
        "ChatGPT".to_owned(),
        model_id.to_owned(),
        reasoning,
    )
}

fn build_copilot_model(
    provider: &ModelProvider,
    model_id: &str,
    thinking: Option<ThinkingLevel>,
    creds: &AiCredentials,
) -> BuiltProviderModel {
    let spec = build_copilot_model_spec(model_id);
    let key = creds.resolve_api_key("GitHub Copilot");
    let auth = if !key.is_empty() && key.as_ref() != COPILOT_OAUTH_SENTINEL {
        explicit_token_copilot_authenticator(key.as_ref())
    } else {
        shared_copilot_authenticator()
    };
    let http = rig::rig_reqwest::shared();
    let backend = rig::client::signed_in::SignedInModel::new(spec, auth, http).map_or_else(
        |_| {
            let fallback = rig::providers::openai::OpenAIConfig::with_key(
                &rig::providers::copilot::DIALECT,
                "",
            )
            .client()
            .completion(model_id);
            ProviderModelBackend::Static(fallback.into())
        },
        |signed_in| ProviderModelBackend::SignedIn(rig::serve::ErasedHandler::new(signed_in)),
    );
    let reasoning = resolve_model_reasoning_with_endpoints(
        provider,
        thinking,
        &creds.openai_compatible_endpoints,
    );
    (
        backend,
        "GitHub Copilot".to_owned(),
        model_id.to_owned(),
        reasoning,
    )
}

fn build_opencode_gateway_model(
    provider_label: &str,
    catalog_vendor: &str,
    model_id: &str,
    is_go: bool,
    provider: &ModelProvider,
    thinking: Option<ThinkingLevel>,
    creds: &AiCredentials,
) -> BuiltProviderModel {
    let key = creds.resolve_api_key(provider_label);
    let reference = format!("{catalog_vendor}/{model_id}");
    let dyn_model = rig::catalog::Catalog::builtin()
        .connect_with(
            &reference,
            rig::providers::registry::ConnectOptions::new().api_key(key.as_ref()),
        )
        .unwrap_or_else(|_| {
            let client = if is_go {
                rig::providers::opencode::go_new(key.as_ref())
            } else {
                rig::providers::opencode::new(key.as_ref())
            };
            client.completion(model_id).into()
        });
    finish_provider_model(
        dyn_model,
        provider_label,
        model_id,
        provider,
        thinking,
        creds,
    )
}

fn build_custom_openai_model(
    provider: &ModelProvider,
    provider_name: &str,
    model_id: &str,
    thinking: Option<ThinkingLevel>,
    creds: &AiCredentials,
    stateless: bool,
) -> BuiltProviderModel {
    let endpoint = creds.find_custom_endpoint(provider_name);
    let trimmed_model_id = model_id.trim();

    let base_url = endpoint
        .map(|e| e.base_url.trim().trim_end_matches('/'))
        .filter(|u| !u.is_empty())
        .unwrap_or(DEFAULT_CUSTOM_BASE_URL);

    let key = creds.resolve_custom_api_key(provider_name, endpoint);
    let requires_api_key = endpoint.is_none_or(|e| e.requires_api_key);

    let route = endpoint
        .and_then(|e| e.find_model(trimmed_model_id))
        .map_or_else(
            || OpenAiApiRoute::infer_for_model(base_url, trimmed_model_id),
            |m| m.route,
        );

    let mut config =
        rig::providers::openai::OpenAIConfig::new(key.as_ref()).with_base_url(base_url);
    config.dialect.quirks.done_without_finish_reason = true;
    if key.is_empty() && !requires_api_key {
        config = config.with_auth(rig::providers::openai::wire::Auth::OptionalBearer);
    }
    let client = config.client();

    let dyn_model: rig::DynModel<rig::operation::Completion> = match route {
        OpenAiApiRoute::ChatCompletions => client.chat(trimmed_model_id).into(),
        OpenAiApiRoute::Responses => {
            let mut model = client.responses(trimmed_model_id);
            if stateless {
                model.wire = model.wire.with_store(false);
            }
            model.into()
        }
    };

    finish_provider_model(
        dyn_model,
        "Custom Endpoints",
        trimmed_model_id,
        provider,
        thinking,
        creds,
    )
}

/// Returns `true` when `provider` speaks through a local, custom, or multi-backend gateway
/// that may emit non-standard `finish_reason` strings on normal completion stops.
///
/// Native first-party providers (such as Gemini, where `MALFORMED_FUNCTION_CALL` and
/// `RECITATION` arrive as `FinishReason::Other`) keep strict finish-reason validation.
#[must_use]
pub const fn needs_relaxed_finish_reasons(provider: &ModelProvider) -> bool {
    matches!(
        provider,
        ModelProvider::OpenAiCompatible { .. }
            | ModelProvider::OpenRouter(_)
            | ModelProvider::Ollama(_)
            | ModelProvider::LlamaCpp(_)
    )
}

const fn supports_session_cache_key(provider: &ModelProvider) -> bool {
    matches!(
        provider,
        ModelProvider::ChatGpt(_, _)
            | ModelProvider::OpenAi(_, _)
            | ModelProvider::Xai(_, _)
            | ModelProvider::Mistral(_, _)
            | ModelProvider::Moonshot(_, _)
            | ModelProvider::OpenCodeGo(_, _)
            | ModelProvider::OpenCodeZen(_, _)
    )
}

/// Retries a model call that an overloaded provider or a broken connection ended, before any
/// text or tool call of it was used.
///
/// Rate limits and timeouts are left out: rig waits as long as `Retry-After` says without any
/// limit, and a stalled stream has already kept the user waiting for minutes.
fn turn_retry_policy() -> rig::driver::RetryPolicy {
    rig::driver::RetryPolicy::new(2).on([
        rig::error::FailureClass::Overloaded,
        rig::error::FailureClass::Transport,
    ])
}

/// Applies Boxxy's portable caching, finish-reason scoping, budget `max_tokens` headroom,
/// and `OpenAI` reasoning-summary configuration onto a [`rig::agent::AgentBuilder`].
pub fn configure_agent_builder(
    mut builder: rig::agent::AgentBuilder,
    provider: &ModelProvider,
    reasoning: Option<Reasoning>,
    endpoints: &[OpenAiCompatibleEndpoint],
    session_cache_key: Option<&str>,
    stateless: bool,
) -> rig::agent::AgentBuilder {
    let mut gen_options = rig::completion::GenerationOptions::default()
        .on_unsupported(rig::completion::OnUnsupported::Ignore);

    if !stateless {
        let retention = if matches!(provider, ModelProvider::ChatGpt(_, _)) {
            rig::completion::CacheRetention::Long
        } else {
            rig::completion::CacheRetention::Short
        };
        gen_options = gen_options.cache(retention);
        if let Some(key) = session_cache_key.map(str::trim).filter(|k| !k.is_empty())
            && supports_session_cache_key(provider)
        {
            gen_options = gen_options.cache_key(key);
        }
    }

    let is_effort = matches!(reasoning, Some(Reasoning::Effort(_)));
    if let Some(max_tok) = recommended_max_tokens_for_reasoning(provider, reasoning, endpoints) {
        builder = builder.max_tokens(max_tok);
    }
    if let Some(r) = reasoning {
        gen_options = gen_options.reasoning(r);
    }

    builder = builder
        .options(gen_options)
        .accept_unknown_finish_reasons(needs_relaxed_finish_reasons(provider))
        .turn_retry(turn_retry_policy());

    if is_effort && matches!(provider, ModelProvider::OpenAi(_, _)) {
        builder = builder.opt(
            rig::providers::openai::extension::REASONING_SUMMARY,
            rig::providers::openai::extension::ReasoningSummary::Auto,
        );
    }

    if let Some(tokens) = ollama_context_tokens(provider) {
        builder = builder.opt(
            rig::providers::ollama::extension::NUM_CTX,
            u32::try_from(tokens).unwrap_or(u32::MAX),
        );
    }

    if let ModelProvider::OpenRouter(cfg) = provider {
        let routed_providers = cfg.parsed_providers();
        let session_id = (!stateless)
            .then(|| session_cache_key.map(str::trim).filter(|k| !k.is_empty()))
            .flatten();
        if !routed_providers.is_empty() {
            let prefs = if routed_providers.len() == 1 {
                rig::providers::openrouter::extension::ProviderPreferences::new()
                    .only(routed_providers)
            } else {
                rig::providers::openrouter::extension::ProviderPreferences::new()
                    .order(routed_providers.clone())
                    .only(routed_providers)
            };
            builder = builder.opt(rig::providers::openrouter::extension::PROVIDER, prefs);
        }
        if let Some(sid) = session_id {
            builder = builder.opt(rig::providers::openrouter::extension::SESSION_ID, sid);
        }
    }

    builder
}

/// Resolves a [`ModelProvider`] and [`AiCredentials`] into a type-erased [`rig::DynModel`].
///
/// Returns `(dyn_model, telemetry_provider_label, api_model_name, resolved_reasoning)`.
#[must_use]
pub fn build_provider_model(provider: &ModelProvider, creds: &AiCredentials) -> BuiltProviderModel {
    build_provider_model_with_options(provider, creds, false)
}

/// Resolves a [`ModelProvider`] and [`AiCredentials`] into a type-erased [`rig::DynModel`].
///
/// When `stateless` is `true` (e.g. `/incognito`), disables server-side response storage
/// (`"store": false`) on `/responses` wires.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn build_provider_model_with_options(
    provider: &ModelProvider,
    creds: &AiCredentials,
    stateless: bool,
) -> BuiltProviderModel {
    match provider {
        ModelProvider::ChatGpt(m, t) => {
            build_chatgpt_model(provider, m.api_name().trim(), *t, creds)
        }
        ModelProvider::Copilot(m, t) => {
            build_copilot_model(provider, m.api_name().trim(), *t, creds)
        }
        ModelProvider::Gemini(m, t) => {
            let id = m.api_name().trim();
            let key = creds.resolve_api_key("Gemini");
            let model = rig::providers::gemini::Gemini::new(key.as_ref()).completion(id);
            finish_provider_model(model.into(), "Gemini", id, provider, *t, creds)
        }
        ModelProvider::Ollama(name) => {
            let mut cfg = rig::providers::ollama::OllamaConfig::new();
            if let Some(base_url) = creds.effective_ollama_url() {
                cfg = cfg.with_base_url(base_url);
            }
            let id = name.trim();
            let model = cfg.client().native_completion(id);
            (
                ProviderModelBackend::Static(model.into()),
                "Ollama".to_owned(),
                id.to_owned(),
                None,
            )
        }
        ModelProvider::LlamaCpp(name) => {
            let id = name.trim();
            let key = creds.resolve_api_key("llama.cpp");
            let base_url = creds.effective_llama_cpp_url();
            let mut config = rig::providers::openai::OpenAIConfig::with_key(
                &rig::providers::openai::wire::LLAMACPP,
                key.as_ref(),
            )
            .with_base_url(&base_url);
            config.dialect.quirks.done_without_finish_reason = true;
            let model = config.client().chat(id);
            finish_provider_model(model.into(), "llama.cpp", id, provider, None, creds)
        }
        ModelProvider::Anthropic(m, t) => {
            let id = m.api_name().trim();
            let key = creds.resolve_api_key("Anthropic");
            let model = rig::providers::anthropic::Anthropic::new(key.as_ref()).completion(id);
            finish_provider_model(model.into(), "Anthropic", id, provider, *t, creds)
        }
        ModelProvider::OpenAi(m, t) => {
            let id = m.api_name().trim();
            let key = creds.resolve_api_key("OpenAI");
            let mut model = rig::providers::openai::OpenAI::new(key.as_ref()).completion(id);
            if stateless
                && let rig::providers::openai::wire::OpenAiWire::Responses(ref mut r) = model.wire
            {
                r.store = Some(false);
            }
            finish_provider_model(model.into(), "OpenAI", id, provider, *t, creds)
        }
        ModelProvider::OpenRouter(cfg) => {
            let id = cfg.model.trim();
            let key = creds.resolve_api_key("OpenRouter");
            let model = rig::providers::openrouter::new(key.as_ref()).chat(id);
            finish_provider_model(
                model.into(),
                "OpenRouter",
                id,
                provider,
                cfg.thinking,
                creds,
            )
        }
        ModelProvider::DeepSeek(m) => {
            let id = m.api_name().trim();
            let key = creds.resolve_api_key("DeepSeek");
            let model = rig::providers::deepseek::new(key.as_ref()).chat(id);
            (
                ProviderModelBackend::Static(model.into()),
                "DeepSeek".to_owned(),
                id.to_owned(),
                None,
            )
        }
        ModelProvider::Moonshot(m, t) => {
            let id = m.api_name().trim();
            let key = creds.resolve_api_key("Moonshot");
            let model = rig::providers::moonshot::new(key.as_ref()).chat(id);
            finish_provider_model(model.into(), "Moonshot", id, provider, *t, creds)
        }
        ModelProvider::Xai(m, t) => {
            let id = m.api_name().trim();
            let key = creds.resolve_api_key("xAI");
            let mut model = rig::providers::xai::new(key.as_ref()).completion(id);
            if stateless
                && let rig::providers::openai::wire::OpenAiWire::Responses(ref mut r) = model.wire
            {
                r.store = Some(false);
            }
            finish_provider_model(model.into(), "xAI", id, provider, *t, creds)
        }
        ModelProvider::Zai(m, t) => {
            let id = m.api_name().trim();
            let key = creds.resolve_api_key("Z.ai");
            let model = rig::providers::zai::new(key.as_ref()).chat(id);
            finish_provider_model(model.into(), "Z.ai", id, provider, *t, creds)
        }
        ModelProvider::ZaiCoding(m, t) => {
            let id = m.api_name().trim();
            let key = creds.resolve_api_key("Z.ai Coding Plan");
            let model = rig::providers::openai::OpenAIConfig::with_key(
                &rig::providers::openai::wire::ZAI_CODING,
                key.as_ref(),
            )
            .client()
            .chat(id);
            finish_provider_model(model.into(), "Z.ai Coding Plan", id, provider, *t, creds)
        }
        ModelProvider::Mistral(m, t) => {
            let id = m.api_name().trim();
            let key = creds.resolve_api_key("Mistral");
            let model = rig::providers::mistral::new(key.as_ref()).chat(id);
            finish_provider_model(model.into(), "Mistral", id, provider, *t, creds)
        }
        ModelProvider::MiniMax(m, t) => {
            let id = m.api_name().trim();
            let key = creds.resolve_api_key("MiniMax");
            let model = rig::providers::minimax::new(key.as_ref()).chat(id);
            finish_provider_model(model.into(), "MiniMax", id, provider, *t, creds)
        }
        ModelProvider::Groq(m, t) => {
            let id = m.api_name().trim();
            let key = creds.resolve_api_key("Groq");
            let model = rig::providers::groq::new(key.as_ref()).chat(id);
            finish_provider_model(model.into(), "Groq", id, provider, *t, creds)
        }
        ModelProvider::OpenCodeZen(m, t) => build_opencode_gateway_model(
            "OpenCode Zen",
            "opencode",
            m.api_name().trim(),
            false,
            provider,
            *t,
            creds,
        ),
        ModelProvider::OpenCodeGo(m, t) => build_opencode_gateway_model(
            "OpenCode Go",
            "opencode-go",
            m.api_name().trim(),
            true,
            provider,
            *t,
            creds,
        ),
        ModelProvider::OpenAiCompatible {
            provider_name,
            model_id,
            thinking,
        } => build_custom_openai_model(
            provider,
            provider_name,
            model_id,
            *thinking,
            creds,
            stateless,
        ),
    }
}
