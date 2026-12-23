//! Async HTTP and local-mirror Store client.
//!
//! Handles conditional `catalog_sha256` revalidation for `v1/characters.json` and `v1/themes.json`,
//! content-addressed `<config_dir>/cache/store/assets/<sha256>.{png,webp}` image caching,
//! single-flight asset request deduplication, and offline catalog fallback.

use crate::receipt::{atomic_write_bytes, is_valid_sha256_hex, sha256_hex};
use crate::schema::{
    CharactersCatalog, SkillsCatalog, StoreIndex, ThemesCatalog, active_store_base_url,
    append_cache_buster, normalize_store_url_with_base,
};
use parking_lot::Mutex;
use serde::de::DeserializeOwned;
use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use thiserror::Error;
use tokio::sync::watch;

const MAX_STORE_INDEX_BYTES: usize = 256 * 1024; // 256 KiB
const MAX_CHARACTERS_CATALOG_BYTES: usize = 4 * 1024 * 1024; // 4 MiB
const MAX_THEMES_CATALOG_BYTES: usize = 2 * 1024 * 1024; // 2 MiB
const MAX_SKILLS_CATALOG_BYTES: usize = 4 * 1024 * 1024; // 4 MiB
const MAX_PREVIEW_ASSET_BYTES: usize = 2 * 1024 * 1024; // 2 MiB
pub(crate) const MAX_ARCHIVE_DOWNLOAD_BYTES: usize = 4 * 1024 * 1024; // 4 MiB
pub(crate) const MAX_THEME_ARCHIVE_DOWNLOAD_BYTES: usize = 512 * 1024; // 512 KiB
pub(crate) const MAX_SKILL_ARCHIVE_DOWNLOAD_BYTES: usize = 256 * 1024; // 256 KiB

const STORE_SUPPORTED_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("Network request failed: {0}")]
    Network(String),
    #[error("Store server returned HTTP {status} for {url}")]
    HttpStatus { status: u16, url: String },
    #[error("Payload from {url} exceeded {limit_bytes} bytes")]
    PayloadTooLarge { url: String, limit_bytes: usize },
    #[error("Invalid store JSON payload: {0}")]
    InvalidJson(String),
    #[error(
        "Unsupported store schema version {0} (update Boxxy Terminal to browse newer catalogs)"
    )]
    UnsupportedSchema(u32),
    #[error("SHA-256 verification failed for {label}: expected {expected}, got {actual}")]
    ChecksumMismatch {
        label: String,
        expected: String,
        actual: String,
    },
    #[error("Invalid package archive: {0}")]
    InvalidPackage(String),
    #[error("Package requires Boxxy Terminal v{0} or newer")]
    IncompatibleVersion(String),
    #[error("Built-in character '{0}' is reserved and cannot be modified via Boxxy Store")]
    ReservedCharacter(String),
    #[error("Built-in theme '{0}' is reserved and cannot be modified via Boxxy Store")]
    ReservedTheme(String),
    #[error("Built-in skill '{0}' is reserved and cannot be modified via Boxxy Store")]
    ReservedSkill(String),
    #[error("Filesystem error: {0}")]
    Io(String),
}

/// Indicates whether a catalog load came freshly from the remote registry, matched the
/// cached `catalog_sha256` without re-downloading the category index, or fell back offline.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CatalogSource {
    /// Downloaded a new or updated category catalog JSON.
    NetworkFresh,
    /// `v1/store.json` confirmed our cached catalog JSON is already up to date.
    CacheNotModified,
    /// Network was unreachable; serving the previously cached catalog JSON.
    OfflineCache { reason: String },
}

impl CatalogSource {
    #[must_use]
    pub const fn is_offline(&self) -> bool {
        matches!(self, Self::OfflineCache { .. })
    }
}

/// Result of [`StoreClient::fetch_characters_catalog`] or [`StoreClient::fetch_themes_catalog`].
#[derive(Debug, Clone)]
pub struct FetchedCatalog<T = CharactersCatalog> {
    pub catalog: T,
    pub source: CatalogSource,
}

trait CategoryCatalogPayload: DeserializeOwned + Clone + Send + Sync + 'static {
    fn schema_version(&self) -> u32;
    fn catalog_sha256(&self) -> &str;
}

impl CategoryCatalogPayload for CharactersCatalog {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }

    fn catalog_sha256(&self) -> &str {
        &self.catalog_sha256
    }
}

impl CategoryCatalogPayload for ThemesCatalog {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }

    fn catalog_sha256(&self) -> &str {
        &self.catalog_sha256
    }
}

impl CategoryCatalogPayload for SkillsCatalog {
    fn schema_version(&self) -> u32 {
        self.schema_version
    }

    fn catalog_sha256(&self) -> &str {
        &self.catalog_sha256
    }
}

type InFlightSlot = watch::Receiver<Option<Result<PathBuf, String>>>;

enum FlightRole {
    Leader(watch::Sender<Option<Result<PathBuf, String>>>),
    Follower(InFlightSlot),
}

struct StoreClientInner {
    http: reqwest::Client,
    base_url: String,
    cache_dir: PathBuf,
    in_flight_assets: Mutex<HashMap<String, InFlightSlot>>,
}

/// Pooled, cloneable client for the static Boxxy Store registry.
#[derive(Clone)]
pub struct StoreClient {
    inner: Arc<StoreClientInner>,
}

/// Returns `<config_dir>/cache/store` (automatically isolated across `--dev`, `--instance`,
/// `--ephemeral`, `--config-dir`, and Flatpak).
#[must_use]
pub fn default_store_cache_dir() -> PathBuf {
    boxxy_sys_utils::get_config_dir()
        .join("cache")
        .join("store")
}

impl Default for StoreClient {
    fn default() -> Self {
        Self::new()
    }
}

impl StoreClient {
    #[must_use]
    pub fn new() -> Self {
        Self::with_paths(active_store_base_url(), default_store_cache_dir())
    }

    #[must_use]
    pub fn with_paths(base_url: impl Into<String>, cache_dir: PathBuf) -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(5))
            .timeout(Duration::from_secs(15))
            .user_agent(concat!("boxxy-terminal/", env!("CARGO_PKG_VERSION")))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());

        let clean_base = base_url.into().trim().trim_end_matches('/').to_string();
        Self {
            inner: Arc::new(StoreClientInner {
                http,
                base_url: clean_base,
                cache_dir,
                in_flight_assets: Mutex::new(HashMap::new()),
            }),
        }
    }

    #[must_use]
    pub fn base_url(&self) -> &str {
        &self.inner.base_url
    }

    #[must_use]
    pub fn cache_dir(&self) -> &Path {
        &self.inner.cache_dir
    }

    /// Resolves a URL from `store.json`, `characters.json`, or `themes.json` against `base_url`.
    #[must_use]
    pub fn resolve_url(&self, raw_url: &str) -> String {
        normalize_store_url_with_base(raw_url, &self.inner.base_url)
    }

    /// Fetches `v1/store.json` and conditionally downloads `v1/characters.json` when
    /// `categories.characters.sha256` differs from the cached `catalog_sha256` (or when
    /// `force_refresh` is `true`). Falls back to the cached catalog when offline.
    ///
    /// # Errors
    /// Returns [`StoreError`] if the remote fetch fails and no valid cached catalog exists,
    /// or if the remote catalog fails schema or SHA-256 verification.
    pub async fn fetch_characters_catalog(
        &self,
        force_refresh: bool,
    ) -> Result<FetchedCatalog<CharactersCatalog>, StoreError> {
        self.fetch_category_catalog::<CharactersCatalog>(
            "characters",
            "characters.json",
            "v1/characters.json",
            MAX_CHARACTERS_CATALOG_BYTES,
            force_refresh,
        )
        .await
    }

    /// Fetches `v1/store.json` and conditionally downloads `v1/themes.json` when
    /// `categories.themes.sha256` differs from the cached `catalog_sha256` (or when
    /// `force_refresh` is `true`). Falls back to the cached catalog when offline.
    ///
    /// # Errors
    /// Returns [`StoreError`] if the remote fetch fails and no valid cached catalog exists,
    /// or if the remote catalog fails schema or SHA-256 verification.
    pub async fn fetch_themes_catalog(
        &self,
        force_refresh: bool,
    ) -> Result<FetchedCatalog<ThemesCatalog>, StoreError> {
        self.fetch_category_catalog::<ThemesCatalog>(
            "themes",
            "themes.json",
            "v1/themes.json",
            MAX_THEMES_CATALOG_BYTES,
            force_refresh,
        )
        .await
    }

    /// Fetches `v1/store.json` and conditionally downloads `v1/skills.json` when
    /// `categories.skills.sha256` differs from the cached `catalog_sha256` (or when
    /// `force_refresh` is `true`). Falls back to the cached catalog when offline.
    ///
    /// # Errors
    /// Returns [`StoreError`] if the remote fetch fails and no valid cached catalog exists,
    /// or if the remote catalog fails schema or SHA-256 verification.
    pub async fn fetch_skills_catalog(
        &self,
        force_refresh: bool,
    ) -> Result<FetchedCatalog<SkillsCatalog>, StoreError> {
        self.fetch_category_catalog::<SkillsCatalog>(
            "skills",
            "skills.json",
            "v1/skills.json",
            MAX_SKILLS_CATALOG_BYTES,
            force_refresh,
        )
        .await
    }

    async fn fetch_category_catalog<T: CategoryCatalogPayload>(
        &self,
        category_key: &str,
        cache_filename: &'static str,
        default_rel_url: &str,
        max_catalog_bytes: usize,
        force_refresh: bool,
    ) -> Result<FetchedCatalog<T>, StoreError> {
        let cache_dir = self.inner.cache_dir.clone();
        let cached_catalog = boxxy_sys_utils::runtime()
            .spawn_blocking(move || read_cached_catalog::<T>(&cache_dir, cache_filename))
            .await
            .ok()
            .flatten();

        let store_index_url = format!("{}/v1/store.json", self.inner.base_url);
        let store_bytes = match self
            .fetch_bytes_bounded(&store_index_url, MAX_STORE_INDEX_BYTES)
            .await
        {
            Ok(bytes) => bytes,
            Err(err) => {
                if let Some(cached) = cached_catalog {
                    return Ok(FetchedCatalog {
                        catalog: cached,
                        source: CatalogSource::OfflineCache {
                            reason: err.to_string(),
                        },
                    });
                }
                return Err(err);
            }
        };

        let store_index: StoreIndex = serde_json::from_slice(&store_bytes)
            .map_err(|e| StoreError::InvalidJson(format!("v1/store.json: {e}")))?;
        if store_index.schema_version != STORE_SUPPORTED_SCHEMA_VERSION {
            return Err(StoreError::UnsupportedSchema(store_index.schema_version));
        }

        let cat_meta = store_index.categories.get(category_key);
        let expected_catalog_sha = cat_meta
            .and_then(|m| m.sha256.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty());

        if !force_refresh
            && let (Some(cached), Some(remote_sha)) = (&cached_catalog, expected_catalog_sha)
            && cached.catalog_sha256().eq_ignore_ascii_case(remote_sha)
        {
            let cache_dir_save = self.inner.cache_dir.clone();
            let _ = boxxy_sys_utils::runtime()
                .spawn_blocking(move || {
                    let _ = atomic_write_bytes(&cache_dir_save.join("store.json"), &store_bytes);
                })
                .await;
            return Ok(FetchedCatalog {
                catalog: cached.clone(),
                source: CatalogSource::CacheNotModified,
            });
        }

        let raw_cat_url = cat_meta
            .and_then(|m| m.index_url.as_deref())
            .unwrap_or(default_rel_url);
        let cat_url = self.resolve_url(raw_cat_url);

        let cat_bytes = match self.fetch_bytes_bounded(&cat_url, max_catalog_bytes).await {
            Ok(bytes) => bytes,
            Err(err) => {
                if let Some(cached) = cached_catalog {
                    return Ok(FetchedCatalog {
                        catalog: cached,
                        source: CatalogSource::OfflineCache {
                            reason: err.to_string(),
                        },
                    });
                }
                return Err(err);
            }
        };

        let catalog: T = serde_json::from_slice(&cat_bytes)
            .map_err(|e| StoreError::InvalidJson(format!("{default_rel_url}: {e}")))?;
        if catalog.schema_version() != STORE_SUPPORTED_SCHEMA_VERSION {
            return Err(StoreError::UnsupportedSchema(catalog.schema_version()));
        }
        if let Some(remote_sha) = expected_catalog_sha
            && !catalog.catalog_sha256().is_empty()
            && !catalog.catalog_sha256().eq_ignore_ascii_case(remote_sha)
        {
            return Err(StoreError::ChecksumMismatch {
                label: format!("{default_rel_url} catalog_sha256"),
                expected: remote_sha.to_string(),
                actual: catalog.catalog_sha256().to_string(),
            });
        }

        let cache_dir_write = self.inner.cache_dir.clone();
        let _ = boxxy_sys_utils::runtime()
            .spawn_blocking(move || {
                let _ = atomic_write_bytes(&cache_dir_write.join("store.json"), &store_bytes);
                let _ = atomic_write_bytes(&cache_dir_write.join(cache_filename), &cat_bytes);
            })
            .await;

        Ok(FetchedCatalog {
            catalog,
            source: CatalogSource::NetworkFresh,
        })
    }

    /// Returns the local path to a SHA-256-verified cached preview asset (`AVATAR.png` or
    /// `portrait.webp`), downloading it once if not yet present in `<cache_dir>/assets/`.
    ///
    /// Concurrent callers requesting the same `expected_sha256` share a single in-flight fetch.
    ///
    /// # Errors
    /// Returns [`StoreError`] if `expected_sha256` is malformed, the download fails, or the
    /// downloaded image bytes do not match `expected_sha256`.
    pub async fn fetch_cached_asset(
        &self,
        raw_url: &str,
        expected_sha256: &str,
    ) -> Result<PathBuf, StoreError> {
        let clean_sha = expected_sha256.trim().to_ascii_lowercase();
        if !is_valid_sha256_hex(&clean_sha) {
            return Err(StoreError::InvalidPackage(format!(
                "Invalid asset SHA-256 digest '{expected_sha256}'"
            )));
        }

        let ext = infer_safe_image_ext(raw_url);
        let asset_path = self
            .inner
            .cache_dir
            .join("assets")
            .join(format!("{clean_sha}.{ext}"));

        if tokio::fs::try_exists(&asset_path).await.unwrap_or(false) {
            return Ok(asset_path);
        }

        let role = {
            let mut map = self.inner.in_flight_assets.lock();
            if let Some(rx) = map.get(&clean_sha).cloned() {
                drop(map);
                FlightRole::Follower(rx)
            } else {
                let (tx, rx) = watch::channel(None);
                map.insert(clean_sha.clone(), rx);
                drop(map);
                FlightRole::Leader(tx)
            }
        };

        match role {
            FlightRole::Follower(mut rx) => loop {
                let current = rx.borrow_and_update().clone();
                if let Some(res) = current {
                    return res.map_err(StoreError::Network);
                }
                if rx.changed().await.is_err() {
                    return Err(StoreError::Network(
                        "In-flight asset download cancelled".to_string(),
                    ));
                }
            },
            FlightRole::Leader(tx) => {
                let resolved = self.resolve_url(raw_url);
                let fetch_url = append_cache_buster(&resolved, &clean_sha);
                let outcome = self
                    .download_and_store_asset(&fetch_url, &clean_sha, &asset_path)
                    .await;

                self.inner.in_flight_assets.lock().remove(&clean_sha);
                let broadcast_val = match &outcome {
                    Ok(p) => Ok(p.clone()),
                    Err(e) => Err(e.to_string()),
                };
                let _ = tx.send(Some(broadcast_val));
                outcome
            }
        }
    }

    async fn download_and_store_asset(
        &self,
        url: &str,
        expected_sha256: &str,
        asset_path: &Path,
    ) -> Result<PathBuf, StoreError> {
        let bytes = self
            .fetch_bytes_bounded(url, MAX_PREVIEW_ASSET_BYTES)
            .await?;
        let actual_sha = sha256_hex(&bytes);
        if !actual_sha.eq_ignore_ascii_case(expected_sha256) {
            return Err(StoreError::ChecksumMismatch {
                label: url.to_string(),
                expected: expected_sha256.to_string(),
                actual: actual_sha,
            });
        }

        let dest = asset_path.to_path_buf();
        boxxy_sys_utils::runtime()
            .spawn_blocking(move || atomic_write_bytes(&dest, &bytes).map(|()| dest))
            .await
            .map_err(|e| StoreError::Io(e.to_string()))?
            .map_err(|e| StoreError::Io(e.to_string()))
    }

    /// Downloads a `.tar.gz` character bundle (`<= 4 MiB`) and verifies `expected_sha256`
    /// before returning the archive bytes.
    ///
    /// # Errors
    /// Returns [`StoreError`] if the download fails, exceeds safety limits, or fails SHA-256 check.
    pub async fn download_tarball_verified(
        &self,
        raw_url: &str,
        expected_sha256: &str,
        declared_size: u64,
    ) -> Result<Vec<u8>, StoreError> {
        self.download_tarball_verified_with_limit(
            raw_url,
            expected_sha256,
            declared_size,
            MAX_ARCHIVE_DOWNLOAD_BYTES,
        )
        .await
    }

    /// Downloads a `.tar.gz` theme bundle (`<= 512 KiB`) and verifies `expected_sha256`
    /// before returning the archive bytes.
    ///
    /// # Errors
    /// Returns [`StoreError`] if the download fails, exceeds safety limits, or fails SHA-256 check.
    pub async fn download_theme_tarball_verified(
        &self,
        raw_url: &str,
        expected_sha256: &str,
        declared_size: u64,
    ) -> Result<Vec<u8>, StoreError> {
        self.download_tarball_verified_with_limit(
            raw_url,
            expected_sha256,
            declared_size,
            MAX_THEME_ARCHIVE_DOWNLOAD_BYTES,
        )
        .await
    }

    /// Downloads a `.tar.gz` skill bundle (`<= 256 KiB`) and verifies `expected_sha256`
    /// before returning the archive bytes.
    ///
    /// # Errors
    /// Returns [`StoreError`] if the download fails, exceeds safety limits, or fails SHA-256 check.
    pub async fn download_skill_tarball_verified(
        &self,
        raw_url: &str,
        expected_sha256: &str,
        declared_size: u64,
    ) -> Result<Vec<u8>, StoreError> {
        self.download_tarball_verified_with_limit(
            raw_url,
            expected_sha256,
            declared_size,
            MAX_SKILL_ARCHIVE_DOWNLOAD_BYTES,
        )
        .await
    }

    async fn download_tarball_verified_with_limit(
        &self,
        raw_url: &str,
        expected_sha256: &str,
        declared_size: u64,
        hard_ceiling_bytes: usize,
    ) -> Result<Vec<u8>, StoreError> {
        if !is_valid_sha256_hex(expected_sha256) {
            return Err(StoreError::InvalidPackage(format!(
                "Invalid bundle SHA-256 digest '{expected_sha256}'"
            )));
        }
        let min_floor = (64 * 1024).min(hard_ceiling_bytes);
        let max_bytes = usize::try_from(declared_size)
            .ok()
            .and_then(|s| s.checked_add(64 * 1024))
            .map_or(hard_ceiling_bytes, |s| {
                s.clamp(min_floor, hard_ceiling_bytes)
            });

        let url = self.resolve_url(raw_url);
        let bytes = self.fetch_bytes_bounded(&url, max_bytes).await?;
        let actual = sha256_hex(&bytes);
        if !actual.eq_ignore_ascii_case(expected_sha256.trim()) {
            return Err(StoreError::ChecksumMismatch {
                label: url,
                expected: expected_sha256.trim().to_string(),
                actual,
            });
        }
        Ok(bytes)
    }

    async fn fetch_bytes_bounded(
        &self,
        url: &str,
        limit_bytes: usize,
    ) -> Result<Vec<u8>, StoreError> {
        // Allow `file://` strictly when this client itself was explicitly configured with a
        // `file://` base URL (local dev / unit tests) and the path stays inside that root.
        if let Some(file_rel) = url.strip_prefix("file://") {
            let Some(base_root) = self.inner.base_url.strip_prefix("file://") else {
                return Err(StoreError::Network(
                    "Refusing file:// URL from remote HTTP store".to_string(),
                ));
            };
            let clean_url_path = file_rel.split('?').next().unwrap_or(file_rel);
            let target_path = validate_confined_file_url(Path::new(base_root), clean_url_path)?;
            let url_owned = url.to_string();
            return boxxy_sys_utils::runtime()
                .spawn_blocking(move || {
                    read_local_file_bounded(&target_path, limit_bytes, &url_owned)
                })
                .await
                .map_err(|e| StoreError::Io(e.to_string()))?;
        }

        let mut resp = self
            .inner
            .http
            .get(url)
            .send()
            .await
            .map_err(|e| StoreError::Network(e.to_string()))?;

        let status = resp.status();
        if !status.is_success() {
            return Err(StoreError::HttpStatus {
                status: status.as_u16(),
                url: url.to_string(),
            });
        }

        if let Some(content_len) = resp.content_length()
            && content_len > limit_bytes as u64
        {
            return Err(StoreError::PayloadTooLarge {
                url: url.to_string(),
                limit_bytes,
            });
        }

        let initial_cap = resp
            .content_length()
            .and_then(|n| usize::try_from(n).ok())
            .map_or(16 * 1024, |n| n.min(limit_bytes));
        let mut buf = Vec::with_capacity(initial_cap);

        while let Some(chunk) = resp
            .chunk()
            .await
            .map_err(|e| StoreError::Network(e.to_string()))?
        {
            if buf.len().saturating_add(chunk.len()) > limit_bytes {
                return Err(StoreError::PayloadTooLarge {
                    url: url.to_string(),
                    limit_bytes,
                });
            }
            buf.extend_from_slice(&chunk);
        }

        Ok(buf)
    }
}

fn validate_confined_file_url(base_root: &Path, raw_target: &str) -> Result<PathBuf, StoreError> {
    let target = Path::new(raw_target);
    if !target.is_absolute()
        || target
            .components()
            .any(|c| matches!(c, Component::ParentDir))
    {
        return Err(StoreError::Network(format!(
            "Invalid local store path '{raw_target}'"
        )));
    }
    if !target.starts_with(base_root) {
        return Err(StoreError::Network(format!(
            "Local store path '{raw_target}' escapes base root '{}'",
            base_root.display()
        )));
    }
    Ok(target.to_path_buf())
}

fn read_local_file_bounded(
    path: &Path,
    limit_bytes: usize,
    url_label: &str,
) -> Result<Vec<u8>, StoreError> {
    use std::io::Read as _;

    let file = std::fs::File::open(path)
        .map_err(|e| StoreError::Network(format!("{}: {e}", path.display())))?;
    let meta = file
        .metadata()
        .map_err(|e| StoreError::Io(format!("{}: {e}", path.display())))?;
    if !meta.is_file() {
        return Err(StoreError::Network(format!(
            "{} is not a regular file",
            path.display()
        )));
    }
    if meta.len() > limit_bytes as u64 {
        return Err(StoreError::PayloadTooLarge {
            url: url_label.to_string(),
            limit_bytes,
        });
    }
    let mut reader = file.take((limit_bytes as u64) + 1);
    let mut out = Vec::with_capacity(usize::try_from(meta.len()).unwrap_or(1024));
    reader
        .read_to_end(&mut out)
        .map_err(|e| StoreError::Io(e.to_string()))?;
    if out.len() > limit_bytes {
        return Err(StoreError::PayloadTooLarge {
            url: url_label.to_string(),
            limit_bytes,
        });
    }
    Ok(out)
}

fn read_cached_catalog<T: CategoryCatalogPayload>(cache_dir: &Path, filename: &str) -> Option<T> {
    let bytes = std::fs::read(cache_dir.join(filename)).ok()?;
    let parsed: T = serde_json::from_slice(&bytes).ok()?;
    (parsed.schema_version() == STORE_SUPPORTED_SCHEMA_VERSION).then_some(parsed)
}

fn infer_safe_image_ext(raw_url: &str) -> &'static str {
    let without_query = raw_url.split(['?', '#']).next().unwrap_or(raw_url);
    match Path::new(without_query)
        .extension()
        .and_then(|e| e.to_str())
    {
        Some(ext) if ext.eq_ignore_ascii_case("webp") => "webp",
        Some(ext) if ext.eq_ignore_ascii_case("jpg") || ext.eq_ignore_ascii_case("jpeg") => "jpg",
        _ => "png",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn client_caches_characters_and_themes_skips_unchanged_refetch_and_falls_back_offline() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let server_dir = tmp.path().join("mirror");
        let cache_dir = tmp.path().join("cache");
        fs::create_dir_all(server_dir.join("v1")).unwrap();
        fs::create_dir_all(server_dir.join("assets/characters/alpha-mentor")).unwrap();

        let avatar_bytes = b"synthetic-png-payload";
        let avatar_sha = sha256_hex(avatar_bytes);
        fs::write(
            server_dir.join("assets/characters/alpha-mentor/AVATAR.png"),
            avatar_bytes,
        )
        .unwrap();

        let catalog_json = serde_json::json!({
            "schema_version": 1,
            "generated_at": "2026-12-10T00:00:00Z",
            "catalog_sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
            "universes": [],
            "items": [{
                "slug": "alpha-mentor",
                "id": "11111111-2222-4333-8444-555555555555",
                "display_name": "Alpha",
                "duties": "Systems Mentor",
                "description": "Synthetic test mentor.",
                "personality": "Calm and direct.",
                "greetings": ["Ready."],
                "version": "1.0.0",
                "package_sha256": "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb",
                "authors": ["tester"],
                "license": "MIT",
                "tags": ["rust"],
                "accent_color": "#4E9A06",
                "assets": {
                    "avatar_url": "https://store.boxxy.dev/assets/characters/alpha-mentor/AVATAR.png",
                    "avatar_sha256": avatar_sha,
                    "avatar_size": avatar_bytes.len(),
                    "portrait_url": "https://store.boxxy.dev/assets/characters/alpha-mentor/portrait.webp",
                    "portrait_sha256": avatar_sha,
                    "portrait_size": avatar_bytes.len()
                },
                "download": {
                    "tar_gz_url": "https://store.boxxy.dev/bundles/characters/alpha-mentor-1.0.0.tar.gz",
                    "tar_gz_sha256": avatar_sha,
                    "tar_gz_size": 128,
                    "uncompressed_size": 256,
                    "files": ["CHARACTER.toml"],
                    "file_sha256": {}
                }
            }]
        });
        fs::write(
            server_dir.join("v1/characters.json"),
            serde_json::to_vec_pretty(&catalog_json).unwrap(),
        )
        .unwrap();

        let themes_json = serde_json::json!({
            "schema_version": 1,
            "generated_at": "2026-12-10T00:00:00Z",
            "catalog_sha256": "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd",
            "items": [{
                "slug": "slate-ocean",
                "id": "e9b5c624-1f8d-4a37-b54c-3c4d5e6f7a03",
                "display_name": "Slate Ocean",
                "name": "Slate Ocean",
                "mode": "dark",
                "description": "Synthetic dark slate theme.",
                "version": "1.0.0",
                "package_sha256": "eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee",
                "authors": ["tester"],
                "license": "MIT",
                "tags": ["dark", "slate"],
                "colors": {
                    "window_bg": "#202326",
                    "window_fg": "#fcfcfc",
                    "sidebar_bg": "#141618",
                    "sidebar_fg": "#fcfcfc",
                    "card_bg": "#292c30",
                    "card_fg": "#fcfcfc",
                    "headerbar_bg": "#292c30",
                    "headerbar_fg": "#fcfcfc",
                    "popover_bg": "#141618",
                    "popover_fg": "#fcfcfc",
                    "accent": "#3daee9",
                    "accent_fg": "#141618",
                    "secondary": "#9b59b6",
                    "secondary_fg": "#fcfcfc",
                    "highlight": "#fdbc4b",
                    "highlight_fg": "#141618",
                    "ink_border": "#0b0c0e",
                    "shadow": "#08090a"
                },
                "preview_dots": ["#202326", "#3daee9", "#9b59b6", "#fdbc4b"],
                "download": {
                    "tar_gz_url": "https://boxxy-dev.github.io/boxxy-store/bundles/themes/slate-ocean-1.0.0.tar.gz",
                    "tar_gz_sha256": avatar_sha,
                    "tar_gz_size": 512,
                    "uncompressed_size": 800,
                    "files": ["THEME.toml", "manifest.toml"],
                    "file_sha256": {}
                }
            }]
        });
        fs::write(
            server_dir.join("v1/themes.json"),
            serde_json::to_vec_pretty(&themes_json).unwrap(),
        )
        .unwrap();

        let skills_json = serde_json::json!({
            "schema_version": 1,
            "generated_at": "2026-12-10T00:00:00Z",
            "catalog_sha256": "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff",
            "categories": [{ "slug": "development", "name": "Development", "count": 1 }],
            "items": [{
                "slug": "git-commit-coach",
                "id": "550e8400-e29b-41d4-a716-446655440000",
                "display_name": "Git Commit Coach",
                "name": "Git Commit Coach",
                "category": "development",
                "category_name": "Development",
                "description": "Synthetic commit coach.",
                "skill_description": "Guides conventional commits.",
                "triggers": ["git commit"],
                "pinned": false,
                "instructions_preview": "# Git Commit Coach",
                "instructions_lines": 12,
                "instructions_bytes": 340,
                "version": "1.0.0",
                "package_sha256": "1111111111111111111111111111111111111111111111111111111111111111",
                "authors": ["tester"],
                "license": "MIT",
                "tags": ["git"],
                "download": {
                    "tar_gz_url": "https://boxxy-dev.github.io/boxxy-store/bundles/skills/git-commit-coach-1.0.0.tar.gz",
                    "tar_gz_sha256": avatar_sha,
                    "tar_gz_size": 320,
                    "uncompressed_size": 600,
                    "files": ["SKILL.md", "manifest.toml"],
                    "file_sha256": {}
                }
            }]
        });
        fs::write(
            server_dir.join("v1/skills.json"),
            serde_json::to_vec_pretty(&skills_json).unwrap(),
        )
        .unwrap();

        let store_json = serde_json::json!({
            "schema_version": 1,
            "generated_at": "2026-12-10T00:00:00Z",
            "categories": {
                "characters": {
                    "status": "active",
                    "count": 1,
                    "index_url": "https://store.boxxy.dev/v1/characters.json",
                    "sha256": "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                },
                "themes": {
                    "status": "active",
                    "count": 1,
                    "index_url": "https://boxxy-dev.github.io/boxxy-store/v1/themes.json",
                    "sha256": "dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd"
                },
                "skills": {
                    "status": "active",
                    "count": 1,
                    "index_url": "https://boxxy-dev.github.io/boxxy-store/v1/skills.json",
                    "sha256": "ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff"
                }
            }
        });
        fs::write(
            server_dir.join("v1/store.json"),
            serde_json::to_vec_pretty(&store_json).unwrap(),
        )
        .unwrap();

        let base_url = format!("file://{}", server_dir.display());
        let client = StoreClient::with_paths(&base_url, cache_dir);

        // 1. First fetch downloads fresh characters, themes & skills catalogs independently
        let first = client.fetch_characters_catalog(false).await.unwrap();
        assert_eq!(first.source, CatalogSource::NetworkFresh);
        assert_eq!(first.catalog.items.len(), 1);

        let first_themes = client.fetch_themes_catalog(false).await.unwrap();
        assert_eq!(first_themes.source, CatalogSource::NetworkFresh);
        assert_eq!(first_themes.catalog.items.len(), 1);
        assert_eq!(first_themes.catalog.items[0].slug, "slate-ocean");

        let first_skills = client.fetch_skills_catalog(false).await.unwrap();
        assert_eq!(first_skills.source, CatalogSource::NetworkFresh);
        assert_eq!(first_skills.catalog.items.len(), 1);
        assert_eq!(first_skills.catalog.items[0].slug, "git-commit-coach");

        // 2. Removing remote index files proves second fetch short-circuits on matching sha256!
        fs::remove_file(server_dir.join("v1/characters.json")).unwrap();
        fs::remove_file(server_dir.join("v1/themes.json")).unwrap();
        fs::remove_file(server_dir.join("v1/skills.json")).unwrap();
        let second = client.fetch_characters_catalog(false).await.unwrap();
        assert_eq!(second.source, CatalogSource::CacheNotModified);
        let second_themes = client.fetch_themes_catalog(false).await.unwrap();
        assert_eq!(second_themes.source, CatalogSource::CacheNotModified);
        let second_skills = client.fetch_skills_catalog(false).await.unwrap();
        assert_eq!(second_skills.source, CatalogSource::CacheNotModified);

        // 3. Asset fetch verifies SHA-256 and caches by content hash
        let cached_asset = client
            .fetch_cached_asset(
                "https://store.boxxy.dev/assets/characters/alpha-mentor/AVATAR.png",
                &avatar_sha,
            )
            .await
            .unwrap();
        assert!(cached_asset.is_file());

        // Wrong SHA-256 is rejected before caching
        let wrong_sha = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
        let bad_res = client
            .fetch_cached_asset(
                "https://store.boxxy.dev/assets/characters/alpha-mentor/AVATAR.png",
                wrong_sha,
            )
            .await;
        assert!(matches!(bad_res, Err(StoreError::ChecksumMismatch { .. })));

        // 4. Removing store.json triggers graceful offline cache fallback for all categories
        fs::remove_file(server_dir.join("v1/store.json")).unwrap();
        let offline = client.fetch_characters_catalog(false).await.unwrap();
        assert!(offline.source.is_offline());
        assert_eq!(offline.catalog.items[0].slug, "alpha-mentor");

        let offline_themes = client.fetch_themes_catalog(false).await.unwrap();
        assert!(offline_themes.source.is_offline());
        assert_eq!(offline_themes.catalog.items[0].slug, "slate-ocean");

        let offline_skills = client.fetch_skills_catalog(false).await.unwrap();
        assert!(offline_skills.source.is_offline());
        assert_eq!(offline_skills.catalog.items[0].slug, "git-commit-coach");
    }
}
