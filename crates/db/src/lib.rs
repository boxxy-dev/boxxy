#![allow(clippy::missing_errors_doc)]
#![allow(clippy::missing_panics_doc)]

use anyhow::{Context, Result};
use sqlx::SqlitePool;
use sqlx::sqlite::{SqliteConnectOptions, SqliteJournalMode, SqlitePoolOptions, SqliteSynchronous};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::sync::OnceCell;

pub mod migrations;
pub mod models;
pub mod store;

static DB: OnceCell<Db> = OnceCell::const_new();
static LEGACY_RESET_BACKUP: std::sync::Mutex<Option<PathBuf>> = std::sync::Mutex::new(None);

/// Takes the backup file path (`<db_path>.bak`) if a legacy pre-v15 SQLite database
/// was backed up and reset during startup, returning `Some` at most once per process.
#[must_use]
pub fn take_legacy_reset_backup_path() -> Option<PathBuf> {
    LEGACY_RESET_BACKUP
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .take()
}

pub(crate) fn record_legacy_reset_backup(bak_path: PathBuf) {
    *LEGACY_RESET_BACKUP
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(bak_path);
}

const DEFAULT_MAX_CONNECTIONS: u32 = 5;
const UI_MAX_CONNECTIONS: u32 = 2;

static USE_UI_POOL_PROFILE: AtomicBool = AtomicBool::new(false);

/// Configures [`Db::new()`] in the calling process to use the lightweight UI pool profile
/// (`max_connections = 2`, `min_connections = 0`, `idle_timeout = 30s`, `PRAGMA cache_size = -2000`
/// = 2 MiB max per connection) instead of the 5-connection / 8 MiB daemon pool profile.
///
/// Must be called before the first [`Db::new()`] invocation in `boxxy-app`.
pub fn set_ui_pool_profile() {
    USE_UI_POOL_PROFILE.store(true, Ordering::Release);
}

#[derive(Clone, Copy)]
struct PoolProfile {
    max_connections: u32,
    min_connections: u32,
    idle_timeout: Option<Duration>,
    cache_size_pragma: &'static str,
}

impl PoolProfile {
    const DAEMON: Self = Self {
        max_connections: DEFAULT_MAX_CONNECTIONS,
        min_connections: 0,
        idle_timeout: Some(Duration::from_secs(600)),
        cache_size_pragma: "-8000",
    };

    const UI: Self = Self {
        max_connections: UI_MAX_CONNECTIONS,
        min_connections: 0,
        idle_timeout: Some(Duration::from_secs(30)),
        cache_size_pragma: "-2000",
    };

    fn current() -> Self {
        if USE_UI_POOL_PROFILE.load(Ordering::Acquire) {
            Self::UI
        } else {
            Self::DAEMON
        }
    }
}

#[derive(Clone)]
pub struct Db {
    pool: SqlitePool,
}

impl Db {
    /// Opens (or returns the cached process-wide handle to) the default Boxxy SQLite database
    /// at `<config_dir>/boxxyclaw/boxxy.db`, running any pending journaled migrations.
    pub async fn new() -> Result<Self> {
        let db = DB
            .get_or_try_init(|| async {
                let db_path = Self::default_db_path();
                Self::open_at_with_profile(&db_path, PoolProfile::current()).await
            })
            .await?;

        Ok(db.clone())
    }

    /// Opens a file-backed `Db` at an explicit `db_path` without touching the process-wide
    /// `OnceCell` singleton. Useful for isolated disk/WAL/migration tests and headless tools.
    pub async fn open_at(db_path: impl AsRef<Path>) -> Result<Self> {
        Self::open_at_with_profile(db_path.as_ref(), PoolProfile::DAEMON).await
    }

    /// Opens a file-backed `Db` using the lightweight UI connection and page-cache profile.
    pub async fn open_at_ui_profile(db_path: impl AsRef<Path>) -> Result<Self> {
        Self::open_at_with_profile(db_path.as_ref(), PoolProfile::UI).await
    }

    async fn open_at_with_profile(db_path: &Path, profile: PoolProfile) -> Result<Self> {
        if let Some(parent) = db_path.parent() {
            tokio::fs::create_dir_all(parent)
                .await
                .context("Failed to create database directory")?;
            restrict_dir_permissions(parent);
        }

        // Pre-create missing DB file with 0600 permissions before SQLite opens it so another
        // local user cannot read it in the window before chmod, without opening+closing an
        // existing DB file (which would release POSIX fcntl advisory locks).
        ensure_owner_only_db_files(db_path);

        let options = SqliteConnectOptions::new()
            .filename(db_path)
            .create_if_missing(true)
            .journal_mode(SqliteJournalMode::Wal)
            .synchronous(SqliteSynchronous::Normal)
            .busy_timeout(Duration::from_secs(10))
            .foreign_keys(true)
            .pragma("temp_store", "MEMORY")
            .pragma("cache_size", profile.cache_size_pragma);

        let pool = SqlitePoolOptions::new()
            .min_connections(profile.min_connections)
            .max_connections(profile.max_connections)
            .idle_timeout(profile.idle_timeout)
            .connect_with(options)
            .await
            .context("Failed to connect to SQLite database")?;

        ensure_owner_only_db_files(db_path);
        migrations::apply(&pool, Some(db_path)).await?;

        Ok(Self { pool })
    }

    /// Opens an existing database strictly read-only, for diagnostics such as `+doctor`.
    ///
    /// Unlike [`Db::open_at`], this never creates the file, never runs migrations, and never
    /// touches permissions, so inspecting a database (possibly written by another Boxxy
    /// version that is still running) can never mutate it.
    pub async fn open_read_only(db_path: impl AsRef<Path>) -> Result<Self> {
        let db_path = db_path.as_ref();
        anyhow::ensure!(
            db_path.is_file(),
            "Database not found at {}",
            db_path.display()
        );

        let options = SqliteConnectOptions::new()
            .filename(db_path)
            .read_only(true)
            .create_if_missing(false)
            .busy_timeout(Duration::from_secs(5));

        let pool = SqlitePoolOptions::new()
            .min_connections(0)
            .max_connections(1)
            .connect_with(options)
            .await
            .context("Failed to open SQLite database read-only")?;

        Ok(Self { pool })
    }

    /// Creates an isolated in-memory SQLite database initialized with the canonical latest schema.
    pub async fn new_in_memory() -> Result<Self> {
        let options = SqliteConnectOptions::new()
            .filename(":memory:")
            .busy_timeout(Duration::from_secs(5))
            .foreign_keys(true)
            .pragma("temp_store", "MEMORY");

        // Keep `idle_timeout` and `max_lifetime` disabled so the single `:memory:` connection
        // is never reaped while a test or ephemeral caller holds the pool.
        let pool = SqlitePoolOptions::new()
            .max_connections(1)
            .idle_timeout(None)
            .max_lifetime(None)
            .connect_with(options)
            .await
            .context("Failed to create in-memory SQLite database")?;

        migrations::apply(&pool, None).await?;
        Ok(Self { pool })
    }

    #[must_use]
    pub fn default_db_path() -> PathBuf {
        boxxy_sys_utils::get_config_dir()
            .join("boxxyclaw")
            .join("boxxy.db")
    }

    #[must_use]
    pub const fn pool(&self) -> &SqlitePool {
        &self.pool
    }

    #[must_use]
    pub const fn store(&self) -> store::Store<'_> {
        store::Store::new(&self.pool)
    }
}

pub(crate) fn restrict_owner_permissions(path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    let _ = path;
}

fn restrict_dir_permissions(dir: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    #[cfg(not(unix))]
    let _ = dir;
}

fn ensure_owner_only_db_files(db_path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        if !db_path.exists() {
            let _ = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(db_path);
        }
        restrict_owner_permissions(db_path);
        for suffix in ["-wal", "-shm", ".bak", ".migrate.lock"] {
            let mut sidecar = db_path.as_os_str().to_os_string();
            sidecar.push(suffix);
            let sidecar_path = PathBuf::from(sidecar);
            if sidecar_path.exists() {
                restrict_owner_permissions(&sidecar_path);
            }
        }
    }
    #[cfg(not(unix))]
    let _ = db_path;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn open_at_persists_across_reopen_and_enforces_owner_only_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("nested").join("boxxy.db");

        let db = Db::open_at(&db_path).await.unwrap();
        db.store()
            .add_memory("theme_mode", None, "dark", Some("preference"), true, false)
            .await
            .unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&db_path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }

        db.pool().close().await;

        let reopened = Db::open_at(&db_path).await.unwrap();
        let loaded = reopened
            .store()
            .get_memory_by_key("theme_mode", None)
            .await
            .unwrap()
            .expect("memory persisted across reopen");
        assert_eq!(loaded.content, "dark");
    }

    #[tokio::test]
    async fn open_read_only_reads_existing_db_and_rejects_writes() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("boxxy.db");

        let writer = Db::open_at(&db_path).await.unwrap();
        writer
            .store()
            .insert_msgbar_history("echo hello", "[]")
            .await
            .unwrap();
        writer.pool().close().await;

        let reader = Db::open_read_only(&db_path).await.unwrap();
        let history = reader.store().get_recent_msgbar_history(10).await.unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].text, "echo hello");

        let write = reader
            .store()
            .insert_msgbar_history("should fail", "[]")
            .await;
        assert!(write.is_err(), "read-only handle must reject writes");
        reader.pool().close().await;
    }

    #[tokio::test]
    async fn open_read_only_reads_while_a_writer_holds_the_db_open() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("boxxy.db");

        // Mirrors `+doctor` running while the daemon keeps the WAL database open.
        let writer = Db::open_at(&db_path).await.unwrap();
        writer
            .store()
            .insert_msgbar_history("from writer", "[]")
            .await
            .unwrap();

        let reader = Db::open_read_only(&db_path).await.unwrap();
        let history = reader.store().get_recent_msgbar_history(10).await.unwrap();
        assert_eq!(history.len(), 1);

        reader.pool().close().await;
        writer.pool().close().await;
    }

    #[tokio::test]
    async fn open_read_only_never_creates_a_missing_db() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("missing.db");

        assert!(Db::open_read_only(&db_path).await.is_err());
        assert!(!db_path.exists(), "read-only open must not create the file");
    }

    #[tokio::test]
    async fn ui_pool_profile_enforces_2mib_cache_wal_and_crud() {
        let dir = tempfile::tempdir().unwrap();
        let db_path = dir.path().join("ui_profile.db");

        let db = Db::open_at_ui_profile(&db_path).await.unwrap();
        let cache_size: (i64,) = sqlx::query_as("PRAGMA cache_size")
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(cache_size.0, -2000);

        let journal_mode: (String,) = sqlx::query_as("PRAGMA journal_mode")
            .fetch_one(db.pool())
            .await
            .unwrap();
        assert_eq!(journal_mode.0.to_ascii_lowercase(), "wal");

        db.store()
            .insert_msgbar_history("ls -la", "[]")
            .await
            .unwrap();
        let history = db.store().get_recent_msgbar_history(10).await.unwrap();
        assert_eq!(history.len(), 1);
        assert_eq!(history[0].text, "ls -la");

        db.pool().close().await;
    }
}
