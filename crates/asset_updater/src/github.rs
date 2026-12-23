//! Shared GitHub Releases client for Boxxy asset updaters.
//!
//! Supports HTTP `ETag` (`If-None-Match` -> `304 Not Modified`) zero-quota caching,
//! rate-limit backoff, `GH_TOKEN` / `GITHUB_TOKEN` auth fallback, optional
//! `release-manifest.json` hydration, bounded downloads, and SHA-256 verification.

use crate::model::UpdateError;
use crate::store::{AssetUpdateStateStore, CachedGitHubEntry};
use futures_util::StreamExt as _;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::fs;
use std::io::Read as _;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

pub const DEFAULT_GITHUB_API_BASE: &str = "https://api.github.com";
const USER_AGENT_VALUE: &str = concat!("boxxy-terminal/", env!("CARGO_PKG_VERSION"));
const API_TIMEOUT: Duration = Duration::from_secs(15);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);
const MAX_SUMS_BYTES: usize = 64 * 1024;
const MAX_MANIFEST_BYTES: usize = 16 * 1024;
const DEFAULT_RATE_LIMIT_BACKOFF: Duration = Duration::from_secs(300);
const MAX_RATE_LIMIT_BACKOFF: Duration = Duration::from_secs(3600);

/// Single release asset entry in a GitHub Release response.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GithubAsset {
    pub name: String,
    pub url: String,
    #[serde(default)]
    pub browser_download_url: Option<String>,
    #[serde(default)]
    pub digest: Option<String>,
    #[serde(default)]
    pub size: Option<u64>,
}

/// GitHub Release response payload (`/repos/{owner}/{repo}/releases/tags/{tag}`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GithubRelease {
    pub tag_name: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub html_url: Option<String>,
    #[serde(default)]
    pub target_commitish: Option<String>,
    pub created_at: String,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub assets: Vec<GithubAsset>,
}

/// Optional structured `release-manifest.json` uploaded alongside nightly artifacts.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ReleaseManifest {
    #[serde(default)]
    pub schema_version: u32,
    #[serde(default)]
    pub commit: Option<String>,
    #[serde(default)]
    pub published_at: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub extension_sha256: Option<String>,
    #[serde(default)]
    pub shell_versions: Vec<String>,
    #[serde(default)]
    pub min_boxxy_version: Option<String>,
}

/// Enriched release returned by [`GitHubReleaseClient::fetch_release_by_tag`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedGitHubRelease {
    pub release: GithubRelease,
    pub commit: String,
    pub summary: Option<String>,
    pub manifest: Option<ReleaseManifest>,
    pub from_etag_cache: bool,
}

#[derive(Debug, Deserialize)]
struct GithubCommitRef {
    sha: String,
}

struct ClientInner {
    http: reqwest::Client,
    api_base: String,
    store: AssetUpdateStateStore,
    backoff_until: Mutex<Option<Instant>>,
}

/// Cloneable GitHub Releases client sharing an HTTP connection pool, `ETag` state store,
/// and rate-limit backoff window.
#[derive(Clone)]
pub struct GitHubReleaseClient {
    inner: Arc<ClientInner>,
}

impl Default for GitHubReleaseClient {
    fn default() -> Self {
        Self::new(AssetUpdateStateStore::new())
    }
}

impl GitHubReleaseClient {
    #[must_use]
    pub fn new(store: AssetUpdateStateStore) -> Self {
        Self::with_api_base(DEFAULT_GITHUB_API_BASE, store)
    }

    #[must_use]
    pub fn with_api_base(api_base: impl Into<String>, store: AssetUpdateStateStore) -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            inner: Arc::new(ClientInner {
                http,
                api_base: api_base.into().trim_end_matches('/').to_string(),
                store,
                backoff_until: Mutex::new(None),
            }),
        }
    }

    #[must_use]
    pub fn api_base(&self) -> &str {
        &self.inner.api_base
    }

    #[must_use]
    pub fn is_rate_limited(&self) -> bool {
        let mut guard = self.inner.backoff_until.lock();
        if let Some(until) = *guard {
            if Instant::now() < until {
                return true;
            }
            *guard = None;
        }
        false
    }

    fn record_rate_limit(&self, headers: &reqwest::header::HeaderMap) {
        let wait = parse_rate_limit_backoff(headers);
        *self.inner.backoff_until.lock() = Some(Instant::now() + wait);
    }

    /// Fetches `/repos/{owner}/{repo}/releases/tags/{tag}` using conditional `If-None-Match`
    /// when a cached `ETag` is available.
    ///
    /// # Errors
    /// Returns [`UpdateError`] on network failure, rate limiting, `404`, or malformed JSON.
    #[allow(clippy::too_many_lines)]
    pub async fn fetch_release_by_tag(
        &self,
        repo_owner: &str,
        repo_name: &str,
        tag: &str,
    ) -> Result<ResolvedGitHubRelease, UpdateError> {
        if self.is_rate_limited() {
            return Err(UpdateError::RateLimited);
        }

        let cache_key = format!("{repo_owner}/{repo_name}@{tag}");
        let cached = self.inner.store.get_github_etag(&cache_key);
        let if_none_match = cached.as_ref().map(|c| c.etag.as_str());

        let url = format!(
            "{}/repos/{repo_owner}/{repo_name}/releases/tags/{tag}",
            self.inner.api_base
        );
        let resp = self
            .api_get(
                &url,
                "application/vnd.github+json",
                API_TIMEOUT,
                if_none_match,
            )
            .await?;

        if resp.status() == reqwest::StatusCode::NOT_MODIFIED
            && let Some(hit) = cached
            && let Ok(release) = serde_json::from_str::<GithubRelease>(&hit.release_json)
        {
            let manifest = hit
                .manifest_json
                .as_deref()
                .and_then(|raw| serde_json::from_str::<ReleaseManifest>(raw).ok());
            return Ok(ResolvedGitHubRelease {
                release,
                commit: hit.resolved_commit,
                summary: hit.summary,
                manifest,
                from_etag_cache: true,
            });
        }

        if resp.status() == reqwest::StatusCode::NOT_FOUND {
            return Err(UpdateError::Network(format!(
                "No '{tag}' release found on GitHub for {repo_owner}/{repo_name}"
            )));
        }
        if is_github_rate_limit_response(resp.status(), resp.headers()) {
            self.record_rate_limit(resp.headers());
            return Err(UpdateError::RateLimited);
        }
        if !resp.status().is_success() {
            return Err(UpdateError::Network(format!(
                "GitHub API returned HTTP {}",
                resp.status()
            )));
        }

        let etag = resp
            .headers()
            .get(reqwest::header::ETAG)
            .and_then(|v| v.to_str().ok())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned);

        let body_bytes = resp.bytes().await.map_err(|e| {
            UpdateError::Network(format!("Failed reading GitHub release body: {e}"))
        })?;
        let release_json = String::from_utf8(body_bytes.to_vec())
            .map_err(|e| UpdateError::Network(format!("Invalid UTF-8 in GitHub release: {e}")))?;
        let release: GithubRelease = serde_json::from_str(&release_json)
            .map_err(|e| UpdateError::Network(format!("Invalid GitHub release payload: {e}")))?;

        let (manifest, manifest_json) = self.fetch_optional_manifest(&release).await;

        let commit = if let Some(sha) = manifest
            .as_ref()
            .and_then(|m| m.commit.as_deref())
            .filter(|s| is_hex_sha(s))
        {
            shorten_sha(sha)
        } else {
            self.resolve_release_commit(repo_owner, repo_name, &release)
                .await
        };

        let summary = manifest
            .as_ref()
            .and_then(|m| m.summary.as_deref())
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(ToOwned::to_owned)
            .or_else(|| {
                release
                    .body
                    .as_deref()
                    .and_then(extract_summary_from_release_body)
            });

        if let Some(etag) = etag {
            self.inner
                .store
                .put_github_etag(
                    cache_key,
                    CachedGitHubEntry {
                        etag,
                        release_json,
                        resolved_commit: commit.clone(),
                        summary: summary.clone(),
                        manifest_json,
                    },
                )
                .await;
        }

        Ok(ResolvedGitHubRelease {
            release,
            commit,
            summary,
            manifest,
            from_etag_cache: false,
        })
    }

    async fn fetch_optional_manifest(
        &self,
        release: &GithubRelease,
    ) -> (Option<ReleaseManifest>, Option<String>) {
        let Some(asset) = release
            .assets
            .iter()
            .find(|a| a.name.eq_ignore_ascii_case("release-manifest.json"))
        else {
            return (None, None);
        };
        let dl_url = asset.browser_download_url.as_deref().unwrap_or(&asset.url);
        let Ok(resp) = self
            .api_get(dl_url, "application/octet-stream", API_TIMEOUT, None)
            .await
        else {
            return (None, None);
        };
        if !resp.status().is_success() {
            return (None, None);
        }
        let Ok(bytes) = resp.bytes().await else {
            return (None, None);
        };
        if bytes.len() > MAX_MANIFEST_BYTES {
            return (None, None);
        }
        let Ok(raw) = String::from_utf8(bytes.to_vec()) else {
            return (None, None);
        };
        let Ok(parsed) = serde_json::from_str::<ReleaseManifest>(&raw) else {
            return (None, None);
        };
        (Some(parsed), Some(raw))
    }

    async fn resolve_release_commit(
        &self,
        repo_owner: &str,
        repo_name: &str,
        release: &GithubRelease,
    ) -> String {
        if let Some(ref commitish) = release.target_commitish
            && is_hex_sha(commitish)
        {
            return shorten_sha(commitish);
        }
        if let Some(ref title) = release.name
            && let Some(sha) = extract_commit_from_release_title(title)
        {
            return sha;
        }
        if let Some(ref body) = release.body
            && let Some(sha) = extract_commit_from_release_body(body)
        {
            return sha;
        }

        let url = format!(
            "{}/repos/{repo_owner}/{repo_name}/commits/{}",
            self.inner.api_base, release.tag_name
        );
        if let Ok(resp) = self
            .api_get(
                &url,
                "application/vnd.github+json",
                Duration::from_secs(10),
                None,
            )
            .await
            && resp.status().is_success()
            && let Ok(commit_ref) = resp.json::<GithubCommitRef>().await
            && is_hex_sha(&commit_ref.sha)
        {
            return shorten_sha(&commit_ref.sha);
        }

        release.tag_name.clone()
    }

    async fn api_get(
        &self,
        url: &str,
        accept: &str,
        timeout: Duration,
        if_none_match: Option<&str>,
    ) -> Result<reqwest::Response, UpdateError> {
        let token = github_token_from_env();
        let build_req = |with_token: Option<&str>| {
            let mut req = self
                .inner
                .http
                .get(url)
                .timeout(timeout)
                .header(reqwest::header::USER_AGENT, USER_AGENT_VALUE)
                .header(reqwest::header::ACCEPT, accept);
            if let Some(etag) = if_none_match {
                req = req.header(reqwest::header::IF_NONE_MATCH, etag);
            }
            if let Some(tok) = with_token {
                req = req.header(reqwest::header::AUTHORIZATION, format!("Bearer {tok}"));
            }
            req
        };

        let mut resp = build_req(token.as_deref())
            .send()
            .await
            .map_err(|e| UpdateError::Network(e.to_string()))?;

        // Retry unauthenticated if a stale local GH_TOKEN caused 401/403 (unless rate-limited).
        if (resp.status() == reqwest::StatusCode::UNAUTHORIZED
            || (resp.status() == reqwest::StatusCode::FORBIDDEN
                && !is_github_rate_limit_response(resp.status(), resp.headers())))
            && token.is_some()
        {
            resp = build_req(None)
                .send()
                .await
                .map_err(|e| UpdateError::Network(e.to_string()))?;
        }

        Ok(resp)
    }

    /// Streams `url` to `dest` with a strict `max_bytes` ceiling.
    ///
    /// # Errors
    /// Returns [`UpdateError`] if the HTTP download fails or exceeds `max_bytes`.
    pub async fn download_to_path_bounded(
        &self,
        url: &str,
        dest: &Path,
        max_bytes: u64,
    ) -> Result<(), UpdateError> {
        let mut req = self
            .inner
            .http
            .get(url)
            .timeout(DOWNLOAD_TIMEOUT)
            .header(reqwest::header::USER_AGENT, USER_AGENT_VALUE)
            .header(reqwest::header::ACCEPT, "application/octet-stream");

        if url.starts_with("https://api.github.com/")
            && let Some(token) = github_token_from_env()
        {
            req = req.header(reqwest::header::AUTHORIZATION, format!("Bearer {token}"));
        }

        let resp = req
            .send()
            .await
            .map_err(|e| UpdateError::Network(format!("Download failed: {e}")))?;
        if is_github_rate_limit_response(resp.status(), resp.headers()) {
            self.record_rate_limit(resp.headers());
            return Err(UpdateError::RateLimited);
        }
        if !resp.status().is_success() {
            return Err(UpdateError::Network(format!(
                "Download failed with HTTP {}",
                resp.status()
            )));
        }
        if let Some(len) = resp.content_length()
            && len > max_bytes
        {
            return Err(UpdateError::Verification(format!(
                "Archive size ({len} bytes) exceeds safety limit ({max_bytes} bytes)"
            )));
        }

        let mut file = tokio::fs::File::create(dest)
            .await
            .map_err(|e| UpdateError::Install(format!("Failed creating temporary archive: {e}")))?;
        let mut total: u64 = 0;
        let mut stream = resp.bytes_stream();
        while let Some(chunk_res) = stream.next().await {
            let chunk = chunk_res.map_err(|e| {
                UpdateError::Network(format!("Stream interrupted during download: {e}"))
            })?;
            total = total.saturating_add(chunk.len() as u64);
            if total > max_bytes {
                return Err(UpdateError::Verification(format!(
                    "Archive exceeded maximum allowed size ({max_bytes} bytes)"
                )));
            }
            tokio::io::AsyncWriteExt::write_all(&mut file, &chunk)
                .await
                .map_err(|e| UpdateError::Install(format!("Failed writing archive chunk: {e}")))?;
        }
        tokio::io::AsyncWriteExt::flush(&mut file)
            .await
            .map_err(|e| UpdateError::Install(format!("Failed flushing archive: {e}")))?;
        Ok(())
    }

    /// Verifies `archive_path` against either an inline `"sha256:<hex>"` digest, raw sums text,
    /// or a remote `SHA256SUMS.txt` URL.
    ///
    /// # Errors
    /// Returns [`UpdateError`] if fetching sums fails, `asset_name` is missing, or SHA-256 mismatches.
    pub async fn verify_archive_checksum(
        &self,
        checksum_source: &str,
        asset_name: &str,
        archive_path: &Path,
    ) -> Result<(), UpdateError> {
        let raw_checksum =
            if checksum_source.starts_with("http://") || checksum_source.starts_with("https://") {
                let resp = self
                    .api_get(
                        checksum_source,
                        "application/octet-stream",
                        API_TIMEOUT,
                        None,
                    )
                    .await?;
                if !resp.status().is_success() {
                    return Err(UpdateError::Verification(format!(
                        "Failed to download SHA256SUMS (HTTP {})",
                        resp.status()
                    )));
                }
                let bytes = resp
                    .bytes()
                    .await
                    .map_err(|e| UpdateError::Network(format!("Failed reading SHA256SUMS: {e}")))?;
                if bytes.len() > MAX_SUMS_BYTES {
                    return Err(UpdateError::Verification(
                        "Checksum file exceeded 64 KiB limit".to_string(),
                    ));
                }
                String::from_utf8(bytes.to_vec()).map_err(|_| {
                    UpdateError::Verification("Checksum file contained invalid UTF-8".to_string())
                })?
            } else {
                checksum_source.to_string()
            };

        let expected =
            parse_expected_sha256(&raw_checksum, asset_name).map_err(UpdateError::Verification)?;
        let path_owned = archive_path.to_path_buf();
        let actual = tokio::task::spawn_blocking(move || hash_file_sha256(&path_owned))
            .await
            .map_err(|e| UpdateError::Verification(format!("Hash worker panicked: {e}")))?
            .map_err(UpdateError::Verification)?;

        if actual != expected {
            return Err(UpdateError::Verification(format!(
                "SHA-256 checksum mismatch (expected {expected}, got {actual})"
            )));
        }
        Ok(())
    }
}

#[must_use]
pub fn github_token_from_env() -> Option<String> {
    for var in ["GH_TOKEN", "GITHUB_TOKEN"] {
        if let Ok(val) = std::env::var(var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

#[must_use]
pub fn is_hex_sha(raw: &str) -> bool {
    let trimmed = raw.trim();
    (7..=40).contains(&trimmed.len()) && trimmed.chars().all(|c| c.is_ascii_hexdigit())
}

#[must_use]
pub fn shorten_sha(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() > 7 && is_hex_sha(trimmed) {
        trimmed[..7].to_ascii_lowercase()
    } else {
        trimmed.to_ascii_lowercase()
    }
}

#[must_use]
pub fn commits_match(a: &str, b: &str) -> bool {
    let a = a.trim();
    let b = b.trim();
    if !is_hex_sha(a) || !is_hex_sha(b) {
        return false;
    }
    let al = a.to_ascii_lowercase();
    let bl = b.to_ascii_lowercase();
    al.starts_with(&bl) || bl.starts_with(&al)
}

#[must_use]
pub fn extract_commit_from_release_title(title: &str) -> Option<String> {
    // Matches `Nightly (2026-12-02 - abc1234)` produced by `.github/workflows/nightly.yml`.
    let inside = title.rsplit_once('-')?.1.trim_end_matches(')').trim();
    is_hex_sha(inside).then(|| shorten_sha(inside))
}

#[must_use]
pub fn extract_commit_from_release_body(body: &str) -> Option<String> {
    // Matches `- **Commit:** \`abc1234\` — ...` in nightly release notes.
    for line in body.lines() {
        if let Some((_, rest)) = line.split_once("**Commit:**")
            && let Some((_, after_tick)) = rest.split_once('`')
            && let Some((sha, _)) = after_tick.split_once('`')
            && is_hex_sha(sha)
        {
            return Some(shorten_sha(sha));
        }
    }
    None
}

#[must_use]
pub fn extract_summary_from_release_body(body: &str) -> Option<String> {
    // Extracts `<subject>` from `- **Commit:** \`abc1234\` — <subject>` when present.
    for line in body.lines() {
        if let Some((_, rest)) = line.split_once("**Commit:**")
            && let Some((_, after_open)) = rest.split_once('`')
            && let Some((_, after_close)) = after_open.split_once('`')
        {
            let trimmed = after_close
                .trim()
                .trim_start_matches('—')
                .trim_start_matches('-')
                .trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_string());
            }
        }
    }
    None
}

#[must_use]
pub fn resolve_checksum_source(release: &GithubRelease, asset: &GithubAsset) -> Option<String> {
    let sums_asset = release
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("SHA256SUMS.txt"))
        .or_else(|| {
            let per_file = format!("{}.sha256", asset.name);
            release.assets.iter().find(|a| a.name == per_file)
        });

    asset.digest.clone().or_else(|| {
        sums_asset.map(|a| {
            a.browser_download_url
                .as_deref()
                .unwrap_or(&a.url)
                .to_string()
        })
    })
}

/// Parses an expected 64-character lowercase SHA-256 hex digest for `asset_name` from
/// either `"sha256:<hex>"` or a `SHA256SUMS.txt` body.
///
/// # Errors
/// Returns a descriptive error string if no valid 64-character hex digest matches `asset_name`.
pub fn parse_expected_sha256(raw_source: &str, asset_name: &str) -> Result<String, String> {
    let trimmed = raw_source.trim();
    if let Some(hex) = trimmed.strip_prefix("sha256:") {
        let clean = hex.trim();
        if clean.len() == 64 && clean.chars().all(|c| c.is_ascii_hexdigit()) {
            return Ok(clean.to_ascii_lowercase());
        }
        return Err(String::from("Invalid sha256 digest format in GitHub asset"));
    }

    for line in trimmed.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split_whitespace();
        let Some(hash_tok) = parts.next() else {
            continue;
        };
        if hash_tok.len() != 64 || !hash_tok.chars().all(|c| c.is_ascii_hexdigit()) {
            continue;
        }
        match parts.next() {
            None => return Ok(hash_tok.to_ascii_lowercase()),
            Some(file_tok) => {
                let normalized = file_tok.trim_start_matches('*').trim_start_matches("./");
                if normalized == asset_name {
                    return Ok(hash_tok.to_ascii_lowercase());
                }
            }
        }
    }

    Err(format!(
        "No matching SHA-256 entry found for '{asset_name}'"
    ))
}

fn hash_file_sha256(path: &Path) -> Result<String, String> {
    let mut file =
        fs::File::open(path).map_err(|e| format!("Failed to open archive for hashing: {e}"))?;
    let mut hasher = Sha256::new();
    let mut buf = [0_u8; 16 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| format!("Failed reading archive for hashing: {e}"))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

fn is_github_rate_limit_response(
    status: reqwest::StatusCode,
    headers: &reqwest::header::HeaderMap,
) -> bool {
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return true;
    }
    if status == reqwest::StatusCode::FORBIDDEN {
        if headers.contains_key(reqwest::header::RETRY_AFTER) {
            return true;
        }
        if headers
            .get("x-ratelimit-remaining")
            .and_then(|v| v.to_str().ok())
            .is_some_and(|v| v.trim() == "0")
        {
            return true;
        }
    }
    false
}

fn parse_rate_limit_backoff(headers: &reqwest::header::HeaderMap) -> Duration {
    if let Some(secs) = headers
        .get(reqwest::header::RETRY_AFTER)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())
    {
        return Duration::from_secs(secs.clamp(1, MAX_RATE_LIMIT_BACKOFF.as_secs()));
    }
    if let Some(reset_epoch) = headers
        .get("x-ratelimit-reset")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())
        && let Ok(now) = SystemTime::now().duration_since(UNIX_EPOCH)
        && reset_epoch > now.as_secs()
    {
        let diff = reset_epoch - now.as_secs();
        return Duration::from_secs(diff.clamp(1, MAX_RATE_LIMIT_BACKOFF.as_secs()));
    }
    DEFAULT_RATE_LIMIT_BACKOFF
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    #[test]
    fn extracts_commit_and_summary_from_release_metadata() {
        assert_eq!(
            extract_commit_from_release_title("Nightly (2026-12-02 - e4f5a6b)").as_deref(),
            Some("e4f5a6b")
        );
        let body =
            "Automated nightly build.\n\n- **Commit:** `63ef57b` — feat: add spotlight focus\n";
        assert_eq!(
            extract_commit_from_release_body(body).as_deref(),
            Some("63ef57b")
        );
        assert_eq!(
            extract_summary_from_release_body(body).as_deref(),
            Some("feat: add spotlight focus")
        );
    }

    #[test]
    fn parses_sums_file_and_github_digest() {
        let digest = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
        let sums = format!(
            "0000000000000000000000000000000000000000000000000000000000000000  other.zip\n\
             {digest}  example-nightly.tar.gz\n"
        );
        assert_eq!(
            parse_expected_sha256(&sums, "example-nightly.tar.gz").unwrap(),
            digest
        );
        assert_eq!(
            parse_expected_sha256(&format!("sha256:{digest}"), "example-nightly.tar.gz").unwrap(),
            digest
        );
        assert!(parse_expected_sha256(&sums, "nonexistent.tar.gz").is_err());
    }

    #[tokio::test]
    async fn etag_304_not_modified_reuses_cached_release_and_429_triggers_backoff() {
        let tmp = tempfile::tempdir().unwrap();
        let store = AssetUpdateStateStore::with_path(tmp.path().join("state.json"));

        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let hit_count = Arc::new(AtomicUsize::new(0));
        let hits_bg = hit_count.clone();

        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    break;
                };
                let seq = hits_bg.fetch_add(1, Ordering::SeqCst);
                let mut req_buf = [0_u8; 4096];
                let n = stream.read(&mut req_buf).await.unwrap_or(0);
                let req_str = String::from_utf8_lossy(&req_buf[..n]).to_ascii_lowercase();

                let resp = match seq {
                    0 => {
                        let body = serde_json::json!({
                            "tag_name": "nightly",
                            "name": "Nightly (2026-12-12 - a1b2c3d)",
                            "body": "- **Commit:** `a1b2c3d` — perf: improve ipc",
                            "created_at": "2026-12-12T03:00:00Z",
                            "published_at": "2026-12-12T03:00:00Z",
                            "assets": []
                        })
                        .to_string();
                        format!(
                            "HTTP/1.1 200 OK\r\nETag: \"etag-v1\"\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        )
                    }
                    1 => {
                        assert!(
                            req_str.contains("if-none-match: \"etag-v1\""),
                            "second request must include If-None-Match header"
                        );
                        "HTTP/1.1 304 Not Modified\r\nETag: \"etag-v1\"\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
                    }
                    _ => {
                        "HTTP/1.1 429 Too Many Requests\r\nRetry-After: 60\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_string()
                    }
                };
                let _ = stream.write_all(resp.as_bytes()).await;
            }
        });

        let client = GitHubReleaseClient::with_api_base(format!("http://{addr}"), store);

        // 1. Initial 200 OK populates ETag cache
        let first = client
            .fetch_release_by_tag("boxxy-dev", "synthetic-repo", "nightly")
            .await
            .unwrap();
        assert!(!first.from_etag_cache);
        assert_eq!(first.commit, "a1b2c3d");
        assert_eq!(first.summary.as_deref(), Some("perf: improve ipc"));

        // 2. Subsequent call sends If-None-Match and receives 304 Not Modified -> cache hit!
        let second = client
            .fetch_release_by_tag("boxxy-dev", "synthetic-repo", "nightly")
            .await
            .unwrap();
        assert!(second.from_etag_cache);
        assert_eq!(second.commit, "a1b2c3d");
        assert_eq!(second.summary.as_deref(), Some("perf: improve ipc"));

        // 3. Different repo hits 429 -> records backoff, and immediate retry short-circuits locally
        let err = client
            .fetch_release_by_tag("boxxy-dev", "rate-limited-repo", "nightly")
            .await
            .unwrap_err();
        assert!(matches!(err, UpdateError::RateLimited));
        assert!(client.is_rate_limited());

        let hits_before = hit_count.load(Ordering::SeqCst);
        let short_circuited = client
            .fetch_release_by_tag("boxxy-dev", "rate-limited-repo", "nightly")
            .await
            .unwrap_err();
        assert!(matches!(short_circuited, UpdateError::RateLimited));
        assert_eq!(
            hit_count.load(Ordering::SeqCst),
            hits_before,
            "backoff window must prevent hitting the server again"
        );
    }
}
