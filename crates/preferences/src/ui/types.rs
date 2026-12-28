//! Core category, subpage, host signal, and MVU action types for the 13-category
//! Rune Preferences dialog.

use crate::integrations::{Integration, IntegrationJob};
use crate::ui::font_chooser::FontChooserAction;
use crate::ui::mcp_editor::McpServerDraft;
use crate::ui::pages_characters::{CharacterAction, CharacterJob};
use crate::ui::pages_shaders::ShaderAction;
use crate::ui::shortcut_recorder::ShortcutAction;
use boxxy_keybindings::ShortcutId;
use boxxy_settings::{
    Currency, CursorShape, ImagePreviewTrigger, InterfaceStyle, PaneMoveHandleMode,
};

/// Canonical 13 top-level categories in `Preferences`, aligned 1-to-1 with Command Palette `pref.*`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum PreferencesCategory {
    #[default]
    Terminal,
    Themes,
    Shaders,
    Apis,
    Characters,
    DesktopIntegrations,
    Mcp,
    Skills,
    ClawUi,
    Toolbox,
    Shortcuts,
    Advanced,
    About,
}

impl PreferencesCategory {
    pub const ALL: [Self; 13] = [
        Self::Terminal,
        Self::Themes,
        Self::Shaders,
        Self::Apis,
        Self::Characters,
        Self::DesktopIntegrations,
        Self::Mcp,
        Self::Skills,
        Self::ClawUi,
        Self::Toolbox,
        Self::Shortcuts,
        Self::Advanced,
        Self::About,
    ];

    #[must_use]
    pub const fn page_name(self) -> &'static str {
        match self {
            Self::Terminal => "appearance",
            Self::Themes => "themes",
            Self::Shaders => "shaders",
            Self::Apis => "apis",
            Self::Characters => "characters",
            Self::DesktopIntegrations => "integrations",
            Self::Mcp => "mcp",
            Self::Skills => "skills",
            Self::ClawUi => "claw_ui",
            Self::Toolbox => "toolbox",
            Self::Shortcuts => "shortcuts",
            Self::Advanced => "advanced",
            Self::About => "about",
        }
    }

    #[must_use]
    pub fn from_page_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|c| c.page_name() == name)
    }

    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Terminal => "Terminal",
            Self::Themes => "Themes",
            Self::Shaders => "Shaders",
            Self::Apis => "APIs & Subscriptions",
            Self::Characters => "Characters",
            Self::DesktopIntegrations => "Desktop Integrations",
            Self::Mcp => "MCP",
            Self::Skills => "Skills",
            Self::ClawUi => "Claw UI & Sounds",
            Self::Toolbox => "Toolbox & Permissions",
            Self::Shortcuts => "Shortcuts",
            Self::Advanced => "Advanced",
            Self::About => "About",
        }
    }
}

/// Active inline subpage inside a Preferences category.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum PreferencesSubpage {
    #[default]
    None,
    AddProvider,
    CustomEndpointEditor,
    McpEditor {
        index: Option<usize>,
    },
    ShortcutCapture {
        id: ShortcutId,
    },
    /// The settings of one effect.
    Shader {
        id: String,
    },
}

/// Out-of-band host window signal emitted by Preferences buttons (e.g. `Boxxy Store`, folders, daemon).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreferencesHostSignal {
    OpenModelSelection,
    OpenStore,
    OpenStoreThemes,
    OpenStoreSkills,
    OpenThemesFolder,
    /// Close Preferences and show the palettes in the sidebar.
    OpenTerminalColors,
    OpenShadersFolder,
    OpenCharactersFolder,
    OpenSkillsFolder,
    OpenBlacklist,
    /// Pick a folder for [`PreferencesAction::AddVibeTrustedDir`].
    BrowseVibeFolder,
    OpenKeybindingsToml,
    RestartAgent,
    OpenUrl(&'static str),
    CheckAssetUpdates,
    RunIntegration {
        integration: Integration,
        job: IntegrationJob,
    },
    SyncNautilusExtension(bool),
    ResetCharactersToDefaults,
    Characters(CharacterJob),
    /// The font chooser opened and waits for `PreferencesUiState::font_chooser`'s families.
    LoadFonts,
    BrowseBackgroundImage,
    RemoveCommunityTheme {
        slug: String,
    },
    OpenConfigFolder,
    /// Delete the config folder and start over.
    ResetEverything,
}

/// Pending community theme removal confirmation modal payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PendingThemeRemoval {
    pub slug: String,
    pub name: String,
    pub was_dark: bool,
}

impl PreferencesAction {
    /// Whether this is a step of something that is not finished, which is not worth a disk write.
    #[must_use]
    pub const fn is_preview(&self) -> bool {
        if let Self::Characters(action) = self {
            return action.is_preview();
        }
        matches!(
            self,
            Self::PreviewOpacityPct(_)
                | Self::PreviewCursorColor(_)
                | Self::Shaders(ShaderAction::SetControl { done: false, .. })
        )
    }
}

/// Interactive actions emitted by [`crate::preferences_dialog_view`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PreferencesAction {
    SelectCategory(PreferencesCategory),
    SetSubpage(PreferencesSubpage),
    SearchChanged(String),
    Close,
    HostSignal(PreferencesHostSignal),
    ShowToast(String),

    // 1. Terminal
    OpenFontChooser,
    FontChooser(FontChooserAction),
    ClearBackgroundImage,
    /// The tint while its slider is dragged; [`Self::SetOpacityPct`] follows on release.
    PreviewOpacityPct(u32),
    SetOpacityPct(u32),
    StepOpacity(i32),
    ToggleFrostedGlass,
    ToggleColoredTabs,
    StepPadding(i32),
    StepLineSpacing(i32),
    StepColumnSpacing(i32),
    TogglePtyPersistence,
    TogglePreserveWorkingDir,
    ToggleLoginShell,
    SetCursorShape(CursorShape),
    CycleCursorShape,
    ToggleCursorColorOverride,
    /// The colour while it is dragged; [`Self::SetCursorColor`] follows on release.
    PreviewCursorColor(String),
    SetCursorColor(String),
    ToggleCursorBlinking,
    ToggleMouseAutohide,
    ToggleHideScrollbars,
    ToggleInvertScroll,
    SetPaneMoveHandle(PaneMoveHandleMode),
    ToggleSmartTabNaming,
    ToggleHideHeaderbar,
    ToggleDimInactivePanes,
    SetImagePreviewTrigger(ImagePreviewTrigger),
    CycleImagePreviewTrigger,
    StepPreviewMaxWidth(i32),
    StepPreviewMaxHeight(i32),
    SelectTerminalPalette(String),

    // 2. Themes (Boxxy Official + Accent + Community — ZERO GTK Themes)
    SelectAppTheme(String),
    ToggleFollowSystemScheme,
    SetCustomAccent(Option<String>),
    SetInterfaceStyle(InterfaceStyle),
    PromptRemoveCommunityTheme {
        slug: String,
        name: String,
        was_dark: bool,
    },
    CancelRemoveCommunityTheme,
    ConfirmRemoveCommunityTheme,

    // 3. Shaders
    ToggleShaders,
    TogglePauseShadersOnBattery,
    Shaders(ShaderAction),

    // 4. APIs & Subscriptions
    SetApiKey {
        provider: String,
        value: String,
    },
    RemoveApiKey(String),
    SetOllamaBaseUrl(String),
    SetLlamaCppBaseUrl(String),
    AddCustomEndpoint {
        name: String,
        base_url: String,
        /// Empty for a server without a key.
        api_key: String,
    },
    UpdateCustomEndpointUrl {
        index: usize,
        base_url: String,
    },
    RemoveCustomEndpoint(usize),

    // 5. Characters
    Characters(CharacterAction),

    // 6. Desktop Integrations
    ToggleNautilusIntegration,
    /// The main button of a row: install, update, or check for updates.
    UseIntegration(Integration),
    EnableIntegration(Integration),

    // 7. MCP
    ToggleMcpServerEnabled(usize),
    SaveMcpServer(McpServerDraft),
    RemoveMcpServer(usize),

    // 8. Skills
    ToggleSkillEnabled(String),

    // 9. Claw UI & Sounds
    ToggleOverlayBottomGap,
    ToggleAlwaysShowCodeBlocks,
    ToggleEnableTips,
    StepOverlayFontScale(i32),
    SetCurrency(Currency),
    ToggleTimerSounds,
    ToggleTaskSounds,
    ToggleHideCharacterBadge,

    // 10. Toolbox & Permissions
    ToggleWebSearch,
    ToggleWebSearchDefault,
    ToggleNativeSearch,
    ToggleAskBeforeShell,
    ToggleProjectInstructions,
    StepMaxRoundtableTurns(i32),
    AddVibeTrustedDir(String),
    ClearVibeDirError,
    RemoveVibeTrustedDir(usize),
    /// Both are positions in `Settings::project_permissions`.
    RemoveAllowedCommand {
        project: usize,
        command: usize,
    },
    RemoveProjectPermissions(usize),

    // 11. Shortcuts
    Shortcuts(ShortcutAction),

    // 12. Advanced
    ToggleAutoDreaming,
    ToggleCustomCommand,
    SetCustomCommand(String),
    /// Saved only while it is a valid pattern.
    SetCustomRegex(String),
    ResetCustomRegex,
    AskResetEverything,
    CancelResetEverything,
    ConfirmResetEverything,
    ToggleShowVteGrid,
    ToggleProgressBar,
    ToggleOsContext,

    // 13. About
    ToggleBroadcasts,
    ToggleAssetUpdateChecks,
    ToggleTelemetry,
}
