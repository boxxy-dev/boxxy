use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;

use crate::state::{AppInput, AppWindowInner, ToastRequest};
use crate::widgets::notification::{Notification, NotificationLevel};

pub fn push_global_notification(inner: &mut AppWindowInner, ready: Notification) {
    let is_update = ready.level == NotificationLevel::Update;
    if is_update {
        if inner.active_update_notification.as_ref().is_some_and(|n| {
            n.id == ready.id && n.message == ready.message && n.details == ready.details
        }) {
            return;
        }
        inner.active_update_notification = Some(ready.clone());
    }

    // Agent reminders and long-task desktop notifications are emitted directly
    // by `boxxy-agent` over `org.freedesktop.Notifications` so they work reliably
    // on non-GNOME desktops (COSMIC, KDE, Sway) as well as GNOME. Only send
    // `gio::Notification` here for app-level update alerts when unfocused.
    let should_notify = is_update && !inner.window.is_active();
    if should_notify && let Some(app) = inner.window.application() {
        let notif = gtk4::gio::Notification::new(&ready.title);
        notif.set_body(Some(&ready.message));

        if ready.icon_name == "boxxyclaw-symbolic" {
            if let Ok(bytes) = gtk4::gio::resources_lookup_data(
                "/dev/boxxy/BoxxyTerminal/icons/boxxyclaw.svg",
                gtk4::gio::ResourceLookupFlags::NONE,
            ) {
                notif.set_icon(&gtk4::gio::BytesIcon::new(&bytes));
            }
        } else if ready.icon_name == "boxxy-up-arrow-in-a-star-symbolic" {
            let icon = gtk4::gio::ThemedIcon::new("software-update-available-symbolic");
            notif.set_icon(&icon);
        } else if ready.icon_name.starts_with('/') {
            let file = gtk4::gio::File::for_path(&ready.icon_name);
            let icon = gtk4::gio::FileIcon::new(&file);
            notif.set_icon(&icon);
        } else if !ready.icon_name.is_empty() {
            let icon = gtk4::gio::ThemedIcon::new(&ready.icon_name);
            notif.set_icon(&icon);
        }

        app.send_notification(None, &notif);
    }

    let toast = adw::Toast::new(&ready.message);
    toast.set_use_markup(false);

    if is_update {
        toast.set_timeout(0); // Permanent until dismissed
        toast.set_button_label(Some("Details"));

        let tx = inner.tx.clone();
        let notification = ready.clone();
        let toast_overlay = inner.toast_overlay.clone();
        toast.connect_button_clicked(move |_| {
            present_update_details_dialog(&toast_overlay, &notification, &tx);
        });
    } else if let Some(rich_widget) = build_character_reminder_toast_widget(&ready) {
        toast.set_custom_title(Some(&rich_widget));
        toast.set_timeout(6);
        if let Some(ref target_pane_id) = ready.focus_pane_id {
            toast.set_button_label(Some("View"));
            let tx_view = inner.tx.clone();
            let pane_id = target_pane_id.clone();
            toast.connect_button_clicked(move |_| {
                let _ = tx_view.send_blocking(AppInput::FocusPaneById(pane_id.clone()));
            });
        }
    } else {
        toast.set_timeout(5);
    }

    // Only show the in-app toast if it's not suppressed.
    // This avoids UI spam for events that the user can already see in the active Claw drawer.
    if !ready.suppress_toast {
        inner.toast_overlay.add_toast(toast);
    }
}

fn present_update_details_dialog(
    toast_overlay: &adw::ToastOverlay,
    notification: &Notification,
    tx: &async_channel::Sender<AppInput>,
) {
    let current_commit = notification
        .details
        .iter()
        .find(|(k, _)| k == "Current Commit")
        .map(|(_, v)| v.as_str())
        .unwrap_or_default();
    let new_commit = notification
        .details
        .iter()
        .find(|(k, _)| k == "New Commit")
        .map(|(_, v)| v.clone())
        .unwrap_or_else(|| "nightly".to_string());

    let body_markup = if !current_commit.is_empty()
        && current_commit != "unknown"
        && !new_commit.is_empty()
        && new_commit != "nightly"
    {
        let compare_url = format!(
            "https://github.com/{}/{}/compare/{}...{}",
            crate::updater::REPO_OWNER,
            crate::updater::REPO_NAME,
            gtk4::glib::markup_escape_text(current_commit),
            gtk4::glib::markup_escape_text(&new_commit),
        );
        format!(
            "<a href=\"{compare_url}\"><span underline=\"none\">See commit changes on GitHub</span></a>"
        )
    } else {
        gtk4::glib::markup_escape_text(&notification.message).to_string()
    };

    let dialog = adw::AlertDialog::builder()
        .heading(&notification.title)
        .body(&body_markup)
        .body_use_markup(true)
        .build();

    let details_grid = gtk4::Grid::new();
    details_grid.set_column_spacing(12);
    details_grid.set_row_spacing(6);

    let mut row = 0;
    for (key, value) in &notification.details {
        if key == "Url" || key == "ChecksumUrl" {
            continue;
        }
        let key_label = gtk4::Label::builder()
            .label(key)
            .halign(gtk4::Align::Start)
            .css_classes(["dim-label"])
            .build();
        let value_label = gtk4::Label::builder()
            .label(value)
            .halign(gtk4::Align::Start)
            .build();

        details_grid.attach(&key_label, 0, row, 1, 1);
        details_grid.attach(&value_label, 1, row, 1, 1);
        row += 1;
    }
    dialog.set_extra_child(Some(&details_grid));

    for action in &notification.actions {
        dialog.add_response(&action.action_name, &action.label);
        if action.is_primary {
            dialog.set_response_appearance(&action.action_name, adw::ResponseAppearance::Suggested);
        }
    }

    let url = notification
        .details
        .iter()
        .find(|(k, _)| k == "Url")
        .map(|(_, v)| v.clone())
        .unwrap_or_default();
    let date = notification
        .details
        .iter()
        .find(|(k, _)| k == "Date")
        .map(|(_, v)| v.clone())
        .unwrap_or_default();
    let checksum_url = notification
        .details
        .iter()
        .find(|(k, _)| k == "ChecksumUrl")
        .map(|(_, v)| v.clone());
    let id = notification.id.clone();
    let tx_dialog = tx.clone();

    if let Some(root) = toast_overlay.root().and_downcast::<gtk4::Window>() {
        dialog.choose(Some(&root), gtk4::gio::Cancellable::NONE, move |response| {
            if response == "win.start-download" {
                let _ = tx_dialog.send_blocking(AppInput::StartUpdateDownload(
                    url.clone(),
                    date.clone(),
                    new_commit.clone(),
                    checksum_url.clone(),
                ));
                let _ = tx_dialog.send_blocking(AppInput::DismissNotification(id.clone()));
            } else if response == "win.apply-update" {
                let _ = tx_dialog.send_blocking(AppInput::ApplyUpdateAndRestart);
            } else if response == "win.dismiss-notification" {
                let _ = tx_dialog.send_blocking(AppInput::DismissNotification(id.clone()));
            }
            let _ = tx_dialog.send_blocking(AppInput::FocusActiveTerminal);
        });
    }
}

pub fn dismiss_notification(inner: &mut AppWindowInner, id: &str) {
    if inner
        .active_update_notification
        .as_ref()
        .is_some_and(|n| n.id == id)
    {
        inner.active_update_notification = None;
    }
}

pub fn start_update_download(
    inner: &AppWindowInner,
    url: String,
    date: String,
    new_commit: String,
    checksum_url: Option<String>,
) {
    let tx_download = inner.tx.clone();
    tokio::spawn(async move {
        match crate::updater::Updater::download_update(url, date, new_commit, checksum_url).await {
            Ok(path) => {
                let _ = tx_download
                    .send(AppInput::UpdateDownloaded(
                        path.to_string_lossy().to_string(),
                    ))
                    .await;
            }
            Err(e) => {
                log::error!("Failed to download update: {e:#}");
                let _ = tx_download
                    .send(AppInput::ShowToast(ToastRequest::ephemeral(
                        "Update download failed — check CLI logs",
                    )))
                    .await;
            }
        }
    });
}

pub fn update_downloaded(inner: &mut AppWindowInner) {
    let ready = Notification::new_update_ready("nightly");
    let toast = adw::Toast::new(&ready.message);
    toast.set_timeout(0); // Permanent until dismissed
    toast.set_button_label(Some("Restart"));

    let tx = inner.tx.clone();
    toast.connect_button_clicked(move |_| {
        let _ = tx.send_blocking(AppInput::ApplyUpdateAndRestart);
    });

    inner.toast_overlay.add_toast(toast);
}

pub fn apply_update_and_restart(inner: &AppWindowInner) {
    if let Err(e) = crate::updater::Updater::apply_update_and_restart() {
        log::error!("Failed to apply update and restart: {e:#}");
        let toast = adw::Toast::new("Update install failed — check CLI logs");
        toast.set_timeout(3);
        inner.toast_overlay.add_toast(toast);
    }
}

fn build_character_reminder_toast_widget(notif: &Notification) -> Option<gtk4::Widget> {
    let char_name = notif
        .character_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())?;

    let root = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    root.set_valign(gtk4::Align::Center);
    root.set_margin_top(2);
    root.set_margin_bottom(2);
    root.set_margin_start(2);

    let avatar = adw::Avatar::new(28, Some(char_name), true);
    avatar.set_valign(gtk4::Align::Center);
    avatar.set_hexpand(false);
    avatar.set_vexpand(false);

    // Load custom character avatar off the GTK main thread so presenting a reminder
    // toast never blocks UI rendering on synchronous disk I/O.
    if let Some(path) = notif.avatar_path.clone() {
        let avatar_weak = avatar.downgrade();
        gtk4::glib::spawn_future_local(async move {
            let bytes_opt = boxxy_sys_utils::runtime()
                .spawn(async move { tokio::fs::read(path).await.ok() })
                .await
                .ok()
                .flatten();
            if let Some(bytes) = bytes_opt
                && let Some(av) = avatar_weak.upgrade()
                && let Some(texture) = boxxy_core_widgets::decode_texture_from_bytes(&bytes)
            {
                av.set_custom_image(Some(&texture));
            }
        });
    }
    root.append(&avatar);

    let text_vbox = gtk4::Box::new(gtk4::Orientation::Vertical, 1);
    text_vbox.set_valign(gtk4::Align::Center);
    text_vbox.set_hexpand(true);
    text_vbox.set_vexpand(false);

    let header_hbox = gtk4::Box::new(gtk4::Orientation::Horizontal, 4);
    header_hbox.set_halign(gtk4::Align::Start);
    header_hbox.set_valign(gtk4::Align::Center);

    let name_lbl = gtk4::Label::builder()
        .css_classes(["caption", "heading"])
        .halign(gtk4::Align::Start)
        .valign(gtk4::Align::Center)
        .xalign(0.0)
        .build();
    let escaped_name = gtk4::glib::markup_escape_text(char_name);
    let is_valid_hex = notif.character_color.as_deref().is_some_and(|c| {
        c.strip_prefix('#').is_some_and(|h| {
            matches!(h.len(), 3 | 4 | 6 | 8) && h.chars().all(|ch| ch.is_ascii_hexdigit())
        })
    });
    if let Some(ref color) = notif.character_color
        && is_valid_hex
    {
        name_lbl.set_markup(&format!(
            "<span foreground=\"{color}\"><b>{escaped_name}</b></span>"
        ));
    } else {
        name_lbl.set_markup(&format!("<b>{escaped_name}</b>"));
    }
    header_hbox.append(&name_lbl);

    let verb = notif.character_verb.as_deref().unwrap_or("reminds");
    let verb_lbl = gtk4::Label::builder()
        .label(verb)
        .css_classes(["caption", "dim-label"])
        .halign(gtk4::Align::Start)
        .valign(gtk4::Align::Center)
        .xalign(0.0)
        .build();
    header_hbox.append(&verb_lbl);
    text_vbox.append(&header_hbox);

    let msg_lbl = gtk4::Label::builder()
        .label(&notif.message)
        .css_classes(["claw-toast-message"])
        .halign(gtk4::Align::Start)
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk4::pango::WrapMode::WordChar)
        .max_width_chars(46)
        .lines(2)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .build();
    text_vbox.append(&msg_lbl);

    root.append(&text_vbox);
    Some(root.upcast())
}

const MAX_DEFERRED_WINDOW_NOTIFICATIONS: usize = 16;

pub fn present_daemon_notification(
    inner: &mut AppWindowInner,
    notif: boxxy_claw_protocol::DaemonNotification,
) {
    if inner.force_close.get() {
        return;
    }

    // Defer presentation while a modal dialog (`Welcome`, `What's New`, `Preferences`) is open;
    // `connect_visible_dialog_notify` dispatches `FlushDeferredNotifications` when it closes.
    if inner.window.visible_dialog().is_some() {
        if let Some(existing) = inner
            .pending_daemon_notifications
            .iter_mut()
            .find(|n| n.dedup_key == notif.dedup_key)
        {
            *existing = notif;
        } else {
            if inner.pending_daemon_notifications.len() >= MAX_DEFERRED_WINDOW_NOTIFICATIONS {
                inner.pending_daemon_notifications.pop_front();
            }
            inner.pending_daemon_notifications.push_back(notif);
        }
        return;
    }

    show_daemon_toast_now(inner, notif);
}

pub fn flush_deferred_daemon_notifications(inner: &mut AppWindowInner) {
    if inner.force_close.get() || inner.window.visible_dialog().is_some() {
        return;
    }
    while let Some(notif) = inner.pending_daemon_notifications.pop_front() {
        show_daemon_toast_now(inner, notif);
    }
}

fn show_daemon_toast_now(
    inner: &mut AppWindowInner,
    notif: boxxy_claw_protocol::DaemonNotification,
) {
    let toast = adw::Toast::new(&notif.message);
    toast.set_use_markup(false);
    toast.set_custom_title(Some(&build_daemon_notification_toast_widget(&notif)));
    toast.set_timeout(if notif.persistent { 0 } else { 7 });

    if let Some(action) = notif.action {
        toast.set_button_label(Some(&action.label));
        let tx = inner.tx.clone();
        let win_weak = inner.window.downgrade();
        let target = action.target;
        toast.connect_button_clicked(move |_| {
            dispatch_daemon_notification_target(&tx, &win_weak, &target);
        });
    }

    inner.toast_overlay.add_toast(toast);
}

fn dispatch_daemon_notification_target(
    tx: &async_channel::Sender<AppInput>,
    win_weak: &gtk4::glib::WeakRef<adw::ApplicationWindow>,
    target: &boxxy_claw_protocol::DaemonNotificationTarget,
) {
    use boxxy_claw_protocol::DaemonNotificationTarget;

    match target {
        DaemonNotificationTarget::OpenPreferencesPage(page) => {
            let _ = tx.send_blocking(AppInput::OpenPreferencesPage(page.clone()));
        }
        DaemonNotificationTarget::OpenModelSelection { character_id } => {
            let _ = tx.send_blocking(AppInput::ModelSelectionFor(character_id.clone()));
        }
        DaemonNotificationTarget::OpenCharactersFolder => {
            let dir = boxxy_claw_protocol::character_loader::get_characters_dir()
                .unwrap_or_else(|_| boxxy_sys_utils::get_config_dir().join("boxxyclaw/characters"));
            open_directory_portal_safe(win_weak.clone(), dir);
        }
        DaemonNotificationTarget::OpenClawDataFolder => {
            let dir = boxxy_sys_utils::get_config_dir().join("boxxyclaw");
            open_directory_portal_safe(win_weak.clone(), dir);
        }
        DaemonNotificationTarget::FocusPane { pane_id } => {
            let _ = tx.send_blocking(AppInput::FocusPaneById(pane_id.clone()));
        }
    }
}

fn open_directory_portal_safe(
    win_weak: gtk4::glib::WeakRef<adw::ApplicationWindow>,
    dir: std::path::PathBuf,
) {
    gtk4::glib::spawn_future_local(async move {
        let dir_for_io = dir.clone();
        let _ = boxxy_sys_utils::runtime()
            .spawn(async move { tokio::fs::create_dir_all(&dir_for_io).await })
            .await;

        let Some(win) = win_weak.upgrade() else {
            return;
        };
        let root_win = win.upcast::<gtk4::Window>();
        let file = gtk4::gio::File::for_path(&dir);
        let file_fallback = file.clone();
        let root_fallback = root_win.downgrade();
        let launcher = gtk4::FileLauncher::new(Some(&file));
        launcher.launch(
            Some(&root_win),
            gtk4::gio::Cancellable::NONE,
            move |res| {
                if let Err(err) = res
                    && !matches!(
                        err.kind::<gtk4::DialogError>(),
                        Some(gtk4::DialogError::Cancelled | gtk4::DialogError::Dismissed)
                    )
                {
                    let uri_launcher = gtk4::UriLauncher::new(&file_fallback.uri());
                    let parent = root_fallback.upgrade();
                    uri_launcher.launch(parent.as_ref(), gtk4::gio::Cancellable::NONE, |_| {});
                }
            },
        );
    });
}

pub fn focus_pane_by_id(inner: &mut AppWindowInner, pane_id: &str) {
    if pane_id.is_empty() {
        return;
    }
    let matching_widget = inner
        .tabs
        .iter()
        .find(|t| t.controller.get_pane_ids().iter().any(|id| id == pane_id))
        .map(|t| (t.controller.widget().clone(), t.controller.clone()));
    if let Some((widget, controller)) = matching_widget {
        super::tab_bar_sync::capture_active_tab_thumbnail(inner);
        if inner.tab_overview.is_open() {
            inner.tab_overview.close();
        }
        inner.window.present();
        let page = inner.tab_view.page(&widget);
        inner.tab_view.set_selected_page(&page);
        let _ = controller.focus_pane_by_id(pane_id);
        return;
    }

    // If the target pane was detached into the background daemon, ask `boxxy-agent`
    // to restore and focus it.
    let target = pane_id.to_string();
    gtk4::glib::spawn_future_local(async move {
        let agent = boxxy_terminal::get_agent().await;
        let _ = agent.request_focus_pane(target).await;
    });
}

fn build_daemon_notification_toast_widget(
    notif: &boxxy_claw_protocol::DaemonNotification,
) -> gtk4::Widget {
    use boxxy_claw_protocol::DaemonNotificationLevel;

    let root = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    root.set_valign(gtk4::Align::Center);
    root.set_margin_top(2);
    root.set_margin_bottom(2);
    root.set_margin_start(2);

    let (icon_name, color_class) = match notif.level {
        DaemonNotificationLevel::Info => ("dialog-information-symbolic", "accent"),
        DaemonNotificationLevel::Warning => ("dialog-warning-symbolic", "warning"),
        DaemonNotificationLevel::Error => ("dialog-error-symbolic", "error"),
    };

    let icon = gtk4::Image::builder()
        .icon_name(icon_name)
        .pixel_size(18)
        .css_classes([color_class])
        .valign(gtk4::Align::Center)
        .build();
    root.append(&icon);

    let text_vbox = gtk4::Box::new(gtk4::Orientation::Vertical, 1);
    text_vbox.set_valign(gtk4::Align::Center);
    text_vbox.set_hexpand(true);
    text_vbox.set_vexpand(false);

    if !notif.title.trim().is_empty() {
        let title_lbl = gtk4::Label::builder()
            .label(&notif.title)
            .css_classes(["caption", "heading"])
            .halign(gtk4::Align::Start)
            .xalign(0.0)
            .ellipsize(gtk4::pango::EllipsizeMode::End)
            .max_width_chars(44)
            .build();
        text_vbox.append(&title_lbl);
    }

    let msg_lbl = gtk4::Label::builder()
        .label(&notif.message)
        .css_classes(["claw-toast-message"])
        .halign(gtk4::Align::Start)
        .xalign(0.0)
        .wrap(true)
        .wrap_mode(gtk4::pango::WrapMode::WordChar)
        .max_width_chars(48)
        .lines(2)
        .ellipsize(gtk4::pango::EllipsizeMode::End)
        .build();
    text_vbox.append(&msg_lbl);

    root.append(&text_vbox);
    root.upcast()
}
