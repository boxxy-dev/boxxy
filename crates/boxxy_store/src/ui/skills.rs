//! `Skills` tab controller inside `BoxxyStoreDialog` (`resources/ui/store_dialog.ui`).

use crate::client::{CatalogSource, StoreClient};
use crate::installer::{
    InstallKind, classify_skill_catalog_items, install_skill_tarball, remove_installed_skill,
};
use crate::schema::{LocalInstallState, SkillCatalogItem, SkillsCatalog};
use crate::ui::common::{
    StatusFilter, StoreSkillHost, apply_skill_row_badge, launch_directory, launch_uri,
    show_store_toast, skill_category_icon_name,
};
use crate::ui::skill_detail::SkillDetailView;
use boxxy_claw_protocol::skill_loader::get_skills_dir;
use gtk4 as gtk;
use gtk4::glib;
use gtk4::pango;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

type VoidCallbackSlot = RefCell<Option<Rc<dyn Fn()>>>;

struct SkillRowEntry {
    item: SkillCatalogItem,
    haystack: String,
    row: gtk::ListBoxRow,
    badge_lbl: gtk::Label,
}

pub(super) struct SkillsTabController {
    client: StoreClient,
    main_stack: adw::ViewStack,
    toast_overlay: adw::ToastOverlay,
    refresh_btn: gtk::Button,
    status_banner: gtk::Box,
    status_banner_lbl: gtk::Label,
    search_entry: gtk::SearchEntry,
    status_filter_group: adw::ToggleGroup,
    category_dropdown: gtk::DropDown,
    body_stack: gtk::Stack,
    error_detail_lbl: gtk::Label,
    list_stack: gtk::Stack,
    empty_list_lbl: gtk::Label,
    skills_list: gtk::ListBox,
    skill_detail_card: gtk::Box,
    detail: SkillDetailView,

    rows: RefCell<Vec<SkillRowEntry>>,
    local_states: RefCell<HashMap<String, LocalInstallState>>,
    busy_slugs: RefCell<HashSet<String>>,
    category_keys: RefCell<Vec<String>>,
    selected_slug: RefCell<Option<String>>,
    fetch_gen: Cell<u64>,
    is_fetching: Cell<bool>,
    has_loaded_once: Cell<bool>,
    is_syncing_list: Cell<bool>,
    is_syncing_category: Cell<bool>,
    host: RefCell<StoreSkillHost>,
    on_counters_changed: VoidCallbackSlot,
    on_catalog_mutated: VoidCallbackSlot,
}

impl SkillsTabController {
    pub(super) fn from_builder(
        builder: &gtk::Builder,
        client: StoreClient,
        main_stack: &adw::ViewStack,
        toast_overlay: &adw::ToastOverlay,
        refresh_btn: &gtk::Button,
    ) -> Rc<Self> {
        let status_banner: gtk::Box = builder.object("skills_status_banner").unwrap();
        let status_banner_lbl: gtk::Label = builder.object("skills_status_banner_lbl").unwrap();
        let banner_retry_btn: gtk::Button = builder.object("skills_banner_retry_btn").unwrap();
        let search_entry: gtk::SearchEntry = builder.object("skills_search_entry").unwrap();
        let status_filter_group: adw::ToggleGroup =
            builder.object("skills_status_filter_group").unwrap();
        let category_dropdown: gtk::DropDown = builder.object("skills_category_dropdown").unwrap();
        let body_stack: gtk::Stack = builder.object("skills_body_stack").unwrap();
        let error_detail_lbl: gtk::Label = builder.object("skills_error_detail_lbl").unwrap();
        let error_retry_btn: gtk::Button = builder.object("skills_error_retry_btn").unwrap();
        let list_stack: gtk::Stack = builder.object("skills_list_stack").unwrap();
        let empty_list_lbl: gtk::Label = builder.object("skills_empty_list_lbl").unwrap();
        let skills_list: gtk::ListBox = builder.object("skills_list").unwrap();
        let skill_detail_card: gtk::Box = builder.object("skill_detail_card").unwrap();

        category_dropdown.set_model(Some(&gtk::StringList::new(&["All Categories"])));

        let detail = SkillDetailView::from_builder(builder);

        let ctrl = Rc::new(Self {
            client,
            main_stack: main_stack.clone(),
            toast_overlay: toast_overlay.clone(),
            refresh_btn: refresh_btn.clone(),
            status_banner,
            status_banner_lbl,
            search_entry: search_entry.clone(),
            status_filter_group: status_filter_group.clone(),
            category_dropdown: category_dropdown.clone(),
            body_stack,
            error_detail_lbl,
            list_stack,
            empty_list_lbl,
            skills_list: skills_list.clone(),
            skill_detail_card,
            detail,
            rows: RefCell::new(Vec::new()),
            local_states: RefCell::new(HashMap::new()),
            busy_slugs: RefCell::new(HashSet::new()),
            category_keys: RefCell::new(vec!["all".to_string()]),
            selected_slug: RefCell::new(None),
            fetch_gen: Cell::new(0),
            is_fetching: Cell::new(false),
            has_loaded_once: Cell::new(false),
            is_syncing_list: Cell::new(false),
            is_syncing_category: Cell::new(false),
            host: RefCell::new(StoreSkillHost::default()),
            on_counters_changed: RefCell::new(None),
            on_catalog_mutated: RefCell::new(None),
        });

        Self::wire_controls(
            &ctrl,
            &banner_retry_btn,
            &error_retry_btn,
            &search_entry,
            &status_filter_group,
            &category_dropdown,
            &skills_list,
        );

        ctrl
    }

    pub(super) fn set_skill_host(&self, host: StoreSkillHost) {
        *self.host.borrow_mut() = host;
        self.refresh_skill_enabled_ui();
    }

    pub(super) fn set_counters_changed_callback<F: Fn() + 'static>(&self, cb: F) {
        *self.on_counters_changed.borrow_mut() = Some(Rc::new(cb));
    }

    pub(super) fn set_catalog_mutated_callback<F: Fn() + 'static>(&self, cb: F) {
        *self.on_catalog_mutated.borrow_mut() = Some(Rc::new(cb));
    }

    pub(super) const fn is_fetching(&self) -> bool {
        self.is_fetching.get()
    }

    pub(super) fn ensure_loaded(self: &Rc<Self>) {
        if !self.has_loaded_once.get() && !self.is_fetching.get() {
            self.trigger_fetch(false);
        } else {
            self.reclassify_local_states_async();
        }
    }

    pub(super) fn refresh_skill_enabled_ui(&self) {
        self.sync_badges();
        if let Some(item) = self.current_selected_item() {
            self.refresh_selected_detail(&item);
        }
    }

    pub(super) fn auto_updatable_count(&self) -> u32 {
        let rows = self.rows.borrow();
        let states = self.local_states.borrow();
        let busy = self.busy_slugs.borrow();
        let mut count: u32 = 0;
        for entry in rows.iter() {
            if !busy.contains(&entry.item.slug)
                && matches!(
                    states.get(&entry.item.slug),
                    Some(LocalInstallState::UpdateAvailable {
                        modified_locally: false,
                        ..
                    })
                )
            {
                count = count.saturating_add(1);
            }
        }
        count
    }

    pub(super) fn total_updates_count(&self) -> u32 {
        let states = self.local_states.borrow();
        let mut count: u32 = 0;
        for st in states.values() {
            if st.has_update() {
                count = count.saturating_add(1);
            }
        }
        count
    }

    pub(super) fn run_update_all(self: &Rc<Self>) {
        let candidates: Vec<SkillCatalogItem> = {
            let rows = self.rows.borrow();
            let states = self.local_states.borrow();
            let busy = self.busy_slugs.borrow();
            rows.iter()
                .filter(|r| {
                    !busy.contains(&r.item.slug)
                        && matches!(
                            states.get(&r.item.slug),
                            Some(LocalInstallState::UpdateAvailable {
                                modified_locally: false,
                                ..
                            })
                        )
                })
                .map(|r| r.item.clone())
                .collect()
        };
        for item in candidates {
            self.run_install_or_update(item);
        }
    }

    pub(super) fn focus_skill(self: &Rc<Self>, slug: &str) {
        let trimmed = slug.trim();
        self.main_stack.set_visible_child_name("skills");
        if !trimmed.is_empty() {
            *self.selected_slug.borrow_mut() = Some(trimmed.to_string());
            if !self.search_entry.text().is_empty() {
                self.search_entry.set_text("");
            }
            if self.status_filter_group.active_name().as_deref() != Some("all") {
                self.status_filter_group.set_active_name(Some("all"));
            }
            if self.category_dropdown.selected() != 0 {
                self.category_dropdown.set_selected(0);
            }
        }
        if !self.has_loaded_once.get() && !self.is_fetching.get() {
            self.trigger_fetch(false);
        } else if !self.rows.borrow().is_empty() {
            self.apply_filters();
            if let Some(item) = self.current_selected_item() {
                self.refresh_selected_detail(&item);
            }
        }
    }

    pub(super) fn trigger_fetch(self: &Rc<Self>, force_refresh: bool) {
        let fetch_seq = self.fetch_gen.get().wrapping_add(1);
        self.fetch_gen.set(fetch_seq);
        self.is_fetching.set(true);
        self.has_loaded_once.set(true);
        if self.main_stack.visible_child_name().as_deref() == Some("skills") {
            self.refresh_btn.set_sensitive(false);
        }
        if self.rows.borrow().is_empty() {
            self.body_stack.set_visible_child_name("loading");
        }

        let client = self.client.clone();
        let ctrl_weak = Rc::downgrade(self);

        glib::spawn_future_local(async move {
            let fetch_res = client.fetch_skills_catalog(force_refresh).await;
            let Some(c) = ctrl_weak.upgrade() else {
                return;
            };
            if c.fetch_gen.get() != fetch_seq {
                return;
            }
            c.is_fetching.set(false);
            if c.main_stack.visible_child_name().as_deref() == Some("skills") {
                c.refresh_btn.set_sensitive(true);
            }

            match fetch_res {
                Ok(fetched) => {
                    let items_for_scan = fetched.catalog.items.clone();
                    let local_states = boxxy_sys_utils::runtime()
                        .spawn_blocking(move || classify_skill_catalog_items(&items_for_scan))
                        .await
                        .unwrap_or_default();
                    if c.fetch_gen.get() != fetch_seq {
                        return;
                    }
                    c.populate_catalog(fetched.catalog, &fetched.source, local_states);
                }
                Err(err) => {
                    if c.rows.borrow().is_empty() {
                        c.error_detail_lbl.set_text(&err.to_string());
                        c.body_stack.set_visible_child_name("error");
                    } else {
                        c.status_banner_lbl
                            .set_text(&format!("Refresh failed ({err}) — showing cached skills."));
                        c.status_banner.set_visible(true);
                    }
                }
            }
        });
    }

    #[allow(clippy::too_many_lines)]
    fn wire_controls(
        ctrl: &Rc<Self>,
        banner_retry_btn: &gtk::Button,
        error_retry_btn: &gtk::Button,
        search_entry: &gtk::SearchEntry,
        status_filter_group: &adw::ToggleGroup,
        category_dropdown: &gtk::DropDown,
        skills_list: &gtk::ListBox,
    ) {
        {
            let weak = Rc::downgrade(ctrl);
            banner_retry_btn.connect_clicked(move |_| {
                if let Some(c) = weak.upgrade() {
                    c.trigger_fetch(true);
                }
            });
        }
        {
            let weak = Rc::downgrade(ctrl);
            error_retry_btn.connect_clicked(move |_| {
                if let Some(c) = weak.upgrade() {
                    c.trigger_fetch(true);
                }
            });
        }
        {
            let weak = Rc::downgrade(ctrl);
            search_entry.connect_search_changed(move |_| {
                if let Some(c) = weak.upgrade() {
                    c.apply_filters();
                }
            });
        }
        {
            let weak = Rc::downgrade(ctrl);
            status_filter_group.connect_active_name_notify(move |_| {
                if let Some(c) = weak.upgrade() {
                    c.apply_filters();
                }
            });
        }
        {
            let weak = Rc::downgrade(ctrl);
            category_dropdown.connect_selected_notify(move |_| {
                if let Some(c) = weak.upgrade() {
                    if c.is_syncing_category.get() {
                        return;
                    }
                    c.apply_filters();
                }
            });
        }
        {
            let weak = Rc::downgrade(ctrl);
            skills_list.connect_row_selected(move |_, opt_row| {
                let Some(c) = weak.upgrade() else {
                    return;
                };
                if c.is_syncing_list.get() {
                    return;
                }
                let Some(row) = opt_row else {
                    return;
                };
                let idx = usize::try_from(row.index()).ok();
                let selected_item = idx.and_then(|i| c.rows.borrow().get(i).map(|r| r.item.clone()));
                if let Some(item) = selected_item {
                    *c.selected_slug.borrow_mut() = Some(item.slug.clone());
                    c.refresh_selected_detail(&item);
                }
            });
        }

        // Primary CTA: Install | Enable/Disable Skill | Update
        {
            let weak = Rc::downgrade(ctrl);
            ctrl.detail.primary_action_btn.connect_clicked(move |btn| {
                let Some(c) = weak.upgrade() else {
                    return;
                };
                let Some(item) = c.current_selected_item() else {
                    return;
                };
                let local_state = c
                    .local_states
                    .borrow()
                    .get(&item.slug)
                    .cloned()
                    .unwrap_or(LocalInstallState::NotInstalled);

                match local_state {
                    LocalInstallState::NotInstalled
                    | LocalInstallState::UpdateAvailable {
                        modified_locally: false,
                        ..
                    } => {
                        c.run_install_or_update(item);
                    }
                    LocalInstallState::Installed { local_slug, .. } => {
                        c.toggle_selected_skill_enabled(&item, &local_slug);
                    }
                    LocalInstallState::UpdateAvailable {
                        modified_locally: true,
                        ..
                    } => {
                        Self::confirm_overwrite_local_edits(btn, &c, item);
                    }
                    LocalInstallState::Incompatible { .. } => {}
                }
            });
        }

        // Secondary Enable/Disable button shown while an update is pending
        {
            let weak = Rc::downgrade(ctrl);
            ctrl.detail.toggle_enable_btn.connect_clicked(move |_| {
                let Some(c) = weak.upgrade() else {
                    return;
                };
                let Some(item) = c.current_selected_item() else {
                    return;
                };
                let local_slug = c
                    .local_states
                    .borrow()
                    .get(&item.slug)
                    .and_then(LocalInstallState::local_slug)
                    .unwrap_or(item.slug.as_str())
                    .to_string();
                c.toggle_selected_skill_enabled(&item, &local_slug);
            });
        }

        // Remove button
        {
            let weak = Rc::downgrade(ctrl);
            ctrl.detail.remove_btn.connect_clicked(move |btn| {
                let Some(c) = weak.upgrade() else {
                    return;
                };
                let Some(item) = c.current_selected_item() else {
                    return;
                };
                let local_slug = c
                    .local_states
                    .borrow()
                    .get(&item.slug)
                    .and_then(LocalInstallState::local_slug)
                    .unwrap_or(item.slug.as_str())
                    .to_string();
                Self::confirm_and_remove_skill(btn, &c, &item, local_slug);
            });
        }

        // Open Installed Skill Folder button
        {
            let weak = Rc::downgrade(ctrl);
            ctrl.detail.open_folder_btn.connect_clicked(move |btn| {
                let Some(c) = weak.upgrade() else {
                    return;
                };
                let Some(item) = c.current_selected_item() else {
                    return;
                };
                let local_slug = c
                    .local_states
                    .borrow()
                    .get(&item.slug)
                    .and_then(LocalInstallState::local_slug)
                    .unwrap_or(item.slug.as_str())
                    .to_string();
                let pkg_dir = get_skills_dir().join(local_slug);
                let inner_weak = Rc::downgrade(&c);
                launch_directory(btn, pkg_dir, move |msg| {
                    if let Some(s) = inner_weak.upgrade() {
                        show_store_toast(&s.toast_overlay, msg);
                    }
                });
            });
        }

        // View on Web button
        {
            let weak = Rc::downgrade(ctrl);
            ctrl.detail.web_detail_btn.connect_clicked(move |btn| {
                if let Some(c) = weak.upgrade()
                    && let Some(item) = c.current_selected_item()
                {
                    launch_uri(btn, &item.web_detail_url());
                }
            });
        }
    }

    fn toggle_selected_skill_enabled(&self, item: &SkillCatalogItem, local_slug: &str) {
        let display_name = item.effective_name();
        let (currently_enabled, set_cb) = {
            let host = self.host.borrow();
            (
                host.is_skill_enabled(local_slug, display_name),
                host.set_enabled.clone(),
            )
        };
        let Some(set_fn) = set_cb else {
            return;
        };
        let next_enabled = !currently_enabled;
        set_fn(local_slug, display_name, next_enabled);
        self.refresh_skill_enabled_ui();
        show_store_toast(
            &self.toast_overlay,
            &format!(
                "{} {display_name}",
                if next_enabled { "Enabled" } else { "Disabled" }
            ),
        );
    }

    fn populate_catalog(
        &self,
        catalog: SkillsCatalog,
        source: &CatalogSource,
        local_states: HashMap<String, LocalInstallState>,
    ) {
        match source {
            CatalogSource::OfflineCache { .. } => {
                self.status_banner_lbl
                    .set_text("Offline — showing cached Boxxy Store skills catalog.");
                self.status_banner.set_visible(true);
            }
            CatalogSource::NetworkFresh | CatalogSource::CacheNotModified => {
                self.status_banner.set_visible(false);
            }
        }

        let prev_cat_key = self.selected_category_key();
        let mut labels: Vec<String> = Vec::with_capacity(catalog.categories.len() + 1);
        let mut keys: Vec<String> = Vec::with_capacity(catalog.categories.len() + 1);
        labels.push(format!("All Categories ({})", catalog.items.len()));
        keys.push("all".to_string());

        for cat in &catalog.categories {
            labels.push(format!("{} ({})", cat.name, cat.count));
            keys.push(cat.slug.clone());
        }

        let restored_idx = keys
            .iter()
            .position(|k| k == &prev_cat_key)
            .unwrap_or(0);
        self.is_syncing_category.set(true);
        let label_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
        self.category_dropdown
            .set_model(Some(&gtk::StringList::new(&label_refs)));
        self.category_dropdown
            .set_selected(u32::try_from(restored_idx).unwrap_or(0));
        self.category_dropdown.set_visible(keys.len() > 1);
        *self.category_keys.borrow_mut() = keys;
        self.is_syncing_category.set(false);

        *self.local_states.borrow_mut() = local_states;

        self.is_syncing_list.set(true);
        while let Some(child) = self.skills_list.first_child() {
            self.skills_list.remove(&child);
        }

        let mut built_rows = Vec::with_capacity(catalog.items.len());
        for item in catalog.items {
            let row = gtk::ListBoxRow::new();
            let hbox = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            hbox.set_margin_top(5);
            hbox.set_margin_bottom(5);
            hbox.set_margin_start(4);
            hbox.set_margin_end(4);

            let icon = gtk::Image::from_icon_name(skill_category_icon_name(&item.category));
            icon.set_pixel_size(22);
            icon.set_valign(gtk::Align::Center);

            let text_box = gtk::Box::new(gtk::Orientation::Vertical, 1);
            text_box.set_valign(gtk::Align::Center);
            text_box.set_hexpand(true);

            let title_lbl = gtk::Label::new(Some(item.effective_name()));
            title_lbl.set_use_markup(false);
            title_lbl.set_xalign(0.0);
            title_lbl.set_ellipsize(pango::EllipsizeMode::End);
            title_lbl.add_css_class("heading");

            let cat_word = item.effective_category_name();
            let sub_text = if item.authors.is_empty() {
                format!("{cat_word} · v{}", item.version.trim_start_matches('v'))
            } else {
                format!("{cat_word} · by {}", item.authors.join(", "))
            };
            let subtitle_lbl = gtk::Label::new(Some(&sub_text));
            subtitle_lbl.set_use_markup(false);
            subtitle_lbl.set_xalign(0.0);
            subtitle_lbl.set_ellipsize(pango::EllipsizeMode::End);
            subtitle_lbl.add_css_class("caption");
            subtitle_lbl.add_css_class("dim-label");

            text_box.append(&title_lbl);
            text_box.append(&subtitle_lbl);

            let badge_lbl = gtk::Label::new(None);
            badge_lbl.set_use_markup(false);
            badge_lbl.set_valign(gtk::Align::Center);
            badge_lbl.set_visible(false);

            hbox.append(&icon);
            hbox.append(&text_box);
            hbox.append(&badge_lbl);
            row.set_child(Some(&hbox));
            self.skills_list.append(&row);

            let haystack = item.build_search_haystack();
            built_rows.push(SkillRowEntry {
                item,
                haystack,
                row,
                badge_lbl,
            });
        }
        *self.rows.borrow_mut() = built_rows;
        self.is_syncing_list.set(false);

        self.body_stack.set_visible_child_name("content");
        self.sync_badges();
        self.apply_filters();
    }

    pub(super) fn reclassify_local_states_async(self: &Rc<Self>) {
        let items: Vec<SkillCatalogItem> =
            self.rows.borrow().iter().map(|r| r.item.clone()).collect();
        if items.is_empty() {
            return;
        }
        let weak = Rc::downgrade(self);
        glib::spawn_future_local(async move {
            let updated = boxxy_sys_utils::runtime()
                .spawn_blocking(move || classify_skill_catalog_items(&items))
                .await
                .unwrap_or_default();
            let Some(c) = weak.upgrade() else {
                return;
            };
            *c.local_states.borrow_mut() = updated;
            c.sync_badges();
            c.apply_filters();
            if let Some(item) = c.current_selected_item() {
                c.refresh_selected_detail(&item);
            }
        });
    }

    fn sync_badges(&self) {
        {
            let rows = self.rows.borrow();
            let states = self.local_states.borrow();
            let busy = self.busy_slugs.borrow();
            let host = self.host.borrow();
            let has_enable_host = host.query_enabled.is_some();

            for entry in rows.iter() {
                let st = states
                    .get(&entry.item.slug)
                    .unwrap_or(&LocalInstallState::NotInstalled);
                let is_busy = busy.contains(&entry.item.slug);
                let local_slug = st.local_slug().unwrap_or(&entry.item.slug);
                let is_enabled = host.is_skill_enabled(local_slug, entry.item.effective_name());
                apply_skill_row_badge(
                    &entry.badge_lbl,
                    st,
                    is_busy,
                    is_enabled,
                    has_enable_host,
                );
            }
        }

        if let Some(cb) = self.on_counters_changed.borrow().clone() {
            cb();
        }
    }

    fn selected_category_key(&self) -> String {
        let idx = self.category_dropdown.selected() as usize;
        self.category_keys
            .borrow()
            .get(idx)
            .cloned()
            .unwrap_or_else(|| "all".to_string())
    }

    fn apply_filters(&self) {
        let query = self.search_entry.text().trim().to_lowercase();
        let tokens: Vec<&str> = query.split_whitespace().collect();
        let status_filter =
            StatusFilter::from_name(self.status_filter_group.active_name().as_deref());
        let category_key = self.selected_category_key();

        let prev_selected = self.selected_slug.borrow().clone();
        let mut first_visible_idx: Option<usize> = None;
        let mut selected_still_visible_idx: Option<usize> = None;
        let mut visible_count = 0usize;

        {
            let rows = self.rows.borrow();
            let states = self.local_states.borrow();

            for (idx, entry) in rows.iter().enumerate() {
                let item_state = states
                    .get(&entry.item.slug)
                    .unwrap_or(&LocalInstallState::NotInstalled);

                let status_ok = match status_filter {
                    StatusFilter::All => true,
                    StatusFilter::Installed => item_state.is_installed(),
                    StatusFilter::Updates => item_state.has_update(),
                };
                let cat_ok = category_key == "all" || entry.item.category == category_key;
                let query_ok =
                    tokens.is_empty() || tokens.iter().all(|tok| entry.haystack.contains(tok));

                let vis = status_ok && cat_ok && query_ok;
                entry.row.set_visible(vis);
                if vis {
                    visible_count += 1;
                    if first_visible_idx.is_none() {
                        first_visible_idx = Some(idx);
                    }
                    if prev_selected.as_deref() == Some(entry.item.slug.as_str()) {
                        selected_still_visible_idx = Some(idx);
                    }
                }
            }
        }

        if visible_count == 0 {
            let empty_msg = match status_filter {
                StatusFilter::Installed if tokens.is_empty() => {
                    "No Boxxy Store skills installed yet."
                }
                StatusFilter::Updates if tokens.is_empty() => {
                    "All installed skills are up to date."
                }
                _ => "No skills match your current filter.",
            };
            self.empty_list_lbl.set_text(empty_msg);
            self.list_stack.set_visible_child_name("empty");
            self.skill_detail_card.set_sensitive(false);
            return;
        }

        self.list_stack.set_visible_child_name("list");
        self.skill_detail_card.set_sensitive(true);

        let target_idx = selected_still_visible_idx.or(first_visible_idx);
        if let Some(idx) = target_idx {
            let (row_to_select, item_to_bind, slug_changed) = {
                let rows = self.rows.borrow();
                let r = &rows[idx];
                let changed = prev_selected.as_deref() != Some(r.item.slug.as_str());
                (r.row.clone(), r.item.clone(), changed)
            };

            let needs_detail_bind = self.skills_list.selected_row().is_none()
                || slug_changed
                || prev_selected.is_none();
            self.is_syncing_list.set(true);
            self.skills_list.select_row(Some(&row_to_select));
            self.is_syncing_list.set(false);

            if needs_detail_bind {
                *self.selected_slug.borrow_mut() = Some(item_to_bind.slug.clone());
                self.refresh_selected_detail(&item_to_bind);
            }
        }
    }

    fn current_selected_item(&self) -> Option<SkillCatalogItem> {
        let slug = self.selected_slug.borrow().clone()?;
        self.rows
            .borrow()
            .iter()
            .find(|r| r.item.slug == slug)
            .map(|r| r.item.clone())
    }

    fn refresh_selected_detail(&self, item: &SkillCatalogItem) {
        let local_state = self
            .local_states
            .borrow()
            .get(&item.slug)
            .cloned()
            .unwrap_or(LocalInstallState::NotInstalled);
        let is_busy = self.busy_slugs.borrow().contains(&item.slug);
        self.detail
            .bind_item(item, &local_state, is_busy, &self.host.borrow());
    }

    fn sync_selected_action_only(&self, slug: &str) {
        if self.selected_slug.borrow().as_deref() != Some(slug) {
            return;
        }
        let Some(item) = self.current_selected_item() else {
            return;
        };
        let local_state = self
            .local_states
            .borrow()
            .get(slug)
            .cloned()
            .unwrap_or(LocalInstallState::NotInstalled);
        let is_busy = self.busy_slugs.borrow().contains(slug);
        self.detail
            .sync_action_controls(&item, &local_state, is_busy, &self.host.borrow());
    }

    fn run_install_or_update(self: &Rc<Self>, item: SkillCatalogItem) {
        if !self.busy_slugs.borrow_mut().insert(item.slug.clone()) {
            return;
        }
        self.sync_badges();
        self.sync_selected_action_only(&item.slug);

        let client = self.client.clone();
        let weak = Rc::downgrade(self);
        let slug = item.slug.clone();
        let display_name = item.effective_name().to_string();

        glib::spawn_future_local(async move {
            let dl_res = client
                .download_skill_tarball_verified(
                    &item.download.tar_gz_url,
                    &item.download.tar_gz_sha256,
                    item.download.tar_gz_size,
                )
                .await;

            let outcome = match dl_res {
                Ok(tar_bytes) => {
                    let item_for_install = item.clone();
                    boxxy_sys_utils::runtime()
                        .spawn_blocking(move || install_skill_tarball(&item_for_install, &tar_bytes))
                        .await
                        .map_err(|e| format!("Skill installer task panicked: {e}"))
                        .and_then(|r| r.map_err(|e| e.to_string()))
                }
                Err(e) => Err(e.to_string()),
            };

            let Some(c) = weak.upgrade() else {
                return;
            };
            c.busy_slugs.borrow_mut().remove(&slug);

            match outcome {
                Ok(install_info) => {
                    let installed_slug = install_info.slug.clone();
                    c.local_states.borrow_mut().insert(
                        slug.clone(),
                        LocalInstallState::Installed {
                            local_slug: installed_slug.clone(),
                            version: install_info.version,
                            modified_locally: false,
                        },
                    );

                    // Ensure a freshly installed Store skill starts enabled even if an old
                    // skill with the same slug had been disabled before removal.
                    if install_info.kind == InstallKind::FreshInstall {
                        let (already_enabled, set_cb) = {
                            let host = c.host.borrow();
                            (
                                host.is_skill_enabled(&installed_slug, &display_name),
                                host.set_enabled.clone(),
                            )
                        };
                        if !already_enabled
                            && let Some(set_fn) = set_cb
                        {
                            set_fn(&installed_slug, &display_name, true);
                        }
                    }

                    if let Some(on_changed) = c.host.borrow().on_skills_changed.clone() {
                        on_changed(None);
                    }

                    c.sync_badges();
                    c.apply_filters();
                    c.sync_selected_action_only(&slug);

                    let msg = match install_info.kind {
                        InstallKind::FreshInstall => format!("Installed {display_name}"),
                        InstallKind::Updated => format!("Updated {display_name}"),
                    };
                    show_store_toast(&c.toast_overlay, &msg);

                    if let Some(svc) = boxxy_asset_updater::AssetUpdateService::try_global() {
                        svc.notify_asset_mutated(&crate::StoreSkillsProvider::asset_key(&slug));
                    }
                    if let Some(cb) = c.on_catalog_mutated.borrow().clone() {
                        cb();
                    }
                }
                Err(err) => {
                    log::error!("Boxxy Store skill install failed for '{slug}': {err}");
                    c.sync_badges();
                    c.sync_selected_action_only(&slug);
                    show_store_toast(
                        &c.toast_overlay,
                        &format!("Failed to install {display_name}: {err}"),
                    );
                }
            }
        });
    }

    fn confirm_overwrite_local_edits(
        anchor: &gtk::Button,
        ctrl: &Rc<Self>,
        item: SkillCatalogItem,
    ) {
        let title_name = item.effective_name();
        let alert = adw::AlertDialog::new(
            Some(&format!("Overwrite Local Edits to {title_name}?")),
            Some(
                "You have local modifications in SKILL.md or manifest.toml. Updating will replace \
                 those files with the new Store version.",
            ),
        );
        alert.add_response("cancel", "Cancel");
        alert.add_response("update", "Update Skill");
        alert.set_response_appearance("update", adw::ResponseAppearance::Suggested);
        alert.set_default_response(Some("cancel"));
        alert.set_close_response("cancel");

        let weak = Rc::downgrade(ctrl);
        alert.connect_response(None, move |_, resp| {
            if resp == "update"
                && let Some(c) = weak.upgrade()
            {
                c.run_install_or_update(item.clone());
            }
        });
        alert.present(Some(anchor));
    }

    fn confirm_and_remove_skill(
        anchor: &gtk::Button,
        ctrl: &Rc<Self>,
        item: &SkillCatalogItem,
        local_slug: String,
    ) {
        let display_name = item.effective_name().to_string();
        let alert = adw::AlertDialog::new(
            Some(&format!("Remove {display_name}?")),
            Some(&format!(
                "Remove {display_name} from your local skills folder?"
            )),
        );
        alert.add_response("cancel", "Cancel");
        alert.add_response("remove", "Remove");
        alert.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
        alert.set_default_response(Some("cancel"));
        alert.set_close_response("cancel");

        let weak = Rc::downgrade(ctrl);
        let catalog_slug = item.slug.clone();

        alert.connect_response(None, move |_, resp| {
            if resp != "remove" {
                return;
            }
            let Some(c) = weak.upgrade() else {
                return;
            };
            if !c.busy_slugs.borrow_mut().insert(catalog_slug.clone()) {
                return;
            }
            c.sync_badges();
            c.sync_selected_action_only(&catalog_slug);

            let inner_weak = Rc::downgrade(&c);
            let slug_to_remove = local_slug.clone();
            let slug_for_host = local_slug.clone();
            let cat_slug = catalog_slug.clone();
            let name_for_toast = display_name.clone();

            glib::spawn_future_local(async move {
                let res = boxxy_sys_utils::runtime()
                    .spawn_blocking(move || remove_installed_skill(&slug_to_remove))
                    .await;

                let Some(done) = inner_weak.upgrade() else {
                    return;
                };
                done.busy_slugs.borrow_mut().remove(&cat_slug);

                match res {
                    Ok(Ok(())) => {
                        done.local_states
                            .borrow_mut()
                            .insert(cat_slug.clone(), LocalInstallState::NotInstalled);
                        if let Some(on_changed) = done.host.borrow().on_skills_changed.clone() {
                            on_changed(Some((&slug_for_host, &name_for_toast)));
                        }
                        done.sync_badges();
                        done.apply_filters();
                        done.sync_selected_action_only(&cat_slug);
                        show_store_toast(
                            &done.toast_overlay,
                            &format!("Removed {name_for_toast}"),
                        );
                        if let Some(svc) = boxxy_asset_updater::AssetUpdateService::try_global() {
                            svc.notify_asset_mutated(&crate::StoreSkillsProvider::asset_key(
                                &cat_slug,
                            ));
                        }
                        if let Some(cb) = done.on_catalog_mutated.borrow().clone() {
                            cb();
                        }
                    }
                    Ok(Err(e)) => {
                        done.sync_badges();
                        done.sync_selected_action_only(&cat_slug);
                        show_store_toast(
                            &done.toast_overlay,
                            &format!("Failed to remove {name_for_toast}: {e}"),
                        );
                    }
                    Err(e) => {
                        log::error!("Remove skill task panicked: {e}");
                        done.sync_badges();
                        done.sync_selected_action_only(&cat_slug);
                    }
                }
            });
        });

        alert.present(Some(anchor));
    }
}
