//! GTK-free extensible asset update factory (`AssetUpdateProvider`, `AssetUpdateRegistry`),
//! `ETag`-cached GitHub Releases client, dismissal state store, and background update service.

pub mod github;
pub mod model;
pub mod provider;
pub mod registry;
pub mod service;
pub mod store;

pub use github::{
    DEFAULT_GITHUB_API_BASE, GitHubReleaseClient, GithubAsset, GithubRelease, ReleaseManifest,
    ResolvedGitHubRelease,
};
pub use model::{
    ApplyOutcome, AssetCategory, AssetIcon, AssetKey, AvailableAssetUpdate, ManualManageTarget,
    PostUpdateAction, UpdateError, UpdateSnapshot, parse_semver_triplet, satisfies_min_version,
};
pub use provider::{AssetUpdateProvider, CheckContext, CheckTrigger, ProgressSink};
pub use registry::{AssetUpdateRegistry, AssetUpdateRegistryBuilder};
pub use service::{AssetUpdateEvent, AssetUpdateService};
pub use store::{AssetUpdateStateStore, CachedGitHubEntry};
