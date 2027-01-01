//! Native `GitHub Copilot` subscription OAuth management, status caching, and model spec resolution
//! built on [`rig::providers::copilot::auth`] and [`rig::client::signed_in::SignedInModel`].

use arc_swap::ArcSwap;
use boxxy_models::{
    DEFAULT_COPILOT_MODEL, catalog_get_spec, resolve_any_catalog_spec, set_copilot_account_models,
};
use parking_lot::Mutex;
use rig::catalog::ModelSpec;
use rig::providers::auth::{
    AuthContext, DeviceCodeHandler, FileTokenStore, MemoryTokenStore, TokenStore as _,
};
use rig::providers::copilot::auth::{AuthSource, Authenticator};
use rig::providers::registry::ProviderId;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::{SystemTime, UNIX_EPOCH};

/// Non-secret marker inserted into `Settings::get_effective_api_keys` under `"GitHub Copilot"`.
///
/// Signals that a `GitHub Copilot` OAuth session is active on disk so UI selectors treat the
/// provider as ready without exposing OAuth or session tokens in `Settings`.
pub const COPILOT_OAUTH_SENTINEL: &str = "__boxxy_copilot_oauth__";

const COPILOT_STORE_KEY: &str = "copilot";
const COPILOT_PROFILE_FILENAME: &str = "copilot_profile.json";
const MAX_AUTH_FILE_BYTES: u64 = 64 * 1024;
const TOKEN_EXPIRY_SKEW_SECS: i64 = 60;
const MAX_DISPLAY_FIELD_CHARS: usize = 96;

/// Non-secret snapshot of the current `GitHub Copilot` authentication state.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CopilotAuthStatus {
    pub signed_in: bool,
    pub from_env_token: bool,
    pub login: Option<String>,
    pub plan_type: Option<String>,
}

impl CopilotAuthStatus {
    /// Formats a concise human-readable subtitle for the Preferences -> APIs & Subscriptions row.
    #[must_use]
    pub fn format_subtitle(&self) -> String {
        if !self.signed_in {
            return "Use your GitHub Copilot subscription (Claude, GPT, Gemini) via OAuth."
                .to_owned();
        }
        if self.from_env_token {
            return "Connected via GITHUB_COPILOT_TOKEN environment variable.".to_owned();
        }

        let plan_badge = self.plan_type.as_deref().map(format_copilot_plan_label);
        match (self.login.as_deref(), plan_badge.as_deref()) {
            (Some(login), Some(plan)) => format!("Connected · @{login} ({plan})"),
            (Some(login), None) => format!("Connected · @{login}"),
            (None, Some(plan)) => format!("Connected ({plan})"),
            (None, None) => "Connected".to_owned(),
        }
    }
}

/// Real-time status event emitted while an interactive `GitHub Copilot` device-code sign-in runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CopilotSignInPrompt {
    DeviceCode {
        verification_uri: String,
        user_code: String,
    },
}

#[derive(Debug, Deserialize, Default)]
struct StoredCopilotRecord {
    github_token: Option<String>,
    token: Option<String>,
    expires_at: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct StoredCopilotProfile {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    login: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    plan_type: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GitHubUserResponse {
    login: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CopilotInternalUserResponse {
    copilot_plan: Option<String>,
}

static COPILOT_STATUS_CACHE: LazyLock<ArcSwap<Option<(PathBuf, CopilotAuthStatus)>>> =
    LazyLock::new(|| ArcSwap::from_pointee(None));

static SHARED_AUTHENTICATOR: LazyLock<Mutex<Option<(PathBuf, Authenticator)>>> =
    LazyLock::new(|| Mutex::new(None));

fn format_copilot_plan_label(raw: &str) -> String {
    match raw.trim().to_ascii_lowercase().as_str() {
        "free" | "copilot_free" => "Free".to_owned(),
        "individual" | "pro" | "copilot_for_individual_user" => "Pro".to_owned(),
        "individual_pro" | "pro_plus" | "pro+" => "Pro+".to_owned(),
        "business" | "copilot_for_business" => "Business".to_owned(),
        "enterprise" | "copilot_enterprise" => "Enterprise".to_owned(),
        other => {
            let cleaned = other.replace('_', " ");
            let mut chars = cleaned.chars();
            chars.next().map_or_else(String::new, |first| {
                format!("{}{}", first.to_uppercase(), chars.as_str())
            })
        }
    }
}

fn sanitize_claim_field(raw: &str) -> Option<String> {
    let trimmed = raw.trim().trim_start_matches('@');
    if trimmed.is_empty() {
        return None;
    }
    let cleaned: String = trimmed
        .chars()
        .filter(|c| !c.is_control())
        .take(MAX_DISPLAY_FIELD_CHARS)
        .collect();
    let final_trimmed = cleaned.trim();
    (!final_trimmed.is_empty()).then(|| final_trimmed.to_owned())
}

fn is_token_expired(expires_at: Option<i64>) -> bool {
    let Some(exp) = expires_at else {
        return false;
    };
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX));
    now.saturating_add(TOKEN_EXPIRY_SKEW_SECS) >= exp
}

fn read_bounded_json<T: serde::de::DeserializeOwned>(path: &Path) -> Option<T> {
    let meta = fs::symlink_metadata(path).ok()?;
    if meta.file_type().is_symlink() || !meta.is_file() || meta.len() > MAX_AUTH_FILE_BYTES {
        return None;
    }
    let raw = fs::read_to_string(path).ok()?;
    serde_json::from_str::<T>(&raw).ok()
}

fn write_copilot_profile_in(config_dir: &Path, profile: &StoredCopilotProfile) {
    let auth_dir = copilot_auth_dir_in(config_dir);
    if fs::create_dir_all(&auth_dir).is_err() {
        return;
    }
    let Ok(payload) = serde_json::to_string(profile) else {
        return;
    };
    let target = auth_dir.join(COPILOT_PROFILE_FILENAME);
    let tmp = auth_dir.join(format!("{COPILOT_PROFILE_FILENAME}.tmp"));
    #[cfg(unix)]
    {
        use std::io::Write as _;
        use std::os::unix::fs::OpenOptionsExt as _;
        if let Ok(mut file) = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp)
            && file.write_all(payload.as_bytes()).is_ok()
            && file.sync_data().is_ok()
        {
            let _ = fs::rename(&tmp, &target);
        } else {
            let _ = fs::remove_file(&tmp);
        }
    }
    #[cfg(not(unix))]
    {
        if fs::write(&tmp, payload.as_bytes()).is_ok() {
            let _ = fs::rename(&tmp, &target);
        } else {
            let _ = fs::remove_file(&tmp);
        }
    }
}

/// Returns the directory holding OAuth token files (`<config_dir>/auth`).
#[must_use]
pub fn copilot_auth_dir_in(config_dir: &Path) -> PathBuf {
    config_dir.join("auth")
}

/// Inspects `GitHub Copilot` authentication status on disk for `config_dir` (and `GITHUB_COPILOT_TOKEN`)
/// without making any network requests.
#[must_use]
pub fn inspect_copilot_auth_in(config_dir: &Path) -> CopilotAuthStatus {
    if let Ok(env_token) = std::env::var("GITHUB_COPILOT_TOKEN")
        && !env_token.trim().is_empty()
    {
        return CopilotAuthStatus {
            signed_in: true,
            from_env_token: true,
            login: None,
            plan_type: None,
        };
    }

    let auth_dir = copilot_auth_dir_in(config_dir);
    let Some(record) = read_bounded_json::<StoredCopilotRecord>(&auth_dir.join("copilot.json"))
    else {
        return CopilotAuthStatus::default();
    };

    let has_github_token = record
        .github_token
        .as_deref()
        .is_some_and(|t| !t.trim().is_empty());
    let has_live_session = record
        .token
        .as_deref()
        .is_some_and(|t| !t.trim().is_empty())
        && !is_token_expired(record.expires_at);

    if !has_github_token && !has_live_session {
        return CopilotAuthStatus::default();
    }

    let profile =
        read_bounded_json::<StoredCopilotProfile>(&auth_dir.join(COPILOT_PROFILE_FILENAME))
            .unwrap_or_default();

    CopilotAuthStatus {
        signed_in: true,
        from_env_token: false,
        login: profile.login.as_deref().and_then(sanitize_claim_field),
        plan_type: profile.plan_type.as_deref().and_then(sanitize_claim_field),
    }
}

/// Returns the cached [`CopilotAuthStatus`] for the active config directory (populating once if uninitialized).
#[must_use]
pub fn copilot_auth_status() -> CopilotAuthStatus {
    let config_dir = boxxy_sys_utils::get_config_dir();
    if let Some((ref cached_dir, ref status)) = **COPILOT_STATUS_CACHE.load()
        && cached_dir == &config_dir
    {
        return status.clone();
    }
    let fresh = inspect_copilot_auth_in(&config_dir);
    COPILOT_STATUS_CACHE.store(Arc::new(Some((config_dir, fresh.clone()))));
    fresh
}

/// Returns `true` when `GitHub Copilot` is authenticated via stored OAuth credentials or `GITHUB_COPILOT_TOKEN`.
#[must_use]
pub fn is_copilot_oauth_signed_in() -> bool {
    copilot_auth_status().signed_in
}

/// Re-evaluates `<config_dir>/auth/copilot.json` from disk and updates the lock-free status cache.
///
/// Clears the shared [`Authenticator`] handle so cross-process sign-in / sign-out transitions
/// drop any remembered session token immediately.
pub fn refresh_copilot_auth_status() -> CopilotAuthStatus {
    let config_dir = boxxy_sys_utils::get_config_dir();
    {
        let mut guard = SHARED_AUTHENTICATOR.lock();
        if guard
            .as_ref()
            .is_some_and(|(cached_dir, _)| cached_dir == &config_dir)
        {
            *guard = None;
        }
    }
    let fresh = inspect_copilot_auth_in(&config_dir);
    if !fresh.signed_in {
        set_copilot_account_models(None);
    }
    COPILOT_STATUS_CACHE.store(Arc::new(Some((config_dir, fresh.clone()))));
    fresh
}

/// Returns a process-wide [`Authenticator`] for the active `config_dir`.
///
/// Uses `allow_device_flow = false` so background agent turns fail cleanly instead of blocking
/// headless tasks if the stored GitHub OAuth token was revoked.
#[must_use]
pub fn shared_copilot_authenticator() -> Authenticator {
    let config_dir = boxxy_sys_utils::get_config_dir();
    let mut guard = SHARED_AUTHENTICATOR.lock();
    if let Some((ref cached_dir, ref auth)) = *guard
        && cached_dir == &config_dir
    {
        return auth.clone();
    }

    let store = FileTokenStore::new(copilot_auth_dir_in(&config_dir));
    let auth = Authenticator::new(
        AuthSource::OAuth,
        store,
        DeviceCodeHandler::default(),
        false,
    );
    *guard = Some((config_dir, auth.clone()));
    auth
}

/// Builds an [`Authenticator`] for an explicit token override (either a raw Copilot `tid=...`
/// session token or a GitHub OAuth access token exchanged via `copilot_internal/v2/token`).
#[expect(
    clippy::redundant_pub_crate,
    reason = "workspace unreachable_pub = deny forbids pub items in private modules unless re-exported"
)]
#[must_use]
pub(crate) fn explicit_token_copilot_authenticator(token: &str) -> Authenticator {
    let trimmed = token.trim().to_owned();
    let source = if trimmed.starts_with("tid=") || trimmed.contains(";exp=") {
        AuthSource::ApiKey(trimmed)
    } else {
        AuthSource::GitHubAccessToken(trimmed)
    };
    Authenticator::new(
        source,
        MemoryTokenStore::default(),
        DeviceCodeHandler::default(),
        false,
    )
}

/// Builds a [`ModelSpec`] targeted at the `"copilot"` subscription dialect for `model_id`.
///
/// Prefers the built-in `"copilot"` catalog entry, falling back to re-targeting a matching
/// canonical spec or synthesizing a tool-capable spec for newly rolled-out Copilot models.
///
/// # Panics
/// Panics only if Rig's built-in catalog were missing its own `"copilot"` vendor registration.
#[must_use]
pub fn build_copilot_model_spec(model_id: &str) -> ModelSpec {
    let trimmed = model_id.trim();
    let effective_id = if trimmed.is_empty() {
        DEFAULT_COPILOT_MODEL
    } else {
        trimmed
    };

    if let Some(spec) = catalog_get_spec("copilot", effective_id) {
        let mut exact = spec.clone();
        effective_id.clone_into(&mut exact.id);
        exact.pricing = None;
        return exact;
    }

    let copilot_pid = ProviderId::catalog(rig::providers::copilot::PROVIDER_NAME)
        .expect("rig builtin catalog registers 'copilot'");

    if let Some(base) = resolve_any_catalog_spec(effective_id) {
        let mut adapted = base.clone();
        effective_id.clone_into(&mut adapted.id);
        adapted.provider = copilot_pid;
        adapted.tools = true;
        adapted.pricing = None;
        adapted.caching.retention.clear();
        adapted.details.modes.clear();

        // Strip upstream-only Anthropic/OpenAI compat flags that do not apply to Copilot's gateway.
        adapted.compat.adaptive_thinking = false;
        adapted.compat.thinking_off = None;
        adapted.compat.mid_conversation_system = false;
        adapted.compat.rejects_forced_tool_choice = false;
        adapted.compat.binds_context = false;
        adapted.compat.prompt_cache_options = false;
        adapted.compat.prefill = false;

        // Preserve `/responses` routing when the base spec requires the Responses wire
        // (`ChatTools::Never`, non-disableable `ChatTools::ReasoningOff`, `*codex*`, or an
        // existing `responses` / `@ai-sdk/openai` route), while stripping foreign vendor URLs/headers.
        let base_routes_responses = base.details.provider.as_ref().is_some_and(|p| {
            p.shape.as_deref() == Some("responses")
                || (p.npm.as_deref() == Some("@ai-sdk/openai") && p.shape.is_none())
        });
        let requires_responses =
            rig::providers::copilot::wire::routes_through_responses(effective_id)
                || base_routes_responses
                || matches!(base.compat.chat_tools, Some(rig::catalog::ChatTools::Never))
                || (matches!(
                    base.compat.chat_tools,
                    Some(rig::catalog::ChatTools::ReasoningOff)
                ) && base.reasoning.can_disable() == Some(false));

        adapted.details.provider = if requires_responses {
            let mut route_override = rig::catalog::ProviderOverride::default();
            route_override.shape = Some("responses".to_owned());
            Some(route_override)
        } else {
            None
        };

        // Copilot's `/responses` dialect accepts effort levels (`Low`..`Max`) and rejects
        // `Effort::Minimal`, `Reasoning::Off`, and `Reasoning::Budget`.
        if requires_responses
            && let rig::catalog::ReasoningSupport::Listed {
                ref mut levels,
                ref mut budget,
                ref mut can_disable,
                ..
            } = adapted.reasoning
        {
            levels.retain(|&e| e != rig::completion::Effort::Minimal);
            if levels.is_empty() && budget.is_some() {
                *levels = vec![
                    rig::completion::Effort::Low,
                    rig::completion::Effort::Medium,
                    rig::completion::Effort::High,
                ];
            }
            *budget = None;
            *can_disable = false;
        }

        return adapted;
    }

    let mut spec = ModelSpec::new(copilot_pid, effective_id)
        .with_tools(true)
        .with_reasoning(rig::catalog::ReasoningSupport::Unknown { default: None });
    spec.input.image = true;
    spec
}

async fn fetch_copilot_models_with_context(
    context: &AuthContext,
    http: &rig::http_client::DynHttpClient,
) -> Result<Vec<String>, String> {
    let mut config = rig::providers::openai::OpenAIConfig::with_key(
        &rig::providers::copilot::DIALECT,
        context.api_key.clone(),
    );
    if let Some(ref api_base) = context.api_base {
        config = config.with_base_url(api_base);
    }
    let list = config
        .connect(http.clone())
        .list_models()
        .await
        .map_err(|e| crate::error::describe_provider_error(&e))?;

    let slugs: Vec<String> = list
        .iter()
        .filter(|m| {
            m.r#type.as_deref() != Some("embeddings") && m.supports_tool_calls != Some(false)
        })
        .map(|m| m.id.clone())
        .collect();
    Ok(slugs)
}

/// Queries the signed-in `GitHub Copilot` account's live `GET /models` catalogue and updates
/// [`boxxy_models::set_copilot_account_models`].
///
/// # Errors
/// Returns a human-readable error if no valid `GitHub Copilot` credential is available or the request fails.
pub async fn refresh_copilot_account_models() -> Result<Vec<String>, String> {
    let http = rig::rig_reqwest::shared();
    let context: AuthContext = if let Ok(env_tok) = std::env::var("GITHUB_COPILOT_TOKEN")
        && !env_tok.trim().is_empty()
    {
        explicit_token_copilot_authenticator(&env_tok)
            .auth_context(&http)
            .await
            .map_err(|e| e.to_string())?
    } else {
        shared_copilot_authenticator()
            .auth_context(&http)
            .await
            .map_err(|e| e.to_string())?
    };

    let slugs = fetch_copilot_models_with_context(&context, &http).await?;
    set_copilot_account_models(Some(slugs.clone()));
    Ok(slugs)
}

async fn fetch_and_persist_copilot_profile(config_dir: &Path) {
    let record_path = copilot_auth_dir_in(config_dir).join("copilot.json");
    let Some(record) = read_bounded_json::<StoredCopilotRecord>(&record_path) else {
        return;
    };
    let Some(gh_token) = record
        .github_token
        .as_deref()
        .map(str::trim)
        .filter(|t| !t.is_empty())
    else {
        return;
    };

    let Ok(client) = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(5))
        .build()
    else {
        return;
    };

    let mut profile = StoredCopilotProfile::default();

    if let Ok(resp) = client
        .get("https://api.github.com/user")
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .header(reqwest::header::USER_AGENT, "Boxxy-Terminal")
        .header(reqwest::header::AUTHORIZATION, format!("Bearer {gh_token}"))
        .send()
        .await
        && resp.status().is_success()
        && let Ok(body) = resp.bytes().await
        && body.len() <= 32 * 1024
        && let Ok(parsed) = serde_json::from_slice::<GitHubUserResponse>(&body)
    {
        profile.login = parsed.login.as_deref().and_then(sanitize_claim_field);
    }

    if let Ok(resp) = client
        .get("https://api.github.com/copilot_internal/user")
        .header(reqwest::header::ACCEPT, "application/json")
        .header(reqwest::header::USER_AGENT, "Boxxy-Terminal")
        .header(reqwest::header::AUTHORIZATION, format!("token {gh_token}"))
        .send()
        .await
        && resp.status().is_success()
        && let Ok(body) = resp.bytes().await
        && body.len() <= 32 * 1024
        && let Ok(parsed) = serde_json::from_slice::<CopilotInternalUserResponse>(&body)
    {
        profile.plan_type = parsed
            .copilot_plan
            .as_deref()
            .and_then(sanitize_claim_field);
    }

    if profile.login.is_some() || profile.plan_type.is_some() {
        write_copilot_profile_in(config_dir, &profile);
    }
}

/// Runs an interactive `GitHub Copilot` OAuth device-code sign-in flow, persisting the
/// resulting GitHub OAuth token and exchanged Copilot session to `<config_dir>/auth/copilot.json`.
///
/// # Errors
/// Returns a user-facing error message if authorization fails, times out, or the GitHub account
/// has no active Copilot entitlement.
pub async fn sign_in_copilot_oauth<FPrompt>(on_prompt: FPrompt) -> Result<CopilotAuthStatus, String>
where
    FPrompt: Fn(CopilotSignInPrompt) + Send + Sync + 'static,
{
    let config_dir = boxxy_sys_utils::get_config_dir();
    let store = FileTokenStore::new(copilot_auth_dir_in(&config_dir));
    let _ = store.delete(COPILOT_STORE_KEY).await;

    let prompt_cb = Arc::new(on_prompt);
    let auth = Authenticator::new(
        AuthSource::OAuth,
        store.clone(),
        DeviceCodeHandler::new(move |prompt| {
            prompt_cb(CopilotSignInPrompt::DeviceCode {
                verification_uri: prompt.verification_uri,
                user_code: prompt.user_code,
            });
        }),
        true,
    );

    let http = rig::rig_reqwest::shared();
    let context = match auth.auth_context(&http).await {
        Ok(ctx) => ctx,
        Err(err) => {
            // Ensure a GitHub token without Copilot entitlement is not left behind on disk.
            let _ = store.delete(COPILOT_STORE_KEY).await;
            let _ = refresh_copilot_auth_status();
            return Err(err.to_string());
        }
    };

    fetch_and_persist_copilot_profile(&config_dir).await;
    let status = refresh_copilot_auth_status();

    if let Ok(slugs) = fetch_copilot_models_with_context(&context, &http).await {
        set_copilot_account_models(Some(slugs));
    }

    Ok(status)
}

/// Deletes `<config_dir>/auth/copilot.json` and any cached profile metadata, clearing in-memory
/// Copilot credentials and live model overrides.
///
/// # Errors
/// Returns an error if the local token store record could not be removed.
pub async fn sign_out_copilot_oauth() -> Result<CopilotAuthStatus, String> {
    let config_dir = boxxy_sys_utils::get_config_dir();
    let auth_dir = copilot_auth_dir_in(&config_dir);
    FileTokenStore::new(auth_dir.clone())
        .delete(COPILOT_STORE_KEY)
        .await
        .map_err(|e| e.to_string())?;
    let _ = fs::remove_file(auth_dir.join(COPILOT_PROFILE_FILENAME));
    set_copilot_account_models(None);
    Ok(refresh_copilot_auth_status())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serial_test::serial;

    #[test]
    #[serial(copilot_auth)]
    fn inspect_copilot_auth_parses_store_profile_and_handles_expiry() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let auth_dir = tmp.path().join("auth");
        fs::create_dir_all(&auth_dir).expect("create auth dir");

        // 1. Missing file -> signed out
        let initial = inspect_copilot_auth_in(tmp.path());
        assert!(!initial.signed_in);
        assert_eq!(
            initial.format_subtitle(),
            "Use your GitHub Copilot subscription (Claude, GPT, Gemini) via OAuth."
        );

        // 2. Stored OAuth record with github_token + profile metadata -> signed in even if session expired
        fs::write(
            auth_dir.join("copilot.json"),
            serde_json::json!({
                "github_token": "gho_synthetic_test_token",
                "token": "tid=expired",
                "expires_at": 1
            })
            .to_string(),
        )
        .expect("write copilot.json");
        write_copilot_profile_in(
            tmp.path(),
            &StoredCopilotProfile {
                login: Some("synthetic-dev".to_owned()),
                plan_type: Some("individual_pro".to_owned()),
            },
        );

        let active = inspect_copilot_auth_in(tmp.path());
        assert!(active.signed_in);
        assert!(!active.from_env_token);
        assert_eq!(active.login.as_deref(), Some("synthetic-dev"));
        assert_eq!(active.plan_type.as_deref(), Some("individual_pro"));
        assert_eq!(
            active.format_subtitle(),
            "Connected · @synthetic-dev (Pro+)"
        );

        // 3. Expired session token with NO github_token -> signed out
        fs::write(
            auth_dir.join("copilot.json"),
            serde_json::json!({
                "token": "tid=expired",
                "expires_at": 1
            })
            .to_string(),
        )
        .expect("write expired copilot.json");
        let expired = inspect_copilot_auth_in(tmp.path());
        assert!(!expired.signed_in);
    }

    #[test]
    fn build_copilot_model_spec_handles_catalog_adapted_and_novel_slugs() {
        let builtin = build_copilot_model_spec("claude-sonnet-5.5");
        assert_eq!(builtin.provider.vendor(), "copilot");
        assert_eq!(builtin.id, "claude-sonnet-5.5");
        assert!(builtin.tools);

        // `gpt-5.4-pro` exists under `"openai"` (not `"copilot"`): adapted spec must strip
        // OpenAI-only pricing/caching/modes while routing responses-only GPT specs properly.
        let adapted_gpt = build_copilot_model_spec("gpt-5.4-pro");
        assert_eq!(adapted_gpt.provider.vendor(), "copilot");
        assert_eq!(adapted_gpt.id, "gpt-5.4-pro");
        assert!(adapted_gpt.tools);
        assert!(adapted_gpt.pricing.is_none());
        assert_eq!(adapted_gpt.caching.retention.len(), 0);
        assert_eq!(adapted_gpt.details.modes.len(), 0);
        assert!(!adapted_gpt.compat.prompt_cache_options);
        assert!(adapted_gpt.input.image);

        // `openai/gpt-6-astra` resolves via `resolve_any_catalog_spec` (`ChatTools::Never` on `"openai"`),
        // verifying adapted fallback specs preserve `/responses` routing and sanitize Effort options.
        let adapted_responses = build_copilot_model_spec("openai/gpt-6-astra");
        assert_eq!(adapted_responses.provider.vendor(), "copilot");
        assert!(adapted_responses.pricing.is_none());
        assert_eq!(
            adapted_responses
                .details
                .provider
                .as_ref()
                .and_then(|p| p.shape.as_deref()),
            Some("responses")
        );

        // Date-suffixed Copilot catalog match (`Catalog::get` prefix rule) keeps the exact seat ID
        // and clears per-token reference pricing.
        let dated_builtin = build_copilot_model_spec("gpt-6-astra-2026-09-04");
        assert_eq!(dated_builtin.id, "gpt-6-astra-2026-09-04");
        assert!(dated_builtin.pricing.is_none());

        // Hyphenated Anthropic slug (`claude-sonnet-4-5`, absent from `"copilot"`) must strip
        // Anthropic-only compat flags and route to `/chat/completions` (`details.provider == None`).
        let adapted_claude = build_copilot_model_spec("claude-sonnet-4-5");
        assert_eq!(adapted_claude.provider.vendor(), "copilot");
        assert!(adapted_claude.pricing.is_none());
        assert_eq!(adapted_claude.caching.retention.len(), 0);
        assert!(!adapted_claude.compat.adaptive_thinking);
        assert!(adapted_claude.details.provider.is_none());
        assert!(adapted_claude.input.image);

        // Novel unlisted Copilot slug must enable tools, vision (`input.image`), and unknown reasoning.
        let novel = build_copilot_model_spec("claude-future-copilot-preview");
        assert_eq!(novel.provider.vendor(), "copilot");
        assert_eq!(novel.id, "claude-future-copilot-preview");
        assert!(novel.tools);
        assert!(novel.input.image);
        assert!(novel.reasoning.supported());
    }
}
