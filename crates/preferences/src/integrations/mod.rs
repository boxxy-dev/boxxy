//! One-click GNOME integrations: the GNOME MCP Server and the GNOME Shell Companion.
//!
//! [`run`] does the work of one button press on the Tokio runtime. [`IntegrationRow`] is what the
//! Preferences row shows, and changes only through its methods.

mod github;
mod gnome_companion;
mod gnome_mcp;

pub use gnome_companion::{GNOME_COMPANION_PROVIDER_ID, GnomeCompanionProvider};
pub use gnome_mcp::{GNOME_MCP_PROVIDER_ID, GnomeMcpProvider};

use boxxy_asset_updater::{AssetKey, AssetUpdateService};
use boxxy_settings::Settings;
use gnome_companion::ExtensionState;
use gnome_mcp::McpRegistrationState;
use serde::de::DeserializeOwned;
use serde_json::Value;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Integration {
    GnomeMcp,
    GnomeCompanion,
}

impl Integration {
    pub const ALL: [Self; 2] = [Self::GnomeMcp, Self::GnomeCompanion];

    #[must_use]
    pub const fn title(self) -> &'static str {
        match self {
            Self::GnomeMcp => "GNOME MCP Server",
            Self::GnomeCompanion => "GNOME Shell Companion",
        }
    }

    #[must_use]
    pub const fn description(self) -> &'static str {
        match self {
            Self::GnomeMcp => {
                "Control GNOME windows, workspaces, settings, media, and apps from Claw via MCP and the companion Shell extension."
            }
            Self::GnomeCompanion => {
                "Top-bar indicator for boxxy-agent, detached background shells, pending reminders, and AI character shortcuts."
            }
        }
    }

    fn asset_key(self) -> AssetKey {
        match self {
            Self::GnomeMcp => GnomeMcpProvider::asset_key(),
            Self::GnomeCompanion => GnomeCompanionProvider::asset_key(),
        }
    }
}

/// A newer version, with the release it came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IntegrationUpdate {
    pub commit: String,
    release: Value,
}

/// What is on this computer. Reading it never uses the network.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IntegrationStatus {
    pub installed: bool,
    /// Installed but switched off, so the row offers to enable it.
    pub can_enable: bool,
    version: Option<String>,
    commit: Option<String>,
    state: &'static str,
}

impl From<gnome_mcp::LocalGnomeMcpStatus> for IntegrationStatus {
    fn from(local: gnome_mcp::LocalGnomeMcpStatus) -> Self {
        Self {
            installed: local.is_installed(),
            can_enable: local.is_installed() && local.mcp_state != McpRegistrationState::Enabled,
            version: local.version_label.map(|v| format!("v{v}")),
            commit: local.commit,
            state: match local.mcp_state {
                McpRegistrationState::Enabled => "MCP server and Shell extension enabled.",
                McpRegistrationState::Disabled => {
                    "MCP server is currently disabled in MCP settings."
                }
                McpRegistrationState::NotConfigured => "Not yet added to Boxxy MCP settings.",
            },
        }
    }
}

impl From<gnome_companion::LocalCompanionStatus> for IntegrationStatus {
    fn from(local: gnome_companion::LocalCompanionStatus) -> Self {
        Self {
            installed: local.is_installed(),
            can_enable: local.can_manual_enable(),
            version: local.version_label.or_else(|| local.commit.clone()),
            commit: local.commit,
            state: match local.state {
                ExtensionState::Enabled { active: true } => "Extension enabled and active.",
                ExtensionState::Enabled { active: false } => {
                    "Extension enabled (log out and back in on Wayland if not yet active)."
                }
                ExtensionState::Disabled => "Extension is currently disabled.",
                ExtensionState::NeedsRelogin => {
                    "Log out and back in on Wayland so GNOME Shell activates the extension."
                }
                ExtensionState::OutOfDate => {
                    "Incompatible with the running GNOME Shell version (requires GNOME 51+)."
                }
                ExtensionState::Error => "Extension reported a load error in GNOME Shell.",
                ExtensionState::NotInstalled => "",
            },
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum IntegrationJob {
    /// Looks at this computer only.
    Probe,
    CheckForUpdates,
    /// Installs the newest version, or this one.
    Install(Option<IntegrationUpdate>),
    Enable,
}

/// What a job learned about newer versions.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
enum Newer {
    #[default]
    NotChecked,
    UpToDate,
    Found(IntegrationUpdate),
}

/// The result of a job.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IntegrationResult {
    probe: bool,
    status: Option<IntegrationStatus>,
    newer: Newer,
    /// Tells the user how it went.
    pub notice: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Busy {
    button: &'static str,
    step: &'static str,
}

/// A row of Preferences → Desktop Integrations.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IntegrationRow {
    status: IntegrationStatus,
    update: Option<IntegrationUpdate>,
    up_to_date: bool,
    busy: Option<Busy>,
}

impl IntegrationRow {
    #[must_use]
    pub const fn is_busy(&self) -> bool {
        self.busy.is_some()
    }

    /// Whether the main button installs something.
    #[must_use]
    pub const fn offers_install(&self) -> bool {
        !self.status.installed || self.update.is_some()
    }

    #[must_use]
    pub const fn can_enable(&self) -> bool {
        self.status.can_enable && !self.is_busy()
    }

    #[must_use]
    pub fn button_label(&self) -> &'static str {
        match &self.busy {
            Some(busy) => busy.button,
            None if !self.status.installed => "Install",
            None if self.update.is_some() => "Update",
            None => "Check for Updates",
        }
    }

    #[must_use]
    pub fn subtitle(&self, integration: Integration) -> String {
        if let Some(busy) = &self.busy {
            return busy.step.to_string();
        }
        if !self.status.installed {
            return integration.description().to_string();
        }
        if let Some(update) = &self.update {
            return format!(
                "Update available (nightly {}) — click Update to install.",
                update.commit
            );
        }
        let version = self.status.version.as_deref();
        format!(
            "{}{} — {}",
            if self.up_to_date {
                "Up to date"
            } else {
                "Installed"
            },
            version.map_or_else(String::new, |v| format!(" ({v})")),
            self.status.state
        )
    }

    /// What the main button does now.
    #[must_use]
    pub fn main_job(&self) -> IntegrationJob {
        if self.offers_install() {
            IntegrationJob::Install(self.update.clone())
        } else {
            IntegrationJob::CheckForUpdates
        }
    }

    /// Shows that `job` runs. Returns `false` when another one still does.
    pub fn start(&mut self, integration: Integration, job: &IntegrationJob) -> bool {
        if self.is_busy() {
            return false;
        }
        let (button, step) = match (job, integration) {
            (IntegrationJob::Probe, _) => return true,
            (IntegrationJob::CheckForUpdates, Integration::GnomeMcp) => {
                ("Checking…", "Checking GitHub for gnome-mcp-server updates…")
            }
            (IntegrationJob::CheckForUpdates, Integration::GnomeCompanion) => (
                "Checking…",
                "Checking GitHub for GNOME Shell Companion updates…",
            ),
            (IntegrationJob::Install(None), _) => {
                ("Installing…", "Fetching latest nightly release metadata…")
            }
            (IntegrationJob::Install(Some(_)), _) => ("Updating…", "Downloading the update…"),
            (IntegrationJob::Enable, Integration::GnomeMcp) => (
                "Enabling…",
                "Enabling GNOME MCP Server and companion Shell extension…",
            ),
            (IntegrationJob::Enable, Integration::GnomeCompanion) => {
                ("Enabling…", "Enabling GNOME Shell Companion extension…")
            }
        };
        self.busy = Some(Busy { button, step });
        true
    }

    pub const fn progress(&mut self, step: &'static str) {
        if let Some(busy) = &mut self.busy {
            busy.step = step;
        }
    }

    pub fn finish(&mut self, result: &IntegrationResult) {
        if result.probe && self.is_busy() {
            return;
        }
        self.busy = None;
        if let Some(status) = &result.status {
            self.status = status.clone();
        }
        match &result.newer {
            Newer::NotChecked => {}
            Newer::UpToDate => {
                self.update = None;
                self.up_to_date = true;
            }
            Newer::Found(update) => {
                self.update = Some(update.clone());
                self.up_to_date = false;
            }
        }
        let has = self.status.commit.as_deref();
        self.update.take_if(|update| {
            has.is_some_and(|commit| github::commits_match(commit, &update.commit))
        });
        if !self.status.installed {
            self.update = None;
            self.up_to_date = false;
        }
    }
}

/// Runs `job`. `on_step` gets the text for the row while it installs.
pub async fn run(
    integration: Integration,
    job: IntegrationJob,
    on_step: impl Fn(&'static str) + Send,
) -> IntegrationResult {
    let probe = job == IntegrationJob::Probe;
    let done = match integration {
        Integration::GnomeMcp => run_mcp(job, on_step).await,
        Integration::GnomeCompanion => run_companion(job, on_step).await,
    };
    let mut result = done.unwrap_or_else(|notice| IntegrationResult {
        notice: Some(notice),
        ..Default::default()
    });
    result.probe = probe;
    if result.newer == Newer::UpToDate
        && let Some(service) = AssetUpdateService::try_global()
    {
        service.notify_asset_mutated(&integration.asset_key());
    }
    result
}

/// The update that the background check has found, if any.
fn pending_update(integration: Integration) -> Newer {
    AssetUpdateService::try_global()
        .and_then(|service| service.pending_update_for(&integration.asset_key()))
        .map_or(Newer::NotChecked, |update| {
            Newer::Found(IntegrationUpdate {
                commit: update.target_revision_id,
                release: update.provider_payload,
            })
        })
}

fn found(commit: &str, release: &impl serde::Serialize) -> Result<Newer, String> {
    Ok(Newer::Found(IntegrationUpdate {
        commit: commit.to_string(),
        release: serde_json::to_value(release).map_err(|e| e.to_string())?,
    }))
}

fn release_of<T: DeserializeOwned>(update: Option<IntegrationUpdate>) -> Result<Option<T>, String> {
    update
        .map(|u| serde_json::from_value(u.release))
        .transpose()
        .map_err(|e| format!("Invalid release: {e}"))
}

async fn run_mcp(
    job: IntegrationJob,
    on_step: impl Fn(&'static str) + Send,
) -> Result<IntegrationResult, String> {
    let settings = Settings::load();
    let (status, newer, notice) = match job {
        IntegrationJob::Probe => (
            gnome_mcp::probe_local_status(&settings).await,
            pending_update(Integration::GnomeMcp),
            None,
        ),
        IntegrationJob::CheckForUpdates => {
            match gnome_mcp::check_for_updates(&settings)
                .await
                .map_err(|e| format!("Update check failed: {e}"))?
            {
                gnome_mcp::UpdateCheckOutcome::NotInstalled => (
                    gnome_mcp::probe_local_status(&settings).await,
                    Newer::NotChecked,
                    Some("GNOME MCP Server is not installed.".to_string()),
                ),
                gnome_mcp::UpdateCheckOutcome::UpToDate(status) => (
                    status,
                    Newer::UpToDate,
                    Some("GNOME MCP Server is already up to date.".to_string()),
                ),
                gnome_mcp::UpdateCheckOutcome::UpdateAvailable { local, remote } => (
                    local,
                    found(&remote.commit, &remote)?,
                    Some(format!(
                        "New GNOME MCP Server nightly available ({}).",
                        remote.commit
                    )),
                ),
            }
        }
        IntegrationJob::Install(update) => {
            let was_update = update.is_some();
            let done = gnome_mcp::install_or_update_nightly(release_of(update)?, |step| {
                on_step(step.subtitle());
            })
            .await
            .map_err(|e| format!("GNOME MCP Server setup failed: {e}"))?;
            let word = if was_update { "updated" } else { "installed" };
            let relogin = if done.bridge_active || (was_update && !done.extension_changed) {
                ""
            } else {
                " On GNOME Wayland, log out once so GNOME Shell loads the new extension."
            };
            (
                done.status,
                Newer::UpToDate,
                Some(format!("GNOME MCP Server {word} and enabled.{relogin}")),
            )
        }
        IntegrationJob::Enable => {
            let binary = gnome_mcp::probe_local_status(&settings).await.binary_path;
            let binary = binary.ok_or("GNOME MCP Server is not installed.")?;
            let done = gnome_mcp::enable_existing_installation(binary)
                .await
                .map_err(|e| format!("Failed enabling GNOME MCP Server: {e}"))?;
            (
                done.status,
                Newer::NotChecked,
                Some("GNOME MCP Server enabled in Boxxy.".to_string()),
            )
        }
    };
    Ok(IntegrationResult {
        probe: false,
        status: Some(status.into()),
        newer,
        notice,
    })
}

async fn run_companion(
    job: IntegrationJob,
    on_step: impl Fn(&'static str) + Send,
) -> Result<IntegrationResult, String> {
    let (status, newer, notice) = match job {
        IntegrationJob::Probe => (
            gnome_companion::probe_local_status().await,
            pending_update(Integration::GnomeCompanion),
            None,
        ),
        IntegrationJob::CheckForUpdates => {
            match gnome_companion::check_for_updates()
                .await
                .map_err(|e| format!("Update check failed: {e}"))?
            {
                gnome_companion::UpdateCheckOutcome::NotInstalled => (
                    gnome_companion::probe_local_status().await,
                    Newer::NotChecked,
                    Some("GNOME Shell Companion is not installed.".to_string()),
                ),
                gnome_companion::UpdateCheckOutcome::UpToDate(status) => (
                    status,
                    Newer::UpToDate,
                    Some("GNOME Shell Companion is already up to date.".to_string()),
                ),
                gnome_companion::UpdateCheckOutcome::UpdateAvailable { local, remote } => (
                    local,
                    found(&remote.commit, &remote)?,
                    Some(format!(
                        "New GNOME Shell Companion nightly available ({}).",
                        remote.commit
                    )),
                ),
            }
        }
        IntegrationJob::Install(update) => {
            let was_update = update.is_some();
            let done = gnome_companion::install_or_update_nightly(release_of(update)?, |step| {
                on_step(step.subtitle());
            })
            .await
            .map_err(|e| format!("GNOME Shell Companion setup failed: {e}"))?;
            let notice = if was_update {
                "GNOME Shell Companion updated. On GNOME Wayland, log out and back in for the new version to take effect."
            } else if done.active {
                "GNOME Shell Companion installed and enabled."
            } else {
                "GNOME Shell Companion installed. On GNOME Wayland, log out once so GNOME Shell loads the new extension."
            };
            (done.status, Newer::UpToDate, Some(notice.to_string()))
        }
        IntegrationJob::Enable => {
            let done = gnome_companion::enable_existing_installation()
                .await
                .map_err(|e| format!("Failed enabling GNOME Shell Companion: {e}"))?;
            let notice = if done.active {
                "GNOME Shell Companion enabled."
            } else {
                "GNOME Shell Companion enabled. Log out and back in on Wayland if it has not appeared yet."
            };
            (done.status, Newer::NotChecked, Some(notice.to_string()))
        }
    };
    Ok(IntegrationResult {
        probe: false,
        status: Some(status.into()),
        newer,
        notice,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn installed(commit: &str) -> IntegrationStatus {
        IntegrationStatus {
            installed: true,
            version: Some("nightly".to_string()),
            commit: Some(commit.to_string()),
            state: "Extension enabled and active.",
            ..Default::default()
        }
    }

    fn update(commit: &str) -> IntegrationUpdate {
        IntegrationUpdate {
            commit: commit.to_string(),
            release: Value::Null,
        }
    }

    #[test]
    fn the_button_follows_what_is_installed_and_what_is_newer() {
        let which = Integration::GnomeCompanion;
        let mut row = IntegrationRow::default();
        assert_eq!(row.button_label(), "Install");
        assert_eq!(row.subtitle(which), which.description());
        let job = row.main_job();
        assert_eq!(job, IntegrationJob::Install(None));

        assert!(row.start(which, &job));
        assert!(!row.start(which, &IntegrationJob::Probe));
        row.progress("Downloading…");
        assert_eq!(row.subtitle(which), "Downloading…");
        // A probe that was still running must not end the install.
        row.finish(&IntegrationResult {
            probe: true,
            ..Default::default()
        });
        assert!(row.is_busy());

        row.finish(&IntegrationResult {
            status: Some(installed("a1b2c3d")),
            newer: Newer::UpToDate,
            ..Default::default()
        });
        assert_eq!(row.button_label(), "Check for Updates");
        assert_eq!(
            row.subtitle(which),
            "Up to date (nightly) — Extension enabled and active."
        );

        row.finish(&IntegrationResult {
            newer: Newer::Found(update("e4f5a6b")),
            ..Default::default()
        });
        assert_eq!(row.button_label(), "Update");
        assert_eq!(
            row.main_job(),
            IntegrationJob::Install(Some(update("e4f5a6b")))
        );

        // A failed update leaves the offer in place, one done elsewhere takes it away.
        assert!(row.start(which, &row.clone().main_job()));
        row.finish(&IntegrationResult::default());
        assert_eq!(row.button_label(), "Update");
        row.finish(&IntegrationResult {
            probe: true,
            status: Some(installed("e4f5a6b")),
            ..Default::default()
        });
        assert_eq!(row.button_label(), "Check for Updates");
    }
}
