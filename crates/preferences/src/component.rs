use crate::config::Settings;
use crate::ui_utils::{PageFilter, PageSync, SubpageHeader};
use adw::prelude::*;
use gtk4 as gtk;
use libadwaita as adw;
use std::cell::RefCell;
use std::rc::Rc;

/// Canonical `(page_name, header_title)` list for the 13 top-level Preferences categories.
pub const PREFERENCE_CATEGORIES: [(&str, &str); 13] = [
    ("appearance", "Terminal"),
    ("themes", "Themes"),
    ("shaders", "Shaders"),
    ("apis", "APIs & Subscriptions"),
    ("characters", "Characters"),
    ("integrations", "Desktop Integrations"),
    ("mcp", "MCP"),
    ("skills", "Skills"),
    ("claw_ui", "Claw UI & Sounds"),
    ("toolbox", "Toolbox & Permissions"),
    ("shortcuts", "Shortcuts"),
    ("advanced", "Advanced"),
    ("about", "About"),
];

struct NavCategory {
    page_name: &'static str,
    widget_id: &'static str,
    header_title: &'static str,
    row: gtk::ListBoxRow,
    filter: PageFilter,
}

pub struct PreferencesComponent {
    dialog: adw::Dialog,
    split_view: adw::NavigationSplitView,
    stack: adw::ViewStack,
    content_title: adw::WindowTitle,
    category_list: gtk::ListBox,
    categories: Rc<Vec<NavCategory>>,
    search_entry: gtk::SearchEntry,
    reset_subpages: Rc<dyn Fn()>,
    sync_hooks: Vec<PageSync>,
    handle_escape: Rc<dyn Fn()>,
    bound_parent_ctrl: RefCell<Option<(gtk::glib::WeakRef<gtk::Window>, gtk::EventControllerKey)>>,
}

impl Drop for PreferencesComponent {
    fn drop(&mut self) {
        if let Some((win_weak, ctrl)) = self.bound_parent_ctrl.borrow_mut().take()
            && let Some(win) = win_weak.upgrade()
        {
            win.remove_controller(&ctrl);
        }
    }
}

impl std::fmt::Debug for PreferencesComponent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PreferencesComponent")
            .finish_non_exhaustive()
    }
}

impl PreferencesComponent {
    /// Creates the Preferences dialog and initializes all category pages.
    ///
    /// # Panics
    /// Panics if the compiled `GResource` `/dev/boxxy/BoxxyTerminal/ui/preferences.ui`
    /// is missing expected template object IDs.
    #[allow(clippy::too_many_lines)]
    pub fn new<F1: Fn() + 'static, F2: Fn() + 'static>(
        on_open_themes: F1,
        on_reload_engine: F2,
    ) -> Self {
        adw::ToggleGroup::ensure_type();
        adw::Toggle::ensure_type();
        let builder = gtk::Builder::from_resource("/dev/boxxy/BoxxyTerminal/ui/preferences.ui");
        let dialog: adw::Dialog = builder.object("dialog").unwrap();
        let split_view: adw::NavigationSplitView = builder.object("split_view").unwrap();
        let stack: adw::ViewStack = builder.object("stack").unwrap();
        let content_title: adw::WindowTitle = builder.object("content_title").unwrap();
        let shaders_stack: gtk::Stack = builder.object("shaders_stack").unwrap();
        let apis_stack: gtk::Stack = builder.object("apis_stack").unwrap();
        let mcp_stack: gtk::Stack = builder.object("mcp_stack").unwrap();
        let subpage_back_btn: gtk::Button = builder.object("subpage_back_btn").unwrap();
        let subpage_header = SubpageHeader::from_builder(&builder);
        let category_list: gtk::ListBox = builder.object("category_list").unwrap();
        let search_entry: gtk::SearchEntry = builder.object("search_entry").unwrap();
        let page_shortcuts: adw::PreferencesPage = builder.object("page_shortcuts").unwrap();
        let page_about: adw::PreferencesPage = builder.object("page_about").unwrap();
        let toast_overlay: adw::ToastOverlay = builder.object("toast_overlay").unwrap();

        // Give Preferences rows ~30% less side gutter than Libadwaita's 600px default clamp.
        widen_preferences_clamps(stack.upcast_ref());

        let reset_subpages: Rc<dyn Fn()> = {
            let shaders_stack = shaders_stack.clone();
            let apis_stack = apis_stack.clone();
            let mcp_stack = mcp_stack.clone();
            let back_btn = subpage_back_btn.clone();
            Rc::new(move || {
                shaders_stack.set_visible_child_name("list");
                apis_stack.set_visible_child_name("list");
                mcp_stack.set_visible_child_name("list");
                back_btn.set_visible(false);
            })
        };

        let pop_active_subpage: Rc<dyn Fn() -> bool> = {
            let stack = stack.clone();
            let shaders_stack = shaders_stack;
            let apis_stack = apis_stack;
            let mcp_stack = mcp_stack;
            let header = subpage_header;
            Rc::new(move || match stack.visible_child_name().as_deref() {
                Some("shaders")
                    if shaders_stack.visible_child_name().as_deref() != Some("list") =>
                {
                    shaders_stack.set_visible_child_name("list");
                    header.leave("Shaders");
                    true
                }
                Some("apis") if apis_stack.visible_child_name().as_deref() != Some("list") => {
                    apis_stack.set_visible_child_name("list");
                    header.leave("APIs & Subscriptions");
                    true
                }
                Some("mcp") if mcp_stack.visible_child_name().as_deref() != Some("list") => {
                    mcp_stack.set_visible_child_name("list");
                    header.leave("MCP");
                    true
                }
                _ => false,
            })
        };

        {
            let pop_subpage = pop_active_subpage.clone();
            subpage_back_btn.connect_clicked(move |_| {
                let _ = pop_subpage();
            });
        }

        let handle_escape: Rc<dyn Fn()> = {
            let dialog = dialog.clone();
            let pop_subpage = pop_active_subpage;
            Rc::new(move || {
                if pop_subpage() {
                    return;
                }
                dialog.close();
            })
        };

        let esc_handler = gtk::EventControllerKey::new();
        esc_handler.set_propagation_phase(gtk::PropagationPhase::Capture);
        {
            let handle_escape_dialog = handle_escape.clone();
            let dialog_weak = dialog.downgrade();
            esc_handler.connect_key_pressed(move |_, keyval, _, _| {
                if keyval == gtk::gdk::Key::Escape {
                    if dialog_weak
                        .upgrade()
                        .and_then(|d| d.root())
                        .and_then(|r| r.focus())
                        .and_then(|w| w.ancestor(gtk::Popover::static_type()))
                        .is_some()
                    {
                        return gtk::glib::Propagation::Proceed;
                    }
                    handle_escape_dialog();
                    gtk::glib::Propagation::Stop
                } else {
                    gtk::glib::Propagation::Proceed
                }
            });
        }
        dialog.add_controller(esc_handler);

        // Initialize all pages and collect their sync + search filter hooks
        let (appearance_sync, appearance_filter) =
            crate::appearance::setup_appearance_page(&builder, Rc::new(on_open_themes));
        let (previews_sync, previews_filter) = crate::previews::setup_previews_page(&builder);
        let (themes_sync, themes_filter) = crate::themes_page::setup_themes_page(&builder);
        let (shaders_sync, shaders_filter) = crate::shaders_page::setup_shaders_page(&builder);
        let (apis_sync, apis_filter) = crate::apis::setup_apis_page(&builder);
        let (characters_sync, characters_filter) =
            crate::characters::setup_characters_page(&builder);
        let (integrations_sync, integrations_filter) =
            crate::integrations::setup_integrations_page(&builder);
        let (toolbox_sync, toolbox_filter) = crate::toolbox::setup_toolbox_page(&builder);
        let (mcp_sync, mcp_filter) = crate::mcp::setup_mcp_page(&builder);
        let (skills_sync, skills_filter) = crate::skills::setup_skills_page(&builder);
        let (claw_ui_sync, claw_ui_filter) = crate::claw_ui::setup_claw_ui_page(&builder);
        let (advanced_sync, advanced_filter) =
            crate::advanced::setup_advanced_page(&builder, Rc::new(on_reload_engine));
        let shortcuts_filter = crate::shortcuts::populate_shortcuts_page(&page_shortcuts);
        let (about_sync, about_filter) =
            crate::about::populate_about_page(&page_about, &toast_overlay);

        let terminal_filter: PageFilter = Box::new(move |query: &str| {
            let app_vis = appearance_filter(query);
            let prev_vis = previews_filter(query);
            app_vis || prev_vis
        });

        let sync_hooks = vec![
            appearance_sync,
            previews_sync,
            themes_sync,
            shaders_sync,
            apis_sync,
            characters_sync,
            integrations_sync,
            toolbox_sync,
            mcp_sync,
            skills_sync,
            claw_ui_sync,
            advanced_sync,
            about_sync,
        ];

        let make_cat = |page_name: &'static str,
                        widget_id: &'static str,
                        header_title: &'static str,
                        filter: PageFilter|
         -> NavCategory {
            let row: gtk::ListBoxRow = builder.object(widget_id).unwrap();
            row.set_widget_name(widget_id);
            NavCategory {
                page_name,
                widget_id,
                header_title,
                row,
                filter,
            }
        };

        let categories = Rc::new(vec![
            make_cat("appearance", "nav_appearance", "Terminal", terminal_filter),
            make_cat("themes", "nav_themes", "Themes", themes_filter),
            make_cat("shaders", "nav_shaders", "Shaders", shaders_filter),
            make_cat("apis", "nav_apis", "APIs & Subscriptions", apis_filter),
            make_cat(
                "characters",
                "nav_characters",
                "Characters",
                characters_filter,
            ),
            make_cat(
                "integrations",
                "nav_integrations",
                "Desktop Integrations",
                integrations_filter,
            ),
            make_cat("mcp", "nav_mcp", "MCP", mcp_filter),
            make_cat("skills", "nav_skills", "Skills", skills_filter),
            make_cat("claw_ui", "nav_claw_ui", "Claw UI & Sounds", claw_ui_filter),
            make_cat(
                "toolbox",
                "nav_toolbox",
                "Toolbox & Permissions",
                toolbox_filter,
            ),
            make_cat("shortcuts", "nav_shortcuts", "Shortcuts", shortcuts_filter),
            make_cat("advanced", "nav_advanced", "Advanced", advanced_filter),
            make_cat("about", "nav_about", "About", about_filter),
        ]);

        {
            let stack = stack.clone();
            let title = content_title.clone();
            let reset_subpages = reset_subpages.clone();
            let cats = categories.clone();
            category_list.connect_row_selected(move |_, selected| {
                let Some(row) = selected else { return };
                reset_subpages();
                let row_name = row.widget_name();
                if let Some(cat) = cats.iter().find(|c| c.widget_id == row_name.as_str()) {
                    title.set_title(cat.header_title);
                    stack.set_visible_child_name(cat.page_name);
                }
            });
        }

        // Real-time search filtering across all categories
        {
            let list = category_list.clone();
            let cats = categories.clone();
            search_entry.connect_search_changed(move |entry| {
                let query = entry.text().trim().to_lowercase();

                for cat in cats.iter() {
                    let visible = (cat.filter)(&query);
                    cat.row.set_visible(visible);
                }

                if list.selected_row().is_none_or(|r| !r.is_visible())
                    && let Some(first_visible) = cats.iter().find(|c| c.row.is_visible())
                {
                    list.select_row(Some(&first_visible.row));
                }
            });
        }

        // Select the first category ("Terminal") by default on creation
        if let Some(first) = categories.first() {
            category_list.select_row(Some(&first.row));
        }

        Self {
            dialog,
            split_view,
            stack,
            content_title,
            category_list,
            categories,
            search_entry,
            reset_subpages,
            sync_hooks,
            handle_escape,
            bound_parent_ctrl: RefCell::new(None),
        }
    }

    pub fn show(&self, parent: &impl IsA<gtk::Window>) {
        let parent_win: &gtk::Window = parent.upcast_ref();
        let already_bound = self
            .bound_parent_ctrl
            .borrow()
            .as_ref()
            .and_then(|(w, _)| w.upgrade())
            .is_some_and(|w| &w == parent_win);
        if !already_bound {
            if let Some((old_win_w, old_ctrl)) = self.bound_parent_ctrl.borrow_mut().take()
                && let Some(old_win) = old_win_w.upgrade()
            {
                old_win.remove_controller(&old_ctrl);
            }
            // Fallback Capture-phase Escape handler on the host GtkWindow so Escape
            // always closes Preferences even if internal focus becomes `None`.
            let win_esc = gtk::EventControllerKey::new();
            win_esc.set_propagation_phase(gtk::PropagationPhase::Capture);
            let dialog_weak = self.dialog.downgrade();
            let parent_weak = parent_win.downgrade();
            let handle_escape = self.handle_escape.clone();
            win_esc.connect_key_pressed(move |_, keyval, _, _| {
                if keyval != gtk::gdk::Key::Escape {
                    return gtk::glib::Propagation::Proceed;
                }
                let Some(dialog) = dialog_weak.upgrade() else {
                    return gtk::glib::Propagation::Proceed;
                };
                let Some(win) = parent_weak.upgrade() else {
                    return gtk::glib::Propagation::Proceed;
                };
                let is_top_dialog = win
                    .downcast_ref::<adw::ApplicationWindow>()
                    .and_then(adw::prelude::AdwApplicationWindowExt::visible_dialog)
                    .is_some_and(|d| d == dialog)
                    || win
                        .downcast_ref::<adw::Window>()
                        .and_then(adw::prelude::AdwWindowExt::visible_dialog)
                        .is_some_and(|d| d == dialog);
                if !is_top_dialog {
                    return gtk::glib::Propagation::Proceed;
                }
                // Let open popovers (e.g. AdwComboRow dropdowns) dismiss themselves first.
                if gtk::prelude::GtkWindowExt::focus(&win)
                    .and_then(|w| w.ancestor(gtk::Popover::static_type()))
                    .is_some()
                {
                    return gtk::glib::Propagation::Proceed;
                }
                handle_escape();
                gtk::glib::Propagation::Stop
            });
            parent_win.add_controller(win_esc.clone());
            *self.bound_parent_ctrl.borrow_mut() = Some((parent_win.downgrade(), win_esc));
        }

        (self.reset_subpages)();
        self.search_entry.set_text("");
        if let Some(selected) = self.category_list.selected_row() {
            let row_name = selected.widget_name();
            if let Some(cat) = self
                .categories
                .iter()
                .find(|c| c.widget_id == row_name.as_str())
            {
                self.content_title.set_title(cat.header_title);
            }
        } else if let Some(first) = self.categories.first() {
            self.category_list.select_row(Some(&first.row));
        }

        let target_width = (parent_win.width() - 40).clamp(600, 950);
        let target_height = (parent_win.height() - 40).max(300);
        self.dialog.set_content_width(target_width);
        self.dialog.set_content_height(target_height);
        self.dialog.set_focus(Some(&self.search_entry));
        if self.dialog.parent().is_none() {
            self.dialog.present(Some(parent_win));
        }
        self.search_entry.grab_focus();
    }

    #[must_use]
    pub const fn widget(&self) -> &adw::Dialog {
        &self.dialog
    }

    pub fn connect_closed<F: Fn() + 'static>(&self, f: F) {
        self.dialog.connect_closed(move |_| {
            f();
        });
    }

    pub fn show_page(&self, page_name: &str) {
        (self.reset_subpages)();
        self.search_entry.set_text("");
        if let Some(cat) = self.categories.iter().find(|c| c.page_name == page_name) {
            self.content_title.set_title(cat.header_title);
            self.category_list.select_row(Some(&cat.row));
        } else {
            self.stack.set_visible_child_name(page_name);
        }
        self.split_view.set_show_content(true);
    }

    pub fn sync_settings(&self, settings: &Settings) {
        for sync in &self.sync_hooks {
            sync(settings);
        }
    }

    pub fn hide(&self) {
        self.dialog.close();
    }
}

/// Widens internal `AdwClamp` widgets inside `AdwPreferencesPage`s from Libadwaita's
/// 600 px default to 640 px so rows gain horizontal breathing room.
fn widen_preferences_clamps(root: &gtk::Widget) {
    if let Some(clamp) = root.downcast_ref::<adw::Clamp>() {
        clamp.set_maximum_size(640);
        clamp.set_tightening_threshold(520);
    }
    let mut child = root.first_child();
    while let Some(w) = child {
        widen_preferences_clamps(&w);
        child = w.next_sibling();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn preferences_ui_xml_parses_and_exposes_pane_move_handle_toggle_group() {
        if adw::init().is_err() {
            return;
        }
        adw::ToggleGroup::ensure_type();
        adw::Toggle::ensure_type();

        let builder =
            gtk::Builder::from_string(include_str!("../../../resources/ui/preferences.ui"));
        let row: adw::PreferencesRow = builder
            .object("pane_move_handle_row")
            .expect("pane_move_handle_row must exist in preferences.ui");
        assert_eq!(row.title().as_str(), "Display Move Handle");

        let toggle_group: adw::ToggleGroup = builder
            .object("pane_move_handle_toggle")
            .expect("pane_move_handle_toggle must exist in preferences.ui");
        assert_eq!(toggle_group.n_toggles(), 3);
        assert_eq!(
            toggle_group.active_name().as_deref(),
            Some("split_panes_only")
        );
        for name in ["always", "split_panes_only", "never"] {
            assert!(
                toggle_group.toggle_by_name(name).is_some(),
                "expected toggle '{name}' in pane_move_handle_toggle"
            );
        }

        let hide_headerbar_row: adw::SwitchRow = builder
            .object("hide_headerbar_row")
            .expect("hide_headerbar_row must exist in preferences.ui");
        assert_eq!(hide_headerbar_row.title().as_str(), "Hide Header Bar");

        let (sync_appearance, filter_appearance) =
            crate::appearance::setup_appearance_page(&builder, std::rc::Rc::new(|| {}));
        let s_chrome = Settings {
            hide_headerbar: true,
            ..Default::default()
        };
        sync_appearance(&s_chrome);
        assert!(hide_headerbar_row.is_active());
        assert!(filter_appearance("chromeless"));
        assert!(filter_appearance("hide header bar"));

        let shaders_stack: gtk::Stack = builder
            .object("shaders_stack")
            .expect("shaders_stack must exist in preferences.ui");
        assert_eq!(shaders_stack.visible_child_name().as_deref(), Some("list"));
        assert!(shaders_stack.child_by_name("picker").is_some());

        let (sync_shaders, filter_shaders) = crate::shaders_page::setup_shaders_page(&builder);
        let mut s = Settings::default();
        s.background_shaders = vec!["bundled:crt_classic".to_string()];
        s.cursor_shader = Some("bundled:cursor_blaze".to_string());
        sync_shaders(&s);
        assert!(filter_shaders("crt"));

        let gnome_mcp_row: adw::ActionRow = builder
            .object("gnome_mcp_row")
            .expect("gnome_mcp_row must exist in preferences.ui");
        assert_eq!(gnome_mcp_row.title().as_str(), "GNOME MCP Server");
        let _: adw::Spinner = builder
            .object("gnome_mcp_spinner")
            .expect("gnome_mcp_spinner must exist in preferences.ui");
        let _: gtk::Button = builder
            .object("gnome_mcp_enable_btn")
            .expect("gnome_mcp_enable_btn must exist in preferences.ui");
        let _: gtk::Button = builder
            .object("gnome_mcp_action_btn")
            .expect("gnome_mcp_action_btn must exist in preferences.ui");

        let gnome_companion_row: adw::ActionRow = builder
            .object("gnome_companion_row")
            .expect("gnome_companion_row must exist in preferences.ui");
        assert_eq!(gnome_companion_row.title().as_str(), "GNOME Shell Companion");
        let _: adw::Spinner = builder
            .object("gnome_companion_spinner")
            .expect("gnome_companion_spinner must exist in preferences.ui");
        let _: gtk::Button = builder
            .object("gnome_companion_enable_btn")
            .expect("gnome_companion_enable_btn must exist in preferences.ui");
        let _: gtk::Button = builder
            .object("gnome_companion_action_btn")
            .expect("gnome_companion_action_btn must exist in preferences.ui");

        let (sync_integrations, filter_integrations) =
            crate::integrations::setup_integrations_page(&builder);
        sync_integrations(&s);
        assert!(filter_integrations("gnome mcp"));
        assert!(filter_integrations("companion"));

        let sidebar_store_btn: gtk::Button = builder
            .object("sidebar_store_btn")
            .expect("sidebar_store_btn must exist in preferences.ui");
        assert_eq!(
            sidebar_store_btn.action_name().as_deref(),
            Some("win.boxxy-store")
        );
        assert!(sidebar_store_btn.has_css_class("highlight-action"));
        assert!(sidebar_store_btn.has_css_class("pill"));
    }
}
