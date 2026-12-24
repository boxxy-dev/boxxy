//! The buttons of Preferences whose work is outside the dialog: folders and files, the GNOME
//! integrations, the agent, and the resets.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::time::Duration;

use boxxy_claw_protocol::ClawMessage;
use boxxy_claw_protocol::character_loader::{
    ensure_default_character, load_characters, reset_to_defaults,
};
use boxxy_claw_protocol::characters::update_catalog_preserving_claims;
use boxxy_core_widgets::DialogToast;
use boxxy_keybindings::{Chord, KeyCode, Modifiers, ShortcutId};
use boxxy_model_selection::GlobalModelSelectorHost;
use boxxy_preferences::integrations::run as run_integration;
use boxxy_preferences::{
    Integration, IntegrationJob, IntegrationResult, PreferencesAction, PreferencesCategory,
    PreferencesHostSignal, PreferencesLiveControls, PreferencesSubpage, SHORTCUT_CAPTURE_KEY,
};
use boxxy_settings::{
    SETTINGS_EVENT_BUS, Settings, ensure_blacklist_file, validate_vibe_trusted_dir,
};
use boxxy_shaders::{ensure_shaders_dir_in, get_shaders_dir};
use boxxy_store::{StoreOpenRequest, StoreTab};
use boxxy_terminal::{Outgoing, announce_settings_changed, try_get_agent};
use boxxy_themes::app_theme::{
    discover_community_themes, ensure_app_themes_dir, remove_community_theme,
};
use boxxy_vte::view::{
    resolve_latin_fallback_char, rune_key_to_vi_keycode, rune_mods_to_keybindings,
};
use boxxy_window::WindowAction;
use rune::{FileDialogOptions, KeyEvent, Tx, WakeKey};
use tokio::sync::broadcast::error::RecvError;

use crate::BootstrapState;
use crate::live::{LiveEvent, LiveSession};
use crate::live_prefs_characters::CharacterUpdate;

const WAKE_PREFS_TOAST: WakeKey = WakeKey::new(0xB0CC_0608);

pub(crate) enum PrefsUpdate {
    /// Only `poll` can open it.
    OpenFile(PathBuf),
    /// Only `poll` can open it.
    OpenUrl(&'static str),
    /// Only `poll` can open the folder picker.
    PickVibeFolder,
    /// The daemon has the new settings, so its sessions may read them.
    AgentHasSettings,
    IntegrationStep(Integration, &'static str),
    IntegrationDone(Integration, IntegrationResult),
    Characters(CharacterUpdate),
}

/// How long the settings have to stay the same before the daemon hears of them, so that typing
/// does not reach it letter by letter.
const SETTLE: Duration = Duration::from_millis(300);

/// Preferences on the Shortcuts page, or recording `pressed` for Copy.
pub(crate) fn show_shortcuts(s: &mut BootstrapState, pressed: Option<&str>) {
    s.scene = crate::AppScene::Preferences;
    s.prefs_demo
        .open(Settings::default(), Some("shortcuts"), Vec::new());
    let Some(chord) = pressed.and_then(|keys| Chord::parse(keys).ok()) else {
        return;
    };
    let id = ShortcutId::Copy;
    let _ = s.prefs_demo.apply_action(PreferencesAction::SetSubpage(
        PreferencesSubpage::ShortcutCapture { id },
    ));
    if let Some(prefs) = s.prefs_demo.inner.as_mut() {
        prefs.record_shortcut_key(chord.key, chord.modifiers);
    }
}

/// Deletes the config folder and writes a fresh one. Blocks on the disk.
fn reset_everything() -> anyhow::Result<()> {
    let config_dir = boxxy_sys_utils::get_config_dir();
    match std::fs::remove_dir_all(&config_dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    Settings {
        install_id: Some(uuid::Uuid::new_v4().to_string()),
        ..Settings::default()
    }
    .save();
    Settings::ensure_claw_skills();
    let _ = ensure_app_themes_dir();
    let _ = discover_community_themes();
    boxxy_keybindings::reload_from_disk();
    boxxy_bookmarks::BookmarksManager::reload();
    ensure_default_character()?;
    update_catalog_preserving_claims(load_characters()?);
    Ok(())
}

impl LiveSession {
    pub(crate) fn handle_preferences_signal(
        &self,
        signal: PreferencesHostSignal,
        model_host: &mut GlobalModelSelectorHost,
    ) {
        let leave_for = |action: WindowAction| {
            self.prefs.borrow_mut().close();
            self.handle_window_action(action);
        };
        match signal {
            PreferencesHostSignal::OpenModelSelection => {
                self.open_model_selection(model_host, None, false);
            }
            PreferencesHostSignal::OpenStore => {
                leave_for(WindowAction::OpenStore(StoreOpenRequest::Default));
            }
            PreferencesHostSignal::OpenStoreThemes => {
                leave_for(WindowAction::OpenStore(StoreOpenRequest::Themes {
                    slug: None,
                }));
            }
            PreferencesHostSignal::OpenStoreSkills => {
                leave_for(WindowAction::OpenStore(StoreOpenRequest::Skills {
                    slug: None,
                }));
            }
            PreferencesHostSignal::CheckAssetUpdates => {
                self.prefs.borrow_mut().close();
                self.open_asset_updates();
            }
            PreferencesHostSignal::OpenUrl(url) => {
                self.updates()
                    .send(LiveEvent::Prefs(PrefsUpdate::OpenUrl(url)));
            }
            PreferencesHostSignal::OpenTerminalColors => {
                self.prefs.borrow_mut().close();
                self.sync_modal_toast_state(false);
                self.show_terminal_colors();
            }
            PreferencesHostSignal::OpenThemesFolder => self.open_folder(ensure_app_themes_dir),
            PreferencesHostSignal::OpenSkillsFolder => self.open_store_folder(StoreTab::Skills),
            PreferencesHostSignal::OpenCharactersFolder => {
                self.open_store_folder(StoreTab::Characters);
            }
            PreferencesHostSignal::OpenShadersFolder => self.open_folder(|| {
                let dir = get_shaders_dir();
                let _ = ensure_shaders_dir_in(&dir);
                dir
            }),
            PreferencesHostSignal::OpenConfigFolder => {
                self.open_folder(boxxy_sys_utils::get_config_dir);
            }
            PreferencesHostSignal::OpenBlacklist => self.open_file(ensure_blacklist_file),
            PreferencesHostSignal::BrowseVibeFolder => {
                self.updates()
                    .send(LiveEvent::Prefs(PrefsUpdate::PickVibeFolder));
            }
            PreferencesHostSignal::OpenKeybindingsToml => {
                self.open_file(boxxy_keybindings::ensure_keybindings_file);
            }
            PreferencesHostSignal::RestartAgent => self.restart_agent(),
            PreferencesHostSignal::ResetCharactersToDefaults => self.reset_characters(),
            PreferencesHostSignal::Characters(job) => self.run_character_job(job),
            PreferencesHostSignal::ResetEverything => {
                // The open dialog would write its old settings back.
                self.prefs.borrow_mut().close();
                self.sync_modal_toast_state(false);
                self.run_with_notice(|| match reset_everything() {
                    Ok(()) => (
                        "All settings and configuration reset to defaults.".to_string(),
                        Some("Restart Boxxy to also start with an empty history.".to_string()),
                    ),
                    Err(e) => (
                        "Could not reset everything".to_string(),
                        Some(e.to_string()),
                    ),
                });
            }
            PreferencesHostSignal::RunIntegration { integration, job } => {
                self.run_integration(integration, job);
            }
            PreferencesHostSignal::SyncNautilusExtension(on) => {
                boxxy_sys_utils::runtime()
                    .spawn_blocking(move || Settings::sync_nautilus_extension(on));
            }
            PreferencesHostSignal::RemoveCommunityTheme { slug } => {
                boxxy_sys_utils::runtime().spawn_blocking(move || {
                    let _ = remove_community_theme(&slug);
                });
            }
            PreferencesHostSignal::LoadFonts => self.load_fonts(),
            PreferencesHostSignal::BrowseBackgroundImage => self.browse_background(),
        }
    }

    /// Gives every key to the shortcut recorder while it is open, before any shortcut can run. Tab
    /// still moves to its buttons, and Enter and Space press the one that Tab went to. Returns
    /// `None` when nothing is recorded.
    pub(crate) fn record_shortcut_key(
        &self,
        controls: &mut PreferencesLiveControls,
        ev: &KeyEvent,
        tx: &Tx,
    ) -> Option<bool> {
        let mut host = self.prefs.borrow_mut();
        let prefs = host.inner.as_mut()?;
        prefs.recorded_shortcut()?;

        let mods = rune_mods_to_keybindings(ev.mods);
        let key = rune_key_to_vi_keycode(&ev.key);
        if key == Some(KeyCode::Tab) && Modifiers::SHIFT.contains(mods) {
            return Some(false);
        }
        let on_button = tx.focus_visible()
            && tx.focus_within("pref-content-pane")
            && tx.focused() != Some(SHORTCUT_CAPTURE_KEY);
        if on_button && mods.is_empty() && matches!(key, Some(KeyCode::Return | KeyCode::Space)) {
            return Some(false);
        }
        if tx.key_repeat() {
            return Some(true);
        }
        // Another script's letter is stored as the Latin one on the same key, so that the shortcut
        // works in every layout.
        let key = key
            .filter(|key| !matches!(key, KeyCode::Char(ch) if !ch.is_ascii()))
            .or_else(|| {
                resolve_latin_fallback_char(ev, tx.key_base(), tx.physical_key()).map(KeyCode::Char)
            });
        if let Some(key) = key {
            prefs.record_shortcut_key(key, mods);
            controls.sync_from_state(prefs, self.is_dark());
        }
        Some(true)
    }

    /// Tells the daemon and the open sessions about changed settings. Both keep their own copy.
    pub(crate) fn watch_settings(&self) {
        let mut changes = SETTINGS_EVENT_BUS.subscribe();
        let updates = self.updates();
        let mut known = Settings::load();
        boxxy_sys_utils::runtime().spawn(async move {
            // It has none of the keys from the environment yet.
            if try_get_agent().await.is_ok() {
                announce_settings_changed().await;
            }
            while !matches!(changes.recv().await, Err(RecvError::Closed)) {
                while tokio::time::timeout(SETTLE, changes.recv()).await.is_ok() {}
                if updates.is_closed() {
                    return;
                }
                updates.send(LiveEvent::SettingsChanged);
                let current = Settings::load();
                if known.differs_for_agent(&current) {
                    announce_settings_changed().await;
                    updates.send(LiveEvent::Prefs(PrefsUpdate::AgentHasSettings));
                }
                known = current;
            }
        });
    }

    fn pick_vibe_folder(tx: &mut Tx) {
        let options = FileDialogOptions {
            title: "Select Trusted Folder for Vibe Mode".into(),
            ..Default::default()
        };
        tx.open_folder(options, |s: &mut BootstrapState, answer, _tx| {
            let live = s.live.clone();
            match answer {
                Ok(Some(folder)) => live.add_vibe_folder(&folder),
                Ok(None) => {}
                Err(err) => live.notify(
                    "Could not open the folder picker".into(),
                    Some(err.to_string()),
                ),
            }
        });
    }

    fn add_vibe_folder(&self, folder: &Path) {
        let folder = match validate_vibe_trusted_dir(&folder.to_string_lossy()) {
            Ok(folder) => folder,
            Err(why) => return self.notify(why.to_string(), None),
        };
        let settings = Settings::update(|s| {
            if !s.vibe_trusted_dirs.contains(&folder) {
                s.vibe_trusted_dirs.push(folder);
            }
        });
        // Preferences keeps its own copy and would write the old one back.
        if let Some(prefs) = self.prefs.borrow_mut().inner.as_mut() {
            prefs
                .settings
                .vibe_trusted_dirs
                .clone_from(&settings.vibe_trusted_dirs);
            prefs.vibe_dir_error = None;
        }
    }

    fn open_file(&self, path: impl FnOnce() -> std::io::Result<PathBuf> + Send + 'static) {
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn_blocking(move || {
            updates.send(match path() {
                Ok(path) => LiveEvent::Prefs(PrefsUpdate::OpenFile(path)),
                Err(e) => LiveEvent::Notice {
                    title: "Could not create the file".to_string(),
                    body: Some(e.to_string()),
                },
            });
        });
    }

    /// Runs `job` away from the UI thread and shows the title and text it returns.
    fn run_with_notice(&self, job: impl FnOnce() -> (String, Option<String>) + Send + 'static) {
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn(async move {
            let done = tokio::task::spawn_blocking(job).await;
            if let Ok((title, body)) = done {
                updates.send(LiveEvent::Notice { title, body });
            }
            announce_settings_changed().await;
        });
    }

    fn reset_characters(&self) {
        self.run_with_notice(|| {
            let done = reset_to_defaults().and_then(|()| load_characters());
            match done {
                Ok(catalog) => {
                    update_catalog_preserving_claims(catalog);
                    ("Characters reset to defaults.".to_string(), None)
                }
                Err(e) => (
                    "Could not reset the characters".to_string(),
                    Some(e.to_string()),
                ),
            }
        });
    }

    fn restart_agent(&self) {
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn(async move {
            let (title, body) = match boxxy_agent::cli_ops::request_restart().await {
                Ok(()) => ("boxxy-agent is restarting.".to_string(), None),
                Err(e) => (
                    "Could not restart boxxy-agent".to_string(),
                    Some(e.to_string()),
                ),
            };
            updates.send(LiveEvent::Notice { title, body });
        });
    }

    fn run_integration(&self, integration: Integration, job: IntegrationJob) {
        if job != IntegrationJob::Probe {
            let mut rows = self.integrations.borrow_mut();
            rows[integration as usize].start(integration, &job);
        }
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn(async move {
            let steps = updates.clone();
            let result = run_integration(integration, job, move |step| {
                steps.send(LiveEvent::Prefs(PrefsUpdate::IntegrationStep(
                    integration,
                    step,
                )));
            })
            .await;
            updates.send(LiveEvent::Prefs(PrefsUpdate::IntegrationDone(
                integration,
                result,
            )));
        });
    }

    /// Fills the integration rows when their page comes up. A job outlives the dialog, so its
    /// state is kept here. Returns `true` when the page came up.
    pub(crate) fn sync_integrations(&self) -> bool {
        let shown = {
            let mut prefs = self.prefs.borrow_mut();
            let prefs = prefs.inner.as_mut();
            let prefs =
                prefs.filter(|p| p.active_category == PreferencesCategory::DesktopIntegrations);
            if let Some(prefs) = prefs {
                if !self.integrations_shown.get() {
                    for which in Integration::ALL {
                        *prefs.integration_mut(which) =
                            self.integrations.borrow()[which as usize].clone();
                    }
                }
                true
            } else {
                false
            }
        };
        let came_up = !self.integrations_shown.replace(shown) && shown;
        if came_up {
            for which in Integration::ALL {
                self.run_integration(which, IntegrationJob::Probe);
            }
        }
        came_up
    }

    pub(crate) fn handle_prefs_update(&self, update: PrefsUpdate, tx: &mut Tx) {
        match update {
            PrefsUpdate::OpenFile(path) => {
                if let Err(e) = tx.open_path(&path) {
                    self.notify(
                        format!("Could not open {}", path.display()),
                        Some(e.to_string()),
                    );
                }
            }
            PrefsUpdate::OpenUrl(url) => {
                if !boxxy_terminal::open_uri_or_path_with_tx(url, None, tx) {
                    self.notify("Could not open this page in your browser.".into(), None);
                }
            }
            PrefsUpdate::Characters(update) => self.handle_character_update(update, tx),
            PrefsUpdate::PickVibeFolder => Self::pick_vibe_folder(tx),
            PrefsUpdate::AgentHasSettings => {
                let mut win = self.window.borrow_mut();
                let panes = win
                    .tabs
                    .iter_mut()
                    .flat_map(|t| t.terminal.panes.values_mut());
                for pane in panes.filter(|p| p.has_claw_session()) {
                    pane.send_claw(Outgoing::Message(ClawMessage::SettingsInvalidated));
                }
            }
            PrefsUpdate::IntegrationStep(which, step) => {
                self.integrations.borrow_mut()[which as usize].progress(step);
                if let Some(prefs) = self.prefs.borrow_mut().inner.as_mut() {
                    prefs.integration_mut(which).progress(step);
                }
            }
            PrefsUpdate::IntegrationDone(which, result) => {
                self.integrations.borrow_mut()[which as usize].finish(&result);
                if let Some(prefs) = self.prefs.borrow_mut().inner.as_mut() {
                    prefs.integration_mut(which).finish(&result);
                    // Preferences keeps its own copy and would write the old one back.
                    prefs
                        .settings
                        .mcp_servers
                        .clone_from(&Settings::load().mcp_servers);
                }
                if let Some(notice) = result.notice {
                    self.notify(notice, None);
                }
            }
        }
    }

    /// Shows a message over Preferences. Returns `false` when it is closed.
    pub(crate) fn notify_in_preferences(&self, title: &str, body: Option<&str>) -> bool {
        let mut prefs = self.prefs.borrow_mut();
        let Some(prefs) = prefs.inner.as_mut() else {
            return false;
        };
        prefs.toast = Some(DialogToast::new(match body {
            Some(body) => format!("{title}: {body}"),
            None => title.to_string(),
        }));
        true
    }

    pub(crate) fn tick_preferences_toast(&self, now: f64, tx: &mut Tx) -> bool {
        let mut prefs = self.prefs.borrow_mut();
        let Some(prefs) = prefs.inner.as_mut() else {
            return false;
        };
        let changed = DialogToast::tick(&mut prefs.toast, now);
        match prefs.toast.as_ref().and_then(DialogToast::due) {
            Some(due) => tx.wake_at_key(WAKE_PREFS_TOAST, due),
            None if changed => tx.cancel_wake(WAKE_PREFS_TOAST),
            None => {}
        }
        changed
    }
}

#[cfg(test)]
#[path = "live_prefs_tests.rs"]
pub(crate) mod tests;
