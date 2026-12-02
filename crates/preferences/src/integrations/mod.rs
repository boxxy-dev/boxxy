mod gnome_mcp;

use crate::config::Settings;
use crate::ui_utils::{PageHooks, SearchRow, open_uri, show_toast};
use adw::prelude::*;
use gnome_mcp::{
    InstallOutcome, LocalGnomeMcpStatus, McpRegistrationState, NightlyReleaseAsset, ProgressStep,
    UpdateCheckOutcome, check_for_updates, enable_existing_installation, install_or_update_nightly,
    probe_local_status,
};
use gtk4 as gtk;
use gtk4::glib;
use libadwaita as adw;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

const DEFAULT_SUBTITLE: &str = "Control GNOME windows, workspaces, settings, media, and apps from Claw via MCP and the companion Shell extension.";

enum ActionMode {
    Install,
    CheckForUpdates,
    UpdateNow(NightlyReleaseAsset),
}

enum InstallUiMsg {
    Progress(ProgressStep),
    Finished {
        was_update: bool,
        result: Result<InstallOutcome, String>,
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
    local_status: Rc<RefCell<LocalGnomeMcpStatus>>,
    action_mode: Rc<RefCell<ActionMode>>,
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

        let initial_status = LocalGnomeMcpStatus {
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
            action_mode: Rc::new(RefCell::new(ActionMode::Install)),
        };

        ctrl.wire_signals();
        ctrl.refresh_local_async();
        (ctrl, search_row)
    }

    fn format_installed_subtitle(
        status: &LocalGnomeMcpStatus,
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
            McpRegistrationState::Enabled => "MCP server and Shell extension enabled.",
            McpRegistrationState::Disabled => "MCP server is currently disabled in MCP settings.",
            McpRegistrationState::NotConfigured => "Not yet added to Boxxy MCP settings.",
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
            *self.action_mode.borrow_mut() = ActionMode::Install;
            self.up_to_date_verified.set(false);
            self.row.set_subtitle(DEFAULT_SUBTITLE);
            self.enable_btn.set_visible(false);
            self.action_btn.set_label("Install");
            self.action_btn.add_css_class("suggested-action");
            return;
        }

        let needs_mcp_enable = status.mcp_state != McpRegistrationState::Enabled;
        self.enable_btn.set_visible(needs_mcp_enable);
        self.enable_btn.set_sensitive(true);

        let pending_update = match &*self.action_mode.borrow() {
            ActionMode::UpdateNow(asset) => Some(asset.clone()),
            ActionMode::Install | ActionMode::CheckForUpdates => None,
        };

        if let Some(asset) = pending_update {
            self.row.set_subtitle(&format!(
                "Update available (nightly {}) — click Update to install.",
                asset.commit
            ));
            self.action_btn.set_label("Update");
            self.action_btn.add_css_class("suggested-action");
        } else {
            *self.action_mode.borrow_mut() = ActionMode::CheckForUpdates;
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
                .spawn(async move { probe_local_status(&settings).await })
                .await;
            if let Ok(status) = probed
                && !this.in_flight.get()
            {
                if !status.is_installed() {
                    *this.action_mode.borrow_mut() = ActionMode::Install;
                }
                *this.local_status.borrow_mut() = status;
                this.apply_idle_ui();
            }
        });
    }

    fn start_install_or_update(&self, known_asset: Option<NightlyReleaseAsset>, is_update: bool) {
        if self.in_flight.get() {
            return;
        }
        let busy_label = if is_update {
            "Updating…"
        } else {
            "Installing…"
        };
        let initial_sub = if known_asset.is_some() {
            ProgressStep::DownloadingArchive.subtitle()
        } else {
            ProgressStep::FetchingRelease.subtitle()
        };
        self.set_busy_ui(busy_label, initial_sub);

        let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel::<InstallUiMsg>();
        let tx_progress = tx.clone();

        boxxy_sys_utils::runtime().spawn(async move {
            let res = install_or_update_nightly(known_asset, move |step| {
                let _ = tx_progress.send(InstallUiMsg::Progress(step));
            })
            .await;
            let _ = tx.send(InstallUiMsg::Finished {
                was_update: is_update,
                result: res,
            });
        });

        let this = self.clone();
        glib::spawn_future_local(async move {
            while let Some(msg) = rx.recv().await {
                match msg {
                    InstallUiMsg::Progress(step) => {
                        this.row.set_subtitle(step.subtitle());
                    }
                    InstallUiMsg::Finished { was_update, result } => {
                        match result {
                            Ok(outcome) => {
                                *this.action_mode.borrow_mut() = ActionMode::CheckForUpdates;
                                this.up_to_date_verified.set(true);
                                *this.local_status.borrow_mut() = outcome.status;
                                this.apply_idle_ui();

                                let action_word = if was_update { "updated" } else { "installed" };
                                if outcome.bridge_active {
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
                .spawn(async move { check_for_updates(&settings).await })
                .await
                .map_err(|e| e.to_string())
                .and_then(std::convert::identity);

            match res {
                Ok(UpdateCheckOutcome::NotInstalled) => {
                    this.local_status.borrow_mut().binary_path = None;
                    *this.action_mode.borrow_mut() = ActionMode::Install;
                    this.apply_idle_ui();
                    show_toast(&this.group, "GNOME MCP Server is not installed.");
                }
                Ok(UpdateCheckOutcome::UpToDate(status)) => {
                    *this.local_status.borrow_mut() = status;
                    *this.action_mode.borrow_mut() = ActionMode::CheckForUpdates;
                    this.up_to_date_verified.set(true);
                    this.apply_idle_ui();
                    show_toast(&this.group, "GNOME MCP Server is already up to date.");
                }
                Ok(UpdateCheckOutcome::UpdateAvailable { local, remote }) => {
                    let sha = remote.commit.clone();
                    *this.local_status.borrow_mut() = local;
                    *this.action_mode.borrow_mut() = ActionMode::UpdateNow(remote);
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
                .spawn(async move { enable_existing_installation(bin_path).await })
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
                    ActionMode::Install => (true, None, false),
                    ActionMode::CheckForUpdates => (false, None, false),
                    ActionMode::UpdateNow(asset) => (true, Some(asset.clone()), true),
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

pub(crate) fn setup_integrations_page(builder: &gtk::Builder) -> PageHooks {
    let nautilus_integration_switch: adw::SwitchRow =
        builder.object("nautilus_integration_switch").unwrap();
    let gnome_companion_row: adw::ActionRow = builder.object("gnome_companion_row").unwrap();
    let cosmic_companion_row: adw::ActionRow = builder.object("cosmic_companion_row").unwrap();

    let group_integrations_gnome: adw::PreferencesGroup =
        builder.object("group_integrations_gnome").unwrap();
    let group_integrations_cosmic: adw::PreferencesGroup =
        builder.object("group_integrations_cosmic").unwrap();

    let (gnome_mcp_ctrl, s_gnome_mcp) =
        GnomeMcpController::setup(builder, &group_integrations_gnome);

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

    gnome_companion_row.connect_activated(|row| {
        if let Some(uri) = row.subtitle() {
            open_uri(row, uri.as_str());
        }
    });

    cosmic_companion_row.connect_activated(|row| {
        if let Some(uri) = row.subtitle() {
            open_uri(row, uri.as_str());
        }
    });

    let s_nautilus = SearchRow::new(
        &nautilus_integration_switch,
        "gnome nautilus integration files context menu open with boxxy",
    );
    let s_gnome = SearchRow::new(&gnome_companion_row, "gnome shell extension companion");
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
