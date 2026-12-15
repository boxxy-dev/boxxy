//! Unified Asset Auto-Updater initialization, background polling policy, and
//! modal-deferred, multi-window-deduplicated persistent `AdwToast` lifecycle.

use crate::state::{AppInput, AppWindowInner};
use boxxy_asset_updater::{AssetKey, AssetUpdateRegistry, AssetUpdateService};
use libadwaita as adw;
use libadwaita::prelude::*;
use parking_lot::Mutex;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

/// Process-wide guard ensuring at most one `AppWindow` displays a persistent
/// asset update toast at any time across multi-window sessions.
static PRESENTED_ASSET_TOAST_FINGERPRINT: Mutex<Option<String>> = Mutex::new(None);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AssetToastExitReason {
    /// Default disposition when the user clicks the `×` close button on `AdwToast`.
    UserDismissed,
    /// User clicked the `"Review"` action button on the toast.
    ReviewClicked,
    /// Window closed, setting toggled off, or items updated/acknowledged programmatically.
    ProgrammaticTeardown,
}

#[derive(Clone, Debug)]
pub struct ActiveAssetUpdateToast {
    pub fingerprint: String,
    pub toast: adw::Toast,
    pub exit_reason: Rc<Cell<AssetToastExitReason>>,
}

/// Registers all built-in [`AssetUpdateProvider`](boxxy_asset_updater::AssetUpdateProvider)
/// implementations into the process-wide [`AssetUpdateService`].
///
/// Adding future Store categories (`Themes`, `Skills`, `Shaders`), desktop companions,
/// or third-party plugins requires only registering their provider here.
#[must_use]
pub fn ensure_asset_updater_initialized() -> &'static Arc<AssetUpdateService> {
    if let Some(existing) = AssetUpdateService::try_global() {
        return existing;
    }
    let registry = AssetUpdateRegistry::builder()
        .register(boxxy_store::StoreCharactersProvider::new())
        .register(boxxy_store::StoreThemesProvider::new())
        .register(boxxy_store::StoreSkillsProvider::new())
        .register(boxxy_preferences::GnomeMcpProvider::new())
        .register(boxxy_preferences::GnomeCompanionProvider::new())
        .build();
    let svc = AssetUpdateService::init_global(registry);

    // Whenever a Boxxy Store theme or skill update completes (background or Asset Updates tab),
    // broadcast `Settings::notify_changed()` once so open windows & Preferences refresh live.
    let mut rx = svc.subscribe();
    boxxy_sys_utils::runtime().spawn(async move {
        loop {
            match rx.recv().await {
                Ok(boxxy_asset_updater::AssetUpdateEvent::AssetApplied { key, .. })
                    if key.provider_id == boxxy_store::STORE_THEMES_PROVIDER_ID
                        || key.provider_id == boxxy_store::STORE_SKILLS_PROVIDER_ID =>
                {
                    boxxy_preferences::Settings::notify_changed();
                }
                Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            }
        }
    });

    svc
}

/// Returns `true` when automatic background asset update checks and toasts are enabled.
///
/// Suppressed in `--ephemeral` clean-room runs unless `BOXXY_ASSET_UPDATES_FORCE=1` or
/// `BOXXY_STORE_URL` is explicitly set.
#[must_use]
pub fn is_auto_asset_updates_enabled() -> bool {
    if boxxy_sys_utils::is_ephemeral_mode()
        && !boxxy_sys_utils::env::asset_updates_force()
        && boxxy_sys_utils::env::store_url().is_none()
    {
        return false;
    }
    boxxy_preferences::Settings::load().enable_asset_update_checks
}

/// Starts the single process-wide background asset update poller (`25s` startup delay with `6h`
/// cross-restart cooldown + `12h` periodic interval).
pub fn start_background_poller() {
    let svc = ensure_asset_updater_initialized();
    svc.start_background_poller(Arc::new(is_auto_asset_updates_enabled));
}

fn release_presented_slot(fingerprint: &str) {
    let mut slot = PRESENTED_ASSET_TOAST_FINGERPRINT.lock();
    if slot.as_deref() == Some(fingerprint) {
        *slot = None;
    }
}

/// Dismisses any currently visible asset update toast on `inner` without marking revisions
/// dismissed in `asset_updates_state.json`.
pub fn teardown_active_toast_programmatically(inner: &mut AppWindowInner) {
    if let Some(active) = inner.active_asset_update_toast.take() {
        active
            .exit_reason
            .set(AssetToastExitReason::ProgrammaticTeardown);
        release_presented_slot(&active.fingerprint);
        active.toast.dismiss();
    }
}

/// Evaluates whether this window should present, refresh, or clear a persistent asset update toast.
pub fn check_pending_asset_updates(inner_ref: &Rc<RefCell<AppWindowInner>>) {
    let Ok(mut inner) = inner_ref.try_borrow_mut() else {
        return;
    };

    if inner.force_close.get() || !is_auto_asset_updates_enabled() {
        teardown_active_toast_programmatically(&mut inner);
        return;
    }

    let svc = ensure_asset_updater_initialized();
    let snapshot = svc.snapshot();
    let next_fingerprint = snapshot.unacknowledged_toast_fingerprint();

    // If a toast is already displayed on this window, keep it if unchanged or tear it down if stale.
    if let Some(existing_fp) = inner
        .active_asset_update_toast
        .as_ref()
        .map(|t| t.fingerprint.clone())
    {
        if next_fingerprint.as_deref() == Some(existing_fp.as_str()) {
            return;
        }
        teardown_active_toast_programmatically(&mut inner);
    }

    let Some(fingerprint) = next_fingerprint else {
        return;
    };

    // Never stack a nag toast while Boxxy Store (or any other modal dialog) is open;
    // `connect_visible_dialog_notify` re-evaluates automatically when dialogs close.
    if inner.open_store_dialog.is_some() || inner.window.visible_dialog().is_some() {
        return;
    }

    // Multi-window deduplication: prefer the active window when multiple windows exist.
    if !inner.window.is_active()
        && let Some(app) = inner.window.application()
        && app
            .windows()
            .iter()
            .any(|w| w != &inner.window && w.is_active())
    {
        return;
    }

    {
        let mut slot = PRESENTED_ASSET_TOAST_FINGERPRINT.lock();
        if slot.is_some() {
            return;
        }
        *slot = Some(fingerprint.clone());
    }

    let unack_items: Vec<_> = snapshot.unacknowledged_updates().collect();
    let toast_title = match unack_items.as_slice() {
        [single] => format!("Update available for {}", single.display_name),
        many => format!("{} asset updates available", many.len()),
    };
    let dismiss_targets: Vec<(AssetKey, String)> = unack_items
        .into_iter()
        .map(|u| (u.key.clone(), u.target_revision_id.clone()))
        .collect();

    let toast = adw::Toast::new(&toast_title);
    toast.set_use_markup(false);
    toast.set_timeout(0);
    toast.set_button_label(Some("Review"));

    let exit_reason = Rc::new(Cell::new(AssetToastExitReason::UserDismissed));

    {
        let exit_click = exit_reason.clone();
        let tx_open = inner.tx.clone();
        toast.connect_button_clicked(move |_| {
            exit_click.set(AssetToastExitReason::ReviewClicked);
            let _ = tx_open.send_blocking(AppInput::OpenAssetUpdates { force_check: false });
        });
    }

    {
        let exit_dismiss = exit_reason.clone();
        let force_close = inner.force_close.clone();
        let inner_for_dismiss = Rc::downgrade(inner_ref);
        let fp_for_dismiss = fingerprint.clone();
        toast.connect_dismissed(move |_| {
            release_presented_slot(&fp_for_dismiss);

            if let Some(rc) = inner_for_dismiss.upgrade()
                && let Ok(mut guard) = rc.try_borrow_mut()
                && guard
                    .active_asset_update_toast
                    .as_ref()
                    .is_some_and(|t| t.fingerprint == fp_for_dismiss)
            {
                guard.active_asset_update_toast = None;
            }

            // Record dismissed revisions only when the user explicitly clicked `×` on the toast.
            if exit_dismiss.get() == AssetToastExitReason::UserDismissed && !force_close.get() {
                let svc_bg = ensure_asset_updater_initialized().clone();
                let targets = dismiss_targets.clone();
                boxxy_sys_utils::runtime().spawn(async move {
                    svc_bg.acknowledge_revisions(&targets).await;
                });
            }
        });
    }

    inner.active_asset_update_toast = Some(ActiveAssetUpdateToast {
        fingerprint,
        toast: toast.clone(),
        exit_reason,
    });
    inner.toast_overlay.add_toast(toast);
}
