use super::github::{
    GitHubReleaseClient, GithubRelease, ReleaseManifest, build_github_details_url,
    build_host_command, commits_match, is_hex_sha, is_wayland_session, load_json_stamp,
    resolve_checksum_source, save_json_stamp, shared_github_client, shorten_sha,
};
use async_trait::async_trait;
use boxxy_asset_updater::{
    ApplyOutcome, AssetCategory, AssetIcon, AssetKey, AssetUpdateProvider, AvailableAssetUpdate,
    CheckContext, ManualManageTarget, PostUpdateAction, ProgressSink, UpdateError,
    satisfies_min_version,
};
use boxxy_sys_utils::{is_flatpak, is_user_managed_path};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;
use tokio::process::Command;

pub const GNOME_COMPANION_PROVIDER_ID: &str = "integration.gnome-shell-companion";
const REPO_OWNER: &str = "boxxy-dev";
const REPO_NAME: &str = "gnome-shell-boxxy-companion";
const EXTENSION_UUID: &str = "boxxy@boxxy.dev";
const DISPLAY_NAME: &str = "GNOME Shell Companion";
const BUNDLE_NAME: &str = "boxxy@boxxy.dev.shell-extension.zip";
const STAMP_FILE_NAME: &str = "gnome_shell_companion.json";

const CLI_PROBE_TIMEOUT: Duration = Duration::from_secs(4);
const CLI_EXT_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_EXTENSION_ZIP_BYTES: u64 = 20 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ExtensionState {
    NotInstalled,
    NeedsRelogin,
    Disabled,
    OutOfDate,
    Error,
    Enabled { active: bool },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct LocalCompanionStatus {
    pub extension_dir: Option<PathBuf>,
    pub version_label: Option<String>,
    pub commit: Option<String>,
    pub published_at: Option<String>,
    pub state: ExtensionState,
}

impl LocalCompanionStatus {
    pub(super) const fn is_installed(&self) -> bool {
        !matches!(self.state, ExtensionState::NotInstalled)
    }

    pub(super) const fn can_manual_enable(&self) -> bool {
        matches!(self.state, ExtensionState::Disabled)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct NightlyReleaseAsset {
    pub commit: String,
    pub published_at: String,
    pub asset_name: String,
    pub download_url: String,
    pub checksum_source: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub size_bytes: Option<u64>,
    #[serde(default)]
    pub shell_versions: Vec<String>,
    #[serde(default)]
    pub min_boxxy_version: Option<String>,
}

#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum UpdateCheckOutcome {
    NotInstalled,
    UpToDate(LocalCompanionStatus),
    UpdateAvailable {
        local: LocalCompanionStatus,
        remote: NightlyReleaseAsset,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct InstallOutcome {
    pub status: LocalCompanionStatus,
    pub active: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
struct InstalledStamp {
    extension_dir: String,
    #[serde(default)]
    commit: Option<String>,
    #[serde(default)]
    published_at: Option<String>,
}

#[derive(Debug, Deserialize)]
struct ExtensionMetadata {
    #[serde(rename = "version-name", default)]
    version_name: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
enum RawShellState {
    #[default]
    Other,
    Active,
    OutOfDate,
    Error,
}

#[derive(Debug, Default, PartialEq, Eq)]
struct ParsedExtensionInfo {
    path: Option<PathBuf>,
    enabled: Option<bool>,
    shell_state: RawShellState,
    version: Option<String>,
}

pub(super) enum ProgressStep {
    FetchingRelease,
    DownloadingArchive,
    InstallingExtension,
}

impl ProgressStep {
    pub(super) const fn subtitle(&self) -> &'static str {
        match self {
            Self::FetchingRelease => "Fetching latest nightly release metadata…",
            Self::DownloadingArchive => "Downloading and verifying GNOME Shell Companion…",
            Self::InstallingExtension => "Installing and enabling GNOME Shell extension…",
        }
    }
}

fn default_extension_dir() -> Option<PathBuf> {
    if !is_flatpak()
        && let Ok(xdg_data) = std::env::var("XDG_DATA_HOME")
    {
        let trimmed = xdg_data.trim();
        if !trimmed.is_empty() && Path::new(trimmed).is_absolute() {
            return Some(
                PathBuf::from(trimmed)
                    .join("gnome-shell")
                    .join("extensions")
                    .join(EXTENSION_UUID),
            );
        }
    }
    std::env::home_dir().map(|h| {
        h.join(".local")
            .join("share")
            .join("gnome-shell")
            .join("extensions")
            .join(EXTENSION_UUID)
    })
}

fn clean_cli_version(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    // `gnome-extensions info` prints `version-name (version)` when both fields exist.
    if let Some((prefix, paren)) = trimmed.rsplit_once(" (")
        && let Some(num) = paren.strip_suffix(')')
        && !num.is_empty()
        && num.chars().all(|c| c.is_ascii_digit())
    {
        let p = prefix.trim();
        if !p.is_empty() {
            return Some(p.to_string());
        }
    }
    Some(trimmed.to_string())
}

fn parse_extension_info(stdout: &str) -> ParsedExtensionInfo {
    let mut info = ParsedExtensionInfo::default();
    for line in stdout.lines() {
        let trimmed = line.trim();
        if let Some(val) = trimmed.strip_prefix("Path:") {
            let p = val.trim();
            if !p.is_empty() {
                info.path = Some(PathBuf::from(p));
            }
        } else if let Some(val) = trimmed.strip_prefix("Enabled:") {
            let v = val.trim();
            if v.eq_ignore_ascii_case("yes") || v.eq_ignore_ascii_case("true") {
                info.enabled = Some(true);
            } else if v.eq_ignore_ascii_case("no") || v.eq_ignore_ascii_case("false") {
                info.enabled = Some(false);
            }
        } else if let Some(val) = trimmed.strip_prefix("State:") {
            let v = val.trim();
            if v.eq_ignore_ascii_case("ACTIVE") || v.eq_ignore_ascii_case("ENABLED") {
                info.shell_state = RawShellState::Active;
            } else if v.eq_ignore_ascii_case("OUT OF DATE") {
                info.shell_state = RawShellState::OutOfDate;
            } else if v.eq_ignore_ascii_case("ERROR") {
                info.shell_state = RawShellState::Error;
            }
        } else if let Some(val) = trimmed.strip_prefix("Version:") {
            info.version = clean_cli_version(val);
        }
    }
    info
}

fn extract_commit_from_version_str(ver: &str) -> Option<String> {
    ver.split_once('+')
        .and_then(|(_, sha)| is_hex_sha(sha).then(|| shorten_sha(sha)))
        .or_else(|| is_hex_sha(ver).then(|| shorten_sha(ver)))
}

fn parse_metadata_version(json_raw: &str) -> (Option<String>, Option<String>) {
    let Ok(meta) = serde_json::from_str::<ExtensionMetadata>(json_raw) else {
        return (None, None);
    };
    let Some(ver) = meta
        .version_name
        .map(|s| s.trim().to_string())
        .filter(|s| !s.is_empty())
    else {
        return (None, None);
    };

    let commit = extract_commit_from_version_str(&ver);
    (Some(ver), commit)
}

/// Reads a string array as `gsettings get` prints it. `None` when it is anything else, so that
/// a list that is not understood is never written back.
fn parse_gvariant_strv(raw: &str) -> Option<Vec<String>> {
    let raw = raw.trim();
    let raw = raw.strip_prefix("@as").map_or(raw, str::trim_start);
    let mut chars = raw.strip_prefix('[')?.strip_suffix(']')?.chars().peekable();
    let mut items = Vec::new();
    loop {
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        let Some(quote) = chars.next() else {
            // Only an empty list ends where an item should start.
            return items.is_empty().then_some(items);
        };
        if quote != '\'' && quote != '"' {
            return None;
        }
        let mut item = String::new();
        loop {
            match chars.next()? {
                c if c == quote => break,
                '\\' => match chars.next()? {
                    c @ ('\\' | '\'' | '"') => item.push(c),
                    _ => return None,
                },
                c => item.push(c),
            }
        }
        items.push(item);
        while chars.next_if(|c| c.is_whitespace()).is_some() {}
        match chars.next() {
            None => return Some(items),
            Some(',') => {}
            Some(_) => return None,
        }
    }
}

fn print_gvariant_strv(items: &[String]) -> String {
    if items.is_empty() {
        return "@as []".to_string();
    }
    let quoted: Vec<String> = items
        .iter()
        .map(|item| format!("'{}'", item.replace('\\', "\\\\").replace('\'', "\\'")))
        .collect();
    format!("[{}]", quoted.join(", "))
}

/// Parses a `gsettings get` `GVariant` string-array (`as`), inserts or removes `uuid`,
/// and returns the canonical `GVariant` string if modified (`None` when unchanged or invalid).
fn mutate_gvariant_strv(raw: &str, uuid: &str, insert: bool) -> Option<String> {
    let mut items = parse_gvariant_strv(raw)?;

    if insert {
        if items.iter().any(|item| item == uuid) {
            return None;
        }
        items.push(uuid.to_string());
    } else {
        let before = items.len();
        items.retain(|item| item != uuid);
        if items.len() == before {
            return None;
        }
    }

    Some(print_gvariant_strv(&items))
}

/// Persists `boxxy@boxxy.dev` in `org.gnome.shell` `enabled-extensions` (and removes it from
/// `disabled-extensions`) on the host via `gsettings`.
///
/// On GNOME Wayland, `gnome-extensions enable` fails on a first-time install before GNOME Shell
/// rescans `~/.local/share/gnome-shell/extensions`. Recording the UUID in `GSettings` ensures
/// the extension activates automatically on the next login without a second manual step.
async fn persist_extension_enabled_in_gsettings() {
    for (key, insert) in [("enabled-extensions", true), ("disabled-extensions", false)] {
        let mut get_cmd =
            build_host_command(Path::new("gsettings"), &["get", "org.gnome.shell", key]);
        get_cmd.stdin(Stdio::null());
        let Ok(Ok(out)) = tokio::time::timeout(CLI_PROBE_TIMEOUT, get_cmd.output()).await else {
            continue;
        };
        if !out.status.success() {
            continue;
        }
        let raw = String::from_utf8_lossy(&out.stdout);
        let Some(updated) = mutate_gvariant_strv(&raw, EXTENSION_UUID, insert) else {
            continue;
        };
        let mut set_cmd = build_host_command(
            Path::new("gsettings"),
            &["set", "org.gnome.shell", key, &updated],
        );
        set_cmd.stdin(Stdio::null());
        set_cmd.stdout(Stdio::null());
        let _ = tokio::time::timeout(CLI_PROBE_TIMEOUT, set_cmd.output()).await;
    }
}

async fn read_host_text_file(path: &Path) -> Option<String> {
    if let Ok(text) = tokio::fs::read_to_string(path).await {
        return Some(text);
    }
    if is_flatpak() {
        let out = tokio::time::timeout(
            CLI_PROBE_TIMEOUT,
            Command::new("flatpak-spawn")
                .args(["--host", "cat"])
                .arg(path)
                .stdin(Stdio::null())
                .output(),
        )
        .await
        .ok()?
        .ok()?;
        if out.status.success() {
            return String::from_utf8(out.stdout).ok();
        }
    }
    None
}

async fn probe_gnome_extensions_info() -> Option<ParsedExtensionInfo> {
    let mut cmd = build_host_command(Path::new("gnome-extensions"), &["info", EXTENSION_UUID]);
    cmd.stdin(Stdio::null());
    let Ok(Ok(out)) = tokio::time::timeout(CLI_PROBE_TIMEOUT, cmd.output()).await else {
        return None;
    };
    if !out.status.success() {
        return None;
    }
    let parsed = parse_extension_info(&String::from_utf8_lossy(&out.stdout));
    if parsed.path.is_some() || parsed.enabled.is_some() {
        Some(parsed)
    } else {
        None
    }
}

/// Inspects local disk and `gnome-extensions info` with zero network requests.
pub(super) async fn probe_local_status() -> LocalCompanionStatus {
    let cli_info = probe_gnome_extensions_info().await;
    let candidate_dir = cli_info
        .as_ref()
        .and_then(|i| i.path.clone())
        .or_else(default_extension_dir);

    let metadata_raw = match candidate_dir.as_ref() {
        Some(dir) => read_host_text_file(&dir.join("metadata.json")).await,
        None => None,
    };

    if cli_info.is_none() && metadata_raw.is_none() {
        return LocalCompanionStatus {
            extension_dir: None,
            version_label: None,
            commit: None,
            published_at: None,
            state: ExtensionState::NotInstalled,
        };
    }

    // When files exist on disk but `gnome-extensions info` does not see it yet, Wayland
    // requires logging out and back in once so GNOME Shell indexes the directory.
    let state = cli_info
        .as_ref()
        .map_or(ExtensionState::NeedsRelogin, |info| {
            match info.shell_state {
                RawShellState::OutOfDate => ExtensionState::OutOfDate,
                RawShellState::Error => ExtensionState::Error,
                RawShellState::Active => ExtensionState::Enabled { active: true },
                RawShellState::Other => match info.enabled {
                    Some(true) => ExtensionState::Enabled { active: false },
                    Some(false) | None => ExtensionState::Disabled,
                },
            }
        });

    let (mut version_label, mut commit) = metadata_raw
        .as_deref()
        .map_or((None, None), parse_metadata_version);

    if version_label.is_none()
        && let Some(ver) = cli_info.as_ref().and_then(|i| i.version.clone())
    {
        if commit.is_none() {
            commit = extract_commit_from_version_str(&ver);
        }
        version_label = Some(ver);
    }

    let stamp: Option<InstalledStamp> =
        tokio::task::spawn_blocking(|| load_json_stamp(STAMP_FILE_NAME))
            .await
            .ok()
            .flatten();

    let mut published_at = None;
    if let (Some(stamp), Some(dir)) = (stamp, candidate_dir.as_ref())
        && Path::new(&stamp.extension_dir) == dir
    {
        published_at = stamp.published_at;
        if commit.is_none() {
            commit = stamp
                .commit
                .filter(|s| is_hex_sha(s))
                .map(|s| shorten_sha(&s));
        }
        if version_label.is_none()
            && let Some(ref sha) = commit
        {
            version_label = Some(format!("nightly+{sha}"));
        }
    }

    LocalCompanionStatus {
        extension_dir: candidate_dir,
        version_label,
        commit,
        published_at,
        state,
    }
}

fn parse_gnome_shell_major(version_stdout: &str) -> Option<String> {
    // Matches `GNOME Shell 51.0`, `GNOME Shell 50.1`, or `GNOME Shell 48.rc`.
    let rest = version_stdout.trim().strip_prefix("GNOME Shell ")?;
    let major = rest.trim().split(['.', ' ', '-']).next()?.trim();
    (!major.is_empty() && major.chars().all(|c| c.is_ascii_digit())).then(|| major.to_string())
}

fn is_shell_version_compatible(supported: &[String], host_major: Option<&str>) -> bool {
    if supported.is_empty() {
        return true;
    }
    let Some(host) = host_major.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    supported.iter().any(|ver| {
        let major = ver.trim().split('.').next().unwrap_or_default();
        major == host
    })
}

async fn probe_host_gnome_shell_major() -> Option<String> {
    let mut cmd = build_host_command(Path::new("gnome-shell"), &["--version"]);
    cmd.stdin(Stdio::null());
    let Ok(Ok(out)) = tokio::time::timeout(CLI_PROBE_TIMEOUT, cmd.output()).await else {
        return None;
    };
    if !out.status.success() {
        return None;
    }
    parse_gnome_shell_major(&String::from_utf8_lossy(&out.stdout))
}

fn select_extension_release_asset(
    release: &GithubRelease,
    commit: String,
    summary: Option<String>,
    manifest: Option<&ReleaseManifest>,
) -> Result<NightlyReleaseAsset, String> {
    let asset = release
        .assets
        .iter()
        .find(|a| a.name == BUNDLE_NAME)
        .or_else(|| {
            release
                .assets
                .iter()
                .find(|a| a.name.ends_with(".shell-extension.zip"))
        })
        .ok_or_else(|| {
            format!("No '{BUNDLE_NAME}' bundle is attached to the nightly GitHub release")
        })?;

    let checksum_source = resolve_checksum_source(release, asset);
    let download_url = asset
        .browser_download_url
        .as_deref()
        .unwrap_or(&asset.url)
        .to_string();

    let published_at = manifest
        .and_then(|m| m.published_at.as_deref())
        .or(release.published_at.as_deref())
        .unwrap_or(&release.created_at)
        .trim()
        .to_string();

    Ok(NightlyReleaseAsset {
        commit,
        published_at,
        asset_name: asset.name.clone(),
        download_url,
        checksum_source,
        summary,
        size_bytes: asset.size.filter(|&n| n > 0),
        shell_versions: manifest.map_or_else(Vec::new, |m| m.shell_versions.clone()),
        min_boxxy_version: manifest.and_then(|m| m.min_boxxy_version.clone()),
    })
}

async fn fetch_nightly_asset_with(
    github: &GitHubReleaseClient,
) -> Result<NightlyReleaseAsset, String> {
    let resolved = github
        .fetch_release_by_tag(REPO_OWNER, REPO_NAME, "nightly")
        .await
        .map_err(|e| e.to_string())?;
    select_extension_release_asset(
        &resolved.release,
        resolved.commit,
        resolved.summary,
        resolved.manifest.as_ref(),
    )
}

/// Checks GitHub manually when the user clicks `Check for Updates`.
pub(super) async fn check_for_updates() -> Result<UpdateCheckOutcome, String> {
    check_for_updates_with(&shared_github_client()).await
}

async fn check_for_updates_with(
    github: &GitHubReleaseClient,
) -> Result<UpdateCheckOutcome, String> {
    let mut local = probe_local_status().await;
    if !local.is_installed() {
        return Ok(UpdateCheckOutcome::NotInstalled);
    }

    let remote = fetch_nightly_asset_with(github).await?;
    if !satisfies_min_version(
        env!("CARGO_PKG_VERSION"),
        remote.min_boxxy_version.as_deref(),
    ) {
        return Ok(UpdateCheckOutcome::UpToDate(local));
    }
    if !remote.shell_versions.is_empty() {
        let host_major = probe_host_gnome_shell_major().await;
        if !is_shell_version_compatible(&remote.shell_versions, host_major.as_deref()) {
            log::debug!(
                "Skipping GNOME Shell Companion update ({}) — requires GNOME Shell {:?}, host is {:?}",
                remote.commit,
                remote.shell_versions,
                host_major
            );
            return Ok(UpdateCheckOutcome::UpToDate(local));
        }
    }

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
        let remote_sha = is_hex_sha(&remote.commit).then(|| shorten_sha(&remote.commit));
        if let Some(ref ext_dir) = local.extension_dir {
            let stamp = InstalledStamp {
                extension_dir: ext_dir.to_string_lossy().into_owned(),
                commit: remote_sha.clone(),
                published_at: Some(remote.published_at.clone()),
            };
            let _ =
                tokio::task::spawn_blocking(move || save_json_stamp(STAMP_FILE_NAME, &stamp)).await;
        }
        if local.commit.is_none() {
            local.commit.clone_from(&remote_sha);
        }
        if local.version_label.is_none()
            && let Some(ref sha) = local.commit
        {
            local.version_label = Some(format!("nightly+{sha}"));
        }
        local.published_at = Some(remote.published_at);
        return Ok(UpdateCheckOutcome::UpToDate(local));
    }

    Ok(UpdateCheckOutcome::UpdateAvailable { local, remote })
}

async fn install_zip_via_gnome_extensions(local_zip: &Path) -> Result<(), String> {
    if is_flatpak() {
        let host_tmp = PathBuf::from(format!("/tmp/boxxy-companion-{}.zip", std::process::id()));
        let mut child = Command::new("flatpak-spawn")
            .args(["--host", "tee"])
            .arg(&host_tmp)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .spawn()
            .map_err(|e| format!("Failed spawning host tee: {e}"))?;

        if let Some(mut stdin) = child.stdin.take() {
            let src_file = tokio::fs::File::open(local_zip)
                .await
                .map_err(|e| format!("Failed opening downloaded zip: {e}"))?;
            let mut reader = tokio::io::BufReader::with_capacity(64 * 1024, src_file);
            tokio::io::copy_buf(&mut reader, &mut stdin)
                .await
                .map_err(|e| format!("Failed streaming extension zip to host: {e}"))?;
            tokio::io::AsyncWriteExt::shutdown(&mut stdin)
                .await
                .map_err(|e| format!("Failed closing host pipe: {e}"))?;
        }

        let tee_st = child
            .wait()
            .await
            .map_err(|e| format!("Host tee failed: {e}"))?;
        if !tee_st.success() {
            return Err(String::from("Failed staging extension zip on host"));
        }

        let host_tmp_str = host_tmp.to_string_lossy().into_owned();
        let mut cmd = build_host_command(
            Path::new("gnome-extensions"),
            &["install", "--force", &host_tmp_str],
        );
        cmd.stdin(Stdio::null());
        let out = tokio::time::timeout(CLI_EXT_TIMEOUT, cmd.output()).await;

        let _ = Command::new("flatpak-spawn")
            .args(["--host", "rm", "-f"])
            .arg(&host_tmp)
            .stdin(Stdio::null())
            .status()
            .await;

        return handle_install_command_output(out);
    }

    let zip_str = local_zip.to_string_lossy().into_owned();
    let mut cmd = build_host_command(
        Path::new("gnome-extensions"),
        &["install", "--force", &zip_str],
    );
    cmd.stdin(Stdio::null());
    let out = tokio::time::timeout(CLI_EXT_TIMEOUT, cmd.output()).await;
    handle_install_command_output(out)
}

fn handle_install_command_output(
    res: Result<std::io::Result<std::process::Output>, tokio::time::error::Elapsed>,
) -> Result<(), String> {
    let out = res
        .map_err(|_| String::from("Timed out waiting for `gnome-extensions install`"))?
        .map_err(|e| {
            format!("Could not run `gnome-extensions` (is GNOME Shell installed?): {e}")
        })?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if stderr.is_empty() {
            return Err(format!(
                "`gnome-extensions install` failed ({})",
                out.status
            ));
        }
        return Err(stderr);
    }
    Ok(())
}

async fn compile_extension_schemas(ext_dir: &Path) {
    let schemas_dir = ext_dir.join("schemas");
    let schemas_str = schemas_dir.to_string_lossy().into_owned();
    let mut cmd = build_host_command(Path::new("glib-compile-schemas"), &[&schemas_str]);
    cmd.stdin(Stdio::null());
    cmd.stdout(Stdio::null());
    if let Ok(Ok(out)) = tokio::time::timeout(CLI_EXT_TIMEOUT, cmd.output()).await
        && !out.status.success()
    {
        let stderr = String::from_utf8_lossy(&out.stderr);
        log::debug!(
            "`glib-compile-schemas` exited with {}: {}",
            out.status,
            stderr.trim()
        );
    }
}

async fn run_enable_extension() -> Result<(), String> {
    let mut cmd = build_host_command(Path::new("gnome-extensions"), &["enable", EXTENSION_UUID]);
    cmd.stdin(Stdio::null());
    let out = tokio::time::timeout(CLI_EXT_TIMEOUT, cmd.output())
        .await
        .map_err(|_| String::from("Timed out waiting for `gnome-extensions enable`"))?
        .map_err(|e| format!("Could not run `gnome-extensions enable`: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).trim().to_string();
        if stderr.is_empty() {
            return Err(format!("`gnome-extensions enable` failed ({})", out.status));
        }
        return Err(stderr);
    }
    Ok(())
}

/// Enables an already-installed `boxxy@boxxy.dev` GNOME Shell extension.
pub(super) async fn enable_existing_installation() -> Result<InstallOutcome, String> {
    persist_extension_enabled_in_gsettings().await;
    if let Err(err) = run_enable_extension().await {
        log::warn!("`gnome-extensions enable {EXTENSION_UUID}` failed: {err}");
        let status = probe_local_status().await;
        if status.is_installed() {
            return Err(format!(
                "{err}. On GNOME Wayland, log out and back in if the extension was just installed."
            ));
        }
        return Err(err);
    }

    let status = probe_local_status().await;
    let active = matches!(status.state, ExtensionState::Enabled { active: true });
    Ok(InstallOutcome { status, active })
}

/// Downloads, checksum-verifies, installs (or updates), compiles schemas, and enables the
/// `boxxy@boxxy.dev` GNOME Shell Companion extension.
pub(super) async fn install_or_update_nightly<F>(
    known_asset: Option<NightlyReleaseAsset>,
    mut on_progress: F,
) -> Result<InstallOutcome, String>
where
    F: FnMut(ProgressStep),
{
    let github = shared_github_client();
    let asset = if let Some(a) = known_asset {
        a
    } else {
        on_progress(ProgressStep::FetchingRelease);
        fetch_nightly_asset_with(&github).await?
    };

    on_progress(ProgressStep::DownloadingArchive);
    let temp_dir = tokio::task::spawn_blocking(tempfile::tempdir)
        .await
        .map_err(|e| format!("Tempdir worker panicked: {e}"))?
        .map_err(|e| format!("Failed creating temporary staging directory: {e}"))?;

    let zip_path = temp_dir.path().join(&asset.asset_name);
    github
        .download_to_path_bounded(&asset.download_url, &zip_path, MAX_EXTENSION_ZIP_BYTES)
        .await
        .map_err(|e| e.to_string())?;

    if let Some(ref checksum_src) = asset.checksum_source {
        github
            .verify_archive_checksum(checksum_src, &asset.asset_name, &zip_path)
            .await
            .map_err(|e| e.to_string())?;
    } else {
        log::warn!("No checksum source attached to gnome-shell-boxxy-companion nightly asset");
    }

    on_progress(ProgressStep::InstallingExtension);
    install_zip_via_gnome_extensions(&zip_path).await?;

    let ext_dir = probe_gnome_extensions_info()
        .await
        .and_then(|i| i.path)
        .or_else(default_extension_dir);

    if let Some(ref dir) = ext_dir {
        compile_extension_schemas(dir).await;
    }

    // Pre-persist in `org.gnome.shell` GSettings first so Wayland first-time installs
    // activate automatically on next login even when `gnome-extensions enable` cannot
    // reach the newly unpacked extension in the current session yet.
    persist_extension_enabled_in_gsettings().await;
    if let Err(err) = run_enable_extension().await {
        log::info!(
            "`gnome-extensions enable {EXTENSION_UUID}` returned non-zero after install: {err}"
        );
    }

    if let Some(ref dir) = ext_dir {
        let stamp = InstalledStamp {
            extension_dir: dir.to_string_lossy().into_owned(),
            commit: is_hex_sha(&asset.commit).then(|| shorten_sha(&asset.commit)),
            published_at: Some(asset.published_at),
        };
        let _ = tokio::task::spawn_blocking(move || save_json_stamp(STAMP_FILE_NAME, &stamp)).await;
    }

    let status = probe_local_status().await;
    let active = matches!(status.state, ExtensionState::Enabled { active: true });
    Ok(InstallOutcome { status, active })
}

/// Pluggable [`AssetUpdateProvider`] for user-managed `boxxy@boxxy.dev` GNOME Shell Companion installs.
#[derive(Default)]
pub struct GnomeCompanionProvider;

impl GnomeCompanionProvider {
    #[must_use]
    pub const fn new() -> Self {
        Self
    }

    #[must_use]
    pub fn asset_key() -> AssetKey {
        AssetKey::new(GNOME_COMPANION_PROVIDER_ID, EXTENSION_UUID)
    }
}

#[async_trait]
impl AssetUpdateProvider for GnomeCompanionProvider {
    fn id(&self) -> &'static str {
        GNOME_COMPANION_PROVIDER_ID
    }

    fn category(&self) -> AssetCategory {
        AssetCategory::DesktopIntegrations
    }

    async fn has_installed_assets(&self) -> bool {
        let local = probe_local_status().await;
        local.is_installed()
            && local
                .extension_dir
                .as_deref()
                .is_some_and(is_user_managed_path)
    }

    async fn check_updates(
        &self,
        ctx: &CheckContext,
    ) -> Result<Vec<AvailableAssetUpdate>, UpdateError> {
        let local_check = probe_local_status().await;
        if !local_check.is_installed() {
            return Ok(Vec::new());
        }
        let Some(ref ext_dir) = local_check.extension_dir else {
            return Ok(Vec::new());
        };
        if !is_user_managed_path(ext_dir) {
            return Ok(Vec::new());
        }
        if !ctx.trigger.is_manual()
            && local_check.commit.is_none()
            && local_check.published_at.is_none()
        {
            return Ok(Vec::new());
        }

        match check_for_updates_with(&ctx.github)
            .await
            .map_err(UpdateError::Network)?
        {
            UpdateCheckOutcome::NotInstalled | UpdateCheckOutcome::UpToDate(_) => Ok(Vec::new()),
            UpdateCheckOutcome::UpdateAvailable { local, remote } => {
                let payload = serde_json::to_value(&remote)
                    .map_err(|e| UpdateError::Verification(e.to_string()))?;
                let current_version = local
                    .version_label
                    .or_else(|| local.commit.as_deref().map(|c| format!("nightly+{c}")))
                    .unwrap_or_else(|| "installed".to_string());
                let details_url = Some(build_github_details_url(
                    REPO_OWNER,
                    REPO_NAME,
                    local.commit.as_deref(),
                    &remote.commit,
                ));

                Ok(vec![AvailableAssetUpdate {
                    key: Self::asset_key(),
                    category: AssetCategory::DesktopIntegrations,
                    display_name: DISPLAY_NAME.to_string(),
                    icon: AssetIcon::Symbolic("boxxy-build-circle-symbolic"),
                    current_version,
                    target_version: format!("nightly+{}", remote.commit),
                    target_revision_id: remote.commit,
                    change_summary: remote.summary,
                    details_url,
                    download_size_bytes: remote.size_bytes,
                    has_local_modifications: false,
                    manage_target: ManualManageTarget::PreferencesPage {
                        page_id: "integrations".to_string(),
                    },
                    provider_payload: payload,
                }])
            }
        }
    }

    async fn apply_update(
        &self,
        update: &AvailableAssetUpdate,
        progress: ProgressSink,
    ) -> Result<ApplyOutcome, UpdateError> {
        let asset: NightlyReleaseAsset = serde_json::from_value(update.provider_payload.clone())
            .map_err(|e| UpdateError::Verification(format!("Invalid release payload: {e}")))?;
        let target_ver = format!("nightly+{}", asset.commit);

        let outcome = install_or_update_nightly(Some(asset), |step| {
            progress.report(step.subtitle());
        })
        .await
        .map_err(UpdateError::Install)?;

        let post_action = if is_wayland_session() {
            PostUpdateAction::WaylandReloginRecommended {
                reason: "GNOME Shell Companion updated — log out and back in on Wayland so GNOME Shell loads the new version.".to_string(),
            }
        } else {
            PostUpdateAction::None
        };

        Ok(ApplyOutcome {
            installed_version: outcome.status.version_label.unwrap_or(target_ver),
            post_action,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use boxxy_asset_updater::GithubAsset;

    #[test]
    fn parses_gnome_shell_major_and_checks_compatibility() {
        assert_eq!(
            parse_gnome_shell_major("GNOME Shell 51.0\n").as_deref(),
            Some("51")
        );
        assert_eq!(
            parse_gnome_shell_major("GNOME Shell 50.2").as_deref(),
            Some("50")
        );
        assert_eq!(
            parse_gnome_shell_major("GNOME Shell 49.rc").as_deref(),
            Some("49")
        );
        assert!(parse_gnome_shell_major("Unknown Shell").is_none());

        let supported = vec!["50".to_string(), "51".to_string()];
        assert!(is_shell_version_compatible(&supported, Some("51")));
        assert!(is_shell_version_compatible(&supported, Some("50")));
        assert!(!is_shell_version_compatible(&supported, Some("48")));
        assert!(is_shell_version_compatible(&supported, None));
        assert!(is_shell_version_compatible(&[], Some("48")));
    }

    #[test]
    fn parses_gnome_extensions_info_output_and_states() {
        let active_out = "\
boxxy@boxxy.dev
  Name: Boxxy Terminal Companion
  Path: /tmp/extensions/boxxy@boxxy.dev
  Enabled: Yes
  State: ACTIVE
  Version: nightly+a1b2c3d (1)
";
        let info = parse_extension_info(active_out);
        assert_eq!(
            info.path.as_deref(),
            Some(Path::new("/tmp/extensions/boxxy@boxxy.dev"))
        );
        assert_eq!(info.enabled, Some(true));
        assert_eq!(info.shell_state, RawShellState::Active);
        assert_eq!(info.version.as_deref(), Some("nightly+a1b2c3d"));

        let disabled_out = "\
boxxy@boxxy.dev
  Path: /tmp/extensions/boxxy@boxxy.dev
  Enabled: No
  State: INITIALIZED
";
        let info_dis = parse_extension_info(disabled_out);
        assert_eq!(info_dis.enabled, Some(false));
        assert_eq!(info_dis.shell_state, RawShellState::Other);
        assert!(info_dis.version.is_none());

        let out_of_date = "\
boxxy@boxxy.dev
  Path: /tmp/extensions/boxxy@boxxy.dev
  Enabled: Yes
  State: OUT OF DATE
";
        assert_eq!(
            parse_extension_info(out_of_date).shell_state,
            RawShellState::OutOfDate
        );

        let err_out = "\
boxxy@boxxy.dev
  Path: /tmp/extensions/boxxy@boxxy.dev
  Enabled: Yes
  State: ERROR
";
        assert_eq!(
            parse_extension_info(err_out).shell_state,
            RawShellState::Error
        );
    }

    #[test]
    fn mutates_gvariant_strv_safely_for_empty_and_populated_lists() {
        assert_eq!(
            mutate_gvariant_strv("@as []\n", "boxxy@boxxy.dev", true).as_deref(),
            Some("['boxxy@boxxy.dev']")
        );
        assert_eq!(
            mutate_gvariant_strv("['alpha@example.com']", "boxxy@boxxy.dev", true).as_deref(),
            Some("['alpha@example.com', 'boxxy@boxxy.dev']")
        );
        assert!(
            mutate_gvariant_strv(
                "['alpha@example.com', 'boxxy@boxxy.dev']",
                "boxxy@boxxy.dev",
                true
            )
            .is_none(),
            "already-present UUID should be a no-op"
        );
        assert_eq!(
            mutate_gvariant_strv(
                "['alpha@example.com', 'boxxy@boxxy.dev']",
                "boxxy@boxxy.dev",
                false
            )
            .as_deref(),
            Some("['alpha@example.com']")
        );
        assert!(mutate_gvariant_strv("@as []", "boxxy@boxxy.dev", false).is_none());
        assert_eq!(
            mutate_gvariant_strv("['boxxy@boxxy.dev']", "boxxy@boxxy.dev", false).as_deref(),
            Some("@as []")
        );
        assert_eq!(
            mutate_gvariant_strv(r#"["it's", 'a\\b']"#, "x", true).as_deref(),
            Some(r"['it\'s', 'a\\b', 'x']")
        );
        for unknown in [
            "",
            "nothing",
            "[1, 2]",
            "['a'",
            "['a' 'b']",
            "['a', ]",
            r"['\u00e9']",
        ] {
            assert!(
                mutate_gvariant_strv(unknown, "x", true).is_none(),
                "{unknown}"
            );
        }
    }

    #[test]
    fn parses_metadata_version_name_and_commit() {
        let with_ver = r#"{"uuid":"boxxy@boxxy.dev","version-name":"nightly+63ef57b"}"#;
        let (ver, sha) = parse_metadata_version(with_ver);
        assert_eq!(ver.as_deref(), Some("nightly+63ef57b"));
        assert_eq!(sha.as_deref(), Some("63ef57b"));

        let without_ver = r#"{"uuid":"boxxy@boxxy.dev","name":"Boxxy Terminal Companion"}"#;
        let (ver_none, sha_none) = parse_metadata_version(without_ver);
        assert!(ver_none.is_none());
        assert!(sha_none.is_none());
    }

    #[test]
    fn selects_extension_zip_asset_and_checksum() {
        let release = GithubRelease {
            tag_name: "nightly".to_string(),
            name: Some("Nightly (2026-12-02 - 63ef57b)".to_string()),
            body: None,
            html_url: None,
            target_commitish: Some("main".to_string()),
            created_at: "2026-12-02T09:48:09Z".to_string(),
            published_at: Some("2026-12-02T09:48:09Z".to_string()),
            assets: vec![
                GithubAsset {
                    name: "SHA256SUMS.txt".to_string(),
                    url: "https://example.com/sums".to_string(),
                    browser_download_url: Some("https://example.com/SHA256SUMS.txt".to_string()),
                    digest: None,
                    size: None,
                },
                GithubAsset {
                    name: BUNDLE_NAME.to_string(),
                    url: "https://example.com/asset".to_string(),
                    browser_download_url: Some(
                        "https://example.com/boxxy@boxxy.dev.shell-extension.zip".to_string(),
                    ),
                    digest: Some(
                        "sha256:26e88cd597c4255fc9cad8fc8f876897eeba930a312dac8c3f74e8164679daa3"
                            .to_string(),
                    ),
                    size: Some(42_000),
                },
            ],
        };

        let asset =
            select_extension_release_asset(&release, "63ef57b".to_string(), None, None).unwrap();
        assert_eq!(asset.asset_name, BUNDLE_NAME);
        assert_eq!(
            asset.checksum_source.as_deref(),
            Some("sha256:26e88cd597c4255fc9cad8fc8f876897eeba930a312dac8c3f74e8164679daa3")
        );
    }
}
