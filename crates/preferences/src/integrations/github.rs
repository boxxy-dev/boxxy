use boxxy_sys_utils::is_flatpak;
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;
use tokio::process::Command;

pub(super) const GITHUB_API_BASE: &str = "https://api.github.com";
pub(super) const USER_AGENT_VALUE: &str = concat!("boxxy-terminal/", env!("CARGO_PKG_VERSION"));

pub(super) const API_TIMEOUT: Duration = Duration::from_secs(15);
pub(super) const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(120);
pub(super) const MAX_SUMS_BYTES: usize = 64 * 1024;

pub(super) fn http_client() -> &'static reqwest::Client {
    static CLIENT: LazyLock<reqwest::Client> = LazyLock::new(|| {
        reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(10))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new())
    });
    &CLIENT
}

#[derive(Debug, Deserialize)]
pub(super) struct GithubAsset {
    pub name: String,
    pub url: String,
    pub browser_download_url: Option<String>,
    pub digest: Option<String>,
}

#[derive(Debug, Deserialize)]
pub(super) struct GithubRelease {
    pub tag_name: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub target_commitish: Option<String>,
    pub created_at: String,
    pub published_at: Option<String>,
    pub assets: Vec<GithubAsset>,
}

#[derive(Debug, Deserialize)]
struct GithubCommitRef {
    sha: String,
}

pub(super) fn is_hex_sha(raw: &str) -> bool {
    let trimmed = raw.trim();
    (7..=40).contains(&trimmed.len()) && trimmed.chars().all(|c| c.is_ascii_hexdigit())
}

pub(super) fn shorten_sha(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.len() > 7 && is_hex_sha(trimmed) {
        trimmed[..7].to_ascii_lowercase()
    } else {
        trimmed.to_ascii_lowercase()
    }
}

pub(super) fn commits_match(a: &str, b: &str) -> bool {
    let a = a.trim();
    let b = b.trim();
    if !is_hex_sha(a) || !is_hex_sha(b) {
        return false;
    }
    let al = a.to_ascii_lowercase();
    let bl = b.to_ascii_lowercase();
    al.starts_with(&bl) || bl.starts_with(&al)
}

pub(super) fn stamp_path(file_name: &str) -> PathBuf {
    boxxy_sys_utils::get_config_dir()
        .join("integrations")
        .join(file_name)
}

pub(super) fn load_json_stamp<T: for<'de> Deserialize<'de>>(file_name: &str) -> Option<T> {
    let raw = fs::read_to_string(stamp_path(file_name)).ok()?;
    serde_json::from_str(&raw).ok()
}

pub(super) fn save_json_stamp<T: Serialize>(file_name: &str, stamp: &T) {
    let path = stamp_path(file_name);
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

pub(super) fn build_host_command(bin: &Path, args: &[&str]) -> Command {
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

pub(super) fn github_token_from_env() -> Option<String> {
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

pub(super) async fn github_api_get(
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

pub(super) fn extract_commit_from_release_title(title: &str) -> Option<String> {
    // Matches `Nightly (2026-12-02 - abc1234)` produced by `.github/workflows/nightly.yml`.
    let inside = title.rsplit_once('-')?.1.trim_end_matches(')').trim();
    is_hex_sha(inside).then(|| shorten_sha(inside))
}

pub(super) fn extract_commit_from_release_body(body: &str) -> Option<String> {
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

pub(super) async fn fetch_nightly_release(
    api_base: &str,
    repo_owner: &str,
    repo_name: &str,
) -> Result<GithubRelease, String> {
    let url = format!(
        "{}/repos/{repo_owner}/{repo_name}/releases/tags/nightly",
        api_base.trim_end_matches('/')
    );
    let resp = github_api_get(&url, "application/vnd.github+json", API_TIMEOUT).await?;
    if resp.status() == reqwest::StatusCode::NOT_FOUND {
        return Err(format!(
            "No nightly release found on GitHub for {repo_owner}/{repo_name}"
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

    resp.json::<GithubRelease>()
        .await
        .map_err(|e| format!("Invalid GitHub release payload: {e}"))
}

pub(super) async fn resolve_release_commit(
    api_base: &str,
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

pub(super) fn resolve_checksum_source(
    release: &GithubRelease,
    asset: &GithubAsset,
) -> Option<String> {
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

pub(super) fn parse_expected_sha256(raw_source: &str, asset_name: &str) -> Result<String, String> {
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

pub(super) async fn download_to_path_bounded(
    url: &str,
    dest: &Path,
    max_bytes: u64,
) -> Result<(), String> {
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

pub(super) async fn verify_archive_checksum(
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extracts_commit_from_release_title_and_body() {
        assert_eq!(
            extract_commit_from_release_title("Nightly (2026-12-02 - e4f5a6b)").as_deref(),
            Some("e4f5a6b")
        );
        let body = "Automated nightly build.\n\n- **Commit:** `63ef57b` — ci: add workflow\n";
        assert_eq!(
            extract_commit_from_release_body(body).as_deref(),
            Some("63ef57b")
        );
    }

    #[test]
    fn parses_sums_file_and_github_digest_and_rejects_mismatch() {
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
}
