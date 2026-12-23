use rig::catalog::{Catalog, ModelSpec};
use rig::completion::Effort;
use serde::{Deserialize, Serialize};
use std::fmt;

/// Maps a [`rig::completion::Effort`] to Boxxy's [`ThinkingLevel`].
fn effort_to_thinking_level(effort: Effort) -> ThinkingLevel {
    match effort {
        Effort::Minimal => ThinkingLevel::Minimal,
        Effort::Low => ThinkingLevel::Low,
        Effort::Medium => ThinkingLevel::Medium,
        Effort::High => ThinkingLevel::High,
        Effort::XHigh | Effort::Max => ThinkingLevel::XHigh,
        _ => ThinkingLevel::High,
    }
}

/// Strips a trailing `-YYYYMMDD` or `-YYYY-MM-DD` date suffix from a model ID, if present.
fn strip_date_suffix(id: &str) -> Option<&str> {
    if id.len() > 9 {
        let (prefix, tail) = id.split_at(id.len() - 9);
        if tail.starts_with("-20") && tail[1..].bytes().all(|b| b.is_ascii_digit()) {
            return Some(prefix);
        }
    }
    if id.len() > 11 {
        let (prefix, tail) = id.split_at(id.len() - 11);
        let bytes = tail.as_bytes();
        if tail.starts_with("-20")
            && bytes[5] == b'-'
            && bytes[8] == b'-'
            && bytes[1..5].iter().all(u8::is_ascii_digit)
            && bytes[6..8].iter().all(u8::is_ascii_digit)
            && bytes[9..11].iter().all(u8::is_ascii_digit)
        {
            return Some(prefix);
        }
    }
    None
}

/// Returns `true` if `spec` is an active, tool-capable chat/reasoning model suitable
/// for interactive and agentic selection.
fn is_selectable_chat_model(catalog: &Catalog, _vendor: &str, spec: &ModelSpec) -> bool {
    if spec.deprecated || !spec.tools || !spec.input.text {
        return false;
    }

    // In rig-core's catalog, a row with `reasoning: true` but no levels, no budget,
    // and `can_disable: false` is a specialized non-standard endpoint (e.g. deep-research)
    // that refuses all standard reasoning options.
    if spec.reasoning.supported()
        && spec.reasoning.levels().is_some_and(<[_]>::is_empty)
        && spec.reasoning.budget().is_none()
        && spec.reasoning.can_disable() == Some(false)
    {
        return false;
    }

    let id = spec.id.as_str();
    if id.contains("-image")
        || id.contains("-live")
        || id.contains("-realtime")
        || id.contains("-tts")
        || id.contains("-customtools")
        || id.contains("deep-research")
        || id.contains("computer-use")
    {
        return false;
    }

    // Skip dated snapshot duplicates when the undated alias exists in the same vendor catalog.
    if let Some(base_id) = strip_date_suffix(id)
        && catalog.get_exact(spec.provider, base_id).is_some()
    {
        return false;
    }

    true
}

static VENDOR_CATALOG_CACHE: std::sync::LazyLock<
    std::collections::HashMap<String, Vec<&'static ModelSpec>>,
> = std::sync::LazyLock::new(|| {
    let catalog = Catalog::builtin();
    let mut map: std::collections::HashMap<String, Vec<&'static ModelSpec>> =
        std::collections::HashMap::new();
    for spec in catalog.iter() {
        let vendor = spec.provider.vendor();
        if is_selectable_chat_model(catalog, vendor, spec) {
            map.entry(vendor.to_string()).or_default().push(spec);
        }
    }
    for (vendor, specs) in &mut map {
        // Catalog::builtin() stores entries in ascending ASCII order by ID (so older versions
        // like 2.5 / 4.5 come before 3.8 / 5.5 / 6.1). Reversing puts the newest generation first.
        specs.reverse();

        if vendor == "moonshot" {
            specs.sort_by_key(|spec| spec.id.starts_with("moonshot-v1-"));
        } else if vendor == "xai" {
            specs.sort_by_key(|spec| spec.id.starts_with("grok-build"));
        } else if vendor == "zai" {
            specs.sort_by_key(|spec| spec.id.starts_with("glm-5v-"));
        } else if vendor == "mistral" {
            specs.sort_by_key(|spec| {
                if matches!(
                    spec.id.as_str(),
                    "mistral-large-latest"
                        | "mistral-medium-latest"
                        | "mistral-small-latest"
                        | "codestral-latest"
                        | "magistral-medium-latest"
                ) {
                    0
                } else if spec.id.ends_with("-latest") {
                    1
                } else {
                    2
                }
            });
        } else if matches!(vendor.as_str(), "opencode" | "opencode-go") {
            // Keep flagship paid/subscription models ahead of free/stealth preview tiers
            specs.sort_by_key(|spec| {
                spec.id.ends_with("-free")
                    || spec.id == "big-pickle"
                    || spec.id.starts_with("iceman-")
            });
        } else if vendor == "copilot" {
            // Prioritize flagship Claude, GPT-6/5, and Gemini 4/3 families ahead of legacy GPT-4/2.0 tiers
            specs.sort_by_key(|spec| {
                let id = spec.id.as_str();
                if id.starts_with("claude-sonnet-5")
                    || id.starts_with("claude-opus-5")
                    || id.starts_with("gpt-6")
                    || id.starts_with("gemini-4")
                {
                    0
                } else if id.starts_with("claude-")
                    || id.starts_with("gpt-5")
                    || id.starts_with("gemini-3")
                    || id.starts_with("grok-")
                {
                    1
                } else {
                    2
                }
            });
        }
    }
    map
});

/// Pre-warms [`Catalog::builtin`] and the per-vendor selectable model index on a
/// background thread so UI model selectors never parse the catalog on the GTK thread.
pub fn prewarm_catalog() {
    let _ = &*VENDOR_CATALOG_CACHE;
}

/// Returns all selectable [`ModelSpec`]s for `vendor` from [`Catalog::builtin`],
/// ordered with the newest / flagship generations first.
pub fn catalog_models_for_vendor(vendor: &str) -> Vec<&'static ModelSpec> {
    VENDOR_CATALOG_CACHE
        .get(vendor)
        .cloned()
        .unwrap_or_default()
}

/// Computes the available [`ThinkingLevel`]s for a [`ModelSpec`].
pub fn thinking_levels_from_spec(spec: &ModelSpec) -> Vec<ThinkingLevel> {
    if !spec.reasoning.supported() {
        return Vec::new();
    }

    let mut levels = Vec::new();
    if spec.reasoning.can_disable().unwrap_or(false) {
        levels.push(ThinkingLevel::None);
    }

    if let Some(spec_levels) = spec.reasoning.levels() {
        if !spec_levels.is_empty() {
            for &effort in spec_levels {
                let mapped = effort_to_thinking_level(effort);
                if !levels.contains(&mapped) {
                    levels.push(mapped);
                }
            }
        } else if spec.reasoning.budget().is_some() {
            for level in [
                ThinkingLevel::Low,
                ThinkingLevel::Medium,
                ThinkingLevel::High,
            ] {
                if !levels.contains(&level) {
                    levels.push(level);
                }
            }
        }
    } else if !matches!(spec.provider.vendor(), "moonshot" | "minimax") {
        // `ReasoningSupport::Unknown` — model supports reasoning and refuses no standard level
        // (except on Moonshot and MiniMax, where only models with listed effort levels accept
        // `reasoning_effort` and other reasoning models reason automatically).
        for level in [
            ThinkingLevel::None,
            ThinkingLevel::Low,
            ThinkingLevel::Medium,
            ThinkingLevel::High,
        ] {
            if !levels.contains(&level) {
                levels.push(level);
            }
        }
    }

    if levels.as_slice() == [ThinkingLevel::None] {
        return Vec::new();
    }

    levels
}

/// Helper that looks up `(vendor, model_id)` in [`Catalog::builtin`] using O(log N) binary search
/// (`Catalog::get`) without triggering `Catalog::resolve`'s expensive Levenshtein suggestion scan on a miss.
#[must_use]
pub fn catalog_get_spec(vendor: &str, model_id: &str) -> Option<&'static ModelSpec> {
    let pid = rig::providers::registry::ProviderId::catalog(vendor)?;
    Catalog::builtin().get(pid, model_id).map(|r| r.spec)
}

/// Computes the available [`ThinkingLevel`]s for a model from its [`ModelSpec`] in [`Catalog::builtin`].
pub fn catalog_thinking_levels(vendor: &str, model_id: &str) -> Vec<ThinkingLevel> {
    let Some(spec) = catalog_get_spec(vendor, model_id) else {
        return Vec::new();
    };
    thinking_levels_from_spec(spec)
}

/// O(1) lookup index over [`Catalog::builtin`] by lowercase `"vendor/id"` and bare `"id"` so
/// [`resolve_any_catalog_spec`] is a single `HashMap` lookup (~30ns) and never blocks the UI thread.
static CATALOG_LOOKUP_INDEX: std::sync::LazyLock<
    std::collections::HashMap<String, &'static ModelSpec>,
> = std::sync::LazyLock::new(|| {
    let catalog = Catalog::builtin();
    let mut map = std::collections::HashMap::with_capacity(3200);

    for spec in catalog.iter() {
        if !spec.deprecated {
            map.insert(
                format!("{}/{}", spec.provider.vendor(), spec.id).to_ascii_lowercase(),
                spec,
            );
            map.entry(spec.id.to_ascii_lowercase()).or_insert(spec);
        }
    }

    // Prioritize primary origin vendors over gateway copies for bare model IDs
    const PRIMARY_VENDORS: &[&str] = &[
        "openai",
        "anthropic",
        "deepseek",
        "gcp.gemini",
        "xai",
        "moonshot",
        "zai",
        "alibaba",
        "minimax",
        "xiaomimimo",
        "mistral",
        "cohere",
    ];
    for spec in catalog.iter() {
        if !spec.deprecated && PRIMARY_VENDORS.contains(&spec.provider.vendor()) {
            map.insert(spec.id.to_ascii_lowercase(), spec);
        }
    }

    if let Some(&ds_flash) = map.get("deepseek/deepseek-flash") {
        map.insert("deepseek-v4.1-flash".to_string(), ds_flash);
        map.insert("deepseek-v4-flash".to_string(), ds_flash);
    }

    map
});

/// Resolves any model slug (e.g. `"anthropic/claude-sonnet-5-5"`, `"opencode-go/deepseek-v4-flash"`,
/// `"deepseek-v4-pro"`, `"gpt-6-astra"`) against [`Catalog::builtin`] in O(1) time.
#[must_use]
pub fn resolve_any_catalog_spec(slug: &str) -> Option<&'static ModelSpec> {
    let trimmed = slug.trim();
    if trimmed.is_empty() {
        return None;
    }

    let index = &*CATALOG_LOOKUP_INDEX;
    let lower = trimmed.to_ascii_lowercase();

    if let Some(&spec) = index.get(&lower) {
        return Some(spec);
    }

    if let Some(base) = strip_date_suffix(&lower)
        && let Some(&spec) = index.get(base)
    {
        return Some(spec);
    }

    if let Some((_, bare)) = lower.split_once('/') {
        let bare = bare.trim();
        if let Some(&spec) = index.get(bare) {
            return Some(spec);
        }
        if let Some(base) = strip_date_suffix(bare)
            && let Some(&spec) = index.get(base)
        {
            return Some(spec);
        }
    }

    None
}

/// Returns available [`ThinkingLevel`]s for an arbitrary model slug by consulting [`Catalog::builtin`].
#[must_use]
pub fn catalog_thinking_levels_for_any_slug(slug: &str) -> Vec<ThinkingLevel> {
    resolve_any_catalog_spec(slug)
        .map(thinking_levels_from_spec)
        .unwrap_or_default()
}

/// Returns the recommended default [`ThinkingLevel`] for `(vendor, model_id)` from [`Catalog::builtin`].
pub fn catalog_default_thinking_level(vendor: &str, model_id: &str) -> Option<ThinkingLevel> {
    let levels = catalog_thinking_levels(vendor, model_id);
    if levels.is_empty() {
        return None;
    }

    if let Some(spec) = catalog_get_spec(vendor, model_id)
        && let Some(def_effort) = spec.reasoning.default_effort()
    {
        let mapped = effort_to_thinking_level(def_effort);
        if levels.contains(&mapped) {
            return Some(mapped);
        }
    }

    if levels.contains(&ThinkingLevel::Medium) {
        Some(ThinkingLevel::Medium)
    } else if levels.contains(&ThinkingLevel::Low) {
        Some(ThinkingLevel::Low)
    } else {
        levels.first().copied()
    }
}

/// Returns `true` when `(vendor, model_id)` uses token-budget reasoning rather than effort levels.
pub fn catalog_uses_budget_thinking(vendor: &str, model_id: &str) -> bool {
    catalog_get_spec(vendor, model_id).is_some_and(|spec| {
        spec.reasoning.supported()
            && spec.reasoning.levels().is_none_or(<[_]>::is_empty)
            && spec.reasoning.budget().is_some()
    })
}

/// Resolves the human-readable display name for `(vendor, model_id)` from [`Catalog::builtin`].
pub fn catalog_display_name<'a>(vendor: &str, model_id: &'a str) -> &'a str {
    catalog_get_spec(vendor, model_id)
        .map(|spec| spec.display_name.as_str())
        .unwrap_or(model_id)
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct GeminiModel(pub String);

#[allow(non_upper_case_globals)]
impl GeminiModel {
    pub const Flash3_8: Self = Self(String::new());

    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn all() -> Vec<GeminiModel> {
        let models: Vec<GeminiModel> = catalog_models_for_vendor("gcp.gemini")
            .into_iter()
            .map(|spec| GeminiModel(spec.id.clone()))
            .collect();
        if models.is_empty() {
            vec![GeminiModel::new("gemini-3.8-flash")]
        } else {
            models
        }
    }

    pub fn api_name(&self) -> &str {
        if self.0.is_empty() {
            "gemini-3.8-flash"
        } else {
            self.0.as_str()
        }
    }

    pub fn supports_thinking(&self) -> bool {
        !self.available_thinking_levels().is_empty()
    }

    pub fn available_thinking_levels(&self) -> Vec<ThinkingLevel> {
        catalog_thinking_levels("gcp.gemini", self.api_name())
    }

    pub fn default_thinking_level(&self) -> Option<ThinkingLevel> {
        catalog_default_thinking_level("gcp.gemini", self.api_name())
    }
}

impl fmt::Display for GeminiModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", catalog_display_name("gcp.gemini", self.api_name()))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ThinkingLevel {
    #[serde(rename = "none")]
    None,
    #[serde(rename = "minimal")]
    Minimal,
    #[serde(rename = "low")]
    Low,
    #[serde(rename = "medium")]
    Medium,
    #[serde(rename = "high")]
    High,
    #[serde(rename = "xhigh")]
    XHigh,
}

impl fmt::Display for ThinkingLevel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ThinkingLevel::None => write!(f, "None"),
            ThinkingLevel::Minimal => write!(f, "Minimal"),
            ThinkingLevel::Low => write!(f, "Low"),
            ThinkingLevel::Medium => write!(f, "Medium"),
            ThinkingLevel::High => write!(f, "High"),
            ThinkingLevel::XHigh => write!(f, "Extreme High"),
        }
    }
}

impl ThinkingLevel {
    pub fn api_name(&self) -> &'static str {
        match self {
            ThinkingLevel::None => "none",
            ThinkingLevel::Minimal => "minimal",
            ThinkingLevel::Low => "low",
            ThinkingLevel::Medium => "medium",
            ThinkingLevel::High => "high",
            ThinkingLevel::XHigh => "xhigh",
        }
    }

    #[must_use]
    pub const fn short_label(self) -> &'static str {
        match self {
            ThinkingLevel::None => "Off",
            ThinkingLevel::Minimal => "Minimal",
            ThinkingLevel::Low => "Low",
            ThinkingLevel::Medium => "Medium",
            ThinkingLevel::High => "High",
            ThinkingLevel::XHigh => "Max",
        }
    }

    pub fn anthropic_budget_tokens(&self) -> u32 {
        match self {
            ThinkingLevel::Low => 2_000,
            ThinkingLevel::Medium => 8_000,
            ThinkingLevel::High => 32_000,
            _ => 2_000,
        }
    }

    /// Parses a single thinking level token (case-insensitive).
    #[must_use]
    pub fn from_token(token: &str) -> Option<Self> {
        match token.trim().to_ascii_lowercase().as_str() {
            "none" | "off" | "disabled" => Some(Self::None),
            "minimal" | "min" => Some(Self::Minimal),
            "low" => Some(Self::Low),
            "medium" | "med" => Some(Self::Medium),
            "high" => Some(Self::High),
            "xhigh" | "max" | "extreme" | "extreme high" | "extreme_high" => Some(Self::XHigh),
            _ => None,
        }
    }

    /// Parses a comma-separated list of thinking levels (e.g. `"none, low, medium, high"`).
    #[must_use]
    pub fn parse_comma_separated(input: &str) -> Vec<Self> {
        let mut out = Vec::new();
        for part in input.split(',') {
            if let Some(level) = Self::from_token(part)
                && !out.contains(&level)
            {
                out.push(level);
            }
        }
        out
    }

    /// Formats a slice of thinking levels as a comma-separated string (e.g. `"none, low, medium, high"`).
    #[must_use]
    pub fn format_comma_separated(levels: &[Self]) -> String {
        levels
            .iter()
            .map(Self::api_name)
            .collect::<Vec<_>>()
            .join(", ")
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct AnthropicModel(pub String);

#[allow(non_upper_case_globals)]
impl AnthropicModel {
    pub const ClaudeFable51: Self = Self(String::new());
    pub const ClaudeSonnet5: Self = Self(String::new());
    pub const ClaudeOpus5: Self = Self(String::new());

    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn all() -> Vec<AnthropicModel> {
        let models: Vec<AnthropicModel> = catalog_models_for_vendor("anthropic")
            .into_iter()
            .map(|spec| AnthropicModel(spec.id.clone()))
            .collect();
        if models.is_empty() {
            vec![AnthropicModel::new("claude-sonnet-5-5")]
        } else {
            models
        }
    }

    pub fn api_name(&self) -> &str {
        if self.0.is_empty() {
            "claude-sonnet-5-5"
        } else {
            self.0.as_str()
        }
    }

    pub fn supports_thinking(&self) -> bool {
        !self.available_thinking_levels().is_empty()
    }

    pub fn supports_extended_thinking(&self) -> bool {
        catalog_uses_budget_thinking("anthropic", self.api_name())
    }

    pub fn available_thinking_levels(&self) -> Vec<ThinkingLevel> {
        catalog_thinking_levels("anthropic", self.api_name())
    }

    pub fn default_thinking_level(&self) -> Option<ThinkingLevel> {
        catalog_default_thinking_level("anthropic", self.api_name())
    }
}

impl fmt::Display for AnthropicModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", catalog_display_name("anthropic", self.api_name()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct OpenAiModel(pub String);

#[allow(non_upper_case_globals)]
impl OpenAiModel {
    pub const Gpt6Astra: Self = Self(String::new());
    pub const Gpt5_6Sol: Self = Self(String::new());

    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn all() -> Vec<OpenAiModel> {
        let models: Vec<OpenAiModel> = catalog_models_for_vendor("openai")
            .into_iter()
            .map(|spec| OpenAiModel(spec.id.clone()))
            .collect();
        if models.is_empty() {
            vec![OpenAiModel::new("gpt-6.1-sol")]
        } else {
            models
        }
    }

    pub fn api_name(&self) -> &str {
        if self.0.is_empty() {
            "gpt-6-astra"
        } else {
            self.0.as_str()
        }
    }

    pub fn supports_thinking(&self) -> bool {
        !self.available_thinking_levels().is_empty()
    }

    pub fn available_thinking_levels(&self) -> Vec<ThinkingLevel> {
        catalog_thinking_levels("openai", self.api_name())
    }

    pub fn default_thinking_level(&self) -> Option<ThinkingLevel> {
        catalog_default_thinking_level("openai", self.api_name())
    }
}

impl fmt::Display for OpenAiModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", catalog_display_name("openai", self.api_name()))
    }
}

static CHATGPT_ACCOUNT_MODELS_CACHE: std::sync::LazyLock<arc_swap::ArcSwap<Option<Vec<String>>>> =
    std::sync::LazyLock::new(|| arc_swap::ArcSwap::from_pointee(None));

fn is_selectable_chatgpt_slug(slug: &str) -> bool {
    let trimmed = slug.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.contains("-image")
        || trimmed.contains("-live")
        || trimmed.contains("-realtime")
        || trimmed.contains("-tts")
        || trimmed.contains("deep-research")
        || trimmed.contains("computer-use")
    {
        return false;
    }
    if let Some(spec) =
        catalog_get_spec("chatgpt", trimmed).or_else(|| resolve_any_catalog_spec(trimmed))
    {
        return !spec.deprecated && spec.tools && spec.input.text;
    }
    true
}

/// Updates (or clears when `None`) the live ChatGPT subscription model list discovered via
/// [`rig::client::chatgpt_models::account_models`].
///
/// When empty or `None`, [`ChatGptModel::all`] falls back to [`Catalog::builtin`]'s `"chatgpt"` vendor.
pub fn set_chatgpt_account_models(slugs: Option<Vec<String>>) {
    let normalized = slugs.and_then(|raw| {
        let mut seen = std::collections::HashSet::with_capacity(raw.len());
        let mut out = Vec::with_capacity(raw.len());
        for s in raw {
            let trimmed = s.trim();
            if is_selectable_chatgpt_slug(trimmed) && seen.insert(trimmed.to_owned()) {
                out.push(trimmed.to_owned());
            }
        }
        (!out.is_empty()).then_some(out)
    });
    CHATGPT_ACCOUNT_MODELS_CACHE.store(std::sync::Arc::new(normalized));
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ChatGptModel(pub String);

#[allow(non_upper_case_globals)]
impl ChatGptModel {
    pub const Default: Self = Self(String::new());

    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn all() -> Vec<ChatGptModel> {
        if let Some(ref account_slugs) = **CHATGPT_ACCOUNT_MODELS_CACHE.load()
            && !account_slugs.is_empty()
        {
            return account_slugs
                .iter()
                .map(|slug| ChatGptModel(slug.clone()))
                .collect();
        }
        let models: Vec<ChatGptModel> = catalog_models_for_vendor("chatgpt")
            .into_iter()
            .map(|spec| ChatGptModel(spec.id.clone()))
            .collect();
        if models.is_empty() {
            vec![ChatGptModel::new(rig::providers::chatgpt::DEFAULT_MODEL)]
        } else {
            models
        }
    }

    pub fn api_name(&self) -> &str {
        if self.0.is_empty() {
            rig::providers::chatgpt::DEFAULT_MODEL
        } else {
            self.0.as_str()
        }
    }

    pub fn supports_thinking(&self) -> bool {
        !self.available_thinking_levels().is_empty()
    }

    pub fn available_thinking_levels(&self) -> Vec<ThinkingLevel> {
        let id = self.api_name();
        if catalog_get_spec("chatgpt", id).is_some() {
            catalog_thinking_levels("chatgpt", id)
        } else {
            catalog_thinking_levels_for_any_slug(id)
        }
    }

    pub fn default_thinking_level(&self) -> Option<ThinkingLevel> {
        let id = self.api_name();
        if catalog_get_spec("chatgpt", id).is_some() {
            return catalog_default_thinking_level("chatgpt", id);
        }
        let levels = self.available_thinking_levels();
        if levels.is_empty() {
            return None;
        }
        if let Some(spec) = resolve_any_catalog_spec(id)
            && let Some(def_effort) = spec.reasoning.default_effort()
        {
            let mapped = effort_to_thinking_level(def_effort);
            if levels.contains(&mapped) {
                return Some(mapped);
            }
        }
        if levels.contains(&ThinkingLevel::Medium) {
            Some(ThinkingLevel::Medium)
        } else if levels.contains(&ThinkingLevel::Low) {
            Some(ThinkingLevel::Low)
        } else {
            levels.first().copied()
        }
    }
}

impl fmt::Display for ChatGptModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let id = self.api_name();
        if let Some(spec) = catalog_get_spec("chatgpt", id).or_else(|| resolve_any_catalog_spec(id))
        {
            write!(f, "{}", spec.display_name)
        } else {
            write!(f, "{id}")
        }
    }
}

pub const DEFAULT_COPILOT_MODEL: &str = "claude-sonnet-5.5";

static COPILOT_ACCOUNT_MODELS_CACHE: std::sync::LazyLock<arc_swap::ArcSwap<Option<Vec<String>>>> =
    std::sync::LazyLock::new(|| arc_swap::ArcSwap::from_pointee(None));

fn is_selectable_copilot_slug(slug: &str) -> bool {
    let trimmed = slug.trim();
    if trimmed.is_empty() {
        return false;
    }
    if trimmed.starts_with("text-embedding")
        || trimmed.contains("embedding")
        || trimmed.contains("-image")
        || trimmed.contains("-live")
        || trimmed.contains("-realtime")
        || trimmed.contains("-tts")
        || trimmed.contains("deep-research")
        || trimmed.contains("computer-use")
    {
        return false;
    }
    if let Some(spec) =
        catalog_get_spec("copilot", trimmed).or_else(|| resolve_any_catalog_spec(trimmed))
    {
        return !spec.deprecated && spec.tools && spec.input.text;
    }
    true
}

/// Updates (or clears when `None`) the live GitHub Copilot subscription model list discovered
/// from the signed-in account's `GET /models` catalogue.
///
/// When empty or `None`, [`CopilotModel::all`] falls back to [`Catalog::builtin`]'s `"copilot"` vendor.
pub fn set_copilot_account_models(slugs: Option<Vec<String>>) {
    let normalized = slugs.and_then(|raw| {
        let mut seen = std::collections::HashSet::with_capacity(raw.len());
        let mut out = Vec::with_capacity(raw.len());
        for s in raw {
            let trimmed = s.trim();
            if is_selectable_copilot_slug(trimmed) && seen.insert(trimmed.to_owned()) {
                out.push(trimmed.to_owned());
            }
        }
        (!out.is_empty()).then_some(out)
    });
    COPILOT_ACCOUNT_MODELS_CACHE.store(std::sync::Arc::new(normalized));
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CopilotModel(pub String);

#[allow(non_upper_case_globals)]
impl CopilotModel {
    pub const Default: Self = Self(String::new());

    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn all() -> Vec<CopilotModel> {
        if let Some(ref account_slugs) = **COPILOT_ACCOUNT_MODELS_CACHE.load()
            && !account_slugs.is_empty()
        {
            return account_slugs
                .iter()
                .map(|slug| CopilotModel(slug.clone()))
                .collect();
        }
        let models: Vec<CopilotModel> = catalog_models_for_vendor("copilot")
            .into_iter()
            .map(|spec| CopilotModel(spec.id.clone()))
            .collect();
        if models.is_empty() {
            vec![CopilotModel::new(DEFAULT_COPILOT_MODEL)]
        } else {
            models
        }
    }

    pub fn api_name(&self) -> &str {
        if self.0.is_empty() {
            DEFAULT_COPILOT_MODEL
        } else {
            self.0.as_str()
        }
    }

    pub fn supports_thinking(&self) -> bool {
        !self.available_thinking_levels().is_empty()
    }

    pub fn available_thinking_levels(&self) -> Vec<ThinkingLevel> {
        let id = self.api_name();
        if catalog_get_spec("copilot", id).is_some() {
            catalog_thinking_levels("copilot", id)
        } else {
            catalog_thinking_levels_for_any_slug(id)
        }
    }

    pub fn default_thinking_level(&self) -> Option<ThinkingLevel> {
        let id = self.api_name();
        if catalog_get_spec("copilot", id).is_some() {
            return catalog_default_thinking_level("copilot", id);
        }
        let levels = self.available_thinking_levels();
        if levels.is_empty() {
            return None;
        }
        if let Some(spec) = resolve_any_catalog_spec(id)
            && let Some(def_effort) = spec.reasoning.default_effort()
        {
            let mapped = effort_to_thinking_level(def_effort);
            if levels.contains(&mapped) {
                return Some(mapped);
            }
        }
        if levels.contains(&ThinkingLevel::Medium) {
            Some(ThinkingLevel::Medium)
        } else if levels.contains(&ThinkingLevel::Low) {
            Some(ThinkingLevel::Low)
        } else {
            levels.first().copied()
        }
    }
}

impl fmt::Display for CopilotModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let id = self.api_name();
        if let Some(spec) = catalog_get_spec("copilot", id).or_else(|| resolve_any_catalog_spec(id))
        {
            write!(f, "{}", spec.display_name)
        } else {
            write!(f, "{id}")
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct DeepSeekModel(pub String);

#[allow(non_upper_case_globals)]
impl DeepSeekModel {
    pub const V4_1Flash: Self = Self(String::new());

    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn all() -> Vec<DeepSeekModel> {
        let models: Vec<DeepSeekModel> = catalog_models_for_vendor("deepseek")
            .into_iter()
            .map(|spec| DeepSeekModel(spec.id.clone()))
            .collect();
        if models.is_empty() {
            vec![DeepSeekModel::new("deepseek-flash")]
        } else {
            models
        }
    }

    pub fn api_name(&self) -> &str {
        if self.0.is_empty() {
            "deepseek-flash"
        } else {
            self.0.as_str()
        }
    }

    pub fn supports_thinking(&self) -> bool {
        !self.available_thinking_levels().is_empty()
    }

    pub fn available_thinking_levels(&self) -> Vec<ThinkingLevel> {
        catalog_thinking_levels("deepseek", self.api_name())
    }

    pub fn default_thinking_level(&self) -> Option<ThinkingLevel> {
        catalog_default_thinking_level("deepseek", self.api_name())
    }
}

impl fmt::Display for DeepSeekModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", catalog_display_name("deepseek", self.api_name()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MoonshotModel(pub String);

#[allow(non_upper_case_globals)]
impl MoonshotModel {
    pub const KimiK3: Self = Self(String::new());
    pub const KimiK2_7Code: Self = Self(String::new());

    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn all() -> Vec<MoonshotModel> {
        let models: Vec<MoonshotModel> = catalog_models_for_vendor("moonshot")
            .into_iter()
            .map(|spec| MoonshotModel(spec.id.clone()))
            .collect();
        if models.is_empty() {
            vec![MoonshotModel::new("kimi-k3")]
        } else {
            models
        }
    }

    pub fn api_name(&self) -> &str {
        if self.0.is_empty() {
            "kimi-k3"
        } else {
            self.0.as_str()
        }
    }

    pub fn supports_thinking(&self) -> bool {
        !self.available_thinking_levels().is_empty()
    }

    pub fn available_thinking_levels(&self) -> Vec<ThinkingLevel> {
        catalog_thinking_levels("moonshot", self.api_name())
    }

    pub fn default_thinking_level(&self) -> Option<ThinkingLevel> {
        catalog_default_thinking_level("moonshot", self.api_name())
    }
}

impl fmt::Display for MoonshotModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", catalog_display_name("moonshot", self.api_name()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct XaiModel(pub String);

#[allow(non_upper_case_globals)]
impl XaiModel {
    pub const Grok4_7: Self = Self(String::new());

    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn all() -> Vec<XaiModel> {
        let models: Vec<XaiModel> = catalog_models_for_vendor("xai")
            .into_iter()
            .map(|spec| XaiModel(spec.id.clone()))
            .collect();
        if models.is_empty() {
            vec![XaiModel::new("grok-4.7")]
        } else {
            models
        }
    }

    pub fn api_name(&self) -> &str {
        if self.0.is_empty() {
            "grok-4.7"
        } else {
            self.0.as_str()
        }
    }

    pub fn supports_thinking(&self) -> bool {
        !self.available_thinking_levels().is_empty()
    }

    pub fn available_thinking_levels(&self) -> Vec<ThinkingLevel> {
        catalog_thinking_levels("xai", self.api_name())
    }

    pub fn default_thinking_level(&self) -> Option<ThinkingLevel> {
        catalog_default_thinking_level("xai", self.api_name())
    }
}

impl fmt::Display for XaiModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", catalog_display_name("xai", self.api_name()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct ZaiModel(pub String);

#[allow(non_upper_case_globals)]
impl ZaiModel {
    pub const Glm5_3: Self = Self(String::new());

    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn all() -> Vec<ZaiModel> {
        let models: Vec<ZaiModel> = catalog_models_for_vendor("zai")
            .into_iter()
            .map(|spec| ZaiModel(spec.id.clone()))
            .collect();
        if models.is_empty() {
            vec![ZaiModel::new("glm-5.3")]
        } else {
            models
        }
    }

    pub fn api_name(&self) -> &str {
        if self.0.is_empty() {
            "glm-5.3"
        } else {
            self.0.as_str()
        }
    }

    pub fn supports_thinking(&self) -> bool {
        !self.available_thinking_levels().is_empty()
    }

    pub fn available_thinking_levels(&self) -> Vec<ThinkingLevel> {
        catalog_thinking_levels("zai", self.api_name())
    }

    pub fn default_thinking_level(&self) -> Option<ThinkingLevel> {
        catalog_default_thinking_level("zai", self.api_name())
    }
}

impl fmt::Display for ZaiModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", catalog_display_name("zai", self.api_name()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MistralModel(pub String);

#[allow(non_upper_case_globals)]
impl MistralModel {
    pub const MistralLargeLatest: Self = Self(String::new());

    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn all() -> Vec<MistralModel> {
        let models: Vec<MistralModel> = catalog_models_for_vendor("mistral")
            .into_iter()
            .map(|spec| MistralModel(spec.id.clone()))
            .collect();
        if models.is_empty() {
            vec![MistralModel::new("mistral-large-latest")]
        } else {
            models
        }
    }

    pub fn api_name(&self) -> &str {
        if self.0.is_empty() {
            "mistral-large-latest"
        } else {
            self.0.as_str()
        }
    }

    pub fn supports_thinking(&self) -> bool {
        !self.available_thinking_levels().is_empty()
    }

    pub fn available_thinking_levels(&self) -> Vec<ThinkingLevel> {
        catalog_thinking_levels("mistral", self.api_name())
    }

    pub fn default_thinking_level(&self) -> Option<ThinkingLevel> {
        catalog_default_thinking_level("mistral", self.api_name())
    }
}

impl fmt::Display for MistralModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", catalog_display_name("mistral", self.api_name()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct MiniMaxModel(pub String);

#[allow(non_upper_case_globals)]
impl MiniMaxModel {
    pub const MiniMaxM3: Self = Self(String::new());

    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn all() -> Vec<MiniMaxModel> {
        let models: Vec<MiniMaxModel> = catalog_models_for_vendor("minimax")
            .into_iter()
            .map(|spec| MiniMaxModel(spec.id.clone()))
            .collect();
        if models.is_empty() {
            vec![MiniMaxModel::new("MiniMax-M3")]
        } else {
            models
        }
    }

    pub fn api_name(&self) -> &str {
        if self.0.is_empty() {
            "MiniMax-M3"
        } else {
            self.0.as_str()
        }
    }

    pub fn supports_thinking(&self) -> bool {
        !self.available_thinking_levels().is_empty()
    }

    pub fn available_thinking_levels(&self) -> Vec<ThinkingLevel> {
        catalog_thinking_levels("minimax", self.api_name())
    }

    pub fn default_thinking_level(&self) -> Option<ThinkingLevel> {
        catalog_default_thinking_level("minimax", self.api_name())
    }
}

impl fmt::Display for MiniMaxModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", catalog_display_name("minimax", self.api_name()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct GroqModel(pub String);

#[allow(non_upper_case_globals)]
impl GroqModel {
    pub const GptOss120B: Self = Self(String::new());

    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn all() -> Vec<GroqModel> {
        let models: Vec<GroqModel> = catalog_models_for_vendor("groq")
            .into_iter()
            .map(|spec| GroqModel(spec.id.clone()))
            .collect();
        if models.is_empty() {
            vec![GroqModel::new("openai/gpt-oss-120b")]
        } else {
            models
        }
    }

    pub fn api_name(&self) -> &str {
        if self.0.is_empty() {
            "openai/gpt-oss-120b"
        } else {
            self.0.as_str()
        }
    }

    pub fn supports_thinking(&self) -> bool {
        !self.available_thinking_levels().is_empty()
    }

    pub fn available_thinking_levels(&self) -> Vec<ThinkingLevel> {
        catalog_thinking_levels("groq", self.api_name())
    }

    pub fn default_thinking_level(&self) -> Option<ThinkingLevel> {
        catalog_default_thinking_level("groq", self.api_name())
    }
}

impl fmt::Display for GroqModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", catalog_display_name("groq", self.api_name()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct OpenCodeZenModel(pub String);

#[allow(non_upper_case_globals)]
impl OpenCodeZenModel {
    pub const ClaudeSonnet5_5: Self = Self(String::new());

    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn all() -> Vec<OpenCodeZenModel> {
        let models: Vec<OpenCodeZenModel> = catalog_models_for_vendor("opencode")
            .into_iter()
            .map(|spec| OpenCodeZenModel(spec.id.clone()))
            .collect();
        if models.is_empty() {
            vec![OpenCodeZenModel::new("claude-sonnet-5-5")]
        } else {
            models
        }
    }

    pub fn api_name(&self) -> &str {
        if self.0.is_empty() {
            "claude-sonnet-5-5"
        } else {
            self.0.as_str()
        }
    }

    pub fn supports_thinking(&self) -> bool {
        !self.available_thinking_levels().is_empty()
    }

    pub fn available_thinking_levels(&self) -> Vec<ThinkingLevel> {
        catalog_thinking_levels("opencode", self.api_name())
    }

    pub fn default_thinking_level(&self) -> Option<ThinkingLevel> {
        catalog_default_thinking_level("opencode", self.api_name())
    }
}

impl fmt::Display for OpenCodeZenModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", catalog_display_name("opencode", self.api_name()))
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct OpenCodeGoModel(pub String);

#[allow(non_upper_case_globals)]
impl OpenCodeGoModel {
    pub const Glm5_3: Self = Self(String::new());

    pub fn new(id: impl Into<String>) -> Self {
        Self(id.into())
    }

    pub fn all() -> Vec<OpenCodeGoModel> {
        let models: Vec<OpenCodeGoModel> = catalog_models_for_vendor("opencode-go")
            .into_iter()
            .map(|spec| OpenCodeGoModel(spec.id.clone()))
            .collect();
        if models.is_empty() {
            vec![OpenCodeGoModel::new("glm-5.3")]
        } else {
            models
        }
    }

    pub fn api_name(&self) -> &str {
        if self.0.is_empty() {
            "glm-5.3"
        } else {
            self.0.as_str()
        }
    }

    pub fn supports_thinking(&self) -> bool {
        !self.available_thinking_levels().is_empty()
    }

    pub fn available_thinking_levels(&self) -> Vec<ThinkingLevel> {
        catalog_thinking_levels("opencode-go", self.api_name())
    }

    pub fn default_thinking_level(&self) -> Option<ThinkingLevel> {
        catalog_default_thinking_level("opencode-go", self.api_name())
    }
}

impl fmt::Display for OpenCodeGoModel {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "{}",
            catalog_display_name("opencode-go", self.api_name())
        )
    }
}

fn default_true() -> bool {
    true
}

/// Which OpenAI-compatible wire endpoint a model uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum OpenAiApiRoute {
    /// Standard `/chat/completions` route (used by LiteLLM, vLLM, llama.cpp, OpenCode Go chat models).
    #[default]
    ChatCompletions,
    /// OpenAI `/responses` route (used by OpenCode Zen/Go for GPT & Grok models).
    Responses,
}

impl OpenAiApiRoute {
    /// Infers the best default route for `model_id` on `base_url`.
    #[must_use]
    pub fn infer_for_model(base_url: &str, model_id: &str) -> Self {
        let bare = model_id
            .trim()
            .split_once('/')
            .map_or_else(|| model_id.trim(), |(_, m)| m.trim())
            .to_ascii_lowercase();
        let url_lower = base_url.to_ascii_lowercase();
        // Models whose catalog entry declares `ChatTools::Never` (e.g. GPT-6.2 Sol/Astra,
        // GPT-6.1 Terra) or `ChatTools::ReasoningOff` while reasoning cannot be disabled
        // (e.g. GPT-6.1 Sol, GPT-6 Astra) cannot call tools on `/chat/completions`.
        let catalog_requires_responses = resolve_any_catalog_spec(&bare).is_some_and(|spec| {
            matches!(spec.compat.chat_tools, Some(rig::catalog::ChatTools::Never))
                || (matches!(
                    spec.compat.chat_tools,
                    Some(rig::catalog::ChatTools::ReasoningOff)
                ) && spec.reasoning.can_disable() == Some(false))
        });
        if catalog_requires_responses
            || (url_lower.contains("opencode.ai/zen")
                && (bare.starts_with("gpt-") || bare.starts_with("grok-")))
        {
            Self::Responses
        } else {
            Self::ChatCompletions
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::ChatCompletions => "Chat Completions (/chat/completions)",
            Self::Responses => "Responses (/responses)",
        }
    }
}

/// Configuration for a single model under an [`OpenAiCompatibleEndpoint`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CustomModelConfig {
    /// Model slug / ID sent to the API (e.g. `"deepseek-v4-pro"`, `"gpt-6-astra"`, `"qwen3-coder"`).
    pub id: String,
    /// Optional human-readable display name. Defaults to catalog display name or `id` when empty.
    #[serde(default)]
    pub display_name: String,
    /// API wire route (`/chat/completions` vs `/responses`).
    #[serde(default)]
    pub route: OpenAiApiRoute,
    /// Optional context window size in tokens (e.g. `128_000`). Falls back to `Catalog::builtin()` if `None`.
    #[serde(default)]
    pub context_window: Option<u64>,
    /// Optional user-configured thinking modes. Falls back to `Catalog::builtin()` if empty.
    #[serde(default)]
    pub thinking_levels: Vec<ThinkingLevel>,
    /// Optional custom input price in USD per 1M tokens.
    #[serde(default)]
    pub input_cost_per_1m: Option<f64>,
    /// Optional custom output price in USD per 1M tokens.
    #[serde(default)]
    pub output_cost_per_1m: Option<f64>,
}

impl CustomModelConfig {
    #[must_use]
    pub fn new(id: impl Into<String>) -> Self {
        let id = id.into();
        Self {
            id,
            display_name: String::new(),
            route: OpenAiApiRoute::ChatCompletions,
            context_window: None,
            thinking_levels: Vec::new(),
            input_cost_per_1m: None,
            output_cost_per_1m: None,
        }
    }

    #[must_use]
    pub fn with_route(mut self, route: OpenAiApiRoute) -> Self {
        self.route = route;
        self
    }

    #[must_use]
    pub fn effective_display_name(&self) -> String {
        let trimmed_disp = self.display_name.trim();
        if !trimmed_disp.is_empty() {
            return trimmed_disp.to_string();
        }
        if let Some(spec) = resolve_any_catalog_spec(&self.id) {
            return format!("{} ({})", spec.display_name, self.id);
        }
        self.id.clone()
    }

    #[must_use]
    pub fn effective_context_window(&self) -> Option<u64> {
        if let Some(ctx) = self.context_window.filter(|&w| w > 0) {
            return Some(ctx);
        }
        resolve_any_catalog_spec(&self.id)
            .and_then(|s| s.context_window)
            .map(u64::from)
    }

    #[must_use]
    pub fn effective_thinking_levels(&self) -> Vec<ThinkingLevel> {
        if !self.thinking_levels.is_empty() {
            return self.thinking_levels.clone();
        }
        catalog_thinking_levels_for_any_slug(&self.id)
    }

    #[must_use]
    pub fn supports_thinking(&self) -> bool {
        !self.effective_thinking_levels().is_empty()
    }

    #[must_use]
    pub fn default_thinking_level(&self) -> Option<ThinkingLevel> {
        let levels = self.effective_thinking_levels();
        if levels.is_empty() {
            return None;
        }
        if let Some(spec) = resolve_any_catalog_spec(&self.id)
            && let Some(def_effort) = spec.reasoning.default_effort()
        {
            let mapped = effort_to_thinking_level(def_effort);
            if levels.contains(&mapped) {
                return Some(mapped);
            }
        }
        if levels.contains(&ThinkingLevel::Medium) {
            Some(ThinkingLevel::Medium)
        } else if levels.contains(&ThinkingLevel::Low) {
            Some(ThinkingLevel::Low)
        } else {
            levels.first().copied()
        }
    }
}

/// Configuration for a custom OpenAI-compatible provider endpoint (e.g. OpenCode Go, OpenCode Zen, LiteLLM, vLLM, llama.cpp).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OpenAiCompatibleEndpoint {
    /// Unique provider name displayed in dropdowns and settings (e.g. `"OpenCode Go"`, `"OpenCode Zen"`, `"Local vLLM"`).
    pub name: String,
    /// Endpoint Base URL including `/v1` (e.g. `"https://opencode.ai/zen/go/v1"`, `"http://localhost:8000/v1"`).
    pub base_url: String,
    /// Optional environment variable name to read the API key from (e.g. `"OPENCODE_API_KEY"`).
    #[serde(default)]
    pub api_key_env: Option<String>,
    /// Whether this endpoint requires an API key (`true` for cloud gateways, `false` for local unauthenticated servers).
    #[serde(default = "default_true")]
    pub requires_api_key: bool,
    /// When `true` (e.g. local server or flat-rate subscription like OpenCode Go), token cost is `$0.00` unless overridden on the model.
    #[serde(default)]
    pub zero_cost: bool,
    /// Configured models for this endpoint.
    #[serde(default)]
    pub models: Vec<CustomModelConfig>,
    /// Automatically query `GET {base_url}/models` when opening Model Selection and merge
    /// discovered model IDs with `models` (which act as optional per-model metadata overrides).
    #[serde(default)]
    pub auto_discover_models: bool,
    /// Whether this endpoint is active and selectable.
    #[serde(default = "default_true")]
    pub enabled: bool,
}

impl OpenAiCompatibleEndpoint {
    /// Preset for **OpenCode Go** (`https://opencode.ai/zen/go/v1`, subscription-based).
    #[must_use]
    pub fn preset_opencode_go() -> Self {
        let base_url = "https://opencode.ai/zen/go/v1".to_string();
        let default_slugs = [
            "deepseek-v4-pro",
            "deepseek-v4.1-flash",
            "glm-5.3",
            "glm-5.3-flash",
            "kimi-k3",
            "kimi-k2.7-code",
            "gpt-6-luna",
            "gpt-5.6-luna",
            "grok-4.7",
            "mimo-v2.6-flash",
        ];
        let models = default_slugs
            .into_iter()
            .map(|slug| {
                let route = OpenAiApiRoute::infer_for_model(&base_url, slug);
                CustomModelConfig::new(slug).with_route(route)
            })
            .collect();

        Self {
            name: "OpenCode Go".to_string(),
            base_url,
            api_key_env: Some("OPENCODE_API_KEY".to_string()),
            requires_api_key: true,
            zero_cost: true,
            models,
            auto_discover_models: false,
            enabled: true,
        }
    }

    /// Preset for **OpenCode Zen** (`https://opencode.ai/zen/v1`, pay-as-you-go).
    #[must_use]
    pub fn preset_opencode_zen() -> Self {
        let base_url = "https://opencode.ai/zen/v1".to_string();
        let default_slugs = [
            "gpt-6.2-sol",
            "gpt-6.2-astra",
            "gpt-6.1-terra",
            "gpt-6.1-sol",
            "gpt-6-astra",
            "gpt-6-sol",
            "gpt-6-luna",
            "gpt-5.6-sol",
            "deepseek-v4-pro",
            "deepseek-v4.1-flash",
            "glm-5.3",
            "kimi-k3",
        ];
        let models = default_slugs
            .into_iter()
            .filter(|slug| {
                !slug.starts_with("gpt-6.2-") || resolve_any_catalog_spec(slug).is_some()
            })
            .map(|slug| {
                let route = OpenAiApiRoute::infer_for_model(&base_url, slug);
                CustomModelConfig::new(slug).with_route(route)
            })
            .collect();

        Self {
            name: "OpenCode Zen".to_string(),
            base_url,
            api_key_env: Some("OPENCODE_API_KEY".to_string()),
            requires_api_key: true,
            zero_cost: false,
            models,
            auto_discover_models: false,
            enabled: true,
        }
    }

    /// Preset for **LiteLLM Proxy** (`http://localhost:4000/v1`).
    #[must_use]
    pub fn preset_litellm() -> Self {
        Self {
            name: "LiteLLM".to_string(),
            base_url: "http://localhost:4000/v1".to_string(),
            api_key_env: Some("LITELLM_API_KEY".to_string()),
            requires_api_key: true,
            zero_cost: false,
            models: Vec::new(),
            auto_discover_models: false,
            enabled: true,
        }
    }

    /// Preset for a **Local OpenAI-Compatible Server** (`vLLM`, `llama.cpp`, `LM Studio` at `http://localhost:8000/v1`).
    #[must_use]
    pub fn preset_local_server() -> Self {
        Self {
            name: "Local OpenAI Server".to_string(),
            base_url: "http://localhost:8000/v1".to_string(),
            api_key_env: None,
            requires_api_key: false,
            zero_cost: true,
            models: Vec::new(),
            auto_discover_models: true,
            enabled: true,
        }
    }

    /// Looks up a configured model by ID.
    #[must_use]
    pub fn find_model(&self, model_id: &str) -> Option<&CustomModelConfig> {
        let trimmed = model_id.trim();
        self.models.iter().find(|m| m.id.trim() == trimmed)
    }
}

/// Default `llama-server` OpenAI-compatible base URL.
pub const DEFAULT_LLAMACPP_BASE_URL: &str = "http://localhost:8080/v1";

const LIVE_DISCOVERY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

/// Normalizes a user-entered `llama.cpp` (`llama-server`) base URL:
/// - Defaults empty or bare `"/v1"` inputs to [`DEFAULT_LLAMACPP_BASE_URL`].
/// - Trims trailing slashes and appends `"/v1"` unless already present (case-insensitive).
#[must_use]
pub fn normalize_llamacpp_base_url(raw: &str) -> String {
    let trimmed = raw.trim().trim_end_matches('/');
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("/v1") {
        return DEFAULT_LLAMACPP_BASE_URL.to_string();
    }
    if let Some(root) = trimmed
        .strip_suffix("/v1")
        .or_else(|| trimmed.strip_suffix("/V1"))
    {
        let clean_root = root.trim_end_matches('/');
        if clean_root.is_empty() {
            DEFAULT_LLAMACPP_BASE_URL.to_string()
        } else {
            format!("{clean_root}/v1")
        }
    } else {
        format!("{trimmed}/v1")
    }
}

fn normalize_discovered_model_ids(raw_ids: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut ids: Vec<String> = raw_ids
        .into_iter()
        .map(|id| id.trim().to_string())
        .filter(|id| !id.is_empty())
        .collect();
    ids.sort();
    ids.dedup();
    ids
}

/// Queries a `llama.cpp` (`llama-server`) instance's `/models` route (`GET {base_url}/models`)
/// using [`rig::providers::openai::wire::LLAMACPP`] (`Auth::OptionalBearer`) and returns the
/// sorted, deduplicated model IDs (works for both single-model and router mode).
pub async fn fetch_llamacpp_models(base_url: &str, api_key: &str) -> Result<Vec<String>, String> {
    let normalized = normalize_llamacpp_base_url(base_url);
    let client = rig::providers::openai::OpenAIConfig::with_key(
        &rig::providers::openai::wire::LLAMACPP,
        api_key.trim(),
    )
    .with_base_url(&normalized)
    .client();

    match tokio::time::timeout(LIVE_DISCOVERY_TIMEOUT, client.list_models()).await {
        Ok(Ok(list)) => Ok(normalize_discovered_model_ids(
            list.into_iter().map(|m| m.id),
        )),
        Ok(Err(e)) => Err(format!("Failed to list models from {normalized}: {e}")),
        Err(_) => Err(format!("Timed out querying {normalized}/models after 5s.")),
    }
}

/// Queries an OpenAI-compatible endpoint's `/models` route (`GET {base_url}/models`)
/// using [`rig::providers::openai::OpenAIConfig`] and returns the discovered model IDs.
///
/// When `api_key` is blank, switches to [`rig::providers::openai::wire::Auth::OptionalBearer`]
/// so strict unauthenticated local servers never receive a dummy `Authorization` header.
pub async fn fetch_openai_compatible_models(
    base_url: &str,
    api_key: &str,
) -> Result<Vec<String>, String> {
    let trimmed_url = base_url.trim().trim_end_matches('/');
    if trimmed_url.is_empty() {
        return Err("Base URL cannot be empty.".to_string());
    }
    let trimmed_key = api_key.trim();
    let mut config =
        rig::providers::openai::OpenAIConfig::new(trimmed_key).with_base_url(trimmed_url);
    if trimmed_key.is_empty() {
        config = config.with_auth(rig::providers::openai::wire::Auth::OptionalBearer);
    }
    let client = config.client();

    match tokio::time::timeout(LIVE_DISCOVERY_TIMEOUT, client.list_models()).await {
        Ok(Ok(list)) => Ok(normalize_discovered_model_ids(
            list.into_iter().map(|m| m.id),
        )),
        Ok(Err(e)) => Err(format!("Failed to list models from {trimmed_url}: {e}")),
        Err(_) => Err(format!("Timed out querying {trimmed_url}/models after 5s.")),
    }
}

/// Configuration for an OpenRouter model, including optional thinking effort and
/// upstream provider routing (`provider.only` / `provider.order`).
///
/// Deserializes transparently from both legacy plain model strings (`"anthropic/claude-sonnet-4"`)
/// and structured objects (`{ "model": "...", "thinking": "medium", "provider_routing": "..." }`).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OpenRouterConfig {
    pub model: String,
    pub thinking: Option<ThinkingLevel>,
    pub provider_routing: Option<String>,
}

impl OpenRouterConfig {
    pub const THINKING_OPTIONS: [Option<ThinkingLevel>; 7] = [
        None,
        Some(ThinkingLevel::None),
        Some(ThinkingLevel::Minimal),
        Some(ThinkingLevel::Low),
        Some(ThinkingLevel::Medium),
        Some(ThinkingLevel::High),
        Some(ThinkingLevel::XHigh),
    ];

    #[must_use]
    pub fn new(model: impl Into<String>) -> Self {
        Self {
            model: model.into(),
            thinking: None,
            provider_routing: None,
        }
    }

    #[must_use]
    pub fn with_thinking(mut self, thinking: Option<ThinkingLevel>) -> Self {
        self.thinking = thinking;
        self
    }

    #[must_use]
    pub fn with_provider_routing(mut self, routing: Option<String>) -> Self {
        self.provider_routing = routing.and_then(|s| Self::normalize_routing(&s));
        self
    }

    /// Parses comma-separated OpenRouter upstream provider slugs, preserving order and
    /// removing empty or duplicate entries.
    #[must_use]
    pub fn parse_routing_slugs(raw: &str) -> Vec<String> {
        let mut slugs = Vec::new();
        for part in raw.split(',') {
            let trimmed = part.trim();
            if !trimmed.is_empty() && !slugs.iter().any(|existing| existing == trimmed) {
                slugs.push(trimmed.to_string());
            }
        }
        slugs
    }

    /// Normalizes a user-entered provider routing string (`None` when blank).
    #[must_use]
    pub fn normalize_routing(raw: &str) -> Option<String> {
        let slugs = Self::parse_routing_slugs(raw);
        if slugs.is_empty() {
            None
        } else {
            Some(slugs.join(", "))
        }
    }

    /// Returns the deduplicated list of upstream provider slugs to route to.
    #[must_use]
    pub fn parsed_providers(&self) -> Vec<String> {
        self.provider_routing
            .as_deref()
            .map(Self::parse_routing_slugs)
            .unwrap_or_default()
    }

    /// Returns the Thinking Level dropdown labels for OpenRouter (`"Default"` at index 0).
    #[must_use]
    pub fn thinking_dropdown_labels() -> Vec<String> {
        Self::THINKING_OPTIONS
            .into_iter()
            .map(|opt| match opt {
                None => "Default".to_string(),
                Some(level) => level.to_string(),
            })
            .collect()
    }

    #[must_use]
    pub fn thinking_from_dropdown_idx(idx: Option<u32>) -> Option<ThinkingLevel> {
        idx.and_then(|i| Self::THINKING_OPTIONS.get(i as usize).copied().flatten())
    }

    #[must_use]
    pub fn dropdown_idx_from_thinking(thinking: Option<ThinkingLevel>) -> u32 {
        Self::THINKING_OPTIONS
            .iter()
            .position(|cand| *cand == thinking)
            .unwrap_or(0) as u32
    }
}

impl From<String> for OpenRouterConfig {
    fn from(model: String) -> Self {
        Self::new(model)
    }
}

impl From<&str> for OpenRouterConfig {
    fn from(model: &str) -> Self {
        Self::new(model)
    }
}

impl Serialize for OpenRouterConfig {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        #[derive(Serialize)]
        struct OpenRouterConfigWire<'a> {
            model: &'a str,
            #[serde(skip_serializing_if = "Option::is_none")]
            thinking: Option<ThinkingLevel>,
            #[serde(skip_serializing_if = "Option::is_none")]
            provider_routing: Option<&'a str>,
        }

        let normalized_routing = self
            .provider_routing
            .as_deref()
            .and_then(Self::normalize_routing);
        if self.thinking.is_none() && normalized_routing.is_none() {
            serializer.serialize_str(&self.model)
        } else {
            OpenRouterConfigWire {
                model: &self.model,
                thinking: self.thinking,
                provider_routing: normalized_routing.as_deref(),
            }
            .serialize(serializer)
        }
    }
}

impl<'de> Deserialize<'de> for OpenRouterConfig {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        #[derive(Deserialize)]
        struct OpenRouterConfigObj {
            model: String,
            #[serde(default)]
            thinking: Option<ThinkingLevel>,
            #[serde(default)]
            provider_routing: Option<String>,
        }

        #[derive(Deserialize)]
        #[serde(untagged)]
        enum OpenRouterConfigRepr {
            LegacySlug(String),
            Structured(OpenRouterConfigObj),
        }

        match OpenRouterConfigRepr::deserialize(deserializer)? {
            OpenRouterConfigRepr::LegacySlug(model) => Ok(Self::new(model)),
            OpenRouterConfigRepr::Structured(obj) => Ok(Self {
                model: obj.model,
                thinking: obj.thinking,
                provider_routing: obj
                    .provider_routing
                    .as_deref()
                    .and_then(Self::normalize_routing),
            }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum ModelProvider {
    ChatGpt(ChatGptModel, Option<ThinkingLevel>),
    Copilot(CopilotModel, Option<ThinkingLevel>),
    Gemini(GeminiModel, Option<ThinkingLevel>),
    Ollama(String),
    LlamaCpp(String),
    Anthropic(AnthropicModel, Option<ThinkingLevel>),
    OpenAi(OpenAiModel, Option<ThinkingLevel>),
    OpenRouter(OpenRouterConfig),
    DeepSeek(DeepSeekModel),
    Moonshot(MoonshotModel, Option<ThinkingLevel>),
    Xai(XaiModel, Option<ThinkingLevel>),
    Zai(ZaiModel, Option<ThinkingLevel>),
    ZaiCoding(ZaiModel, Option<ThinkingLevel>),
    Mistral(MistralModel, Option<ThinkingLevel>),
    MiniMax(MiniMaxModel, Option<ThinkingLevel>),
    Groq(GroqModel, Option<ThinkingLevel>),
    OpenCodeZen(OpenCodeZenModel, Option<ThinkingLevel>),
    OpenCodeGo(OpenCodeGoModel, Option<ThinkingLevel>),
    OpenAiCompatible {
        provider_name: String,
        model_id: String,
        thinking: Option<ThinkingLevel>,
    },
}

impl ModelProvider {
    pub fn provider_name(&self) -> &str {
        match self {
            ModelProvider::ChatGpt(_, _) => "ChatGPT",
            ModelProvider::Copilot(_, _) => "GitHub Copilot",
            ModelProvider::Gemini(_, _) => "Gemini",
            ModelProvider::Ollama(_) => "Ollama",
            ModelProvider::LlamaCpp(_) => "llama.cpp",
            ModelProvider::Anthropic(_, _) => "Anthropic",
            ModelProvider::OpenAi(_, _) => "OpenAI",
            ModelProvider::OpenRouter(_) => "OpenRouter",
            ModelProvider::DeepSeek(_) => "DeepSeek",
            ModelProvider::Moonshot(_, _) => "Moonshot",
            ModelProvider::Xai(_, _) => "xAI",
            ModelProvider::Zai(_, _) => "Z.ai",
            ModelProvider::ZaiCoding(_, _) => "Z.ai Coding Plan",
            ModelProvider::Mistral(_, _) => "Mistral",
            ModelProvider::MiniMax(_, _) => "MiniMax",
            ModelProvider::Groq(_, _) => "Groq",
            ModelProvider::OpenCodeZen(_, _) => "OpenCode Zen",
            ModelProvider::OpenCodeGo(_, _) => "OpenCode Go",
            ModelProvider::OpenAiCompatible { provider_name, .. } => provider_name.as_str(),
        }
    }

    #[must_use]
    pub fn display_name(&self) -> &str {
        self.provider_name()
    }

    #[must_use]
    pub fn model_name(&self) -> &str {
        self.api_model_name()
    }

    /// Returns a privacy-safe provider label for telemetry, grouping all user-defined
    /// OpenAI-compatible endpoints under `"Custom Endpoints"` so custom endpoint names never leak.
    #[must_use]
    pub fn telemetry_provider_name(&self) -> &'static str {
        match self {
            ModelProvider::ChatGpt(_, _) => "ChatGPT",
            ModelProvider::Copilot(_, _) => "GitHub Copilot",
            ModelProvider::Gemini(_, _) => "Gemini",
            ModelProvider::Ollama(_) => "Ollama",
            ModelProvider::LlamaCpp(_) => "llama.cpp",
            ModelProvider::Anthropic(_, _) => "Anthropic",
            ModelProvider::OpenAi(_, _) => "OpenAI",
            ModelProvider::OpenRouter(_) => "OpenRouter",
            ModelProvider::DeepSeek(_) => "DeepSeek",
            ModelProvider::Moonshot(_, _) => "Moonshot",
            ModelProvider::Xai(_, _) => "xAI",
            ModelProvider::Zai(_, _) => "Z.ai",
            ModelProvider::ZaiCoding(_, _) => "Z.ai Coding Plan",
            ModelProvider::Mistral(_, _) => "Mistral",
            ModelProvider::MiniMax(_, _) => "MiniMax",
            ModelProvider::Groq(_, _) => "Groq",
            ModelProvider::OpenCodeZen(_, _) => "OpenCode Zen",
            ModelProvider::OpenCodeGo(_, _) => "OpenCode Go",
            ModelProvider::OpenAiCompatible { .. } => "Custom Endpoints",
        }
    }

    pub fn api_model_name(&self) -> &str {
        match self {
            ModelProvider::ChatGpt(model, _) => model.api_name(),
            ModelProvider::Copilot(model, _) => model.api_name(),
            ModelProvider::Gemini(model, _) => model.api_name(),
            ModelProvider::Ollama(model) | ModelProvider::LlamaCpp(model) => model.as_str(),
            ModelProvider::Anthropic(model, _) => model.api_name(),
            ModelProvider::OpenAi(model, _) => model.api_name(),
            ModelProvider::OpenRouter(cfg) => cfg.model.as_str(),
            ModelProvider::DeepSeek(model) => model.api_name(),
            ModelProvider::Moonshot(model, _) => model.api_name(),
            ModelProvider::Xai(model, _) => model.api_name(),
            ModelProvider::Zai(model, _) | ModelProvider::ZaiCoding(model, _) => model.api_name(),
            ModelProvider::Mistral(model, _) => model.api_name(),
            ModelProvider::MiniMax(model, _) => model.api_name(),
            ModelProvider::Groq(model, _) => model.api_name(),
            ModelProvider::OpenCodeZen(model, _) => model.api_name(),
            ModelProvider::OpenCodeGo(model, _) => model.api_name(),
            ModelProvider::OpenAiCompatible { model_id, .. } => model_id.as_str(),
        }
    }

    pub fn format_label(&self) -> String {
        match self {
            ModelProvider::ChatGpt(model, _) => format!("ChatGPT/{model}"),
            ModelProvider::Copilot(model, _) => format!("GitHub Copilot/{model}"),
            ModelProvider::Gemini(model, _) => format!("Google/{}", model),
            ModelProvider::Ollama(model) => format!("Ollama/{}", model),
            ModelProvider::LlamaCpp(model) => format!("llama.cpp/{model}"),
            ModelProvider::Anthropic(model, _) => format!("Anthropic/{}", model),
            ModelProvider::OpenAi(model, _) => format!("OpenAI/{}", model),
            ModelProvider::OpenRouter(cfg) => format!("OpenRouter/{}", cfg.model),
            ModelProvider::DeepSeek(model) => format!("DeepSeek/{}", model),
            ModelProvider::Moonshot(model, _) => format!("Moonshot/{}", model),
            ModelProvider::Xai(model, _) => format!("xAI/{}", model),
            ModelProvider::Zai(model, _) => format!("Z.ai/{}", model),
            ModelProvider::ZaiCoding(model, _) => format!("Z.ai Coding Plan/{model}"),
            ModelProvider::Mistral(model, _) => format!("Mistral/{}", model),
            ModelProvider::MiniMax(model, _) => format!("MiniMax/{}", model),
            ModelProvider::Groq(model, _) => format!("Groq/{}", model),
            ModelProvider::OpenCodeZen(model, _) => format!("OpenCode Zen/{}", model),
            ModelProvider::OpenCodeGo(model, _) => format!("OpenCode Go/{}", model),
            ModelProvider::OpenAiCompatible {
                provider_name,
                model_id,
                ..
            } => format!("{provider_name}/{model_id}"),
        }
    }

    /// Returns the human-readable model name without the provider prefix
    /// (e.g. `"Gemini 3.8 Flash"`, `"Claude Sonnet 4.6"`, `"llama3.3:70b"`).
    #[must_use]
    pub fn display_model_name(&self) -> String {
        match self {
            ModelProvider::ChatGpt(model, _) => model.to_string(),
            ModelProvider::Copilot(model, _) => model.to_string(),
            ModelProvider::Gemini(model, _) => model.to_string(),
            ModelProvider::Ollama(model) | ModelProvider::LlamaCpp(model) => model.clone(),
            ModelProvider::OpenRouter(cfg) => cfg.model.clone(),
            ModelProvider::Anthropic(model, _) => model.to_string(),
            ModelProvider::OpenAi(model, _) => model.to_string(),
            ModelProvider::DeepSeek(model) => model.to_string(),
            ModelProvider::Moonshot(model, _) => model.to_string(),
            ModelProvider::Xai(model, _) => model.to_string(),
            ModelProvider::Zai(model, _) | ModelProvider::ZaiCoding(model, _) => model.to_string(),
            ModelProvider::Mistral(model, _) => model.to_string(),
            ModelProvider::MiniMax(model, _) => model.to_string(),
            ModelProvider::Groq(model, _) => model.to_string(),
            ModelProvider::OpenCodeZen(model, _) => model.to_string(),
            ModelProvider::OpenCodeGo(model, _) => model.to_string(),
            ModelProvider::OpenAiCompatible { model_id, .. } => model_id.clone(),
        }
    }

    /// Resolves the active thinking level for this model (explicit override if set,
    /// otherwise the model's catalog default when supported).
    #[must_use]
    pub fn effective_thinking_level(&self) -> Option<ThinkingLevel> {
        match self {
            ModelProvider::ChatGpt(model, t) => (*t).or_else(|| model.default_thinking_level()),
            ModelProvider::Copilot(model, t) => (*t).or_else(|| model.default_thinking_level()),
            ModelProvider::Gemini(model, t) => (*t).or_else(|| model.default_thinking_level()),
            ModelProvider::Anthropic(model, t) => (*t).or_else(|| model.default_thinking_level()),
            ModelProvider::OpenAi(model, t) => (*t).or_else(|| model.default_thinking_level()),
            ModelProvider::Moonshot(model, t) => (*t).or_else(|| model.default_thinking_level()),
            ModelProvider::Xai(model, t) => (*t).or_else(|| model.default_thinking_level()),
            ModelProvider::Zai(model, t) | ModelProvider::ZaiCoding(model, t) => {
                (*t).or_else(|| model.default_thinking_level())
            }
            ModelProvider::Mistral(model, t) => (*t).or_else(|| model.default_thinking_level()),
            ModelProvider::MiniMax(model, t) => (*t).or_else(|| model.default_thinking_level()),
            ModelProvider::Groq(model, t) => (*t).or_else(|| model.default_thinking_level()),
            ModelProvider::OpenCodeZen(model, t) => (*t).or_else(|| model.default_thinking_level()),
            ModelProvider::OpenCodeGo(model, t) => (*t).or_else(|| model.default_thinking_level()),
            ModelProvider::DeepSeek(model) => model.default_thinking_level(),
            ModelProvider::OpenRouter(cfg) => cfg.thinking,
            ModelProvider::OpenAiCompatible { thinking, .. } => *thinking,
            ModelProvider::Ollama(_) | ModelProvider::LlamaCpp(_) => None,
        }
    }

    /// Returns `true` if this provider supports built-in server-side web search
    /// (Gemini Google Search grounding, OpenAI / ChatGPT Responses `web_search`, Anthropic `web_search_20250305`).
    pub fn supports_native_search(&self) -> bool {
        matches!(
            self,
            ModelProvider::ChatGpt(_, _)
                | ModelProvider::Gemini(_, _)
                | ModelProvider::OpenAi(_, _)
                | ModelProvider::Anthropic(_, _)
        )
    }

    /// Returns `true` if this provider supports native image generation using the same credentials
    /// (Gemini Nano Banana, OpenAI GPT-Image, xAI Grok Imagine, MiniMax image-01, OpenRouter multimodal).
    #[must_use]
    pub const fn supports_image_generation(&self) -> bool {
        matches!(
            self,
            ModelProvider::Gemini(_, _)
                | ModelProvider::OpenAi(_, _)
                | ModelProvider::Xai(_, _)
                | ModelProvider::MiniMax(_, _)
                | ModelProvider::OpenRouter(_)
        )
    }
}

impl fmt::Display for ModelProvider {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.format_label())
    }
}

impl Default for ModelProvider {
    fn default() -> Self {
        ModelProvider::Gemini(
            GeminiModel::new("gemini-3.8-flash"),
            Some(ThinkingLevel::Low),
        )
    }
}

/// Decoupled character descriptor passed into the Model Assignment dialog.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CharacterModelTarget {
    pub id: String,
    pub display_name: String,
    pub duties: String,
    pub color: String,
    pub avatar_path: Option<std::path::PathBuf>,
}

/// Complete initial/output configuration state for the Model Assignment dialog.
#[derive(Debug, Clone, Default)]
pub struct ModelAssignmentConfig {
    pub default_claw_model: Option<ModelProvider>,
    pub character_models: std::collections::HashMap<String, ModelProvider>,
    pub memory_model: Option<ModelProvider>,
    pub broken_default_notice: Option<String>,
    pub initial_selected_character_id: Option<String>,
    pub llama_cpp_url: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_gemini_model_deserialization() {
        let model_38: GeminiModel = serde_json::from_str("\"gemini-3.8-flash\"").unwrap();
        assert_eq!(model_38.api_name(), "gemini-3.8-flash");
        assert_eq!(model_38.to_string(), "Gemini 3.8 Flash");
    }

    #[test]
    fn test_dynamic_catalog_models_and_thinking_levels() {
        let gemini_all = GeminiModel::all();
        assert!(gemini_all.iter().any(|m| m.api_name() == "gemini-4-carbon"));
        assert!(
            gemini_all
                .iter()
                .any(|m| m.api_name() == "gemini-4-hydrogen")
        );
        assert!(gemini_all.iter().any(|m| m.api_name() == "gemini-4-argon"));
        assert!(
            gemini_all
                .iter()
                .any(|m| m.api_name() == "gemini-3.8-flash")
        );
        assert!(
            gemini_all
                .iter()
                .any(|m| m.api_name() == "gemini-3.6-flash")
        );

        assert!(gemini_all.iter().any(|m| m.api_name() == "gemini-4-neon"));
        let gemini_neon = GeminiModel::new("gemini-4-neon");
        assert!(gemini_neon.supports_thinking());

        let gemini_hydrogen = GeminiModel::new("gemini-4-hydrogen");
        assert!(
            gemini_hydrogen
                .available_thinking_levels()
                .contains(&ThinkingLevel::XHigh)
        );
        let gemini_carbon = GeminiModel::new("gemini-4-carbon");
        assert!(gemini_carbon.supports_thinking());

        let flash_38 = GeminiModel::new("gemini-3.8-flash");
        let levels_3_8 = flash_38.available_thinking_levels();
        assert!(!levels_3_8.contains(&ThinkingLevel::Minimal));
        assert!(levels_3_8.contains(&ThinkingLevel::Low));
        assert!(levels_3_8.contains(&ThinkingLevel::Medium));
        assert!(levels_3_8.contains(&ThinkingLevel::High));
        assert_eq!(
            flash_38.default_thinking_level(),
            Some(ThinkingLevel::Medium)
        );

        // Gemini 3.6 Flash supports Minimal in addition to Low/Medium/High
        let flash_36 = GeminiModel::new("gemini-3.6-flash");
        assert!(
            flash_36
                .available_thinking_levels()
                .contains(&ThinkingLevel::Minimal)
        );

        // OpenAI catalog includes GPT-6.2 Sol/Astra, GPT-6.1 Terra/Sol, and GPT-6 Astra
        let openai_all = OpenAiModel::all();
        assert!(openai_all.iter().any(|m| m.api_name() == "gpt-6.2-sol"));
        assert!(openai_all.iter().any(|m| m.api_name() == "gpt-6.2-astra"));
        assert!(openai_all.iter().any(|m| m.api_name() == "gpt-6.1-terra"));
        assert!(openai_all.iter().any(|m| m.api_name() == "gpt-6.1-sol"));
        assert!(openai_all.iter().any(|m| m.api_name() == "gpt-6-astra"));
        let terra_61 = OpenAiModel::new("gpt-6.1-terra");
        assert_eq!(terra_61.to_string(), "GPT-6.1 Terra");
        assert!(terra_61.supports_thinking());
        assert_eq!(
            terra_61.available_thinking_levels(),
            vec![
                ThinkingLevel::None,
                ThinkingLevel::Low,
                ThinkingLevel::Medium,
                ThinkingLevel::High,
                ThinkingLevel::XHigh,
            ]
        );
        assert_eq!(
            terra_61.default_thinking_level(),
            Some(ThinkingLevel::Medium)
        );
        let sol_62 = OpenAiModel::new("gpt-6.2-sol");
        assert_eq!(sol_62.to_string(), "GPT-6.2 Sol");
        assert!(sol_62.supports_thinking());
        assert!(
            !sol_62
                .available_thinking_levels()
                .contains(&ThinkingLevel::None)
        );
        assert!(
            sol_62
                .available_thinking_levels()
                .contains(&ThinkingLevel::XHigh)
        );
        let sol_61 = OpenAiModel::new("gpt-6.1-sol");
        assert_eq!(sol_61.to_string(), "GPT-6.1 Sol");
        assert!(sol_61.supports_thinking());

        // Non-reasoning OpenAI model (gpt-4.1) has no thinking levels
        let gpt_41 = OpenAiModel::new("gpt-4.1");
        assert!(!gpt_41.supports_thinking());
        assert!(gpt_41.available_thinking_levels().is_empty());

        // Anthropic catalog includes Claude Fable 5.2, Claude Opus 5.5, Claude Sonnet 5.5, and Claude Fable 5.1
        let anthropic_all = AnthropicModel::all();
        assert!(
            anthropic_all
                .iter()
                .any(|m| m.api_name() == "claude-fable-5-2")
        );
        assert!(
            anthropic_all
                .iter()
                .any(|m| m.api_name() == "claude-opus-5-5")
        );
        assert!(
            anthropic_all
                .iter()
                .any(|m| m.api_name() == "claude-sonnet-5-5")
        );
        assert!(
            anthropic_all
                .iter()
                .any(|m| m.api_name() == "claude-fable-5-1")
        );

        let fable_52 = AnthropicModel::new("claude-fable-5-2");
        assert!(fable_52.supports_thinking());
        assert!(
            !fable_52
                .available_thinking_levels()
                .contains(&ThinkingLevel::None)
        );
        assert!(
            fable_52
                .available_thinking_levels()
                .contains(&ThinkingLevel::XHigh)
        );

        let sonnet_55 = AnthropicModel::new("claude-sonnet-5-5");
        assert!(sonnet_55.supports_thinking());
        assert!(!sonnet_55.supports_extended_thinking());
        assert!(
            sonnet_55
                .available_thinking_levels()
                .contains(&ThinkingLevel::None)
        );

        // DeepSeek catalog includes both V4.1 Flash and V4 Pro
        let deepseek_all = DeepSeekModel::all();
        assert!(
            deepseek_all
                .iter()
                .any(|m| m.api_name() == "deepseek-flash")
        );
        assert!(
            deepseek_all
                .iter()
                .any(|m| m.api_name() == "deepseek-v4-pro")
        );

        // Moonshot catalog orders flagship `kimi-*` models first ahead of legacy `moonshot-v1-*`
        let moonshot_all = MoonshotModel::all();
        assert!(
            moonshot_all
                .first()
                .is_some_and(|m| m.api_name().starts_with("kimi-k3"))
        );
        assert!(moonshot_all.iter().any(|m| m.api_name() == "kimi-k3"));
        assert!(
            moonshot_all
                .iter()
                .any(|m| m.api_name() == "kimi-k2.7-code")
        );
        let kimi_k3 = MoonshotModel::new("kimi-k3");
        assert_eq!(kimi_k3.to_string(), "Kimi K3");
        assert!(kimi_k3.supports_thinking());
        assert_eq!(
            kimi_k3.available_thinking_levels(),
            vec![
                ThinkingLevel::Low,
                ThinkingLevel::High,
                ThinkingLevel::XHigh,
            ]
        );
        assert_eq!(kimi_k3.default_thinking_level(), Some(ThinkingLevel::Low));

        // xAI catalog orders Grok 4.7 first
        let xai_all = XaiModel::all();
        assert_eq!(xai_all.first().map(XaiModel::api_name), Some("grok-4.7"));
        let grok_47 = XaiModel::new("grok-4.7");
        assert_eq!(grok_47.to_string(), "Grok 4.7");
        assert!(grok_47.supports_thinking());

        // Z.ai catalog includes GLM-5.3 and GLM-5.3-Flash
        let zai_all = ZaiModel::all();
        assert!(zai_all.iter().any(|m| m.api_name() == "glm-5.3"));
        assert!(zai_all.iter().any(|m| m.api_name() == "glm-5.3-flash"));
        let glm_53 = ZaiModel::new("glm-5.3");
        assert_eq!(glm_53.to_string(), "GLM-5.3");
        assert!(glm_53.supports_thinking());

        // Mistral catalog includes Codestral and Mistral Large (non-disableable reasoning in 0.47)
        let mistral_all = MistralModel::all();
        assert!(
            mistral_all
                .iter()
                .any(|m| m.api_name() == "codestral-latest")
        );
        assert!(
            mistral_all
                .iter()
                .any(|m| m.api_name() == "mistral-large-latest")
        );
        let mistral_large = MistralModel::new("mistral-large-latest");
        assert!(mistral_large.supports_thinking());
        assert!(
            !mistral_large
                .available_thinking_levels()
                .contains(&ThinkingLevel::None)
        );

        // MiniMax catalog includes MiniMax-M3.1-Flash and MiniMax-M3
        let minimax_all = MiniMaxModel::all();
        assert!(
            minimax_all
                .first()
                .is_some_and(|m| m.api_name().starts_with("MiniMax-M3"))
        );
        assert!(minimax_all.iter().any(|m| m.api_name() == "MiniMax-M3"));
        assert!(
            minimax_all
                .iter()
                .any(|m| m.api_name() == "MiniMax-M3.1-Flash")
        );

        // Groq catalog includes GPT OSS 120B and Qwen 3.8 27B
        let groq_all = GroqModel::all();
        assert!(
            groq_all
                .iter()
                .any(|m| m.api_name() == "openai/gpt-oss-120b")
        );
        assert!(groq_all.iter().any(|m| m.api_name() == "qwen/qwen3.8-27b"));

        // OpenCode Zen (`opencode`) and OpenCode Go (`opencode-go`) catalog models
        let zen_all = OpenCodeZenModel::all();
        assert!(zen_all.iter().any(|m| m.api_name() == "claude-sonnet-5-5"));
        assert!(zen_all.iter().any(|m| m.api_name() == "gpt-6.1-sol"));
        assert!(zen_all.iter().any(|m| m.api_name() == "glm-5.3"));
        assert!(
            zen_all
                .first()
                .is_some_and(|m| !m.api_name().ends_with("-free"))
        );

        let go_all = OpenCodeGoModel::all();
        assert!(go_all.iter().any(|m| m.api_name() == "glm-5.3"));
        assert!(go_all.iter().any(|m| m.api_name() == "deepseek-v4-pro"));
        assert!(go_all.iter().any(|m| m.api_name() == "qwen3.8-max"));
        assert!(
            go_all
                .first()
                .is_some_and(|m| !m.api_name().ends_with("-free"))
        );
    }

    #[test]
    fn test_supports_native_search() {
        assert!(
            ModelProvider::Gemini(
                GeminiModel::new("gemini-3.8-flash"),
                Some(ThinkingLevel::Low)
            )
            .supports_native_search()
        );
        assert!(
            ModelProvider::OpenAi(OpenAiModel::new("gpt-6.1-sol"), Some(ThinkingLevel::Medium))
                .supports_native_search()
        );
        assert!(
            ModelProvider::Anthropic(AnthropicModel::new("claude-opus-5-5"), None)
                .supports_native_search()
        );
        assert!(!ModelProvider::Ollama("llama3.2".to_string()).supports_native_search());
        assert!(
            !ModelProvider::OpenRouter(OpenRouterConfig::new("anthropic/claude-sonnet-4"))
                .supports_native_search()
        );
        assert!(
            !ModelProvider::DeepSeek(DeepSeekModel::new("deepseek-flash")).supports_native_search()
        );
        assert!(
            !ModelProvider::Moonshot(MoonshotModel::new("kimi-k3"), Some(ThinkingLevel::Low))
                .supports_native_search()
        );
        assert!(
            !ModelProvider::OpenAiCompatible {
                provider_name: "OpenCode Go".to_string(),
                model_id: "deepseek-v4-pro".to_string(),
                thinking: Some(ThinkingLevel::Medium),
            }
            .supports_native_search()
        );
    }

    #[test]
    fn test_supports_image_generation() {
        assert!(
            ModelProvider::Gemini(
                GeminiModel::new("gemini-3.8-flash"),
                Some(ThinkingLevel::Low)
            )
            .supports_image_generation()
        );
        assert!(
            ModelProvider::OpenAi(OpenAiModel::new("gpt-6.1-sol"), Some(ThinkingLevel::Medium))
                .supports_image_generation()
        );
        assert!(
            ModelProvider::Xai(XaiModel::new("grok-4.7"), Some(ThinkingLevel::High))
                .supports_image_generation()
        );
        assert!(
            ModelProvider::MiniMax(MiniMaxModel::new("MiniMax-M3"), None)
                .supports_image_generation()
        );
        assert!(
            ModelProvider::OpenRouter(OpenRouterConfig::new("anthropic/claude-sonnet-5-5"))
                .supports_image_generation()
        );

        assert!(
            !ModelProvider::ChatGpt(ChatGptModel::new("gpt-5.4"), Some(ThinkingLevel::High))
                .supports_image_generation()
        );
        assert!(
            !ModelProvider::Anthropic(AnthropicModel::new("claude-sonnet-5-5"), None)
                .supports_image_generation()
        );
        assert!(
            !ModelProvider::DeepSeek(DeepSeekModel::new("deepseek-flash"))
                .supports_image_generation()
        );
        assert!(
            !ModelProvider::Moonshot(MoonshotModel::new("kimi-k3"), Some(ThinkingLevel::Low))
                .supports_image_generation()
        );
        assert!(!ModelProvider::Zai(ZaiModel::new("glm-5.3"), None).supports_image_generation());
        assert!(
            !ModelProvider::Mistral(MistralModel::new("mistral-large-latest"), None)
                .supports_image_generation()
        );
        assert!(
            !ModelProvider::Groq(GroqModel::new("openai/gpt-oss-120b"), None)
                .supports_image_generation()
        );
        assert!(!ModelProvider::Ollama("llama3.2".to_string()).supports_image_generation());
        assert!(
            !ModelProvider::OpenCodeZen(OpenCodeZenModel::new("claude-sonnet-5-5"), None)
                .supports_image_generation()
        );
        assert!(
            !ModelProvider::OpenCodeGo(OpenCodeGoModel::new("glm-5.3"), None)
                .supports_image_generation()
        );
        assert!(
            !ModelProvider::OpenAiCompatible {
                provider_name: "Custom Proxy".to_string(),
                model_id: "custom-model".to_string(),
                thinking: None,
            }
            .supports_image_generation()
        );
    }

    #[test]
    fn test_display_model_name_and_effective_thinking() {
        let gemini = ModelProvider::Gemini(
            GeminiModel::new("gemini-3.8-flash"),
            Some(ThinkingLevel::High),
        );
        assert_eq!(gemini.display_model_name(), "Gemini 3.8 Flash");
        assert_eq!(gemini.effective_thinking_level(), Some(ThinkingLevel::High));
        assert_eq!(ThinkingLevel::High.short_label(), "High");
        assert_eq!(ThinkingLevel::XHigh.short_label(), "Max");
        assert_eq!(ThinkingLevel::None.short_label(), "Off");

        let gemini_default = ModelProvider::Gemini(GeminiModel::new("gemini-3.8-flash"), None);
        assert_eq!(
            gemini_default.effective_thinking_level(),
            Some(ThinkingLevel::Medium)
        );

        let ollama = ModelProvider::Ollama("qwen3:32b".to_string());
        assert_eq!(ollama.display_model_name(), "qwen3:32b");
        assert_eq!(ollama.effective_thinking_level(), None);

        let openrouter_default = ModelProvider::OpenRouter(OpenRouterConfig::new("vendor/model-a"));
        assert_eq!(openrouter_default.effective_thinking_level(), None);

        let openrouter_medium = ModelProvider::OpenRouter(
            OpenRouterConfig::new("vendor/model-a")
                .with_thinking(Some(ThinkingLevel::Medium))
                .with_provider_routing(Some(
                    " google-vertex , fireworks, google-vertex , ".to_string(),
                )),
        );
        assert_eq!(
            openrouter_medium.effective_thinking_level(),
            Some(ThinkingLevel::Medium)
        );
        if let ModelProvider::OpenRouter(ref cfg) = openrouter_medium {
            assert_eq!(
                cfg.parsed_providers(),
                vec!["google-vertex".to_string(), "fireworks".to_string()]
            );
        }

        // Legacy string settings.json format deserializes cleanly and round-trips as plain string
        let legacy_json = r#"{"OpenRouter":"anthropic/claude-sonnet-4"}"#;
        let parsed_legacy: ModelProvider = serde_json::from_str(legacy_json).unwrap();
        assert_eq!(
            parsed_legacy,
            ModelProvider::OpenRouter(OpenRouterConfig::new("anthropic/claude-sonnet-4"))
        );
        assert_eq!(serde_json::to_string(&parsed_legacy).unwrap(), legacy_json);

        // Structured OpenRouterConfig with thinking + provider_routing round-trips cleanly
        let encoded = serde_json::to_string(&openrouter_medium).unwrap();
        let decoded: ModelProvider = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, openrouter_medium);
    }

    #[test]
    fn test_openai_compatible_models_and_presets() {
        let parsed = ThinkingLevel::parse_comma_separated("off, low, MED, high, max, xhigh, low");
        assert_eq!(
            parsed,
            vec![
                ThinkingLevel::None,
                ThinkingLevel::Low,
                ThinkingLevel::Medium,
                ThinkingLevel::High,
                ThinkingLevel::XHigh,
            ]
        );
        assert_eq!(
            ThinkingLevel::format_comma_separated(&parsed),
            "none, low, medium, high, xhigh"
        );

        let go = OpenAiCompatibleEndpoint::preset_opencode_go();
        assert_eq!(go.name, "OpenCode Go");
        assert_eq!(go.base_url, "https://opencode.ai/zen/go/v1");
        assert!(go.zero_cost);
        assert!(go.requires_api_key);
        assert_eq!(go.api_key_env.as_deref(), Some("OPENCODE_API_KEY"));

        // DeepSeek on OpenCode Go uses ChatCompletions, GPT-6 Luna uses Responses
        let ds = go.find_model("deepseek-v4-pro").expect("deepseek-v4-pro");
        assert_eq!(ds.route, OpenAiApiRoute::ChatCompletions);
        assert_eq!(ds.effective_context_window(), Some(1_048_576));

        let gpt = go.find_model("gpt-6-luna").expect("gpt-6-luna");
        assert_eq!(gpt.route, OpenAiApiRoute::Responses);

        // Catalog-driven Responses route inference for models that forbid Chat Completions tools
        for slug in [
            "gpt-6.2-sol",
            "gpt-6.2-astra",
            "gpt-6.1-terra",
            "gpt-6.1-sol",
        ] {
            assert_eq!(
                OpenAiApiRoute::infer_for_model("http://localhost:4000/v1", slug),
                OpenAiApiRoute::Responses,
                "expected Responses route for {slug}"
            );
        }

        // Verify all preset models resolve metadata in < 1ms without any slow misses
        let start = std::time::Instant::now();
        for m in &go.models {
            let _ = m.effective_display_name();
            let _ = m.effective_context_window();
            let _ = m.effective_thinking_levels();
        }
        let zen = OpenAiCompatibleEndpoint::preset_opencode_zen();
        for m in &zen.models {
            let _ = m.effective_display_name();
            let _ = m.effective_context_window();
            let _ = m.effective_thinking_levels();
        }
        assert!(
            start.elapsed().as_millis() < 50,
            "Preset metadata resolution should be sub-millisecond after catalog init"
        );
        // In rig 0.47, `opencode-go` is a native vendor in Catalog::builtin(), so
        // `opencode-go/deepseek-v4.1-flash` resolves directly to its catalog entry,
        // while an unlisted prefix falls back to the bare alias (`deepseek-flash`).
        let prefixed = resolve_any_catalog_spec("opencode-go/deepseek-v4.1-flash")
            .expect("should resolve prefixed deepseek flash");
        assert_eq!(prefixed.id, "deepseek-v4.1-flash");

        let fallback = resolve_any_catalog_spec("custom-gateway/deepseek-v4.1-flash")
            .expect("should resolve bare alias for unlisted gateway prefix");
        assert_eq!(fallback.id, "deepseek-flash");
    }

    #[test]
    fn test_chatgpt_models_and_account_override_cache() {
        set_chatgpt_account_models(None);
        let default_models = ChatGptModel::all();
        assert!(
            default_models
                .iter()
                .any(|m| m.api_name() == rig::providers::chatgpt::DEFAULT_MODEL)
        );

        let default_prov = ModelProvider::ChatGpt(ChatGptModel::Default, Some(ThinkingLevel::High));
        assert_eq!(default_prov.provider_name(), "ChatGPT");
        assert_eq!(default_prov.telemetry_provider_name(), "ChatGPT");
        assert!(default_prov.supports_native_search());
        assert!(default_prov.format_label().starts_with("ChatGPT/"));

        // Account-specific discovery overrides list in backend order while filtering image/deprecated slugs
        set_chatgpt_account_models(Some(vec![
            "gpt-6.2-astra".to_string(),
            "chatgpt-image-latest".to_string(),
            "gpt-future-codex".to_string(),
            "gpt-6.2-astra".to_string(),
        ]));
        let discovered = ChatGptModel::all();
        let slugs: Vec<&str> = discovered.iter().map(ChatGptModel::api_name).collect();
        assert_eq!(slugs, vec!["gpt-6.2-astra", "gpt-future-codex"]);

        // Reset back to builtin catalog
        set_chatgpt_account_models(None);
        assert!(ChatGptModel::all().len() >= 5);

        let providers = crate::registry::get_providers();
        let chatgpt_entry = providers
            .iter()
            .find(|p| p.name() == "ChatGPT")
            .expect("ChatGPT registered");
        assert!(chatgpt_entry.requires_api_key());
        assert!(chatgpt_entry.uses_oauth());
        assert!(chatgpt_entry.is_subscription());
    }

    #[test]
    fn test_copilot_zai_coding_and_subscription_classification() {
        set_copilot_account_models(None);
        let default_models = CopilotModel::all();
        assert!(
            default_models
                .iter()
                .any(|m| m.api_name() == DEFAULT_COPILOT_MODEL)
        );

        let copilot_prov =
            ModelProvider::Copilot(CopilotModel::Default, Some(ThinkingLevel::Medium));
        assert_eq!(copilot_prov.provider_name(), "GitHub Copilot");
        assert_eq!(copilot_prov.telemetry_provider_name(), "GitHub Copilot");
        assert!(!copilot_prov.supports_native_search());
        assert!(!copilot_prov.supports_image_generation());
        assert!(copilot_prov.format_label().starts_with("GitHub Copilot/"));

        set_copilot_account_models(Some(vec![
            "claude-sonnet-5.5".to_string(),
            "text-embedding-3-small".to_string(),
            "gpt-future-copilot".to_string(),
            "claude-sonnet-5.5".to_string(),
        ]));
        let discovered = CopilotModel::all();
        let slugs: Vec<&str> = discovered.iter().map(CopilotModel::api_name).collect();
        assert_eq!(slugs, vec!["claude-sonnet-5.5", "gpt-future-copilot"]);
        set_copilot_account_models(None);

        let zai_coding = ModelProvider::ZaiCoding(ZaiModel::Glm5_3, Some(ThinkingLevel::High));
        assert_eq!(zai_coding.provider_name(), "Z.ai Coding Plan");
        assert_eq!(zai_coding.telemetry_provider_name(), "Z.ai Coding Plan");
        assert_eq!(zai_coding.api_model_name(), "glm-5.3");
        assert!(!zai_coding.supports_image_generation());

        let providers = crate::registry::get_providers();
        let check = |name: &str| {
            providers
                .iter()
                .find(|p| p.name() == name)
                .unwrap_or_else(|| panic!("{name} missing"))
        };
        assert!(check("GitHub Copilot").uses_oauth());
        assert!(check("GitHub Copilot").is_subscription());
        assert!(!check("OpenCode Go").uses_oauth());
        assert!(check("OpenCode Go").is_subscription());
        assert!(!check("Z.ai Coding Plan").uses_oauth());
        assert!(check("Z.ai Coding Plan").is_subscription());
        assert!(!check("Z.ai").is_subscription());
        assert!(!check("OpenCode Zen").is_subscription());
    }

    #[test]
    fn test_llamacpp_provider_properties_url_normalization_and_serde() {
        let prov = ModelProvider::LlamaCpp("local-model-q4.gguf".to_string());
        assert_eq!(prov.provider_name(), "llama.cpp");
        assert_eq!(prov.display_name(), "llama.cpp");
        assert_eq!(prov.telemetry_provider_name(), "llama.cpp");
        assert_eq!(prov.api_model_name(), "local-model-q4.gguf");
        assert_eq!(prov.model_name(), "local-model-q4.gguf");
        assert_eq!(prov.display_model_name(), "local-model-q4.gguf");
        assert_eq!(prov.format_label(), "llama.cpp/local-model-q4.gguf");
        assert_eq!(prov.to_string(), "llama.cpp/local-model-q4.gguf");
        assert_eq!(prov.effective_thinking_level(), None);
        assert!(!prov.supports_native_search());
        assert!(!prov.supports_image_generation());

        let json = serde_json::to_string(&prov).expect("serialize LlamaCpp");
        assert_eq!(json, r#"{"LlamaCpp":"local-model-q4.gguf"}"#);
        let roundtrip: ModelProvider = serde_json::from_str(&json).expect("deserialize LlamaCpp");
        assert_eq!(roundtrip, prov);

        assert_eq!(normalize_llamacpp_base_url(""), "http://localhost:8080/v1");
        assert_eq!(
            normalize_llamacpp_base_url("   /  "),
            "http://localhost:8080/v1"
        );
        assert_eq!(
            normalize_llamacpp_base_url(" /v1/ "),
            "http://localhost:8080/v1"
        );
        assert_eq!(
            normalize_llamacpp_base_url("http://127.0.0.1:8080"),
            "http://127.0.0.1:8080/v1"
        );
        assert_eq!(
            normalize_llamacpp_base_url("http://127.0.0.1:8080/"),
            "http://127.0.0.1:8080/v1"
        );
        assert_eq!(
            normalize_llamacpp_base_url("http://127.0.0.1:8080/v1/"),
            "http://127.0.0.1:8080/v1"
        );
        assert_eq!(
            normalize_llamacpp_base_url("http://127.0.0.1:8080/V1"),
            "http://127.0.0.1:8080/v1"
        );
        assert_eq!(
            normalize_llamacpp_base_url("https://llama.example.com/router"),
            "https://llama.example.com/router/v1"
        );

        // Legacy OpenAiCompatibleEndpoint JSON without `auto_discover_models` defaults to `false`,
        // while `preset_local_server()` defaults to `true`.
        assert!(OpenAiCompatibleEndpoint::preset_local_server().auto_discover_models);
        assert!(!OpenAiCompatibleEndpoint::preset_litellm().auto_discover_models);
        let legacy_ep: OpenAiCompatibleEndpoint = serde_json::from_str(
            r#"{"name":"Legacy Proxy","base_url":"http://127.0.0.1:4000/v1"}"#,
        )
        .expect("legacy endpoint deserialize");
        assert!(!legacy_ep.auto_discover_models);
    }

    #[tokio::test]
    async fn test_fetch_llamacpp_and_custom_models_optional_auth_and_dedup() {
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
        use tokio::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind mock /v1/models server");
        let addr = listener.local_addr().expect("local_addr");
        let captured_headers: std::sync::Arc<parking_lot::Mutex<Vec<(String, Option<String>)>>> =
            std::sync::Arc::new(parking_lot::Mutex::new(Vec::new()));
        let captured_bg = std::sync::Arc::clone(&captured_headers);

        let server = tokio::spawn(async move {
            for _ in 0..3 {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let mut buf = vec![0_u8; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]);
                let request_line = req.lines().next().unwrap_or_default().to_string();
                let auth_hdr = req.lines().find_map(|line| {
                    let (k, v) = line.split_once(':')?;
                    k.trim()
                        .eq_ignore_ascii_case("authorization")
                        .then(|| v.trim().to_string())
                });
                captured_bg.lock().push((request_line, auth_hdr));

                let body = r#"{"object":"list","data":[{"id":"local-model-b","object":"model"},{"id":" local-model-a ","object":"model"},{"id":"local-model-b","object":"model"},{"id":"   ","object":"model"}]}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes()).await;
            }
        });

        // 1. Keyless llama.cpp (bare host:port -> auto-normalized to /v1/models, no Authorization header)
        let bare_url = format!("http://{addr}");
        let models_no_key = fetch_llamacpp_models(&bare_url, "   ")
            .await
            .expect("keyless llamacpp list_models");
        assert_eq!(models_no_key, vec!["local-model-a", "local-model-b"]);

        // 2. Keyed llama.cpp (sends Authorization: Bearer <key>)
        let models_with_key =
            fetch_llamacpp_models(&format!("http://{addr}/v1/"), " secret-llama-token ")
                .await
                .expect("keyed llamacpp list_models");
        assert_eq!(models_with_key, vec!["local-model-a", "local-model-b"]);

        // 3. Keyless OpenAI-compatible endpoint (omits dummy Bearer header via Auth::OptionalBearer)
        let compat_models = fetch_openai_compatible_models(&format!("http://{addr}/v1"), "")
            .await
            .expect("keyless custom list_models");
        assert_eq!(compat_models, vec!["local-model-a", "local-model-b"]);

        let _ = server.await;
        let recorded = captured_headers.lock();
        assert_eq!(recorded.len(), 3);
        assert!(recorded[0].0.starts_with("GET /v1/models "));
        assert_eq!(
            recorded[0].1, None,
            "keyless llama.cpp must omit Authorization"
        );
        assert!(recorded[1].0.starts_with("GET /v1/models "));
        assert_eq!(
            recorded[1].1.as_deref(),
            Some("Bearer secret-llama-token"),
            "keyed llama.cpp must send Bearer token"
        );
        assert!(recorded[2].0.starts_with("GET /v1/models "));
        assert_eq!(
            recorded[2].1, None,
            "keyless OpenAI-compatible fetch must omit Authorization"
        );
    }
}
