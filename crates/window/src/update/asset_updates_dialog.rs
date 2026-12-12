//! Unified `AssetUpdatesDialog` controller (`resources/ui/asset_updates_dialog.ui`).

use crate::state::{AppInput, AppWindowInner};
use crate::update::asset_updates::{
    ensure_asset_updater_initialized, teardown_active_toast_programmatically,
};
use boxxy_asset_updater::{
    AssetCategory, AssetIcon, AssetKey, AssetUpdateEvent, AvailableAssetUpdate, CheckTrigger,
    ManualManageTarget, PostUpdateAction,
};
use gtk4 as gtk;
use gtk4::gdk;
use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

#[derive(Clone)]
pub struct AssetUpdatesDialogHandle {
    dialog: adw::Dialog,
    /// Keeps the `DialogController` alive for the exact lifetime of the open dialog
    /// so `Weak<DialogController>` callbacks (async checks, event bus, buttons) stay valid.
    _ctrl: Rc<DialogController>,
}

impl AssetUpdatesDialogHandle {
    pub fn close(&self) {
        self.dialog.close();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RowLifecycle {
    Pending,
    Applying,
    Applied,
    Failed,
}

struct DialogRowWidgets {
    update: AvailableAssetUpdate,
    default_subtitle: String,
    row: adw::ActionRow,
    checkbox: gtk::CheckButton,
    spinner: adw::Spinner,
    update_btn: gtk::Button,
    done_badge: gtk::Label,
    lifecycle: Cell<RowLifecycle>,
}

struct DialogController {
    dialog: adw::Dialog,
    toast_overlay: adw::ToastOverlay,
    status_label: gtk::Label,
    refresh_btn: gtk::Button,
    relogin_banner: gtk::Box,
    relogin_banner_lbl: gtk::Label,
    state_stack: gtk::Stack,
    groups_container: gtk::Box,
    footer_hint_lbl: gtk::Label,
    update_selected_btn: gtk::Button,
    rows: RefCell<HashMap<AssetKey, Rc<DialogRowWidgets>>>,
    ordered_keys: RefCell<Vec<AssetKey>>,
    checking: Cell<bool>,
    tx: async_channel::Sender<AppInput>,
}

/// Opens the unified **Asset Updates** dialog (`resources/ui/asset_updates_dialog.ui`).
///
/// # Panics
/// Panics if `/dev/boxxy/BoxxyTerminal/ui/asset_updates_dialog.ui` is missing expected object IDs.
pub fn open_asset_updates_dialog(
    inner_ref: &Rc<RefCell<AppWindowInner>>,
    inner: &mut AppWindowInner,
) {
    teardown_active_toast_programmatically(inner);

    if inner.open_asset_updates_dialog.is_some() {
        return;
    }

    adw::Avatar::ensure_type();
    let builder =
        gtk::Builder::from_resource("/dev/boxxy/BoxxyTerminal/ui/asset_updates_dialog.ui");
    let dialog: adw::Dialog = builder.object("asset_updates_dialog").unwrap();
    let toast_overlay: adw::ToastOverlay = builder.object("toast_overlay").unwrap();
    let status_label: gtk::Label = builder.object("status_label").unwrap();
    let refresh_btn: gtk::Button = builder.object("refresh_btn").unwrap();
    let relogin_banner: gtk::Box = builder.object("relogin_banner").unwrap();
    let relogin_banner_lbl: gtk::Label = builder.object("relogin_banner_lbl").unwrap();
    let state_stack: gtk::Stack = builder.object("state_stack").unwrap();
    let groups_container: gtk::Box = builder.object("groups_container").unwrap();
    let footer_hint_lbl: gtk::Label = builder.object("footer_hint_lbl").unwrap();
    let close_btn: gtk::Button = builder.object("close_btn").unwrap();
    let update_selected_btn: gtk::Button = builder.object("update_selected_btn").unwrap();
    let empty_open_store_btn: gtk::Button = builder.object("empty_open_store_btn").unwrap();
    let empty_open_integrations_btn: gtk::Button =
        builder.object("empty_open_integrations_btn").unwrap();

    let ctrl = Rc::new(DialogController {
        dialog: dialog.clone(),
        toast_overlay,
        status_label,
        refresh_btn: refresh_btn.clone(),
        relogin_banner,
        relogin_banner_lbl,
        state_stack,
        groups_container,
        footer_hint_lbl,
        update_selected_btn: update_selected_btn.clone(),
        rows: RefCell::new(HashMap::new()),
        ordered_keys: RefCell::new(Vec::new()),
        checking: Cell::new(false),
        tx: inner.tx.clone(),
    });

    {
        let dlg = dialog.clone();
        close_btn.connect_clicked(move |_| {
            dlg.close();
        });
    }

    {
        let dlg = dialog.clone();
        let tx = inner.tx.clone();
        empty_open_store_btn.connect_clicked(move |_| {
            dlg.close();
            let _ = tx.send_blocking(AppInput::OpenStore {
                initial_tab: Some("characters".to_string()),
                focus_slug: None,
            });
        });
    }

    {
        let dlg = dialog.clone();
        let tx = inner.tx.clone();
        empty_open_integrations_btn.connect_clicked(move |_| {
            dlg.close();
            let _ = tx.send_blocking(AppInput::OpenPreferencesPage("integrations".to_string()));
        });
    }

    {
        let ctrl_weak = Rc::downgrade(&ctrl);
        refresh_btn.connect_clicked(move |_| {
            if let Some(c) = ctrl_weak.upgrade() {
                trigger_manual_check(&c);
            }
        });
    }

    {
        let ctrl_weak = Rc::downgrade(&ctrl);
        update_selected_btn.connect_clicked(move |_| {
            if let Some(c) = ctrl_weak.upgrade() {
                run_batch_update(&c);
            }
        });
    }

    spawn_event_listener(&ctrl);

    let svc = ensure_asset_updater_initialized();
    let initial_snap = svc.snapshot();
    if initial_snap.has_completed_check && !initial_snap.available.is_empty() {
        populate_updates_list(&ctrl, &initial_snap.available);
    } else {
        trigger_manual_check(&ctrl);
    }

    let _ = inner_ref;
    let tx_closed = inner.tx.clone();
    dialog.connect_closed(move |_| {
        // Acknowledge any updates the user saw in the dialog so closing without updating
        // does not immediately re-pop the persistent background toast.
        let svc_bg = ensure_asset_updater_initialized().clone();
        boxxy_sys_utils::runtime().spawn(async move {
            svc_bg.acknowledge_all_current().await;
        });
        let _ = tx_closed.send_blocking(AppInput::AssetUpdatesClosed);
    });

    dialog.present(Some(&inner.window));
    inner.open_asset_updates_dialog = Some(AssetUpdatesDialogHandle {
        dialog,
        _ctrl: ctrl,
    });
}

pub fn handle_asset_updates_closed(inner: &mut AppWindowInner) {
    inner.open_asset_updates_dialog = None;
    boxxy_sys_utils::schedule_idle_memory_trim(boxxy_sys_utils::DEFAULT_IDLE_TRIM_DELAY);
    if !inner.has_modal_or_popover_open() {
        crate::update::notifications::flush_deferred_daemon_notifications(inner);
    }
    if !AppWindowInner::is_dialog_or_popover_open(&inner.window)
        && let Some(tc) = inner.active_tab()
    {
        tc.grab_focus();
    }
}

fn trigger_manual_check(ctrl: &Rc<DialogController>) {
    if ctrl.checking.get() {
        return;
    }
    ctrl.checking.set(true);
    ctrl.refresh_btn.set_sensitive(false);
    ctrl.status_label
        .set_text("Checking installed Store packages and desktop integrations…");
    if ctrl.rows.borrow().is_empty() {
        ctrl.state_stack.set_visible_child_name("loading");
    }

    let ctrl_weak = Rc::downgrade(ctrl);
    glib::spawn_future_local(async move {
        let svc = ensure_asset_updater_initialized().clone();
        let snap = boxxy_sys_utils::runtime()
            .spawn(async move { svc.check_all(CheckTrigger::Manual).await })
            .await
            .ok();

        let Some(c) = ctrl_weak.upgrade() else {
            return;
        };
        c.checking.set(false);
        c.refresh_btn.set_sensitive(true);

        if let Some(snapshot) = snap {
            populate_updates_list(&c, &snapshot.available);
        }
    });
}

fn spawn_event_listener(ctrl: &Rc<DialogController>) {
    let svc = ensure_asset_updater_initialized();
    let mut rx = svc.subscribe();
    let dialog_weak = ctrl.dialog.downgrade();
    let ctrl_weak = Rc::downgrade(ctrl);

    glib::spawn_future_local(async move {
        loop {
            let ev = match rx.recv().await {
                Ok(ev) => ev,
                Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => continue,
                Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
            };
            let (Some(_dlg), Some(c)) = (dialog_weak.upgrade(), ctrl_weak.upgrade()) else {
                break;
            };
            handle_service_event(&c, ev);
        }
    });
}

fn handle_service_event(ctrl: &Rc<DialogController>, event: AssetUpdateEvent) {
    match event {
        AssetUpdateEvent::AssetProgress { key, message } => {
            if let Some(row_rc) = ctrl.rows.borrow().get(&key).cloned() {
                row_rc.lifecycle.set(RowLifecycle::Applying);
                row_rc.row.set_subtitle(&message);
                sync_row_widgets(&row_rc);
                sync_header_and_footer(ctrl);
            }
        }
        AssetUpdateEvent::AssetApplied { key, outcome } => {
            if let PostUpdateAction::WaylandReloginRecommended { reason } = outcome.post_action {
                ctrl.relogin_banner_lbl.set_text(&reason);
                ctrl.relogin_banner.set_visible(true);
            }
            if let Some(row_rc) = ctrl.rows.borrow().get(&key).cloned() {
                row_rc.checkbox.set_active(false);
                row_rc.lifecycle.set(RowLifecycle::Applied);
                row_rc
                    .row
                    .set_subtitle(&format!("Updated to {}", outcome.installed_version));
                sync_row_widgets(&row_rc);
                sync_header_and_footer(ctrl);
            }
        }
        AssetUpdateEvent::AssetFailed { key, error } => {
            if let Some(row_rc) = ctrl.rows.borrow().get(&key).cloned() {
                row_rc.lifecycle.set(RowLifecycle::Failed);
                row_rc.row.set_subtitle(&format!("Update failed — {error}"));
                sync_row_widgets(&row_rc);
                sync_header_and_footer(ctrl);
                let toast = adw::Toast::new(&format!(
                    "Failed updating {}: {error}",
                    row_rc.update.display_name
                ));
                toast.set_use_markup(false);
                ctrl.toast_overlay.add_toast(toast);
            }
        }
        AssetUpdateEvent::SnapshotUpdated(snap) => {
            // Only replace the full list automatically if we were previously empty/loading and
            // a background check discovered items while the dialog was open. During active batch
            // applies, keep settled rows in place so rows do not jump under the user's cursor.
            if !ctrl.checking.get() && ctrl.rows.borrow().is_empty() && !snap.available.is_empty() {
                populate_updates_list(ctrl, &snap.available);
            }
        }
    }
}

fn populate_updates_list(ctrl: &Rc<DialogController>, items: &[AvailableAssetUpdate]) {
    while let Some(child) = ctrl.groups_container.first_child() {
        ctrl.groups_container.remove(&child);
    }
    ctrl.rows.borrow_mut().clear();
    ctrl.ordered_keys.borrow_mut().clear();

    if items.is_empty() {
        ctrl.status_label
            .set_text("All installed Store packages and desktop integrations are up to date.");
        ctrl.state_stack.set_visible_child_name("empty");
        sync_header_and_footer(ctrl);
        return;
    }

    let svc = ensure_asset_updater_initialized();
    let mut row_map = HashMap::with_capacity(items.len());
    let mut ordered = Vec::with_capacity(items.len());

    for &category in AssetCategory::ALL {
        let cat_items: Vec<&AvailableAssetUpdate> =
            items.iter().filter(|u| u.category == category).collect();
        if cat_items.is_empty() {
            continue;
        }

        let group = adw::PreferencesGroup::builder()
            .title(category.title())
            .build();

        for item in cat_items {
            let row_rc = build_update_row(ctrl, item, svc.is_applying(&item.key));
            group.add(&row_rc.row);
            ordered.push(item.key.clone());
            row_map.insert(item.key.clone(), row_rc);
        }

        ctrl.groups_container.append(&group);
    }

    *ctrl.rows.borrow_mut() = row_map;
    *ctrl.ordered_keys.borrow_mut() = ordered;
    ctrl.state_stack.set_visible_child_name("content");
    sync_header_and_footer(ctrl);
}

#[allow(clippy::too_many_lines)]
fn build_update_row(
    ctrl: &Rc<DialogController>,
    item: &AvailableAssetUpdate,
    already_applying: bool,
) -> Rc<DialogRowWidgets> {
    let default_subtitle = format_update_subtitle(item);
    let row = adw::ActionRow::builder()
        .use_markup(false)
        .title(&item.display_name)
        .subtitle(&default_subtitle)
        .build();

    let checkbox = gtk::CheckButton::builder()
        .active(!item.has_local_modifications && !already_applying)
        .sensitive(!already_applying)
        .valign(gtk::Align::Center)
        .tooltip_text(if item.has_local_modifications {
            "Unchecked by default to protect your local package edits"
        } else {
            "Include in batch update"
        })
        .build();
    if let AssetIcon::LocalFile(path) = &item.icon {
        let avatar = adw::Avatar::new(32, Some(&item.display_name), true);
        avatar.set_valign(gtk::Align::Center);
        load_local_avatar_async(&avatar, path.clone());
        row.add_prefix(&avatar);
    }

    row.add_prefix(&checkbox);

    if item.has_local_modifications {
        let mod_badge = gtk::Label::builder()
            .label("Locally modified")
            .valign(gtk::Align::Center)
            .tooltip_text(
                "Local package files were edited. Updating replaces package files while preserving custom color and custom avatar overrides.",
            )
            .css_classes(["model-badge-broken"])
            .build();
        row.add_suffix(&mod_badge);
    }

    if let Some(ref url) = item.details_url {
        let link_btn = gtk::Button::builder()
            .icon_name("boxxy-external-link-symbolic")
            .valign(gtk::Align::Center)
            .tooltip_text("View changes in browser")
            .css_classes(["flat"])
            .build();
        let url_owned = url.clone();
        link_btn.connect_clicked(move |btn| {
            launch_external_url(btn, &url_owned);
        });
        row.add_suffix(&link_btn);
    }

    let manage_btn = gtk::Button::builder()
        .label("Manage")
        .valign(gtk::Align::Center)
        .tooltip_text("Open manual management view")
        .css_classes(["flat"])
        .build();
    {
        let dlg = ctrl.dialog.clone();
        let tx = ctrl.tx.clone();
        let target = item.manage_target.clone();
        manage_btn.connect_clicked(move |btn| {
            navigate_to_manage_target(btn, &dlg, &tx, &target);
        });
    }
    row.add_suffix(&manage_btn);

    let spinner = adw::Spinner::builder()
        .visible(already_applying)
        .valign(gtk::Align::Center)
        .build();
    row.add_suffix(&spinner);

    let update_btn = gtk::Button::builder()
        .label("Update")
        .visible(!already_applying)
        .valign(gtk::Align::Center)
        .build();
    row.add_suffix(&update_btn);

    let done_badge = gtk::Label::builder()
        .label("Updated")
        .visible(false)
        .valign(gtk::Align::Center)
        .css_classes(["model-badge-default"])
        .build();
    row.add_suffix(&done_badge);

    let initial_lifecycle = if already_applying {
        RowLifecycle::Applying
    } else {
        RowLifecycle::Pending
    };

    let row_rc = Rc::new(DialogRowWidgets {
        update: item.clone(),
        default_subtitle,
        row,
        checkbox: checkbox.clone(),
        spinner,
        update_btn: update_btn.clone(),
        done_badge,
        lifecycle: Cell::new(initial_lifecycle),
    });

    {
        let ctrl_weak = Rc::downgrade(ctrl);
        checkbox.connect_toggled(move |_| {
            if let Some(c) = ctrl_weak.upgrade() {
                sync_header_and_footer(&c);
            }
        });
    }

    {
        let ctrl_weak = Rc::downgrade(ctrl);
        let row_weak = Rc::downgrade(&row_rc);
        update_btn.connect_clicked(move |btn| {
            let (Some(c), Some(r)) = (ctrl_weak.upgrade(), row_weak.upgrade()) else {
                return;
            };
            if r.update.has_local_modifications {
                confirm_single_local_overwrite(btn, &c, &r);
            } else {
                trigger_single_apply(&c, &r);
            }
        });
    }

    row_rc
}

fn format_update_subtitle(item: &AvailableAssetUpdate) -> String {
    let mut sub = format!("{} → {}", item.current_version, item.target_version);
    if let Some(ref summary) = item.change_summary {
        let trimmed = summary.trim();
        if !trimmed.is_empty() {
            sub.push_str(" · ");
            sub.push_str(trimmed);
        }
    }
    if let Some(bytes) = item.download_size_bytes {
        let formatted = boxxy_store::format_byte_size(bytes);
        if !formatted.is_empty() {
            sub.push_str(" · ");
            sub.push_str(&formatted);
        }
    }
    sub
}

fn sync_row_widgets(row_rc: &DialogRowWidgets) {
    match row_rc.lifecycle.get() {
        RowLifecycle::Pending => {
            row_rc.spinner.set_visible(false);
            row_rc.done_badge.set_visible(false);
            row_rc.update_btn.set_label("Update");
            row_rc.update_btn.set_visible(true);
            row_rc.update_btn.set_sensitive(true);
            row_rc.checkbox.set_sensitive(true);
            row_rc.row.set_subtitle(&row_rc.default_subtitle);
        }
        RowLifecycle::Applying => {
            row_rc.spinner.set_visible(true);
            row_rc.done_badge.set_visible(false);
            row_rc.update_btn.set_visible(false);
            row_rc.checkbox.set_sensitive(false);
        }
        RowLifecycle::Applied => {
            row_rc.spinner.set_visible(false);
            row_rc.update_btn.set_visible(false);
            row_rc.done_badge.set_visible(true);
            row_rc.checkbox.set_active(false);
            row_rc.checkbox.set_sensitive(false);
        }
        RowLifecycle::Failed => {
            row_rc.spinner.set_visible(false);
            row_rc.done_badge.set_visible(false);
            row_rc.update_btn.set_label("Retry");
            row_rc.update_btn.set_visible(true);
            row_rc.update_btn.set_sensitive(true);
            row_rc.checkbox.set_sensitive(true);
        }
    }
}

fn sync_header_and_footer(ctrl: &DialogController) {
    let rows = ctrl.rows.borrow();
    if rows.is_empty() {
        ctrl.footer_hint_lbl.set_text("");
        ctrl.update_selected_btn.set_visible(false);
        return;
    }

    let mut pending_or_failed = 0usize;
    let mut applying = 0usize;
    let mut applied = 0usize;
    let mut checked = 0usize;

    for row_rc in rows.values() {
        match row_rc.lifecycle.get() {
            RowLifecycle::Pending | RowLifecycle::Failed => {
                pending_or_failed += 1;
                if row_rc.checkbox.is_active() {
                    checked += 1;
                }
            }
            RowLifecycle::Applying => applying += 1,
            RowLifecycle::Applied => applied += 1,
        }
    }

    if applying > 0 {
        ctrl.status_label.set_text(&format!(
            "Updating {applying} {}…",
            if applying == 1 { "asset" } else { "assets" }
        ));
    } else if pending_or_failed == 0 {
        ctrl.status_label
            .set_text("All updates installed successfully.");
    } else if pending_or_failed == 1 {
        ctrl.status_label.set_text("1 asset update available.");
    } else {
        ctrl.status_label
            .set_text(&format!("{pending_or_failed} asset updates available."));
    }

    if applied > 0 && pending_or_failed > 0 {
        ctrl.footer_hint_lbl
            .set_text(&format!("{applied} updated · {pending_or_failed} remaining"));
    } else if applied > 0 {
        ctrl.footer_hint_lbl.set_text(&format!("{applied} updated"));
    } else if checked < pending_or_failed {
        ctrl.footer_hint_lbl
            .set_text(&format!("{checked} of {pending_or_failed} selected"));
    } else {
        ctrl.footer_hint_lbl.set_text("");
    }

    if pending_or_failed == 0 && applying == 0 {
        ctrl.update_selected_btn.set_visible(false);
    } else {
        ctrl.update_selected_btn.set_visible(true);
        ctrl.update_selected_btn
            .set_sensitive(applying == 0 && checked > 0);
        if applying > 0 {
            ctrl.update_selected_btn.set_label("Updating…");
        } else if checked == pending_or_failed && checked > 1 {
            ctrl.update_selected_btn
                .set_label(&format!("Update All ({checked})"));
        } else if checked > 0 {
            ctrl.update_selected_btn
                .set_label(&format!("Update Selected ({checked})"));
        } else {
            ctrl.update_selected_btn.set_label("Update Selected");
        }
    }
}

fn confirm_single_local_overwrite(
    anchor: &gtk::Button,
    ctrl: &Rc<DialogController>,
    row_rc: &Rc<DialogRowWidgets>,
) {
    let alert = adw::AlertDialog::new(
        Some(&format!("Overwrite Local Edits to {}?", row_rc.update.display_name)),
        Some(
            "Local package files were modified. Updating will replace package files with the new version while preserving custom color and custom avatar overrides.",
        ),
    );
    alert.add_response("cancel", "Cancel");
    alert.add_response("update", "Update Anyway");
    alert.set_response_appearance("update", adw::ResponseAppearance::Suggested);
    alert.set_default_response(Some("cancel"));
    alert.set_close_response("cancel");

    let ctrl_weak = Rc::downgrade(ctrl);
    let row_weak = Rc::downgrade(row_rc);
    alert.connect_response(None, move |_, resp| {
        if resp == "update"
            && let (Some(c), Some(r)) = (ctrl_weak.upgrade(), row_weak.upgrade())
        {
            trigger_single_apply(&c, &r);
        }
    });
    alert.present(Some(anchor));
}

fn trigger_single_apply(ctrl: &Rc<DialogController>, row_rc: &Rc<DialogRowWidgets>) {
    row_rc.lifecycle.set(RowLifecycle::Applying);
    row_rc.row.set_subtitle("Starting update…");
    sync_row_widgets(row_rc);
    sync_header_and_footer(ctrl);

    let svc = ensure_asset_updater_initialized().clone();
    let key = row_rc.update.key.clone();
    boxxy_sys_utils::runtime().spawn(async move {
        let _ = svc.apply_one(&key).await;
    });
}

fn run_batch_update(ctrl: &Rc<DialogController>) {
    let keys_to_apply: Vec<AssetKey> = {
        let ordered = ctrl.ordered_keys.borrow();
        let rows = ctrl.rows.borrow();
        let mut selected = Vec::new();
        for key in ordered.iter() {
            if let Some(row_rc) = rows.get(key)
                && matches!(
                    row_rc.lifecycle.get(),
                    RowLifecycle::Pending | RowLifecycle::Failed
                )
                && row_rc.checkbox.is_active()
            {
                row_rc.lifecycle.set(RowLifecycle::Applying);
                row_rc.row.set_subtitle("Queued for update…");
                sync_row_widgets(row_rc);
                selected.push(key.clone());
            }
        }
        selected
    };

    if keys_to_apply.is_empty() {
        return;
    }
    sync_header_and_footer(ctrl);

    let svc = ensure_asset_updater_initialized().clone();
    boxxy_sys_utils::runtime().spawn(async move {
        let _ = svc.apply_many(keys_to_apply).await;
    });
}

fn navigate_to_manage_target(
    anchor: &impl IsA<gtk::Widget>,
    dialog: &adw::Dialog,
    tx: &async_channel::Sender<AppInput>,
    target: &ManualManageTarget,
) {
    match target {
        ManualManageTarget::BoxxyStoreCharacters { slug } => {
            dialog.close();
            let _ = tx.send_blocking(AppInput::OpenStore {
                initial_tab: Some("characters".to_string()),
                focus_slug: Some(slug.clone()),
            });
        }
        ManualManageTarget::BoxxyStoreThemes { .. } => {
            dialog.close();
            let _ = tx.send_blocking(AppInput::OpenStore {
                initial_tab: Some("themes".to_string()),
                focus_slug: None,
            });
        }
        ManualManageTarget::PreferencesPage { page_id } => {
            dialog.close();
            let _ = tx.send_blocking(AppInput::OpenPreferencesPage(page_id.clone()));
        }
        ManualManageTarget::ExternalUrl { url } => {
            launch_external_url(anchor, url);
        }
    }
}

fn launch_external_url(widget: &impl IsA<gtk::Widget>, url: &str) {
    let parent = widget.root().and_then(|r| r.downcast::<gtk::Window>().ok());
    gtk::UriLauncher::new(url).launch(parent.as_ref(), gio::Cancellable::NONE, |_| {});
}

fn load_local_avatar_async(avatar: &adw::Avatar, path: PathBuf) {
    let avatar_weak = avatar.downgrade();
    glib::spawn_future_local(async move {
        let bytes_opt = boxxy_sys_utils::runtime()
            .spawn_blocking(move || std::fs::read(&path).ok())
            .await
            .ok()
            .flatten();
        let (Some(av), Some(bytes)) = (avatar_weak.upgrade(), bytes_opt) else {
            return;
        };
        if let Ok(tex) = gdk::Texture::from_bytes(&glib::Bytes::from_owned(bytes)) {
            av.set_custom_image(Some(&tex));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gtk4::test]
    fn asset_updates_ui_xml_parses_and_exposes_required_widgets() {
        let _ = adw::init();
        let xml = include_str!("../../../../resources/ui/asset_updates_dialog.ui");
        assert!(
            !xml.contains(" & "),
            "UI XML must not contain raw unescaped ampersands"
        );
        let builder = gtk::Builder::from_string(xml);
        assert!(builder.object::<adw::Dialog>("asset_updates_dialog").is_some());
        assert!(builder.object::<gtk::Stack>("state_stack").is_some());
        assert!(builder.object::<gtk::Box>("groups_container").is_some());
        assert!(builder.object::<gtk::Button>("update_selected_btn").is_some());
    }
}
