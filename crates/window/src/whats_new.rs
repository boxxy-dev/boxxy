//! Data behind the **What's New** dialog:
//! - commit ranges: the `.whats_new_pending` marker, a `last_seen_commit` transition,
//!   `BOXXY_SIMULATE_UPDATE="a..b"`, and the range viewed last
//! - the GitHub `/compare/{from}...{to}` client, which skips code patches
//! - the cached summary, so that reopening the dialog needs no network
//! - the prompts for **Read What's New** and **Ask Another AI**

#![forbid(unsafe_code)]

use std::collections::HashSet;
use std::fmt::Write as _;
use std::path::Path;
use std::time::Duration;

use crate::self_updater::install_dir;
use boxxy_assets::image::{ThumbnailSpec, generate_thumbnail};
use boxxy_viewer::cache::CachedThumbnail;
use rune::Pixels;
use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Written to the install directory by the self-updater, also by that of the GTK version.
pub const WHATS_NEW_PENDING_FILENAME: &str = ".whats_new_pending";
/// The range on show when the dialog was last used.
const LAST_RANGE_FILENAME: &str = "whats_new_last.json";
/// The commit of the build that ran last.
const LAST_SEEN_FILENAME: &str = "last_seen_commit";
const CACHE_FILENAME: &str = "whats_new_cache.json";

pub(crate) const GITHUB_API: &str = "https://api.github.com";
/// The public repository that releases are built from.
pub(crate) const REPO: &str = "boxxy-dev/boxxy";
const REPO_OWNER: &str = "boxxy-dev";
pub(crate) const USER_AGENT: &str = concat!("boxxy-terminal/", env!("CARGO_PKG_VERSION"));

/// The most commits that a range may reach back, and that the dialog lists.
pub const MAX_WHATS_NEW_COMMITS: usize = 100;
/// The most commits that go into a prompt.
const MAX_PROMPT_COMMITS: usize = 50;
/// Contributors whose pictures are fetched.
const MAX_AVATARS: usize = 3;
const MAX_AVATAR_BYTES: usize = 256 * 1024;

/// The commits between two revisions.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct WhatsNewRange {
    #[serde(rename = "from_commit")]
    pub from: String,
    #[serde(rename = "to_commit")]
    pub to: String,
}

impl WhatsNewRange {
    #[must_use]
    pub fn new(from: &str, to: &str) -> Self {
        Self {
            from: sanitize_commit_ref(from).0,
            to: sanitize_commit_ref(to).0,
        }
    }

    /// The latest commits of the repository.
    #[must_use]
    pub fn latest() -> Self {
        Self::new("HEAD~5", "HEAD")
    }

    #[must_use]
    pub fn is_valid(&self) -> bool {
        !self.from.is_empty() && !self.to.is_empty()
    }

    /// Whether the range always means the same commits, unlike one that ends at a branch.
    #[must_use]
    pub fn is_fixed(&self) -> bool {
        let is_hash = |r: &str| {
            let base = r.split(['~', '^']).next().unwrap_or(r);
            is_commit_hash(base)
        };
        is_hash(&self.from) && is_hash(&self.to)
    }

    #[must_use]
    pub fn label(&self) -> String {
        format!("{} → {}", self.from, self.to)
    }

    #[must_use]
    pub fn compare_url(&self) -> String {
        format!(
            "https://github.com/{REPO}/compare/{}...{}",
            self.from, self.to
        )
    }
}

#[must_use]
pub(crate) fn commit_url(sha: &str) -> String {
    format!("https://github.com/{REPO}/commit/{sha}")
}

#[must_use]
pub(crate) fn contributors_url() -> String {
    format!("https://github.com/{REPO}/graphs/contributors")
}

#[must_use]
pub(crate) fn sponsor_url() -> String {
    format!("https://github.com/sponsors/{REPO_OWNER}")
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct CommitEntry {
    pub short_sha: String,
    pub message: String,
    #[serde(default)]
    pub author: Option<String>,
    #[serde(default)]
    pub date: Option<String>,
}

impl CommitEntry {
    /// The first line of the message.
    #[must_use]
    pub fn title(&self) -> &str {
        self.message.lines().next().unwrap_or_default().trim()
    }

    /// The message without its first line.
    #[must_use]
    pub fn body(&self) -> &str {
        self.message
            .split_once('\n')
            .map_or("", |(_, rest)| rest.trim())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ContributorInfo {
    pub login: String,
    pub avatar_url: Option<String>,
}

/// What a range changed. Commits are listed oldest first.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangelogSummary {
    pub from_commit: String,
    pub to_commit: String,
    pub total_commits: usize,
    pub files_changed: usize,
    pub additions: usize,
    pub deletions: usize,
    pub commits: Vec<CommitEntry>,
    #[serde(default)]
    pub contributors: Vec<ContributorInfo>,
}

pub(crate) fn is_commit_hash(sha: &str) -> bool {
    sha.len() >= 7 && sha.bytes().all(|b| b.is_ascii_hexdigit())
}

pub(crate) fn shorten_sha(sha: &str) -> &str {
    let sha = sha.trim();
    if sha.len() > 7 && sha.bytes().all(|b| b.is_ascii_hexdigit()) {
        &sha[..7]
    } else {
        sha
    }
}

/// Makes a typed revision safe to put into a URL, shortens hashes, and limits `~N` to
/// [`MAX_WHATS_NEW_COMMITS`]. Also returns whether `~N` was limited.
#[must_use]
pub fn sanitize_commit_ref(raw: &str) -> (String, bool) {
    let mut allowed = String::with_capacity(raw.len());
    for c in raw.chars() {
        // Two dots would end the revision.
        if c.is_ascii_alphanumeric()
            || matches!(c, '-' | '_' | '/' | '~' | '^')
            || (c == '.' && !allowed.ends_with('.'))
        {
            allowed.push(c);
        }
    }
    let cleaned = allowed
        .split('/')
        .map(|part| part.trim_matches('.'))
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join("/");

    if let Some((base, depth)) = cleaned.rsplit_once('~')
        && !base.is_empty()
        && !depth.is_empty()
        && depth.bytes().all(|b| b.is_ascii_digit())
    {
        let wanted = depth.parse().unwrap_or(usize::MAX);
        let depth = wanted.min(MAX_WHATS_NEW_COMMITS);
        return (format!("{}~{depth}", shorten_sha(base)), depth < wanted);
    }
    (shorten_sha(&cleaned).to_string(), false)
}

/// Parses `from..to` or `from...to`.
#[must_use]
pub fn parse_simulate_update_range(raw: &str) -> Option<WhatsNewRange> {
    let raw = raw.trim();
    let (from, to) = raw.split_once("...").or_else(|| raw.split_once(".."))?;
    Some(WhatsNewRange::new(from, to)).filter(WhatsNewRange::is_valid)
}

fn simulated_range() -> Option<WhatsNewRange> {
    parse_simulate_update_range(&boxxy_sys_utils::env::simulate_update_raw()?)
}

/// Whether Boxxy was started with this config directory before. [`take_pending_range`] notes that it
/// was, so ask first. Dev instances leave no note.
#[must_use]
pub fn has_run_before(config_dir: &Path) -> bool {
    config_dir.join(LAST_SEEN_FILENAME).exists()
}

/// The commits that an update has brought since the last start. Every update is returned once.
#[must_use]
pub fn take_pending_range(config_dir: &Path, running_commit: &str) -> Option<WhatsNewRange> {
    simulated_range().or_else(|| {
        // Every build of a developer would be an update.
        (!boxxy_sys_utils::is_dev_instance())
            .then(|| take_update_in(config_dir, &install_dir()?, running_commit))
            .flatten()
    })
}

/// An update is known by the marker of the self-updater, or, when a package manager made it, by
/// a commit other than that of the last start.
pub(crate) fn take_update_in(
    config_dir: &Path,
    install_dir: &Path,
    running_commit: &str,
) -> Option<WhatsNewRange> {
    let marker_path = install_dir.join(WHATS_NEW_PENDING_FILENAME);
    let marked = read_json::<WhatsNewRange>(&marker_path);
    let _ = std::fs::remove_file(&marker_path);
    let running = Some(shorten_sha(running_commit)).filter(|sha| is_commit_hash(sha));
    let seen_path = config_dir.join(LAST_SEEN_FILENAME);
    let seen = std::fs::read_to_string(&seen_path)
        .ok()
        .map(|sha| shorten_sha(&sha).to_string());
    if let Some(running) = running
        && seen.as_deref() != Some(running)
        && let Err(err) = std::fs::write(&seen_path, running)
    {
        log::warn!("Failed to write {}: {err}", seen_path.display());
    }

    let marked = marked.map(|m| WhatsNewRange::new(&m.from, &m.to));
    let range = match marked.filter(WhatsNewRange::is_valid) {
        // The updater may only know the name of a release.
        Some(range) if !is_commit_hash(&range.to) => {
            WhatsNewRange::new(&range.from, running.unwrap_or(&range.to))
        }
        Some(range) => range,
        None => {
            let last_range = || read_json::<WhatsNewRange>(&config_dir.join(LAST_RANGE_FILENAME));
            let seen = seen.or_else(|| Some(last_range()?.to))?;
            WhatsNewRange::new(Some(&seen).filter(|sha| is_commit_hash(sha))?, running?)
        }
    };
    if !range.is_valid() || range.from == range.to {
        return None;
    }
    write_json(&config_dir.join(LAST_RANGE_FILENAME), &range);
    Some(range)
}

fn read_json<T: for<'de> Deserialize<'de>>(path: &Path) -> Option<T> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}

pub(crate) fn write_json(path: &Path, value: &impl Serialize) {
    let tmp = path.with_extension(format!("tmp.{}", std::process::id()));
    let written = serde_json::to_vec(value)
        .map_err(std::io::Error::other)
        .and_then(|json| std::fs::write(&tmp, json))
        .and_then(|()| std::fs::rename(&tmp, path));
    if let Err(err) = written {
        log::warn!("Failed to write {}: {err}", path.display());
    }
}

/// The range to open the dialog with: the last one, or else the commits before `running_commit`.
#[must_use]
pub fn load_last_range(config_dir: &Path, running_commit: &str) -> WhatsNewRange {
    simulated_range()
        .or_else(|| {
            read_json::<WhatsNewRange>(&config_dir.join(LAST_RANGE_FILENAME))
                .map(|last| WhatsNewRange::new(&last.from, &last.to))
                .filter(WhatsNewRange::is_valid)
        })
        .unwrap_or_else(|| {
            let range = WhatsNewRange::new(&format!("{running_commit}~5"), running_commit);
            if range.is_fixed() {
                range
            } else {
                WhatsNewRange::latest()
            }
        })
}

/// The summary seen last, if it is of `range`.
#[must_use]
pub fn load_cached_summary(config_dir: &Path, range: &WhatsNewRange) -> Option<ChangelogSummary> {
    read_json::<ChangelogSummary>(&config_dir.join(CACHE_FILENAME))
        .filter(|s| s.from_commit == range.from && s.to_commit == range.to && !s.commits.is_empty())
}

/// Keeps `summary` for the next time the dialog opens.
pub fn save_last_summary(config_dir: &Path, range: &WhatsNewRange, summary: &ChangelogSummary) {
    write_json(&config_dir.join(LAST_RANGE_FILENAME), range);
    write_json(&config_dir.join(CACHE_FILENAME), summary);
}

#[derive(Deserialize)]
struct ComparePayload {
    #[serde(default)]
    total_commits: usize,
    #[serde(default)]
    commits: Vec<CompareCommit>,
    #[serde(default)]
    files: Vec<CompareFile>,
}

#[derive(Deserialize)]
struct CompareCommit {
    sha: String,
    commit: GitCommit,
    author: Option<GithubUser>,
}

#[derive(Deserialize)]
struct GitCommit {
    message: String,
    author: Option<GitAuthor>,
}

#[derive(Deserialize)]
struct GitAuthor {
    #[serde(default)]
    name: String,
    date: Option<String>,
}

#[derive(Deserialize)]
struct GithubUser {
    #[serde(default)]
    login: String,
    avatar_url: Option<String>,
}

/// The `patch` field is left out, so no code is kept in memory.
#[derive(Deserialize)]
struct CompareFile {
    #[serde(default)]
    additions: usize,
    #[serde(default)]
    deletions: usize,
}

impl CompareCommit {
    fn author(&self) -> Option<ContributorInfo> {
        let user = self.author.as_ref().map(|u| (&u.login, &u.avatar_url));
        let git = self.commit.author.as_ref().map(|a| (&a.name, &None));
        [user, git]
            .into_iter()
            .flatten()
            .find(|(name, _)| !name.trim().is_empty())
            .map(|(name, avatar_url)| ContributorInfo {
                login: name.trim().to_string(),
                avatar_url: avatar_url.clone(),
            })
    }
}

/// Reads a response of GitHub's compare API.
///
/// # Errors
/// Returns an error when `json` is not such a response.
pub fn parse_compare_payload(
    range: &WhatsNewRange,
    json: &[u8],
) -> Result<ChangelogSummary, serde_json::Error> {
    let payload: ComparePayload = serde_json::from_slice(json)?;
    let mut seen = HashSet::new();
    let contributors = payload
        .commits
        .iter()
        .rev()
        .filter_map(CompareCommit::author)
        .filter(|c| seen.insert(c.login.to_lowercase()))
        .collect();
    let skip = payload.commits.len().saturating_sub(MAX_WHATS_NEW_COMMITS);
    let total_commits = payload.total_commits.max(payload.commits.len());
    let commits = payload.commits.into_iter().skip(skip).map(|c| CommitEntry {
        author: c.author().map(|a| a.login),
        short_sha: shorten_sha(&c.sha).to_string(),
        message: c.commit.message.trim().to_string(),
        date: c.commit.author.and_then(|a| a.date),
    });
    Ok(ChangelogSummary {
        from_commit: range.from.clone(),
        to_commit: range.to.clone(),
        total_commits,
        files_changed: payload.files.len(),
        additions: payload.files.iter().map(|f| f.additions).sum(),
        deletions: payload.files.iter().map(|f| f.deletions).sum(),
        commits: commits.collect(),
        contributors,
    })
}

#[derive(Debug, Error)]
pub enum CompareError {
    #[error(transparent)]
    Network(#[from] reqwest::Error),
    #[error(transparent)]
    Parse(#[from] serde_json::Error),
    /// The repository does not have one of the commits.
    #[error("unknown commit")]
    UnknownCommit,
    #[error("GitHub's hourly limit is used up")]
    RateLimited,
    #[error("GitHub answered with {0}")]
    Status(reqwest::StatusCode),
}

/// Fetches what `range` changed from GitHub.
///
/// # Errors
/// Returns an error when GitHub cannot be reached or does not know the range.
pub async fn fetch_changelog_summary(
    range: &WhatsNewRange,
) -> Result<ChangelogSummary, CompareError> {
    let url = format!(
        "{GITHUB_API}/repos/{REPO}/compare/{}...{}",
        range.from, range.to
    );
    let client = reqwest::Client::builder()
        .timeout(Duration::from_secs(12))
        .user_agent(USER_AGENT)
        .build()?;
    let response = client
        .get(&url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await?;
    match response.status().as_u16() {
        200 => Ok(parse_compare_payload(range, &response.bytes().await?)?),
        404 => Err(CompareError::UnknownCommit),
        403 | 429 => Err(CompareError::RateLimited),
        _ => Err(CompareError::Status(response.status())),
    }
}

async fn fetch_avatar(client: &reqwest::Client, url: &str) -> Option<Pixels> {
    let mut url = reqwest::Url::parse(url)
        .ok()
        .filter(|u| u.scheme() == "https")?;
    url.query_pairs_mut().append_pair("s", "64");
    let response = client.get(url).send().await.ok()?;
    if !response.status().is_success() {
        return None;
    }
    let bytes = response.bytes().await.ok()?;
    if bytes.len() > MAX_AVATAR_BYTES {
        return None;
    }
    let thumb = generate_thumbnail(&bytes, ThumbnailSpec::new(64, 64)).ok()?;
    Some(CachedThumbnail::from(thumb).pixels)
}

/// Fetches the pictures of the first contributors, by login.
pub async fn fetch_contributor_avatars(contributors: &[ContributorInfo]) -> Vec<(String, Pixels)> {
    let Ok(client) = reqwest::Client::builder()
        .timeout(Duration::from_secs(4))
        .user_agent(USER_AGENT)
        .build()
    else {
        return Vec::new();
    };
    let mut avatars = Vec::new();
    for contributor in contributors.iter().take(MAX_AVATARS) {
        if let Some(url) = &contributor.avatar_url
            && let Some(pixels) = fetch_avatar(&client, url).await
        {
            avatars.push((contributor.login.clone(), pixels));
        }
    }
    avatars
}

/// The prompt for **Read What's New**. The engine shows only the part before the
/// `--- UPDATE CHANGELOG CONTEXT ---` marker in the conversation.
#[must_use]
pub fn build_claw_prompt(range: &WhatsNewRange, summary: Option<&ChangelogSummary>) -> String {
    let (from, to) = (&range.from, &range.to);
    let mut out = format!(
        "Read me what's new in Boxxy Terminal from commit `{from}` to `{to}`!\n\n\
         --- UPDATE CHANGELOG CONTEXT ---\n\
         Boxxy Terminal was just updated! Summarize what changed for the user in a clear, \
         friendly, and exciting way based ONLY on the commit messages and line statistics below.\n\
         CRITICAL RULES:\n\
         - Do NOT call any tools (`http_fetch`, `web_search`, `file_read`, or shell commands) and do NOT read any source code.\n\
         - Highlight the practical benefits and improvements for the user.\n\
         - Include a fun fact at the end about the update statistics (how many lines of code were added/removed across how many files and commits).\n\n"
    );
    let Some(s) = summary.filter(|s| !s.commits.is_empty()) else {
        let url = range.compare_url();
        let _ = write!(
            out,
            "Compare URL: {url}\n\
             (Commit metadata could not be pre-fetched; let the user know Boxxy updated from `{from}` to `{to}` and share the compare link above.)"
        );
        return out;
    };
    let _ = write!(
        out,
        "### Update Statistics (`{from}` -> `{to}`)\n\
         - Commits: {}\n\
         - Files changed: {}\n\
         - Lines added: +{}\n\
         - Lines deleted: -{}\n\
         - Total lines touched: {}\n\n\
         ### Commit Messages\n",
        s.total_commits,
        s.files_changed,
        s.additions,
        s.deletions,
        s.additions + s.deletions
    );
    for c in s.commits.iter().rev().take(MAX_PROMPT_COMMITS) {
        let message = c.message.replace('\n', "\n  ");
        let _ = writeln!(out, "- `{}`: {message}", c.short_sha);
    }
    out
}

/// The prompt that **Ask Another AI** puts on the clipboard.
#[must_use]
pub fn build_clipboard_prompt(range: &WhatsNewRange, summary: Option<&ChangelogSummary>) -> String {
    let mut out = format!(
        "Read me what's new in Boxxy Terminal from commit {} to {} and give me a user-friendly overview of the changes, plus a fun fact about how many lines of code changed!\n\nGitHub Compare: {}",
        range.from,
        range.to,
        range.compare_url()
    );
    if let Some(s) = summary.filter(|s| !s.commits.is_empty()) {
        let _ = write!(
            out,
            "\n\nStats: {} commits, {} files changed, +{} lines added, -{} lines removed ({} total lines touched)\n\nCommits:\n",
            s.total_commits,
            s.files_changed,
            s.additions,
            s.deletions,
            s.additions + s.deletions
        );
        for c in s.commits.iter().rev().take(MAX_PROMPT_COMMITS) {
            let _ = writeln!(out, "- [{}] {}", c.short_sha, c.title());
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMPARE: &str = r#"{
        "total_commits": 2,
        "commits": [
            {
                "sha": "b111111222222333333444444555555666666777",
                "commit": {
                    "message": "feat(claw): add side questions\n\nAsk while it is thinking.",
                    "author": {"name": "Alice", "date": "2026-12-01T10:00:00Z"}
                },
                "author": {"login": "alice", "avatar_url": "https://example.com/alice.png"}
            },
            {
                "sha": "c222222333333444444555555666666777777888",
                "commit": {"message": "fix(vte): faster scrolling", "author": {"name": "Bob"}},
                "author": null
            }
        ],
        "files": [
            {"additions": 120, "deletions": 15, "patch": "+secret code"},
            {"additions": 45, "deletions": 30}
        ]
    }"#;

    #[test]
    fn compare_payload_becomes_a_summary_and_prompts() {
        let range = WhatsNewRange::new("a0000001111", "c222222");
        let s = parse_compare_payload(&range, COMPARE.as_bytes()).expect("payload");
        assert_eq!((s.total_commits, s.files_changed), (2, 2));
        assert_eq!((s.additions, s.deletions), (165, 45));
        assert_eq!(s.commits[0].short_sha, "b111111");
        assert_eq!(s.commits[0].title(), "feat(claw): add side questions");
        assert_eq!(s.commits[0].body(), "Ask while it is thinking.");
        assert_eq!(s.commits[1].body(), "");
        let logins: Vec<_> = s.contributors.iter().map(|c| c.login.as_str()).collect();
        assert_eq!(logins, ["Bob", "alice"]);

        let claw = build_claw_prompt(&range, Some(&s));
        let marker = "\n\n--- UPDATE CHANGELOG CONTEXT ---";
        let shown = claw.split(marker).next().expect("shown part");
        assert_eq!(
            shown,
            "Read me what's new in Boxxy Terminal from commit `a000000` to `c222222`!"
        );
        assert!(claw.contains("+165") && claw.contains("Ask while it is thinking."));

        let copied = build_clipboard_prompt(&range, Some(&s));
        assert!(copied.contains("https://github.com/boxxy-dev/boxxy/compare/a000000...c222222"));
        assert!(copied.contains("+165 lines added, -45 lines removed"));
        assert!(!claw.contains("secret code") && !copied.contains("secret code"));
        assert!(build_claw_prompt(&range, None).contains("Compare URL"));
    }

    #[test]
    fn typed_revisions_are_made_safe() {
        for (raw, expected) in [
            ("HEAD~1300", ("HEAD~100", true)),
            ("HEAD~25", ("HEAD~25", false)),
            ("a1b2c3d4e5f6~3", ("a1b2c3d~3", false)),
            ("main?per_page=1#frag", ("mainper_page1frag", false)),
            ("../../etc/passwd", ("etc/passwd", false)),
            ("release/1.2...x", ("release/1.2.x", false)),
            (" ", ("", false)),
        ] {
            assert_eq!(
                sanitize_commit_ref(raw),
                (expected.0.to_string(), expected.1)
            );
        }
        assert_eq!(
            parse_simulate_update_range("abcdef1...fedcba9"),
            Some(WhatsNewRange::new("abcdef1", "fedcba9"))
        );
        assert_eq!(parse_simulate_update_range("abcdef1.."), None);
        assert!(WhatsNewRange::new("abcdef1~5", "abcdef1").is_fixed());
        assert!(!WhatsNewRange::latest().is_fixed());
    }

    #[test]
    fn last_summary_is_kept_for_its_range() {
        let dir = tempfile::tempdir().expect("dir");
        let first = load_last_range(dir.path(), "abcdef1234");
        assert_eq!(first, WhatsNewRange::new("abcdef1~5", "abcdef1"));
        assert_eq!(
            load_last_range(dir.path(), "unknown"),
            WhatsNewRange::latest()
        );

        let range = WhatsNewRange::new("a000000", "c222222");
        let summary = parse_compare_payload(&range, COMPARE.as_bytes()).expect("payload");
        save_last_summary(dir.path(), &range, &summary);
        assert_eq!(load_last_range(dir.path(), "abcdef1234"), range);
        assert_eq!(load_cached_summary(dir.path(), &range), Some(summary));
        assert_eq!(load_cached_summary(dir.path(), &first), None);
    }
}
