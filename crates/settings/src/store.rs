//! Loads, caches, saves and announces the settings.

use crate::settings::Settings;
use arc_swap::ArcSwap;
#[cfg(not(test))]
use parking_lot::Mutex;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use tokio::sync::broadcast;

pub static SETTINGS_EVENT_BUS: LazyLock<broadcast::Sender<Settings>> = LazyLock::new(|| {
    let (tx, _) = broadcast::channel(32);
    tx
});

static SETTINGS_INITIALIZED: AtomicBool = AtomicBool::new(false);
/// Whether the cache holds a [`Settings::preview`] that is not on disk yet.
static SETTINGS_PREVIEWED: AtomicBool = AtomicBool::new(false);
static FILE_GENERATION: AtomicU64 = AtomicU64::new(0);
#[cfg(not(test))]
static PERSIST_LOCK: Mutex<()> = Mutex::new(());

static SETTINGS_CACHE: LazyLock<ArcSwap<Settings>> =
    LazyLock::new(|| ArcSwap::from_pointee(Settings::default()));

impl Settings {
    fn get_path() -> Option<PathBuf> {
        let config_dir = boxxy_sys_utils::get_config_dir();
        if !config_dir.exists() {
            fs::create_dir_all(&config_dir).ok()?;
        }
        Some(config_dir.join("settings.json"))
    }

    fn sync_external_crates(&self) {
        boxxy_telemetry::configure_identity(self.enable_telemetry, self.install_id.as_deref());
        boxxy_broadcast::set_auto_broadcast_enabled(self.enable_broadcasts);
    }

    pub fn init() {
        let settings = Self::get_path().map_or_else(Self::default, |path| Self::read_from(&path));

        settings.sync_external_crates();
        SETTINGS_CACHE.store(Arc::new(settings));
        SETTINGS_INITIALIZED.store(true, Ordering::Release);
    }

    /// Reads the settings and makes sure that their `install_id` is on disk. Without a saved one,
    /// every launch, and the app and the agent each, would count as another user.
    ///
    /// A file that cannot be read is left alone, and the settings then have no `install_id`,
    /// so nothing is recorded for them.
    pub(crate) fn read_from(path: &Path) -> Self {
        match Self::parse_file(path) {
            Ok(Some(settings)) if settings.install_id.is_some() => settings,
            Ok(_) => Self::create_install_id(path),
            Err(e) => {
                log::warn!("Failed to load settings.json, falling back to defaults: {e}");
                Self::default()
            }
        }
    }

    /// Returns `None` if the file is missing or empty.
    fn parse_file(path: &Path) -> Result<Option<Self>, String> {
        match fs::read_to_string(path) {
            Ok(content) if content.trim().is_empty() => Ok(None),
            Ok(content) => Self::from_json_migrated(&content)
                .map(Some)
                .map_err(|e| e.to_string()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.to_string()),
        }
    }

    fn create_install_id(path: &Path) -> Self {
        let config_dir = path.parent().unwrap_or(path);
        // The app and the agent can start at the same time. The second one reads the first one's id.
        let _lock = fs::File::open(config_dir).and_then(|dir| dir.lock().map(|()| dir));
        let mut settings = match Self::parse_file(path) {
            Ok(Some(settings)) if settings.install_id.is_some() => return settings,
            Ok(Some(settings)) => settings,
            Ok(None) => {
                seed_first_boot_pending_if_fresh_in(config_dir);
                Self::default()
            }
            Err(_) => return Self::default(),
        };

        settings.install_id = Some(uuid::Uuid::new_v4().to_string());
        let saved = serde_json::to_string_pretty(&settings)
            .map_err(std::io::Error::from)
            .and_then(|content| atomic_write_file(path, &content));
        if let Err(e) = saved {
            log::warn!("Failed to save a new install_id: {e}");
            settings.install_id = None;
        }
        settings
    }

    /// Lock-free atomic pointer load of the current `Settings` snapshot.
    #[must_use]
    pub fn load() -> Arc<Self> {
        if !SETTINGS_INITIALIZED.load(Ordering::Acquire) {
            Self::init();
        }
        SETTINGS_CACHE.load_full()
    }

    /// Re-reads `settings.json` from disk and replaces the in-memory cache.
    pub fn reload() {
        Self::init();
        let _ = boxxy_ai_core::refresh_chatgpt_auth_status();
        let _ = boxxy_ai_core::refresh_copilot_auth_status();

        let Some(path) = Self::get_path() else {
            return;
        };
        let content = match fs::read_to_string(&path) {
            Ok(c) if !c.trim().is_empty() => c,
            Ok(_) => return,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return,
            Err(e) => {
                log::warn!(
                    "Failed to read settings file '{}' during reload: {e}",
                    path.display()
                );
                return;
            }
        };

        let mut fresh = match Self::from_json_migrated(&content) {
            Ok(s) => s,
            Err(e) => {
                log::error!("Failed to reload settings: {e}");
                return;
            }
        };

        if fresh.install_id.is_none() {
            fresh.install_id.clone_from(&Self::load().install_id);
        }
        fresh.sync_external_crates();
        SETTINGS_CACHE.store(Arc::new(fresh));
    }

    /// Atomically updates settings, persists only on change, syncs telemetry/broadcast flags,
    /// and emits a single broadcast on `SETTINGS_EVENT_BUS`.
    pub fn update<F>(mutator: F) -> Arc<Self>
    where
        F: FnOnce(&mut Self),
    {
        let current = Self::load();
        let mut next = (*current).clone();
        mutator(&mut next);
        if next == *current && !SETTINGS_PREVIEWED.load(Ordering::Acquire) {
            return current;
        }
        next.save();
        SETTINGS_CACHE.load_full()
    }

    /// Applies a change that is still being dragged to this process only. The next
    /// [`Self::update`] writes it to disk and broadcasts it.
    pub fn preview<F>(mutator: F)
    where
        F: FnOnce(&mut Self),
    {
        let current = Self::load();
        let mut next = (*current).clone();
        mutator(&mut next);
        if next != *current {
            SETTINGS_PREVIEWED.store(true, Ordering::Release);
            SETTINGS_CACHE.store(Arc::new(next));
        }
    }

    pub fn save(&self) {
        self.sync_external_crates();
        SETTINGS_CACHE.store(Arc::new(self.clone()));
        SETTINGS_INITIALIZED.store(true, Ordering::Release);
        SETTINGS_PREVIEWED.store(false, Ordering::Release);

        if let Err(e) = self.write_to_disk() {
            log::warn!("Failed to save the settings: {e}");
        }
        let _ = SETTINGS_EVENT_BUS.send(self.clone());
    }

    /// [`Self::update`] for a change that must not be lost. If it cannot be saved, nothing changes.
    ///
    /// # Errors
    /// Returns why `settings.json` could not be written.
    pub fn try_update<F>(mutator: F) -> std::io::Result<()>
    where
        F: FnOnce(&mut Self),
    {
        let mut next = (*Self::load()).clone();
        mutator(&mut next);
        next.write_to_disk()?;
        next.sync_external_crates();
        SETTINGS_CACHE.store(Arc::new(next.clone()));
        SETTINGS_PREVIEWED.store(false, Ordering::Release);
        let _ = SETTINGS_EVENT_BUS.send(next);
        Ok(())
    }

    fn write_to_disk(&self) -> std::io::Result<()> {
        #[cfg(not(test))]
        let _guard = PERSIST_LOCK.lock();

        let path = Self::get_path().ok_or(std::io::ErrorKind::NotFound)?;
        let content = serde_json::to_string_pretty(self)?;
        atomic_write_file(&path, &content)
    }

    /// Broadcasts the current cached `Settings` without rewriting `settings.json`
    /// (used for external theme/avatar hot-reloads).
    pub fn notify_changed() {
        let current = Self::load();
        let _ = SETTINGS_EVENT_BUS.send((*current).clone());
    }
}

// --- First-boot welcome marker ---
const FIRST_BOOT_MARKER: &str = ".first_boot_pending";

fn seed_first_boot_pending_if_fresh_in(config_dir: &Path) {
    let settings_path = config_dir.join("settings.json");
    if settings_path.exists() {
        return;
    }
    if fs::create_dir_all(config_dir).is_ok() {
        let _ = fs::write(config_dir.join(FIRST_BOOT_MARKER), b"1");
    }
}

/// Checks and consumes `.first_boot_pending` in [`boxxy_sys_utils::get_config_dir()`].
#[must_use]
pub fn take_first_boot_pending() -> bool {
    let marker = boxxy_sys_utils::get_config_dir().join(FIRST_BOOT_MARKER);
    if marker.exists() {
        let _ = fs::remove_file(marker);
        true
    } else {
        false
    }
}

pub(crate) fn atomic_write_file(path: &Path, content: &str) -> std::io::Result<()> {
    let generation = FILE_GENERATION.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("config.json");
    let tmp_path = path.with_file_name(format!("{file_name}.{pid}.{generation}.tmp"));

    #[cfg(unix)]
    {
        use std::io::Write as _;
        use std::os::unix::fs::OpenOptionsExt as _;
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&tmp_path)?;
        f.write_all(content.as_bytes())?;
        f.sync_data()?;
    }
    #[cfg(not(unix))]
    {
        fs::write(&tmp_path, content)?;
    }

    fs::rename(&tmp_path, path)
}
