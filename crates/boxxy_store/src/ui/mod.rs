//! Native Rune **Boxxy Store** browser & unified **Asset Updates** dialog (`BoxxyStoreDialog`).
//!
//! Keeps `boxxy-store` completely acyclic and independent of `boxxy-preferences` by communicating
//! active theme/palette changes and skill enable/disable toggles through [`StoreThemeHost`] and
//! [`StoreSkillHost`] callbacks wired by `boxxy-window`.

#![forbid(unsafe_code)]

mod character_detail;
pub mod character_state;
pub mod characters;
mod demo;
pub mod dialog;
mod parts;
mod skill_detail;
pub mod skill_state;
pub mod skills;
mod theme_detail;
pub mod theme_preview;
pub mod theme_state;
pub mod themes;
pub mod update_state;
pub mod updates;

#[cfg(test)]
mod tests;

use crate::schema::{LocalInstallState, ThemeCatalogItem};
use boxxy_asset_updater::{AssetKey, ManualManageTarget};
use boxxy_core_widgets::DialogToast;
use rune::TextEdit;
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

pub use character_state::{
    CatalogLoad, CharacterQuestion, CharactersState, STANDALONE_UNIVERSE, StoreImage,
};
pub use demo::demo_store_state;
pub use dialog::{store_dialog_view, store_dialog_view_with_search, store_question_view};
pub use skill_state::{SkillQuestion, SkillsState};
pub use theme_preview::{theme_mini_preview, theme_token_swatch_grid, theme_token_swatches};
pub use theme_state::{ThemeQuestion, ThemesState};
pub use update_state::{UpdateCounts, UpdateRow, UpdateStage, UpdatesState};

/// Top-level tabs inside [`BoxxyStoreDialog`].
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum StoreTab {
    #[default]
    Characters,
    Themes,
    Skills,
    Updates,
}

impl StoreTab {
    pub const ALL: [Self; 4] = [Self::Characters, Self::Themes, Self::Skills, Self::Updates];

    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::Characters => "Characters",
            Self::Themes => "Themes",
            Self::Skills => "Skills",
            Self::Updates => "Asset Updates",
        }
    }

    #[must_use]
    pub const fn key_suffix(self) -> &'static str {
        match self {
            Self::Characters => "characters",
            Self::Themes => "themes",
            Self::Skills => "skills",
            Self::Updates => "updates",
        }
    }
}

/// Deep-link entry request used by `win.boxxy-store`, `win.boxxy-store-themes`,
/// `win.boxxy-store-skills`, `win.asset-updates`, `/store`, `CharacterPicker`, and Preferences.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum StoreOpenRequest {
    #[default]
    Default,
    Characters {
        slug: Option<String>,
    },
    Themes {
        slug: Option<String>,
    },
    Skills {
        slug: Option<String>,
    },
    Updates,
}

impl StoreOpenRequest {
    #[must_use]
    pub const fn target_tab(&self) -> StoreTab {
        match self {
            Self::Default | Self::Characters { .. } => StoreTab::Characters,
            Self::Themes { .. } => StoreTab::Themes,
            Self::Skills { .. } => StoreTab::Skills,
            Self::Updates => StoreTab::Updates,
        }
    }
}

/// Shared installation status filter across Characters, Themes, and Skills tabs.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum StatusFilter {
    #[default]
    All,
    Installed,
    Updates,
}

impl StatusFilter {
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Installed => "Installed",
            Self::Updates => "Updates",
        }
    }

    #[must_use]
    pub const fn matches(self, state: &LocalInstallState) -> bool {
        match self {
            Self::All => true,
            Self::Installed => state.is_installed(),
            Self::Updates => state.has_update(),
        }
    }
}

/// Dark/Light mode filter for the Themes tab.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ThemeModeFilter {
    #[default]
    All,
    Dark,
    Light,
}

impl ThemeModeFilter {
    pub const ALL: [Self; 3] = [Self::All, Self::Dark, Self::Light];

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All Modes",
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }

    /// Its id in the drop-down.
    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Dark => "dark",
            Self::Light => "light",
        }
    }

    #[must_use]
    pub fn matches(self, item: &ThemeCatalogItem) -> bool {
        match self {
            Self::All => true,
            Self::Dark => item.is_dark(),
            Self::Light => !item.is_dark(),
        }
    }
}

/// Decoupled host interface for inspecting and applying app themes & recommended ANSI palettes
/// without coupling `boxxy-store` to `boxxy-preferences`.
pub trait StoreThemeHost: Send + Sync {
    /// Returns the folders of the community themes in use: one, or two that follow the system.
    fn active_theme_ids(&self) -> Vec<String>;

    /// Returns the currently active terminal ANSI palette name (e.g. `"Catppuccin Mocha"`).
    fn active_palette_name(&self) -> String;

    /// Applies the given installed community theme slug as the active application theme.
    fn apply_theme(&self, slug: &str);

    /// Switches between a theme and its partner with the system. Both are installed.
    fn follow_system(&self, slug: &str);

    /// Applies the recommended terminal ANSI palette name.
    fn apply_palette(&self, palette_name: &str);
}

/// Decoupled host interface for inspecting and toggling enabled/disabled Skills v2 packages
/// without coupling `boxxy-store` to `boxxy-preferences`.
pub trait StoreSkillHost: Send + Sync {
    /// Whether agents may use the skill in the folder `slug`. Settings can also list it by `name`.
    fn is_skill_enabled(&self, slug: &str, name: &str) -> bool;

    fn set_skill_enabled(&self, slug: &str, name: &str, enabled: bool);
}

/// Signals emitted by [`StoreDialogState`] for the host window to fulfill (async network fetches,
/// atomic installs, OS folder/URL launchers, clipboard writes, or toast notifications).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoreHostSignal {
    /// `force` downloads the catalog even when the cached one is current.
    FetchCharacters {
        force: bool,
    },
    LoadCharacterImages(Vec<StoreImage>),
    /// Installs or updates a character of the catalog.
    InstallCharacter(String),
    /// `local_slug` is the folder it was installed to.
    RemoveCharacter {
        slug: String,
        local_slug: String,
    },
    InstallTheme {
        slug: String,
        apply_after: bool,
    },
    /// `force` downloads the catalog even when the cached one is current.
    FetchThemes {
        force: bool,
    },
    /// Looks again at which themes are installed.
    CheckThemes,
    /// `local_slug` is the folder it was installed to.
    RemoveTheme {
        slug: String,
        local_slug: String,
    },
    /// `force` downloads the catalog even when the cached one is current.
    FetchSkills {
        force: bool,
    },
    /// Looks again at which skills are installed.
    CheckSkills,
    InstallSkill(String),
    /// `local_slug` is the folder it was installed to.
    RemoveSkill {
        slug: String,
        local_slug: String,
    },
    /// Opens the folder of an installed skill.
    OpenSkillFolder(String),
    OpenUrl(String),
    OpenFolder(StoreTab),
    /// Shows what the update service knows already.
    LoadAssetUpdates,
    CheckAssetUpdates,
    ApplyAssetUpdates(Vec<AssetKey>),
    LoadUpdateIcons(Vec<PathBuf>),
}

/// MVU user actions dispatched from [`store_dialog_view`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum StoreAction {
    Close,
    SelectTab(StoreTab),
    RefreshActiveTab,
    // Characters
    SelectCharacter(String),
    SetCharacterSearch(String),
    SetCharacterStatus(StatusFilter),
    /// A universe's slug, [`STANDALONE_UNIVERSE`], or `None` for all.
    SetCharacterUniverse(Option<String>),
    ToggleUniverseDropdown,
    CloseUniverseDropdown,
    InstallCharacter(String),
    RemoveCharacter(String),
    UpdateAllCharacters,
    ConfirmCharacterQuestion,
    CancelCharacterQuestion,
    // Themes
    SelectTheme(String),
    SetThemeSearch(String),
    SetThemeStatus(StatusFilter),
    SetThemeMode(ThemeModeFilter),
    ToggleThemeModeDropdown,
    CloseThemeModeDropdown,
    InstallTheme {
        slug: String,
        apply_after: bool,
    },
    ApplyTheme(String),
    ApplyRecommendedPalette(String),
    RemoveTheme(String),
    UpdateAllThemes,
    /// Lets a theme and its partner follow the system.
    FollowSystem(String),
    /// Shows a theme whatever the filters are.
    ShowTheme(String),
    ConfirmThemeQuestion,
    CancelThemeQuestion,
    /// The color of a token is on the clipboard.
    ThemeHexCopied {
        role: &'static str,
        hex: String,
    },
    // Skills
    SelectSkill(String),
    SetSkillSearch(String),
    SetSkillStatus(StatusFilter),
    /// A category's slug, or `None` for all.
    SetSkillCategory(Option<String>),
    ToggleSkillCategoryDropdown,
    CloseSkillCategoryDropdown,
    InstallSkill(String),
    RemoveSkill(String),
    ToggleSkillEnabled(String),
    UpdateAllSkills,
    OpenSkillFolder(String),
    ConfirmSkillQuestion,
    CancelSkillQuestion,
    // Asset Updates
    CheckAssetUpdates,
    ToggleUpdateSelection(AssetKey),
    ApplyUpdate(AssetKey),
    ApplyCheckedUpdates,
    /// Goes to where the asset is managed. The host opens Preferences pages.
    ManageUpdate(ManualManageTarget),
    ConfirmUpdateQuestion,
    CancelUpdateQuestion,
    // Misc
    OpenUrl(String),
    OpenFolder(StoreTab),
}

/// Full interactive state for an open [`BoxxyStoreDialog`].
pub struct StoreDialogState {
    pub active_tab: StoreTab,

    pub characters: CharactersState,
    /// The Characters search field of views that bring none of their own.
    pub character_search_edit: TextEdit,
    pub toast: Option<DialogToast>,

    pub themes: ThemesState,
    /// The Themes search field of views that bring none of their own.
    pub theme_search_edit: TextEdit,

    pub skills: SkillsState,
    /// The Skills search field of views that bring none of their own.
    pub skill_search_edit: TextEdit,

    pub updates: UpdatesState,

    // Optional host bridges & emitted signals
    theme_host: Option<Arc<dyn StoreThemeHost>>,
    skill_host: Option<Arc<dyn StoreSkillHost>>,
    pub pending_signals: Vec<StoreHostSignal>,
}

impl Default for StoreDialogState {
    fn default() -> Self {
        Self::new()
    }
}

impl StoreDialogState {
    #[must_use]
    pub fn new() -> Self {
        Self {
            active_tab: StoreTab::Characters,
            characters: CharactersState::default(),
            character_search_edit: TextEdit::new(""),
            toast: None,
            themes: ThemesState::default(),
            theme_search_edit: TextEdit::new(""),
            skills: SkillsState::default(),
            skill_search_edit: TextEdit::new(""),
            updates: UpdatesState::default(),
            theme_host: None,
            skill_host: None,
            pending_signals: Vec::new(),
        }
    }

    pub fn set_hosts(
        &mut self,
        theme_host: Option<Arc<dyn StoreThemeHost>>,
        skill_host: Option<Arc<dyn StoreSkillHost>>,
    ) {
        self.theme_host = theme_host;
        self.sync_active_theme();
        self.skill_host = skill_host;
        self.sync_enabled_skills();
    }

    pub fn drain_signals(&mut self) -> Vec<StoreHostSignal> {
        std::mem::take(&mut self.pending_signals)
    }

    /// Asks for what the tab on show lacks. The other tabs ask on their own.
    fn ensure_catalog(&mut self) {
        match self.active_tab {
            StoreTab::Characters => self.ensure_characters(),
            StoreTab::Themes => self.ensure_themes(),
            StoreTab::Skills => self.ensure_skills(),
            StoreTab::Updates => self.visit_updates(),
        }
    }

    /// Applies an open deep-link request (tab + optional selected slug).
    pub fn apply_open_request(&mut self, req: StoreOpenRequest) {
        self.active_tab = req.target_tab();
        self.ensure_catalog();
        match req {
            StoreOpenRequest::Characters { slug: Some(s) } => self.focus_character(s),
            StoreOpenRequest::Themes { slug: Some(s) } => {
                self.focus_theme(s);
            }
            StoreOpenRequest::Skills { slug: Some(s) } => {
                self.focus_skill(s);
            }
            StoreOpenRequest::Default
            | StoreOpenRequest::Characters { slug: None }
            | StoreOpenRequest::Themes { slug: None }
            | StoreOpenRequest::Skills { slug: None }
            | StoreOpenRequest::Updates => {}
        }
    }

    /// Applies an MVU [`StoreAction`] and pushes any required [`StoreHostSignal`]s.
    /// Returns `true` when the dialog requests closing.
    #[allow(clippy::too_many_lines)]
    pub fn apply(&mut self, action: StoreAction) -> bool {
        match action {
            StoreAction::Close => return true,
            StoreAction::SelectTab(tab) => {
                self.active_tab = tab;
                self.characters.universe_open = false;
                self.themes.mode_open = false;
                self.skills.category_open = false;
                self.ensure_catalog();
            }
            StoreAction::RefreshActiveTab => match self.active_tab {
                StoreTab::Characters => self.fetch_characters(true),
                StoreTab::Themes => self.fetch_themes(true),
                StoreTab::Skills => self.fetch_skills(true),
                StoreTab::Updates => self.check_updates(),
            },
            StoreAction::SelectCharacter(slug) => self.select_character(slug),
            StoreAction::SetCharacterSearch(q) => {
                self.characters.search = q;
                self.settle_character();
            }
            StoreAction::SetCharacterStatus(st) => {
                self.characters.status = st;
                self.settle_character();
            }
            StoreAction::SetCharacterUniverse(universe) => {
                self.characters.universe = universe;
                self.characters.universe_open = false;
                self.settle_character();
            }
            StoreAction::ToggleUniverseDropdown => {
                self.characters.universe_open = !self.characters.universe_open;
            }
            StoreAction::CloseUniverseDropdown => self.characters.universe_open = false,
            StoreAction::InstallCharacter(slug) => self.install_character(slug),
            StoreAction::RemoveCharacter(slug) => self.ask_to_remove_character(slug),
            StoreAction::UpdateAllCharacters => {
                for slug in self.characters.auto_updatable() {
                    self.start_install(slug);
                }
            }
            StoreAction::ConfirmCharacterQuestion => self.confirm_character_question(),
            StoreAction::CancelCharacterQuestion => self.characters.question = None,
            StoreAction::SelectTheme(slug) => {
                self.themes.selected_slug = Some(slug);
                self.themes.settle();
            }
            StoreAction::SetThemeSearch(q) => {
                self.themes.search = q;
                self.themes.settle();
            }
            StoreAction::SetThemeStatus(st) => {
                self.themes.status = st;
                self.themes.settle();
            }
            StoreAction::SetThemeMode(mode) => {
                self.themes.mode = mode;
                self.themes.mode_open = false;
                self.themes.settle();
            }
            StoreAction::ToggleThemeModeDropdown => {
                self.themes.mode_open = !self.themes.mode_open;
            }
            StoreAction::CloseThemeModeDropdown => self.themes.mode_open = false,
            StoreAction::InstallTheme { slug, apply_after } => {
                self.install_theme(slug, apply_after);
            }
            StoreAction::ApplyTheme(slug) => self.apply_theme(&slug),
            StoreAction::ApplyRecommendedPalette(palette) => self.apply_palette(&palette),
            StoreAction::RemoveTheme(slug) => {
                self.themes.question = Some(ThemeQuestion::Remove { slug });
            }
            StoreAction::UpdateAllThemes => {
                for slug in self.themes.auto_updatable() {
                    self.start_theme_install(slug, false);
                }
            }
            StoreAction::FollowSystem(slug) => self.follow_system(&slug),
            StoreAction::ShowTheme(slug) => self.focus_theme(slug),
            StoreAction::ConfirmThemeQuestion => self.confirm_theme_question(),
            StoreAction::CancelThemeQuestion => self.themes.question = None,
            StoreAction::ThemeHexCopied { role, hex } => {
                self.show_toast(format!("Copied {hex} ({role})"));
            }
            StoreAction::SelectSkill(slug) => {
                self.skills.selected_slug = Some(slug);
                self.skills.settle();
            }
            StoreAction::SetSkillSearch(q) => {
                self.skills.search = q;
                self.skills.settle();
            }
            StoreAction::SetSkillStatus(st) => {
                self.skills.status = st;
                self.skills.settle();
            }
            StoreAction::SetSkillCategory(category) => {
                self.skills.category = category;
                self.skills.category_open = false;
                self.skills.settle();
            }
            StoreAction::ToggleSkillCategoryDropdown => {
                self.skills.category_open = !self.skills.category_open;
            }
            StoreAction::CloseSkillCategoryDropdown => self.skills.category_open = false,
            StoreAction::InstallSkill(slug) => self.install_skill(slug),
            StoreAction::RemoveSkill(slug) => {
                self.skills.question = Some(SkillQuestion::Remove { slug });
            }
            StoreAction::ToggleSkillEnabled(slug) => self.toggle_skill(&slug),
            StoreAction::UpdateAllSkills => {
                for slug in self.skills.auto_updatable() {
                    self.start_skill_install(slug);
                }
            }
            StoreAction::OpenSkillFolder(slug) => {
                let folder = self.skills.local_slug(&slug).to_string();
                self.pending_signals
                    .push(StoreHostSignal::OpenSkillFolder(folder));
            }
            StoreAction::ConfirmSkillQuestion => self.confirm_skill_question(),
            StoreAction::CancelSkillQuestion => self.skills.question = None,
            StoreAction::CheckAssetUpdates => self.check_updates(),
            StoreAction::ToggleUpdateSelection(key) => self.toggle_update(&key),
            StoreAction::ApplyUpdate(key) => self.apply_update(key),
            StoreAction::ApplyCheckedUpdates => self.apply_checked_updates(),
            StoreAction::ManageUpdate(target) => match target {
                ManualManageTarget::BoxxyStoreCharacters { slug } => {
                    self.apply_open_request(StoreOpenRequest::Characters { slug: Some(slug) });
                }
                ManualManageTarget::BoxxyStoreThemes { slug } => {
                    self.apply_open_request(StoreOpenRequest::Themes { slug: Some(slug) });
                }
                ManualManageTarget::BoxxyStoreSkills { slug } => {
                    self.apply_open_request(StoreOpenRequest::Skills { slug: Some(slug) });
                }
                ManualManageTarget::ExternalUrl { url } => {
                    self.pending_signals.push(StoreHostSignal::OpenUrl(url));
                }
                ManualManageTarget::PreferencesPage { .. } => {}
            },
            StoreAction::ConfirmUpdateQuestion => self.confirm_update_question(),
            StoreAction::CancelUpdateQuestion => self.updates.question = None,
            StoreAction::OpenUrl(url) => {
                self.pending_signals.push(StoreHostSignal::OpenUrl(url));
            }
            StoreAction::OpenFolder(tab) => {
                self.pending_signals.push(StoreHostSignal::OpenFolder(tab));
            }
        }
        false
    }
}

/// Lazy single-instance-per-window host for [`StoreDialogState`].
///
/// Allocates zero Store UI state until opened and releases it immediately on close.
#[derive(Default)]
pub struct BoxxyStoreDialog {
    open: Option<Box<StoreDialogState>>,
    /// Character jobs that went on after the dialog closed.
    busy_characters: HashSet<String>,
    /// The same for themes.
    busy_themes: HashSet<String>,
    /// The same for skills.
    busy_skills: HashSet<String>,
    /// The dialog closed after its Asset Updates tab was seen.
    saw_updates: bool,
}

impl BoxxyStoreDialog {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub const fn is_open(&self) -> bool {
        self.open.is_some()
    }

    #[must_use]
    pub fn state(&self) -> Option<&StoreDialogState> {
        self.open.as_deref()
    }

    pub fn state_mut(&mut self) -> Option<&mut StoreDialogState> {
        self.open.as_deref_mut()
    }

    /// Opens the single-instance dialog (or brings it to the requested tab/item if already open).
    pub fn open(
        &mut self,
        req: StoreOpenRequest,
        theme_host: Option<Arc<dyn StoreThemeHost>>,
        skill_host: Option<Arc<dyn StoreSkillHost>>,
    ) {
        let (characters, themes) = (&mut self.busy_characters, &mut self.busy_themes);
        let skills = &mut self.busy_skills;
        let state = self.open.get_or_insert_with(|| {
            let mut state = StoreDialogState::new();
            state.characters.busy = std::mem::take(characters);
            state.themes.busy = std::mem::take(themes);
            state.skills.busy = std::mem::take(skills);
            // For the badge of the Asset Updates tab.
            state
                .pending_signals
                .push(StoreHostSignal::LoadAssetUpdates);
            Box::new(state)
        });
        state.set_hosts(theme_host, skill_host);
        state.apply_open_request(req);
    }

    pub fn close(&mut self) {
        if let Some(state) = self.open.take() {
            self.busy_characters = state.characters.busy;
            self.busy_themes = state.themes.busy;
            self.busy_skills = state.skills.busy;
            self.saw_updates |= state.updates.visited;
            boxxy_sys_utils::memory::schedule_idle_memory_trim(std::time::Duration::from_secs(5));
        }
    }

    /// Reports the end of a character's job in the dialog. Gives the message back when the dialog
    /// is closed.
    pub fn character_done(
        &mut self,
        slug: &str,
        state: Option<LocalInstallState>,
        message: String,
    ) -> Option<String> {
        self.busy_characters.remove(slug);
        let Some(dialog) = self.open.as_deref_mut() else {
            return Some(message);
        };
        dialog.character_done(slug, state, message);
        None
    }

    /// The same as [`Self::character_done`] for a theme.
    pub fn theme_done(
        &mut self,
        slug: &str,
        state: Option<LocalInstallState>,
        message: String,
    ) -> Option<String> {
        self.busy_themes.remove(slug);
        let Some(dialog) = self.open.as_deref_mut() else {
            return Some(message);
        };
        dialog.theme_done(slug, state, message);
        None
    }

    /// The same as [`Self::character_done`] for a skill.
    pub fn skill_done(
        &mut self,
        slug: &str,
        state: Option<LocalInstallState>,
        message: String,
    ) -> Option<String> {
        self.busy_skills.remove(slug);
        let Some(dialog) = self.open.as_deref_mut() else {
            return Some(message);
        };
        dialog.skill_done(slug, state, message);
        None
    }

    /// Whether the dialog closed after its Asset Updates tab was seen. Answers `true` once.
    pub fn take_saw_updates(&mut self) -> bool {
        std::mem::take(&mut self.saw_updates)
    }

    pub fn apply(&mut self, action: StoreAction) {
        if let Some(state) = self.open.as_deref_mut()
            && state.apply(action)
        {
            self.close();
        }
    }
}
