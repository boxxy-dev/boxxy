//! Updates Boxxy from the `nightly` release on GitHub. Only copies that `install.sh` or an earlier
//! update put into [`install_dir`] update themselves; the GTK version uses the same folder, release
//! and marker files.
//!
//! An update is downloaded, checked against its SHA-256 and unpacked into `updates/pending`, where
//! both programs have to start once. [`Updater::install`] then swaps them in.

#![forbid(unsafe_code)]

use std::fmt::Write as _;
use std::fs;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use boxxy_sys_utils::{ReadBodyError, read_body};
use reqwest::StatusCode;
use reqwest::header::{ACCEPT, AUTHORIZATION};
use serde::Deserialize;
use sha2::{Digest, Sha256};

use crate::whats_new::{
    GITHUB_API, REPO, USER_AGENT, WHATS_NEW_PENDING_FILENAME, WhatsNewRange, is_commit_hash,
    shorten_sha, write_json,
};

/// Hard cap on downloaded release archives (`250 MiB`).
pub const MAX_RELEASE_ARCHIVE_BYTES: u64 = 250 * 1024 * 1024;
const MAX_CHECKSUM_BYTES: usize = 64 * 1024;

/// Restarting Boxxy again and again does not ask GitHub each time.
const CHECK_COOLDOWN_SECS: u64 = 60;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// For a server that has gone silent. A slow download may take as long as it needs.
const STALL_TIMEOUT: Duration = Duration::from_secs(30);
const DOWNLOAD_ATTEMPTS: u32 = 3;
const TRIAL_TIMEOUT: Duration = Duration::from_secs(20);

const APP: &str = "boxxy-terminal";
const AGENT: &str = "boxxy-agent";

/// The date of the installed release.
const INSTALLED_DATE: &str = ".last_update";
const LAST_CHECK: &str = ".last_update_check";
/// The date of the unpacked release. Written last, so it is only there when all else is.
const STAGED_DATE: &str = ".update_date";
const STAGED_COMMIT: &str = ".update_commit";

const SHARED_FILES: [&str; 2] = [
    "applications/dev.boxxy.BoxxyTerminal.desktop",
    "icons/hicolor/scalable/apps/dev.boxxy.BoxxyTerminal.png",
];

#[derive(Debug, thiserror::Error)]
pub enum SelfUpdateError {
    #[error(transparent)]
    Network(#[from] reqwest::Error),
    #[error(transparent)]
    Io(#[from] std::io::Error),
    #[error("GitHub's hourly limit is used up")]
    RateLimited,
    #[error("the server answered with {0}")]
    Status(StatusCode),
    #[error("the release has no checksum")]
    NoChecksum,
    #[error("the archive is larger than {MAX_RELEASE_ARCHIVE_BYTES} bytes")]
    ArchiveTooLarge,
    #[error("SHA-256 checksum mismatch (expected {expected}, got {actual})")]
    ChecksumMismatch { expected: String, actual: String },
    #[error("the archive has no {0}")]
    MissingBinary(String),
    #[error("the new {program} does not run here: {reason}")]
    DoesNotRun { program: String, reason: String },
    #[error("could not put the new version in place: {0}")]
    SwapFailed(String),
}

type Result<T> = std::result::Result<T, SelfUpdateError>;

/// A release that is not installed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateInfo {
    pub current_commit: String,
    pub new_commit: String,
    pub date: String,
    download_url: String,
    checksum: ChecksumSource,
    /// It is unpacked already.
    pub staged: bool,
}

impl UpdateInfo {
    /// Where GitHub shows what changed.
    #[must_use]
    pub fn compare_url(&self) -> Option<String> {
        let (from, to) = (&self.current_commit, &self.new_commit);
        (is_commit_hash(from) && is_commit_hash(to))
            .then(|| format!("https://github.com/{REPO}/compare/{from}...{to}"))
    }

    /// For tests and headless scenes.
    #[must_use]
    pub fn demo() -> Self {
        Self {
            current_commit: "a1b2c3d".to_string(),
            new_commit: "e4f5a6b".to_string(),
            date: "2026-12-23T09:30:00Z".to_string(),
            download_url: String::new(),
            checksum: ChecksumSource::Sha256(String::new()),
            staged: false,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum ChecksumSource {
    Sha256(String),
    Url(String),
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    target_commitish: Option<String>,
    created_at: String,
    published_at: Option<String>,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
    digest: Option<String>,
}

#[derive(Deserialize)]
struct CommitRef {
    sha: String,
}

impl Release {
    fn date(&self) -> &str {
        self.published_at.as_ref().unwrap_or(&self.created_at)
    }

    /// The archive for this machine, and its checksum.
    fn archive(&self) -> Result<Option<(&Asset, ChecksumSource)>> {
        let name = archive_name();
        let find = |name: &str| self.assets.iter().find(|a| a.name == name);
        let Some(archive) = find(&name) else {
            return Ok(None);
        };
        let digest = archive.digest.as_deref();
        let checksum = digest
            .and_then(|digest| parse_sha256(digest.strip_prefix("sha256:")?))
            .map(ChecksumSource::Sha256)
            .or_else(|| {
                let file = find(&format!("{name}.sha256"))?;
                Some(ChecksumSource::Url(file.browser_download_url.clone()))
            })
            .ok_or(SelfUpdateError::NoChecksum)?;
        Ok(Some((archive, checksum)))
    }
}

fn archive_name() -> String {
    format!(
        "boxxy-terminal-nightly-linux-{}.tar.gz",
        std::env::consts::ARCH
    )
}

/// Reads a checksum, or the first one of a `.sha256` file.
fn parse_sha256(text: &str) -> Option<String> {
    let hash = text.split_whitespace().next()?;
    (hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
        .then(|| hash.to_ascii_lowercase())
}

/// Where `install.sh` and the updaters of both versions put Boxxy.
#[must_use]
pub fn install_dir() -> Option<PathBuf> {
    std::env::home_dir().map(|home| home.join(".local/boxxy-terminal"))
}

/// How an update starts the new version. The GTK version does the same.
#[must_use]
pub const fn relaunch_args() -> &'static [&'static str] {
    &["--gapplication-replace", "--new-window"]
}

/// Looks for new versions of the Boxxy in one folder, and installs them there.
#[derive(Clone, Debug)]
pub struct Updater {
    api: String,
    dir: PathBuf,
    running_commit: String,
}

impl Updater {
    /// Returns `None` when this copy is not updated by itself: packages, `--dev` runs, and
    /// builds that run from anywhere but [`install_dir`]. Reads the disk.
    #[must_use]
    pub fn for_this_copy(running_commit: &str) -> Option<Self> {
        if cfg!(feature = "disable-self-update") || !boxxy_sys_utils::can_self_update() {
            return None;
        }
        let dir = install_dir()?;
        let bin = dir.join("bin").canonicalize().ok()?;
        let exe = std::env::current_exe().ok()?.canonicalize().ok()?;
        (exe.parent() == Some(&bin)).then(|| Self::new(GITHUB_API, dir, running_commit))
    }

    fn new(api: &str, dir: PathBuf, running_commit: &str) -> Self {
        Self {
            api: api.to_string(),
            dir,
            running_commit: shorten_sha(running_commit).to_string(),
        }
    }

    fn pending(&self) -> PathBuf {
        self.dir.join("updates/pending")
    }

    /// Finds the release, unless it is the one that is installed.
    ///
    /// # Errors
    /// Returns an error when GitHub cannot be asked, or when the release has no checksum.
    pub async fn check(&self) -> Result<Option<UpdateInfo>> {
        if self.checked_just_now() {
            return Ok(None);
        }
        let client = client()?;
        let url = format!("{}/repos/{REPO}/releases/tags/nightly", self.api);
        let release: Release = match github_get(&client, &url).await {
            Err(SelfUpdateError::Status(StatusCode::NOT_FOUND)) => return Ok(None),
            response => response?.json().await?,
        };
        let date = release.date().trim().to_string();
        let installed = fs::read_to_string(self.dir.join(INSTALLED_DATE)).unwrap_or_default();
        // Old GTK versions wrote down when the release was created.
        if installed.trim() == date || installed.trim() == release.created_at.trim() {
            self.remember_check();
            return Ok(None);
        }
        let new_commit = self.release_commit(&client, &release).await;
        if is_commit_hash(&new_commit) && new_commit == self.running_commit {
            fs::write(self.dir.join(INSTALLED_DATE), &date)?;
            self.remember_check();
            return Ok(None);
        }
        let Some((archive, checksum)) = release.archive()? else {
            return Ok(None);
        };
        let staged = fs::read_to_string(self.pending().join(STAGED_DATE));
        Ok(Some(UpdateInfo {
            current_commit: self.running_commit.clone(),
            new_commit,
            download_url: archive.browser_download_url.clone(),
            checksum,
            staged: staged.is_ok_and(|staged| staged == date),
            date,
        }))
    }

    fn checked_just_now(&self) -> bool {
        let last = fs::read_to_string(self.dir.join(LAST_CHECK)).ok();
        let last = last.and_then(|secs| secs.trim().parse::<u64>().ok());
        last.is_some_and(|last| now_secs().abs_diff(last) < CHECK_COOLDOWN_SECS)
    }

    fn remember_check(&self) {
        let _ = fs::write(self.dir.join(LAST_CHECK), now_secs().to_string());
    }

    /// The commit that the release was built from, or the name of the release if unknown.
    async fn release_commit(&self, client: &reqwest::Client, release: &Release) -> String {
        if let Some(sha) = &release.target_commitish
            && is_commit_hash(sha)
        {
            return shorten_sha(sha).to_string();
        }
        let url = format!("{}/repos/{REPO}/commits/{}", self.api, release.tag_name);
        let commit = async {
            let response = github_get(client, &url).await?;
            Ok::<_, SelfUpdateError>(response.json::<CommitRef>().await?)
        };
        match commit.await {
            Ok(commit) if is_commit_hash(&commit.sha) => shorten_sha(&commit.sha).to_string(),
            _ => release.tag_name.clone(),
        }
    }

    /// Downloads an update and gets it ready for [`Self::install`].
    ///
    /// # Errors
    /// Returns an error when the download fails, is not what the release says, or does not run on
    /// this machine. Nothing is left behind then.
    pub async fn download(&self, info: &UpdateInfo) -> Result<()> {
        let pending = self.pending();
        remove_dir(&pending)?;
        fs::create_dir_all(&pending)?;
        let staged = self.stage(info, &pending).await;
        if staged.is_err() {
            let _ = remove_dir(&pending);
        }
        staged
    }

    async fn stage(&self, info: &UpdateInfo, pending: &Path) -> Result<()> {
        let client = client()?;
        let expected = match &info.checksum {
            ChecksumSource::Sha256(hash) => hash.clone(),
            ChecksumSource::Url(url) => fetch_checksum(&client, url).await?,
        };
        let archive = pending.join("update.tar.gz");
        let mut attempt = 1;
        let actual = loop {
            match download_file(&client, &info.download_url, &archive).await {
                Err(SelfUpdateError::Network(err)) if attempt < DOWNLOAD_ATTEMPTS => {
                    log::warn!("The update download broke off, trying again: {err}");
                    tokio::time::sleep(Duration::from_secs(attempt.into())).await;
                    attempt += 1;
                }
                Err(SelfUpdateError::Status(status))
                    if status.is_server_error() && attempt < DOWNLOAD_ATTEMPTS =>
                {
                    log::warn!("The update download failed with {status}, trying again");
                    tokio::time::sleep(Duration::from_secs(attempt.into())).await;
                    attempt += 1;
                }
                done => break done?,
            }
        };
        if actual != expected {
            return Err(SelfUpdateError::ChecksumMismatch { expected, actual });
        }
        let to = pending.to_path_buf();
        tokio::task::spawn_blocking(move || unpack(&archive, &to))
            .await
            .map_err(std::io::Error::other)??;

        let bin = unpacked_folder(pending)?.join("bin");
        try_out(&bin.join(APP), "+version").await?;
        try_out(&bin.join(AGENT), "--version").await?;
        fs::write(pending.join(STAGED_COMMIT), &info.new_commit)?;
        fs::write(pending.join(STAGED_DATE), &info.date)?;
        Ok(())
    }

    /// Puts the downloaded version in place of the installed one. Returns the program to start.
    ///
    /// # Errors
    /// Returns an error when that is not possible. The installed version then stays as it was.
    pub fn install(&self) -> Result<PathBuf> {
        let pending = self.pending();
        let date = fs::read_to_string(pending.join(STAGED_DATE))?;
        let commit = fs::read_to_string(pending.join(STAGED_COMMIT))?;
        let new = unpacked_folder(&pending)?;
        let bin = self.dir.join("bin");
        fs::create_dir_all(&bin)?;
        let swap = |name: &str| BinarySwapEntry {
            staged: new.join("bin").join(name),
            target: bin.join(name),
        };
        transactional_move_all(&[swap(AGENT), swap(APP)])?;

        // The new version is in place. Nothing after this may stop it from starting.
        for old in ["boxxy-terminal.old", "boxxy-agent.old"] {
            let _ = fs::remove_file(bin.join(old));
        }
        for file in SHARED_FILES {
            let (from, to) = (
                new.join("share").join(file),
                self.dir.join("share").join(file),
            );
            if let Some(parent) = to.parent().filter(|_| from.exists())
                && let Err(err) = fs::create_dir_all(parent).and_then(|()| fs::copy(&from, &to))
            {
                log::warn!("Failed to update {}: {err}", to.display());
            }
        }
        if let Err(err) = fs::write(self.dir.join(INSTALLED_DATE), date) {
            log::warn!("Failed to remember the installed version: {err}");
        }
        write_whats_new_marker(&self.dir, &self.running_commit, &commit);
        let _ = remove_dir(&pending);
        Ok(bin.join(APP))
    }
}

/// Has the relaunched Boxxy open What's New for these commits.
fn write_whats_new_marker(install_dir: &Path, old_commit: &str, new_commit: &str) {
    if is_commit_hash(old_commit) {
        let range = WhatsNewRange::new(old_commit, new_commit);
        write_json(&install_dir.join(WHATS_NEW_PENDING_FILENAME), &range);
    }
}

fn now_secs() -> u64 {
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    now.map_or(0, |now| now.as_secs())
}

fn remove_dir(dir: &Path) -> std::io::Result<()> {
    match fs::remove_dir_all(dir) {
        Err(err) if err.kind() != std::io::ErrorKind::NotFound => Err(err),
        _ => Ok(()),
    }
}

fn client() -> reqwest::Result<reqwest::Client> {
    reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(STALL_TIMEOUT)
        .user_agent(USER_AGENT)
        .build()
}

fn github_token() -> Option<String> {
    ["GH_TOKEN", "GITHUB_TOKEN"].iter().find_map(|name| {
        let token = std::env::var(name).ok()?;
        Some(token.trim().to_string()).filter(|token| !token.is_empty())
    })
}

/// Asks GitHub's API, with the user's token if there is one that works.
async fn github_get(client: &reqwest::Client, url: &str) -> Result<reqwest::Response> {
    let request = || {
        client
            .get(url)
            .header(ACCEPT, "application/vnd.github+json")
    };
    let mut response = None;
    if let Some(token) = github_token() {
        let request = request().header(AUTHORIZATION, format!("Bearer {token}"));
        response = Some(request.send().await?)
            .filter(|r| ![StatusCode::UNAUTHORIZED, StatusCode::FORBIDDEN].contains(&r.status()));
    }
    let response = match response {
        Some(response) => response,
        None => request().send().await?,
    };
    match response.status() {
        StatusCode::FORBIDDEN | StatusCode::TOO_MANY_REQUESTS => Err(SelfUpdateError::RateLimited),
        _ => successful(response),
    }
}

fn successful(response: reqwest::Response) -> Result<reqwest::Response> {
    if response.status().is_success() {
        Ok(response)
    } else {
        Err(SelfUpdateError::Status(response.status()))
    }
}

async fn fetch_checksum(client: &reqwest::Client, url: &str) -> Result<String> {
    let response = successful(client.get(url).send().await?)?;
    let text = read_body(response, MAX_CHECKSUM_BYTES)
        .await
        .map_err(|err| match err {
            ReadBodyError::TooLarge(_) => SelfUpdateError::NoChecksum,
            ReadBodyError::Network(err) => err.into(),
        })?;
    parse_sha256(&String::from_utf8_lossy(&text)).ok_or(SelfUpdateError::NoChecksum)
}

/// Writes `url` to a file and returns its SHA-256.
async fn download_file(client: &reqwest::Client, url: &str, to: &Path) -> Result<String> {
    let mut response = successful(client.get(url).send().await?)?;
    if response.content_length() > Some(MAX_RELEASE_ARCHIVE_BYTES) {
        return Err(SelfUpdateError::ArchiveTooLarge);
    }
    let mut file = fs::File::create(to)?;
    let mut hasher = Sha256::new();
    let mut size = 0;
    while let Some(chunk) = response.chunk().await? {
        size += chunk.len() as u64;
        if size > MAX_RELEASE_ARCHIVE_BYTES {
            return Err(SelfUpdateError::ArchiveTooLarge);
        }
        hasher.update(&chunk);
        file.write_all(&chunk)?;
    }
    let mut hash = String::with_capacity(64);
    for byte in hasher.finalize() {
        let _ = write!(hash, "{byte:02x}");
    }
    Ok(hash)
}

/// Unpacks `archive` and deletes it. `tar` skips paths that lead out of `to`.
fn unpack(archive: &Path, to: &Path) -> std::io::Result<()> {
    let file = std::io::BufReader::new(fs::File::open(archive)?);
    tar::Archive::new(flate2::read::GzDecoder::new(file)).unpack(to)?;
    fs::remove_file(archive)
}

/// The one folder at the top of the archive.
fn unpacked_folder(pending: &Path) -> Result<PathBuf> {
    let folder = fs::read_dir(pending)?
        .flatten()
        .find(|entry| {
            let is_dir = entry.file_type().is_ok_and(|t| t.is_dir());
            is_dir && entry.file_name().to_string_lossy().starts_with(APP)
        })
        .ok_or_else(|| SelfUpdateError::MissingBinary(format!("{APP} folder")))?
        .path();
    for name in [APP, AGENT] {
        if !folder.join("bin").join(name).is_file() {
            return Err(SelfUpdateError::MissingBinary(name.to_string()));
        }
    }
    Ok(folder)
}

/// Starts a new program once, which fails if this system lacks a library or is too old for it.
async fn try_out(program: &Path, arg: &str) -> Result<()> {
    use std::os::unix::fs::PermissionsExt;
    fs::set_permissions(program, fs::Permissions::from_mode(0o755))?;
    let failed = |reason: String| SelfUpdateError::DoesNotRun {
        program: program
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned(),
        reason,
    };
    let run = tokio::process::Command::new(program)
        .arg(arg)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output();
    let output = tokio::time::timeout(TRIAL_TIMEOUT, run)
        .await
        .map_err(|_| failed("it does not finish".to_string()))?
        .map_err(|err| failed(err.to_string()))?;
    if output.status.success() {
        Ok(())
    } else {
        let stderr = String::from_utf8_lossy(&output.stderr);
        Err(failed(format!("{} ({})", stderr.trim(), output.status)))
    }
}

/// One `(staged_new, target_dest)` pair of [`transactional_move_all`].
#[derive(Clone, Debug)]
struct BinarySwapEntry {
    staged: PathBuf,
    target: PathBuf,
}

/// Moves all files into place, or none. Every target exists at all times, in its old or its new
/// version, also when the power fails.
fn transactional_move_all(entries: &[BinarySwapEntry]) -> Result<()> {
    let backup_of = |target: &Path| target.with_extension("self-update-bak");
    let swap_all = || -> std::io::Result<()> {
        for entry in entries {
            fs::File::open(&entry.staged)?.sync_all()?;
            let backup = backup_of(&entry.target);
            let _ = fs::remove_file(&backup);
            if entry.target.exists() && fs::hard_link(&entry.target, &backup).is_err() {
                fs::copy(&entry.target, &backup)?;
            }
        }
        entries
            .iter()
            .try_for_each(|entry| fs::rename(&entry.staged, &entry.target))
    };
    let done = swap_all();
    for entry in entries {
        let backup = backup_of(&entry.target);
        if done.is_ok() {
            let _ = fs::remove_file(&backup);
        } else if backup.exists() {
            // If the target was not replaced, both are the same file and this only drops a name.
            let _ = fs::rename(&backup, &entry.target);
            let _ = fs::remove_file(&backup);
        }
    }
    done.map_err(|err| SelfUpdateError::SwapFailed(err.to_string()))
}

#[cfg(test)]
#[path = "self_updater_tests.rs"]
mod tests;
