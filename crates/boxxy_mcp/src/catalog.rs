use std::collections::{BTreeSet, HashSet};
use std::fmt::Write as _;
use std::sync::{Arc, Weak};

use log::warn;
use rig::tool::DynamicTool;
use rmcp::model::Tool as McpToolDefinition;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::config::MIN_TIMEOUT_MS;
use crate::manager::{McpClientManager, McpClientWrapper};
use crate::rig_bridge::discovery::{CallMcpTool, SearchMcpToolsTool};
use crate::rig_bridge::schema::{compact_schema_for_discovery, translate_schema};
use crate::rig_bridge::tool::{
    DynamicMcpTool, McpToolObserver, extract_tool_description, sanitize_segment, sanitize_tool_name,
};

/// Maximum total enabled MCP tools attached directly as inline `DynamicTool`s before switching
/// non-pinned servers to on-demand deferred discovery (`search_mcp_tools` + `call_mcp_tool`).
pub const INLINE_MCP_TOOL_THRESHOLD: usize = 8;

/// Maximum aggregate translated JSON Schema byte budget (~4k tokens) for automatic inline exposure.
pub const INLINE_MCP_SCHEMA_BYTE_BUDGET: usize = 16 * 1024;

/// Hard safety cap on tools pinned inline via `McpServerConfig::always_inline`.
pub const MAX_PINNED_INLINE_TOOLS: usize = 24;

/// Default page size returned by `search_mcp_tools`.
pub const DEFAULT_SEARCH_LIMIT: usize = 8;

/// Maximum page size returned by `search_mcp_tools`.
pub const MAX_SEARCH_LIMIT: usize = 12;

/// Maximum distinct tool namespace prefixes rendered per deferred server in `[MCP SERVERS]`.
pub const MAX_DEFERRED_NAMESPACE_HINTS: usize = 36;

const FNV1A_64_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV1A_64_PRIME: u64 = 0x0000_0100_0000_01b3;

#[derive(Debug, Clone)]
pub struct CatalogToolEntry {
    pub mcp_tool: McpToolDefinition,
    pub normalized_name: String,
    pub description: String,
    pub read_only: bool,
    pub translated_schema: Value,
    pub schema_bytes: usize,
}

#[derive(Debug, Clone)]
pub struct ServerCatalogEntry {
    pub server_name: String,
    pub sanitized_server: String,
    pub timeout_ms: u64,
    pub always_inline: bool,
    pub fallback_client: Weak<McpClientWrapper>,
    pub tools: Vec<CatalogToolEntry>,
}

impl ServerCatalogEntry {
    #[must_use]
    pub fn from_raw_tools(
        server_name: String,
        timeout_ms: u64,
        always_inline: bool,
        fallback_client: Weak<McpClientWrapper>,
        raw_tools: Vec<McpToolDefinition>,
    ) -> Self {
        let sanitized_server = sanitize_segment(&server_name, "srv");
        let mut tools = Vec::with_capacity(raw_tools.len());

        for mcp_tool in raw_tools {
            if !is_model_visible_tool(&mcp_tool) {
                continue;
            }
            let normalized_name = sanitize_tool_name(&server_name, &mcp_tool.name);
            let description = extract_tool_description(&mcp_tool).to_string();
            let read_only = mcp_tool
                .annotations
                .as_ref()
                .and_then(|a| a.read_only_hint)
                .unwrap_or(false);
            let translated_schema = translate_schema(mcp_tool.schema_as_json_value());
            let schema_bytes =
                serde_json::to_string(&translated_schema).map_or(2, |serialized| serialized.len());

            tools.push(CatalogToolEntry {
                mcp_tool,
                normalized_name,
                description,
                read_only,
                translated_schema,
                schema_bytes,
            });
        }

        Self {
            server_name,
            sanitized_server,
            timeout_ms: timeout_ms.max(MIN_TIMEOUT_MS),
            always_inline,
            fallback_client,
            tools,
        }
    }
}

/// Assembled per-turn MCP tool exposure plan and deterministic KV-cache fingerprint.
pub struct McpCatalogPlan {
    pub inline_tools: Vec<DynamicTool>,
    pub inline_servers: Vec<(String, usize)>,
    pub discovery_tools: Option<(SearchMcpToolsTool, CallMcpTool)>,
    pub deferred_servers: Vec<(String, usize)>,
    pub preamble_section: String,
    pub fingerprint: u64,
}

impl McpCatalogPlan {
    /// Returns a compact, deterministic one-line summary of attached inline and deferred MCP
    /// servers for `BOXXY_DEBUG_CONTEXT` logs, or `None` when no MCP tools are attached.
    #[must_use]
    pub fn debug_summary(&self) -> Option<String> {
        if self.inline_servers.is_empty() && self.deferred_servers.is_empty() {
            return None;
        }
        let mut parts = Vec::with_capacity(2);
        if !self.inline_servers.is_empty() {
            let inline = self
                .inline_servers
                .iter()
                .map(|(name, count)| format!("{name}({count})"))
                .collect::<Vec<_>>()
                .join(", ");
            parts.push(format!("inline={inline}"));
        }
        if !self.deferred_servers.is_empty() {
            let deferred = self
                .deferred_servers
                .iter()
                .map(|(name, count)| format!("{name}({count})"))
                .collect::<Vec<_>>()
                .join(", ");
            parts.push(format!("deferred={deferred}"));
        }
        Some(parts.join(", "))
    }

    /// Attaches inline MCP tools and (when deferred servers exist) `search_mcp_tools` +
    /// `call_mcp_tool` to `tool_server`, returning `(tool_server, preamble_section, fingerprint)`.
    #[must_use]
    pub fn into_parts(
        self,
        mut tool_server: rig::tool::server::ToolServer,
    ) -> (rig::tool::server::ToolServer, String, u64) {
        if !self.inline_tools.is_empty() {
            tool_server = tool_server.dynamic_tools(self.inline_tools);
        }
        if let Some((search_tool, call_tool)) = self.discovery_tools {
            tool_server = tool_server.tool(search_tool).tool(call_tool);
        }
        (tool_server, self.preamble_section, self.fingerprint)
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct McpSearchQuery {
    #[serde(default)]
    pub server: Option<String>,
    #[serde(default)]
    pub query: Option<String>,
    #[serde(default)]
    pub limit: Option<usize>,
    #[serde(default)]
    pub offset: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpToolListing {
    pub server: String,
    pub tool: String,
    pub description: String,
    pub read_only: bool,
    pub input_schema: Value,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct McpSearchPage {
    pub items: Vec<McpToolListing>,
    pub total: usize,
    pub remaining: usize,
}

/// Returns `false` if a tool's `_meta` (`tool.meta`) explicitly restricts `visibility` to
/// non-model surfaces (such as MCP Apps UI-only tools with `_meta.ui.visibility = ["app"]`).
#[must_use]
pub fn is_model_visible_tool(tool: &McpToolDefinition) -> bool {
    let Some(meta) = &tool.meta else {
        return true;
    };

    let candidates = [
        meta.get("ui")
            .and_then(Value::as_object)
            .and_then(|ui| ui.get("visibility"))
            .and_then(Value::as_array),
        meta.get("io.modelcontextprotocol/ui")
            .and_then(Value::as_object)
            .and_then(|ui| ui.get("visibility"))
            .and_then(Value::as_array),
        meta.get("ui/visibility").and_then(Value::as_array),
        meta.get("visibility").and_then(Value::as_array),
    ];

    for arr in candidates.into_iter().flatten() {
        let mut saw_string_target = false;
        let mut allows_model = false;
        for item in arr {
            if let Some(target) = item.as_str() {
                saw_string_target = true;
                if target.eq_ignore_ascii_case("model") {
                    allows_model = true;
                }
            }
        }
        if saw_string_target && !allows_model {
            return false;
        }
    }

    true
}

/// Assembles an [`McpCatalogPlan`] from an alphabetically sorted list of connected server catalogs.
#[must_use]
pub fn assemble_catalog_plan(
    snapshot: &[ServerCatalogEntry],
    manager: Arc<McpClientManager>,
    observer: Option<Arc<dyn McpToolObserver>>,
) -> McpCatalogPlan {
    let total_tools: usize = snapshot.iter().map(|s| s.tools.len()).sum();
    let total_schema_bytes: usize = snapshot
        .iter()
        .flat_map(|s| s.tools.iter())
        .map(|t| t.schema_bytes)
        .sum();

    let all_fit_inline = total_tools <= INLINE_MCP_TOOL_THRESHOLD
        && total_schema_bytes <= INLINE_MCP_SCHEMA_BYTE_BUDGET;

    let mut inline_tools: Vec<DynamicTool> = Vec::new();
    let mut inline_servers: Vec<(String, usize)> = Vec::new();
    let mut seen_names: HashSet<String> = HashSet::new();
    let mut deferred_servers: Vec<(String, usize)> = Vec::new();
    let mut deferred_with_namespaces: Vec<(String, usize, Vec<String>)> = Vec::new();
    let mut hash = FNV1A_64_OFFSET;

    hash = fnv1a_64_str(
        hash,
        if all_fit_inline {
            "inline_all"
        } else {
            "adaptive"
        },
    );

    for server in snapshot {
        if server.tools.is_empty() {
            continue;
        }

        if all_fit_inline {
            let before = inline_tools.len();
            for entry in &server.tools {
                try_push_inline_tool(
                    server,
                    entry,
                    &manager,
                    observer.as_ref(),
                    &mut seen_names,
                    &mut inline_tools,
                    &mut hash,
                );
            }
            let added = inline_tools.len() - before;
            if added > 0 {
                inline_servers.push((server.server_name.clone(), added));
            }
        } else if server.always_inline {
            let before = inline_tools.len();
            let mut overflow_tools: Vec<&CatalogToolEntry> = Vec::new();
            for entry in &server.tools {
                if inline_tools.len() < MAX_PINNED_INLINE_TOOLS {
                    try_push_inline_tool(
                        server,
                        entry,
                        &manager,
                        observer.as_ref(),
                        &mut seen_names,
                        &mut inline_tools,
                        &mut hash,
                    );
                } else {
                    overflow_tools.push(entry);
                }
            }
            let added = inline_tools.len() - before;
            if added > 0 {
                inline_servers.push((server.server_name.clone(), added));
            }
            if !overflow_tools.is_empty() {
                let count = overflow_tools.len();
                let namespaces = summarize_tool_namespaces(overflow_tools.into_iter());
                deferred_servers.push((server.server_name.clone(), count));
                deferred_with_namespaces.push((server.server_name.clone(), count, namespaces));
            }
        } else {
            let count = server.tools.len();
            let namespaces = summarize_tool_namespaces(server.tools.iter());
            deferred_servers.push((server.server_name.clone(), count));
            deferred_with_namespaces.push((server.server_name.clone(), count, namespaces));
        }
    }

    let preamble_section = render_deferred_preamble_with_namespaces(&deferred_with_namespaces);

    hash = fnv1a_64_str(hash, "deferred_section");
    hash = fnv1a_64_str(hash, &preamble_section);
    if hash == 0 {
        hash = 1;
    }

    let discovery_tools = (!deferred_servers.is_empty()).then(|| {
        (
            SearchMcpToolsTool {
                manager: manager.clone(),
                observer: observer.clone(),
            },
            CallMcpTool { manager, observer },
        )
    });

    McpCatalogPlan {
        inline_tools,
        inline_servers,
        discovery_tools,
        deferred_servers,
        preamble_section,
        fingerprint: hash,
    }
}

fn try_push_inline_tool(
    server: &ServerCatalogEntry,
    entry: &CatalogToolEntry,
    manager: &Arc<McpClientManager>,
    observer: Option<&Arc<dyn McpToolObserver>>,
    seen_names: &mut HashSet<String>,
    inline_tools: &mut Vec<DynamicTool>,
    hash: &mut u64,
) {
    // Reserved meta-tool names can never be shadowed by an inline external MCP tool.
    if matches!(
        entry.normalized_name.as_str(),
        "search_mcp_tools" | "call_mcp_tool"
    ) || !seen_names.insert(entry.normalized_name.clone())
    {
        warn!(
            "MCP: Skipping duplicate or reserved tool name '{}' from server '{}'",
            entry.normalized_name, server.server_name
        );
        return;
    }

    let dyn_tool = DynamicMcpTool {
        manager: Some(manager.clone()),
        fallback_client: server.fallback_client.clone(),
        mcp_tool: entry.mcp_tool.clone(),
        server_name: server.server_name.clone(),
        timeout_ms: server.timeout_ms,
        observer: observer.cloned(),
    };

    if let Some(rig_tool) = dyn_tool.to_dynamic_tool_with_schema(entry.translated_schema.clone()) {
        *hash = fnv1a_64_str(*hash, &server.server_name);
        *hash = fnv1a_64_str(*hash, &entry.normalized_name);
        *hash = fnv1a_64_str(*hash, &entry.description);
        *hash = fnv1a_64_u64(*hash, u64::from(entry.read_only));
        *hash = fnv1a_64_json(*hash, &entry.translated_schema);
        inline_tools.push(rig_tool);
    }
}

/// Extracts sorted, deduplicated leading tool namespace prefixes (e.g. `app`, `window`, `mail`)
/// from a server's tools so deferred discovery preambles orient the LLM on Turn 1.
fn summarize_tool_namespaces<'a>(tools: impl Iterator<Item = &'a CatalogToolEntry>) -> Vec<String> {
    let mut set = BTreeSet::new();
    for entry in tools {
        let raw = entry.mcp_tool.name.trim();
        let Some(first_seg) = raw.split(['_', '-', '.', '/']).find(|seg| !seg.is_empty()) else {
            continue;
        };
        // Only record a prefix when the tool name actually uses a multi-segment namespace
        // (e.g. `app_launch` -> `app`, `window_list` -> `window`).
        if first_seg.len() < raw.len() {
            set.insert(first_seg.to_lowercase());
        }
    }
    set.into_iter().collect()
}

/// Renders the compact, byte-stable `[MCP SERVERS]` system prompt block for deferred servers.
#[must_use]
pub fn render_deferred_preamble(deferred_servers: &[(String, usize)]) -> String {
    let lifted: Vec<(String, usize, Vec<String>)> = deferred_servers
        .iter()
        .map(|(name, count)| (name.clone(), *count, Vec::new()))
        .collect();
    render_deferred_preamble_with_namespaces(&lifted)
}

/// Renders the byte-stable `[MCP SERVERS]` system prompt block including sorted tool namespace
/// prefixes per deferred server so models query exact domains on the first `search_mcp_tools` call.
#[must_use]
pub fn render_deferred_preamble_with_namespaces(
    deferred_servers: &[(String, usize, Vec<String>)],
) -> String {
    if deferred_servers.is_empty() {
        return String::new();
    }

    let mut out = String::from(
        "[MCP SERVERS]\n\
        The following MCP servers are connected via deferred discovery. Call `search_mcp_tools` to inspect a tool's exact name and JSON schema before invoking it with `call_mcp_tool`:",
    );
    for (server_name, count, namespaces) in deferred_servers {
        let noun = if *count == 1 { "tool" } else { "tools" };
        let _ = write!(out, "\n- {server_name} ({count} {noun})");
        if !namespaces.is_empty() {
            let shown = namespaces.len().min(MAX_DEFERRED_NAMESPACE_HINTS);
            let joined = namespaces[..shown].join(", ");
            let extra = namespaces.len().saturating_sub(shown);
            if extra > 0 {
                let _ = write!(out, " — prefixes: {joined}, +{extra} more");
            } else {
                let _ = write!(out, " — prefixes: {joined}");
            }
        }
    }
    out
}

/// Performs fast, zero-RPC local search across all connected MCP servers (both deferred and
/// `always_inline`) with Unicode-safe multi-token scoring and clamped pagination.
#[must_use]
pub fn search_catalog(snapshot: &[ServerCatalogEntry], query: &McpSearchQuery) -> McpSearchPage {
    let server_filter = query
        .server
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    let raw_q = query.query.as_deref().unwrap_or("").trim();
    let q_lower = raw_q.to_lowercase();
    let q_stripped = q_lower
        .split_once("__")
        .map_or(q_lower.as_str(), |(_, rest)| rest.trim());

    let mut tokens: Vec<&str> = Vec::new();
    for tok in q_lower
        .split(char::is_whitespace)
        .map(|t| t.trim_matches(|c: char| !c.is_alphanumeric() && c != '_'))
        .filter(|t| !t.is_empty())
    {
        if !tokens.contains(&tok) {
            tokens.push(tok);
        }
    }

    let mut scored: Vec<(u32, &ServerCatalogEntry, &CatalogToolEntry)> = Vec::new();

    for server in snapshot {
        if let Some(filter) = server_filter
            && !server_matches_filter(server, filter)
        {
            continue;
        }

        if tokens.is_empty() {
            for tool in &server.tools {
                scored.push((1, server, tool));
            }
            continue;
        }

        let server_lower = server.server_name.to_lowercase();
        let server_slug = normalize_lookup_slug(&server.server_name);

        for tool in &server.tools {
            let score = score_tool_match(
                &server_lower,
                &server_slug,
                tool,
                &q_lower,
                q_stripped,
                &tokens,
            );
            if score > 0 {
                scored.push((score, server, tool));
            }
        }
    }

    scored.sort_by(|a, b| {
        b.0.cmp(&a.0)
            .then_with(|| a.1.server_name.cmp(&b.1.server_name))
            .then_with(|| a.2.mcp_tool.name.cmp(&b.2.mcp_tool.name))
    });

    let limit = query
        .limit
        .unwrap_or(DEFAULT_SEARCH_LIMIT)
        .clamp(1, MAX_SEARCH_LIMIT);
    let offset = query.offset.unwrap_or(0);
    let total = scored.len();

    let items: Vec<McpToolListing> = scored
        .into_iter()
        .skip(offset)
        .take(limit)
        .map(|(_, srv, t)| McpToolListing {
            server: srv.server_name.clone(),
            tool: t.mcp_tool.name.to_string(),
            description: t.description.clone(),
            read_only: t.read_only,
            input_schema: compact_schema_for_discovery(&t.translated_schema),
        })
        .collect();

    let consumed = offset.saturating_add(items.len()).min(total);
    let remaining = total.saturating_sub(consumed);

    McpSearchPage {
        items,
        total,
        remaining,
    }
}

struct IndexedToolFields {
    name_lower: String,
    full_norm_lower: String,
    title_lower: String,
    desc_lower: String,
    name_segments: Vec<String>,
    name_stems: Vec<String>,
    title_words: Vec<String>,
    title_stems: Vec<String>,
    prop_names: Vec<String>,
    prop_segments: Vec<String>,
    prop_stems: Vec<String>,
    desc_words: Vec<String>,
    desc_stems: Vec<String>,
}

impl IndexedToolFields {
    fn from_tool(tool: &CatalogToolEntry) -> Self {
        let name_lower = tool.mcp_tool.name.to_lowercase();
        let full_norm_lower = tool.normalized_name.to_lowercase();
        let title_lower = tool
            .mcp_tool
            .title
            .as_deref()
            .or_else(|| {
                tool.mcp_tool
                    .annotations
                    .as_ref()
                    .and_then(|a| a.title.as_deref())
            })
            .unwrap_or("")
            .to_lowercase();
        let desc_lower = tool.description.to_lowercase();

        let name_segments: Vec<String> = name_lower
            .split(['_', '-', '.', '/'])
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .collect();
        let name_stems = name_segments.iter().map(|s| stem_search_token(s)).collect();

        let title_words: Vec<String> = split_word_tokens(&title_lower)
            .into_iter()
            .map(ToOwned::to_owned)
            .collect();
        let title_stems = title_words.iter().map(|w| stem_search_token(w)).collect();

        let prop_names: Vec<String> = tool
            .translated_schema
            .get("properties")
            .and_then(Value::as_object)
            .map_or_default(|props| props.keys().map(|k| k.to_lowercase()).collect());
        let prop_segments: Vec<String> = prop_names
            .iter()
            .flat_map(|p| p.split(['_', '-', '.', '/']))
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .collect();
        let prop_stems = prop_segments.iter().map(|s| stem_search_token(s)).collect();

        let desc_words: Vec<String> = split_word_tokens(&desc_lower)
            .into_iter()
            .map(ToOwned::to_owned)
            .collect();
        let desc_stems = desc_words.iter().map(|w| stem_search_token(w)).collect();

        Self {
            name_lower,
            full_norm_lower,
            title_lower,
            desc_lower,
            name_segments,
            name_stems,
            title_words,
            title_stems,
            prop_names,
            prop_segments,
            prop_stems,
            desc_words,
            desc_stems,
        }
    }

    fn score_token(&self, tok: &str) -> u32 {
        let sub_tokens = split_word_tokens(tok);
        let tok_stem = stem_search_token(tok);
        let has_non_ascii = !tok.is_ascii();
        let mut pts = 0u32;

        // 1. Tool name match (exact segment > stem segment > compound token > long substring).
        if self.name_segments.iter().any(|s| s == tok) {
            pts += 900;
        } else if !tok_stem.is_empty() && self.name_stems.iter().any(|s| s == &tok_stem) {
            pts += 720;
        } else if sub_tokens.len() > 1
            && sub_tokens.iter().all(|st| {
                self.name_segments.iter().any(|s| s == st)
                    || self.name_stems.contains(&stem_search_token(st))
            })
        {
            pts += 850;
        } else if (tok.len() >= 4 || has_non_ascii) && self.name_lower.contains(tok) {
            pts += 380;
        }

        // 2. Human-readable tool title match (word-boundary / stem).
        if !self.title_words.is_empty() {
            if self.title_words.iter().any(|w| w == tok) {
                pts += 350;
            } else if (!tok_stem.is_empty() && self.title_stems.iter().any(|s| s == &tok_stem))
                || (has_non_ascii && self.title_lower.contains(tok))
            {
                pts += 260;
            }
        }

        // 3. Input schema property match (exact property > segment > stem).
        if self.prop_names.iter().any(|p| p == tok) {
            pts += 320;
        } else if self.prop_segments.iter().any(|s| s == tok) {
            pts += 220;
        } else if !tok_stem.is_empty() && self.prop_stems.iter().any(|s| s == &tok_stem) {
            pts += 170;
        }

        // 4. Description word-boundary & stem match (prevents substring false positives such as
        // `"files"` matching `"PowerProfilesDaemon"` or `"open"` matching `"unopened"`).
        // Non-ASCII / CJK scripts without whitespace boundaries retain direct substring matching.
        if self.desc_words.iter().any(|w| w == tok) {
            pts += 130;
        } else if !tok_stem.is_empty() && self.desc_stems.iter().any(|s| s == &tok_stem) {
            pts += 95;
        } else if has_non_ascii && self.desc_lower.contains(tok) {
            pts += 110;
        }

        pts
    }
}

fn score_tool_match(
    server_lower: &str,
    server_slug: &str,
    tool: &CatalogToolEntry,
    q_lower: &str,
    q_stripped: &str,
    tokens: &[&str],
) -> u32 {
    let fields = IndexedToolFields::from_tool(tool);

    let mut score = 0u32;
    let mut substantive_tokens = 0usize;
    let mut matched_tokens = 0usize;
    let mut server_bonus = 0u32;

    if fields.name_lower == q_lower
        || fields.name_lower == q_stripped
        || fields.full_norm_lower == q_lower
    {
        score += 10_000;
        substantive_tokens = tokens.len().max(1);
    } else if fields.name_lower.starts_with(q_lower)
        || (!q_stripped.is_empty() && fields.name_lower.starts_with(q_stripped))
    {
        score += 5_000;
        substantive_tokens = 1;
    } else if fields.name_lower.contains(q_lower)
        || (!q_stripped.is_empty() && fields.name_lower.contains(q_stripped))
    {
        score += 2_500;
        substantive_tokens = 1;
    }

    for &raw_tok in tokens {
        let tok =
            raw_tok.split_once("__").map_or(
                raw_tok,
                |(_, rest)| if rest.is_empty() { raw_tok } else { rest },
            );
        let tok_pts = fields.score_token(tok);
        let mut tok_matched = tok_pts > 0;
        if tok_pts > 0 {
            score += tok_pts;
            substantive_tokens += 1;
        }

        let tok_slug = normalize_lookup_slug(tok);
        if server_lower == tok || (!tok_slug.is_empty() && server_slug == tok_slug) {
            server_bonus += 40;
            tok_matched = true;
        } else if (tok.len() >= 3 || !tok.is_ascii()) && server_lower.contains(tok) {
            server_bonus += 20;
            tok_matched = true;
        }

        if tok_matched {
            matched_tokens += 1;
        }
    }

    if substantive_tokens == 0 {
        // Allow single-token server-name queries (e.g. `query: "blender"`) to list that server's tools.
        if tokens.len() == 1 && server_bonus > 0 {
            return server_bonus;
        }
        return 0;
    }

    score += server_bonus;

    // Progressive multi-token coverage bonus so tools matching 3/4 query concepts outrank
    // tools matching only 1/4 concepts, even before 100% coverage is reached.
    if substantive_tokens > 1 {
        let extra = u32::try_from(substantive_tokens - 1).unwrap_or(0);
        score += extra.saturating_mul(550);
    }
    if tokens.len() > 1 && matched_tokens == tokens.len() {
        score += 900;
    }

    score
}

/// Splits lowercase text into contiguous alphanumeric word tokens (treating `_`, `-`, `/`, `.`,
/// punctuation, and whitespace as word boundaries so `"org.gnome.Nautilus"` yields
/// `["org", "gnome", "nautilus"]` while `"PowerProfilesDaemon"` stays `"powerprofilesdaemon"`).
fn split_word_tokens(lower: &str) -> Vec<&str> {
    lower
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .collect()
}

/// Lightweight deterministic ASCII plural/inflection normalizer for tool discovery queries.
///
/// Maps common English inflections (`files` <-> `file`, `windows` <-> `window`,
/// `directories` <-> `directory`, `launching`/`launched`/`launches` <-> `launch`,
/// `opening`/`opened` <-> `open`) to a shared stem without false-matching unrelated roots
/// (e.g. `files` -> `file` does NOT match `profiles` -> `profil`).
fn stem_search_token(word: &str) -> String {
    if word.len() < 4 || !word.bytes().all(|b| b.is_ascii_alphabetic()) {
        return word.to_string();
    }

    let mut s = if word.len() >= 5
        && let Some(prefix) = word.strip_suffix("ies")
    {
        format!("{prefix}y")
    } else if word.len() >= 6
        && let Some(prefix) = word.strip_suffix("ing")
    {
        collapse_doubled_stop(prefix).to_string()
    } else if word.len() >= 5
        && let Some(prefix) = word.strip_suffix("ed")
    {
        collapse_doubled_stop(prefix).to_string()
    } else if word.len() >= 5 && word.ends_with("es") {
        if word.ends_with("ches")
            || word.ends_with("shes")
            || word.ends_with("xes")
            || word.ends_with("zes")
            || word.ends_with("sses")
        {
            word[..word.len() - 2].to_string()
        } else {
            word[..word.len() - 1].to_string()
        }
    } else if !word.ends_with("ss")
        && !word.ends_with("us")
        && !word.ends_with("is")
        && let Some(prefix) = word.strip_suffix('s')
    {
        prefix.to_string()
    } else {
        word.to_string()
    };

    // Align silent-e verb roots (`close` <-> `closing`, `create` <-> `creating`, `workspace` <-> `workspaces`)
    // while keeping 4-char roots (`file`, `move`, `name`, `code`, `node`, `pane`) intact.
    if s.len() >= 5 && s.ends_with('e') && !s.ends_with("ee") {
        s.pop();
    }

    s
}

fn collapse_doubled_stop(stem: &str) -> &str {
    let bytes = stem.as_bytes();
    if bytes.len() >= 4 {
        let last = bytes[bytes.len() - 1];
        let prev = bytes[bytes.len() - 2];
        if last == prev && matches!(last, b'b' | b'd' | b'g' | b'm' | b'n' | b'p' | b'r' | b't') {
            return &stem[..stem.len() - 1];
        }
    }
    stem
}

/// Resolves a server entry by exact name, case-insensitive name, `sanitize_segment` slug, or
/// separator-normalized slug.
#[must_use]
pub fn resolve_server_entry<'a>(
    snapshot: &'a [ServerCatalogEntry],
    raw_server: &str,
) -> Option<&'a ServerCatalogEntry> {
    let trimmed = raw_server.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some(exact) = snapshot.iter().find(|s| s.server_name == trimmed) {
        return Some(exact);
    }

    let lower = trimmed.to_lowercase();
    if let Some(ci) = snapshot
        .iter()
        .find(|s| s.server_name.to_lowercase() == lower)
    {
        return Some(ci);
    }

    if let Some(sanitized) = snapshot
        .iter()
        .find(|s| s.sanitized_server.eq_ignore_ascii_case(trimmed))
    {
        return Some(sanitized);
    }

    let wanted_slug = normalize_lookup_slug(trimmed);
    if wanted_slug.is_empty() {
        return None;
    }
    snapshot
        .iter()
        .find(|s| normalize_lookup_slug(&s.server_name) == wanted_slug)
}

fn server_matches_filter(server: &ServerCatalogEntry, filter: &str) -> bool {
    let trimmed = filter.trim();
    if trimmed.is_empty() {
        return true;
    }
    if server.server_name == trimmed
        || server.sanitized_server.eq_ignore_ascii_case(trimmed)
        || server.server_name.to_lowercase() == trimmed.to_lowercase()
    {
        return true;
    }
    let filter_slug = normalize_lookup_slug(trimmed);
    !filter_slug.is_empty() && normalize_lookup_slug(&server.server_name) == filter_slug
}

/// Resolves a tool on `server`, accepting either the exact MCP tool name, a normalized
/// `{server}__{tool}` identifier, or a redundantly `{server}__`-prefixed tool name.
#[must_use]
pub fn resolve_tool_on_server<'a>(
    server: &'a ServerCatalogEntry,
    raw_tool: &str,
) -> Option<&'a CatalogToolEntry> {
    let trimmed = raw_tool.trim();
    if trimmed.is_empty() {
        return None;
    }

    if let Some(exact) = server
        .tools
        .iter()
        .find(|t| t.mcp_tool.name.as_ref() == trimmed)
    {
        return Some(exact);
    }

    if let Some(norm) = server.tools.iter().find(|t| t.normalized_name == trimmed) {
        return Some(norm);
    }

    if let Some((prefix, rest)) = trimmed.split_once("__")
        && !rest.is_empty()
        && server_prefix_matches(server, prefix)
    {
        if let Some(exact_stripped) = server
            .tools
            .iter()
            .find(|t| t.mcp_tool.name.as_ref() == rest)
        {
            return Some(exact_stripped);
        }
        if let Some(ci_stripped) = server
            .tools
            .iter()
            .find(|t| t.mcp_tool.name.eq_ignore_ascii_case(rest))
        {
            return Some(ci_stripped);
        }
    }

    None
}

/// Returns up to `max_suggestions` closest MCP tool names on `server` for single-step model recovery.
#[must_use]
pub fn suggest_closest_tools(
    server: &ServerCatalogEntry,
    raw_tool: &str,
    max_suggestions: usize,
) -> Vec<String> {
    if server.tools.is_empty() || max_suggestions == 0 {
        return Vec::new();
    }

    let trimmed = raw_tool.trim();
    let bare = trimmed
        .split_once("__")
        .filter(|(prefix, rest)| !rest.is_empty() && server_prefix_matches(server, prefix))
        .map_or(trimmed, |(_, rest)| rest);
    let needle = bare.to_lowercase();
    let needle_chars: Vec<char> = needle.chars().collect();
    let needle_segments: Vec<&str> = needle
        .split(['_', '-', '.', '/'])
        .filter(|s| !s.is_empty())
        .collect();

    let mut ranked: Vec<(i64, &str)> = server
        .tools
        .iter()
        .map(|entry| {
            let candidate = entry.mcp_tool.name.as_ref();
            let cand_lower = candidate.to_lowercase();
            let cand_chars: Vec<char> = cand_lower.chars().collect();
            let dist = char_edit_distance(&needle_chars, &cand_chars);
            let max_len = needle_chars.len().max(cand_chars.len()).max(1);

            let mut score = 1_000_i64 - i64::try_from(dist * 1_000 / max_len).unwrap_or(1_000);
            if cand_lower.contains(&needle) || (!needle.is_empty() && needle.contains(&cand_lower))
            {
                score += 500;
            }
            for seg in &needle_segments {
                if seg.len() >= 2 && cand_lower.contains(seg) {
                    score += 250;
                }
            }
            (score, candidate)
        })
        .collect();

    ranked.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(b.1)));

    ranked
        .into_iter()
        .filter(|(score, _)| *score >= 250 || server.tools.len() <= max_suggestions)
        .take(max_suggestions)
        .map(|(_, name)| name.to_string())
        .collect()
}

fn server_prefix_matches(server: &ServerCatalogEntry, prefix: &str) -> bool {
    let clean = prefix.trim().trim_start_matches('_');
    if clean.is_empty() {
        return false;
    }
    server.server_name.eq_ignore_ascii_case(prefix.trim())
        || server.sanitized_server.eq_ignore_ascii_case(prefix.trim())
        || server.sanitized_server.eq_ignore_ascii_case(clean)
        || normalize_lookup_slug(&server.server_name) == normalize_lookup_slug(clean)
}

pub(crate) fn normalize_lookup_slug(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut last_sep = false;
    for ch in raw.trim().chars() {
        if ch.is_alphanumeric() {
            for lower in ch.to_lowercase() {
                out.push(lower);
            }
            last_sep = false;
        } else if !out.is_empty() && !last_sep {
            out.push('_');
            last_sep = true;
        }
    }
    if out.ends_with('_') {
        out.pop();
    }
    out
}

fn char_edit_distance(left: &[char], right: &[char]) -> usize {
    if left.is_empty() {
        return right.len();
    }
    if right.is_empty() {
        return left.len();
    }
    let mut prev: Vec<usize> = (0..=right.len()).collect();
    let mut curr = vec![0usize; right.len() + 1];

    for (i, &lch) in left.iter().enumerate() {
        curr[0] = i + 1;
        for (j, &rch) in right.iter().enumerate() {
            let cost = usize::from(lch != rch);
            curr[j + 1] = (prev[j + 1] + 1).min(curr[j] + 1).min(prev[j] + cost);
        }
        std::mem::swap(&mut prev, &mut curr);
    }
    prev[right.len()]
}

const fn fnv1a_64_bytes(mut hash: u64, bytes: &[u8]) -> u64 {
    let mut i = 0;
    while i < bytes.len() {
        hash ^= bytes[i] as u64;
        hash = hash.wrapping_mul(FNV1A_64_PRIME);
        i += 1;
    }
    hash
}

const fn fnv1a_64_str(hash: u64, text: &str) -> u64 {
    let h = fnv1a_64_bytes(hash, text.as_bytes());
    fnv1a_64_bytes(h, &[0xff])
}

const fn fnv1a_64_u64(hash: u64, val: u64) -> u64 {
    fnv1a_64_bytes(hash, &val.to_le_bytes())
}

fn fnv1a_64_json(mut hash: u64, val: &Value) -> u64 {
    match val {
        Value::Null => fnv1a_64_bytes(hash, &[0]),
        Value::Bool(b) => fnv1a_64_bytes(hash, &[1, u8::from(*b)]),
        Value::Number(n) => fnv1a_64_str(fnv1a_64_bytes(hash, &[2]), &n.to_string()),
        Value::String(s) => fnv1a_64_str(fnv1a_64_bytes(hash, &[3]), s),
        Value::Array(arr) => {
            hash = fnv1a_64_bytes(hash, &[4]);
            hash = fnv1a_64_u64(hash, arr.len() as u64);
            for item in arr {
                hash = fnv1a_64_json(hash, item);
            }
            hash
        }
        Value::Object(map) => {
            hash = fnv1a_64_bytes(hash, &[5]);
            hash = fnv1a_64_u64(hash, map.len() as u64);
            let mut keys: Vec<&String> = map.keys().collect();
            keys.sort();
            for key in keys {
                hash = fnv1a_64_str(hash, key);
                hash = fnv1a_64_json(hash, &map[key]);
            }
            hash
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rmcp::model::{MetaObject, ToolAnnotations as McpAnnotations};
    use serde_json::json;

    fn make_tool(name: &str, desc: &str, props: &Value) -> McpToolDefinition {
        let obj = props.as_object().cloned().unwrap_or_default();
        McpToolDefinition::new(name.to_string(), desc.to_string(), Arc::new(obj))
    }

    #[test]
    fn model_visibility_filter_excludes_ui_only_mcp_apps_tools() {
        let normal = make_tool("get_scene", "Inspect scene", &json!({ "type": "object" }));
        assert!(is_model_visible_tool(&normal));

        let mut app_only = make_tool("render_widget", "UI widget", &json!({ "type": "object" }));
        let mut meta = MetaObject::new();
        meta.insert("ui".to_string(), json!({ "visibility": ["app"] }));
        app_only = app_only.with_meta(meta);
        assert!(!is_model_visible_tool(&app_only));

        let mut both_visible = make_tool(
            "shared_widget",
            "Model and UI",
            &json!({ "type": "object" }),
        );
        let mut meta_both = MetaObject::new();
        meta_both.insert("ui".to_string(), json!({ "visibility": ["app", "model"] }));
        both_visible = both_visible.with_meta(meta_both);
        assert!(is_model_visible_tool(&both_visible));

        let mut top_level_app_only = make_tool(
            "panel_refresh",
            "Panel refresh",
            &json!({ "type": "object" }),
        );
        let mut meta_top = MetaObject::new();
        meta_top.insert("visibility".to_string(), json!(["app"]));
        top_level_app_only = top_level_app_only.with_meta(meta_top);
        assert!(!is_model_visible_tool(&top_level_app_only));
    }

    #[test]
    fn adaptive_plan_inlines_small_setups_and_defers_bulky_setups_while_keeping_pinned_servers() {
        let manager = McpClientManager::new();

        // 1. Small setup (3 tools <= 8, compact schema <= 16 KiB): 100% inline, 0 meta-tools.
        let small_srv = ServerCatalogEntry::from_raw_tools(
            "docs".to_string(),
            5_000,
            false,
            Weak::new(),
            vec![
                make_tool(
                    "resolve_id",
                    "Resolve library",
                    &json!({ "type": "object" }),
                ),
                make_tool("query_docs", "Query docs", &json!({ "type": "object" })),
            ],
        );
        let small_plan =
            assemble_catalog_plan(std::slice::from_ref(&small_srv), manager.clone(), None);
        assert_eq!(small_plan.inline_tools.len(), 2);
        assert_eq!(small_plan.inline_servers, vec![("docs".to_string(), 2)]);
        assert_eq!(
            small_plan.debug_summary().as_deref(),
            Some("inline=docs(2)")
        );
        assert!(small_plan.discovery_tools.is_none());
        assert_eq!(small_plan.deferred_servers, [] as [(String, usize); 0]);
        assert_eq!(small_plan.preamble_section, "");

        let empty_plan = assemble_catalog_plan(&[], manager.clone(), None);
        assert_eq!(empty_plan.debug_summary(), None);

        // 2. Bulky setup (2 pinned tools + 10 deferred tools = 12 > 8):
        // pinned server stays inline, bulky server moves to deferred `[MCP SERVERS]`.
        let mut pinned_srv = small_srv;
        pinned_srv.always_inline = true;

        let bulky_tools: Vec<McpToolDefinition> = (1..=10)
            .map(|idx| {
                make_tool(
                    &format!("scene_op_{idx}"),
                    "Scene operation",
                    &json!({ "type": "object", "properties": { "target": { "type": "string" } } }),
                )
            })
            .collect();
        let bulky_srv = ServerCatalogEntry::from_raw_tools(
            "blender".to_string(),
            5_000,
            false,
            Weak::new(),
            bulky_tools,
        );

        let adaptive_plan = assemble_catalog_plan(
            &[bulky_srv.clone(), pinned_srv.clone()],
            manager.clone(),
            None,
        );
        assert_eq!(adaptive_plan.inline_tools.len(), 2);
        assert_eq!(adaptive_plan.inline_servers, vec![("docs".to_string(), 2)]);
        assert!(adaptive_plan.discovery_tools.is_some());
        assert_eq!(
            adaptive_plan.deferred_servers,
            vec![("blender".to_string(), 10)]
        );
        assert_eq!(
            adaptive_plan.debug_summary().as_deref(),
            Some("inline=docs(2), deferred=blender(10)")
        );
        assert!(adaptive_plan.preamble_section.contains("[MCP SERVERS]"));
        assert!(
            adaptive_plan
                .preamble_section
                .contains("- blender (10 tools)")
        );
        assert!(!adaptive_plan.preamble_section.contains("- docs"));

        // Fingerprint is deterministic across identical inputs and changes when deferred count changes.
        let same_plan = assemble_catalog_plan(
            &[bulky_srv.clone(), pinned_srv.clone()],
            manager.clone(),
            None,
        );
        assert_eq!(adaptive_plan.fingerprint, same_plan.fingerprint);

        let mut expanded_bulky = bulky_srv;
        expanded_bulky.tools.pop();
        let changed_plan = assemble_catalog_plan(&[expanded_bulky, pinned_srv], manager, None);
        assert_ne!(adaptive_plan.fingerprint, changed_plan.fingerprint);
    }

    #[test]
    fn search_catalog_ranks_exact_prefix_property_and_description_with_pagination_and_unicode() {
        let mut ro_tool = make_tool(
            "get_scene_info",
            "Inspect active 3D scene hierarchy",
            &json!({
                "$schema": "https://json-schema.org/draft/2020-12/schema",
                "type": "object",
                "properties": {
                    "collection_filter": { "type": "string" }
                }
            }),
        );
        ro_tool.annotations = Some(McpAnnotations::new().read_only(true));

        let tools = vec![
            ro_tool,
            make_tool(
                "get_scene_materials",
                "List materials in the active scene",
                &json!({ "type": "object", "properties": {} }),
            ),
            make_tool(
                "apply_modifier",
                "Apply non-destructive mesh bevel modifier with 日本語 support",
                &json!({
                    "type": "object",
                    "properties": {
                        "bevel_segments": { "type": "integer" }
                    }
                }),
            ),
        ];

        let blender = ServerCatalogEntry::from_raw_tools(
            "GNOME Scene Studio".to_string(),
            5_000,
            false,
            Weak::new(),
            tools,
        );
        let docs = ServerCatalogEntry::from_raw_tools(
            "docs".to_string(),
            5_000,
            true,
            Weak::new(),
            vec![make_tool("query_docs", "Search reference docs", &json!({}))],
        );
        let snapshot = vec![blender, docs];

        // Exact name beats prefix match.
        let exact_page = search_catalog(
            &snapshot,
            &McpSearchQuery {
                server: None,
                query: Some("get_scene_info".to_string()),
                limit: Some(5),
                offset: Some(0),
            },
        );
        assert_eq!(exact_page.items[0].tool, "get_scene_info");
        assert!(exact_page.items[0].read_only);
        assert!(exact_page.items[0].input_schema.get("$schema").is_none());

        // Normalized server slug filter + property/Unicode description matching.
        let prop_page = search_catalog(
            &snapshot,
            &McpSearchQuery {
                server: Some("gnome-scene-studio".to_string()),
                query: Some("bevel_segments 日本語".to_string()),
                limit: Some(5),
                offset: Some(0),
            },
        );
        assert_eq!(prop_page.total, 1);
        assert_eq!(prop_page.items[0].tool, "apply_modifier");

        // Inline servers are also searchable (zero false negatives) and pagination updates `remaining`.
        let browse_p1 = search_catalog(
            &snapshot,
            &McpSearchQuery {
                server: None,
                query: None,
                limit: Some(2),
                offset: Some(0),
            },
        );
        assert_eq!(browse_p1.total, 4);
        assert_eq!(browse_p1.items.len(), 2);
        assert_eq!(browse_p1.remaining, 2);

        let browse_p2 = search_catalog(
            &snapshot,
            &McpSearchQuery {
                server: None,
                query: None,
                limit: Some(2),
                offset: Some(2),
            },
        );
        assert_eq!(browse_p2.items.len(), 2);
        assert_eq!(browse_p2.remaining, 0);
    }

    #[test]
    fn resolve_tool_strips_redundant_server_prefix_and_suggests_closest_on_typos() {
        let entry = ServerCatalogEntry::from_raw_tools(
            "blender".to_string(),
            5_000,
            false,
            Weak::new(),
            vec![
                make_tool("get_scene_info", "Scene info", &json!({})),
                make_tool("get_object_info", "Object info", &json!({})),
                make_tool("execute_blender_code", "Run python", &json!({})),
                make_tool("delete_material", "Delete material", &json!({})),
            ],
        );

        assert_eq!(
            resolve_tool_on_server(&entry, "get_scene_info").map(|t| t.mcp_tool.name.as_ref()),
            Some("get_scene_info")
        );
        assert_eq!(
            resolve_tool_on_server(&entry, "blender__get_scene_info")
                .map(|t| t.mcp_tool.name.as_ref()),
            Some("get_scene_info")
        );

        assert!(resolve_tool_on_server(&entry, "get_scne_info").is_none());
        let suggestions = suggest_closest_tools(&entry, "get_scne_info", 3);
        assert_ne!(suggestions, [] as [String; 0]);
        assert_eq!(suggestions[0], "get_scene_info");
    }

    #[test]
    fn search_catalog_enforces_word_boundaries_stemming_and_multi_concept_coverage() {
        let tools = vec![
            make_tool(
                "item_activate",
                "Activate or open an installed catalog entry in a dedicated pane or directory.",
                &json!({
                    "type": "object",
                    "properties": {
                        "target": { "type": "string" },
                        "new_pane": { "type": ["boolean", "null"] }
                    },
                    "required": ["target"]
                }),
            ),
            make_tool(
                "pane_inspect",
                "Inspect geometry of an active pane by numeric identifier.",
                &json!({
                    "type": "object",
                    "properties": {
                        "pane_id": { "type": "integer", "format": "uint64", "minimum": 0 }
                    },
                    "required": ["pane_id"]
                }),
            ),
            make_tool(
                "profile_set_mode",
                "Switch background PowerProfilesService profile without opening dialogs.",
                &json!({
                    "type": "object",
                    "properties": {
                        "profile": { "type": "string" }
                    },
                    "required": ["profile"]
                }),
            ),
            make_tool(
                "adapter_status",
                "Inspect StorageManager link profiles and active connection status.",
                &json!({ "type": "object", "properties": {} }),
            ),
        ];

        let suite = ServerCatalogEntry::from_raw_tools(
            "Workspace Suite".to_string(),
            5_000,
            false,
            Weak::new(),
            tools,
        );

        // `"files"` must NOT false-match `"PowerProfilesService"` or `"profiles"`,
        // and `"manager"` must NOT false-match `"StorageManager"`.
        let noise_check = search_catalog(
            std::slice::from_ref(&suite),
            &McpSearchQuery {
                server: Some("Workspace Suite".to_string()),
                query: Some("files manager".to_string()),
                limit: Some(8),
                offset: Some(0),
            },
        );
        assert_eq!(noise_check.total, 0);

        // Multi-token inflection query (`"entries opening panes directories"`) matches stems
        // (`entry`, `open`, `pane`, `directory`) and ranks the 4-concept tool above the 1-concept tool.
        let ranked = search_catalog(
            std::slice::from_ref(&suite),
            &McpSearchQuery {
                server: Some("Workspace Suite".to_string()),
                query: Some("entries opening panes directories".to_string()),
                limit: Some(8),
                offset: Some(0),
            },
        );
        assert_eq!(ranked.items[0].tool, "item_activate");
        // Optional nullable property is compacted in discovery output.
        assert_eq!(
            ranked.items[0].input_schema["properties"]["new_pane"]["type"],
            "boolean"
        );

        // Deferred preamble advertises sorted tool namespace prefixes.
        let extra_tools: Vec<McpToolDefinition> = (1..=9)
            .map(|i| {
                let prefix = if i % 2 == 0 { "catalog" } else { "panel" };
                make_tool(&format!("{prefix}_action_{i}"), "Action", &json!({}))
            })
            .collect();
        let deferred_srv = ServerCatalogEntry::from_raw_tools(
            "Workspace Suite".to_string(),
            5_000,
            false,
            Weak::new(),
            extra_tools,
        );
        let plan = assemble_catalog_plan(
            std::slice::from_ref(&deferred_srv),
            McpClientManager::new(),
            None,
        );
        assert!(
            plan.preamble_section
                .contains("- Workspace Suite (9 tools) — prefixes: catalog, panel"),
            "unexpected preamble: {}",
            plan.preamble_section
        );
    }
}
