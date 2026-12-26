//! Lazy-mounted 13-category Preferences `SplitView` dialog with real-time zero-allocation
//! global search and pinned bottom `Boxxy Store` highlight pill CTA (`win.boxxy-store`).

mod allowed_commands;
pub mod controls;
pub mod dialog_view;
pub mod font_chooser;
mod live_controls;
mod mcp_editor;
mod page;
pub mod pages_about;
pub mod pages_agent;
pub mod pages_apis;
pub mod pages_characters;
pub mod pages_core;
pub mod pages_mcp;
pub mod pages_shaders;
pub mod pages_shortcuts;
pub mod pages_system;
pub mod pages_themes;
pub mod pages_toolbox;
mod shortcut_recorder;
mod shortcut_recorder_view;
mod terminal_colors;
pub mod types;

#[cfg(test)]
mod characters_tests;
#[cfg(test)]
mod shortcuts_tests;
#[cfg(test)]
mod tests;

use std::sync::Arc;

use crate::integrations::{Integration, IntegrationJob, IntegrationRow};
use boxxy_core_widgets::{AvatarCropState, DialogToast};
use boxxy_settings::{CursorShape, ImagePreviewTrigger, Settings, validate_vibe_trusted_dir};
use boxxy_shaders::ShaderSummary;
use boxxy_themes::app_theme::{
    AppThemeDefinition, builtin_app_themes, effective_app_theme_id_in,
    invalidate_community_theme_cache, resolve_app_theme, system_theme_pair,
};
use rune::TextEdit;

pub use dialog_view::{
    preferences_dialog_view, preferences_dialog_view_with_controls,
    preferences_dialog_view_with_lens,
};
pub use font_chooser::{FontChooserAction, FontChooserState, FontFamily, load_font_families};
pub use live_controls::PreferencesLiveControls;
pub use mcp_editor::{McpEditorFields, McpServerDraft};
pub use pages_characters::{CharacterAction, CharacterJob, CharacterList, avatar_crop_focus};
pub use pages_shaders::{SHADER_PREVIEW_SIZE, ShaderAction, ShaderSlot};
pub use shortcut_recorder::{ShortcutAction, ShortcutRecorder};
pub use shortcut_recorder_view::SHORTCUT_CAPTURE_KEY;
pub use types::{
    PendingThemeRemoval, PreferencesAction, PreferencesCategory, PreferencesHostSignal,
    PreferencesSubpage,
};

/// Lazy-mounted Preferences dialog host: allocates `Box<PreferencesUiState>` strictly on open
/// and drops it immediately on close followed by `boxxy_sys_utils::schedule_idle_memory_trim()`.
#[derive(Clone, Default)]
pub struct PreferencesDialogHost {
    pub inner: Option<Box<PreferencesUiState>>,
    pub controls: PreferencesLiveControls,
}

impl PreferencesDialogHost {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    #[must_use]
    pub const fn is_open(&self) -> bool {
        self.inner.is_some()
    }

    pub fn open(
        &mut self,
        settings: Settings,
        page_name: Option<&str>,
        community_themes: Vec<AppThemeDefinition>,
    ) {
        let mut st = PreferencesUiState::new(settings, community_themes);
        if let Some(name) = page_name
            && let Some(cat) = PreferencesCategory::from_page_name(name)
        {
            st.active_category = cat;
        }
        self.controls.open(&st, true);
        self.inner = Some(Box::new(st));
    }

    pub fn close(&mut self) {
        self.controls.reset();
        if self.inner.take().is_some() {
            boxxy_sys_utils::schedule_idle_memory_trim(std::time::Duration::from_secs(10));
        }
    }

    pub fn apply_action(&mut self, action: PreferencesAction) -> Option<PreferencesHostSignal> {
        if matches!(action, PreferencesAction::Close) {
            self.close();
            return None;
        }
        let st = self.inner.as_deref_mut()?;
        let sig = st.apply_action(action);
        self.controls.sync_from_state(st, true);
        sig
    }
}

/// Backing MVU state for the 13-category Preferences dialog.
#[derive(Clone)]
pub struct PreferencesUiState {
    pub active_category: PreferencesCategory,
    pub subpage: PreferencesSubpage,
    pub search_query: String,
    /// The categories with a match for `search_query`, which the sidebar lists.
    search_hits: Vec<PreferencesCategory>,
    pub search_edit: TextEdit,
    pub settings: Settings,
    pub community_themes: Vec<AppThemeDefinition>,
    pub pending_theme_removal: Option<PendingThemeRemoval>,
    pub font_chooser: Option<FontChooserState>,
    /// Every effect there is. Empty until the host has read the shaders folder.
    shaders: Arc<Vec<ShaderSummary>>,
    pub vibe_dir_error: Option<String>,
    /// Projects with allowed commands whose folder was gone when Preferences opened.
    missing_projects: Vec<String>,
    pub characters: CharacterList,
    /// The slug of the character that is removed once the user agrees.
    pub removing_character: Option<String>,
    /// Asks whether to delete all characters but the bundled ones.
    pub confirm_reset_characters: bool,
    /// The new picture of the user until it is saved.
    pub avatar_crop: Option<AvatarCropState>,
    /// The host is reading the picture for [`Self::avatar_crop`].
    pub avatar_loading: bool,
    /// Asks whether to delete everything.
    pub confirm_reset_everything: bool,
    /// Asks whether to give up all custom shortcuts.
    pub confirm_reset_shortcuts: bool,
    pub shortcut_recorder: ShortcutRecorder,
    /// The typed file path pattern is not a valid one, so it is not saved.
    pub custom_regex_invalid: bool,
    integrations: [IntegrationRow; Integration::ALL.len()],
    /// A message over the dialog, which covers the window's own ones.
    pub toast: Option<DialogToast>,
    pub last_host_signal: Option<PreferencesHostSignal>,
}

impl PreferencesUiState {
    #[must_use]
    pub fn new(settings: Settings, community_themes: Vec<AppThemeDefinition>) -> Self {
        Self {
            active_category: PreferencesCategory::Terminal,
            subpage: PreferencesSubpage::None,
            search_query: String::new(),
            search_hits: PreferencesCategory::ALL.to_vec(),
            search_edit: TextEdit::new(""),
            missing_projects: allowed_commands::missing_projects(&settings),
            settings,
            community_themes,
            pending_theme_removal: None,
            font_chooser: None,
            shaders: Arc::default(),
            vibe_dir_error: None,
            characters: CharacterList::default(),
            removing_character: None,
            confirm_reset_characters: false,
            avatar_crop: None,
            avatar_loading: false,
            confirm_reset_everything: false,
            confirm_reset_shortcuts: false,
            shortcut_recorder: ShortcutRecorder::default(),
            custom_regex_invalid: false,
            integrations: Default::default(),
            toast: None,
            last_host_signal: None,
        }
    }

    /// Resolves the active base [`AppThemeDefinition`] (before custom accent override) across
    /// built-in official themes, `self.community_themes`, and disk fallback.
    #[must_use]
    pub fn resolve_active_base_theme(&self, system_dark: bool) -> AppThemeDefinition {
        let eff_id = effective_app_theme_id_in(
            &self.settings.app_theme_id,
            self.settings.follow_system_scheme,
            system_dark,
            &self.community_themes,
        );
        let builtins = builtin_app_themes();
        if let Some(found) = builtins
            .iter()
            .find(|t| t.id.eq_ignore_ascii_case(eff_id) || t.name.eq_ignore_ascii_case(eff_id))
        {
            return found.clone();
        }
        if let Some(found) = self
            .community_themes
            .iter()
            .find(|t| t.id.eq_ignore_ascii_case(eff_id) || t.name.eq_ignore_ascii_case(eff_id))
        {
            return found.clone();
        }
        resolve_app_theme(eff_id)
    }

    #[must_use]
    pub const fn integration(&self, integration: Integration) -> &IntegrationRow {
        &self.integrations[integration as usize]
    }

    pub const fn integration_mut(&mut self, integration: Integration) -> &mut IntegrationRow {
        &mut self.integrations[integration as usize]
    }

    fn start_integration(
        &mut self,
        integration: Integration,
        job: IntegrationJob,
    ) -> Option<PreferencesHostSignal> {
        if !self.integration_mut(integration).start(integration, &job) {
            return None;
        }
        self.last_host_signal = Some(PreferencesHostSignal::RunIntegration { integration, job });
        self.last_host_signal.clone()
    }

    /// Whether a theme is in use, alone or as one of the pair that follows the system.
    #[must_use]
    pub fn is_theme_in_use(&self, slug: &str) -> bool {
        let chosen = &self.settings.app_theme_id;
        if self.settings.follow_system_scheme {
            system_theme_pair(chosen, &self.community_themes)
                .is_some_and(|pair| pair.iter().any(|t| t.id.eq_ignore_ascii_case(slug)))
        } else {
            chosen.eq_ignore_ascii_case(slug)
        }
    }

    pub fn set_shaders(&mut self, shaders: Vec<ShaderSummary>) {
        self.shaders = Arc::new(shaders);
        if matches!(self.subpage, PreferencesSubpage::Shader { .. })
            && self.shown_shader().is_none()
        {
            self.subpage = PreferencesSubpage::None;
        }
        self.search();
    }

    /// The effect whose settings are open.
    #[must_use]
    pub fn shown_shader(&self) -> Option<&ShaderSummary> {
        let PreferencesSubpage::Shader { id } = &self.subpage else {
            return None;
        };
        self.shaders.iter().find(|shader| shader.id == *id)
    }

    /// Closes the open question or picture cropper. Returns `false` when there is none.
    pub fn dismiss_question(&mut self) -> bool {
        std::mem::take(&mut self.confirm_reset_everything)
            || std::mem::take(&mut self.confirm_reset_shortcuts)
            || std::mem::take(&mut self.confirm_reset_characters)
            || self.removing_character.take().is_some()
            || self.avatar_crop.take().is_some()
            || self.pending_theme_removal.take().is_some()
    }

    #[must_use]
    pub fn matching_categories(&self) -> &[PreferencesCategory] {
        &self.search_hits
    }

    fn search(&mut self) {
        let query = page::SearchQuery::new(&self.search_query);
        self.search_hits = if query.is_empty() {
            PreferencesCategory::ALL.to_vec()
        } else {
            dialog_view::categories_matching(self, &query)
        };
    }

    #[allow(clippy::too_many_lines)]
    pub fn apply_action(&mut self, action: PreferencesAction) -> Option<PreferencesHostSignal> {
        match action {
            PreferencesAction::SelectCategory(cat) => {
                if !self.search_hits.contains(&cat) {
                    self.search_query.clear();
                    self.search_edit = TextEdit::new("");
                    self.search();
                }
                self.active_category = cat;
                self.subpage = PreferencesSubpage::None;
                None
            }
            PreferencesAction::SetSubpage(sub) => {
                self.subpage = sub;
                self.shortcut_recorder = ShortcutRecorder::default();
                None
            }
            PreferencesAction::SearchChanged(q) => {
                self.search_query.clone_from(&q);
                self.search_edit = TextEdit::new(&q);
                let end = self.search_edit.text.len();
                self.search_edit.set_caret(end);
                self.search();
                if !q.trim().is_empty() {
                    self.subpage = PreferencesSubpage::None;
                }
                if let Some(&first) = self.search_hits.first()
                    && !self.search_hits.contains(&self.active_category)
                {
                    self.active_category = first;
                    self.subpage = PreferencesSubpage::None;
                }
                None
            }
            PreferencesAction::Close => None,
            PreferencesAction::HostSignal(sig) => {
                self.last_host_signal = Some(sig.clone());
                Some(sig)
            }
            PreferencesAction::ShowToast(message) => {
                self.toast = Some(DialogToast::new(message));
                None
            }

            // 1. Terminal
            PreferencesAction::OpenFontChooser => {
                self.font_chooser = Some(FontChooserState::new(
                    &self.settings.font_name,
                    self.settings.font_size,
                ));
                self.last_host_signal = Some(PreferencesHostSignal::LoadFonts);
                self.last_host_signal.clone()
            }
            PreferencesAction::FontChooser(FontChooserAction::Cancel) => {
                self.font_chooser = None;
                None
            }
            PreferencesAction::FontChooser(FontChooserAction::Select) => {
                if let Some(chooser) = self.font_chooser.take() {
                    self.settings.font_name = chooser.family.to_string();
                    self.settings.font_size = chooser.size;
                }
                None
            }
            PreferencesAction::FontChooser(action) => {
                if let Some(chooser) = &mut self.font_chooser {
                    chooser.apply(action);
                }
                None
            }
            PreferencesAction::ClearBackgroundImage => {
                if self.settings.background_image_path.take().is_some()
                    && !self.settings.frosted_glass
                {
                    self.settings.opacity = 1.0;
                }
                None
            }
            PreferencesAction::PreviewOpacityPct(pct) | PreferencesAction::SetOpacityPct(pct) => {
                let clamped = pct.clamp(10, 100);
                self.settings.opacity = f64::from(clamped) / 100.0;
                None
            }
            PreferencesAction::StepOpacity(delta_pct) => {
                let pct =
                    ((self.settings.opacity * 100.0).round() as i32 + delta_pct).clamp(10, 100);
                self.settings.opacity = f64::from(pct) / 100.0;
                None
            }
            PreferencesAction::ToggleFrostedGlass => {
                self.settings.frosted_glass = !self.settings.frosted_glass;
                if self.settings.frosted_glass {
                    self.settings.make_translucent_if_opaque();
                } else if self.settings.background_image_path.is_none() {
                    self.settings.opacity = 1.0;
                }
                None
            }
            PreferencesAction::ToggleColoredTabs => {
                self.settings.colored_tabs = !self.settings.colored_tabs;
                None
            }
            PreferencesAction::StepPadding(delta) => {
                self.settings.padding = (self.settings.padding + delta).clamp(0, 60);
                None
            }
            PreferencesAction::StepLineSpacing(delta_hundredths) => {
                let next = ((self.settings.cell_height_scale * 100.0).round() as i32
                    + delta_hundredths)
                    .clamp(100, 300);
                self.settings.cell_height_scale = f64::from(next) / 100.0;
                None
            }
            PreferencesAction::StepColumnSpacing(delta_hundredths) => {
                let next = ((self.settings.cell_width_scale * 100.0).round() as i32
                    + delta_hundredths)
                    .clamp(100, 300);
                self.settings.cell_width_scale = f64::from(next) / 100.0;
                None
            }
            PreferencesAction::TogglePtyPersistence => {
                self.settings.pty_persistence = !self.settings.pty_persistence;
                None
            }
            PreferencesAction::TogglePreserveWorkingDir => {
                self.settings.preserve_working_dir = !self.settings.preserve_working_dir;
                None
            }
            PreferencesAction::ToggleLoginShell => {
                self.settings.login_shell = !self.settings.login_shell;
                None
            }
            PreferencesAction::SetCursorShape(shape) => {
                self.settings.cursor_shape = shape;
                None
            }
            PreferencesAction::CycleCursorShape => {
                self.settings.cursor_shape = match self.settings.cursor_shape {
                    CursorShape::Block => CursorShape::IBeam,
                    CursorShape::IBeam => CursorShape::Underline,
                    CursorShape::Underline => CursorShape::Block,
                };
                None
            }
            PreferencesAction::ToggleCursorColorOverride => {
                self.settings.cursor_color_override = !self.settings.cursor_color_override;
                None
            }
            PreferencesAction::PreviewCursorColor(hex) | PreferencesAction::SetCursorColor(hex) => {
                self.settings.cursor_color = hex;
                None
            }
            PreferencesAction::ToggleCursorBlinking => {
                self.settings.cursor_blinking = !self.settings.cursor_blinking;
                None
            }
            PreferencesAction::ToggleMouseAutohide => {
                self.settings.mouse_autohide = !self.settings.mouse_autohide;
                None
            }
            PreferencesAction::ToggleHideScrollbars => {
                self.settings.hide_scrollbars = !self.settings.hide_scrollbars;
                None
            }
            PreferencesAction::ToggleInvertScroll => {
                self.settings.invert_scroll = !self.settings.invert_scroll;
                None
            }
            PreferencesAction::SetPaneMoveHandle(mode) => {
                self.settings.pane_move_handle = mode;
                None
            }
            PreferencesAction::ToggleSmartTabNaming => {
                self.settings.smart_tab_naming = !self.settings.smart_tab_naming;
                None
            }
            PreferencesAction::ToggleHideHeaderbar => {
                self.settings.hide_headerbar = !self.settings.hide_headerbar;
                None
            }
            PreferencesAction::ToggleDimInactivePanes => {
                self.settings.dim_inactive_panes = !self.settings.dim_inactive_panes;
                None
            }
            PreferencesAction::SetImagePreviewTrigger(trig) => {
                self.settings.image_preview_trigger = trig;
                None
            }
            PreferencesAction::CycleImagePreviewTrigger => {
                self.settings.image_preview_trigger = match self.settings.image_preview_trigger {
                    ImagePreviewTrigger::None => ImagePreviewTrigger::Click,
                    ImagePreviewTrigger::Click => ImagePreviewTrigger::Hover,
                    ImagePreviewTrigger::Hover => ImagePreviewTrigger::None,
                };
                None
            }
            PreferencesAction::StepPreviewMaxWidth(delta) => {
                self.settings.preview_max_width =
                    (self.settings.preview_max_width + delta).clamp(90, 600);
                None
            }
            PreferencesAction::StepPreviewMaxHeight(delta) => {
                self.settings.preview_max_height =
                    (self.settings.preview_max_height + delta).clamp(90, 600);
                None
            }

            // 2. Themes
            PreferencesAction::SelectAppTheme(id) => {
                self.settings.app_theme_id = id;
                self.settings.follow_system_scheme = false;
                None
            }
            PreferencesAction::ToggleFollowSystemScheme => {
                self.settings.follow_system_scheme = !self.settings.follow_system_scheme;
                None
            }
            PreferencesAction::SetCustomAccent(hex) => {
                self.settings.custom_accent_color = hex;
                None
            }
            PreferencesAction::SetInterfaceStyle(style) => {
                self.settings.interface_style = style;
                None
            }
            PreferencesAction::SelectTerminalPalette(name) => {
                self.settings.theme = name;
                None
            }
            PreferencesAction::PromptRemoveCommunityTheme {
                slug,
                name,
                was_dark,
            } => {
                self.pending_theme_removal = Some(PendingThemeRemoval {
                    slug,
                    name,
                    was_dark,
                });
                None
            }
            PreferencesAction::CancelRemoveCommunityTheme => {
                self.pending_theme_removal = None;
                None
            }
            PreferencesAction::ConfirmRemoveCommunityTheme => {
                let pending = self.pending_theme_removal.take()?;
                let was_active = self.is_theme_in_use(&pending.slug)
                    || self
                        .settings
                        .app_theme_id
                        .eq_ignore_ascii_case(&pending.slug);
                self.community_themes
                    .retain(|t| !t.id.eq_ignore_ascii_case(&pending.slug));
                if was_active {
                    self.settings.app_theme_id = if pending.was_dark {
                        "boxxy-dark".to_string()
                    } else {
                        "boxxy-light".to_string()
                    };
                }
                invalidate_community_theme_cache();
                let sig = PreferencesHostSignal::RemoveCommunityTheme { slug: pending.slug };
                self.last_host_signal = Some(sig.clone());
                Some(sig)
            }

            // 3. Shaders
            PreferencesAction::ToggleShaders => {
                self.settings.enable_shaders = !self.settings.enable_shaders;
                None
            }
            PreferencesAction::TogglePauseShadersOnBattery => {
                self.settings.pause_shaders_on_battery = !self.settings.pause_shaders_on_battery;
                None
            }
            PreferencesAction::Shaders(action) => {
                pages_shaders::apply(&mut self.settings, action);
                None
            }

            // 4. APIs & Subscriptions
            PreferencesAction::SetApiKey { provider, value } => {
                // Intentionally do NOT call `revert_non_default_invalid_models()` on key edits
                // so clearing/pasting a rotated key never wipes claw_model/character_models.
                self.settings.api_keys.insert(provider, value);
                None
            }
            PreferencesAction::RemoveApiKey(provider) => {
                Settings::remove_env_api_key(&provider);
                self.settings.api_keys.remove(&provider);
                let _ = self.settings.revert_non_default_invalid_models();
                None
            }
            PreferencesAction::SetOllamaBaseUrl(url) => {
                self.settings.ollama_base_url = url;
                None
            }
            PreferencesAction::SetLlamaCppBaseUrl(url) => {
                self.settings.llama_cpp_base_url = url;
                None
            }
            PreferencesAction::AddCustomEndpoint { name, base_url } => {
                let desired = if name.trim().is_empty() {
                    "Custom Endpoint"
                } else {
                    name.trim()
                };
                let mut unique = desired.to_string();
                let mut counter = 1usize;
                while self
                    .settings
                    .openai_compatible_endpoints
                    .iter()
                    .any(|e| e.name == unique)
                {
                    unique = format!("{desired} ({counter})");
                    counter += 1;
                }
                self.settings.openai_compatible_endpoints.push(
                    boxxy_models::OpenAiCompatibleEndpoint {
                        name: unique,
                        base_url: base_url.trim().to_string(),
                        api_key_env: None,
                        requires_api_key: false,
                        zero_cost: true,
                        models: Vec::new(),
                        auto_discover_models: true,
                        enabled: true,
                    },
                );
                None
            }
            PreferencesAction::UpdateCustomEndpointUrl { index, base_url } => {
                if let Some(ep) = self.settings.openai_compatible_endpoints.get_mut(index) {
                    ep.base_url = base_url;
                }
                None
            }
            PreferencesAction::RemoveCustomEndpoint(index) => {
                if index < self.settings.openai_compatible_endpoints.len() {
                    let removed = self.settings.openai_compatible_endpoints.remove(index);
                    self.settings.api_keys.remove(&removed.name);
                    let _ = self.settings.revert_non_default_invalid_models();
                }
                None
            }

            // 5. Characters
            PreferencesAction::Characters(action) => self.apply_character_action(action),

            // 6. Desktop Integrations
            PreferencesAction::ToggleNautilusIntegration => {
                self.settings.nautilus_integration = !self.settings.nautilus_integration;
                let on = self.settings.nautilus_integration;
                self.last_host_signal = Some(PreferencesHostSignal::SyncNautilusExtension(on));
                self.last_host_signal.clone()
            }
            PreferencesAction::UseIntegration(integration) => {
                let job = self.integration(integration).main_job();
                self.start_integration(integration, job)
            }
            PreferencesAction::EnableIntegration(integration) => {
                self.start_integration(integration, IntegrationJob::Enable)
            }

            // 7. MCP
            PreferencesAction::ToggleMcpServerEnabled(idx) => {
                if let Some(srv) = self.settings.mcp_servers.get_mut(idx) {
                    srv.enabled = !srv.enabled;
                }
                None
            }
            PreferencesAction::SaveMcpServer(draft) => {
                draft.save(&mut self.settings.mcp_servers);
                self.subpage = PreferencesSubpage::None;
                None
            }
            PreferencesAction::RemoveMcpServer(idx) => {
                if idx < self.settings.mcp_servers.len() {
                    self.settings.mcp_servers.remove(idx);
                }
                None
            }

            // 8. Skills
            PreferencesAction::ToggleSkillEnabled(slug) => {
                if let Some(pos) = self
                    .settings
                    .disabled_skills
                    .iter()
                    .position(|s| s == &slug)
                {
                    self.settings.disabled_skills.remove(pos);
                } else {
                    self.settings.disabled_skills.push(slug);
                }
                None
            }

            // 9. Claw UI & Sounds
            PreferencesAction::ToggleOverlayBottomGap => {
                self.settings.overlay_bottom_gap = !self.settings.overlay_bottom_gap;
                None
            }
            PreferencesAction::ToggleAlwaysShowCodeBlocks => {
                self.settings.always_show_code_blocks = !self.settings.always_show_code_blocks;
                None
            }
            PreferencesAction::ToggleEnableTips => {
                self.settings.enable_tips = !self.settings.enable_tips;
                None
            }
            PreferencesAction::StepOverlayFontScale(delta) => {
                let next = (self.settings.overlay_font_scale as i32 + delta).clamp(60, 220);
                self.settings.overlay_font_scale = next as u32;
                None
            }
            PreferencesAction::SetCurrency(curr) => {
                self.settings.currency = curr;
                None
            }
            PreferencesAction::ToggleTimerSounds => {
                self.settings.enable_timer_sounds = !self.settings.enable_timer_sounds;
                None
            }
            PreferencesAction::ToggleTaskSounds => {
                self.settings.enable_task_sounds = !self.settings.enable_task_sounds;
                None
            }
            PreferencesAction::ToggleHideCharacterBadge => {
                self.settings.hide_character_badge = !self.settings.hide_character_badge;
                None
            }

            // 10. Toolbox & Permissions
            PreferencesAction::ToggleWebSearch => {
                self.settings.enable_web_search = !self.settings.enable_web_search;
                None
            }
            PreferencesAction::ToggleWebSearchDefault => {
                self.settings.web_search_on_by_default = !self.settings.web_search_on_by_default;
                None
            }
            PreferencesAction::ToggleNativeSearch => {
                self.settings.use_native_search = !self.settings.use_native_search;
                None
            }
            PreferencesAction::ToggleAskBeforeShell => {
                self.settings.ask_before_shell = !self.settings.ask_before_shell;
                None
            }
            PreferencesAction::ToggleProjectInstructions => {
                self.settings.use_project_instructions = !self.settings.use_project_instructions;
                None
            }
            PreferencesAction::StepMaxRoundtableTurns(delta) => {
                let next = (self.settings.max_roundtable_turns as i32 + delta).clamp(1, 100);
                self.settings.max_roundtable_turns = next as u32;
                None
            }
            PreferencesAction::AddVibeTrustedDir(raw) => {
                match validate_vibe_trusted_dir(&raw) {
                    Ok(norm) => {
                        if !self.settings.vibe_trusted_dirs.contains(&norm) {
                            self.settings.vibe_trusted_dirs.push(norm);
                        }
                        self.vibe_dir_error = None;
                    }
                    Err(err) => {
                        self.vibe_dir_error = Some(err.to_string());
                    }
                }
                None
            }
            PreferencesAction::ClearVibeDirError => {
                self.vibe_dir_error = None;
                None
            }
            PreferencesAction::RemoveVibeTrustedDir(idx) => {
                if idx < self.settings.vibe_trusted_dirs.len() {
                    self.settings.vibe_trusted_dirs.remove(idx);
                }
                None
            }

            PreferencesAction::RemoveAllowedCommand { project, command } => {
                self.remove_allowed_command(project, command);
                None
            }
            PreferencesAction::RemoveProjectPermissions(project) => {
                self.remove_project_permissions(project);
                None
            }

            // 11. Shortcuts
            PreferencesAction::Shortcuts(action) => {
                self.apply_shortcut_action(action);
                None
            }

            // 12. Advanced
            PreferencesAction::ToggleCustomCommand => {
                self.settings.use_custom_command = !self.settings.use_custom_command;
                None
            }
            PreferencesAction::SetCustomCommand(command) => {
                self.settings.custom_command = command;
                None
            }
            PreferencesAction::SetCustomRegex(pattern) => {
                self.custom_regex_invalid =
                    pattern.trim().is_empty() || regex::Regex::new(&pattern).is_err();
                if !self.custom_regex_invalid {
                    self.settings.custom_regex = pattern;
                }
                None
            }
            PreferencesAction::ResetCustomRegex => {
                self.custom_regex_invalid = false;
                self.settings.custom_regex = Settings::default().custom_regex;
                None
            }
            PreferencesAction::AskResetEverything => {
                self.confirm_reset_everything = true;
                None
            }
            PreferencesAction::CancelResetEverything => {
                self.confirm_reset_everything = false;
                None
            }
            PreferencesAction::ConfirmResetEverything => {
                if !std::mem::take(&mut self.confirm_reset_everything) {
                    return None;
                }
                self.last_host_signal = Some(PreferencesHostSignal::ResetEverything);
                self.last_host_signal.clone()
            }
            PreferencesAction::ToggleAutoDreaming => {
                self.settings.enable_auto_dreaming = !self.settings.enable_auto_dreaming;
                None
            }
            PreferencesAction::ToggleShowVteGrid => {
                self.settings.show_vte_grid = !self.settings.show_vte_grid;
                None
            }
            PreferencesAction::ToggleProgressBar => {
                self.settings.enable_progress_bar = !self.settings.enable_progress_bar;
                None
            }
            PreferencesAction::ToggleOsContext => {
                self.settings.enable_os_context = !self.settings.enable_os_context;
                None
            }

            // 13. About
            PreferencesAction::ToggleBroadcasts => {
                self.settings.enable_broadcasts = !self.settings.enable_broadcasts;
                None
            }
            PreferencesAction::ToggleAssetUpdateChecks => {
                self.settings.enable_asset_update_checks =
                    !self.settings.enable_asset_update_checks;
                None
            }
            PreferencesAction::ToggleTelemetry => {
                self.settings.enable_telemetry = !self.settings.enable_telemetry;
                None
            }
        }
    }
}
