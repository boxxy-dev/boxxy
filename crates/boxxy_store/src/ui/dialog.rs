//! `BoxxyStoreDialog` controller (`resources/ui/store_dialog.ui`).

use crate::client::{CatalogSource, StoreClient};
use crate::installer::{
    InstallKind, classify_catalog_items, install_character_tarball, remove_installed_character,
};
use crate::schema::{
    CANONICAL_CHARACTERS_WEB_URL, CANONICAL_SKILLS_WEB_URL, CANONICAL_STORE_WEB_URL,
    CANONICAL_THEMES_WEB_URL, CharacterCatalogItem, CharactersCatalog, LocalInstallState,
};
use crate::ui::banner::StoreTextureCache;
use crate::ui::common::{
    StatusFilter, StoreSkillHost, StoreThemeHost, apply_row_badge, launch_directory, launch_uri,
    show_store_toast,
};
use crate::ui::detail::DetailView;
use crate::ui::skills::SkillsTabController;
use crate::ui::themes::ThemesTabController;
use crate::ui::updates::UpdatesTabController;
use boxxy_claw_protocol::skill_loader::get_skills_dir;
use boxxy_themes::app_theme::ensure_app_themes_dir;
use gtk4 as gtk;
use gtk4::glib;
use gtk4::pango;
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;

const STANDALONE_UNIVERSE_KEY: &str = "_standalone";

type VoidCallbackSlot = Rc<RefCell<Option<Rc<dyn Fn()>>>>;
type BadgeCallbackSlot = RefCell<Option<Rc<dyn Fn(u32)>>>;

struct RowEntry {
    item: CharacterCatalogItem,
    haystack: String,
    row: gtk::ListBoxRow,
    subtitle_lbl: gtk::Label,
    badge_lbl: gtk::Label,
}

struct StoreDialogState {
    client: StoreClient,
    tex_cache: StoreTextureCache,
    main_stack: adw::ViewStack,
    toast_overlay: adw::ToastOverlay,
    status_banner: gtk::Box,
    status_banner_lbl: gtk::Label,
    search_entry: gtk::SearchEntry,
    status_filter_group: adw::ToggleGroup,
    universe_dropdown: gtk::DropDown,
    refresh_btn: gtk::Button,
    characters_body_stack: gtk::Stack,
    error_detail_lbl: gtk::Label,
    list_stack: gtk::Stack,
    empty_list_lbl: gtk::Label,
    character_list: gtk::ListBox,
    character_detail_card: gtk::Box,
    store_footer_links_box: gtk::Box,
    browse_web_link_lbl: gtk::Label,
    open_folder_link_lbl: gtk::Label,
    update_all_btn: gtk::Button,
    detail: DetailView,

    rows: RefCell<Vec<RowEntry>>,
    local_states: RefCell<HashMap<String, LocalInstallState>>,
    busy_slugs: RefCell<HashSet<String>>,
    universe_keys: RefCell<Vec<String>>,
    selected_slug: RefCell<Option<String>>,
    fetch_gen: Cell<u64>,
    is_fetching_catalog: Cell<bool>,
    is_syncing_list: Cell<bool>,
    is_syncing_universe: Cell<bool>,
    theme_auto_updatable_count: Cell<u32>,
    theme_total_updates_count: Cell<u32>,
    skill_auto_updatable_count: Cell<u32>,
    skill_total_updates_count: Cell<u32>,
    on_catalog_mutated: VoidCallbackSlot,
    fallback_updates_badge: BadgeCallbackSlot,
}

/// Native GTK4 / Libadwaita Boxxy Store browser dialog (`Characters`, `Themes`, `Skills`, and `Asset Updates`).
#[derive(Clone)]
pub struct BoxxyStoreDialog {
    dialog: adw::Dialog,
    main_stack: adw::ViewStack,
    state: Rc<StoreDialogState>,
    themes: Rc<ThemesTabController>,
    skills: Rc<SkillsTabController>,
    updates: Rc<UpdatesTabController>,
}

impl Default for BoxxyStoreDialog {
    fn default() -> Self {
        Self::new()
    }
}

impl BoxxyStoreDialog {
    #[must_use]
    pub fn new() -> Self {
        Self::with_client(StoreClient::new())
    }

    /// Constructs a `BoxxyStoreDialog` backed by `client`.
    ///
    /// # Panics
    /// Panics if `/dev/boxxy/BoxxyTerminal/ui/store_dialog.ui` is missing from `GResources`.
    #[must_use]
    #[allow(clippy::too_many_lines)]
    pub fn with_client(client: StoreClient) -> Self {
        adw::Avatar::ensure_type();
        adw::WrapBox::ensure_type();
        adw::ToggleGroup::ensure_type();
        adw::Toggle::ensure_type();

        let builder = gtk::Builder::from_resource("/dev/boxxy/BoxxyTerminal/ui/store_dialog.ui");
        let dialog: adw::Dialog = builder.object("store_dialog").unwrap();
        let toast_overlay: adw::ToastOverlay = builder.object("toast_overlay").unwrap();
        let main_stack: adw::ViewStack = builder.object("main_stack").unwrap();
        let status_banner: gtk::Box = builder.object("status_banner").unwrap();
        let status_banner_lbl: gtk::Label = builder.object("status_banner_lbl").unwrap();
        let banner_retry_btn: gtk::Button = builder.object("banner_retry_btn").unwrap();
        let search_entry: gtk::SearchEntry = builder.object("search_entry").unwrap();
        let status_filter_group: adw::ToggleGroup = builder.object("status_filter_group").unwrap();
        let universe_dropdown: gtk::DropDown = builder.object("universe_dropdown").unwrap();
        let refresh_btn: gtk::Button = builder.object("refresh_btn").unwrap();
        let characters_body_stack: gtk::Stack = builder.object("characters_body_stack").unwrap();
        let error_detail_lbl: gtk::Label = builder.object("error_detail_lbl").unwrap();
        let error_retry_btn: gtk::Button = builder.object("error_retry_btn").unwrap();
        let list_stack: gtk::Stack = builder.object("list_stack").unwrap();
        let empty_list_lbl: gtk::Label = builder.object("empty_list_lbl").unwrap();
        let character_list: gtk::ListBox = builder.object("character_list").unwrap();
        let character_detail_card: gtk::Box = builder.object("character_detail_card").unwrap();
        let store_footer_links_box: gtk::Box = builder.object("store_footer_links_box").unwrap();
        let browse_web_link_lbl: gtk::Label = builder.object("browse_web_link_lbl").unwrap();
        let open_chars_folder_link_lbl: gtk::Label =
            builder.object("open_chars_folder_link_lbl").unwrap();
        let update_all_btn: gtk::Button = builder.object("update_all_btn").unwrap();
        let done_btn: gtk::Button = builder.object("done_btn").unwrap();

        browse_web_link_lbl.set_cursor_from_name(Some("pointer"));
        open_chars_folder_link_lbl.set_cursor_from_name(Some("pointer"));

        universe_dropdown.set_model(Some(&gtk::StringList::new(&["All Universes"])));

        let detail = DetailView::from_builder(&builder);

        let state = Rc::new(StoreDialogState {
            client: client.clone(),
            tex_cache: StoreTextureCache::new(),
            main_stack: main_stack.clone(),
            toast_overlay: toast_overlay.clone(),
            status_banner,
            status_banner_lbl,
            search_entry: search_entry.clone(),
            status_filter_group: status_filter_group.clone(),
            universe_dropdown: universe_dropdown.clone(),
            refresh_btn: refresh_btn.clone(),
            characters_body_stack,
            error_detail_lbl,
            list_stack,
            empty_list_lbl,
            character_list: character_list.clone(),
            character_detail_card,
            store_footer_links_box,
            browse_web_link_lbl: browse_web_link_lbl.clone(),
            open_folder_link_lbl: open_chars_folder_link_lbl.clone(),
            update_all_btn: update_all_btn.clone(),
            detail,
            rows: RefCell::new(Vec::new()),
            local_states: RefCell::new(HashMap::new()),
            busy_slugs: RefCell::new(HashSet::new()),
            universe_keys: RefCell::new(vec!["all".to_string()]),
            selected_slug: RefCell::new(None),
            fetch_gen: Cell::new(0),
            is_fetching_catalog: Cell::new(false),
            is_syncing_list: Cell::new(false),
            is_syncing_universe: Cell::new(false),
            theme_auto_updatable_count: Cell::new(0),
            theme_total_updates_count: Cell::new(0),
            skill_auto_updatable_count: Cell::new(0),
            skill_total_updates_count: Cell::new(0),
            on_catalog_mutated: Rc::new(RefCell::new(None)),
            fallback_updates_badge: RefCell::new(None),
        });

        let themes = ThemesTabController::from_builder(
            &builder,
            client.clone(),
            &main_stack,
            &toast_overlay,
            &refresh_btn,
        );
        let skills = SkillsTabController::from_builder(
            &builder,
            client,
            &main_stack,
            &toast_overlay,
            &refresh_btn,
        );

        {
            let st_weak = Rc::downgrade(&state);
            let themes_weak = Rc::downgrade(&themes);
            themes.set_counters_changed_callback(move || {
                if let (Some(st), Some(th)) = (st_weak.upgrade(), themes_weak.upgrade()) {
                    st.theme_auto_updatable_count.set(th.auto_updatable_count());
                    st.theme_total_updates_count.set(th.total_updates_count());
                    Self::sync_badges_and_counters(&st);
                }
            });
        }
        {
            let st_weak = Rc::downgrade(&state);
            themes.set_catalog_mutated_callback(move || {
                if let Some(st) = st_weak.upgrade()
                    && let Some(cb) = st.on_catalog_mutated.borrow().clone()
                {
                    cb();
                }
            });
        }
        {
            let st_weak = Rc::downgrade(&state);
            let skills_weak = Rc::downgrade(&skills);
            skills.set_counters_changed_callback(move || {
                if let (Some(st), Some(sk)) = (st_weak.upgrade(), skills_weak.upgrade()) {
                    st.skill_auto_updatable_count.set(sk.auto_updatable_count());
                    st.skill_total_updates_count.set(sk.total_updates_count());
                    Self::sync_badges_and_counters(&st);
                }
            });
        }
        {
            let st_weak = Rc::downgrade(&state);
            skills.set_catalog_mutated_callback(move || {
                if let Some(st) = st_weak.upgrade()
                    && let Some(cb) = st.on_catalog_mutated.borrow().clone()
                {
                    cb();
                }
            });
        }

        let updates = {
            let st_weak = Rc::downgrade(&state);
            let on_focus_character: Rc<dyn Fn(&str)> = Rc::new(move |slug| {
                if let Some(st) = st_weak.upgrade() {
                    Self::focus_character_in_state(&st, slug);
                }
            });
            let themes_weak = Rc::downgrade(&themes);
            let on_focus_theme: Rc<dyn Fn(&str)> = Rc::new(move |slug| {
                if let Some(th) = themes_weak.upgrade() {
                    th.focus_theme(slug);
                }
            });
            let skills_weak = Rc::downgrade(&skills);
            let on_focus_skill: Rc<dyn Fn(&str)> = Rc::new(move |slug| {
                if let Some(sk) = skills_weak.upgrade() {
                    sk.focus_skill(slug);
                }
            });
            let stack_weak = main_stack.downgrade();
            let on_switch_tab: Rc<dyn Fn(&str)> = Rc::new(move |tab| {
                if let Some(stack) = stack_weak.upgrade() {
                    stack.set_visible_child_name(tab);
                }
            });
            UpdatesTabController::from_builder(
                &builder,
                &dialog,
                &main_stack,
                &toast_overlay,
                &refresh_btn,
                &done_btn,
                on_focus_character,
                on_focus_theme,
                on_focus_skill,
                on_switch_tab,
            )
        };

        {
            let updates_weak = Rc::downgrade(&updates);
            *state.fallback_updates_badge.borrow_mut() = Some(Rc::new(move |count| {
                if let Some(u) = updates_weak.upgrade() {
                    u.set_fallback_character_updates_badge(count);
                }
            }));
        }

        Self::wire_controls(
            &dialog,
            &state,
            &themes,
            &skills,
            &updates,
            &banner_retry_btn,
            &error_retry_btn,
            &search_entry,
            &status_filter_group,
            &universe_dropdown,
            &refresh_btn,
            &character_list,
            &browse_web_link_lbl,
            &open_chars_folder_link_lbl,
            &update_all_btn,
            &done_btn,
        );

        {
            let refresh_weak = refresh_btn.downgrade();
            let st_weak = Rc::downgrade(&state);
            let themes_weak = Rc::downgrade(&themes);
            let skills_weak = Rc::downgrade(&skills);
            let updates_weak = Rc::downgrade(&updates);
            main_stack.connect_visible_child_name_notify(move |stack| {
                let visible = stack.visible_child_name();
                let tab = visible.as_deref();
                if tab == Some("themes")
                    && let Some(th) = themes_weak.upgrade()
                {
                    th.ensure_loaded();
                }
                if tab == Some("skills")
                    && let Some(sk) = skills_weak.upgrade()
                {
                    sk.ensure_loaded();
                }
                if let Some(btn) = refresh_weak.upgrade() {
                    match tab {
                        Some("characters") => {
                            btn.set_visible(true);
                            btn.set_tooltip_text(Some("Refresh characters catalog from Boxxy Store"));
                            let busy = st_weak.upgrade().is_some_and(|s| s.is_fetching_catalog.get());
                            btn.set_sensitive(!busy);
                        }
                        Some("themes") => {
                            btn.set_visible(true);
                            btn.set_tooltip_text(Some("Refresh themes catalog from Boxxy Store"));
                            let busy = themes_weak.upgrade().is_some_and(|t| t.is_fetching());
                            btn.set_sensitive(!busy);
                        }
                        Some("skills") => {
                            btn.set_visible(true);
                            btn.set_tooltip_text(Some("Refresh skills catalog from Boxxy Store"));
                            let busy = skills_weak.upgrade().is_some_and(|sk| sk.is_fetching());
                            btn.set_sensitive(!busy);
                        }
                        Some("updates") => {
                            btn.set_visible(true);
                            btn.set_tooltip_text(Some("Check again for asset updates"));
                            let busy = updates_weak.upgrade().is_some_and(|u| u.is_checking());
                            btn.set_sensitive(!busy);
                        }
                        _ => {
                            btn.set_visible(false);
                        }
                    }
                }
                if let Some(st) = st_weak.upgrade() {
                    Self::sync_footer_links_for_tab(&st, tab);
                    Self::sync_badges_and_counters(&st);
                }
                if let Some(u) = updates_weak.upgrade() {
                    u.sync_for_visible_tab(false);
                }
            });
        }

        Self::sync_footer_links_for_tab(&state, Some("characters"));
        Self::spawn_live_registry_listener(&dialog, &state);
        Self::trigger_catalog_fetch(&state, false);

        Self {
            dialog,
            main_stack,
            state,
            themes,
            skills,
            updates,
        }
    }

    /// Selects the visible tab (`"characters"`, `"themes"`, `"skills"`, or `"updates"`).
    pub fn set_visible_tab(&self, tab_name: &str) {
        self.main_stack.set_visible_child_name(tab_name);
    }

    /// Switches directly to the unified **Asset Updates** tab, optionally forcing an immediate
    /// manual update check across all providers.
    pub fn open_asset_updates(&self, force_check: bool) {
        if self.main_stack.visible_child_name().as_deref() == Some("updates") {
            self.updates.sync_for_visible_tab(force_check);
        } else {
            self.main_stack.set_visible_child_name("updates");
            if force_check {
                self.updates.trigger_manual_check();
            }
        }
    }

    /// Deep-links into the Characters catalog and focuses `slug` (immediately if loaded, or
    /// automatically once the in-flight catalog fetch completes).
    pub fn focus_character(&self, slug: &str) {
        Self::focus_character_in_state(&self.state, slug);
    }

    /// Deep-links into the Themes catalog and focuses `slug` (triggering the initial catalog
    /// fetch if needed).
    pub fn focus_theme(&self, slug: &str) {
        self.themes.focus_theme(slug);
    }

    /// Deep-links into the Skills catalog and focuses `slug` (triggering the initial catalog
    /// fetch if needed).
    pub fn focus_skill(&self, slug: &str) {
        self.skills.focus_skill(slug);
    }

    /// Wires decoupled host callbacks for inspecting and applying active Boxxy app themes
    /// and terminal ANSI palettes.
    pub fn set_theme_host(&self, host: StoreThemeHost) {
        self.themes.set_theme_host(host);
    }

    /// Wires decoupled host callbacks for inspecting and toggling `Settings.disabled_skills`.
    pub fn set_skill_host(&self, host: StoreSkillHost) {
        self.skills.set_skill_host(host);
    }

    /// Refreshes active-theme, active-palette, and enabled-skill badges when preferences change
    /// externally while the Store dialog is open.
    pub fn notify_external_settings_changed(&self) {
        self.themes.refresh_active_theme_ui();
        self.skills.refresh_skill_enabled_ui();
    }

    fn sync_footer_links_for_tab(state: &StoreDialogState, tab: Option<&str>) {
        match tab {
            Some("themes") => {
                state.store_footer_links_box.set_visible(true);
                state
                    .browse_web_link_lbl
                    .set_label("Browse boxxy.dev/store/themes ↗");
                state
                    .open_folder_link_lbl
                    .set_label("Open Themes Folder");
                state.open_folder_link_lbl.set_tooltip_text(Some(
                    "Open your local themes directory in your file manager",
                ));
            }
            Some("skills") => {
                state.store_footer_links_box.set_visible(true);
                state
                    .browse_web_link_lbl
                    .set_label("Browse boxxy.dev/store/skills ↗");
                state
                    .open_folder_link_lbl
                    .set_label("Open Skills Folder");
                state.open_folder_link_lbl.set_tooltip_text(Some(
                    "Open your local skills directory in your file manager",
                ));
            }
            Some("updates") => {
                state.store_footer_links_box.set_visible(false);
            }
            _ => {
                state.store_footer_links_box.set_visible(true);
                state
                    .browse_web_link_lbl
                    .set_label("Browse boxxy.dev/store ↗");
                state
                    .open_folder_link_lbl
                    .set_label("Open Characters Folder");
                state.open_folder_link_lbl.set_tooltip_text(Some(
                    "Open your local characters directory in your file manager",
                ));
            }
        }
    }

    fn focus_character_in_state(state: &Rc<StoreDialogState>, slug: &str) {
        let trimmed = slug.trim();
        if trimmed.is_empty() {
            return;
        }
        state.main_stack.set_visible_child_name("characters");
        *state.selected_slug.borrow_mut() = Some(trimmed.to_string());
        if !state.search_entry.text().is_empty() {
            state.search_entry.set_text("");
        }
        if state.status_filter_group.active_name().as_deref() != Some("all") {
            state.status_filter_group.set_active_name(Some("all"));
        }
        if state.universe_dropdown.selected() != 0 {
            state.universe_dropdown.set_selected(0);
        }
        if !state.rows.borrow().is_empty() {
            Self::apply_filters(state);
            if let Some(item) = Self::current_selected_item(state) {
                Self::refresh_selected_detail(state, &item);
            }
        }
    }

    /// Registers a callback invoked when an Asset Updates row requests navigating to a
    /// Preferences page (e.g. `"integrations"`).
    pub fn connect_open_preferences_page<F: Fn(String) + 'static>(&self, cb: F) {
        self.updates.set_open_preferences_callback(cb);
    }

    /// Registers a callback invoked whenever the user switches to the **Asset Updates** tab.
    pub fn connect_updates_tab_visited<F: Fn() + 'static>(&self, cb: F) {
        self.updates.set_tab_visited_callback(cb);
    }

    /// Registers a callback invoked whenever an install, update, or removal mutates the local
    /// characters folder.
    pub fn connect_catalog_mutated<F: Fn() + 'static>(&self, cb: F) {
        *self.state.on_catalog_mutated.borrow_mut() = Some(Rc::new(cb));
    }

    /// Registers a callback invoked when the dialog closes.
    pub fn connect_closed<F: Fn() + 'static>(&self, cb: F) {
        self.dialog.connect_closed(move |_| cb());
    }

    pub fn present(&self, parent: Option<&impl IsA<gtk::Widget>>) {
        if let Some(parent_widget) = parent {
            let root = parent_widget
                .root()
                .map(Cast::upcast::<gtk::Widget>)
                .unwrap_or_else(|| parent_widget.as_ref().clone());
            let parent_w = root.width();
            let parent_h = root.height();
            if parent_w > 0 {
                let target_width = (parent_w - 40).clamp(600, 1100);
                self.dialog.set_content_width(target_width);
            }
            if parent_h > 0 {
                let target_height = (parent_h - 40).max(300);
                self.dialog.set_content_height(target_height);
            }
        }
        self.dialog.present(parent);
    }

    pub fn close(&self) {
        self.dialog.close();
    }

    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    fn wire_controls(
        dialog: &adw::Dialog,
        state: &Rc<StoreDialogState>,
        themes: &Rc<ThemesTabController>,
        skills: &Rc<SkillsTabController>,
        updates: &Rc<UpdatesTabController>,
        banner_retry_btn: &gtk::Button,
        error_retry_btn: &gtk::Button,
        search_entry: &gtk::SearchEntry,
        status_filter_group: &adw::ToggleGroup,
        universe_dropdown: &gtk::DropDown,
        refresh_btn: &gtk::Button,
        character_list: &gtk::ListBox,
        browse_web_link_lbl: &gtk::Label,
        open_chars_folder_link_lbl: &gtk::Label,
        update_all_btn: &gtk::Button,
        done_btn: &gtk::Button,
    ) {
        let dialog_done = dialog.clone();
        done_btn.connect_clicked(move |_| {
            dialog_done.close();
        });

        {
            let st_weak = Rc::downgrade(state);
            let themes_weak = Rc::downgrade(themes);
            let skills_weak = Rc::downgrade(skills);
            let updates_weak = Rc::downgrade(updates);
            refresh_btn.connect_clicked(move |_| {
                let active_tab = st_weak
                    .upgrade()
                    .and_then(|st| st.main_stack.visible_child_name());
                match active_tab.as_deref() {
                    Some("updates") => {
                        if let Some(u) = updates_weak.upgrade() {
                            u.trigger_manual_check();
                        }
                    }
                    Some("themes") => {
                        if let Some(th) = themes_weak.upgrade() {
                            th.trigger_fetch(true);
                        }
                    }
                    Some("skills") => {
                        if let Some(sk) = skills_weak.upgrade() {
                            sk.trigger_fetch(true);
                        }
                    }
                    Some("characters") => {
                        if let Some(st) = st_weak.upgrade() {
                            Self::trigger_catalog_fetch(&st, true);
                        }
                    }
                    _ => {}
                }
            });
        }
        {
            let st_weak = Rc::downgrade(state);
            banner_retry_btn.connect_clicked(move |_| {
                if let Some(st) = st_weak.upgrade() {
                    Self::trigger_catalog_fetch(&st, true);
                }
            });
        }
        {
            let st_weak = Rc::downgrade(state);
            error_retry_btn.connect_clicked(move |_| {
                if let Some(st) = st_weak.upgrade() {
                    Self::trigger_catalog_fetch(&st, true);
                }
            });
        }

        {
            let st_weak = Rc::downgrade(state);
            search_entry.connect_search_changed(move |_| {
                if let Some(st) = st_weak.upgrade() {
                    Self::apply_filters(&st);
                }
            });
        }
        {
            let st_weak = Rc::downgrade(state);
            status_filter_group.connect_active_name_notify(move |_| {
                if let Some(st) = st_weak.upgrade() {
                    Self::apply_filters(&st);
                }
            });
        }
        {
            let st_weak = Rc::downgrade(state);
            universe_dropdown.connect_selected_notify(move |_| {
                if let Some(st) = st_weak.upgrade() {
                    if st.is_syncing_universe.get() {
                        return;
                    }
                    Self::apply_filters(&st);
                }
            });
        }

        {
            let st_weak = Rc::downgrade(state);
            character_list.connect_row_selected(move |_, opt_row| {
                let Some(st) = st_weak.upgrade() else {
                    return;
                };
                if st.is_syncing_list.get() {
                    return;
                }
                let Some(row) = opt_row else {
                    return;
                };
                let idx = usize::try_from(row.index()).ok();
                let selected_item = idx.and_then(|i| st.rows.borrow().get(i).map(|r| r.item.clone()));
                if let Some(item) = selected_item {
                    *st.selected_slug.borrow_mut() = Some(item.slug.clone());
                    Self::refresh_selected_detail(&st, &item);
                }
            });
        }

        // Primary Install / Update button
        {
            let st_weak = Rc::downgrade(state);
            state
                .detail
                .primary_action_btn
                .connect_clicked(move |btn| {
                    let Some(st) = st_weak.upgrade() else {
                        return;
                    };
                    let Some(item) = Self::current_selected_item(&st) else {
                        return;
                    };
                    let local_state = st
                        .local_states
                        .borrow()
                        .get(&item.slug)
                        .cloned()
                        .unwrap_or(LocalInstallState::NotInstalled);

                    if let LocalInstallState::UpdateAvailable {
                        modified_locally: true,
                        ..
                    } = local_state
                    {
                        Self::confirm_overwrite_local_edits(btn, &st, item);
                    } else {
                        Self::run_install_or_update(&st, item);
                    }
                });
        }

        // Remove button
        {
            let st_weak = Rc::downgrade(state);
            state.detail.remove_btn.connect_clicked(move |btn| {
                let Some(st) = st_weak.upgrade() else {
                    return;
                };
                let Some(item) = Self::current_selected_item(&st) else {
                    return;
                };
                let local_slug = st
                    .local_states
                    .borrow()
                    .get(&item.slug)
                    .and_then(LocalInstallState::local_slug)
                    .unwrap_or(item.slug.as_str())
                    .to_string();
                Self::confirm_and_remove_character(btn, &st, item, local_slug);
            });
        }

        // View on Web button
        {
            let st_weak = Rc::downgrade(state);
            state.detail.web_detail_btn.connect_clicked(move |btn| {
                if let Some(st) = st_weak.upgrade()
                    && let Some(item) = Self::current_selected_item(&st)
                {
                    launch_uri(btn, &item.web_detail_url());
                }
            });
        }

        // Tab-aware Batch Update All button (Characters vs Themes vs Skills)
        {
            let st_weak = Rc::downgrade(state);
            let themes_weak = Rc::downgrade(themes);
            let skills_weak = Rc::downgrade(skills);
            update_all_btn.connect_clicked(move |_| {
                let Some(st) = st_weak.upgrade() else {
                    return;
                };
                match st.main_stack.visible_child_name().as_deref() {
                    Some("themes") => {
                        if let Some(th) = themes_weak.upgrade() {
                            th.run_update_all();
                        }
                        return;
                    }
                    Some("skills") => {
                        if let Some(sk) = skills_weak.upgrade() {
                            sk.run_update_all();
                        }
                        return;
                    }
                    _ => {}
                }
                let candidates: Vec<CharacterCatalogItem> = {
                    let rows = st.rows.borrow();
                    let states = st.local_states.borrow();
                    let busy = st.busy_slugs.borrow();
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
                    Self::run_install_or_update(&st, item);
                }
            });
        }

        // Tab-aware Footer links
        {
            let click = gtk::GestureClick::new();
            let lbl_for_uri = browse_web_link_lbl.clone();
            let st_weak = Rc::downgrade(state);
            click.connect_released(move |_, _, _, _| {
                let tab = st_weak
                    .upgrade()
                    .and_then(|st| st.main_stack.visible_child_name());
                let target_url = match tab.as_deref() {
                    Some("themes") => CANONICAL_THEMES_WEB_URL,
                    Some("skills") => CANONICAL_SKILLS_WEB_URL,
                    Some("characters") => CANONICAL_CHARACTERS_WEB_URL,
                    _ => CANONICAL_STORE_WEB_URL,
                };
                launch_uri(&lbl_for_uri, target_url);
            });
            browse_web_link_lbl.add_controller(click);
        }
        {
            let click = gtk::GestureClick::new();
            let lbl_for_dir = open_chars_folder_link_lbl.clone();
            let st_weak = Rc::downgrade(state);
            click.connect_released(move |_, _, _, _| {
                let Some(st) = st_weak.upgrade() else {
                    return;
                };
                let visible_tab = st.main_stack.visible_child_name();
                match visible_tab.as_deref() {
                    Some("themes") => {
                        let lbl_weak = lbl_for_dir.downgrade();
                        let st_inner = Rc::downgrade(&st);
                        glib::spawn_future_local(async move {
                            let dir = boxxy_sys_utils::runtime()
                                .spawn_blocking(ensure_app_themes_dir)
                                .await
                                .unwrap_or_else(|_| boxxy_sys_utils::get_config_dir().join("themes"));
                            if let Some(lbl) = lbl_weak.upgrade() {
                                launch_directory(&lbl, dir, move |msg| {
                                    if let Some(s) = st_inner.upgrade() {
                                        show_store_toast(&s.toast_overlay, msg);
                                    }
                                });
                            }
                        });
                    }
                    Some("skills") => {
                        let st_inner = Rc::downgrade(&st);
                        launch_directory(&lbl_for_dir, get_skills_dir(), move |msg| {
                            if let Some(s) = st_inner.upgrade() {
                                show_store_toast(&s.toast_overlay, msg);
                            }
                        });
                    }
                    _ => {
                        if let Ok(dir) = boxxy_claw_protocol::character_loader::get_characters_dir()
                        {
                            let st_inner = Rc::downgrade(&st);
                            launch_directory(&lbl_for_dir, dir, move |msg| {
                                if let Some(s) = st_inner.upgrade() {
                                    show_store_toast(&s.toast_overlay, msg);
                                }
                            });
                        }
                    }
                }
            });
            open_chars_folder_link_lbl.add_controller(click);
        }
    }

    fn spawn_live_registry_listener(dialog: &adw::Dialog, state: &Rc<StoreDialogState>) {
        let mut rx = boxxy_claw_protocol::characters::subscribe_registry_changes();
        let dialog_weak = dialog.downgrade();
        let st_weak = Rc::downgrade(state);

        glib::spawn_future_local(async move {
            while rx.changed().await.is_ok() {
                let (Some(_dlg), Some(st)) = (dialog_weak.upgrade(), st_weak.upgrade()) else {
                    break;
                };
                Self::reclassify_local_states_async(&st);
            }
        });
    }

    fn trigger_catalog_fetch(state: &Rc<StoreDialogState>, force_refresh: bool) {
        let fetch_seq = state.fetch_gen.get().wrapping_add(1);
        state.fetch_gen.set(fetch_seq);
        state.is_fetching_catalog.set(true);
        if state.main_stack.visible_child_name().as_deref() == Some("characters") {
            state.refresh_btn.set_sensitive(false);
        }

        if state.rows.borrow().is_empty() {
            state.characters_body_stack.set_visible_child_name("loading");
        }

        let client = state.client.clone();
        let st_weak = Rc::downgrade(state);

        glib::spawn_future_local(async move {
            let fetch_res = client.fetch_characters_catalog(force_refresh).await;
            let Some(st) = st_weak.upgrade() else {
                return;
            };
            if st.fetch_gen.get() != fetch_seq {
                return;
            }
            st.is_fetching_catalog.set(false);
            if st.main_stack.visible_child_name().as_deref() == Some("characters") {
                st.refresh_btn.set_sensitive(true);
            }

            match fetch_res {
                Ok(fetched) => {
                    let items_for_scan = fetched.catalog.items.clone();
                    let local_states = boxxy_sys_utils::runtime()
                        .spawn_blocking(move || classify_catalog_items(&items_for_scan))
                        .await
                        .unwrap_or_default();

                    if st.fetch_gen.get() != fetch_seq {
                        return;
                    }
                    Self::populate_catalog(&st, fetched.catalog, &fetched.source, local_states);
                }
                Err(err) => {
                    if st.rows.borrow().is_empty() {
                        st.error_detail_lbl.set_text(&err.to_string());
                        st.characters_body_stack.set_visible_child_name("error");
                    } else {
                        st.status_banner_lbl
                            .set_text(&format!("Refresh failed ({err}) — showing cached catalog."));
                        st.status_banner.set_visible(true);
                    }
                }
            }
        });
    }

    #[allow(clippy::too_many_lines)]
    fn populate_catalog(
        state: &Rc<StoreDialogState>,
        catalog: CharactersCatalog,
        source: &CatalogSource,
        local_states: HashMap<String, LocalInstallState>,
    ) {
        match source {
            CatalogSource::OfflineCache { .. } => {
                state
                    .status_banner_lbl
                    .set_text("Offline — showing cached Boxxy Store catalog.");
                state.status_banner.set_visible(true);
            }
            CatalogSource::NetworkFresh | CatalogSource::CacheNotModified => {
                state.status_banner.set_visible(false);
            }
        }

        // Populate universe dropdown while preserving active selection if still present
        let prev_universe_key = Self::selected_universe_key(state);
        let standalone_count = catalog
            .items
            .iter()
            .filter(|i| i.universe_slug.is_none())
            .count();

        let mut labels: Vec<String> = Vec::with_capacity(catalog.universes.len() + 2);
        let mut keys: Vec<String> = Vec::with_capacity(catalog.universes.len() + 2);
        labels.push(format!("All Universes ({})", catalog.items.len()));
        keys.push("all".to_string());

        for u in &catalog.universes {
            labels.push(format!("{} ({})", u.name, u.count));
            keys.push(u.slug.clone());
        }
        if standalone_count > 0 {
            labels.push(format!("Standalone ({standalone_count})"));
            keys.push(STANDALONE_UNIVERSE_KEY.to_string());
        }

        let restored_idx = keys
            .iter()
            .position(|k| k == &prev_universe_key)
            .unwrap_or(0);
        state.is_syncing_universe.set(true);
        let label_refs: Vec<&str> = labels.iter().map(String::as_str).collect();
        state
            .universe_dropdown
            .set_model(Some(&gtk::StringList::new(&label_refs)));
        state
            .universe_dropdown
            .set_selected(u32::try_from(restored_idx).unwrap_or(0));
        state.universe_dropdown.set_visible(keys.len() > 1);
        *state.universe_keys.borrow_mut() = keys;
        state.is_syncing_universe.set(false);

        *state.local_states.borrow_mut() = local_states;

        // Rebuild left-hand list rows
        state.is_syncing_list.set(true);
        while let Some(child) = state.character_list.first_child() {
            state.character_list.remove(&child);
        }

        let mut built_rows = Vec::with_capacity(catalog.items.len());
        for item in catalog.items {
            let row = gtk::ListBoxRow::new();
            let hbox = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            hbox.set_margin_top(4);
            hbox.set_margin_bottom(4);
            hbox.set_margin_start(4);
            hbox.set_margin_end(4);

            let avatar = adw::Avatar::new(36, Some(&item.display_name), true);
            avatar.set_valign(gtk::Align::Center);
            state.tex_cache.load_avatar(
                &state.client,
                &avatar,
                &item.assets.avatar_url,
                &item.assets.avatar_sha256,
                None,
            );

            let text_box = gtk::Box::new(gtk::Orientation::Vertical, 1);
            text_box.set_valign(gtk::Align::Center);
            text_box.set_hexpand(true);

            let title_lbl = gtk::Label::new(Some(&item.display_name));
            title_lbl.set_use_markup(false);
            title_lbl.set_xalign(0.0);
            title_lbl.set_ellipsize(pango::EllipsizeMode::End);
            title_lbl.add_css_class("heading");

            let sub_text = item
                .universe
                .as_deref()
                .filter(|u| !u.trim().is_empty())
                .unwrap_or(&item.duties);
            let subtitle_lbl = gtk::Label::new(Some(sub_text));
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

            hbox.append(&avatar);
            hbox.append(&text_box);
            hbox.append(&badge_lbl);
            row.set_child(Some(&hbox));
            state.character_list.append(&row);

            let haystack = item.build_search_haystack();
            built_rows.push(RowEntry {
                item,
                haystack,
                row,
                subtitle_lbl,
                badge_lbl,
            });
        }
        *state.rows.borrow_mut() = built_rows;
        state.is_syncing_list.set(false);

        state.characters_body_stack.set_visible_child_name("content");
        Self::sync_badges_and_counters(state);
        Self::apply_filters(state);
    }

    fn reclassify_local_states_async(state: &Rc<StoreDialogState>) {
        let items: Vec<CharacterCatalogItem> = state
            .rows
            .borrow()
            .iter()
            .map(|r| r.item.clone())
            .collect();
        if items.is_empty() {
            return;
        }
        let st_weak = Rc::downgrade(state);
        glib::spawn_future_local(async move {
            let updated_states = boxxy_sys_utils::runtime()
                .spawn_blocking(move || classify_catalog_items(&items))
                .await
                .unwrap_or_default();
            let Some(st) = st_weak.upgrade() else {
                return;
            };
            *st.local_states.borrow_mut() = updated_states;
            Self::sync_badges_and_counters(&st);
            Self::apply_filters(&st);
            if let Some(item) = Self::current_selected_item(&st) {
                Self::refresh_selected_detail(&st, &item);
            }
        });
    }

    fn sync_badges_and_counters(state: &Rc<StoreDialogState>) {
        let mut updates_count: u32 = 0;
        let mut auto_updatable_count: u32 = 0;

        {
            let rows = state.rows.borrow();
            let states = state.local_states.borrow();
            let busy = state.busy_slugs.borrow();

            for entry in rows.iter() {
                let st = states
                    .get(&entry.item.slug)
                    .unwrap_or(&LocalInstallState::NotInstalled);
                let is_busy = busy.contains(&entry.item.slug);
                apply_row_badge(&entry.badge_lbl, st, is_busy, false);

                let base_sub = entry
                    .item
                    .universe
                    .as_deref()
                    .filter(|u| !u.trim().is_empty())
                    .unwrap_or(&entry.item.duties);
                entry.subtitle_lbl.set_text(base_sub);

                if let LocalInstallState::UpdateAvailable {
                    modified_locally, ..
                } = st
                {
                    updates_count = updates_count.saturating_add(1);
                    if !modified_locally && !is_busy {
                        auto_updatable_count = auto_updatable_count.saturating_add(1);
                    }
                }
            }
        }

        if let Some(cb) = state.fallback_updates_badge.borrow().clone() {
            cb(updates_count
                .saturating_add(state.theme_total_updates_count.get())
                .saturating_add(state.skill_total_updates_count.get()));
        }

        let visible_tab = state.main_stack.visible_child_name();
        let tab_auto_updatable = match visible_tab.as_deref() {
            Some("characters") => auto_updatable_count,
            Some("themes") => state.theme_auto_updatable_count.get(),
            Some("skills") => state.skill_auto_updatable_count.get(),
            _ => 0,
        };
        if tab_auto_updatable >= 2 {
            state
                .update_all_btn
                .set_label(&format!("Update All ({tab_auto_updatable})"));
            state.update_all_btn.set_visible(true);
            state.update_all_btn.set_sensitive(true);
        } else {
            state.update_all_btn.set_visible(false);
        }
    }

    fn apply_filters(state: &Rc<StoreDialogState>) {
        let query = state.search_entry.text().trim().to_lowercase();
        let tokens: Vec<&str> = query.split_whitespace().collect();
        let status_filter =
            StatusFilter::from_name(state.status_filter_group.active_name().as_deref());
        let universe_key = Self::selected_universe_key(state);

        let prev_selected = state.selected_slug.borrow().clone();
        let mut first_visible_idx: Option<usize> = None;
        let mut selected_still_visible_idx: Option<usize> = None;
        let mut visible_count = 0usize;

        {
            let rows = state.rows.borrow();
            let states = state.local_states.borrow();

            for (idx, entry) in rows.iter().enumerate() {
                let item_state = states
                    .get(&entry.item.slug)
                    .unwrap_or(&LocalInstallState::NotInstalled);

                let status_ok = match status_filter {
                    StatusFilter::All => true,
                    StatusFilter::Installed => item_state.is_installed(),
                    StatusFilter::Updates => item_state.has_update(),
                };
                let universe_ok = if universe_key == "all" {
                    true
                } else if universe_key == STANDALONE_UNIVERSE_KEY {
                    entry.item.universe_slug.is_none()
                } else {
                    entry.item.universe_slug.as_deref() == Some(universe_key.as_str())
                };
                let query_ok =
                    tokens.is_empty() || tokens.iter().all(|tok| entry.haystack.contains(tok));

                let vis = status_ok && universe_ok && query_ok;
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
                    "No Boxxy Store characters installed yet."
                }
                StatusFilter::Updates if tokens.is_empty() => {
                    "All installed characters are up to date."
                }
                _ => "No characters match your current filter.",
            };
            state.empty_list_lbl.set_text(empty_msg);
            state.list_stack.set_visible_child_name("empty");
            state.character_detail_card.set_sensitive(false);
            return;
        }

        state.list_stack.set_visible_child_name("list");
        state.character_detail_card.set_sensitive(true);

        let target_idx = selected_still_visible_idx.or(first_visible_idx);
        if let Some(idx) = target_idx {
            let (row_to_select, item_to_bind, slug_changed) = {
                let rows = state.rows.borrow();
                let r = &rows[idx];
                let changed = prev_selected.as_deref() != Some(r.item.slug.as_str());
                (r.row.clone(), r.item.clone(), changed)
            };

            let needs_detail_bind = state.character_list.selected_row().is_none()
                || slug_changed
                || prev_selected.is_none();
            state.is_syncing_list.set(true);
            state.character_list.select_row(Some(&row_to_select));
            state.is_syncing_list.set(false);

            if needs_detail_bind {
                *state.selected_slug.borrow_mut() = Some(item_to_bind.slug.clone());
                Self::refresh_selected_detail(state, &item_to_bind);
            }
        }
    }

    fn selected_universe_key(state: &StoreDialogState) -> String {
        let idx = state.universe_dropdown.selected() as usize;
        state
            .universe_keys
            .borrow()
            .get(idx)
            .cloned()
            .unwrap_or_else(|| "all".to_string())
    }

    fn current_selected_item(state: &StoreDialogState) -> Option<CharacterCatalogItem> {
        let slug = state.selected_slug.borrow().clone()?;
        state
            .rows
            .borrow()
            .iter()
            .find(|r| r.item.slug == slug)
            .map(|r| r.item.clone())
    }

    fn refresh_selected_detail(state: &StoreDialogState, item: &CharacterCatalogItem) {
        let local_state = state
            .local_states
            .borrow()
            .get(&item.slug)
            .cloned()
            .unwrap_or(LocalInstallState::NotInstalled);
        let is_busy = state.busy_slugs.borrow().contains(&item.slug);
        state.detail.bind_item(
            item,
            &local_state,
            is_busy,
            &state.client,
            &state.tex_cache,
        );
    }

    fn sync_selected_action_only(state: &StoreDialogState, slug: &str) {
        if state.selected_slug.borrow().as_deref() != Some(slug) {
            return;
        }
        let Some(item) = Self::current_selected_item(state) else {
            return;
        };
        let local_state = state
            .local_states
            .borrow()
            .get(slug)
            .cloned()
            .unwrap_or(LocalInstallState::NotInstalled);
        let is_busy = state.busy_slugs.borrow().contains(slug);
        state
            .detail
            .sync_action_controls(&item, &local_state, is_busy);
    }

    fn run_install_or_update(state: &Rc<StoreDialogState>, item: CharacterCatalogItem) {
        if !state.busy_slugs.borrow_mut().insert(item.slug.clone()) {
            return;
        }
        Self::sync_badges_and_counters(state);
        Self::sync_selected_action_only(state, &item.slug);

        let client = state.client.clone();
        let st_weak = Rc::downgrade(state);
        let slug = item.slug.clone();
        let display_name = item.display_name.clone();

        glib::spawn_future_local(async move {
            let dl_res = client
                .download_tarball_verified(
                    &item.download.tar_gz_url,
                    &item.download.tar_gz_sha256,
                    item.download.tar_gz_size,
                )
                .await;

            let outcome = match dl_res {
                Ok(tar_bytes) => {
                    let item_for_install = item.clone();
                    boxxy_sys_utils::runtime()
                        .spawn_blocking(move || {
                            let res = install_character_tarball(&item_for_install, &tar_bytes)?;
                            let reloaded =
                                boxxy_claw_protocol::character_loader::load_characters().ok();
                            Ok::<_, crate::client::StoreError>((res, reloaded))
                        })
                        .await
                        .map_err(|e| format!("Installer task panicked: {e}"))
                        .and_then(|r| r.map_err(|e| e.to_string()))
                }
                Err(e) => Err(e.to_string()),
            };

            let Some(st) = st_weak.upgrade() else {
                return;
            };
            st.busy_slugs.borrow_mut().remove(&slug);

            match outcome {
                Ok((install_info, reloaded)) => {
                    if let Some(chars) = reloaded {
                        boxxy_claw_protocol::characters::update_catalog_preserving_claims(chars);
                    }
                    st.local_states.borrow_mut().insert(
                        slug.clone(),
                        LocalInstallState::Installed {
                            local_slug: install_info.slug,
                            version: install_info.version,
                            modified_locally: false,
                        },
                    );
                    Self::sync_badges_and_counters(&st);
                    Self::apply_filters(&st);
                    Self::sync_selected_action_only(&st, &slug);

                    let msg = match install_info.kind {
                        InstallKind::FreshInstall => format!("Installed {display_name}"),
                        InstallKind::Updated => format!("Updated {display_name}"),
                    };
                    show_store_toast(&st.toast_overlay, &msg);
                    if let Some(svc) = boxxy_asset_updater::AssetUpdateService::try_global() {
                        svc.notify_asset_mutated(&crate::StoreCharactersProvider::asset_key(&slug));
                    }
                    if let Some(cb) = st.on_catalog_mutated.borrow().clone() {
                        cb();
                    }
                }
                Err(err) => {
                    log::error!("Boxxy Store install failed for '{slug}': {err}");
                    Self::sync_badges_and_counters(&st);
                    Self::sync_selected_action_only(&st, &slug);
                    show_store_toast(
                        &st.toast_overlay,
                        &format!("Failed to install {display_name}: {err}"),
                    );
                }
            }
        });
    }

    fn confirm_overwrite_local_edits(
        anchor: &gtk::Button,
        state: &Rc<StoreDialogState>,
        item: CharacterCatalogItem,
    ) {
        let alert = adw::AlertDialog::new(
            Some(&format!("Overwrite Local Edits to {}?", item.display_name)),
            Some(
                "You have local modifications in CHARACTER.toml. Updating will replace CHARACTER.toml \
                 with the new Store version while preserving your custom color and custom avatar overrides.",
            ),
        );
        alert.add_response("cancel", "Cancel");
        alert.add_response("update", "Update Character");
        alert.set_response_appearance("update", adw::ResponseAppearance::Suggested);
        alert.set_default_response(Some("cancel"));
        alert.set_close_response("cancel");

        let st_weak = Rc::downgrade(state);
        alert.connect_response(None, move |_, resp| {
            if resp == "update"
                && let Some(st) = st_weak.upgrade()
            {
                Self::run_install_or_update(&st, item.clone());
            }
        });
        alert.present(Some(anchor));
    }

    #[allow(clippy::too_many_lines)]
    fn confirm_and_remove_character(
        anchor: &gtk::Button,
        state: &Rc<StoreDialogState>,
        item: CharacterCatalogItem,
        local_slug: String,
    ) {
        let is_claimed = boxxy_claw_protocol::characters::CLAIMS_CACHE
            .load()
            .iter()
            .any(|c| c.character_id == item.id);

        let body = if is_claimed {
            format!(
                "{} is currently active in an open session. Removing this character will delete \
                 the package from your characters folder and reassign active or past sessions to \
                 another available character.",
                item.display_name
            )
        } else {
            format!(
                "Remove {} from your local characters folder? Any past conversations with this \
                 character will be reassigned to your first available character.",
                item.display_name
            )
        };

        let alert = adw::AlertDialog::new(
            Some(&format!("Remove {}?", item.display_name)),
            Some(&body),
        );
        alert.add_response("cancel", "Cancel");
        alert.add_response("remove", "Remove");
        alert.set_response_appearance("remove", adw::ResponseAppearance::Destructive);
        alert.set_default_response(Some("cancel"));
        alert.set_close_response("cancel");

        let st_weak = Rc::downgrade(state);
        let item_slug = item.slug.clone();
        let display_name = item.display_name;

        alert.connect_response(None, move |_, resp| {
            if resp != "remove" {
                return;
            }
            let Some(st) = st_weak.upgrade() else {
                return;
            };
            if !st.busy_slugs.borrow_mut().insert(item_slug.clone()) {
                return;
            }
            Self::sync_badges_and_counters(&st);
            Self::sync_selected_action_only(&st, &item_slug);

            let st_inner = Rc::downgrade(&st);
            let slug_to_remove = local_slug.clone();
            let catalog_slug = item_slug.clone();
            let name_for_toast = display_name.clone();

            glib::spawn_future_local(async move {
                let res = boxxy_sys_utils::runtime()
                    .spawn_blocking(move || {
                        remove_installed_character(&slug_to_remove)?;
                        let reloaded =
                            boxxy_claw_protocol::character_loader::load_characters().ok();
                        Ok::<_, crate::client::StoreError>(reloaded)
                    })
                    .await;

                let Some(st_done) = st_inner.upgrade() else {
                    return;
                };
                st_done.busy_slugs.borrow_mut().remove(&catalog_slug);

                match res {
                    Ok(Ok(reloaded)) => {
                        if let Some(chars) = reloaded {
                            boxxy_claw_protocol::characters::update_catalog_preserving_claims(
                                chars,
                            );
                        }
                        st_done
                            .local_states
                            .borrow_mut()
                            .insert(catalog_slug.clone(), LocalInstallState::NotInstalled);
                        Self::sync_badges_and_counters(&st_done);
                        Self::apply_filters(&st_done);
                        Self::sync_selected_action_only(&st_done, &catalog_slug);
                        show_store_toast(
                            &st_done.toast_overlay,
                            &format!("Removed {name_for_toast}"),
                        );
                        if let Some(svc) = boxxy_asset_updater::AssetUpdateService::try_global() {
                            svc.notify_asset_mutated(&crate::StoreCharactersProvider::asset_key(
                                &catalog_slug,
                            ));
                        }
                        if let Some(cb) = st_done.on_catalog_mutated.borrow().clone() {
                            cb();
                        }
                    }
                    Ok(Err(e)) => {
                        Self::sync_badges_and_counters(&st_done);
                        Self::sync_selected_action_only(&st_done, &catalog_slug);
                        show_store_toast(
                            &st_done.toast_overlay,
                            &format!("Failed to remove {name_for_toast}: {e}"),
                        );
                    }
                    Err(e) => {
                        log::error!("Remove character task panicked: {e}");
                        Self::sync_badges_and_counters(&st_done);
                        Self::sync_selected_action_only(&st_done, &catalog_slug);
                    }
                }
            });
        });

        alert.present(Some(anchor));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_dialog_ui_xml_parses_and_exposes_characters_themes_and_updates_widgets() {
        let xml = include_str!("../../../../resources/ui/store_dialog.ui");
        assert!(
            !xml.contains(" & "),
            "UI XML must not contain raw unescaped ampersands"
        );
        if adw::init().is_err() {
            return;
        }
        adw::Avatar::ensure_type();
        adw::WrapBox::ensure_type();
        adw::ToggleGroup::ensure_type();
        adw::Toggle::ensure_type();

        let builder = gtk::Builder::from_string(xml);
        assert!(builder.object::<adw::Dialog>("store_dialog").is_some());
        assert!(builder.object::<adw::ViewStack>("main_stack").is_some());
        assert!(builder.object::<adw::ViewStackPage>("characters_stack_page").is_some());
        assert!(builder.object::<adw::ViewStackPage>("themes_stack_page").is_some());
        assert!(builder.object::<gtk::Stack>("themes_body_stack").is_some());
        assert!(builder.object::<gtk::ListBox>("themes_list").is_some());
        assert!(builder.object::<gtk::Box>("theme_preview_slot").is_some());
        assert!(builder.object::<gtk::Button>("theme_primary_action_btn").is_some());
        assert!(builder.object::<gtk::Button>("theme_install_only_btn").is_some());
        assert!(builder.object::<gtk::Box>("theme_pairing_box").is_some());
        assert!(builder.object::<adw::WrapBox>("theme_swatches_wrap").is_some());
        assert!(builder.object::<adw::ViewStackPage>("skills_stack_page").is_some());
        assert!(builder.object::<gtk::Stack>("skills_body_stack").is_some());
        assert!(builder.object::<gtk::ListBox>("skills_list").is_some());
        assert!(builder.object::<gtk::DropDown>("skills_category_dropdown").is_some());
        assert!(builder.object::<gtk::Button>("skill_primary_action_btn").is_some());
        assert!(builder.object::<gtk::Button>("skill_toggle_enable_btn").is_some());
        assert!(builder.object::<gtk::Button>("skill_remove_btn").is_some());
        assert!(builder.object::<gtk::Button>("skill_open_folder_btn").is_some());
        assert!(builder.object::<adw::WrapBox>("skill_triggers_wrap").is_some());
        assert!(builder.object::<gtk::Label>("skill_instructions_lbl").is_some());
        assert!(builder.object::<adw::ViewStackPage>("updates_stack_page").is_some());
        assert!(builder.object::<gtk::Stack>("updates_state_stack").is_some());
        assert!(builder.object::<gtk::Box>("updates_groups_container").is_some());
        assert!(builder.object::<gtk::Button>("updates_apply_btn").is_some());
        assert!(builder.object::<gtk::Box>("store_footer_links_box").is_some());
        assert!(builder.object::<gtk::Label>("updates_footer_hint_lbl").is_some());
    }
}
