//! Domain types, `SemVer` helpers, and snapshot models for unified asset updates.

use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::fmt;
use std::path::PathBuf;
use thiserror::Error;

/// Stable unique identifier for an installed asset across providers, e.g.
/// `AssetKey::new("store.characters", "alpha-mentor")` or
/// `AssetKey::new("integration.gnome-mcp-server", "gnome-mcp-server")`.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub struct AssetKey {
    pub provider_id: String,
    pub item_id: String,
}

impl AssetKey {
    #[must_use]
    pub fn new(provider_id: impl Into<String>, item_id: impl Into<String>) -> Self {
        Self {
            provider_id: provider_id.into(),
            item_id: item_id.into(),
        }
    }

    /// Canonical persistence key (`"provider_id::item_id"`) used in `asset_updates_state.json`.
    #[must_use]
    pub fn storage_key(&self) -> String {
        format!("{}::{}", self.provider_id, self.item_id)
    }
}

impl fmt::Display for AssetKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}:{}", self.provider_id, self.item_id)
    }
}

/// Visual grouping category for [`AvailableAssetUpdate`] rows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssetCategory {
    StoreCharacters,
    StoreThemes,
    StoreSkills,
    StoreShaders,
    DesktopIntegrations,
    Plugins,
}

impl AssetCategory {
    pub const ALL: &[Self] = &[
        Self::StoreCharacters,
        Self::StoreThemes,
        Self::StoreSkills,
        Self::StoreShaders,
        Self::DesktopIntegrations,
        Self::Plugins,
    ];

    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::StoreCharacters => "Store Characters",
            Self::StoreThemes => "Store Themes",
            Self::StoreSkills => "Store Skills",
            Self::StoreShaders => "Store Shaders",
            Self::DesktopIntegrations => "Desktop Integrations",
            Self::Plugins => "Plugins and Add-ons",
        }
    }

    #[must_use]
    pub const fn default_icon_name(self) -> &'static str {
        match self {
            Self::StoreCharacters => "boxxy-boxxyclaw-symbolic",
            Self::StoreThemes | Self::StoreShaders => "boxxy-appearance-symbolic",
            Self::StoreSkills => "boxxy-brain-symbolic",
            Self::DesktopIntegrations | Self::Plugins => "boxxy-build-circle-symbolic",
        }
    }
}

/// Icon representation for an asset row in the update dialog (completely GTK-free).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssetIcon {
    /// Local image file on disk (e.g. `<characters_dir>/<slug>/AVATAR.png`).
    LocalFile(PathBuf),
    /// Bundled or system symbolic icon name.
    Symbolic(&'static str),
}

/// Navigation target when the user clicks `"Manage"` on an update row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ManualManageTarget {
    BoxxyStoreCharacters { slug: String },
    BoxxyStoreThemes { slug: String },
    BoxxyStoreSkills { slug: String },
    PreferencesPage { page_id: String },
    ExternalUrl { url: String },
}

/// Post-install advisory surfaced by [`AssetUpdateProvider::apply_update`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PostUpdateAction {
    None,
    /// Shown as a calm, deduplicated inline banner when a GNOME Shell extension changed on Wayland.
    WaylandReloginRecommended {
        reason: String,
    },
}

/// Summary returned after applying a single update.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplyOutcome {
    pub installed_version: String,
    pub post_action: PostUpdateAction,
}

/// Single actionable update discovered by an [`AssetUpdateProvider`].
#[derive(Debug, Clone)]
pub struct AvailableAssetUpdate {
    pub key: AssetKey,
    pub category: AssetCategory,
    pub display_name: String,
    pub icon: AssetIcon,
    /// Human-readable installed version or commit (e.g. `"1.0.0"` or `"nightly+a1b2c3d"`).
    pub current_version: String,
    /// Human-readable target version or commit (e.g. `"1.1.0"` or `"nightly+e4f5a6b"`).
    pub target_version: String,
    /// Canonical revision token used for toast dismissal & deduplication (`package_sha256` or commit SHA).
    pub target_revision_id: String,
    /// Concise summary of what changed (e.g. `"Persona and artwork updated"` or commit subject).
    pub change_summary: Option<String>,
    /// Optional URL to inspect full release notes, diff, or Store listing.
    pub details_url: Option<String>,
    /// Optional compressed download size in bytes.
    pub download_size_bytes: Option<u64>,
    /// True when the user hand-edited local package files (e.g. `CHARACTER.toml`).
    /// Batch updates leave these unchecked by default with a clear warning badge.
    pub has_local_modifications: bool,
    /// Deep-link destination for manual inspection/management.
    pub manage_target: ManualManageTarget,
    /// Opaque provider-specific metadata so `apply_update` avoids a second metadata round-trip.
    pub provider_payload: serde_json::Value,
}

/// Immutable snapshot of currently available asset updates.
#[derive(Debug, Clone, Default)]
pub struct UpdateSnapshot {
    /// All currently available updates across registered providers (always shown when the dialog opens).
    pub available: Vec<AvailableAssetUpdate>,
    /// Subset of `available` keys whose `(key, target_revision_id)` has NOT been dismissed/acknowledged.
    pub unacknowledged_keys: HashSet<AssetKey>,
    /// True if at least one check cycle has completed in this process.
    pub has_completed_check: bool,
}

impl UpdateSnapshot {
    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.available.is_empty()
    }

    /// Yields only the updates that have not yet been dismissed or acknowledged for toast notifications.
    pub fn unacknowledged_updates(&self) -> impl Iterator<Item = &AvailableAssetUpdate> {
        self.available
            .iter()
            .filter(|u| self.unacknowledged_keys.contains(&u.key))
    }

    #[must_use]
    pub fn unacknowledged_count(&self) -> usize {
        self.available
            .iter()
            .filter(|u| self.unacknowledged_keys.contains(&u.key))
            .count()
    }

    /// Deterministic fingerprint of unacknowledged `(key, target_revision_id)` pairs for toast deduplication.
    /// Returns `None` when zero unacknowledged updates exist.
    #[must_use]
    pub fn unacknowledged_toast_fingerprint(&self) -> Option<String> {
        let mut parts: Vec<String> = self
            .unacknowledged_updates()
            .map(|u| format!("{}@{}", u.key.storage_key(), u.target_revision_id))
            .collect();
        if parts.is_empty() {
            return None;
        }
        parts.sort();
        Some(parts.join("|"))
    }
}

/// Errors returned by [`AssetUpdateProvider`] check and apply operations.
#[derive(Debug, Clone, Error)]
pub enum UpdateError {
    #[error("Network error: {0}")]
    Network(String),
    #[error("GitHub API rate limit reached — please wait a few minutes and try again")]
    RateLimited,
    #[error("Verification failed: {0}")]
    Verification(String),
    #[error("Installation failed: {0}")]
    Install(String),
    #[error("Update for {0} is already in progress")]
    AlreadyInFlight(String),
    #[error("Update target {0} is no longer pending")]
    NotFound(String),
}

/// Parses a `major.minor.patch` version string (ignoring leading `v` or `-pre`/`+build` suffixes).
#[must_use]
pub fn parse_semver_triplet(raw: &str) -> Option<(u32, u32, u32)> {
    let trimmed = raw.trim();
    let without_v = trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed);
    let core = without_v.split(['-', '+']).next()?;
    let mut parts = core.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    parts.next().is_none().then_some((major, minor, patch))
}

/// Returns `true` if `app_version` satisfies an optional `min_required` `SemVer` floor.
#[must_use]
pub fn satisfies_min_version(app_version: &str, min_required: Option<&str>) -> bool {
    let Some(req_raw) = min_required.map(str::trim).filter(|s| !s.is_empty()) else {
        return true;
    };
    let Some(req) = parse_semver_triplet(req_raw) else {
        return false;
    };
    let Some(cur) = parse_semver_triplet(app_version) else {
        return true;
    };
    cur >= req
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn semver_helper_validates_min_boxxy_version() {
        assert!(satisfies_min_version("1.0.0", None));
        assert!(satisfies_min_version("1.0.0", Some("")));
        assert!(satisfies_min_version("1.0.0", Some("1.0.0")));
        assert!(satisfies_min_version("1.2.0+abc1234", Some("v1.1.9")));
        assert!(!satisfies_min_version("1.0.0", Some("1.1.0")));
        assert!(!satisfies_min_version("1.0.0", Some("not-a-semver")));
    }
}
