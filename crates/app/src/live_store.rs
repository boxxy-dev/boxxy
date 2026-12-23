//! Runs what the Boxxy Store asks for: its characters and themes catalogs, pictures, installs,
//! updates and removals. The results come back through `poll`. Skills and asset updates have their
//! own modules.

#![forbid(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};

use boxxy_asset_updater::{AssetKey, AssetUpdateEvent, AssetUpdateService, UpdateSnapshot};
use boxxy_claw_protocol::character_loader::{get_characters_dir, load_characters};
use boxxy_claw_protocol::characters::update_catalog_preserving_claims;
use boxxy_claw_protocol::skill_loader::get_skills_dir;
use boxxy_core_widgets::PortraitImageCache;
use boxxy_store::installer::{
    InstallKind, InstallOutcome, classify_catalog_items, classify_theme_catalog_items,
    install_character_tarball, install_theme_tarball, remove_installed_character,
    remove_installed_theme,
};
use boxxy_store::schema::{
    CharacterCatalogItem, CharactersCatalog, LocalInstallState, ThemeCatalogItem, ThemesCatalog,
};
use boxxy_store::{
    FetchedCatalog, StoreCharactersProvider, StoreClient, StoreDialogState, StoreHostSignal,
    StoreImage, StoreTab, StoreThemeHost, StoreThemesProvider,
};
use boxxy_themes::app_theme::{discover_community_themes, get_app_themes_dir};
use boxxy_window::WindowStoreThemeHost;
use rune::{Pixels, Tx, WakeKey};

use crate::live::{LiveEvent, LiveSession};
use crate::live_store_skills::SkillUpdate;

/// Takes down the dialog's message.
const WAKE_STORE_TOAST: WakeKey = WakeKey::new(0xB0CC_0607);

pub(crate) type InstallStates = HashMap<String, LocalInstallState>;

/// Held while a character changes on the disk and the registry is read again, so that a slower job
/// cannot put back an older registry.
static CHANGING_CHARACTERS: Mutex<()> = Mutex::new(());

/// Held while a theme changes on the disk.
static CHANGING_THEMES: Mutex<()> = Mutex::new(());

pub(crate) enum StoreUpdate {
    /// The check that the dialog asked for is over.
    Checked(UpdateSnapshot),
    Asset(AssetUpdateEvent),
    UpdateIcon {
        path: PathBuf,
        pixels: Option<Pixels>,
    },
    Skill(SkillUpdate),
    Characters {
        fetch: u64,
        look: u64,
        result: Result<Box<(FetchedCatalog<CharactersCatalog>, InstallStates)>, String>,
    },
    CharacterStates {
        look: u64,
        states: InstallStates,
    },
    Image {
        sha256: String,
        pixels: Option<Pixels>,
    },
    /// The job of a character ended. `state` is what is installed now, or `None` after a failure.
    CharacterDone {
        slug: String,
        state: Option<LocalInstallState>,
        message: String,
    },
    Themes {
        fetch: u64,
        look: u64,
        result: Result<Box<(FetchedCatalog<ThemesCatalog>, InstallStates)>, String>,
    },
    ThemeStates {
        look: u64,
        states: InstallStates,
    },
    /// The job of a theme ended. `state` is what is installed now, or `None` after a failure.
    ThemeDone {
        slug: String,
        state: Option<LocalInstallState>,
        message: String,
        then: ThemeStep,
    },
    OpenUrl(String),
    /// The folder exists now.
    OpenFolder(PathBuf),
}

/// What the settings need after the job of a theme.
pub(crate) enum ThemeStep {
    Nothing,
    Apply { local_slug: String },
    Removed { local_slug: String, was_dark: bool },
}

#[derive(Default)]
pub(crate) struct StoreJobs {
    pub(crate) client: RefCell<Option<StoreClient>>,
    /// The last catalog request. Answers to older ones are dropped.
    fetch: Cell<u64>,
    /// The last look at the characters folder. An older one may have missed a change.
    look: Cell<u64>,
    /// The same two for themes.
    theme_fetch: Cell<u64>,
    theme_look: Cell<u64>,
    /// And for skills.
    pub(crate) skill_fetch: Cell<u64>,
    pub(crate) skill_look: Cell<u64>,
    /// The update service of a test, in place of the one of the process.
    pub(crate) service: RefCell<Option<Arc<AssetUpdateService>>>,
    pub(crate) follows_updates: Cell<bool>,
}

pub(crate) fn next(counter: &Cell<u64>) -> u64 {
    counter.set(counter.get() + 1);
    counter.get()
}

impl LiveSession {
    /// Runs what the Store dialog asked for.
    pub(crate) fn run_store_signals(&self) {
        let signals: Vec<StoreHostSignal> = {
            let mut win = self.window.borrow_mut();
            let Some(store) = win.store_dialog.state_mut() else {
                return;
            };
            if store.pending_signals.is_empty() {
                return;
            }
            store.drain_signals()
        };
        for signal in signals {
            match signal {
                StoreHostSignal::FetchCharacters { force } => self.fetch_store_characters(force),
                StoreHostSignal::LoadCharacterImages(images) => self.load_store_images(images),
                StoreHostSignal::InstallCharacter(slug) => {
                    if let Some(item) = self.store_character(&slug) {
                        self.install_store_character(item);
                    }
                }
                StoreHostSignal::RemoveCharacter { slug, local_slug } => {
                    if let Some(item) = self.store_character(&slug) {
                        self.remove_store_character(item, local_slug);
                    }
                }
                StoreHostSignal::FetchThemes { force } => self.fetch_store_themes(force),
                StoreHostSignal::CheckThemes => self.recheck_store_themes(),
                StoreHostSignal::InstallTheme { slug, apply_after } => {
                    if let Some(item) = self.store_theme(&slug) {
                        self.install_store_theme(item, apply_after);
                    }
                }
                StoreHostSignal::RemoveTheme { slug, local_slug } => {
                    if let Some(item) = self.store_theme(&slug) {
                        self.remove_store_theme(item, local_slug);
                    }
                }
                StoreHostSignal::OpenUrl(url) => self.store_update(StoreUpdate::OpenUrl(url)),
                StoreHostSignal::OpenFolder(tab) => self.open_store_folder(tab),
                StoreHostSignal::FetchSkills { force } => self.fetch_store_skills(force),
                StoreHostSignal::CheckSkills => self.recheck_store_skills(),
                StoreHostSignal::InstallSkill(slug) => self.install_store_skill(&slug),
                StoreHostSignal::RemoveSkill { slug, local_slug } => {
                    self.remove_store_skill(&slug, local_slug);
                }
                StoreHostSignal::OpenSkillFolder(folder) => self.open_skill_folder(&folder),
                StoreHostSignal::LoadAssetUpdates => self.load_asset_updates(),
                StoreHostSignal::CheckAssetUpdates => self.check_asset_updates(),
                StoreHostSignal::ApplyAssetUpdates(keys) => self.apply_asset_updates(keys),
                StoreHostSignal::LoadUpdateIcons(paths) => self.load_update_icons(paths),
            }
        }
        // What is known already is shown at once, and can ask for more.
        self.run_store_signals();
    }

    pub(crate) fn handle_store_update(&self, update: StoreUpdate, tx: &mut Tx) {
        match update {
            StoreUpdate::Checked(snapshot) => self.asset_updates_checked(snapshot),
            StoreUpdate::Asset(event) => self.handle_asset_event(event),
            StoreUpdate::UpdateIcon { path, pixels } => {
                self.with_store(|store| store.update_icon_loaded(path, pixels));
            }
            StoreUpdate::Skill(update) => self.handle_skill_update(update),
            StoreUpdate::Characters { fetch, .. } if fetch != self.store.fetch.get() => {}
            StoreUpdate::Characters { look, result, .. } => {
                self.with_store(|store| match result {
                    Ok(found) => {
                        let (fetched, states) = *found;
                        store.show_characters(fetched.catalog, &fetched.source, states);
                    }
                    Err(reason) => store.characters_failed(&reason),
                });
                if look != self.store.look.get() {
                    self.recheck_store_characters();
                }
            }
            StoreUpdate::CharacterStates { look, states } => {
                if look == self.store.look.get() {
                    self.with_store(|store| store.set_character_states(states));
                }
            }
            StoreUpdate::Image { sha256, pixels } => {
                self.with_store(|store| store.character_image_loaded(&sha256, pixels));
            }
            StoreUpdate::CharacterDone {
                slug,
                state,
                message,
            } => {
                next(&self.store.look);
                if state.is_some() {
                    self.asset_changed(&StoreCharactersProvider::asset_key(&slug));
                }
                let unseen = self
                    .window
                    .borrow_mut()
                    .store_dialog
                    .character_done(&slug, state, message);
                if let Some(message) = unseen {
                    self.notify(message, None);
                }
            }
            StoreUpdate::Themes { fetch, .. } if fetch != self.store.theme_fetch.get() => {}
            StoreUpdate::Themes { look, result, .. } => {
                self.with_store(|store| match result {
                    Ok(found) => {
                        let (fetched, states) = *found;
                        store.show_themes(fetched.catalog, &fetched.source, states);
                    }
                    Err(reason) => store.themes_failed(&reason),
                });
                if look != self.store.theme_look.get() {
                    self.recheck_store_themes();
                }
            }
            StoreUpdate::ThemeStates { look, states } => {
                if look == self.store.theme_look.get() {
                    self.with_store(|store| store.set_theme_states(states));
                }
            }
            StoreUpdate::ThemeDone {
                slug,
                state,
                message,
                then,
            } => {
                next(&self.store.theme_look);
                match then {
                    ThemeStep::Nothing => {}
                    ThemeStep::Apply { local_slug } => {
                        WindowStoreThemeHost.apply_theme(&local_slug);
                    }
                    ThemeStep::Removed {
                        local_slug,
                        was_dark,
                    } => WindowStoreThemeHost.theme_removed(&local_slug, was_dark),
                }
                if state.is_some() {
                    self.asset_changed(&StoreThemesProvider::asset_key(&slug));
                }
                let unseen = self
                    .window
                    .borrow_mut()
                    .store_dialog
                    .theme_done(&slug, state, message);
                if let Some(message) = unseen {
                    self.notify(message, None);
                }
            }
            StoreUpdate::OpenUrl(url) => {
                if !boxxy_terminal::open_uri_or_path_with_tx(&url, None, tx) {
                    self.with_store(|store| {
                        store.show_toast("Could not open this page in your browser.".to_string());
                    });
                }
            }
            StoreUpdate::OpenFolder(dir) => {
                if let Err(err) = tx.open_path(&dir) {
                    log::warn!("Failed to open folder {}: {err}", dir.display());
                    let message = "Could not open folder in file manager.".to_string();
                    if self.window.borrow().store_dialog.is_open() {
                        self.with_store(|store| store.show_toast(message));
                    } else {
                        self.notify(message, None);
                    }
                }
            }
        }
        self.run_store_signals();
    }

    /// Takes down an expired message of the dialog. Returns `true` when it went.
    pub(crate) fn tick_store_toast(&self, now: f64, tx: &mut Tx) -> bool {
        let mut win = self.window.borrow_mut();
        let Some(store) = win.store_dialog.state_mut() else {
            return false;
        };
        let changed = store.tick(now);
        match store.due() {
            Some(due) => tx.wake_at_key(WAKE_STORE_TOAST, due),
            None if changed => tx.cancel_wake(WAKE_STORE_TOAST),
            None => {}
        }
        changed
    }

    /// Looks again at which characters are installed while the Store shows them.
    pub(crate) fn recheck_store_characters(&self) {
        let items = match self.window.borrow().store_dialog.state() {
            Some(store) if !store.characters.items.is_empty() => store.characters.items.clone(),
            _ => return,
        };
        let look = next(&self.store.look);
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn_blocking(move || {
            let states = classify_catalog_items(&items);
            updates.send(LiveEvent::Store(StoreUpdate::CharacterStates {
                look,
                states,
            }));
        });
    }

    /// Looks again at which themes are installed while the Store shows them.
    pub(crate) fn recheck_store_themes(&self) {
        let items = match self.window.borrow().store_dialog.state() {
            Some(store) if !store.themes.items.is_empty() => store.themes.items.clone(),
            _ => return,
        };
        let look = next(&self.store.theme_look);
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn_blocking(move || {
            let states = classify_theme_catalog_items(&items);
            updates.send(LiveEvent::Store(StoreUpdate::ThemeStates { look, states }));
        });
    }

    /// Tells the update service that a package changed. It answers with what is left to update.
    pub(crate) fn asset_changed(&self, key: &AssetKey) {
        if let Some(service) = self.asset_service() {
            service.notify_asset_mutated(key);
        }
    }

    pub(crate) fn with_store(&self, f: impl FnOnce(&mut StoreDialogState)) {
        if let Some(store) = self.window.borrow_mut().store_dialog.state_mut() {
            f(store);
        }
    }

    fn store_update(&self, update: StoreUpdate) {
        self.updates().send(LiveEvent::Store(update));
    }

    pub(crate) fn store_client(&self) -> StoreClient {
        let mut client = self.store.client.borrow_mut();
        client.get_or_insert_with(StoreClient::new).clone()
    }

    fn store_character(&self, slug: &str) -> Option<CharacterCatalogItem> {
        let win = self.window.borrow();
        win.store_dialog.state()?.characters.item(slug).cloned()
    }

    fn store_theme(&self, slug: &str) -> Option<ThemeCatalogItem> {
        let win = self.window.borrow();
        win.store_dialog.state()?.themes.item(slug).cloned()
    }

    fn fetch_store_characters(&self, force: bool) {
        let fetch = next(&self.store.fetch);
        let look = self.store.look.get();
        let client = self.store_client();
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn(async move {
            let result = match client.fetch_characters_catalog(force).await {
                Ok(fetched) => tokio::task::spawn_blocking(move || {
                    let states = classify_catalog_items(&fetched.catalog.items);
                    Box::new((fetched, states))
                })
                .await
                .map_err(|e| e.to_string()),
                Err(err) => {
                    log::warn!("Failed to load the Store's characters: {err}");
                    Err(err.to_string())
                }
            };
            updates.send(LiveEvent::Store(StoreUpdate::Characters {
                fetch,
                look,
                result,
            }));
        });
    }

    fn load_store_images(&self, images: Vec<StoreImage>) {
        for image in images {
            let client = self.store_client();
            let updates = self.updates();
            boxxy_sys_utils::runtime().spawn(async move {
                let pixels = match client.fetch_cached_asset(&image.url, &image.sha256).await {
                    Ok(path) => tokio::task::spawn_blocking(move || load_picture(&path))
                        .await
                        .ok()
                        .flatten(),
                    Err(err) => {
                        log::warn!("Failed to load Store picture {}: {err}", image.url);
                        None
                    }
                };
                updates.send(LiveEvent::Store(StoreUpdate::Image {
                    sha256: image.sha256,
                    pixels,
                }));
            });
        }
    }

    fn install_store_character(&self, item: CharacterCatalogItem) {
        let client = self.store_client();
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn(async move {
            let (slug, name) = (item.slug.clone(), item.display_name.clone());
            let download = &item.download;
            let installed = match client
                .download_tarball_verified(
                    &download.tar_gz_url,
                    &download.tar_gz_sha256,
                    download.tar_gz_size,
                )
                .await
            {
                Ok(package) => {
                    change_characters(move || install_character_tarball(&item, &package)).await
                }
                Err(err) => Err(err.to_string()),
            };
            let (state, message) = match installed {
                Ok(outcome) => {
                    let verb = match outcome.kind {
                        InstallKind::FreshInstall => "Installed",
                        InstallKind::Updated => "Updated",
                    };
                    (Some(installed_state(outcome)), format!("{verb} {name}"))
                }
                Err(err) => {
                    log::error!("Failed to install the Store character '{slug}': {err}");
                    (None, format!("Failed to install {name}: {err}"))
                }
            };
            updates.send(LiveEvent::Store(StoreUpdate::CharacterDone {
                slug,
                state,
                message,
            }));
        });
    }

    fn remove_store_character(&self, item: CharacterCatalogItem, local_slug: String) {
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn(async move {
            let name = item.display_name;
            let removed = change_characters(move || remove_installed_character(&local_slug)).await;
            let (state, message) = match removed {
                Ok(()) => (
                    Some(LocalInstallState::NotInstalled),
                    format!("Removed {name}"),
                ),
                Err(err) => {
                    log::error!("Failed to remove the character '{}': {err}", item.slug);
                    (None, format!("Failed to remove {name}: {err}"))
                }
            };
            updates.send(LiveEvent::Store(StoreUpdate::CharacterDone {
                slug: item.slug,
                state,
                message,
            }));
        });
    }

    fn fetch_store_themes(&self, force: bool) {
        let fetch = next(&self.store.theme_fetch);
        let look = self.store.theme_look.get();
        let client = self.store_client();
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn(async move {
            let result = match client.fetch_themes_catalog(force).await {
                Ok(fetched) => tokio::task::spawn_blocking(move || {
                    let states = classify_theme_catalog_items(&fetched.catalog.items);
                    Box::new((fetched, states))
                })
                .await
                .map_err(|e| e.to_string()),
                Err(err) => {
                    log::warn!("Failed to load the Store's themes: {err}");
                    Err(err.to_string())
                }
            };
            updates.send(LiveEvent::Store(StoreUpdate::Themes {
                fetch,
                look,
                result,
            }));
        });
    }

    fn install_store_theme(&self, item: ThemeCatalogItem, apply_after: bool) {
        let client = self.store_client();
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn(async move {
            let (slug, name) = (item.slug.clone(), item.effective_name().to_string());
            let download = &item.download;
            let installed = match client
                .download_theme_tarball_verified(
                    &download.tar_gz_url,
                    &download.tar_gz_sha256,
                    download.tar_gz_size,
                )
                .await
            {
                Ok(package) => change_themes(move || install_theme_tarball(&item, &package)).await,
                Err(err) => Err(err.to_string()),
            };
            let (state, message, then) = match installed {
                Ok(outcome) => {
                    let message = match (outcome.kind, apply_after) {
                        (InstallKind::Updated, _) => format!("Updated {name}"),
                        (InstallKind::FreshInstall, true) => {
                            format!("Installed and applied {name}")
                        }
                        (InstallKind::FreshInstall, false) => format!("Installed {name}"),
                    };
                    let then = if apply_after {
                        ThemeStep::Apply {
                            local_slug: outcome.slug.clone(),
                        }
                    } else {
                        ThemeStep::Nothing
                    };
                    (Some(installed_state(outcome)), message, then)
                }
                Err(err) => {
                    log::error!("Failed to install the Store theme '{slug}': {err}");
                    let message = format!("Failed to install {name}: {err}");
                    (None, message, ThemeStep::Nothing)
                }
            };
            updates.send(LiveEvent::Store(StoreUpdate::ThemeDone {
                slug,
                state,
                message,
                then,
            }));
        });
    }

    fn remove_store_theme(&self, item: ThemeCatalogItem, local_slug: String) {
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn(async move {
            let name = item.effective_name().to_string();
            let folder = local_slug.clone();
            let removed = change_themes(move || remove_installed_theme(&folder)).await;
            let (state, message, then) = match removed {
                Ok(()) => (
                    Some(LocalInstallState::NotInstalled),
                    format!("Removed {name}"),
                    ThemeStep::Removed {
                        local_slug,
                        was_dark: item.is_dark(),
                    },
                ),
                Err(err) => {
                    log::error!("Failed to remove the theme '{}': {err}", item.slug);
                    let message = format!("Failed to remove {name}: {err}");
                    (None, message, ThemeStep::Nothing)
                }
            };
            updates.send(LiveEvent::Store(StoreUpdate::ThemeDone {
                slug: item.slug,
                state,
                message,
                then,
            }));
        });
    }

    pub(crate) fn open_store_folder(&self, tab: StoreTab) {
        self.open_folder(move || match tab {
            StoreTab::Themes => get_app_themes_dir(),
            StoreTab::Skills => get_skills_dir(),
            StoreTab::Characters | StoreTab::Updates => {
                get_characters_dir().unwrap_or_else(|_| boxxy_sys_utils::get_config_dir())
            }
        });
    }

    /// Opens a folder in the file manager, and creates it first when it is missing.
    pub(crate) fn open_folder(&self, dir: impl FnOnce() -> PathBuf + Send + 'static) {
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn_blocking(move || {
            let dir = dir();
            if let Err(err) = std::fs::create_dir_all(&dir) {
                log::warn!("Failed to create {}: {err}", dir.display());
            }
            updates.send(LiveEvent::Store(StoreUpdate::OpenFolder(dir)));
        });
    }
}

pub(crate) fn load_picture(path: &Path) -> Option<Pixels> {
    let decoder = PortraitImageCache::new();
    decoder.load_or_refresh_blocking(path);
    decoder.get_cached(path)
}

pub(crate) fn installed_state(outcome: InstallOutcome) -> LocalInstallState {
    LocalInstallState::Installed {
        local_slug: outcome.slug,
        version: outcome.version,
        modified_locally: false,
    }
}

/// Changes the themes folder away from the UI thread, then reads the themes again so that `view`
/// finds them in memory.
pub(crate) async fn change_themes<T: Send + 'static>(
    change: impl FnOnce() -> Result<T, boxxy_store::StoreError> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(move || {
        let _changing = CHANGING_THEMES
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let done = change().map_err(|e| e.to_string())?;
        let _ = discover_community_themes();
        Ok(done)
    })
    .await
    .unwrap_or_else(|e| Err(e.to_string()))
}

/// Changes the characters folder away from the UI thread, then reads the registry again.
pub(crate) async fn change_characters<T: Send + 'static>(
    change: impl FnOnce() -> Result<T, boxxy_store::StoreError> + Send + 'static,
) -> Result<T, String> {
    tokio::task::spawn_blocking(move || {
        let _changing = CHANGING_CHARACTERS
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let done = change().map_err(|e| e.to_string())?;
        match load_characters() {
            Ok(catalog) => update_catalog_preserving_claims(catalog),
            Err(err) => log::warn!("Failed to load characters: {err:#}"),
        }
        Ok(done)
    })
    .await
    .unwrap_or_else(|e| Err(e.to_string()))
}
