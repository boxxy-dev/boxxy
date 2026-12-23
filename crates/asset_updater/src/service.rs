//! Process-wide [`AssetUpdateService`] orchestrating single-flight checks, zero-network
//! inventory gating, bounded concurrent batch updates, dismissal synchronization,
//! and reactive UI event broadcasting.

use crate::github::GitHubReleaseClient;
use crate::model::{ApplyOutcome, AssetKey, AvailableAssetUpdate, UpdateError, UpdateSnapshot};
use crate::provider::{AssetUpdateProvider, CheckContext, CheckTrigger, ProgressSink};
use crate::registry::AssetUpdateRegistry;
use crate::store::AssetUpdateStateStore;
use futures_util::future::join_all;
use parking_lot::{Mutex, RwLock};
use rand::RngExt as _;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tokio::sync::{Mutex as AsyncMutex, Semaphore, broadcast};

const STARTUP_SETTLE_DELAY: Duration = Duration::from_secs(25);
const POLL_BASE_INTERVAL_SECS: u64 = 12 * 3600; // 12 hours
const BACKGROUND_COOLDOWN_SECS: u64 = 6 * 3600; // 6 hours across restarts
const POLL_JITTER_MAX_SECS: u64 = 10 * 60; // 0..10 minutes
const MAX_CONCURRENT_APPLIES: usize = 2;

/// Live events emitted by [`AssetUpdateService`] to keep open dialogs and toast controllers synchronized.
#[derive(Debug, Clone)]
pub enum AssetUpdateEvent {
    SnapshotUpdated(UpdateSnapshot),
    AssetProgress {
        key: AssetKey,
        message: String,
    },
    AssetApplied {
        key: AssetKey,
        outcome: ApplyOutcome,
    },
    AssetFailed {
        key: AssetKey,
        error: String,
    },
}

static GLOBAL_SERVICE: OnceLock<Arc<AssetUpdateService>> = OnceLock::new();

struct InFlightApplyGuard<'a> {
    svc: &'a AssetUpdateService,
    key: AssetKey,
}

impl Drop for InFlightApplyGuard<'_> {
    fn drop(&mut self) {
        self.svc.in_flight_applies.lock().remove(&self.key);
    }
}

/// Central coordinator for discovering, dismissing, and applying asset updates.
pub struct AssetUpdateService {
    registry: AssetUpdateRegistry,
    store: AssetUpdateStateStore,
    github: GitHubReleaseClient,
    snapshot: RwLock<UpdateSnapshot>,
    check_lock: AsyncMutex<()>,
    in_flight_applies: Mutex<HashSet<AssetKey>>,
    apply_semaphore: Arc<Semaphore>,
    events_tx: broadcast::Sender<AssetUpdateEvent>,
    poller_started: AtomicBool,
}

impl AssetUpdateService {
    /// Constructs a standalone [`AssetUpdateService`] (used directly in unit tests or via [`Self::init_global`]).
    #[must_use]
    pub fn new(registry: AssetUpdateRegistry) -> Arc<Self> {
        let store = AssetUpdateStateStore::new();
        let github = GitHubReleaseClient::new(store.clone());
        Self::with_dependencies(registry, store, github)
    }

    #[must_use]
    pub fn with_dependencies(
        registry: AssetUpdateRegistry,
        store: AssetUpdateStateStore,
        github: GitHubReleaseClient,
    ) -> Arc<Self> {
        let (events_tx, _) = broadcast::channel(64);
        Arc::new(Self {
            registry,
            store,
            github,
            snapshot: RwLock::new(UpdateSnapshot::default()),
            check_lock: AsyncMutex::new(()),
            in_flight_applies: Mutex::new(HashSet::new()),
            apply_semaphore: Arc::new(Semaphore::new(MAX_CONCURRENT_APPLIES)),
            events_tx,
            poller_started: AtomicBool::new(false),
        })
    }

    /// Initializes the process-wide singleton if not yet initialized, returning a reference to it.
    pub fn init_global(registry: AssetUpdateRegistry) -> &'static Arc<Self> {
        GLOBAL_SERVICE.get_or_init(|| Self::new(registry))
    }

    /// Returns the process-wide singleton if [`Self::init_global`] has been called.
    #[must_use]
    pub fn try_global() -> Option<&'static Arc<Self>> {
        GLOBAL_SERVICE.get()
    }

    #[must_use]
    pub const fn github_client(&self) -> &GitHubReleaseClient {
        &self.github
    }

    #[must_use]
    pub const fn store(&self) -> &AssetUpdateStateStore {
        &self.store
    }

    #[must_use]
    pub fn snapshot(&self) -> UpdateSnapshot {
        self.snapshot.read().clone()
    }

    /// Returns a currently cached pending update for `key`, if one was already discovered.
    #[must_use]
    pub fn pending_update_for(&self, key: &AssetKey) -> Option<AvailableAssetUpdate> {
        self.snapshot
            .read()
            .available
            .iter()
            .find(|u| &u.key == key)
            .cloned()
    }

    #[must_use]
    pub fn is_applying(&self, key: &AssetKey) -> bool {
        self.in_flight_applies.lock().contains(key)
    }

    #[must_use]
    pub fn subscribe(&self) -> broadcast::Receiver<AssetUpdateEvent> {
        self.events_tx.subscribe()
    }

    /// Runs a single-flight check across all registered providers that report installed assets.
    pub async fn check_all(&self, trigger: CheckTrigger) -> UpdateSnapshot {
        let _guard = self.check_lock.lock().await;

        let providers = self.registry.providers();
        if providers.is_empty() {
            let mut snap = self.snapshot.write();
            snap.has_completed_check = true;
            let out = snap.clone();
            drop(snap);
            let _ = self
                .events_tx
                .send(AssetUpdateEvent::SnapshotUpdated(out.clone()));
            return out;
        }

        // 1. Fast zero-network local inventory filter
        let inventory_checks = providers.iter().map(|p| {
            let p = p.clone();
            async move { (p.clone(), p.has_installed_assets().await) }
        });
        let active_providers: Vec<Arc<dyn AssetUpdateProvider>> = join_all(inventory_checks)
            .await
            .into_iter()
            .filter_map(|(p, installed)| installed.then_some(p))
            .collect();

        let mut discovered = Vec::new();
        if !active_providers.is_empty() {
            let ctx = CheckContext {
                trigger,
                force_refresh: trigger.is_manual(),
                github: self.github.clone(),
            };

            let check_futs = active_providers.into_iter().map(|provider| {
                let ctx = ctx.clone();
                async move {
                    let id = provider.id();
                    match provider.check_updates(&ctx).await {
                        Ok(items) => items,
                        Err(err) => {
                            log::debug!("Asset update check skipped/failed for '{id}': {err}");
                            Vec::new()
                        }
                    }
                }
            });

            for batch in join_all(check_futs).await {
                discovered.extend(batch);
            }
        }

        // Deterministic sort: Category -> Display Name (case-insensitive) -> AssetKey
        discovered.sort_by(|a, b| {
            a.category
                .cmp(&b.category)
                .then_with(|| {
                    a.display_name
                        .to_ascii_lowercase()
                        .cmp(&b.display_name.to_ascii_lowercase())
                })
                .then_with(|| a.key.cmp(&b.key))
        });

        let dismissed = self.store.dismissed_revisions_snapshot();
        let unacknowledged_keys: HashSet<AssetKey> = discovered
            .iter()
            .filter(|u| {
                dismissed
                    .get(&u.key.storage_key())
                    .is_none_or(|rev| rev != &u.target_revision_id)
            })
            .map(|u| u.key.clone())
            .collect();

        let now_secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        self.store.record_last_checked(now_secs).await;

        let next_snapshot = UpdateSnapshot {
            available: discovered,
            unacknowledged_keys,
            has_completed_check: true,
        };
        *self.snapshot.write() = next_snapshot.clone();
        let _ = self
            .events_tx
            .send(AssetUpdateEvent::SnapshotUpdated(next_snapshot.clone()));
        next_snapshot
    }

    /// Applies a single update by key, guarding against concurrent duplicate installations.
    ///
    /// # Errors
    /// Returns [`UpdateError`] if the asset is already updating, no longer pending, or installation fails.
    pub async fn apply_one(self: &Arc<Self>, key: &AssetKey) -> Result<ApplyOutcome, UpdateError> {
        let update = self
            .pending_update_for(key)
            .ok_or_else(|| UpdateError::NotFound(key.to_string()))?;
        let provider = self
            .registry
            .get(&key.provider_id)
            .cloned()
            .ok_or_else(|| UpdateError::NotFound(key.provider_id.clone()))?;

        {
            let mut in_flight = self.in_flight_applies.lock();
            if !in_flight.insert(key.clone()) {
                return Err(UpdateError::AlreadyInFlight(update.display_name));
            }
        }

        let _in_flight_guard = InFlightApplyGuard {
            svc: self,
            key: key.clone(),
        };

        let _permit = self
            .apply_semaphore
            .clone()
            .acquire_owned()
            .await
            .map_err(|_| UpdateError::Install("Update semaphore closed".to_string()))?;

        let tx_prog = self.events_tx.clone();
        let key_prog = key.clone();
        let sink = ProgressSink::new(move |msg| {
            let _ = tx_prog.send(AssetUpdateEvent::AssetProgress {
                key: key_prog.clone(),
                message: msg.to_string(),
            });
        });

        match provider.apply_update(&update, sink).await {
            Ok(outcome) => {
                self.store.clear_dismissed(key).await;
                self.prune_key_from_snapshot(key);
                let _ = self.events_tx.send(AssetUpdateEvent::AssetApplied {
                    key: key.clone(),
                    outcome: outcome.clone(),
                });
                let _ = self
                    .events_tx
                    .send(AssetUpdateEvent::SnapshotUpdated(self.snapshot()));
                Ok(outcome)
            }
            Err(err) => {
                let _ = self.events_tx.send(AssetUpdateEvent::AssetFailed {
                    key: key.clone(),
                    error: err.to_string(),
                });
                Err(err)
            }
        }
    }

    /// Applies a batch of updates with bounded concurrency (`MAX_CONCURRENT_APPLIES = 2`),
    /// isolating individual failures so remaining items complete normally.
    pub async fn apply_many(
        self: &Arc<Self>,
        keys: Vec<AssetKey>,
    ) -> Vec<(AssetKey, Result<ApplyOutcome, UpdateError>)> {
        let futs = keys.into_iter().map(|key| {
            let svc = self.clone();
            async move {
                let res = svc.apply_one(&key).await;
                (key, res)
            }
        });
        join_all(futs).await
    }

    /// Marks the given `(key, target_revision_id)` pairs as acknowledged/dismissed so the
    /// persistent background toast stays quiet until a newer revision arrives.
    pub async fn acknowledge_revisions(&self, items: &[(AssetKey, String)]) {
        if items.is_empty() {
            return;
        }
        self.store.dismiss_revisions(items).await;

        let next_snap = {
            let mut snap = self.snapshot.write();
            let mut changed = false;
            for (key, rev) in items {
                let matches_current = snap
                    .available
                    .iter()
                    .any(|u| &u.key == key && &u.target_revision_id == rev);
                if matches_current && snap.unacknowledged_keys.remove(key) {
                    changed = true;
                }
            }
            changed.then(|| snap.clone())
        };

        if let Some(updated) = next_snap {
            let _ = self
                .events_tx
                .send(AssetUpdateEvent::SnapshotUpdated(updated));
        }
    }

    /// Acknowledges all currently available updates in the snapshot.
    pub async fn acknowledge_all_current(&self) {
        let pairs: Vec<(AssetKey, String)> = {
            let snap = self.snapshot.read();
            snap.available
                .iter()
                .map(|u| (u.key.clone(), u.target_revision_id.clone()))
                .collect()
        };
        self.acknowledge_revisions(&pairs).await;
    }

    /// Called by manual management UIs (`BoxxyStoreDialog`, `Preferences → Desktop Integrations`)
    /// after installing, updating, or removing an asset out-of-band. Immediately prunes `key`
    /// from the pending snapshot and notifies toast/dialog listeners.
    pub fn notify_asset_mutated(self: &Arc<Self>, key: &AssetKey) {
        let removed = self.prune_key_from_snapshot(key);
        let store = self.store.clone();
        let key_owned = key.clone();
        boxxy_sys_utils::runtime().spawn(async move {
            store.clear_dismissed(&key_owned).await;
        });
        if removed {
            let _ = self
                .events_tx
                .send(AssetUpdateEvent::SnapshotUpdated(self.snapshot()));
        }
    }

    fn prune_key_from_snapshot(&self, key: &AssetKey) -> bool {
        let mut snap = self.snapshot.write();
        let before = snap.available.len();
        snap.available.retain(|u| &u.key != key);
        snap.unacknowledged_keys.remove(key);
        snap.available.len() != before
    }

    /// Returns `true` if a background poll should run at `now_epoch_secs`.
    ///
    /// Skips redundant network checks on rapid app restarts when the last check completed
    /// less than [`BACKGROUND_COOLDOWN_SECS`] (6 hours) ago, unless `force` is `true`
    /// (`BOXXY_ASSET_UPDATES_FORCE=1`).
    #[must_use]
    pub fn should_run_background_check(&self, now_epoch_secs: u64, force: bool) -> bool {
        if force {
            return true;
        }
        self.store
            .last_checked_epoch_secs()
            .is_none_or(|last| now_epoch_secs.saturating_sub(last) >= BACKGROUND_COOLDOWN_SECS)
    }

    /// Starts the single process-wide background asset update poller on `boxxy_sys_utils::runtime()`.
    ///
    /// Safe to call multiple times across multi-window launches; only the first call spawns the task.
    pub fn start_background_poller(
        self: &Arc<Self>,
        is_enabled: Arc<dyn Fn() -> bool + Send + Sync>,
    ) {
        if self.poller_started.swap(true, Ordering::AcqRel) {
            return;
        }
        let svc = self.clone();
        boxxy_sys_utils::runtime().spawn(async move {
            tokio::time::sleep(STARTUP_SETTLE_DELAY).await;
            loop {
                if is_enabled() {
                    let now_secs = SystemTime::now()
                        .duration_since(UNIX_EPOCH)
                        .map_or(0, |d| d.as_secs());
                    let force = boxxy_sys_utils::env::asset_updates_force();
                    if svc.should_run_background_check(now_secs, force) {
                        let _ = svc.check_all(CheckTrigger::Background).await;
                    } else {
                        log::debug!(
                            "Skipping background asset update check (within 6h restart cooldown)"
                        );
                    }
                }
                let jitter = rand::rng().random_range(0_u64..POLL_JITTER_MAX_SECS);
                tokio::time::sleep(Duration::from_secs(POLL_BASE_INTERVAL_SECS + jitter)).await;
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{AssetCategory, AssetIcon, ManualManageTarget, PostUpdateAction};
    use async_trait::async_trait;
    use std::sync::atomic::AtomicUsize;

    struct SyntheticProvider {
        id: &'static str,
        installed: bool,
        checks_called: Arc<AtomicUsize>,
        applies_called: Arc<AtomicUsize>,
        revision: Mutex<String>,
        fail_apply: bool,
    }

    #[async_trait]
    impl AssetUpdateProvider for SyntheticProvider {
        fn id(&self) -> &'static str {
            self.id
        }

        fn category(&self) -> AssetCategory {
            AssetCategory::StoreCharacters
        }

        async fn has_installed_assets(&self) -> bool {
            self.installed
        }

        async fn check_updates(
            &self,
            _ctx: &CheckContext,
        ) -> Result<Vec<AvailableAssetUpdate>, UpdateError> {
            self.checks_called.fetch_add(1, Ordering::SeqCst);
            let rev = self.revision.lock().clone();
            Ok(vec![AvailableAssetUpdate {
                key: AssetKey::new(self.id, "synthetic-item"),
                category: AssetCategory::StoreCharacters,
                display_name: format!("Item ({})", self.id),
                icon: AssetIcon::Symbolic("boxxy-boxxyclaw-symbolic"),
                current_version: "1.0.0".to_string(),
                target_version: "1.1.0".to_string(),
                target_revision_id: rev,
                change_summary: Some("Synthetic change".to_string()),
                details_url: Some("https://example.com/item".to_string()),
                download_size_bytes: Some(1024),
                has_local_modifications: false,
                manage_target: ManualManageTarget::ExternalUrl {
                    url: "https://example.com".to_string(),
                },
                provider_payload: serde_json::Value::Null,
            }])
        }

        async fn apply_update(
            &self,
            _update: &AvailableAssetUpdate,
            progress: ProgressSink,
        ) -> Result<ApplyOutcome, UpdateError> {
            self.applies_called.fetch_add(1, Ordering::SeqCst);
            progress.report("Installing synthetic asset…");
            if self.fail_apply {
                return Err(UpdateError::Install("synthetic failure".to_string()));
            }
            Ok(ApplyOutcome {
                installed_version: "1.1.0".to_string(),
                post_action: PostUpdateAction::None,
            })
        }
    }

    #[tokio::test]
    async fn skips_uninstalled_providers_and_handles_dismissal_and_mutation() {
        let tmp = tempfile::tempdir().unwrap();
        let store = AssetUpdateStateStore::with_path(tmp.path().join("state.json"));
        let github = GitHubReleaseClient::with_api_base("http://127.0.0.1:9", store.clone());

        let uninstalled_checks = Arc::new(AtomicUsize::new(0));
        let installed_checks = Arc::new(AtomicUsize::new(0));
        let applies = Arc::new(AtomicUsize::new(0));

        let active_provider = Arc::new(SyntheticProvider {
            id: "mock.active",
            installed: true,
            checks_called: installed_checks.clone(),
            applies_called: applies.clone(),
            revision: Mutex::new("sha-v1".to_string()),
            fail_apply: false,
        });
        let inactive_provider = SyntheticProvider {
            id: "mock.uninstalled",
            installed: false,
            checks_called: uninstalled_checks.clone(),
            applies_called: Arc::new(AtomicUsize::new(0)),
            revision: Mutex::new("sha-v1".to_string()),
            fail_apply: false,
        };

        let mut builder = AssetUpdateRegistry::builder();
        builder.register_arc(active_provider.clone());
        let registry = builder.register(inactive_provider).build();
        let svc = AssetUpdateService::with_dependencies(registry, store, github);

        let snap = svc.check_all(CheckTrigger::Background).await;
        assert_eq!(
            uninstalled_checks.load(Ordering::SeqCst),
            0,
            "uninstalled provider must make zero remote check calls"
        );
        assert_eq!(installed_checks.load(Ordering::SeqCst), 1);
        assert_eq!(snap.available.len(), 1);
        assert_eq!(snap.unacknowledged_count(), 1);

        // Dismissing silences unacknowledged toast count while keeping item in `available`
        svc.acknowledge_all_current().await;
        assert_eq!(svc.snapshot().available.len(), 1);
        assert_eq!(svc.snapshot().unacknowledged_count(), 0);
        assert!(svc.snapshot().unacknowledged_toast_fingerprint().is_none());

        // Bumping upstream revision immediately re-surfaces unacknowledged status!
        *active_provider.revision.lock() = "sha-v2".to_string();
        let snap2 = svc.check_all(CheckTrigger::Background).await;
        assert_eq!(snap2.unacknowledged_count(), 1);

        // Manual out-of-band update prunes the item immediately
        let key = AssetKey::new("mock.active", "synthetic-item");
        svc.notify_asset_mutated(&key);
        assert!(svc.snapshot().is_empty());
    }

    #[tokio::test]
    async fn batch_apply_isolates_partial_failures() {
        let tmp = tempfile::tempdir().unwrap();
        let store = AssetUpdateStateStore::with_path(tmp.path().join("state.json"));
        let github = GitHubReleaseClient::with_api_base("http://127.0.0.1:9", store.clone());

        let ok_provider = SyntheticProvider {
            id: "mock.ok",
            installed: true,
            checks_called: Arc::new(AtomicUsize::new(0)),
            applies_called: Arc::new(AtomicUsize::new(0)),
            revision: Mutex::new("rev1".to_string()),
            fail_apply: false,
        };
        let fail_provider = SyntheticProvider {
            id: "mock.fail",
            installed: true,
            checks_called: Arc::new(AtomicUsize::new(0)),
            applies_called: Arc::new(AtomicUsize::new(0)),
            revision: Mutex::new("rev1".to_string()),
            fail_apply: true,
        };

        let registry = AssetUpdateRegistry::builder()
            .register(ok_provider)
            .register(fail_provider)
            .build();
        let svc = AssetUpdateService::with_dependencies(registry, store, github);

        let snap = svc.check_all(CheckTrigger::Manual).await;
        assert_eq!(snap.available.len(), 2);

        let results = svc
            .apply_many(vec![
                AssetKey::new("mock.ok", "synthetic-item"),
                AssetKey::new("mock.fail", "synthetic-item"),
            ])
            .await;
        assert_eq!(results.len(), 2);
        assert!(results[0].1.is_ok());
        assert!(results[1].1.is_err());

        // `mock.ok` was pruned while `mock.fail` remains pending for retry
        let remaining = svc.snapshot();
        assert_eq!(remaining.available.len(), 1);
        assert_eq!(remaining.available[0].key.provider_id, "mock.fail");
    }

    #[tokio::test]
    async fn background_cooldown_skips_rapid_restarts_unless_forced() {
        let tmp = tempfile::tempdir().unwrap();
        let store = AssetUpdateStateStore::with_path(tmp.path().join("state.json"));
        let github = GitHubReleaseClient::with_api_base("http://127.0.0.1:9", store.clone());
        let svc = AssetUpdateService::with_dependencies(
            AssetUpdateRegistry::default(),
            store.clone(),
            github,
        );

        let t0 = 1_800_000_000;
        // First run with no prior check always runs
        assert!(svc.should_run_background_check(t0, false));

        // Recording a check suppresses background checks within 6h unless forced
        store.record_last_checked(t0).await;
        assert!(!svc.should_run_background_check(t0 + 60, false));
        assert!(!svc.should_run_background_check(t0 + BACKGROUND_COOLDOWN_SECS - 1, false));
        assert!(svc.should_run_background_check(t0 + 60, true));

        // Once 6h have elapsed, background checks resume normally
        assert!(svc.should_run_background_check(t0 + BACKGROUND_COOLDOWN_SECS, false));
    }
}
