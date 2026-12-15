//! Unified **Asset Updates** tab controller (`updates` page inside `resources/ui/store_dialog.ui`).
//!
//! Displays and applies updates across all registered [`boxxy_asset_updater::AssetUpdateProvider`]s
//! (Boxxy Store packages, Desktop Integrations, and future add-ons) directly inside `BoxxyStoreDialog`.

use crate::schema::{SkillCatalogItem, ThemeCatalogItem};
use crate::ui::common::skill_category_icon_name;
use boxxy_asset_updater::{
    AssetCategory, AssetIcon, AssetKey, AssetUpdateEvent, AssetUpdateService, AvailableAssetUpdate,
    CheckTrigger, ManualManageTarget, PostUpdateAction,
};
use boxxy_themes::ColorDot;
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

type StringCallbackSlot = Rc<RefCell<Option<Rc<dyn Fn(String)>>>>;
type VoidCallbackSlot = Rc<RefCell<Option<Rc<dyn Fn()>>>>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum RowLifecycle {
    Pending,
    Applying,
    Applied,
    Failed,
}

struct UpdateRowWidgets {
    update: AvailableAssetUpdate,
    default_subtitle: String,
    row: adw::ActionRow,
    checkbox: gtk::CheckButton,
    spinner: adw::Spinner,
    update_btn: gtk::Button,
    done_badge: gtk::Label,
    lifecycle: Cell<RowLifecycle>,
}

pub(super) struct UpdatesTabController {
    dialog: adw::Dialog,
    main_stack: adw::ViewStack,
    toast_overlay: adw::ToastOverlay,
    updates_stack_page: adw::ViewStackPage,
    status_label: gtk::Label,
    refresh_btn: gtk::Button,
    relogin_banner: gtk::Box,
    relogin_banner_lbl: gtk::Label,
    state_stack: gtk::Stack,
    groups_container: gtk::Box,
    footer_hint_lbl: gtk::Label,
    apply_btn: gtk::Button,
    done_btn: gtk::Button,

    rows: RefCell<HashMap<AssetKey, Rc<UpdateRowWidgets>>>,
    ordered_keys: RefCell<Vec<AssetKey>>,
    checking: Cell<bool>,
    visited: Cell<bool>,

    on_focus_character: Rc<dyn Fn(&str)>,
    on_focus_theme: Rc<dyn Fn(&str)>,
    on_focus_skill: Rc<dyn Fn(&str)>,
    on_switch_tab: Rc<dyn Fn(&str)>,
    on_open_preferences_page: StringCallbackSlot,
    on_tab_visited: VoidCallbackSlot,
}

impl UpdatesTabController {
    #[allow(clippy::too_many_arguments)]
    pub(super) fn from_builder(
        builder: &gtk::Builder,
        dialog: &adw::Dialog,
        main_stack: &adw::ViewStack,
        toast_overlay: &adw::ToastOverlay,
        refresh_btn: &gtk::Button,
        done_btn: &gtk::Button,
        on_focus_character: Rc<dyn Fn(&str)>,
        on_focus_theme: Rc<dyn Fn(&str)>,
        on_focus_skill: Rc<dyn Fn(&str)>,
        on_switch_tab: Rc<dyn Fn(&str)>,
    ) -> Rc<Self> {
        let updates_stack_page: adw::ViewStackPage = builder.object("updates_stack_page").unwrap();
        let status_label: gtk::Label = builder.object("updates_status_label").unwrap();
        let relogin_banner: gtk::Box = builder.object("updates_relogin_banner").unwrap();
        let relogin_banner_lbl: gtk::Label = builder.object("updates_relogin_banner_lbl").unwrap();
        let state_stack: gtk::Stack = builder.object("updates_state_stack").unwrap();
        let groups_container: gtk::Box = builder.object("updates_groups_container").unwrap();
        let footer_hint_lbl: gtk::Label = builder.object("updates_footer_hint_lbl").unwrap();
        let apply_btn: gtk::Button = builder.object("updates_apply_btn").unwrap();
        let empty_browse_btn: gtk::Button = builder.object("updates_empty_browse_btn").unwrap();
        let empty_integrations_btn: gtk::Button =
            builder.object("updates_empty_integrations_btn").unwrap();

        let ctrl = Rc::new(Self {
            dialog: dialog.clone(),
            main_stack: main_stack.clone(),
            toast_overlay: toast_overlay.clone(),
            updates_stack_page,
            status_label,
            refresh_btn: refresh_btn.clone(),
            relogin_banner,
            relogin_banner_lbl,
            state_stack,
            groups_container,
            footer_hint_lbl,
            apply_btn: apply_btn.clone(),
            done_btn: done_btn.clone(),
            rows: RefCell::new(HashMap::new()),
            ordered_keys: RefCell::new(Vec::new()),
            checking: Cell::new(false),
            visited: Cell::new(false),
            on_focus_character,
            on_focus_theme,
            on_focus_skill,
            on_switch_tab,
            on_open_preferences_page: Rc::new(RefCell::new(None)),
            on_tab_visited: Rc::new(RefCell::new(None)),
        });

        {
            let ctrl_weak = Rc::downgrade(&ctrl);
            empty_browse_btn.connect_clicked(move |_| {
                if let Some(c) = ctrl_weak.upgrade() {
                    (c.on_switch_tab)("characters");
                }
            });
        }

        {
            let ctrl_weak = Rc::downgrade(&ctrl);
            empty_integrations_btn.connect_clicked(move |_| {
                if let Some(c) = ctrl_weak.upgrade() {
                    c.open_preferences_page("integrations");
                }
            });
        }

        {
            let ctrl_weak = Rc::downgrade(&ctrl);
            apply_btn.connect_clicked(move |_| {
                if let Some(c) = ctrl_weak.upgrade() {
                    Self::run_batch_update(&c);
                }
            });
        }

        {
            let ctrl_weak = Rc::downgrade(&ctrl);
            dialog.connect_closed(move |_| {
                if let Some(c) = ctrl_weak.upgrade()
                    && c.visited.get()
                    && let Some(svc) = AssetUpdateService::try_global().cloned()
                {
                    // Acknowledge updates only when the user actually viewed the Asset Updates tab,
                    // so closing Store after browsing Characters alone never suppresses new alerts.
                    boxxy_sys_utils::runtime().spawn(async move {
                        svc.acknowledge_all_current().await;
                    });
                }
            });
        }

        Self::spawn_event_listener(&ctrl);

        if let Some(svc) = AssetUpdateService::try_global() {
            let snap = svc.snapshot();
            Self::set_badge_count(&ctrl, snap.available.len());
            if snap.has_completed_check {
                Self::populate_updates_list(&ctrl, &snap.available);
            }
        } else {
            ctrl.status_label
                .set_text("All installed Store packages and desktop integrations are up to date.");
            ctrl.state_stack.set_visible_child_name("empty");
        }

        ctrl
    }

    pub(super) fn set_open_preferences_callback<F: Fn(String) + 'static>(&self, cb: F) {
        *self.on_open_preferences_page.borrow_mut() = Some(Rc::new(cb));
    }

    pub(super) fn set_tab_visited_callback<F: Fn() + 'static>(&self, cb: F) {
        *self.on_tab_visited.borrow_mut() = Some(Rc::new(cb));
    }

    pub(super) const fn is_checking(&self) -> bool {
        self.checking.get()
    }

    pub(super) fn is_updates_tab_active(&self) -> bool {
        self.main_stack.visible_child_name().as_deref() == Some("updates")
    }

    /// Fallback badge setter used only in isolated unit tests where `AssetUpdateService`
    /// was not globally initialized.
    pub(super) fn set_fallback_character_updates_badge(&self, count: u32) {
        if AssetUpdateService::try_global().is_none() {
            self.updates_stack_page.set_badge_number(count);
            self.updates_stack_page.set_needs_attention(count > 0);
        }
    }

    /// Invoked whenever `main_stack` switches to or away from `"updates"`.
    pub(super) fn sync_for_visible_tab(self: &Rc<Self>, force_check: bool) {
        let on_updates = self.is_updates_tab_active();
        if on_updates {
            self.visited.set(true);
            if let Some(cb) = self.on_tab_visited.borrow().clone() {
                cb();
            }

            if let Some(svc) = AssetUpdateService::try_global() {
                let snap = svc.snapshot();
                if force_check || !snap.has_completed_check {
                    self.trigger_manual_check();
                } else if (self.rows.borrow().is_empty() && !snap.available.is_empty())
                    || (!self.has_applying_or_settled_rows()
                        && self.rows.borrow().len() != snap.available.len())
                {
                    Self::populate_updates_list(self, &snap.available);
                }
            }
        }
        Self::sync_header_and_footer(self);
    }

    pub(super) fn trigger_manual_check(self: &Rc<Self>) {
        if self.checking.get() {
            return;
        }
        let Some(svc) = AssetUpdateService::try_global().cloned() else {
            self.status_label
                .set_text("All installed Store packages and desktop integrations are up to date.");
            self.state_stack.set_visible_child_name("empty");
            Self::sync_header_and_footer(self);
            return;
        };

        self.checking.set(true);
        if self.is_updates_tab_active() {
            self.refresh_btn.set_sensitive(false);
        }
        self.status_label
            .set_text("Checking installed Store packages and desktop integrations…");
        if self.rows.borrow().is_empty() || !self.has_applying_or_settled_rows() {
            self.state_stack.set_visible_child_name("loading");
        }

        let ctrl_weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let snap = boxxy_sys_utils::runtime()
                .spawn(async move { svc.check_all(CheckTrigger::Manual).await })
                .await
                .ok();

            let Some(c) = ctrl_weak.upgrade() else {
                return;
            };
            c.checking.set(false);
            if c.is_updates_tab_active() {
                c.refresh_btn.set_sensitive(true);
            }

            if let Some(snapshot) = snap {
                Self::populate_updates_list(&c, &snapshot.available);
            }
        });
    }

    fn open_preferences_page(&self, page_id: &str) {
        self.dialog.close();
        if let Some(cb) = self.on_open_preferences_page.borrow().clone() {
            cb(page_id.to_string());
        }
    }

    fn has_applying_or_settled_rows(&self) -> bool {
        self.rows.borrow().values().any(|r| {
            matches!(
                r.lifecycle.get(),
                RowLifecycle::Applying | RowLifecycle::Applied
            )
        })
    }

    fn set_badge_count(ctrl: &Self, count: usize) {
        let badge = u32::try_from(count).unwrap_or(u32::MAX);
        ctrl.updates_stack_page.set_badge_number(badge);
        ctrl.updates_stack_page.set_needs_attention(badge > 0);
    }

    fn spawn_event_listener(ctrl: &Rc<Self>) {
        let Some(svc) = AssetUpdateService::try_global() else {
            return;
        };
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
                Self::handle_service_event(&c, ev);
            }
        });
    }

    fn handle_service_event(ctrl: &Rc<Self>, event: AssetUpdateEvent) {
        match event {
            AssetUpdateEvent::AssetProgress { key, message } => {
                if let Some(row_rc) = ctrl.rows.borrow().get(&key).cloned() {
                    row_rc.lifecycle.set(RowLifecycle::Applying);
                    row_rc.row.set_subtitle(&message);
                    sync_row_widgets(&row_rc);
                    Self::sync_header_and_footer(ctrl);
                }
            }
            AssetUpdateEvent::AssetApplied { key, outcome } => {
                if let PostUpdateAction::WaylandReloginRecommended { reason } = outcome.post_action
                {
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
                    Self::sync_header_and_footer(ctrl);
                }
            }
            AssetUpdateEvent::AssetFailed { key, error } => {
                if let Some(row_rc) = ctrl.rows.borrow().get(&key).cloned() {
                    row_rc.lifecycle.set(RowLifecycle::Failed);
                    row_rc.row.set_subtitle(&format!("Update failed — {error}"));
                    sync_row_widgets(&row_rc);
                    Self::sync_header_and_footer(ctrl);
                    let toast = adw::Toast::new(&format!(
                        "Failed updating {}: {error}",
                        row_rc.update.display_name
                    ));
                    toast.set_use_markup(false);
                    ctrl.toast_overlay.add_toast(toast);
                }
            }
            AssetUpdateEvent::SnapshotUpdated(snap) => {
                Self::set_badge_count(ctrl, snap.available.len());
                // When the user is on another tab (e.g. updated a character inside Characters)
                // or no rows have settled yet, refresh the list immediately. During active applies
                // on the Asset Updates tab, keep settled "Updated" rows steady under the cursor.
                if !ctrl.checking.get()
                    && (!ctrl.is_updates_tab_active() || !ctrl.has_applying_or_settled_rows())
                {
                    Self::populate_updates_list(ctrl, &snap.available);
                }
            }
        }
    }

    fn populate_updates_list(ctrl: &Rc<Self>, items: &[AvailableAssetUpdate]) {
        while let Some(child) = ctrl.groups_container.first_child() {
            ctrl.groups_container.remove(&child);
        }
        ctrl.rows.borrow_mut().clear();
        ctrl.ordered_keys.borrow_mut().clear();

        Self::set_badge_count(ctrl, items.len());

        if items.is_empty() {
            ctrl.status_label
                .set_text("All installed Store packages and desktop integrations are up to date.");
            ctrl.state_stack.set_visible_child_name("empty");
            Self::sync_header_and_footer(ctrl);
            return;
        }

        let svc_opt = AssetUpdateService::try_global();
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
                let already_applying = svc_opt.is_some_and(|s| s.is_applying(&item.key));
                let row_rc = Self::build_update_row(ctrl, item, already_applying);
                group.add(&row_rc.row);
                ordered.push(item.key.clone());
                row_map.insert(item.key.clone(), row_rc);
            }

            ctrl.groups_container.append(&group);
        }

        *ctrl.rows.borrow_mut() = row_map;
        *ctrl.ordered_keys.borrow_mut() = ordered;
        ctrl.state_stack.set_visible_child_name("content");
        Self::sync_header_and_footer(ctrl);
    }

    #[allow(clippy::too_many_lines)]
    fn build_update_row(
        ctrl: &Rc<Self>,
        item: &AvailableAssetUpdate,
        already_applying: bool,
    ) -> Rc<UpdateRowWidgets> {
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
        } else if item.category == AssetCategory::StoreThemes
            && let Ok(theme_item) = serde_json::from_value::<ThemeCatalogItem>(item.provider_payload.clone())
        {
            let colors = theme_item.sanitized_colors();
            let dots = colors.preview_dots();
            let grid = gtk::Grid::new();
            grid.set_row_spacing(3);
            grid.set_column_spacing(3);
            grid.set_valign(gtk::Align::Center);
            grid.attach(&ColorDot::new(dots[0], 13), 0, 0, 1, 1);
            grid.attach(&ColorDot::new(dots[1], 13), 1, 0, 1, 1);
            grid.attach(&ColorDot::new(dots[2], 13), 0, 1, 1, 1);
            grid.attach(&ColorDot::new(dots[3], 13), 1, 1, 1, 1);
            row.add_prefix(&grid);
        } else if item.category == AssetCategory::StoreSkills
            && let Ok(skill_item) =
                serde_json::from_value::<SkillCatalogItem>(item.provider_payload.clone())
        {
            let img = gtk::Image::from_icon_name(skill_category_icon_name(&skill_item.category));
            img.set_pixel_size(24);
            img.set_valign(gtk::Align::Center);
            row.add_prefix(&img);
        } else if let AssetIcon::Symbolic(icon_name) = item.icon {
            let img = gtk::Image::from_icon_name(icon_name);
            img.set_pixel_size(24);
            img.set_valign(gtk::Align::Center);
            row.add_prefix(&img);
        }

        row.add_prefix(&checkbox);

        if item.has_local_modifications {
            let mod_tooltip = if item.category == AssetCategory::StoreSkills {
                "Local skill files were edited. Updating replaces SKILL.md and manifest.toml with the new Store version."
            } else {
                "Local package files were edited. Updating replaces package files while preserving custom color and custom avatar overrides."
            };
            let mod_badge = gtk::Label::builder()
                .label("Locally modified")
                .valign(gtk::Align::Center)
                .tooltip_text(mod_tooltip)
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
            let ctrl_weak = Rc::downgrade(ctrl);
            let target = item.manage_target.clone();
            manage_btn.connect_clicked(move |btn| {
                if let Some(c) = ctrl_weak.upgrade() {
                    c.navigate_to_manage_target(btn, &target);
                }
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

        let row_rc = Rc::new(UpdateRowWidgets {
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
                    Self::sync_header_and_footer(&c);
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
                    Self::confirm_single_local_overwrite(btn, &c, &r);
                } else {
                    Self::trigger_single_apply(&c, &r);
                }
            });
        }

        row_rc
    }

    fn sync_header_and_footer(ctrl: &Self) {
        let on_updates = ctrl.is_updates_tab_active();
        let rows = ctrl.rows.borrow();

        if rows.is_empty() {
            ctrl.footer_hint_lbl.set_text("");
            ctrl.footer_hint_lbl.set_visible(on_updates);
            ctrl.apply_btn.set_visible(false);
            ctrl.done_btn.add_css_class("suggested-action");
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

        Self::set_badge_count(ctrl, pending_or_failed + applying);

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
        ctrl.footer_hint_lbl.set_visible(on_updates);

        let show_apply = on_updates && (pending_or_failed > 0 || applying > 0);
        ctrl.apply_btn.set_visible(show_apply);
        if show_apply {
            // Avoid two side-by-side accent-filled CTAs when `Update Selected` is visible.
            ctrl.done_btn.remove_css_class("suggested-action");
            ctrl.apply_btn.set_sensitive(applying == 0 && checked > 0);
            if applying > 0 {
                ctrl.apply_btn.set_label("Updating…");
            } else if checked == pending_or_failed && checked > 1 {
                ctrl.apply_btn.set_label(&format!("Update All ({checked})"));
            } else if checked > 0 {
                ctrl.apply_btn
                    .set_label(&format!("Update Selected ({checked})"));
            } else {
                ctrl.apply_btn.set_label("Update Selected");
            }
        } else {
            ctrl.done_btn.add_css_class("suggested-action");
        }
    }

    fn confirm_single_local_overwrite(
        anchor: &gtk::Button,
        ctrl: &Rc<Self>,
        row_rc: &Rc<UpdateRowWidgets>,
    ) {
        let body = if row_rc.update.category == AssetCategory::StoreSkills {
            "Local skill files were modified. Updating will replace SKILL.md and manifest.toml with the new Store version."
        } else {
            "Local package files were modified. Updating will replace package files with the new version while preserving custom color and custom avatar overrides."
        };
        let alert = adw::AlertDialog::new(
            Some(&format!(
                "Overwrite Local Edits to {}?",
                row_rc.update.display_name
            )),
            Some(body),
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
                Self::trigger_single_apply(&c, &r);
            }
        });
        alert.present(Some(anchor));
    }

    fn trigger_single_apply(ctrl: &Self, row_rc: &Rc<UpdateRowWidgets>) {
        let Some(svc) = AssetUpdateService::try_global().cloned() else {
            return;
        };
        row_rc.lifecycle.set(RowLifecycle::Applying);
        row_rc.row.set_subtitle("Starting update…");
        sync_row_widgets(row_rc);
        Self::sync_header_and_footer(ctrl);

        let key = row_rc.update.key.clone();
        boxxy_sys_utils::runtime().spawn(async move {
            let _ = svc.apply_one(&key).await;
        });
    }

    fn run_batch_update(ctrl: &Self) {
        let Some(svc) = AssetUpdateService::try_global().cloned() else {
            return;
        };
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
        Self::sync_header_and_footer(ctrl);

        boxxy_sys_utils::runtime().spawn(async move {
            let _ = svc.apply_many(keys_to_apply).await;
        });
    }

    fn navigate_to_manage_target(
        &self,
        anchor: &impl IsA<gtk::Widget>,
        target: &ManualManageTarget,
    ) {
        match target {
            ManualManageTarget::BoxxyStoreCharacters { slug } => {
                // Switch directly inside the open Store dialog with zero close/reopen flicker.
                (self.on_focus_character)(slug);
            }
            ManualManageTarget::BoxxyStoreThemes { slug } => {
                (self.on_focus_theme)(slug);
            }
            ManualManageTarget::BoxxyStoreSkills { slug } => {
                (self.on_focus_skill)(slug);
            }
            ManualManageTarget::PreferencesPage { page_id } => {
                self.open_preferences_page(page_id);
            }
            ManualManageTarget::ExternalUrl { url } => {
                launch_external_url(anchor, url);
            }
        }
    }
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
        let formatted = crate::format_byte_size(bytes);
        if !formatted.is_empty() {
            sub.push_str(" · ");
            sub.push_str(&formatted);
        }
    }
    sub
}

fn sync_row_widgets(row_rc: &UpdateRowWidgets) {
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
