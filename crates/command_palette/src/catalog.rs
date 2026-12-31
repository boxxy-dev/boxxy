//! Canonical Command Palette catalog: 44 of the 55 `ShortcutId` actions with live chords,
//! all 13 Preferences deep-links (`pref.*`), bookmarks (`bookmark.*`), past conversations, and meta/diagnostics.

use boxxy_keybindings::Chord;

/// Action name registered on `AppWindow` to open `Preferences` at a specific category page.
pub const OPEN_PREFERENCES_PAGE_ACTION: &str = "win.open-preferences-page";

/// Runs the bookmark named by the parameter.
pub const EXECUTE_BOOKMARK_ACTION: &str = "win.execute-bookmark";

/// Goes on with the conversation named by the parameter.
pub const OPEN_CONVERSATION_ACTION: &str = "win.open-conversation";

/// Metadata for one of the 13 top-level categories in `Preferences`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PreferencesCategorySpec {
    pub page_name: &'static str,
    pub subtitle_id: &'static str,
    pub title: &'static str,
    pub keywords: &'static [&'static str],
}

/// Canonical 13 main categories of `Preferences`, ordered identically to the Preferences sidebar.
pub const PREFERENCES_CATEGORIES: [PreferencesCategorySpec; 13] = [
    PreferencesCategorySpec {
        page_name: "appearance",
        subtitle_id: "pref.terminal",
        title: "Terminal",
        keywords: &[
            "preferences",
            "settings",
            "appearance",
            "font",
            "cursor",
            "opacity",
            "frosted glass",
            "padding",
            "layout",
            "previews",
            "smart tab naming",
            "hide_headerbar",
        ],
    },
    PreferencesCategorySpec {
        page_name: "themes",
        subtitle_id: "pref.themes",
        title: "Themes",
        keywords: &[
            "preferences",
            "settings",
            "app themes",
            "dark mode",
            "light mode",
            "accent color",
            "community themes",
            "color scheme",
        ],
    },
    PreferencesCategorySpec {
        page_name: "shaders",
        subtitle_id: "pref.shaders",
        title: "Shaders",
        keywords: &[
            "preferences",
            "settings",
            "shaders",
            "glsl",
            "wgsl",
            "gpu",
            "crt",
            "scanlines",
            "bloom",
            "cursor trail",
            "cursor blaze",
            "aurora",
            "starfield",
            "shadertoy",
            "ghostty",
        ],
    },
    PreferencesCategorySpec {
        page_name: "apis",
        subtitle_id: "pref.apis",
        title: "APIs & Subscriptions",
        keywords: &[
            "preferences",
            "settings",
            "apis",
            "api keys",
            "subscription",
            "subscriptions",
            "oauth",
            "chatgpt",
            "codex",
            "sign in",
            "account",
            "llm",
            "providers",
            "openai",
            "anthropic",
            "claude",
            "gemini",
            "deepseek",
            "openrouter",
            "opencode",
            "moonshot",
            "kimi",
            "xai",
            "grok",
            "mistral",
            "groq",
            "ollama",
            "tavily",
            "endpoints",
            "web search",
        ],
    },
    PreferencesCategorySpec {
        page_name: "characters",
        subtitle_id: "pref.characters",
        title: "Characters",
        keywords: &[
            "preferences",
            "settings",
            "agents",
            "personas",
            "avatar",
            "profile",
            "user name",
        ],
    },
    PreferencesCategorySpec {
        page_name: "integrations",
        subtitle_id: "pref.desktop-integrations",
        title: "Desktop Integrations",
        keywords: &[
            "preferences",
            "settings",
            "gnome",
            "cosmic",
            "nautilus",
            "files",
            "extension",
        ],
    },
    PreferencesCategorySpec {
        page_name: "mcp",
        subtitle_id: "pref.mcp",
        title: "MCP",
        keywords: &[
            "preferences",
            "settings",
            "model context protocol",
            "mcp servers",
            "external tools",
        ],
    },
    PreferencesCategorySpec {
        page_name: "skills",
        subtitle_id: "pref.skills",
        title: "Skills",
        keywords: &[
            "preferences",
            "settings",
            "agent skills",
            "self dev",
            "prompts",
        ],
    },
    PreferencesCategorySpec {
        page_name: "claw_ui",
        subtitle_id: "pref.claw-ui",
        title: "Claw UI & Sounds",
        keywords: &[
            "preferences",
            "settings",
            "overlay",
            "drawer",
            "sounds",
            "audio",
            "notifications",
            "tips",
            "currency",
            "font scale",
        ],
    },
    PreferencesCategorySpec {
        page_name: "toolbox",
        subtitle_id: "pref.toolbox",
        title: "Toolbox & Permissions",
        keywords: &[
            "preferences",
            "settings",
            "vibe mode",
            "trusted locations",
            "permissions",
            "approvals",
            "roundtable",
        ],
    },
    PreferencesCategorySpec {
        page_name: "shortcuts",
        subtitle_id: "pref.shortcuts",
        title: "Shortcuts",
        keywords: &[
            "preferences",
            "settings",
            "keyboard shortcuts",
            "keybindings",
            "hotkeys",
            "accelerators",
        ],
    },
    PreferencesCategorySpec {
        page_name: "advanced",
        subtitle_id: "pref.advanced",
        title: "Advanced",
        keywords: &[
            "preferences",
            "settings",
            "shell",
            "background processes",
            "persistence",
            "dreams",
            "memory",
            "telemetry",
        ],
    },
    PreferencesCategorySpec {
        page_name: "about",
        subtitle_id: "pref.about",
        title: "About",
        keywords: &[
            "preferences",
            "settings",
            "version",
            "commit",
            "license",
            "website",
            "credits",
            "news",
            "broadcasts",
        ],
    },
];

/// Semantic category of an item in [`crate::CommandPaletteState`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum CommandKind {
    /// Standard window, terminal, or application command (`win.*` / `app.*`).
    #[default]
    Action,
    /// Top-level Preferences category (`pref.*` subtitle).
    PreferencesCategory,
    /// User-defined script bookmark (`bookmark.*` subtitle).
    Bookmark,
    /// A past conversation.
    Conversation,
}

/// A single actionable item registered in [`crate::CommandPaletteState`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandItem {
    pub title: String,
    pub subtitle: Option<String>,
    pub action: String,
    pub parameter: Option<String>,
    pub shortcut: Option<Chord>,
    pub keywords: Vec<String>,
    pub kind: CommandKind,
}

impl CommandItem {
    /// Creates a standard command entry targeting `action` (e.g. `"win.new-tab"`).
    #[must_use]
    pub fn action(title: impl Into<String>, action: impl Into<String>) -> Self {
        Self {
            title: title.into(),
            subtitle: None,
            action: action.into(),
            parameter: None,
            shortcut: None,
            keywords: Vec::new(),
            kind: CommandKind::Action,
        }
    }

    /// Creates an entry that opens `Preferences` directly on `spec.page_name`.
    #[must_use]
    pub fn preferences_category(spec: PreferencesCategorySpec) -> Self {
        Self {
            title: spec.title.to_string(),
            subtitle: Some(spec.subtitle_id.to_string()),
            action: OPEN_PREFERENCES_PAGE_ACTION.to_string(),
            parameter: Some(spec.page_name.to_string()),
            shortcut: None,
            keywords: spec.keywords.iter().map(|&k| k.to_string()).collect(),
            kind: CommandKind::PreferencesCategory,
        }
    }

    /// Creates a dynamic bookmark entry whose `parameter` tells the host which one to run.
    #[must_use]
    pub fn bookmark(
        name: impl AsRef<str>,
        filename: impl Into<String>,
        parameter: impl Into<String>,
    ) -> Self {
        let name_ref = name.as_ref();
        let filename_owned = filename.into();
        let slug = slugify_id(name_ref)
            .or_else(|| slugify_id(&filename_owned))
            .unwrap_or_else(|| "script".to_string());
        Self {
            title: format!("Bookmark: {name_ref}"),
            subtitle: Some(format!("bookmark.{slug}")),
            action: EXECUTE_BOOKMARK_ACTION.to_string(),
            parameter: Some(parameter.into()),
            shortcut: None,
            keywords: vec!["bookmark".to_string(), "script".to_string(), filename_owned],
            kind: CommandKind::Bookmark,
        }
    }

    /// Creates an entry that goes on with a past conversation. `details` says whose it is.
    #[must_use]
    pub fn conversation(
        title: impl AsRef<str>,
        details: impl Into<String>,
        session_id: impl Into<String>,
    ) -> Self {
        Self {
            title: format!("Conversation: {}", title.as_ref()),
            subtitle: Some(details.into()),
            action: OPEN_CONVERSATION_ACTION.to_string(),
            parameter: Some(session_id.into()),
            shortcut: None,
            keywords: ["conversation", "history", "resume"]
                .map(String::from)
                .into(),
            kind: CommandKind::Conversation,
        }
    }

    #[must_use]
    pub fn with_shortcut(mut self, shortcut: Chord) -> Self {
        self.shortcut = Some(shortcut);
        self
    }

    #[must_use]
    pub fn with_subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    #[must_use]
    pub fn with_parameter(mut self, parameter: impl Into<String>) -> Self {
        self.parameter = Some(parameter.into());
        self
    }

    #[must_use]
    pub fn with_keywords<I, S>(mut self, keywords: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.keywords = keywords.into_iter().map(Into::into).collect();
        self
    }

    /// Identifies the item's row, whatever its position in the results.
    #[must_use]
    pub fn row_key(&self) -> String {
        let parameter = self.parameter.as_deref().unwrap_or_default();
        format!("cmd-palette-row-{}-{parameter}", self.action)
    }

    /// Subtitle displayed beneath the row title.
    #[must_use]
    pub fn display_subtitle(&self) -> &str {
        self.subtitle.as_deref().unwrap_or(&self.action)
    }
}

fn slugify_id(input: &str) -> Option<String> {
    let stem = input
        .strip_suffix(".sh")
        .or_else(|| input.strip_suffix(".py"))
        .unwrap_or(input);
    let mut slug = String::with_capacity(stem.len());
    let mut prev_dash = false;
    for ch in stem.chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
            prev_dash = false;
        } else if !slug.is_empty() && !prev_dash {
            slug.push('-');
            prev_dash = true;
        }
    }
    if slug.ends_with('-') {
        slug.pop();
    }
    (!slug.is_empty()).then_some(slug)
}

fn cmd_for_id(
    km: &boxxy_keybindings::CompiledKeymap,
    id: boxxy_keybindings::ShortcutId,
    title_override: Option<&str>,
) -> CommandItem {
    let spec = boxxy_keybindings::spec_for(id);
    let mut item = CommandItem::action(title_override.unwrap_or(spec.title), spec.action_name)
        .with_keywords(spec.keywords.iter().copied());
    if let Some(&chord) = km.chords_for(id).first() {
        item = item.with_shortcut(chord);
    }
    item
}

/// Builds the complete static command catalog (core actions + 13 Preferences categories + meta).
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn builtin_commands() -> Vec<CommandItem> {
    use boxxy_keybindings::ShortcutId as Id;

    let km = boxxy_keybindings::keymap();
    let mut items = Vec::with_capacity(64);

    // ── Window & Tabs ────────────────────────────────────────────────────────
    items.push(cmd_for_id(&km, Id::NewWindow, None));
    items.push(cmd_for_id(&km, Id::NewTab, None));
    items.push(cmd_for_id(&km, Id::CloseTab, None));
    items.push(cmd_for_id(&km, Id::TabOverview, None));
    items.push(cmd_for_id(
        &km,
        Id::ToggleHeaderBar,
        Some("Toggle Header Bar"),
    ));
    items.push(cmd_for_id(&km, Id::NextTab, None));
    items.push(cmd_for_id(&km, Id::PrevTab, None));
    items.push(cmd_for_id(
        &km,
        Id::DetachedSessions,
        Some("Detached Shells"),
    ));
    items.push(
        CommandItem::action("Open in Files", "win.open-in-files").with_keywords([
            "file manager",
            "folder",
            "directory",
            "nautilus",
        ]),
    );

    // ── Terminal, Clipboard & Zoom ───────────────────────────────────────────
    items.push(cmd_for_id(&km, Id::Copy, None));
    items.push(cmd_for_id(&km, Id::Paste, None));
    items.push(cmd_for_id(&km, Id::SelectAll, None));
    items.push(cmd_for_id(&km, Id::CopyLastOutput, None));
    items.push(cmd_for_id(&km, Id::Search, Some("Search in Terminal")));
    items.push(cmd_for_id(&km, Id::ToggleViMode, None));
    items.push(cmd_for_id(&km, Id::PrevPrompt, None));
    items.push(cmd_for_id(&km, Id::NextPrompt, None));
    items.push(cmd_for_id(&km, Id::OpenScrollback, None));
    items.push(cmd_for_id(&km, Id::ClearScrollback, None));
    items.push(cmd_for_id(&km, Id::ResetTerminal, None));
    items.push(cmd_for_id(&km, Id::ZoomIn, None));
    items.push(cmd_for_id(&km, Id::ZoomOut, None));
    items.push(cmd_for_id(&km, Id::ResetZoom, None));

    // ── Split Panes ──────────────────────────────────────────────────────────
    items.push(cmd_for_id(&km, Id::SplitRight, None));
    items.push(cmd_for_id(&km, Id::SplitDown, None));
    items.push(cmd_for_id(&km, Id::ClosePane, None));
    items.push(cmd_for_id(&km, Id::ToggleMaximizePane, None));
    items.push(cmd_for_id(&km, Id::EqualizeSplits, None));
    items.push(cmd_for_id(&km, Id::FocusLeft, Some("Focus Pane Left")));
    items.push(cmd_for_id(&km, Id::FocusRight, Some("Focus Pane Right")));
    items.push(cmd_for_id(&km, Id::FocusUp, Some("Focus Pane Up")));
    items.push(cmd_for_id(&km, Id::FocusDown, Some("Focus Pane Down")));
    items.push(cmd_for_id(&km, Id::SwapLeft, Some("Swap Pane Left")));
    items.push(cmd_for_id(&km, Id::SwapRight, Some("Swap Pane Right")));
    items.push(cmd_for_id(&km, Id::SwapUp, Some("Swap Pane Up")));
    items.push(cmd_for_id(&km, Id::SwapDown, Some("Swap Pane Down")));

    // ── Sidebar, Claw, Bookmarks & Models ────────────────────────────────────
    items.push(cmd_for_id(&km, Id::ToggleSidebar, None));
    items.push(cmd_for_id(&km, Id::AskClaw, None));
    items.push(cmd_for_id(&km, Id::ClawBtw, None));
    items.push(CommandItem::action("Claw Sidebar", "win.claw").with_keywords(["agent", "logs"]));
    items.push(cmd_for_id(
        &km,
        Id::ToggleClawCodeBlocks,
        Some("Toggle Claw Code & Diff Blocks"),
    ));
    items.push(cmd_for_id(&km, Id::History, None));
    items.push(cmd_for_id(&km, Id::Bookmarks, None));
    items.push(cmd_for_id(&km, Id::ModelSelection, None));
    items.push(cmd_for_id(&km, Id::BoxxyStore, None));
    items.push(
        CommandItem::action("Terminal Colors", "win.terminal-colors").with_keywords([
            "palette",
            "ansi",
            "color scheme",
        ]),
    );
    items.push(
        CommandItem::action("Toggle Terminal Shaders", "win.toggle-shaders").with_keywords([
            "glsl",
            "wgsl",
            "gpu",
            "crt",
            "bloom",
            "cursor trail",
        ]),
    );
    items.push(
        CommandItem::action("Reload Custom Shaders", "win.reload-shaders").with_keywords([
            "glsl",
            "wgsl",
            "hot reload",
            "recompile",
        ]),
    );

    // ── Preferences & All 13 Main Preferences Categories ─────────────────────
    items.push(cmd_for_id(&km, Id::Preferences, None));
    for spec in PREFERENCES_CATEGORIES {
        items.push(CommandItem::preferences_category(spec));
    }

    // ── Meta & Diagnostics ───────────────────────────────────────────────────
    items.push(
        CommandItem::action("Welcome Screen", "win.welcome").with_keywords([
            "first boot",
            "first run",
            "welcome",
            "onboarding",
            "intro",
            "video",
            "tour",
        ]),
    );
    items.push(
        CommandItem::action("What's New", "win.whats-new").with_keywords([
            "changelog",
            "release notes",
            "updates",
        ]),
    );
    items.push(
        CommandItem::action("Boxxy News", "win.boxxy-news").with_keywords([
            "broadcasts",
            "announcements",
            "news",
            "updates",
        ]),
    );
    items.push(
        CommandItem::action("Check for Asset Updates", "win.asset-updates").with_keywords([
            "updates",
            "assets",
            "characters",
            "store",
            "gnome",
            "mcp",
            "extension",
            "companion",
            "plugins",
        ]),
    );

    items
}
