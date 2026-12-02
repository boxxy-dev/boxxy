use crate::config::Settings;
use crate::mcp::make_unique_mcp_name;
use boxxy_mcp::config::{BackoffConfig, McpServerConfig, McpTransport};
use boxxy_sys_utils::is_flatpak;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::fs;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::LazyLock;
use std::time::Duration;
use tokio::process::Command;

const REPO_OWNER: &str = "boxxy-dev";
const REPO_NAME: &str = "gnome-mcp-server";
const GITHUB_API_BASE: &str = "https://api.github.com";
const BINARY_NAME: &str = "gnome-mcp-server";
const DEFAULT_MCP_NAME: &str = "GNOME MCP Server";
const USER_AGENT_VALUE: &str = concat!("boxxy-terminal/", env!("CARGO_PKG_VERSION"));

const API_TIMEOUT: Duration = Duration::from_secs(15);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);
const CLI_PROBE_TIMEOUT: Duration = Duration::from_secs(4);
const CLI_EXT_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_ARCHIVE_BYTES: u64 = 100 * 1024 * 1024;
const MAX_BINARY_BYTES: u64 = 120 * 1024 * 1024;
const MAX_SUMS_BYTES: usize = 64 * 1024;

fn http_client() -> &'static reqwest::Client {
    static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
        reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    });
    &CLIENT
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum McpRegistrationState {
    NotConfigured,
    Disabled,
    Enabled,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LocalGnomeMcpStatus {
    pub binary_path: Option<PathBuf>,
    pub version_label: Option<String>,
    pub commit: Option<String>,
    pub published_at: Option<String>,
    pub mcp_state: McpRegistrationState,
}

impl LocalGnomeMcpStatus {
    pub(super) const fn is_installed(&self) -> bool {
        self.binary_path.is_some()
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct NightlyReleaseAsset {
    pub commit: String,
    pub published_at: String,
    pub asset_name: String,
    pub download_url: String,
    pub checksum_source: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum UpdateCheckOutcome {
    NotInstalled,
    UpToDate(LocalGnomeMcpStatus),
    UpdateAvailable {
        local: LocalGnomeMcpStatus,
        remote: NightlyReleaseAsset,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct InstallOutcome {
    pub status: LocalGnomeMcpStatus,
    pub bridge_active: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
struct InstalledStamp {
    binary_path: String,
    #[serde(default)]
    commit: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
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
    name: Option<String>,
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

pub(super) enum ProgressStep {
    FetchingRelease,
    DownloadingArchive,
    ConfiguringExtensionAndMcp,
}

impl ProgressStep {
    pub(super) const fn subtitle(&self) -> &'static str {
        match self {
            Self::FetchingRelease => "Fetching latest nightly release metadata…",
            Self::DownloadingArchive => "Downloading and verifying gnome-mcp-server…",
            Self::ConfiguringExtensionAndMcp => {
                "Installing GNOME Shell extension and enabling MCP server…"
            }
        }
    }
}

fn is_hex_sha(raw: &str) -> bool {
    let trimmed = raw.trim();
    (7..=40).contains(&trimmed.len()) && trimmed.chars().all(|c| c.is_ascii_hexdigit())
}

fn shorten_sha(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() > 7 && is_hex_sha(trimmed) {
        trimmed[..7].to_ascii_lowercase()
    } else {
        trimmed.to_ascii_lowercase()
    }
}

fn commits_match(a: &str, b: &str) -> bool {
    let a = a.trim();
    let b = b.trim();
    if !is_hex_sha(a) || !is_hex_sha(b) {
        return false;
    }
    let al = a.to_ascii_lowercase();
    let bl = b.to_ascii_lowercase();
    al.starts_with(&bl) || bl.starts_with(&al)
}

fn stamp_file_path() -> PathBuf {
    boxxy_sys_utils::get_config_dir()
        .join("integrations")
        .join("gnome_mcp_server.json")
}

fn load_installed_stamp() -> Option<InstalledStamp> {
    let raw = fs::read_to_string(stamp_file_path()).ok()?;
    serde_json::from_str(&raw).ok()
}

fn save_installed_stamp(stamp: &InstalledStamp) {
    let path = stamp_file_path();
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let tmp = path.with_extension("json.tmp");
    if let Ok(payload) = serde_json::to_vec_pretty(stamp)
        && fs::write(&tmp, payload).is_ok()
    {
        let _ = fs::rename(&tmp, &path);
    }
}

/// Canonical managed destination for one-click installs (`~/.local/bin/gnome-mcp-server`,
/// or `<config_dir>/bin/gnome-mcp-server` inside `--ephemeral` sessions).
pub(super) fn managed_binary_path() -> Result<PathBuf, String> {
    if boxxy_sys_utils::is_ephemeral_mode() {
        return Ok(boxxy_sys_utils::get_config_dir()
            .join("bin")
            .join(BINARY_NAME));
    }
    let home =
        home::home_dir().ok_or_else(|| String::from("Could not resolve user home directory"))?;
    Ok(home.join(".local").join("bin").join(BINARY_NAME))
}

/// Returns `true` when `srv` represents a `gnome-mcp-server` MCP configuration entry.
pub(super) fn is_gnome_mcp_entry(srv: &McpServerConfig) -> bool {
    let name_trimmed = srv.name.trim();
    if name_trimmed.eq_ignore_ascii_case(DEFAULT_MCP_NAME)
        || name_trimmed.eq_ignore_ascii_case(BINARY_NAME)
    {
        return true;
    }
    match &srv.transport {
        McpTransport::Stdio { command, .. } => Path::new(command.trim())
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n == BINARY_NAME),
        McpTransport::Http { .. } => false,
    }
}

pub(super) fn classify_mcp_registration(servers: &[McpServerConfig]) -> McpRegistrationState {
    let mut found_disabled = false;
    for srv in servers {
        if is_gnome_mcp_entry(srv) {
            if srv.enabled {
                return McpRegistrationState::Enabled;
            }
            found_disabled = true;
        }
    }
    if found_disabled {
        McpRegistrationState::Disabled
    } else {
        McpRegistrationState::NotConfigured
    }
}

/// Inserts or updates the `gnome-mcp-server` entry in `servers` and sets `enabled = true`.
pub(super) fn upsert_gnome_mcp_server(servers: &mut Vec<McpServerConfig>, binary_path: &Path) {
    let cmd_str = binary_path.to_string_lossy().into_owned();
    if let Some(existing) = servers.iter_mut().find(|srv| is_gnome_mcp_entry(srv)) {
        existing.enabled = true;
        match &mut existing.transport {
            McpTransport::Stdio { command, .. } => {
                *command = cmd_str;
            }
            McpTransport::Http { .. } => {
                existing.transport = McpTransport::Stdio {
                    command: cmd_str,
                    args: Vec::new(),
                    env: HashMap::new(),
                };
            }
        }
        return;
    }

    let name = make_unique_mcp_name(servers, DEFAULT_MCP_NAME, None);
    servers.push(McpServerConfig {
        name,
        transport: McpTransport::Stdio {
            command: cmd_str,
            args: Vec::new(),
            env: HashMap::new(),
        },
        enabled: true,
        timeout_ms: 60_000,
        max_retries: 3,
        backoff: BackoffConfig::default(),
    });
}

fn build_host_command(bin: &Path, args: &[&str]) -> Command {
    if is_flatpak() {
        let mut cmd = Command::new("flatpak-spawn");
        cmd.arg("--host").arg(bin);
        cmd.args(args);
        cmd
    } else {
        let mut cmd = Command::new(bin);
        cmd.args(args);
        cmd
    }
}

async fn host_file_is_executable(path: &Path) -> bool {
    if !path.is_absolute() {
        return false;
    }
    if let Ok(meta) = tokio::fs::metadata(path).await
        && meta.is_file()
    {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            return meta.permissions().mode() & 0o111 != 0;
        }
        #[cfg(not(unix))]
        {
            return true;
        }
    }
    if is_flatpak() {
        let status = Command::new("flatpak-spawn")
            .args(["--host", "test", "-x"])
            .arg(path)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await;
        return status.is_ok_and(|s| s.success());
    }
    false
}

async fn resolve_in_host_path(cmd_name: &str) -> Option<PathBuf> {
    let trimmed = cmd_name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let candidate = Path::new(trimmed);
    if candidate.is_absolute() {
        return host_file_is_executable(candidate)
            .await
            .then(|| candidate.to_path_buf());
    }

    if is_flatpak() {
        let out = tokio::time::timeout(
            CLI_PROBE_TIMEOUT,
            Command::new("flatpak-spawn")
                .args(["--host", "sh", "-c", "command -v \"$1\"", "sh", trimmed])
                .stdin(Stdio::null())
                .output(),
        )
        .await
        .ok()?
        .ok()?;
        if !out.status.success() {
            return None;
        }
        let resolved = String::from_utf8_lossy(&out.stdout).trim().to_string();
        let path = PathBuf::from(resolved);
        return path.is_absolute().then_some(path);
    }

    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let full = dir.join(trimmed);
        if host_file_is_executable(&full).await {
            return Some(full);
        }
    }
    None
}

async fn detect_installed_binary_path(settings: &Settings) -> Option<PathBuf> {
    for srv in &settings.mcp_servers {
        if is_gnome_mcp_entry(srv)
            && let McpTransport::Stdio { command, .. } = &srv.transport
            && let Some(found) = resolve_in_host_path(command).await
        {
            return Some(found);
        }
    }

    if let Ok(managed) = managed_binary_path()
        && host_file_is_executable(&managed).await
    {
        return Some(managed);
    }

    if !boxxy_sys_utils::is_ephemeral_mode() {
        return resolve_in_host_path(BINARY_NAME).await;
    }
    None
}

fn parse_version_output(stdout: &str) -> (Option<String>, Option<String>) {
    let mut version_label = None;
    let mut commit = None;

    for line in stdout.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("gnome-mcp-server ") {
            let ver = rest.trim();
            if !ver.is_empty() {
                if let Some((_, plus_sha)) = ver.split_once('+')
                    && is_hex_sha(plus_sha)
                {
                    commit = Some(shorten_sha(plus_sha));
                }
                version_label = Some(ver.to_string());
            }
        } else if let Some(sha_raw) = trimmed.strip_prefix("git-commit:") {
            let sha = sha_raw.trim();
            if is_hex_sha(sha) {
                commit = Some(shorten_sha(sha));
            }
        }
    }

    (version_label, commit)
}

async fn probe_binary_version(bin: &Path) -> (Option<String>, Option<String>) {
    let mut cmd = build_host_command(bin, &["+version"]);
    cmd.stdin(Stdio::null());
    let Ok(Ok(out)) = tokio::time::timeout(CLI_PROBE_TIMEOUT, cmd.output()).await else {
        return (None, None);
    };
    if !out.status.success() {
        return (None, None);
    }
    parse_version_output(&String::from_utf8_lossy(&out.stdout))
}

/// Inspects local disk and `Settings` with zero network requests.
pub(super) async fn probe_local_status(settings: &Settings) -> LocalGnomeMcpStatus {
    let mcp_state = classify_mcp_registration(&settings.mcp_servers);
    let Some(binary_path) = detect_installed_binary_path(settings).await else {
        return LocalGnomeMcpStatus {
            binary_path: None,
            version_label: None,
            commit: None,
            published_at: None,
            mcp_state,
        };
    };

    let (mut version_label, mut commit) = probe_binary_version(&binary_path).await;
    let stamp = tokio::task::spawn_blocking(load_installed_stamp)
        .await
        .ok()
        .flatten();

    let mut published_at = None;
    if let Some(stamp) = stamp
        && Path::new(&stamp.binary_path) == binary_path
    {
        published_at = stamp.published_at;
        if commit.is_none() {
            commit = stamp
                .commit
                .filter(|s| is_hex_sha(s))
                .map(|s| shorten_sha(&s));
        }
        if let (Some(ver), Some(sha)) = (&mut version_label, &commit)
            && !ver.contains('+')
        {
            *ver = format!("{ver}+{sha}");
        }
    }

    LocalGnomeMcpStatus {
        binary_path: Some(binary_path),
        version_label,
        commit,
        published_at,
        mcp_state,
    }
}

fn github_token_from_env() -> Option<String> {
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

async fn github_api_get(
    url: &str,
    accept: &str,
    timeout: Duration,
) -> Result<reqwest::Response, String> {
    let client = http_client();
    let token = github_token_from_env();

    let mut req = client
        .get(url)
        .timeout(timeout)
        .header(reqwest::header::USER_AGENT, USER_AGENT_VALUE)
        .header(reqwest::header::ACCEPT, accept);

    if let Some(ref token) = token {
        req = req.header(reqwest::header::AUTHORIZATION, format!("Bearer {token}"));
    }

    let mut resp = req.send().await.map_err(|e| e.to_string())?;
    if (resp.status() == reqwest::StatusCode::UNAUTHORIZED
        || resp.status() == reqwest::StatusCode::FORBIDDEN)
        && token.is_some()
    {
        resp = client
            .get(url)
            .timeout(timeout)
            .header(reqwest::header::USER_AGENT, USER_AGENT_VALUE)
            .header(reqwest::header::ACCEPT, accept)
            .send()
            .await
            .map_err(|e| e.to_string())?;
    }

    Ok(resp)
}

fn extract_commit_from_release_title(title: &str) -> Option<String> {
    // Matches `Nightly (2026-12-02 - abc1234)` produced by `.github/workflows/nightly.yml`.
    let inside = title.rsplit_once('-')?.1.trim_end_matches(')').trim();
    is_hex_sha(inside).then(|| shorten_sha(inside))
}

async fn resolve_release_commit(api_base: &str, release: &GithubRelease) -> String {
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

    let url = format!(
        "{}/repos/{REPO_OWNER}/{REPO_NAME}/commits/{}",
        api_base.trim_end_matches('/'),
        release.tag_name
    );
    if let Ok(resp) =
        github_api_get(&url, "application/vnd.github+json", Duration::from_secs(10)).await
        && resp.status().is_success()
        && let Ok(commit_ref) = resp.json::<GithubCommitRef>().await
        && is_hex_sha(&commit_ref.sha)
    {
        return shorten_sha(&commit_ref.sha);
    }

    release.tag_name.clone()
}

fn select_release_asset_for_arch(
    release: &GithubRelease,
    arch: &str,
    commit: String,
) -> Result<NightlyReleaseAsset, String> {
    let asset = release
        .assets
        .iter()
        .find(|a| {
            a.name.starts_with(BINARY_NAME) && a.name.contains(arch) && a.name.ends_with(".tar.gz")
        })
        .ok_or_else(|| {
            format!("No prebuilt gnome-mcp-server nightly archive is published for Linux '{arch}'")
        })?;

    let sums_asset = release
        .assets
        .iter()
        .find(|a| a.name.eq_ignore_ascii_case("SHA256SUMS.txt"))
        .or_else(|| {
            let per_file = format!("{}.sha256", asset.name);
            release.assets.iter().find(|a| a.name == per_file)
        });

    let checksum_source = asset.digest.clone().or_else(|| {
        sums_asset.map(|a| {
            a.browser_download_url
                .as_deref()
                .unwrap_or(&a.url)
                .to_string()
        })
    });

    let download_url = asset
        .browser_download_url
        .as_deref()
        .unwrap_or(&asset.url)
        .to_string();

    let published_at = release
        .published_at
        .as_deref()
        .unwrap_or(&release.created_at)
        .trim()
        .to_string();

    Ok(NightlyReleaseAsset {
        commit,
        published_at,
        asset_name: asset.name.clone(),
        download_url,
        checksum_source,
    })
}

pub(super) async fn fetch_nightly_asset() -> Result<NightlyReleaseAsset, String> {
    fetch_nightly_asset_from(GITHUB_API_BASE, std::env::consts::ARCH).await
}

async fn fetch_nightly_asset_from(
    api_base: &str,
    arch: &str,
) -> Result<NightlyReleaseAsset, String> {
    let url = format!(
        "{}/repos/{REPO_OWNER}/{REPO_NAME}/releases/tags/nightly",
        api_base.trim_end_matches('/')
    );
    let resp = github_api_get(&url, "application/vnd.github+json", API_TIMEOUT).await?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(String::from(
            "No nightly release found on GitHub for boxxy-dev/gnome-mcp-server",
        ));
    }
    if resp.status() == reqwest::StatusCode::FORBIDDEN
        || resp.status() == reqwest::StatusCode::TOO_MANY_REQUESTS
    {
        return Err(String::from(
            "GitHub API rate limit reached — please wait a minute and try again",
        ));
    }
    if !resp.status().is_success() {
        return Err(format!("GitHub API returned HTTP {}", resp.status()));
    }

    let release: GithubRelease = resp
        .json()
        .await
        .map_err(|e| format!("Invalid GitHub release payload: {e}"))?;
    let commit = resolve_release_commit(api_base, &release).await;
    select_release_asset_for_arch(&release, arch, commit)
}

/// Checks GitHub manually when the user clicks `Check for Updates`.
pub(super) async fn check_for_updates(settings: &Settings) -> Result<UpdateCheckOutcome, String> {
    let local = probe_local_status(settings).await;
    if !local.is_installed() {
        return Ok(UpdateCheckOutcome::NotInstalled);
    }

    let remote = fetch_nightly_asset().await?;

    let commit_matches = local
        .commit
        .as_deref()
        .is_some_and(|local_sha| commits_match(local_sha, &remote.commit));
    let date_matches = local.commit.is_none()
        && local
            .published_at
            .as_deref()
            .is_some_and(|d| !d.is_empty() && d == remote.published_at);

    if commit_matches || date_matches {
        if let Some(ref bin_path) = local.binary_path {
            let stamp = InstalledStamp {
                binary_path: bin_path.to_string_lossy().into_owned(),
                commit: is_hex_sha(&remote.commit).then(|| remote.commit.clone()),
                published_at: Some(remote.published_at.clone()),
            };
            let _ = tokio::task::spawn_blocking(move || save_installed_stamp(&stamp)).await;
        }
        return Ok(UpdateCheckOutcome::UpToDate(local));
    }

    Ok(UpdateCheckOutcome::UpdateAvailable { local, remote })
}

fn parse_expected_sha256(raw_source: &str, asset_name: &str) -> Result<String, String> {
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
    let mut buf = [0_u8; 8192];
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
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok(hex)
}

async fn download_to_path_bounded(url: &str, dest: &Path, max_bytes: u64) -> Result<(), String> {
    let client = http_client();
    let mut req = client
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
        .map_err(|e| format!("Download failed: {e}"))?;
    if !resp.status().is_success() {
        return Err(format!("Download failed with HTTP {}", resp.status()));
    }
    if let Some(len) = resp.content_length()
        && len > max_bytes
    {
        return Err(format!(
            "Archive size ({len} bytes) exceeds safety limit ({max_bytes} bytes)"
        ));
    }

    let mut file = tokio::fs::File::create(dest)
        .await
        .map_err(|e| format!("Failed to create temporary archive: {e}"))?;
    let mut total: u64 = 0;
    let mut stream = resp.bytes_stream();
    while let Some(chunk_res) = stream.next().await {
        let chunk = chunk_res.map_err(|e| format!("Stream interrupted during download: {e}"))?;
        total = total.saturating_add(chunk.len() as u64);
        if total > max_bytes {
            return Err(format!(
                "Archive exceeded maximum allowed size ({max_bytes} bytes)"
            ));
        }
        tokio::io::AsyncWriteExt::write_all(&mut file, &chunk)
            .await
            .map_err(|e| format!("Failed writing archive chunk: {e}"))?;
    }
    tokio::io::AsyncWriteExt::flush(&mut file)
        .await
        .map_err(|e| format!("Failed flushing archive: {e}"))?;
    Ok(())
}

async fn verify_archive_checksum(
    checksum_source: &str,
    asset_name: &str,
    archive_path: &Path,
) -> Result<(), String> {
    let raw_checksum = if checksum_source.starts_with("http://")
        || checksum_source.starts_with("https://")
    {
        let resp = github_api_get(checksum_source, "application/octet-stream", API_TIMEOUT).await?;
        if !resp.status().is_success() {
            return Err(format!(
                "Failed to download SHA256SUMS (HTTP {})",
                resp.status()
            ));
        }
        let bytes = resp
            .bytes()
            .await
            .map_err(|e| format!("Failed reading SHA256SUMS: {e}"))?;
        if bytes.len() > MAX_SUMS_BYTES {
            return Err(String::from("Checksum file exceeded 64 KiB limit"));
        }
        String::from_utf8(bytes.to_vec())
            .map_err(|_| String::from("Checksum file contained invalid UTF-8"))?
    } else {
        checksum_source.to_string()
    };

    let expected = parse_expected_sha256(&raw_checksum, asset_name)?;
    let path_owned = archive_path.to_path_buf();
    let actual = tokio::task::spawn_blocking(move || hash_file_sha256(&path_owned))
        .await
        .map_err(|e| format!("Hash task panicked: {e}"))??;

    if actual != expected {
        return Err(format!(
            "SHA-256 checksum mismatch (expected {expected}, got {actual})"
        ));
    }
    Ok(())
}

fn extract_binary_from_tar_gz(archive_path: &Path, extracted_out: &Path) -> Result<(), String> {
    let tar_gz =
        fs::File::open(archive_path).map_err(|e| format!("Failed to open archive: {e}"))?;
    let decoder = flate2::read::GzDecoder::new(tar_gz);
    let mut archive = tar::Archive::new(decoder);

    let entries = archive
        .entries()
        .map_err(|e| format!("Invalid tar archive: {e}"))?;

    for entry_res in entries {
        let entry = entry_res.map_err(|e| format!("Corrupt tar entry: {e}"))?;
        if entry.header().entry_type() != tar::EntryType::Regular {
            continue;
        }
        let path = entry
            .path()
            .map_err(|e| format!("Invalid path in tar entry: {e}"))?;
        let is_target = path
            .file_name()
            .and_then(|n| n.to_str())
            .is_some_and(|n| n == BINARY_NAME);
        if !is_target {
            continue;
        }
        if entry.size() > MAX_BINARY_BYTES {
            return Err(format!(
                "Extracted binary size ({}) exceeds safety cap",
                entry.size()
            ));
        }

        let mut out_file = fs::File::create(extracted_out)
            .map_err(|e| format!("Failed to create staging binary: {e}"))?;
        let mut bounded_reader = entry.take(MAX_BINARY_BYTES + 1);
        let copied = std::io::copy(&mut bounded_reader, &mut out_file)
            .map_err(|e| format!("Failed unpacking binary: {e}"))?;
        if copied > MAX_BINARY_BYTES {
            return Err(String::from("Extracted binary exceeded safety cap"));
        }
        out_file
            .flush()
            .map_err(|e| format!("Failed flushing unpacked binary: {e}"))?;
        let _ = out_file.sync_data();
        return Ok(());
    }

    Err(format!(
        "Archive did not contain a '{BINARY_NAME}' executable"
    ))
}

async fn install_staged_binary_atomically(staged_src: &Path, dest: &Path) -> Result<(), String> {
    let parent = dest
        .parent()
        .ok_or_else(|| format!("Invalid destination path {}", dest.display()))?;

    if is_flatpak() {
        let mkdir_st = Command::new("flatpak-spawn")
            .args(["--host", "mkdir", "-p"])
            .arg(parent)
            .stdin(Stdio::null())
            .status()
            .await
            .map_err(|e| format!("Failed spawning host mkdir: {e}"))?;
        if !mkdir_st.success() {
            return Err(format!(
                "Failed creating host directory {}",
                parent.display()
            ));
        }

        let host_tmp = parent.join(format!(".{BINARY_NAME}.{}.tmp", std::process::id()));
        let mut child = Command::new("flatpak-spawn")
            .args(["--host", "tee"])
            .arg(&host_tmp)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .map_err(|e| format!("Failed spawning host tee: {e}"))?;

        if let Some(mut stdin) = child.stdin.take() {
            let src_file = tokio::fs::File::open(staged_src)
                .await
                .map_err(|e| format!("Failed opening staged binary: {e}"))?;
            let mut reader = tokio::io::BufReader::with_capacity(64 * 1024, src_file);
            tokio::io::copy_buf(&mut reader, &mut stdin)
                .await
                .map_err(|e| format!("Failed streaming binary to host: {e}"))?;
            tokio::io::AsyncWriteExt::shutdown(&mut stdin)
                .await
                .map_err(|e| format!("Failed closing host pipe: {e}"))?;
        }

        let tee_st = child
            .wait()
            .await
            .map_err(|e| format!("Host tee failed: {e}"))?;
        if !tee_st.success() {
            return Err(String::from("Failed writing temporary binary on host"));
        }

        let chmod_st = Command::new("flatpak-spawn")
            .args(["--host", "chmod", "0755"])
            .arg(&host_tmp)
            .stdin(Stdio::null())
            .status()
            .await
            .map_err(|e| format!("Host chmod failed: {e}"))?;
        if !chmod_st.success() {
            let _ = Command::new("flatpak-spawn")
                .args(["--host", "rm", "-f"])
                .arg(&host_tmp)
                .status()
                .await;
            return Err(String::from("Failed marking binary executable on host"));
        }

        let mv_st = Command::new("flatpak-spawn")
            .args(["--host", "mv", "-f"])
            .arg(&host_tmp)
            .arg(dest)
            .stdin(Stdio::null())
            .status()
            .await
            .map_err(|e| format!("Host mv failed: {e}"))?;
        if !mv_st.success() {
            return Err(format!("Failed moving binary into {}", dest.display()));
        }
        return Ok(());
    }

    let staged_owned = staged_src.to_path_buf();
    let dest_owned = dest.to_path_buf();
    tokio::task::spawn_blocking(move || {
        install_staged_binary_native_blocking(&staged_owned, &dest_owned)
    })
    .await
    .map_err(|e| format!("Install worker panicked: {e}"))?
}

fn install_staged_binary_native_blocking(staged_src: &Path, dest: &Path) -> Result<(), String> {
    let parent = dest
        .parent()
        .ok_or_else(|| format!("Invalid destination path {}", dest.display()))?;
    fs::create_dir_all(parent).map_err(|e| format!("Failed creating {}: {e}", parent.display()))?;

    let same_fs_tmp = parent.join(format!(".{BINARY_NAME}.{}.tmp", std::process::id()));
    fs::copy(staged_src, &same_fs_tmp)
        .map_err(|e| format!("Failed staging {}: {e}", same_fs_tmp.display()))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&same_fs_tmp, fs::Permissions::from_mode(0o755))
            .map_err(|e| format!("Failed setting executable permissions: {e}"))?;
    }

    if let Ok(f) = fs::File::open(&same_fs_tmp) {
        let _ = f.sync_data();
    }

    if let Err(e) = fs::rename(&same_fs_tmp, dest) {
        let _ = fs::remove_file(&same_fs_tmp);
        return Err(format!("Failed installing {}: {e}", dest.display()));
    }
    Ok(())
}

async fn run_extension_setup_and_probe_bridge(bin: &Path) -> bool {
    for sub in ["install", "enable"] {
        let mut cmd = build_host_command(bin, &["+extension", sub]);
        cmd.stdin(Stdio::null());
        cmd.stdout(Stdio::null());
        if let Ok(Ok(out)) = tokio::time::timeout(CLI_EXT_TIMEOUT, cmd.output()).await
            && !out.status.success()
        {
            let stderr = String::from_utf8_lossy(&out.stderr);
            log::warn!(
                "`gnome-mcp-server +extension {sub}` exited with {}: {}",
                out.status,
                stderr.trim()
            );
        }
    }

    let mut status_cmd = build_host_command(bin, &["+extension", "status"]);
    status_cmd.stdin(Stdio::null());
    if let Ok(Ok(out)) = tokio::time::timeout(CLI_PROBE_TIMEOUT, status_cmd.output()).await
        && out.status.success()
    {
        let text = String::from_utf8_lossy(&out.stdout);
        return text
            .lines()
            .any(|l| l.trim_start().starts_with("Bridge D-Bus") && l.contains(": ACTIVE"));
    }
    false
}

/// Pings the running `boxxy-agent` daemon over Session D-Bus so it reloads `settings.json`
/// and restarts/re-probes `gnome-mcp-server` immediately (even when updating the binary in-place).
async fn notify_daemon_mcp_reload() {
    let fut = async {
        let conn = zbus::connection::Builder::session()
            .method_timeout(Duration::from_secs(3))
            .build()
            .await
            .ok()?;
        let proxy = zbus::Proxy::new(
            &conn,
            boxxy_sys_utils::agent_bus_name(),
            "/dev/boxxy/Agent",
            "dev.boxxy.BoxxyTerminal.Agent",
        )
        .await
        .ok()?;
        proxy
            .call_method("NotifySettingsInvalidated", &())
            .await
            .ok()
    };
    let _ = tokio::time::timeout(Duration::from_secs(3), fut).await;
}

/// Enables an already-installed `gnome-mcp-server` binary in Boxxy's MCP settings and ensures
/// its companion GNOME Shell extension is installed and enabled.
pub(super) async fn enable_existing_installation(
    bin_path: PathBuf,
) -> Result<InstallOutcome, String> {
    if !host_file_is_executable(&bin_path).await {
        return Err(format!("Executable not found at {}", bin_path.display()));
    }

    let bridge_active = run_extension_setup_and_probe_bridge(&bin_path).await;
    let updated = Settings::update(|s| {
        upsert_gnome_mcp_server(&mut s.mcp_servers, &bin_path);
    });
    notify_daemon_mcp_reload().await;

    let status = probe_local_status(&updated).await;
    Ok(InstallOutcome {
        status,
        bridge_active,
    })
}

/// Downloads, checksum-verifies, installs (or updates) `gnome-mcp-server`, installs and enables
/// the companion GNOME Shell extension, and registers + enables the MCP server in `Settings`.
pub(super) async fn install_or_update_nightly<F>(
    known_asset: Option<NightlyReleaseAsset>,
    mut on_progress: F,
) -> Result<InstallOutcome, String>
where
    F: FnMut(ProgressStep),
{
    let asset = if let Some(a) = known_asset {
        a
    } else {
        on_progress(ProgressStep::FetchingRelease);
        fetch_nightly_asset().await?
    };

    on_progress(ProgressStep::DownloadingArchive);
    let temp_dir = tokio::task::spawn_blocking(tempfile::tempdir)
        .await
        .map_err(|e| format!("Tempdir worker panicked: {e}"))?
        .map_err(|e| format!("Failed creating temporary staging directory: {e}"))?;

    let archive_path = temp_dir.path().join(&asset.asset_name);
    download_to_path_bounded(&asset.download_url, &archive_path, MAX_ARCHIVE_BYTES).await?;

    if let Some(ref checksum_src) = asset.checksum_source {
        verify_archive_checksum(checksum_src, &asset.asset_name, &archive_path).await?;
    } else {
        log::warn!("No checksum source attached to gnome-mcp-server nightly asset");
    }

    let extracted_bin = temp_dir.path().join(BINARY_NAME);
    {
        let archive_clone = archive_path.clone();
        let out_clone = extracted_bin.clone();
        tokio::task::spawn_blocking(move || extract_binary_from_tar_gz(&archive_clone, &out_clone))
            .await
            .map_err(|e| format!("Archive extraction worker panicked: {e}"))??;
    }

    let dest_bin = managed_binary_path()?;
    install_staged_binary_atomically(&extracted_bin, &dest_bin).await?;

    on_progress(ProgressStep::ConfiguringExtensionAndMcp);
    let bridge_active = run_extension_setup_and_probe_bridge(&dest_bin).await;

    let stamp = InstalledStamp {
        binary_path: dest_bin.to_string_lossy().into_owned(),
        commit: is_hex_sha(&asset.commit).then(|| shorten_sha(&asset.commit)),
        published_at: Some(asset.published_at),
    };
    let _ = tokio::task::spawn_blocking(move || save_installed_stamp(&stamp)).await;

    let updated = Settings::update(|s| {
        upsert_gnome_mcp_server(&mut s.mcp_servers, &dest_bin);
    });
    // Always notify the daemon even when `s.mcp_servers` was already pointing at `dest_bin`
    // so an in-place binary update restarts the running `gnome-mcp-server` process cleanly.
    Settings::notify_changed();
    notify_daemon_mcp_reload().await;

    let status = probe_local_status(&updated).await;
    Ok(InstallOutcome {
        status,
        bridge_active,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_sums_file_and_github_digest_and_rejects_mismatch() {
        let digest = "2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824";
        let sums = format!(
            "0000000000000000000000000000000000000000000000000000000000000000  gnome-mcp-bridge@boxxy.dev.shell-extension.zip\n\
             {digest}  gnome-mcp-server-nightly-x86_64-unknown-linux-gnu.tar.gz\n"
        );
        assert_eq!(
            parse_expected_sha256(
                &sums,
                "gnome-mcp-server-nightly-x86_64-unknown-linux-gnu.tar.gz"
            )
            .unwrap(),
            digest
        );
        assert_eq!(
            parse_expected_sha256(
                &format!("sha256:{digest}"),
                "gnome-mcp-server-nightly-x86_64-unknown-linux-gnu.tar.gz"
            )
            .unwrap(),
            digest
        );
        assert!(parse_expected_sha256(&sums, "nonexistent-archive.tar.gz").is_err());
    }

    #[test]
    fn extracts_binary_from_synthetic_tar_gz_and_installs_atomically() {
        let tmp = tempfile::tempdir().unwrap();
        let tarball_path = tmp.path().join("synthetic.tar.gz");
        {
            let tar_gz = fs::File::create(&tarball_path).unwrap();
            let enc = flate2::write::GzEncoder::new(tar_gz, flate2::Compression::default());
            let mut builder = tar::Builder::new(enc);

            for (name, payload) in [
                ("README.md", b"# Synthetic Readme\n".as_slice()),
                ("gnome-mcp-server", b"#!/bin/sh\necho ok\n".as_slice()),
            ] {
                let mut header = tar::Header::new_gnu();
                header.set_size(payload.len() as u64);
                header.set_mode(0o755);
                header.set_cksum();
                builder.append_data(&mut header, name, payload).unwrap();
            }
            builder.into_inner().unwrap().finish().unwrap();
        }

        let staged = tmp.path().join("staged-bin");
        extract_binary_from_tar_gz(&tarball_path, &staged).unwrap();
        assert_eq!(fs::read(&staged).unwrap(), b"#!/bin/sh\necho ok\n");

        let dest = tmp.path().join("bin").join("gnome-mcp-server");
        install_staged_binary_native_blocking(&staged, &dest).unwrap();
        assert_eq!(fs::read(&dest).unwrap(), b"#!/bin/sh\necho ok\n");
    }

    #[test]
    fn upsert_gnome_mcp_server_is_idempotent_and_preserves_custom_args() {
        let tmp = tempfile::tempdir().unwrap();
        let bin_a = tmp.path().join("bin-a").join("gnome-mcp-server");
        let bin_b = tmp.path().join("bin-b").join("gnome-mcp-server");

        let mut servers = Vec::new();
        assert_eq!(
            classify_mcp_registration(&servers),
            McpRegistrationState::NotConfigured
        );

        upsert_gnome_mcp_server(&mut servers, &bin_a);
        assert_eq!(servers.len(), 1);
        assert_eq!(servers[0].name, "GNOME MCP Server");
        assert!(servers[0].enabled);
        assert_eq!(
            classify_mcp_registration(&servers),
            McpRegistrationState::Enabled
        );

        // Simulate user disabling and adding `--read-only`, then re-enabling via integration UI.
        servers[0].enabled = false;
        if let McpTransport::Stdio { args, .. } = &mut servers[0].transport {
            args.push("--read-only".to_string());
        }
        assert_eq!(
            classify_mcp_registration(&servers),
            McpRegistrationState::Disabled
        );

        upsert_gnome_mcp_server(&mut servers, &bin_b);
        assert_eq!(
            servers.len(),
            1,
            "must update existing entry instead of duplicating"
        );
        assert_eq!(servers[0].name, "GNOME MCP Server");
        assert!(servers[0].enabled);
        match &servers[0].transport {
            McpTransport::Stdio { command, args, .. } => {
                assert_eq!(command, &bin_b.to_string_lossy());
                assert_eq!(args, &vec!["--read-only".to_string()]);
            }
            McpTransport::Http { .. } => panic!("expected Stdio transport"),
        }
    }

    #[test]
    fn parses_version_output_and_release_title_commit() {
        let out =
            "gnome-mcp-server 0.1.0+a1b2c3d\ngit-commit: a1b2c3d\nmcp-protocols: 2026-07-28\n";
        let (ver, sha) = parse_version_output(out);
        assert_eq!(ver.as_deref(), Some("0.1.0+a1b2c3d"));
        assert_eq!(sha.as_deref(), Some("a1b2c3d"));

        let legacy = "gnome-mcp-server 0.1.0\nmcp-protocols: 2026-07-28\n";
        let (ver_leg, sha_leg) = parse_version_output(legacy);
        assert_eq!(ver_leg.as_deref(), Some("0.1.0"));
        assert!(sha_leg.is_none());

        assert_eq!(
            extract_commit_from_release_title("Nightly (2026-12-02 - e4f5a6b)").as_deref(),
            Some("e4f5a6b")
        );
    }
}
