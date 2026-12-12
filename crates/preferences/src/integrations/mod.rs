mod github;
mod gnome_companion;
mod gnome_mcp;

pub use gnome_companion::{GNOME_COMPANION_PROVIDER_ID, GnomeCompanionProvider};
pub use gnome_mcp::{GNOME_MCP_PROVIDER_ID, GnomeMcpProvider};

use crate::config::Settings;
use crate::ui_utils::{PageHooks, SearchRow, open_uri, show_toast};
use adw::prelude::*;
use boxxy_asset_updater::AssetUpdateService;
use gtk4 as gtk;
use gtk4::glib;
use libadwaita as adw;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const DEFAULT_MCP_SUBTITLE: &str = "Control GNOME windows, workspaces, settings, media, and apps from Claw via MCP and the companion Shell extension.";
const DEFAULT_COMPANION_SUBTITLE: &str = "Top-bar indicator for boxxy-agent, detached background shells, pending reminders, and AI character shortcuts.";

enum McpActionMode {
    Install,
    CheckForUpdates,
    UpdateNow(gnome_mcp::NightlyReleaseAsset),
}

enum McpInstallUiMsg {
    Progress(gnome_mcp::ProgressStep),
    Finished {
        was_update: bool,
        result: Result<gnome_mcp::InstallOutcome, String>,
    },
}

#[derive(Clone)]
struct GnomeMcpController {
    group: adw::PreferencesGroup,
    row: adw::ActionRow,
    spinner: adw::Spinner,
    enable_btn: gtk::Button,
    action_btn: gtk::Button,
    in_flight: Rc<Cell<bool>>,
    up_to_date_verified: Rc<Cell<bool>>,
    local_status: Rc<RefCell<gnome_mcp::LocalGnomeMcpStatus>>,
    action_mode: Rc<RefCell<McpActionMode>>,
}

impl GnomeMcpController {
    fn setup(builder: &gtk::Builder, group: &adw::PreferencesGroup) -> (Self, SearchRow) {
        let row: adw::ActionRow = builder.object("gnome_mcp_row").unwrap();
        let spinner: adw::Spinner = builder.object("gnome_mcp_spinner").unwrap();
        let enable_btn: gtk::Button = builder.object("gnome_mcp_enable_btn").unwrap();
        let action_btn: gtk::Button = builder.object("gnome_mcp_action_btn").unwrap();

        row.set_use_markup(false);

        let search_row = SearchRow::new(
            &row,
            "gnome mcp server desktop integration shell extension bridge windows workspaces install update",
        );

        let initial_status = gnome_mcp::LocalGnomeMcpStatus {
            binary_path: None,
            version_label: None,
            commit: None,
            published_at: None,
            mcp_state: gnome_mcp::classify_mcp_registration(&Settings::load().mcp_servers),
        };

        let ctrl = Self {
            group: group.clone(),
            row,
            spinner,
            enable_btn,
            action_btn,
            in_flight: Rc::new(Cell::new(false)),
            up_to_date_verified: Rc::new(Cell::new(false)),
            local_status: Rc::new(RefCell::new(initial_status)),
            action_mode: Rc::new(RefCell::new(McpActionMode::Install)),
        };

        ctrl.wire_signals();
        ctrl.refresh_local_async();
        (ctrl, search_row)
    }

    fn format_installed_subtitle(
        status: &gnome_mcp::LocalGnomeMcpStatus,
        verified_up_to_date: bool,
    ) -> String {
        let prefix = if verified_up_to_date {
            "Up to date"
        } else {
            "Installed"
        };
        let ver_part = status
            .version_label
            .as_deref()
            .map_or_else(String::new, |v| format!(" (v{v})"));

        let mcp_suffix = match status.mcp_state {
            gnome_mcp::McpRegistrationState::Enabled => "MCP server and Shell extension enabled.",
            gnome_mcp::McpRegistrationState::Disabled => {
                "MCP server is currently disabled in MCP settings."
            }
            gnome_mcp::McpRegistrationState::NotConfigured => {
                "Not yet added to Boxxy MCP settings."
            }
        };
        format!("{prefix}{ver_part} — {mcp_suffix}")
    }

    fn apply_idle_ui(&self) {
        self.in_flight.set(false);
        self.spinner.set_visible(false);
        self.action_btn.set_visible(true);
        self.action_btn.set_sensitive(true);

        let status = self.local_status.borrow().clone();
        if !status.is_installed() {
            *self.action_mode.borrow_mut() = McpActionMode::Install;
            self.up_to_date_verified.set(false);
            self.row.set_subtitle(DEFAULT_MCP_SUBTITLE);
            self.enable_btn.set_visible(false);
            self.action_btn.set_label("Install");
            self.action_btn.add_css_class("suggested-action");
            return;
        }

        let needs_mcp_enable = status.mcp_state != gnome_mcp::McpRegistrationState::Enabled;
        self.enable_btn.set_visible(needs_mcp_enable);
        self.enable_btn.set_sensitive(true);

        let pending_update = match &*self.action_mode.borrow() {
            McpActionMode::UpdateNow(asset) => Some(asset.clone()),
            McpActionMode::Install | McpActionMode::CheckForUpdates => None,
        };

        if let Some(asset) = pending_update {
            self.row.set_subtitle(&format!(
                "Update available (nightly {}) — click Update to install.",
                asset.commit
            ));
            self.action_btn.set_label("Update");
            self.action_btn.add_css_class("suggested-action");
        } else {
            *self.action_mode.borrow_mut() = McpActionMode::CheckForUpdates;
            self.row.set_subtitle(&Self::format_installed_subtitle(
                &status,
                self.up_to_date_verified.get(),
            ));
            self.action_btn.set_label("Check for Updates");
            self.action_btn.remove_css_class("suggested-action");
        }
    }

    fn set_busy_ui(&self, button_label: &str, subtitle: &str) {
        self.in_flight.set(true);
        self.spinner.set_visible(true);
        self.enable_btn.set_visible(false);
        self.action_btn.set_sensitive(false);
        self.action_btn.set_label(button_label);
        self.row.set_subtitle(subtitle);
    }

    fn refresh_local_async(&self) {
        if self.in_flight.get() {
            return;
        }
        let this = self.clone();
        glib::spawn_future_local(async move {
            let settings = Settings::load();
            let probed = boxxy_sys_utils::runtime()
                .spawn(async move { gnome_mcp::probe_local_status(&settings).await })
                .await;
            if let Ok(status) = probed
                && !this.in_flight.get()
            {
                if !status.is_installed() {
                    *this.action_mode.borrow_mut() = McpActionMode::Install;
                } else if let Some(pending) = AssetUpdateService::try_global()
                    .and_then(|svc| svc.pending_update_for(&GnomeMcpProvider::asset_key()))
                    && let Ok(asset) = serde_json::from_value::<gnome_mcp::NightlyReleaseAsset>(
                        pending.provider_payload,
                    )
                    && !status
                        .commit
                        .as_deref()
                        .is_some_and(|c| github::commits_match(c, &asset.commit))
                {
                    *this.action_mode.borrow_mut() = McpActionMode::UpdateNow(asset);
                }
                *this.local_status.borrow_mut() = status;
                this.apply_idle_ui();
            }
        });
    }

    fn start_install_or_update(
        &self,
        known_asset: Option<gnome_mcp::NightlyReleaseAsset>,
        is_update: bool,
    ) {
        if self.in_flight.get() {
            return;
        }
        let busy_label = if is_update {
            "Updating…"
        } else {
            "Installing…"
        };
        let initial_sub = if known_asset.is_some() {
            gnome_mcp::ProgressStep::DownloadingArchive.subtitle()
        } else {
            gnome_mcp::ProgressStep::FetchingRelease.subtitle()
        };
        self.set_busy_ui(busy_label, initial_sub);

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<McpInstallUiMsg>();
        let tx_progress = tx.clone();

        boxxy_sys_utils::runtime().spawn(async move {
            let res = gnome_mcp::install_or_update_nightly(known_asset, move |step| {
                let _ = tx_progress.send(McpInstallUiMsg::Progress(step));
            })
            .await;
            let _ = tx.send(McpInstallUiMsg::Finished {
                was_update: is_update,
                result: res,
            });
        });

        let this = self.clone();
        glib::spawn_future_local(async move {
            while let Some(msg) = rx.recv().await {
                match msg {
                    McpInstallUiMsg::Progress(step) => {
                        this.row.set_subtitle(step.subtitle());
                    }
                    McpInstallUiMsg::Finished { was_update, result } => {
                        match result {
                            Ok(outcome) => {
                                *this.action_mode.borrow_mut() = McpActionMode::CheckForUpdates;
                                this.up_to_date_verified.set(true);
                                *this.local_status.borrow_mut() = outcome.status;
                                this.apply_idle_ui();
                                if let Some(svc) = AssetUpdateService::try_global() {
                                    svc.notify_asset_mutated(&GnomeMcpProvider::asset_key());
                                }

                                let action_word = if was_update { "updated" } else { "installed" };
                                if outcome.bridge_active || (was_update && !outcome.extension_changed) {
                                    show_toast(
                                        &this.group,
                                        &format!("GNOME MCP Server {action_word} and enabled."),
                                    );
                                } else {
                                    show_toast(
                                        &this.group,
                                        &format!(
                                            "GNOME MCP Server {action_word} and enabled. On GNOME Wayland, log out once so GNOME Shell loads the new extension."
                                        ),
                                    );
                                }
                            }
                            Err(err) => {
                                this.apply_idle_ui();
                                show_toast(
                                    &this.group,
                                    &format!("GNOME MCP Server setup failed: {err}"),
                                );
                            }
                        }
                        break;
                    }
                }
            }
        });
    }

    fn start_check_for_updates(&self) {
        if self.in_flight.get() {
            return;
        }
        self.set_busy_ui("Checking…", "Checking GitHub for gnome-mcp-server updates…");

        let this = self.clone();
        glib::spawn_future_local(async move {
            let settings = Settings::load();
            let res = boxxy_sys_utils::runtime()
                .spawn(async move { gnome_mcp::check_for_updates(&settings).await })
                .await
                .map_err(|e| e.to_string())
                .and_then(std::convert::identity);

            match res {
                Ok(gnome_mcp::UpdateCheckOutcome::NotInstalled) => {
                    this.local_status.borrow_mut().binary_path = None;
                    *this.action_mode.borrow_mut() = McpActionMode::Install;
                    this.apply_idle_ui();
                    show_toast(&this.group, "GNOME MCP Server is not installed.");
                }
                Ok(gnome_mcp::UpdateCheckOutcome::UpToDate(status)) => {
                    *this.local_status.borrow_mut() = status;
                    *this.action_mode.borrow_mut() = McpActionMode::CheckForUpdates;
                    this.up_to_date_verified.set(true);
                    this.apply_idle_ui();
                    if let Some(svc) = AssetUpdateService::try_global() {
                        svc.notify_asset_mutated(&GnomeMcpProvider::asset_key());
                    }
                    show_toast(&this.group, "GNOME MCP Server is already up to date.");
                }
                Ok(gnome_mcp::UpdateCheckOutcome::UpdateAvailable { local, remote }) => {
                    let sha = remote.commit.clone();
                    *this.local_status.borrow_mut() = local;
                    *this.action_mode.borrow_mut() = McpActionMode::UpdateNow(remote);
                    this.up_to_date_verified.set(false);
                    this.apply_idle_ui();
                    show_toast(
                        &this.group,
                        &format!("New GNOME MCP Server nightly available ({sha})."),
                    );
                }
                Err(err) => {
                    this.apply_idle_ui();
                    show_toast(&this.group, &format!("Update check failed: {err}"));
                }
            }
        });
    }

    fn start_enable_existing(&self) {
        if self.in_flight.get() {
            return;
        }
        let Some(bin_path) = self.local_status.borrow().binary_path.clone() else {
            return;
        };
        self.set_busy_ui(
            "Enabling…",
            "Enabling GNOME MCP Server and companion Shell extension…",
        );

        let this = self.clone();
        glib::spawn_future_local(async move {
            let res = boxxy_sys_utils::runtime()
                .spawn(async move { gnome_mcp::enable_existing_installation(bin_path).await })
                .await
                .map_err(|e| e.to_string())
                .and_then(std::convert::identity);

            match res {
                Ok(outcome) => {
                    *this.local_status.borrow_mut() = outcome.status;
                    this.apply_idle_ui();
                    show_toast(&this.group, "GNOME MCP Server enabled in Boxxy.");
                }
                Err(err) => {
                    this.apply_idle_ui();
                    show_toast(
                        &this.group,
                        &format!("Failed enabling GNOME MCP Server: {err}"),
                    );
                }
            }
        });
    }

    fn wire_signals(&self) {
        {
            let this = self.clone();
            self.action_btn.connect_clicked(move |_| {
                if this.in_flight.get() {
                    return;
                }
                let next_op = match &*this.action_mode.borrow() {
                    McpActionMode::Install => (true, None, false),
                    McpActionMode::CheckForUpdates => (false, None, false),
                    McpActionMode::UpdateNow(asset) => (true, Some(asset.clone()), true),
                };
                if next_op.0 {
                    this.start_install_or_update(next_op.1, next_op.2);
                } else {
                    this.start_check_for_updates();
                }
            });
        }

        {
            let this = self.clone();
            self.enable_btn.connect_clicked(move |_| {
                this.start_enable_existing();
            });
        }

        // Refresh local disk/settings installation state when the row maps (never performs
        // automatic network update checks).
        {
            let this = self.clone();
            self.row.connect_map(move |_| {
                this.refresh_local_async();
            });
        }
    }

    fn sync_settings(&self, settings: &Settings) {
        if self.in_flight.get() {
            return;
        }
        let next_mcp_state = gnome_mcp::classify_mcp_registration(&settings.mcp_servers);
        let changed = {
            let mut st = self.local_status.borrow_mut();
            if st.mcp_state == next_mcp_state {
                false
            } else {
                st.mcp_state = next_mcp_state;
                true
            }
        };
        if changed {
            self.apply_idle_ui();
        }
    }
}

#[allow(clippy::large_enum_variant)]
enum CompanionActionMode {
    Install,
    CheckForUpdates,
    UpdateNow(gnome_companion::NightlyReleaseAsset),
}

enum CompanionInstallUiMsg {
    Progress(gnome_companion::ProgressStep),
    Finished {
        was_update: bool,
        result: Result<gnome_companion::InstallOutcome, String>,
    },
}

#[derive(Clone)]
struct GnomeCompanionController {
    group: adw::PreferencesGroup,
    row: adw::ActionRow,
    spinner: adw::Spinner,
    enable_btn: gtk::Button,
    action_btn: gtk::Button,
    in_flight: Rc<Cell<bool>>,
    up_to_date_verified: Rc<Cell<bool>>,
    local_status: Rc<RefCell<gnome_companion::LocalCompanionStatus>>,
    action_mode: Rc<RefCell<CompanionActionMode>>,
}

impl GnomeCompanionController {
    fn setup(builder: &gtk::Builder, group: &adw::PreferencesGroup) -> (Self, SearchRow) {
        let row: adw::ActionRow = builder.object("gnome_companion_row").unwrap();
        let spinner: adw::Spinner = builder.object("gnome_companion_spinner").unwrap();
        let enable_btn: gtk::Button = builder.object("gnome_companion_enable_btn").unwrap();
        let action_btn: gtk::Button = builder.object("gnome_companion_action_btn").unwrap();

        row.set_use_markup(false);

        let search_row = SearchRow::new(
            &row,
            "gnome shell extension companion top bar indicator background shells reminders shortcuts install update",
        );

        let initial_status = gnome_companion::LocalCompanionStatus {
            extension_dir: None,
            version_label: None,
            commit: None,
            published_at: None,
            state: gnome_companion::ExtensionState::NotInstalled,
        };

        let ctrl = Self {
            group: group.clone(),
            row,
            spinner,
            enable_btn,
            action_btn,
            in_flight: Rc::new(Cell::new(false)),
            up_to_date_verified: Rc::new(Cell::new(false)),
            local_status: Rc::new(RefCell::new(initial_status)),
            action_mode: Rc::new(RefCell::new(CompanionActionMode::Install)),
        };

        ctrl.wire_signals();
        ctrl.refresh_local_async();
        (ctrl, search_row)
    }

    fn format_installed_subtitle(
        status: &gnome_companion::LocalCompanionStatus,
        verified_up_to_date: bool,
    ) -> String {
        let prefix = if verified_up_to_date {
            "Up to date"
        } else {
            "Installed"
        };
        let ver_part = status
            .version_label
            .as_deref()
            .or(status.commit.as_deref())
            .map_or_else(String::new, |v| format!(" ({v})"));

        let state_suffix = match status.state {
            gnome_companion::ExtensionState::Enabled { active: true } => {
                "Extension enabled and active."
            }
            gnome_companion::ExtensionState::Enabled { active: false } => {
                "Extension enabled (log out and back in on Wayland if not yet active)."
            }
            gnome_companion::ExtensionState::Disabled => "Extension is currently disabled.",
            gnome_companion::ExtensionState::NeedsRelogin => {
                "Log out and back in on Wayland so GNOME Shell activates the extension."
            }
            gnome_companion::ExtensionState::OutOfDate => {
                "Incompatible with the running GNOME Shell version (requires GNOME 51+)."
            }
            gnome_companion::ExtensionState::Error => {
                "Extension reported a load error in GNOME Shell."
            }
            gnome_companion::ExtensionState::NotInstalled => "",
        };
        format!("{prefix}{ver_part} — {state_suffix}")
    }

    fn apply_idle_ui(&self) {
        self.in_flight.set(false);
        self.spinner.set_visible(false);
        self.action_btn.set_visible(true);
        self.action_btn.set_sensitive(true);

        let status = self.local_status.borrow().clone();
        if !status.is_installed() {
            *self.action_mode.borrow_mut() = CompanionActionMode::Install;
            self.up_to_date_verified.set(false);
            self.row.set_subtitle(DEFAULT_COMPANION_SUBTITLE);
            self.enable_btn.set_visible(false);
            self.action_btn.set_label("Install");
            self.action_btn.add_css_class("suggested-action");
            return;
        }

        let needs_enable = status.can_manual_enable();
        self.enable_btn.set_visible(needs_enable);
        self.enable_btn.set_sensitive(true);

        let pending_update = match &*self.action_mode.borrow() {
            CompanionActionMode::UpdateNow(asset) => Some(asset.clone()),
            CompanionActionMode::Install | CompanionActionMode::CheckForUpdates => None,
        };

        if let Some(asset) = pending_update {
            self.row.set_subtitle(&format!(
                "Update available (nightly {}) — click Update to install.",
                asset.commit
            ));
            self.action_btn.set_label("Update");
            self.action_btn.add_css_class("suggested-action");
        } else {
            *self.action_mode.borrow_mut() = CompanionActionMode::CheckForUpdates;
            self.row.set_subtitle(&Self::format_installed_subtitle(
                &status,
                self.up_to_date_verified.get(),
            ));
            self.action_btn.set_label("Check for Updates");
            self.action_btn.remove_css_class("suggested-action");
        }
    }

    fn set_busy_ui(&self, button_label: &str, subtitle: &str) {
        self.in_flight.set(true);
        self.spinner.set_visible(true);
        self.enable_btn.set_visible(false);
        self.action_btn.set_sensitive(false);
        self.action_btn.set_label(button_label);
        self.row.set_subtitle(subtitle);
    }

    fn refresh_local_async(&self) {
        if self.in_flight.get() {
            return;
        }
        let this = self.clone();
        glib::spawn_future_local(async move {
            let probed = boxxy_sys_utils::runtime()
                .spawn(async move { gnome_companion::probe_local_status().await })
                .await;
            if let Ok(status) = probed
                && !this.in_flight.get()
            {
                if !status.is_installed() {
                    *this.action_mode.borrow_mut() = CompanionActionMode::Install;
                } else if let Some(pending) = AssetUpdateService::try_global()
                    .and_then(|svc| svc.pending_update_for(&GnomeCompanionProvider::asset_key()))
                    && let Ok(asset) =
                        serde_json::from_value::<gnome_companion::NightlyReleaseAsset>(
                            pending.provider_payload,
                        )
                    && !status
                        .commit
                        .as_deref()
                        .is_some_and(|c| github::commits_match(c, &asset.commit))
                {
                    *this.action_mode.borrow_mut() = CompanionActionMode::UpdateNow(asset);
                }
                *this.local_status.borrow_mut() = status;
                this.apply_idle_ui();
            }
        });
    }

    fn start_install_or_update(
        &self,
        known_asset: Option<gnome_companion::NightlyReleaseAsset>,
        is_update: bool,
    ) {
        if self.in_flight.get() {
            return;
        }
        let busy_label = if is_update {
            "Updating…"
        } else {
            "Installing…"
        };
        let initial_sub = if known_asset.is_some() {
            gnome_companion::ProgressStep::DownloadingArchive.subtitle()
        } else {
            gnome_companion::ProgressStep::FetchingRelease.subtitle()
        };
        self.set_busy_ui(busy_label, initial_sub);

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<CompanionInstallUiMsg>();
        let tx_progress = tx.clone();

        boxxy_sys_utils::runtime().spawn(async move {
            let res = gnome_companion::install_or_update_nightly(known_asset, move |step| {
                let _ = tx_progress.send(CompanionInstallUiMsg::Progress(step));
            })
            .await;
            let _ = tx.send(CompanionInstallUiMsg::Finished {
                was_update: is_update,
                result: res,
            });
        });

        let this = self.clone();
        glib::spawn_future_local(async move {
            while let Some(msg) = rx.recv().await {
                match msg {
                    CompanionInstallUiMsg::Progress(step) => {
                        this.row.set_subtitle(step.subtitle());
                    }
                    CompanionInstallUiMsg::Finished { was_update, result } => {
                        match result {
                            Ok(outcome) => {
                                *this.action_mode.borrow_mut() =
                                    CompanionActionMode::CheckForUpdates;
                                this.up_to_date_verified.set(true);
                                *this.local_status.borrow_mut() = outcome.status;
                                this.apply_idle_ui();
                                if let Some(svc) = AssetUpdateService::try_global() {
                                    svc.notify_asset_mutated(&GnomeCompanionProvider::asset_key());
                                }

                                if was_update {
                                    show_toast(
                                        &this.group,
                                        "GNOME Shell Companion updated. On GNOME Wayland, log out and back in for the new version to take effect.",
                                    );
                                } else if outcome.active {
                                    show_toast(
                                        &this.group,
                                        "GNOME Shell Companion installed and enabled.",
                                    );
                                } else {
                                    show_toast(
                                        &this.group,
                                        "GNOME Shell Companion installed. On GNOME Wayland, log out once so GNOME Shell loads the new extension.",
                                    );
                                }
                            }
                            Err(err) => {
                                this.apply_idle_ui();
                                show_toast(
                                    &this.group,
                                    &format!("GNOME Shell Companion setup failed: {err}"),
                                );
                            }
                        }
                        break;
                    }
                }
            }
        });
    }

    fn start_check_for_updates(&self) {
        if self.in_flight.get() {
            return;
        }
        self.set_busy_ui(
            "Checking…",
            "Checking GitHub for GNOME Shell Companion updates…",
        );

        let this = self.clone();
        glib::spawn_future_local(async move {
            let res = boxxy_sys_utils::runtime()
                .spawn(async move { gnome_companion::check_for_updates().await })
                .await
                .map_err(|e| e.to_string())
                .and_then(std::convert::identity);

            match res {
                Ok(gnome_companion::UpdateCheckOutcome::NotInstalled) => {
                    this.local_status.borrow_mut().state =
                        gnome_companion::ExtensionState::NotInstalled;
                    *this.action_mode.borrow_mut() = CompanionActionMode::Install;
                    this.apply_idle_ui();
                    show_toast(&this.group, "GNOME Shell Companion is not installed.");
                }
                Ok(gnome_companion::UpdateCheckOutcome::UpToDate(status)) => {
                    *this.local_status.borrow_mut() = status;
                    *this.action_mode.borrow_mut() = CompanionActionMode::CheckForUpdates;
                    this.up_to_date_verified.set(true);
                    this.apply_idle_ui();
                    if let Some(svc) = AssetUpdateService::try_global() {
                        svc.notify_asset_mutated(&GnomeCompanionProvider::asset_key());
                    }
                    show_toast(&this.group, "GNOME Shell Companion is already up to date.");
                }
                Ok(gnome_companion::UpdateCheckOutcome::UpdateAvailable { local, remote }) => {
                    let sha = remote.commit.clone();
                    *this.local_status.borrow_mut() = local;
                    *this.action_mode.borrow_mut() = CompanionActionMode::UpdateNow(remote);
                    this.up_to_date_verified.set(false);
                    this.apply_idle_ui();
                    show_toast(
                        &this.group,
                        &format!("New GNOME Shell Companion nightly available ({sha})."),
                    );
                }
                Err(err) => {
                    this.apply_idle_ui();
                    show_toast(&this.group, &format!("Update check failed: {err}"));
                }
            }
        });
    }

    fn start_enable_existing(&self) {
        if self.in_flight.get() {
            return;
        }
        self.set_busy_ui("Enabling…", "Enabling GNOME Shell Companion extension…");

        let this = self.clone();
        glib::spawn_future_local(async move {
            let res = boxxy_sys_utils::runtime()
                .spawn(async move { gnome_companion::enable_existing_installation().await })
                .await
                .map_err(|e| e.to_string())
                .and_then(std::convert::identity);

            match res {
                Ok(outcome) => {
                    *this.local_status.borrow_mut() = outcome.status;
                    this.apply_idle_ui();
                    if outcome.active {
                        show_toast(&this.group, "GNOME Shell Companion enabled.");
                    } else {
                        show_toast(
                            &this.group,
                            "GNOME Shell Companion enabled. Log out and back in on Wayland if it has not appeared yet.",
                        );
                    }
                }
                Err(err) => {
                    this.apply_idle_ui();
                    show_toast(
                        &this.group,
                        &format!("Failed enabling GNOME Shell Companion: {err}"),
                    );
                }
            }
        });
    }

    fn wire_signals(&self) {
        {
            let this = self.clone();
            self.action_btn.connect_clicked(move |_| {
                if this.in_flight.get() {
                    return;
                }
                let next_op = match &*this.action_mode.borrow() {
                    CompanionActionMode::Install => (true, None, false),
                    CompanionActionMode::CheckForUpdates => (false, None, false),
                    CompanionActionMode::UpdateNow(asset) => (true, Some(asset.clone()), true),
                };
                if next_op.0 {
                    this.start_install_or_update(next_op.1, next_op.2);
                } else {
                    this.start_check_for_updates();
                }
            });
        }

        {
            let this = self.clone();
            self.enable_btn.connect_clicked(move |_| {
                this.start_enable_existing();
            });
        }

        // Refresh local disk/extension installation state when the row maps (never performs
        // automatic network update checks).
        {
            let this = self.clone();
            self.row.connect_map(move |_| {
                this.refresh_local_async();
            });
        }
    }
}

pub(crate) fn setup_integrations_page(builder: &gtk::Builder) -> PageHooks {
    let nautilus_integration_switch: adw::SwitchRow =
        builder.object("nautilus_integration_switch").unwrap();
    let cosmic_companion_row: adw::ActionRow = builder.object("cosmic_companion_row").unwrap();

    let group_integrations_gnome: adw::PreferencesGroup =
        builder.object("group_integrations_gnome").unwrap();
    let group_integrations_cosmic: adw::PreferencesGroup =
        builder.object("group_integrations_cosmic").unwrap();

    let (gnome_mcp_ctrl, s_gnome_mcp) =
        GnomeMcpController::setup(builder, &group_integrations_gnome);
    let (_gnome_companion_ctrl, s_gnome) =
        GnomeCompanionController::setup(builder, &group_integrations_gnome);

    let is_syncing = Rc::new(Cell::new(false));
    nautilus_integration_switch.set_active(Settings::load().nautilus_integration);

    {
        let is_syncing = is_syncing.clone();
        nautilus_integration_switch.connect_active_notify(move |row| {
            if is_syncing.get() {
                return;
            }
            let active = row.is_active();
            Settings::update(|s| {
                s.nautilus_integration = active;
            });
            boxxy_sys_utils::runtime().spawn_blocking(move || {
                Settings::sync_nautilus_extension(active);
            });
        });
    }

    cosmic_companion_row.connect_activated(|row| {
        if let Some(uri) = row.subtitle() {
            open_uri(row, uri.as_str());
        }
    });

    let s_nautilus = SearchRow::new(
        &nautilus_integration_switch,
        "gnome nautilus integration files context menu open with boxxy",
    );
    let s_cosmic = SearchRow::new(&cosmic_companion_row, "cosmic boxxy companion applet");

    let sync = Box::new(move |s: &Settings| {
        is_syncing.set(true);
        if nautilus_integration_switch.is_active() != s.nautilus_integration {
            nautilus_integration_switch.set_active(s.nautilus_integration);
        }
        is_syncing.set(false);
        gnome_mcp_ctrl.sync_settings(s);
    });

    let filter = Box::new(move |query: &str| {
        let g = s_nautilus.apply(query) | s_gnome_mcp.apply(query) | s_gnome.apply(query);
        let c = s_cosmic.apply(query);
        group_integrations_gnome.set_visible(g);
        group_integrations_cosmic.set_visible(c);
        g || c
    });

    (sync, filter)
}
