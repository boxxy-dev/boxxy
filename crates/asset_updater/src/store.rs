//! Atomic JSON persistence for GitHub `ETag` caches and dismissed update revisions
//! (`<config_dir>/cache/asset_updates_state.json`).

use crate::model::AssetKey;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

const STATE_SCHEMA_VERSION: u32 = 1;
static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Cached GitHub release metadata paired with its HTTP `ETag` so `304 Not Modified`
/// responses spend zero GitHub API rate-limit quota and zero extra requests.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct CachedGitHubEntry {
    pub etag: String,
    pub release_json: String,
    pub resolved_commit: String,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub manifest_json: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct PersistedState {
    #[serde(default = "default_schema_version")]
    schema_version: u32,
    #[serde(default)]
    last_checked_epoch_secs: Option<u64>,
    #[serde(default)]
    dismissed_revisions: BTreeMap<String, String>,
    #[serde(default)]
    github_etags: BTreeMap<String, CachedGitHubEntry>,
}

const fn default_schema_version() -> u32 {
    STATE_SCHEMA_VERSION
}

impl Default for PersistedState {
    fn default() -> Self {
        Self {
            schema_version: STATE_SCHEMA_VERSION,
            last_checked_epoch_secs: None,
            dismissed_revisions: BTreeMap::new(),
            github_etags: BTreeMap::new(),
        }
    }
}

struct CachedMemorySlot {
    loaded_from: PathBuf,
    state: PersistedState,
}

enum PathSource {
    ActiveConfigDir,
    Fixed(PathBuf),
}

/// Thread-safe persistent store for `ETag` caches and dismissed asset update revisions.
#[derive(Clone)]
pub struct AssetUpdateStateStore {
    inner: Arc<(PathSource, Mutex<Option<CachedMemorySlot>>)>,
}

impl Default for AssetUpdateStateStore {
    fn default() -> Self {
        Self::new()
    }
}

impl AssetUpdateStateStore {
    /// Creates a store backed by `<config_dir>/cache/asset_updates_state.json`, automatically
    /// tracking changes to `boxxy_sys_utils::get_config_dir()`.
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Arc::new((PathSource::ActiveConfigDir, Mutex::new(None))),
        }
    }

    /// Creates a store pinned to an explicit file path (ideal for isolated unit tests).
    #[must_use]
    pub fn with_path(path: PathBuf) -> Self {
        Self {
            inner: Arc::new((PathSource::Fixed(path), Mutex::new(None))),
        }
    }

    #[must_use]
    pub fn resolve_path(&self) -> PathBuf {
        match &self.inner.0 {
            PathSource::ActiveConfigDir => boxxy_sys_utils::get_config_dir()
                .join("cache")
                .join("asset_updates_state.json"),
            PathSource::Fixed(p) => p.clone(),
        }
    }

    fn with_state<R>(&self, f: impl FnOnce(&PersistedState) -> R) -> R {
        let target_path = self.resolve_path();
        let mut guard = self.inner.1.lock();
        let needs_load = guard
            .as_ref()
            .is_none_or(|slot| slot.loaded_from != target_path);
        if needs_load {
            let loaded = read_state_from_disk(&target_path);
            *guard = Some(CachedMemorySlot {
                loaded_from: target_path,
                state: loaded,
            });
        }
        f(&guard.as_ref().expect("initialized").state)
    }

    /// Mutates the state in memory and returns serialized bytes + destination path when dirty.
    /// Callers flush the returned bytes inside `spawn_blocking` (or synchronously in blocking contexts).
    fn mutate_and_prepare_flush(
        &self,
        f: impl FnOnce(&mut PersistedState) -> bool,
    ) -> Option<(PathBuf, Vec<u8>)> {
        let target_path = self.resolve_path();
        let mut guard = self.inner.1.lock();
        let needs_load = guard
            .as_ref()
            .is_none_or(|slot| slot.loaded_from != target_path);
        if needs_load {
            let loaded = read_state_from_disk(&target_path);
            *guard = Some(CachedMemorySlot {
                loaded_from: target_path.clone(),
                state: loaded,
            });
        }
        let bytes = {
            let slot = guard.as_mut().expect("initialized");
            if !f(&mut slot.state) {
                return None;
            }
            serde_json::to_vec_pretty(&slot.state).ok()?
        };
        drop(guard);
        let mut bytes = bytes;
        bytes.push(b'\n');
        Some((target_path, bytes))
    }

    async fn flush_async(&self, prepared: Option<(PathBuf, Vec<u8>)>) {
        let Some((path, bytes)) = prepared else {
            return;
        };
        let _ = tokio::task::spawn_blocking(move || {
            if let Err(err) = atomic_write_bytes(&path, &bytes) {
                log::warn!("Failed persisting {}: {err}", path.display());
            }
        })
        .await;
    }

    /// Returns `true` if `(key, revision_id)` has already been dismissed/acknowledged by the user.
    #[must_use]
    pub fn is_revision_dismissed(&self, key: &AssetKey, revision_id: &str) -> bool {
        let storage_key = key.storage_key();
        self.with_state(|st| {
            st.dismissed_revisions
                .get(&storage_key)
                .is_some_and(|saved| saved == revision_id)
        })
    }

    /// Snapshots the dismissed map for batch classification without repeated lock acquisitions.
    #[must_use]
    pub fn dismissed_revisions_snapshot(&self) -> BTreeMap<String, String> {
        self.with_state(|st| st.dismissed_revisions.clone())
    }

    /// Marks `(key, revision_id)` pairs as dismissed/acknowledged and persists to disk if changed.
    /// Returns `true` if at least one revision entry changed.
    pub async fn dismiss_revisions(&self, items: &[(AssetKey, String)]) -> bool {
        let prepared = self.mutate_and_prepare_flush(|st| {
            let mut changed = false;
            for (key, rev) in items {
                let sk = key.storage_key();
                if st.dismissed_revisions.get(&sk) != Some(rev) {
                    st.dismissed_revisions.insert(sk, rev.clone());
                    changed = true;
                }
            }
            changed
        });
        let changed = prepared.is_some();
        self.flush_async(prepared).await;
        changed
    }

    /// Clears any recorded dismissal for `key` (called after an asset is updated or uninstalled).
    pub async fn clear_dismissed(&self, key: &AssetKey) {
        let sk = key.storage_key();
        let prepared =
            self.mutate_and_prepare_flush(|st| st.dismissed_revisions.remove(&sk).is_some());
        self.flush_async(prepared).await;
    }

    /// Returns the Unix timestamp (seconds) of the last completed check, if recorded.
    #[must_use]
    pub fn last_checked_epoch_secs(&self) -> Option<u64> {
        self.with_state(|st| st.last_checked_epoch_secs)
    }

    /// Records the last check timestamp.
    pub async fn record_last_checked(&self, epoch_secs: u64) {
        let prepared = self.mutate_and_prepare_flush(|st| {
            if st.last_checked_epoch_secs == Some(epoch_secs) {
                return false;
            }
            st.last_checked_epoch_secs = Some(epoch_secs);
            true
        });
        self.flush_async(prepared).await;
    }

    #[must_use]
    pub fn get_github_etag(&self, cache_key: &str) -> Option<CachedGitHubEntry> {
        self.with_state(|st| st.github_etags.get(cache_key).cloned())
    }

    pub async fn put_github_etag(&self, cache_key: String, entry: CachedGitHubEntry) {
        let prepared = self.mutate_and_prepare_flush(|st| {
            if st.github_etags.get(&cache_key) == Some(&entry) {
                return false;
            }
            st.github_etags.insert(cache_key, entry);
            true
        });
        self.flush_async(prepared).await;
    }
}

fn read_state_from_disk(path: &Path) -> PersistedState {
    let Ok(raw) = fs::read_to_string(path) else {
        return PersistedState::default();
    };
    match serde_json::from_str::<PersistedState>(&raw) {
        Ok(parsed) if parsed.schema_version == STATE_SCHEMA_VERSION => parsed,
        _ => PersistedState::default(),
    }
}

fn atomic_write_bytes(path: &Path, contents: &[u8]) -> std::io::Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("asset_updates_state.json");
    let seq = TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let parent = path.parent().unwrap_or_else(|| Path::new("."));
    let tmp_path = parent.join(format!(".{name}.{}.{seq}.tmp", std::process::id()));

    let res = (|| -> std::io::Result<()> {
        let mut f = File::create(&tmp_path)?;
        f.write_all(contents)?;
        f.sync_data()
    })();

    if let Err(err) = res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn dismissal_persists_across_reloads_and_retriggers_on_new_revision() {
        let tmp = tempfile::tempdir().unwrap();
        let state_file = tmp.path().join("cache/asset_updates_state.json");
        let store = AssetUpdateStateStore::with_path(state_file.clone());
        let key = AssetKey::new("store.characters", "alpha-mentor");

        assert!(!store.is_revision_dismissed(&key, "rev-1"));
        assert!(
            store
                .dismiss_revisions(&[(key.clone(), "rev-1".to_string())])
                .await
        );
        assert!(store.is_revision_dismissed(&key, "rev-1"));
        assert!(!store.is_revision_dismissed(&key, "rev-2"));

        // Fresh store instance reading from disk sees the persisted dismissal
        let reloaded = AssetUpdateStateStore::with_path(state_file);
        assert!(reloaded.is_revision_dismissed(&key, "rev-1"));
        assert!(!reloaded.is_revision_dismissed(&key, "rev-2"));

        reloaded.clear_dismissed(&key).await;
        assert!(!reloaded.is_revision_dismissed(&key, "rev-1"));
    }
}
