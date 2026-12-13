pub mod whats_new;

use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::LazyLock;
use std::time::Duration;

use anyhow::{Context, Result};
use self_update::check_interval::UpdateCheckGuard;
use self_update::http::header::{ACCEPT, AUTHORIZATION, USER_AGENT};
use self_update::{ArchiveKind, Checksum, Compression, Download, Extract, MoveAll};
use serde::Deserialize;
use sha2::{Digest, Sha256, Sha512};

pub const CURRENT_COMMIT: &str = env!("GIT_HASH");

pub(crate) const REPO_OWNER: &str = "boxxy-dev";
pub(crate) const REPO_NAME: &str = "boxxy";
pub(crate) const GITHUB_API_BASE: &str = "https://api.github.com";
pub(crate) const USER_AGENT_VALUE: &str = concat!("boxxy-terminal/", env!("CARGO_PKG_VERSION"));
const CHECK_THROTTLE_INTERVAL: Duration = Duration::from_secs(60); // 60s burst guard across multi-window opens
const MAX_UPDATE_ARCHIVE_BYTES: u64 = 250 * 1024 * 1024; // 250 MiB safety cap

pub(crate) fn http_client() -> &'static reqwest::Client {
    static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
        reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    });
    &CLIENT
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateInfo {
    pub version: String,
    pub current_commit: String,
    pub new_commit: String,
    pub date: String,
    pub download_url: String,
    pub checksum_source: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GithubAsset {
    name: String,
    url: String,
    browser_download_url: Option<String>,
    digest: Option<String>,
}

#[derive(Debug, Deserialize)]
struct GithubRelease {
    tag_name: String,
    #[serde(default)]
    target_commitish: Option<String>,
    created_at: String,
    published_at: Option<String>,
    assets: Vec<GithubAsset>,
}

#[derive(Debug, Deserialize)]
struct GithubCommitRef {
    sha: String,
}

pub(crate) fn is_hex_sha(s: &str) -> bool {
    let trimmed = s.trim();
    (7..=40).contains(&trimmed.len()) && trimmed.chars().all(|c| c.is_ascii_hexdigit())
}

/// Handles background update checking, verification, extraction, and atomic multi-binary installation.
pub struct Updater;

impl Updater {
    /// Performs a `GET` against the GitHub JSON API using the shared `reqwest::Client`.
    /// Injects `GH_TOKEN`/`GITHUB_TOKEN` when present and retries unauthenticated on 401/403
    /// so a stale or mis-scoped local token never breaks public release/changelog checks.
    pub(crate) async fn github_api_get(url: &str, timeout: Duration) -> Result<reqwest::Response> {
        let client = http_client();
        let token = Self::github_token_from_env();

        let mut req = client
            .get(url)
            .timeout(timeout)
            .header(USER_AGENT, USER_AGENT_VALUE)
            .header(ACCEPT, "application/vnd.github+json");

        if let Some(ref token) = token {
            req = req.header(AUTHORIZATION, format!("Bearer {token}"));
        }

        let mut resp = req.send().await?;
        if (resp.status() == reqwest::StatusCode::UNAUTHORIZED
            || resp.status() == reqwest::StatusCode::FORBIDDEN)
            && token.is_some()
        {
            log::debug!(
                "Authenticated GitHub request to {url} returned {}; retrying unauthenticated.",
                resp.status()
            );
            resp = client
                .get(url)
                .timeout(timeout)
                .header(USER_AGENT, USER_AGENT_VALUE)
                .header(ACCEPT, "application/vnd.github+json")
                .send()
                .await?;
        }

        Ok(resp)
    }

    /// Checks for a new nightly build on GitHub.
    ///
    /// Uses `UpdateCheckGuard` to throttle background checks, queries `/releases/tags/nightly`
    /// directly, and resolves both the current and incoming commit SHAs.
    pub async fn check_for_update() -> Result<Option<UpdateInfo>> {
        if !boxxy_sys_utils::can_self_update() {
            return Ok(None);
        }

        let app_dir = Self::get_app_dir()?;
        let _ = tokio::fs::create_dir_all(&app_dir).await;

        let guard_path = app_dir.join(".last_update_check");
        let should_check = tokio::task::spawn_blocking(move || {
            let guard = UpdateCheckGuard::new(guard_path, CHECK_THROTTLE_INTERVAL);
            guard.should_check()
        })
        .await
        .context("UpdateCheckGuard task panicked")?;

        match should_check {
            Ok(false) => {
                log::debug!("Update check throttled by UpdateCheckGuard; skipping.");
                return Ok(None);
            }
            Ok(true) => {}
            Err(e) => {
                log::debug!("UpdateCheckGuard read warning ({e}); proceeding with check.");
            }
        }

        log::debug!("Checking GitHub for nightly updates...");

        let Some(nightly) = Self::fetch_nightly_release(GITHUB_API_BASE).await? else {
            return Ok(None);
        };

        // Check if we have already installed this specific build date.
        // Accepts both `published_at` and `created_at` so installs upgraded from the
        // pre-1.3.0 updater (which wrote `created_at` into `.last_update`) are recognized
        // as up-to-date and migrated cleanly without prompting to re-download the same build.
        let last_update_path = app_dir.join(".last_update");
        let guard_record_path = app_dir.join(".last_update_check");
        let already_installed = {
            let p = last_update_path.clone();
            let created = nightly.created_at.clone();
            let published = nightly.published_at.clone();
            tokio::task::spawn_blocking(move || {
                let dummy = GithubRelease {
                    tag_name: String::new(),
                    target_commitish: None,
                    created_at: created,
                    published_at: published,
                    assets: Vec::new(),
                };
                Self::is_release_already_installed(&p, &dummy)
            })
            .await
            .unwrap_or(false)
        };

        if already_installed {
            let _ = tokio::task::spawn_blocking(move || {
                let _ = UpdateCheckGuard::new(guard_record_path, CHECK_THROTTLE_INTERVAL)
                    .record_check();
            })
            .await;
            return Ok(None);
        }

        let new_commit = Self::resolve_release_commit(GITHUB_API_BASE, &nightly).await;
        let current_commit = whats_new::shorten_sha(CURRENT_COMMIT);

        if current_commit != "unknown"
            && !current_commit.is_empty()
            && is_hex_sha(&new_commit)
            && current_commit == new_commit
        {
            log::debug!(
                "Running binary commit ({current_commit}) already matches nightly release; skipping update."
            );
            let release_date = nightly
                .published_at
                .as_deref()
                .unwrap_or(&nightly.created_at)
                .trim()
                .to_string();
            let _ = tokio::fs::write(&last_update_path, release_date).await;
            let _ = tokio::task::spawn_blocking(move || {
                let _ = UpdateCheckGuard::new(guard_record_path, CHECK_THROTTLE_INTERVAL)
                    .record_check();
            })
            .await;
            return Ok(None);
        }

        let target_arch = if cfg!(target_arch = "x86_64") {
            "x86_64"
        } else {
            "aarch64"
        };

        Ok(Self::select_nightly_asset(
            &nightly,
            target_arch,
            &current_commit,
            &new_commit,
        ))
    }

    async fn resolve_release_commit(api_base: &str, nightly: &GithubRelease) -> String {
        if let Some(ref commitish) = nightly.target_commitish
            && is_hex_sha(commitish)
        {
            return whats_new::shorten_sha(commitish);
        }

        if let Ok(Some(sha)) = Self::fetch_tag_commit_sha(api_base, &nightly.tag_name).await {
            return whats_new::shorten_sha(&sha);
        }

        nightly.tag_name.clone()
    }

    async fn fetch_tag_commit_sha(api_base: &str, tag: &str) -> Result<Option<String>> {
        let url = format!(
            "{}/repos/{}/{}/commits/{}",
            api_base.trim_end_matches('/'),
            REPO_OWNER,
            REPO_NAME,
            tag
        );

        let resp = Self::github_api_get(&url, Duration::from_secs(10)).await?;
        let status = resp.status();
        if !status.is_success() {
            let err = self_update::Error::http_status_error_with_headers(
                status.as_u16(),
                &url,
                resp.headers(),
            );
            if let self_update::Error::RateLimited { .. } = &err {
                log::warn!(
                    "GitHub API rate limit reached while resolving tag commit (retry delay: {:?})",
                    err.rate_limit_delay()
                );
            }
            return Ok(None);
        }

        let commit_ref: GithubCommitRef = resp.json().await?;
        if is_hex_sha(&commit_ref.sha) {
            Ok(Some(whats_new::shorten_sha(&commit_ref.sha)))
        } else {
            Ok(None)
        }
    }

    fn is_release_already_installed(last_update_path: &Path, nightly: &GithubRelease) -> bool {
        let Ok(last_id) = fs::read_to_string(last_update_path) else {
            return false;
        };
        let last_trimmed = last_id.trim();
        if last_trimmed.is_empty() {
            return false;
        }

        let release_date = nightly
            .published_at
            .as_deref()
            .unwrap_or(&nightly.created_at)
            .trim();
        let created_at = nightly.created_at.trim();

        if last_trimmed == release_date {
            return true;
        }
        if last_trimmed == created_at {
            // Migrate legacy `.last_update` value (`created_at` from self_update 0.44)
            // to the canonical `release_date` (`published_at`).
            let _ = fs::write(last_update_path, release_date);
            return true;
        }
        false
    }

    fn select_nightly_asset(
        nightly: &GithubRelease,
        target_arch: &str,
        current_commit: &str,
        new_commit: &str,
    ) -> Option<UpdateInfo> {
        let asset = nightly
            .assets
            .iter()
            .find(|a| a.name.contains(target_arch) && a.name.ends_with(".tar.gz"))?;

        let checksum_name = format!("{}.sha256", asset.name);
        let checksum_asset = nightly.assets.iter().find(|a| a.name == checksum_name);

        // Prefer the companion `.sha256` URL if present, falling back to GitHub's per-asset
        // `digest` field (`sha256:<hex>`).
        let checksum_source = checksum_asset
            .map(|a| {
                a.browser_download_url
                    .as_deref()
                    .unwrap_or(&a.url)
                    .to_string()
            })
            .or_else(|| asset.digest.clone());

        let download_url = asset
            .browser_download_url
            .as_deref()
            .unwrap_or(&asset.url)
            .to_string();

        let release_date = nightly
            .published_at
            .as_deref()
            .unwrap_or(&nightly.created_at)
            .to_string();

        Some(UpdateInfo {
            version: nightly.tag_name.clone(),
            current_commit: current_commit.to_string(),
            new_commit: new_commit.to_string(),
            date: release_date,
            download_url,
            checksum_source,
        })
    }

    async fn fetch_nightly_release(api_base: &str) -> Result<Option<GithubRelease>> {
        let url = format!(
            "{}/repos/{}/{}/releases/tags/nightly",
            api_base.trim_end_matches('/'),
            REPO_OWNER,
            REPO_NAME
        );

        let resp = Self::github_api_get(&url, Duration::from_secs(15)).await?;
        let status = resp.status();

        if !status.is_success() {
            let err = self_update::Error::http_status_error_with_headers(
                status.as_u16(),
                &url,
                resp.headers(),
            );
            match err {
                self_update::Error::NotFound { .. } => {
                    log::debug!("No nightly release found at {url}");
                    return Ok(None);
                }
                err @ self_update::Error::RateLimited { .. } => {
                    log::warn!(
                        "GitHub API rate limit reached while checking for updates (retry delay: {:?})",
                        err.rate_limit_delay()
                    );
                    return Ok(None);
                }
                other => return Err(other.into()),
            }
        }

        let release: GithubRelease = resp
            .json()
            .await
            .context("Failed to deserialize GitHub nightly release payload")?;
        Ok(Some(release))
    }

    /// Reads `GH_TOKEN` then `GITHUB_TOKEN` (matching `gh` CLI and `self_update 1.0` precedence).
    pub(crate) fn github_token_from_env() -> Option<String> {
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

    pub async fn download_update(
        url: String,
        date: String,
        new_commit: String,
        checksum_source: Option<String>,
    ) -> Result<PathBuf> {
        if !boxxy_sys_utils::can_self_update() {
            anyhow::bail!("Self-update is disabled in this build.");
        }

        log::info!("Starting update download from: {url}");
        let pending_dir = Self::get_app_dir()?.join("updates").join("pending");
        if tokio::fs::try_exists(&pending_dir).await.unwrap_or(false) {
            tokio::fs::remove_dir_all(&pending_dir).await?;
        }
        tokio::fs::create_dir_all(&pending_dir).await?;

        let asset_file_name = url
            .rsplit('/')
            .next()
            .filter(|s| !s.is_empty())
            .unwrap_or("update.tar.gz")
            .to_string();
        let tmp_tarball = pending_dir.join(&asset_file_name);

        Self::download_archive_with_retry(&url, &tmp_tarball).await?;

        log::info!("Download complete, verifying checksum...");

        if let Some(source) = checksum_source {
            Self::resolve_and_verify_checksum(&source, &asset_file_name, &tmp_tarball).await?;
        } else {
            log::warn!("No checksum source provided; skipping verification.");
        }

        log::info!("Extracting tarball via self_update::Extract...");
        let extract_dir = pending_dir.clone();
        let tarball_for_extract = tmp_tarball.clone();
        tokio::task::spawn_blocking(move || {
            Extract::from_source(&tarball_for_extract)
                .archive(ArchiveKind::Tar(Some(Compression::Gz)))
                .extract_into(&extract_dir)
        })
        .await
        .context("Failed to join archive extraction task")?
        .context("Failed to extract update archive")?;

        // Remove the downloaded archive after successful unpack so only the extracted tree remains.
        let _ = tokio::fs::remove_file(&tmp_tarball).await;

        log::info!("Extraction complete to: {}", pending_dir.display());

        // Persist the release date and target commit so apply_update_and_restart can write
        // .last_update and .whats_new_pending without a second network round-trip.
        tokio::fs::write(pending_dir.join(".update_date"), &date).await?;
        let trimmed_commit = new_commit.trim();
        if !trimmed_commit.is_empty() {
            let _ = tokio::fs::write(pending_dir.join(".update_commit"), trimmed_commit).await;
            let from_c = CURRENT_COMMIT.to_string();
            let to_c = trimmed_commit.to_string();
            if from_c != "unknown" && !from_c.is_empty() {
                tokio::spawn(async move {
                    let _ = whats_new::fetch_changelog_summary(&from_c, &to_c).await;
                });
            }
        }

        Ok(pending_dir)
    }

    async fn resolve_and_verify_checksum(
        source: &str,
        asset_file_name: &str,
        archive_path: &Path,
    ) -> Result<()> {
        let trimmed = source.trim();
        let checksum_opt = if trimmed.starts_with("sha256:") || trimmed.starts_with("sha512:") {
            Some(
                Checksum::parse_digest(trimmed)
                    .context("Invalid release asset digest from GitHub")?,
            )
        } else if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
            match Self::fetch_checksum_text(trimmed).await {
                Ok(sums_text) if !sums_text.trim().is_empty() => Some(
                    Checksum::from_sums_file(&sums_text, asset_file_name)
                        .context("Failed to parse .sha256 sums file")?,
                ),
                Ok(_) => {
                    log::warn!("Checksum asset returned an empty body; skipping verification.");
                    None
                }
                Err(e) => {
                    log::warn!("Checksum asset unavailable ({e}); skipping verification.");
                    None
                }
            }
        } else if !trimmed.is_empty() {
            Some(
                Checksum::from_sums_file(trimmed, asset_file_name)
                    .context("Failed to parse inline checksum")?,
            )
        } else {
            None
        };

        if let Some(checksum) = checksum_opt {
            let path = archive_path.to_path_buf();
            tokio::task::spawn_blocking(move || Self::verify_file_checksum(&path, &checksum))
                .await
                .context("Checksum verification task panicked")??;
            log::info!("Checksum verified OK.");
        }

        Ok(())
    }

    pub(crate) fn verify_file_checksum(path: &Path, checksum: &Checksum) -> Result<()> {
        match checksum {
            Checksum::Sha256(expected) => {
                let actual = Self::hash_file::<Sha256>(path)?;
                if !actual.eq_ignore_ascii_case(expected.trim()) {
                    return Err(self_update::Error::checksum_mismatch(
                        expected.trim().to_lowercase(),
                        actual,
                    )
                    .into());
                }
            }
            Checksum::Sha512(expected) => {
                let actual = Self::hash_file::<Sha512>(path)?;
                if !actual.eq_ignore_ascii_case(expected.trim()) {
                    return Err(self_update::Error::checksum_mismatch(
                        expected.trim().to_lowercase(),
                        actual,
                    )
                    .into());
                }
            }
            _ => anyhow::bail!("Unsupported checksum algorithm"),
        }
        Ok(())
    }

    /// Performs the transactional "Atomic Swap" via `self_update::MoveAll` and restarts the app.
    pub fn apply_update_and_restart() -> Result<()> {
        if !boxxy_sys_utils::can_self_update() {
            anyhow::bail!("Self-update is disabled in this build.");
        }

        log::info!("Applying update and restarting...");
        let app_dir = Self::get_app_dir()?;
        let bin_dir = Self::apply_staged_update(&app_dir)?;

        log::info!("Stopping old agent before restart...");
        let _ = Command::new(bin_dir.join("boxxy-agent"))
            .arg("stop")
            .output();

        // `agent_deployer.rs` automatically checks for and spawns the new agent when
        // the new `boxxy-terminal` process starts. Pass `--gapplication-replace` alongside
        // `--new-window` (paired with `wait_for_restarting_parent()` in `boxxy-app`) so the
        // new instance cleanly takes over `dev.boxxy.BoxxyTerminal` on D-Bus.
        log::info!("Restarting app...");
        Command::new(bin_dir.join("boxxy-terminal"))
            .args(["--gapplication-replace", "--new-window"])
            .spawn()
            .context("Failed to spawn updated boxxy-terminal binary")?;

        std::process::exit(0);
    }

    /// Transactionally swaps `boxxy-terminal` and `boxxy-agent` from `app_dir/updates/pending`
    /// into `app_dir/bin` using `self_update::MoveAll`, rolling back both if either move fails.
    pub(crate) fn apply_staged_update(app_dir: &Path) -> Result<PathBuf> {
        let bin_dir = app_dir.join("bin");
        let updates_dir = app_dir.join("updates");
        let pending_dir = updates_dir.join("pending");

        if !bin_dir.exists() {
            fs::create_dir_all(&bin_dir)?;
        }

        let nightly_date = fs::read_to_string(pending_dir.join(".update_date")).unwrap_or_default();
        let target_commit = fs::read_to_string(pending_dir.join(".update_commit"))
            .unwrap_or_else(|_| "nightly".to_string());

        // Locate the extracted top-level directory (e.g. `boxxy-terminal-nightly-linux-x86_64`).
        let mut inner_folder = None;
        for entry in fs::read_dir(&pending_dir)? {
            if let Ok(entry) = entry
                && entry.file_type()?.is_dir()
                && entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("boxxy-terminal")
            {
                inner_folder = Some(entry.path());
                break;
            }
        }

        let inner_folder = inner_folder.context("Could not find extracted content folder")?;
        let pending_bin = inner_folder.join("bin");

        let new_terminal = pending_bin.join("boxxy-terminal");
        let new_agent = pending_bin.join("boxxy-agent");

        for bin in [&new_terminal, &new_agent] {
            if !bin.exists() {
                anyhow::bail!(
                    "Staged binary missing from update archive: {}",
                    bin.display()
                );
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let mut perms = fs::metadata(bin)?.permissions();
                perms.set_mode(0o755);
                fs::set_permissions(bin, perms)?;
            }
        }

        log::info!(
            "Transactionally swapping binaries from {} to {}",
            pending_bin.display(),
            bin_dir.display()
        );

        // Create the stash directory inside `app_dir` so all renames remain on the same filesystem.
        let stash_dir = tempfile::TempDir::new_in(app_dir)
            .context("Failed to create transactional stash directory")?;

        MoveAll::from_temp(stash_dir.path())
            .add(&new_terminal, bin_dir.join("boxxy-terminal"))
            .add(&new_agent, bin_dir.join("boxxy-agent"))
            .commit()
            .context("Transactional binary swap failed (rolled back to previous version)")?;

        // Clean up any legacy `.old` backup binaries left behind by pre-1.3.0 installs or `install.sh`
        let _ = fs::remove_file(bin_dir.join("boxxy-terminal.old"));
        let _ = fs::remove_file(bin_dir.join("boxxy-agent.old"));

        // Best-effort sync of updated desktop entry and icon inside app_dir/share
        let pending_share = inner_folder.join("share");
        if pending_share.exists() {
            let _ = Self::sync_share_assets(&pending_share, &app_dir.join("share"));
        }

        if !nightly_date.is_empty() {
            fs::write(app_dir.join(".last_update"), nightly_date)?;
        }

        let _ =
            whats_new::write_whats_new_pending_in(app_dir, CURRENT_COMMIT, target_commit.trim());

        let _ = fs::remove_dir_all(&pending_dir);

        Ok(bin_dir)
    }

    fn sync_share_assets(src_share: &Path, dst_share: &Path) -> Result<()> {
        let rel_paths = [
            "applications/dev.boxxy.BoxxyTerminal.desktop",
            "icons/hicolor/scalable/apps/dev.boxxy.BoxxyTerminal.png",
        ];
        for rel in rel_paths {
            let src = src_share.join(rel);
            if src.exists() {
                let dst = dst_share.join(rel);
                if let Some(parent) = dst.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::copy(&src, &dst)?;
            }
        }
        Ok(())
    }

    const fn is_retryable_download_error(err: &self_update::Error) -> bool {
        !matches!(
            err,
            self_update::Error::RateLimited { .. }
                | self_update::Error::NotFound { .. }
                | self_update::Error::Unauthorized { .. }
                | self_update::Error::DownloadTooLarge { .. }
                | self_update::Error::InvalidProxy { .. }
        )
    }

    async fn download_archive_with_retry(url: &str, tmp_tarball: &Path) -> Result<()> {
        const MAX_ATTEMPTS: u32 = 3;
        let mut last_err = None;

        for attempt in 1..=MAX_ATTEMPTS {
            let tar_path = tmp_tarball.to_path_buf();
            let mut dest = tokio::task::spawn_blocking(move || fs::File::create(tar_path))
                .await
                .context("File create task panicked")??;

            let mut download = Download::from_url(url);
            download
                .request_header(USER_AGENT, USER_AGENT_VALUE)
                .request_header(ACCEPT, "application/octet-stream")
                .timeout(Duration::from_secs(120))
                .max_download_size(MAX_UPDATE_ARCHIVE_BYTES);

            if url.starts_with("https://api.github.com/")
                && let Some(token) = Self::github_token_from_env()
            {
                download.request_header(AUTHORIZATION, format!("Bearer {token}"));
            }

            match download.download_to_async(&mut dest).await {
                Ok(()) => return Ok(()),
                Err(err) => {
                    let retryable = Self::is_retryable_download_error(&err);
                    if attempt < MAX_ATTEMPTS && retryable {
                        let delay = Duration::from_secs(u64::from(attempt));
                        log::warn!(
                            "Update download attempt {attempt}/{MAX_ATTEMPTS} failed ({err}); retrying in {}s...",
                            delay.as_secs()
                        );
                        tokio::time::sleep(delay).await;
                    }
                    last_err = Some(err);
                    if !retryable {
                        break;
                    }
                }
            }
        }

        Err(last_err.expect("at least one attempt")).context("Failed to download update archive")
    }

    async fn fetch_checksum_text(url: &str) -> Result<String> {
        const MAX_ATTEMPTS: u32 = 2;
        let mut last_err = None;

        for attempt in 1..=MAX_ATTEMPTS {
            let mut buf = Vec::new();
            let mut download = Download::from_url(url);
            download
                .request_header(USER_AGENT, USER_AGENT_VALUE)
                .request_header(ACCEPT, "application/octet-stream")
                .timeout(Duration::from_secs(30))
                .max_download_size(64 * 1024);

            if url.starts_with("https://api.github.com/")
                && let Some(token) = Self::github_token_from_env()
            {
                download.request_header(AUTHORIZATION, format!("Bearer {token}"));
            }

            match download.download_to_async(&mut buf).await {
                Ok(()) => return Ok(String::from_utf8(buf)?),
                Err(err) => {
                    let retryable = Self::is_retryable_download_error(&err);
                    if attempt < MAX_ATTEMPTS && retryable {
                        tokio::time::sleep(Duration::from_secs(1)).await;
                    }
                    last_err = Some(err);
                    if !retryable {
                        break;
                    }
                }
            }
        }

        Err(last_err.expect("at least one attempt").into())
    }

    fn hash_file<D: Digest>(path: &Path) -> Result<String> {
        let mut file = fs::File::open(path)?;
        let mut hasher = D::new();
        let mut buf = [0u8; 65536];
        loop {
            let n = file.read(&mut buf)?;
            if n == 0 {
                break;
            }
            hasher.update(&buf[..n]);
        }
        let hash = hasher.finalize();
        let mut hex_str = String::with_capacity(hash.len() * 2);
        for b in hash {
            use std::fmt::Write;
            let _ = write!(&mut hex_str, "{b:02x}");
        }
        Ok(hex_str)
    }

    pub(crate) fn get_app_dir() -> Result<PathBuf> {
        home::home_dir()
            .context("Could not resolve user home directory")
            .map(|h| h.join(".local").join("boxxy-terminal"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksum_verification_accepts_sums_file_and_release_digest() {
        let tmp = tempfile::tempdir().unwrap();
        let archive_path = tmp
            .path()
            .join("boxxy-terminal-nightly-linux-x86_64.tar.gz");
        fs::write(&archive_path, b"synthetic-archive-payload").unwrap();

        let expected_sha256 = Updater::hash_file::<Sha256>(&archive_path).unwrap();

        // 1. Verify via coreutils `.sha256` sums format (`<hex>  <filename>`)
        let sums_content =
            format!("{expected_sha256}  boxxy-terminal-nightly-linux-x86_64.tar.gz\n");
        let parsed_from_sums =
            Checksum::from_sums_file(&sums_content, "boxxy-terminal-nightly-linux-x86_64.tar.gz")
                .unwrap();
        Updater::verify_file_checksum(&archive_path, &parsed_from_sums).unwrap();

        // 2. Verify via GitHub's `sha256:<hex>` per-asset digest format
        let parsed_from_digest =
            Checksum::parse_digest(&format!("sha256:{expected_sha256}")).unwrap();
        Updater::verify_file_checksum(&archive_path, &parsed_from_digest).unwrap();

        // 3. Reject mismatched digest with Error::ChecksumMismatch
        let wrong = Checksum::parse_digest(&format!("sha256:{}", "00".repeat(32))).unwrap();
        let err = Updater::verify_file_checksum(&archive_path, &wrong).unwrap_err();
        let su_err = err
            .downcast_ref::<self_update::Error>()
            .expect("self_update::Error");
        assert!(matches!(
            su_err,
            self_update::Error::ChecksumMismatch { .. }
        ));
    }

    #[test]
    fn extract_and_apply_staged_update_swaps_both_binaries_transactionally() {
        let tmp = tempfile::tempdir().unwrap();
        let app_dir = tmp.path();
        let bin_dir = app_dir.join("bin");
        let pending_dir = app_dir.join("updates").join("pending");
        fs::create_dir_all(&bin_dir).unwrap();
        fs::create_dir_all(&pending_dir).unwrap();

        // Seed existing "old" binaries and legacy `.old` backups
        fs::write(bin_dir.join("boxxy-terminal"), b"old-terminal-bin").unwrap();
        fs::write(bin_dir.join("boxxy-agent"), b"old-agent-bin").unwrap();
        fs::write(bin_dir.join("boxxy-terminal.old"), b"legacy-backup").unwrap();
        fs::write(bin_dir.join("boxxy-agent.old"), b"legacy-backup").unwrap();

        // Build a synthetic `.tar.gz` archive in tempdir to exercise archive extraction.
        let tarball_path = pending_dir.join("update.tar.gz");
        {
            let tar_gz = fs::File::create(&tarball_path).unwrap();
            let enc = flate2::write::GzEncoder::new(tar_gz, flate2::Compression::default());
            let mut tar_builder = tar::Builder::new(enc);

            let prefix = "boxxy-terminal-nightly-linux-x86_64/bin";
            for (name, content) in [
                ("boxxy-terminal", b"new-terminal-bin".as_slice()),
                ("boxxy-agent", b"new-agent-bin".as_slice()),
            ] {
                let mut header = tar::Header::new_gnu();
                header.set_size(content.len() as u64);
                header.set_mode(0o755);
                header.set_cksum();
                tar_builder
                    .append_data(&mut header, format!("{prefix}/{name}"), content)
                    .unwrap();
            }
            tar_builder.into_inner().unwrap().finish().unwrap();
        }

        Extract::from_source(&tarball_path)
            .archive(ArchiveKind::Tar(Some(Compression::Gz)))
            .extract_into(&pending_dir)
            .unwrap();
        fs::remove_file(&tarball_path).unwrap();
        fs::write(pending_dir.join(".update_date"), "2026-10-15T00:00:00Z").unwrap();
        fs::write(pending_dir.join(".update_commit"), "deadbee123456").unwrap();

        Updater::apply_staged_update(app_dir).unwrap();

        assert_eq!(
            fs::read(bin_dir.join("boxxy-terminal")).unwrap(),
            b"new-terminal-bin"
        );
        assert_eq!(
            fs::read(bin_dir.join("boxxy-agent")).unwrap(),
            b"new-agent-bin"
        );
        assert_eq!(
            fs::read_to_string(app_dir.join(".last_update")).unwrap(),
            "2026-10-15T00:00:00Z"
        );
        assert!(!pending_dir.exists(), "pending dir should be cleaned up");
        assert!(
            !bin_dir.join("boxxy-terminal.old").exists(),
            "legacy .old backup should be cleaned up"
        );
        assert!(
            !bin_dir.join("boxxy-agent.old").exists(),
            "legacy .old backup should be cleaned up"
        );

        if CURRENT_COMMIT != "unknown" && !CURRENT_COMMIT.is_empty() {
            let pending = whats_new::take_whats_new_pending_in(app_dir, "deadbee").unwrap();
            assert_eq!(pending.to_commit, "deadbee");
        }
    }

    #[test]
    fn is_release_already_installed_migrates_legacy_created_at_stamp() {
        let tmp = tempfile::tempdir().unwrap();
        let last_update_path = tmp.path().join(".last_update");
        let release = GithubRelease {
            tag_name: "nightly".to_string(),
            target_commitish: None,
            created_at: "2026-10-16T15:27:41Z".to_string(),
            published_at: Some("2026-10-16T15:39:20Z".to_string()),
            assets: vec![],
        };

        // Pre-1.3.0 installs stored `created_at` in `.last_update`
        fs::write(&last_update_path, "2026-10-16T15:27:41Z\n").unwrap();
        assert!(Updater::is_release_already_installed(
            &last_update_path,
            &release
        ));
        assert_eq!(
            fs::read_to_string(&last_update_path).unwrap(),
            "2026-10-16T15:39:20Z"
        );

        // Older release date should return false
        fs::write(&last_update_path, "2026-10-14T00:00:00Z\n").unwrap();
        assert!(!Updater::is_release_already_installed(
            &last_update_path,
            &release
        ));
    }

    #[test]
    fn select_nightly_asset_falls_back_to_github_asset_digest() {
        let release = GithubRelease {
            tag_name: "nightly".to_string(),
            target_commitish: Some("e4f5a6b7c8d9".to_string()),
            created_at: "2026-10-15T01:00:00Z".to_string(),
            published_at: Some("2026-10-15T02:00:00Z".to_string()),
            assets: vec![GithubAsset {
                name: "boxxy-terminal-nightly-linux-x86_64.tar.gz".to_string(),
                url: "https://api.github.com/repos/boxxy-dev/boxxy/releases/assets/1".to_string(),
                browser_download_url: Some(
                    "https://example.com/boxxy-terminal-nightly-linux-x86_64.tar.gz".to_string(),
                ),
                digest: Some(
                    "sha256:2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824"
                        .to_string(),
                ),
            }],
        };

        let info = Updater::select_nightly_asset(&release, "x86_64", "a1b2c3d", "e4f5a6b").unwrap();
        assert_eq!(info.version, "nightly");
        assert_eq!(info.current_commit, "a1b2c3d");
        assert_eq!(info.new_commit, "e4f5a6b");
        assert_eq!(info.date, "2026-10-15T02:00:00Z");
        assert_eq!(
            info.download_url,
            "https://example.com/boxxy-terminal-nightly-linux-x86_64.tar.gz"
        );
        assert_eq!(
            info.checksum_source.as_deref(),
            Some("sha256:2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824")
        );
    }

    #[tokio::test]
    async fn download_archive_with_retry_recovers_from_transient_502() {
        use std::io::{Read as _, Write as _};
        use std::net::TcpListener;

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/update.tar.gz", listener.local_addr().unwrap());

        let server = std::thread::spawn(move || {
            // Attempt 1: simulate a transient 502 from upstream redirect tier
            if let Ok((mut stream, _)) = listener.accept() {
                let mut req_buf = [0u8; 1024];
                let _ = stream.read(&mut req_buf);
                let resp =
                    b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 3\r\nConnection: close\r\n\r\nerr";
                let _ = stream.write_all(resp);
                let _ = stream.flush();
            }
            // Attempt 2: return 200 OK with archive payload
            if let Ok((mut stream, _)) = listener.accept() {
                let mut req_buf = [0u8; 1024];
                let _ = stream.read(&mut req_buf);
                let body = b"synthetic-tarball-bytes";
                let header = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    body.len()
                );
                let _ = stream.write_all(header.as_bytes());
                let _ = stream.write_all(body);
                let _ = stream.flush();
            }
        });

        let tmp = tempfile::tempdir().unwrap();
        let dest_path = tmp.path().join("update.tar.gz");
        // Pre-seed stale bytes to ensure retry truncates cleanly
        fs::write(&dest_path, b"stale-partial-bytes").unwrap();

        Updater::download_archive_with_retry(&url, &dest_path)
            .await
            .unwrap();
        server.join().unwrap();

        assert_eq!(fs::read(&dest_path).unwrap(), b"synthetic-tarball-bytes");
    }

    #[tokio::test]
    async fn oversized_checksum_download_aborts_without_retrying() {
        use std::io::{Read as _, Write as _};
        use std::net::TcpListener;
        use std::sync::Arc;
        use std::sync::atomic::{AtomicUsize, Ordering};

        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/update.tar.gz.sha256", listener.local_addr().unwrap());
        let requests = Arc::new(AtomicUsize::new(0));
        let requests_srv = requests.clone();

        let server = std::thread::spawn(move || {
            if let Ok((mut stream, _)) = listener.accept() {
                requests_srv.fetch_add(1, Ordering::Relaxed);
                let mut req_buf = [0u8; 1024];
                let _ = stream.read(&mut req_buf);
                let resp = b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 131072\r\nConnection: close\r\n\r\n";
                let _ = stream.write_all(resp);
                let _ = stream.flush();
            }
        });

        let err = Updater::fetch_checksum_text(&url)
            .await
            .expect_err("oversized sums asset must fail");
        server.join().unwrap();

        assert_eq!(
            requests.load(Ordering::Relaxed),
            1,
            "Error::DownloadTooLarge must not trigger redundant retry attempts"
        );
        let su_err = err
            .downcast_ref::<self_update::Error>()
            .expect("self_update::Error");
        assert!(matches!(
            su_err,
            self_update::Error::DownloadTooLarge {
                max_bytes: 65536,
                content_length: Some(131072),
                ..
            }
        ));
    }
}
