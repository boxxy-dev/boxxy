//! Runs Command Palette commands, and the setting switches they share with shortcuts.

#![forbid(unsafe_code)]

use boxxy_command_palette::{
    CommandActivation, CommandPaletteState, EXECUTE_BOOKMARK_ACTION, OPEN_CONVERSATION_ACTION,
    OPEN_PREFERENCES_PAGE_ACTION,
};
use boxxy_keybindings::{ShortcutId, keymap, spec_for};
use boxxy_model_selection::GlobalModelSelectorHost;
use boxxy_preferences::PreferencesLiveControls;
use boxxy_settings::Settings;
use boxxy_window::{SidebarTab, WindowAction};
use rune::Tx;
use uuid::Uuid;

use crate::live::LiveSession;

/// Prefix of the ids of switch toasts. A new one replaces the last.
const SWITCH_TOAST: &str = "switch";

/// The app state that commands reach besides the session.
pub(crate) struct CommandHosts<'a> {
    pub(crate) palette: &'a mut CommandPaletteState,
    pub(crate) prefs_controls: &'a mut PreferencesLiveControls,
    pub(crate) model_host: &'a mut GlobalModelSelectorHost,
}

/// Where a palette command leads.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum PaletteRoute {
    Shortcut(ShortcutId),
    PreferencesPage(String),
    Window(WindowAction),
    OpenInFiles,
    ClawSidebar,
    TerminalColors,
    ToggleShaders,
    ReloadShaders,
    AssetUpdates,
    Bookmark(Uuid),
    Conversation(String),
}

impl PaletteRoute {
    pub(crate) fn resolve(action: &str, parameter: Option<&str>) -> Option<Self> {
        Some(match action {
            OPEN_PREFERENCES_PAGE_ACTION => Self::PreferencesPage(parameter?.to_string()),
            "win.open-in-files" => Self::OpenInFiles,
            "win.claw" => Self::ClawSidebar,
            "win.terminal-colors" => Self::TerminalColors,
            "win.toggle-shaders" => Self::ToggleShaders,
            "win.reload-shaders" => Self::ReloadShaders,
            "win.welcome" => Self::Window(WindowAction::OpenWelcome),
            "win.whats-new" => Self::Window(WindowAction::OpenWhatsNew),
            "win.boxxy-news" => Self::Window(WindowAction::OpenBoxxyNews),
            "win.asset-updates" => Self::AssetUpdates,
            EXECUTE_BOOKMARK_ACTION => Self::Bookmark(parameter?.parse().ok()?),
            OPEN_CONVERSATION_ACTION => Self::Conversation(parameter?.to_string()),
            _ => Self::Shortcut(
                ShortcutId::ALL
                    .into_iter()
                    .find(|&id| spec_for(id).action_name == action)?,
            ),
        })
    }
}

impl LiveSession {
    /// Runs the command chosen in the palette, which has already closed.
    pub(crate) fn run_palette_command<S: 'static>(
        &self,
        command: &CommandActivation,
        hosts: CommandHosts<'_>,
        tx: &mut Tx,
    ) {
        let Some(route) = PaletteRoute::resolve(&command.action, command.parameter.as_deref())
        else {
            log::warn!("Command palette cannot run '{}'", command.action);
            return;
        };
        match route {
            PaletteRoute::Shortcut(id) => self.execute_shortcut_id::<S>(
                id,
                hosts.palette,
                hosts.prefs_controls,
                hosts.model_host,
                tx,
            ),
            PaletteRoute::PreferencesPage(page) => {
                self.open_preferences_category(Some(&page), hosts.prefs_controls, self.is_dark());
            }
            PaletteRoute::Window(action) => self.handle_window_action(action),
            PaletteRoute::OpenInFiles => {
                let win = self.window.borrow();
                if let Some(tab) = win.active_tab()
                    && let Some(pane) = tab.terminal.active_pane()
                {
                    let _ = pane.open_working_dir_in_files(tab.cwd(), tx);
                }
            }
            PaletteRoute::ClawSidebar => {
                let mut win = self.window.borrow_mut();
                win.sidebar_open = !(win.sidebar_open && win.sidebar_tab == SidebarTab::Claw);
                win.sidebar_tab = SidebarTab::Claw;
            }
            PaletteRoute::TerminalColors => self.show_terminal_colors(),
            PaletteRoute::ToggleShaders => {
                let on = self
                    .change_settings(|s| s.enable_shaders = !s.enable_shaders)
                    .enable_shaders;
                self.notify_switch(if on {
                    "Terminal Shaders: Enabled"
                } else {
                    "Terminal Shaders: Disabled"
                });
            }
            PaletteRoute::ReloadShaders => {
                boxxy_shaders::clear_shader_cache();
                self.shaders_changed();
                self.notify_switch("Reloaded custom shaders");
            }
            PaletteRoute::Bookmark(id) => self.run_bookmark(id),
            PaletteRoute::Conversation(id) => self.go_on_with(id, None, tx),
            PaletteRoute::AssetUpdates => self.open_asset_updates(),
        }
    }

    pub(crate) fn show_terminal_colors(&self) {
        let mut win = self.window.borrow_mut();
        win.sidebar_open = true;
        win.sidebar_tab = SidebarTab::Colors;
    }

    pub(crate) fn is_dark(&self) -> bool {
        self.last_settings
            .borrow()
            .as_ref()
            .is_none_or(|(_, dark)| *dark)
    }

    /// Changes the settings and applies them at once, so that `view` has nothing left to do.
    fn change_settings(&self, change: impl FnOnce(&mut Settings)) -> std::sync::Arc<Settings> {
        let settings = Settings::update(change);
        self.sync_settings_if_changed(&settings, self.is_dark());
        settings
    }

    pub(crate) fn toggle_header_bar(&self) {
        let hidden = self
            .change_settings(|s| s.hide_headerbar = !s.hide_headerbar)
            .hide_headerbar;
        if !hidden {
            self.notify_switch("Header bar visible");
            return;
        }
        let way_back = match keymap().primary_human_label(ShortcutId::TabOverview) {
            Some(keys) => format!("press {keys} or right-click"),
            None => "right-click".to_string(),
        };
        self.notify_switch(&format!("Header bar hidden — {way_back} for Tabs Overview"));
    }

    pub(crate) fn toggle_code_blocks(&self) {
        let expanded = self
            .change_settings(|s| s.always_show_code_blocks = !s.always_show_code_blocks)
            .always_show_code_blocks;
        self.notify_switch(if expanded {
            "Claw Code & Diff Blocks: Always Expanded"
        } else {
            "Claw Code & Diff Blocks: Collapsed in Trace"
        });
    }

    fn notify_switch(&self, title: &str) {
        let toasts = &mut self.window.borrow_mut().toast_region;
        toasts.push_info(title.to_string(), None, Some(SWITCH_TOAST));
    }

    /// Gives the keyboard back to an open drawer once the palette has closed, unless the command
    /// opened a dialog.
    pub(crate) fn sync_palette_focus(
        &self,
        palette: &CommandPaletteState,
        model_host: &GlobalModelSelectorHost,
    ) {
        if self.palette_was_open.replace(palette.open)
            && !palette.open
            && !model_host.is_open()
            && !self.prefs.borrow().is_open()
            && !self.window.borrow().has_open_dialog()
        {
            self.focus_open_composer();
        }
    }
}
