/// Exhaustive allowlist of default built-in Boxxy tools (strictly sorted alphabetically).
///
/// Any tool not in this list (e.g. user-configured MCP tools) is grouped under
/// [`EXTERNAL_MCP_TOOL_NAME`] so private MCP server names never leak into telemetry.
pub const BUILTIN_BOXXY_TOOLS: &[&str] = &[
    "abort_agent_task",
    "acquire_lock",
    "activate_skill",
    "await_tasks",
    "cancel_task",
    "close_agent",
    "delegate_task",
    "delegate_task_async",
    "file_delete",
    "file_read",
    "file_write",
    "generate_image",
    "get_clipboard",
    "get_system_info",
    "glob_search",
    "grep_search",
    "http_fetch",
    "invite_character",
    "kill_process",
    "list_active_agents",
    "list_directory",
    "list_my_tasks",
    "list_processes",
    "memory_delete",
    "memory_store",
    "native_web_search",
    "orchestrate_agent",
    "prepare_character_assets",
    "publish_custom_event",
    "read_pane_buffer",
    "read_scrollback_page",
    "release_lock",
    "replace_in_file",
    "request_assistance",
    "restore_background_shell",
    "run_background_command",
    "schedule_task",
    "search_conversations",
    "search_mcp_tools",
    "send_command_to_pane",
    "send_keystrokes_to_pane",
    "set_agent_state",
    "set_clipboard",
    "set_global_intent",
    "spawn_agent",
    "stop_command",
    "subscribe_to_pane",
    "summon_headless_worker",
    "sys_shell_exec",
    "terminal_exec",
    "web_search",
];

/// Canonical display names of all 18 built-in Boxxy model providers.
pub const BUILTIN_PROVIDERS: &[&str] = &[
    "ChatGPT",
    "GitHub Copilot",
    "Gemini",
    "Ollama",
    "llama.cpp",
    "Anthropic",
    "OpenAI",
    "OpenRouter",
    "DeepSeek",
    "Moonshot",
    "xAI",
    "Z.ai",
    "Z.ai Coding Plan",
    "Mistral",
    "MiniMax",
    "Groq",
    "OpenCode Zen",
    "OpenCode Go",
];

pub const EXTERNAL_MCP_TOOL_NAME: &str = "external_mcp_tool";
pub const CUSTOM_ENDPOINT_PROVIDER_NAME: &str = "Custom Endpoints";
/// Privacy placeholder used in place of local `Ollama` / `llama.cpp` or user-defined `Custom Endpoints` model IDs.
pub const REDACTED_MODEL_NAME: &str = "redacted";

const MAX_ATTR_LEN: usize = 128;

pub(crate) fn sanitize_attr_text(raw: &str) -> String {
    raw.chars()
        .filter(|c| !matches!(c, '<' | '>' | '\\' | '\0' | '\r' | '\n'))
        .collect::<String>()
        .trim()
        .chars()
        .take(MAX_ATTR_LEN)
        .collect()
}

/// Normalizes a tool name to either a known built-in Boxxy tool or `"external_mcp_tool"`.
#[must_use]
pub fn normalize_tool_name(tool_name: &str) -> &'static str {
    let trimmed = tool_name.trim();
    BUILTIN_BOXXY_TOOLS
        .binary_search(&trimmed)
        .map_or(EXTERNAL_MCP_TOOL_NAME, |idx| BUILTIN_BOXXY_TOOLS[idx])
}

/// Normalizes a model provider name to one of the 18 built-in providers or `"Custom Endpoints"`,
/// ensuring user-defined custom endpoint names never leak into telemetry.
#[must_use]
pub fn normalize_provider_name(provider: &str) -> &'static str {
    match provider.trim().to_ascii_lowercase().as_str() {
        "chatgpt" | "chatgpt (codex)" | "codex" => "ChatGPT",
        "github copilot" | "github-copilot" | "github_copilot" | "copilot" => "GitHub Copilot",
        "gemini" | "google" => "Gemini",
        "ollama" => "Ollama",
        "llama.cpp" | "llamacpp" | "llama-cpp" | "llama_cpp" => "llama.cpp",
        "anthropic" => "Anthropic",
        "openai" => "OpenAI",
        "openrouter" => "OpenRouter",
        "deepseek" => "DeepSeek",
        "moonshot" => "Moonshot",
        "xai" => "xAI",
        "z.ai" | "zai" => "Z.ai",
        "z.ai coding plan" | "zai coding plan" | "zai-coding" | "zai_coding" => "Z.ai Coding Plan",
        "mistral" => "Mistral",
        "minimax" => "MiniMax",
        "groq" => "Groq",
        "opencode zen" | "opencode-zen" | "opencode_zen" | "opencode" => "OpenCode Zen",
        "opencode go" | "opencode-go" | "opencode_go" => "OpenCode Go",
        _ => CUSTOM_ENDPOINT_PROVIDER_NAME,
    }
}

/// Enforces client-side model-name privacy:
/// - Redacts model names for `"Ollama"`, `"llama.cpp"`, and `"Custom Endpoints"` so private local
///   tags, GGUF filenames, or fine-tuned model paths never leave the user's machine.
/// - Sanitizes and length-bounds public catalog model IDs.
#[must_use]
pub fn normalize_model_name(normalized_provider: &str, raw_model: &str) -> String {
    if matches!(
        normalized_provider,
        "Ollama" | "llama.cpp" | CUSTOM_ENDPOINT_PROVIDER_NAME
    ) {
        return REDACTED_MODEL_NAME.to_string();
    }
    let clean = sanitize_attr_text(raw_model);
    if clean.is_empty() {
        "unknown".to_string()
    } else {
        clean
    }
}

/// Normalizes an OS name string from `/etc/os-release` or `sysinfo`, stripping quotes
/// and unifying known distro aliases. A bare `linux` names no distro, so it counts as unknown.
#[must_use]
pub fn normalize_os(raw: &str) -> String {
    let cleaned = sanitize_attr_text(raw.trim().trim_matches(['"', '\'']));
    if cleaned.is_empty()
        || cleaned.eq_ignore_ascii_case("gnome")
        || cleaned.eq_ignore_ascii_case("linux")
    {
        "Unknown".to_string()
    } else if cleaned.eq_ignore_ascii_case("cachyos") {
        "CachyOS Linux".to_string()
    } else {
        cleaned
    }
}

/// Normalizes a shell path (e.g. `/usr/bin/zsh`, `/run/current-system/sw/bin/fish`) to its binary basename.
#[must_use]
pub fn normalize_shell(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches(['"', '\'']).trim();
    let base = trimmed.rsplit('/').next().unwrap_or(trimmed).trim();
    let clean = sanitize_attr_text(base);
    if clean.is_empty() {
        "unknown".to_string()
    } else {
        clean
    }
}

/// Normalizes `XDG_CURRENT_DESKTOP` (e.g. `ubuntu:GNOME`, `zorin:GNOME`, `X-Cinnamon`, `sway:wlroots`).
#[must_use]
pub fn normalize_desktop(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches(['"', '\'']).trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("unknown") {
        return "unknown".to_string();
    }
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("gnome") {
        "GNOME".to_string()
    } else if lower.contains("kde") || lower.contains("plasma") {
        "KDE".to_string()
    } else if lower.contains("cosmic") {
        "COSMIC".to_string()
    } else if lower.contains("hyprland") {
        "Hyprland".to_string()
    } else if lower.contains("cinnamon") {
        "Cinnamon".to_string()
    } else if lower.contains("sway") {
        "Sway".to_string()
    } else if lower.contains("xfce") {
        "XFCE".to_string()
    } else if lower.contains("mate") {
        "MATE".to_string()
    } else if lower.contains("lxqt") {
        "LXQt".to_string()
    } else if lower.contains("budgie") {
        "Budgie".to_string()
    } else if lower.contains("niri") {
        "Niri".to_string()
    } else if lower.contains("labwc") {
        "Labwc".to_string()
    } else if lower.contains("river") {
        "River".to_string()
    } else if lower == "i3" || lower.starts_with("i3:") || lower.ends_with(":i3") {
        "i3".to_string()
    } else {
        let primary = trimmed
            .split(':')
            .find(|s| !s.trim().is_empty())
            .unwrap_or(trimmed);
        let clean = sanitize_attr_text(primary);
        if clean.is_empty() {
            "unknown".to_string()
        } else {
            clean
        }
    }
}

/// Normalizes installation package type strictly into `"flatpak"`, `"distro"`, or `"native"`.
#[must_use]
pub fn normalize_pkg_type(raw: &str) -> &'static str {
    match raw
        .trim()
        .trim_matches(['"', '\''])
        .to_ascii_lowercase()
        .as_str()
    {
        "flatpak" => "flatpak",
        "distro" | "distro packaged" | "distro-packaged" | "distro_packaged" | "system"
        | "system-package" | "nix" | "aur" | "rpm" | "deb" => "distro",
        _ => "native",
    }
}

/// The part of the theme an `app.launch` attribute describes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ThemeAttr {
    Style,
    Source,
    Mode,
}

impl ThemeAttr {
    pub(crate) const ALL: [Self; 3] = [Self::Style, Self::Source, Self::Mode];

    pub(crate) const fn key(self) -> &'static str {
        match self {
            Self::Style => "theme_style",
            Self::Source => "theme_source",
            Self::Mode => "theme_mode",
        }
    }

    const fn allowed(self) -> &'static [&'static str] {
        match self {
            Self::Style => &["tactile", "soft", "glass"],
            Self::Source => &["boxxy", "store", "custom"],
            Self::Mode => &["dark", "light"],
        }
    }

    /// `raw` if it is a known value. Anything else could be the name of a user's theme, so it is
    /// left out.
    pub(crate) fn normalize(self, raw: &str) -> Option<&'static str> {
        self.allowed().iter().copied().find(|value| *value == raw)
    }
}
