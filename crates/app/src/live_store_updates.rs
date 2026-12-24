//! Connects the asset update service with the Store's **Asset Updates** tab and with the message
//! that says updates are ready.

#![forbid(unsafe_code)]

use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

use boxxy_asset_updater::{
    AssetKey, AssetUpdateEvent, AssetUpdateService, CheckTrigger, UpdateError, UpdateSnapshot,
};
use boxxy_settings::Settings;
use boxxy_store::{
    STORE_CHARACTERS_PROVIDER_ID, STORE_SKILLS_PROVIDER_ID, STORE_THEMES_PROVIDER_ID, StoreAction,
    StoreOpenRequest, StoreTab,
};
use boxxy_window::{WindowAction, auto_asset_updates_enabled};
use tokio::sync::broadcast::error::RecvError;

use crate::live::{LiveEvent, LiveSession};
use crate::live_store::{StoreUpdate, change_characters, change_themes, load_picture};
use crate::windows;

/// Which of the updates are being installed.
fn applying(
    service: Option<&Arc<AssetUpdateService>>,
    snapshot: &UpdateSnapshot,
) -> HashSet<AssetKey> {
    let keys = snapshot.available.iter().map(|update| &update.key);
    keys.filter(|key| service.is_some_and(|s| s.is_applying(key)))
        .cloned()
        .collect()
}

/// Reads an updated package again, so that `view` finds it in memory.
async fn reload_package(key: &AssetKey) {
    let done = match key.provider_id.as_str() {
        STORE_CHARACTERS_PROVIDER_ID => change_characters(|| Ok::<_, String>(())).await,
        STORE_THEMES_PROVIDER_ID => change_themes(|| Ok(())).await,
        _ => Ok(()),
    };
    if let Err(err) = done {
        log::warn!("Failed to reload {key}: {err}");
    }
    if [STORE_THEMES_PROVIDER_ID, STORE_SKILLS_PROVIDER_ID].contains(&key.provider_id.as_str()) {
        Settings::notify_changed();
    }
}

impl LiveSession {
    pub(crate) fn asset_service(&self) -> Option<Arc<AssetUpdateService>> {
        let own = self.store.service.borrow().clone();
        own.or_else(|| AssetUpdateService::try_global().cloned())
    }

    /// Follows the service once it runs, and tells it which updates the user has seen. Returns
    /// `true` when the message went away.
    pub(crate) fn poll_asset_updates(&self) -> bool {
        // One window tells about them.
        if !self.store.follows_updates.get()
            && windows::is_first(self)
            && let Some(service) = self.asset_service()
        {
            self.store.follows_updates.set(true);
            self.follow_asset_updates(&service);
        }
        let mut win = self.window.borrow_mut();
        if win.store_dialog.take_saw_updates() {
            self.acknowledge_asset_updates();
        }
        let hide = win.asset_updates_toast.is_visible() && !auto_asset_updates_enabled();
        if hide {
            win.asset_updates_toast.hide();
        }
        hide
    }

    fn follow_asset_updates(&self, service: &Arc<AssetUpdateService>) {
        let mut events = service.subscribe();
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn(async move {
            loop {
                match events.recv().await {
                    Ok(event) => {
                        if let AssetUpdateEvent::AssetApplied { key, .. } = &event {
                            reload_package(key).await;
                        }
                        updates.send(LiveEvent::Store(StoreUpdate::Asset(event)));
                    }
                    Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => break,
                }
            }
        });
        self.sync_asset_toast(&service.snapshot());
    }

    /// Keeps the message quiet about these updates until there are newer ones.
    pub(crate) fn acknowledge_asset_updates(&self) {
        if let Some(service) = self.asset_service() {
            boxxy_sys_utils::runtime().spawn(async move {
                service.acknowledge_all_current().await;
            });
        }
    }

    fn sync_asset_toast(&self, snapshot: &UpdateSnapshot) {
        let mut win = self.window.borrow_mut();
        let store = win.store_dialog.state();
        let seen = store.is_some_and(|s| s.active_tab == StoreTab::Updates);
        if auto_asset_updates_enabled() {
            win.asset_updates_toast.sync_from_snapshot(snapshot);
        }
        if seen {
            win.asset_updates_toast.dismiss();
        }
    }

    pub(crate) fn handle_asset_event(&self, event: AssetUpdateEvent) {
        match event {
            AssetUpdateEvent::SnapshotUpdated(snapshot) => {
                self.sync_asset_toast(&snapshot);
                let applying = applying(self.asset_service().as_ref(), &snapshot);
                self.with_store(|store| store.show_updates(snapshot, &applying));
            }
            AssetUpdateEvent::AssetProgress { key, message } => {
                self.with_store(|store| store.update_progress(&key, message));
            }
            AssetUpdateEvent::AssetApplied { key, outcome } => {
                self.with_store(|store| store.update_applied(&key, outcome));
                match key.provider_id.as_str() {
                    STORE_CHARACTERS_PROVIDER_ID => self.recheck_store_characters(),
                    STORE_THEMES_PROVIDER_ID => self.recheck_store_themes(),
                    STORE_SKILLS_PROVIDER_ID => self.recheck_store_skills(),
                    _ => {}
                }
            }
            AssetUpdateEvent::AssetFailed { key, error } => {
                if self.window.borrow().store_dialog.is_open() {
                    self.with_store(|store| store.update_failed(&key, error));
                    return;
                }
                let update = self
                    .asset_service()
                    .and_then(|service| service.pending_update_for(&key));
                let name = update.map_or(key.item_id, |update| update.display_name);
                self.notify(format!("Failed updating {name}"), Some(error));
            }
        }
    }

    pub(crate) fn asset_updates_checked(&self, snapshot: UpdateSnapshot) {
        self.sync_asset_toast(&snapshot);
        let applying = applying(self.asset_service().as_ref(), &snapshot);
        self.with_store(|store| store.updates_checked(snapshot, &applying));
    }

    /// Shows what the service knows already.
    pub(crate) fn load_asset_updates(&self) {
        let service = self.asset_service();
        let snapshot = service.as_ref().map_or_default(|s| s.snapshot());
        self.sync_asset_toast(&snapshot);
        let applying = applying(service.as_ref(), &snapshot);
        self.with_store(|store| store.show_updates(snapshot, &applying));
    }

    pub(crate) fn check_asset_updates(&self) {
        let updates = self.updates();
        let service = self.asset_service();
        boxxy_sys_utils::runtime().spawn(async move {
            let snapshot = match service {
                Some(service) => service.check_all(CheckTrigger::Manual).await,
                None => UpdateSnapshot::default(),
            };
            updates.send(LiveEvent::Store(StoreUpdate::Checked(snapshot)));
        });
    }

    pub(crate) fn apply_asset_updates(&self, keys: Vec<AssetKey>) {
        let Some(service) = self.asset_service() else {
            return;
        };
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn(async move {
            for (key, result) in service.apply_many(keys).await {
                // The service reports every other end itself.
                if let Err(err @ UpdateError::NotFound(_)) = result {
                    let error = err.to_string();
                    let event = AssetUpdateEvent::AssetFailed { key, error };
                    updates.send(LiveEvent::Store(StoreUpdate::Asset(event)));
                }
            }
        });
    }

    pub(crate) fn load_update_icons(&self, paths: Vec<PathBuf>) {
        for path in paths {
            let updates = self.updates();
            boxxy_sys_utils::runtime().spawn_blocking(move || {
                let pixels = load_picture(&path);
                updates.send(LiveEvent::Store(StoreUpdate::UpdateIcon { path, pixels }));
            });
        }
    }

    /// Opens the Asset Updates tab and looks for new ones.
    pub(crate) fn open_asset_updates(&self) {
        self.handle_window_action(WindowAction::OpenStore(StoreOpenRequest::Updates));
        self.handle_window_action(WindowAction::Store(StoreAction::CheckAssetUpdates));
    }
}
