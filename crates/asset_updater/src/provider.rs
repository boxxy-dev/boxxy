//! Provider trait and execution context for pluggable asset updaters.

use crate::github::GitHubReleaseClient;
use crate::model::{ApplyOutcome, AssetCategory, AvailableAssetUpdate, UpdateError};
use async_trait::async_trait;
use std::sync::Arc;

/// Distinguishes silent periodic checks from user-initiated checks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckTrigger {
    /// Periodic silent check — conservative (e.g. skips local unstamped dev builds).
    Background,
    /// Explicit user action (`"Check for Asset Updates"`, dialog open, or refresh button).
    Manual,
}

impl CheckTrigger {
    #[must_use]
    pub const fn is_manual(self) -> bool {
        matches!(self, Self::Manual)
    }
}

/// Shared dependencies passed to [`AssetUpdateProvider::check_updates`].
#[derive(Clone)]
pub struct CheckContext {
    pub trigger: CheckTrigger,
    pub force_refresh: bool,
    pub github: GitHubReleaseClient,
}

/// Callback sink allowing providers to stream human-readable progress steps during installation.
#[derive(Clone)]
pub struct ProgressSink(Arc<dyn Fn(&str) + Send + Sync>);

impl ProgressSink {
    #[must_use]
    pub fn new<F>(cb: F) -> Self
    where
        F: Fn(&str) + Send + Sync + 'static,
    {
        Self(Arc::new(cb))
    }

    #[must_use]
    pub fn noop() -> Self {
        Self::new(|_| {})
    }

    pub fn report(&self, message: &str) {
        (self.0)(message);
    }
}

/// Pluggable factory contract for any updatable Boxxy asset family (Store categories,
/// Desktop Integrations, or future third-party plugins).
#[async_trait]
pub trait AssetUpdateProvider: Send + Sync {
    /// Stable provider namespace (e.g. `"store.characters"`, `"integration.gnome-mcp-server"`).
    fn id(&self) -> &'static str;

    /// UI grouping category for updates emitted by this provider.
    fn category(&self) -> AssetCategory;

    /// Fast, zero-network check returning `true` only when the user actually has at least one
    /// user-managed asset installed for this provider. Returning `false` skips remote polling.
    async fn has_installed_assets(&self) -> bool;

    /// Checks remote metadata against local user-managed assets.
    async fn check_updates(
        &self,
        ctx: &CheckContext,
    ) -> Result<Vec<AvailableAssetUpdate>, UpdateError>;

    /// Atomically downloads, verifies, and installs a single update.
    async fn apply_update(
        &self,
        update: &AvailableAssetUpdate,
        progress: ProgressSink,
    ) -> Result<ApplyOutcome, UpdateError>;
}
