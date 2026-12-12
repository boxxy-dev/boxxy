//! Shared host command execution, integration stamp persistence, and ETag-cached
//! GitHub Releases helpers for user-space Desktop Integrations.

pub(super) use boxxy_asset_updater::github::{
    GitHubReleaseClient, GithubRelease, ReleaseManifest, commits_match, is_hex_sha,
    resolve_checksum_source, shorten_sha,
};
use boxxy_asset_updater::AssetUpdateService;
use boxxy_sys_utils::is_flatpak;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use tokio::process::Command;

/// Returns the shared [`GitHubReleaseClient`] (reusing [`AssetUpdateService`]'s `ETag` & backoff
/// state when active, or a standalone config-scoped client otherwise).
pub(super) fn shared_github_client() -> GitHubReleaseClient {
    static FALLBACK: LazyLock<GitHubReleaseClient> = LazyLock::new(GitHubReleaseClient::default);
    AssetUpdateService::try_global()
        .map_or_else(|| FALLBACK.clone(), |svc| svc.github_client().clone())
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

pub(super) fn is_wayland_session() -> bool {
    if std::env::var("XDG_SESSION_TYPE")
        .is_ok_and(|v| v.trim().eq_ignore_ascii_case("wayland"))
    {
        return true;
    }
    std::env::var_os("WAYLAND_DISPLAY").is_some()
}

pub(super) fn build_github_details_url(
    repo_owner: &str,
    repo_name: &str,
    local_commit: Option<&str>,
    remote_commit: &str,
) -> String {
    if let Some(local_sha) = local_commit.filter(|s| is_hex_sha(s))
        && is_hex_sha(remote_commit)
    {
        format!(
            "https://github.com/{repo_owner}/{repo_name}/compare/{}...{}",
            shorten_sha(local_sha),
            shorten_sha(remote_commit)
        )
    } else {
        format!("https://github.com/{repo_owner}/{repo_name}/releases/tag/nightly")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_github_compare_url_when_both_commits_are_valid_shas() {
        assert_eq!(
            build_github_details_url("boxxy-dev", "gnome-mcp-server", Some("a1b2c3d"), "e4f5a6b"),
            "https://github.com/boxxy-dev/gnome-mcp-server/compare/a1b2c3d...e4f5a6b"
        );
        assert_eq!(
            build_github_details_url("boxxy-dev", "gnome-mcp-server", None, "e4f5a6b"),
            "https://github.com/boxxy-dev/gnome-mcp-server/releases/tag/nightly"
        );
    }
}
