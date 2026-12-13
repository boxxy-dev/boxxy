use boxxy_preferences::Settings;
use gtk4::gio;
use libadwaita::prelude::*;
use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use super::close_dialog::{CloseFlowGuard, CloseScope, ResolvedCloseAction, resolve_close_action};
use crate::init::AppInit;
use crate::state::{AppInput, AppWindowInner};
use crate::ui::AppWindow;

pub fn save_window_state(inner: &mut AppWindowInner, width: i32, height: i32, is_maximized: bool) {
    inner.app_state.window_width = width;
    inner.app_state.window_height = height;
    inner.app_state.is_maximized = is_maximized;
    inner.app_state.save();
}

fn prepare_window_close(inner: &mut AppWindowInner) -> libadwaita::ApplicationWindow {
    inner.force_close.set(true);
    super::broadcast::teardown_active_toast_programmatically(inner);
    super::asset_updates::teardown_active_toast_programmatically(inner);
    inner.command_palette.unparent();
    inner.window.clone()
}

fn close_and_destroy_window(window: &libadwaita::ApplicationWindow) {
    window.close();
    // Also call `destroy()` so Libadwaita's internal `AdwDialogHost` cannot
    // swallow `close-request` while an `AdwAlertDialog` is still animating closed.
    window.destroy();
}

fn finalize_window_close(inner_ref: &Rc<RefCell<AppWindowInner>>) {
    let window = {
        let mut inner = inner_ref.borrow_mut();
        prepare_window_close(&mut inner)
    };
    close_and_destroy_window(&window);
}

pub fn handle_close_request(inner_ref: &Rc<RefCell<AppWindowInner>>, inner: &mut AppWindowInner) {
    if inner.close_in_flight.get() {
        return;
    }

    let mut pids = Vec::new();
    let mut window_pane_ids = HashSet::new();
    let mut active_claw_panes = Vec::new();
    for tab in &inner.tabs {
        pids.extend(tab.controller.get_pids());
        window_pane_ids.extend(tab.controller.get_pane_ids());
        active_claw_panes.extend(tab.controller.get_active_claw_panes());
    }

    if pids.is_empty() && window_pane_ids.is_empty() && active_claw_panes.is_empty() {
        let window = prepare_window_close(inner);
        close_and_destroy_window(&window);
        return;
    }

    let Some(guard) = CloseFlowGuard::try_acquire(&inner.close_in_flight) else {
        return;
    };

    let window = inner.window.clone();
    let tx = inner.tx.clone();
    let inner_clone = inner_ref.clone();
    gtk4::glib::spawn_future_local(async move {
        let _guard = guard;
        let action = resolve_close_action(
            &window,
            CloseScope::Window,
            &pids,
            &window_pane_ids,
            active_claw_panes,
        )
        .await;

        match action {
            ResolvedCloseAction::DetachToBackground => {
                let tabs: Vec<_> = inner_clone
                    .borrow()
                    .tabs
                    .iter()
                    .map(|t| t.controller.clone())
                    .collect();
                for tab in tabs {
                    tab.detach_on_close_sync().await;
                }
                finalize_window_close(&inner_clone);
            }
            ResolvedCloseAction::Terminate { daemon_alive } => {
                let tabs: Vec<_> = inner_clone
                    .borrow()
                    .tabs
                    .iter()
                    .map(|t| t.controller.clone())
                    .collect();
                for tab in tabs {
                    if daemon_alive {
                        tab.terminate_on_close_sync().await;
                    } else {
                        tab.mark_closed_offline();
                    }
                }
                finalize_window_close(&inner_clone);
            }
            ResolvedCloseAction::Cancel => {
                let _ = tx.send_blocking(AppInput::FocusActiveTerminal);
            }
        }
    });
}

pub fn new_window(inner: &AppWindowInner) {
    if let Some(app) =
        gio::Application::default().and_then(|a| a.downcast::<libadwaita::Application>().ok())
    {
        let working_dir = inner
            .current_settings
            .preserve_working_dir
            .then(|| inner.active_tab().and_then(|tc| tc.cwd.clone()))
            .flatten();

        AppWindow::new(
            &app,
            AppInit {
                working_dir,
                ..AppInit::new()
            },
        );
    }
}

/// Returns `true` when `prev` and `next` differ ONLY in pure window/appearance chrome
/// fields that have zero effect on the background `boxxy-agent` daemon or AI sessions.
fn only_ui_chrome_changed(prev: &Settings, next: &Settings) -> bool {
    let mut probe = prev.clone();
    probe.ai_chat_width = next.ai_chat_width;
    probe.font_size = next.font_size;
    probe.overlay_font_scale = next.overlay_font_scale;
    probe.always_show_code_blocks = next.always_show_code_blocks;
    probe.opacity = next.opacity;
    probe.frosted_glass = next.frosted_glass;
    probe.theme.clone_from(&next.theme);
    probe.app_theme_mode = next.app_theme_mode;
    probe.app_theme_id.clone_from(&next.app_theme_id);
    probe
        .custom_accent_color
        .clone_from(&next.custom_accent_color);
    probe.color_scheme = next.color_scheme;
    probe.smart_tab_naming = next.smart_tab_naming;
    probe.hide_headerbar = next.hide_headerbar;
    probe.colored_tabs = next.colored_tabs;
    probe.dim_inactive_panes = next.dim_inactive_panes;
    probe.pane_move_handle = next.pane_move_handle;
    probe.enable_broadcasts = next.enable_broadcasts;
    probe.enable_asset_update_checks = next.enable_asset_update_checks;
    probe == *next
}

/// Emits a deduplicated in-window toast with a 1-click "Select Models" action whenever
/// the mandatory global Default model transitions into a broken state (e.g. its provider
/// or API key was removed), even if an individual character's custom model is still working.
pub fn maybe_notify_broken_default_model(inner: &mut AppWindowInner) {
    let Some(reason) = inner.current_settings.default_model_broken_reason() else {
        inner.last_notified_broken_default = None;
        return;
    };
    if inner.last_notified_broken_default.as_deref() == Some(reason.as_str()) {
        return;
    }
    inner.last_notified_broken_default = Some(reason.clone());

    let toast = libadwaita::Toast::new(&format!("Default AI model is broken — {reason}"));
    toast.set_use_markup(false);
    toast.set_timeout(8);
    toast.set_button_label(Some("Select Models"));
    let tx_fix = inner.tx.clone();
    toast.connect_button_clicked(move |_| {
        let _ = tx_fix.send_blocking(AppInput::ModelSelection);
    });
    inner.toast_overlay.add_toast(toast);
}

fn sync_active_app_theme(settings: &Settings) {
    let fallback_scheme = match settings.color_scheme {
        boxxy_preferences::config::ColorScheme::Default => libadwaita::ColorScheme::Default,
        boxxy_preferences::config::ColorScheme::Light => libadwaita::ColorScheme::ForceLight,
        boxxy_preferences::config::ColorScheme::Dark => libadwaita::ColorScheme::ForceDark,
    };
    boxxy_themes::app_theme::apply_app_theme(
        settings.app_theme_mode == boxxy_preferences::AppThemeMode::Boxxy,
        &settings.app_theme_id,
        settings.custom_accent_color.as_deref(),
        fallback_scheme,
    );
}

pub fn settings_changed(inner: &mut AppWindowInner, settings: Settings) {
    // Always let `apply_app_theme` inspect the active theme before the struct-equality fast path:
    // `Settings::notify_changed()` fires without mutating `settings.json` when a Themes v2 package
    // or `.toml` file updates in-place on disk, while `COMMUNITY_CACHE` + `LAST_APPLIED_STATE`
    // make unchanged calls an O(1) zero-I/O no-op.
    if settings.app_theme_mode == boxxy_preferences::AppThemeMode::Boxxy {
        sync_active_app_theme(&settings);
    }
    if let Some(ref store_dlg) = inner.open_store_dialog {
        store_dlg.notify_external_settings_changed();
    }

    let effective_keys = settings.get_effective_api_keys();
    let creds_changed = inner.last_effective_keys != effective_keys;

    if inner.current_settings == settings && !creds_changed {
        return;
    }

    inner.last_effective_keys = effective_keys;
    let prev = std::mem::replace(&mut inner.current_settings, settings.clone());
    if let Some(ref preferences) = inner.preferences {
        preferences.sync_settings(&settings);
    }

    if inner.sidebar_toolbar.width_request() != settings.ai_chat_width {
        inner
            .sidebar_toolbar
            .set_width_request(settings.ai_chat_width);
    }

    // Fast path when only the sidebar width changed (e.g. after drag-resizing).
    if !creds_changed {
        let mut width_only_probe = prev.clone();
        width_only_probe.ai_chat_width = settings.ai_chat_width;
        if width_only_probe == settings {
            return;
        }
    }

    if prev.overlay_font_scale != settings.overlay_font_scale {
        boxxy_terminal::TerminalComponent::set_claw_overlay_zoom_pct(settings.overlay_font_scale);
    }

    let style_manager = libadwaita::StyleManager::default();
    let was_dark = style_manager.is_dark();

    let app_theme_changed = prev.app_theme_mode != settings.app_theme_mode
        || prev.app_theme_id != settings.app_theme_id
        || prev.custom_accent_color != settings.custom_accent_color
        || prev.color_scheme != settings.color_scheme;

    if app_theme_changed {
        sync_active_app_theme(&settings);
    }

    let is_dark = style_manager.is_dark();
    let parsed = boxxy_themes::load_palette(settings.theme.as_str());
    if prev.theme != settings.theme || was_dark != is_dark || app_theme_changed {
        boxxy_themes::apply_palette(parsed.as_ref(), is_dark);
    }

    let variant = parsed
        .as_ref()
        .map(|p| if is_dark { p.dark } else { p.light });

    let agent_sync_needed = creds_changed || !only_ui_chrome_changed(&prev, &settings);
    if agent_sync_needed {
        inner.claw.refresh_mcp_list(&settings);
        maybe_notify_broken_default_model(inner);
    }

    for tab in &inner.tabs {
        tab.controller.update_settings(settings.clone(), variant);
        if agent_sync_needed {
            tab.controller.notify_settings_invalidated();
        }
    }

    let fallback_bg = if is_dark {
        gtk4::gdk::RGBA::new(0.08, 0.08, 0.1, 1.0)
    } else {
        gtk4::gdk::RGBA::new(0.98, 0.98, 0.99, 1.0)
    };
    let bg_rgba = if let Some(ref p) = parsed {
        let v = if is_dark { &p.dark } else { &p.light };
        gtk4::gdk::RGBA::parse(v.background).unwrap_or(fallback_bg)
    } else {
        fallback_bg
    };
    inner.frosted_container.set_tint_color(bg_rgba);
    inner.frosted_container.set_opacity(settings.opacity);
    inner
        .frosted_container
        .set_frosted_glass(settings.frosted_glass);

    if settings.frosted_glass && settings.opacity < 1.0 {
        inner.window.add_css_class("frosted-glass-active");
    } else {
        inner.window.remove_css_class("frosted-glass-active");
    }

    if agent_sync_needed {
        // Re-push credentials and invalidate settings in the daemon only when
        // agent/API/MCP/model/toolbox configuration actually changed.
        let effective_keys = settings.get_effective_api_keys();
        let ollama_url = settings.ollama_base_url.clone();
        let tx_mcp = inner.tx.clone();

        gtk4::glib::spawn_future_local(async move {
            let agent = boxxy_terminal::get_agent().await;
            let _ = agent.update_credentials(effective_keys, ollama_url).await;
            let _ = agent.notify_settings_invalidated().await;
            if let Ok(mcp_statuses) = agent.get_mcp_statuses().await {
                let _ = tx_mcp
                    .send(AppInput::RefreshMcpStatuses(mcp_statuses))
                    .await;
            }
        });
    }

    if prev.smart_tab_naming != settings.smart_tab_naming {
        super::tab_bar_sync::sync_tab_titles(inner);
    }

    if prev.hide_headerbar != settings.hide_headerbar {
        apply_headerbar_visibility(inner);
    }

    if prev.enable_broadcasts && !settings.enable_broadcasts {
        super::broadcast::teardown_active_toast_programmatically(inner);
    } else if !prev.enable_broadcasts && settings.enable_broadcasts {
        let _ = inner.tx.send_blocking(AppInput::CheckPendingBroadcast);
    }

    if prev.enable_asset_update_checks && !settings.enable_asset_update_checks {
        super::asset_updates::teardown_active_toast_programmatically(inner);
    } else if !prev.enable_asset_update_checks && settings.enable_asset_update_checks {
        let _ = inner.tx.send_blocking(AppInput::CheckPendingAssetUpdates);
    }
}

pub fn theme_selected(inner: &mut AppWindowInner, palette: boxxy_themes::ParsedPaletteStatic) {
    let updated = Settings::update(|s| {
        palette.id.clone_into(&mut s.theme);
    });
    inner.current_settings = (*updated).clone();

    let is_dark = libadwaita::StyleManager::default().is_dark();
    let variant = if is_dark { palette.dark } else { palette.light };

    if let Ok(rgba) = gtk4::gdk::RGBA::parse(variant.background) {
        inner.frosted_container.set_tint_color(rgba);
    }

    for tab in &inner.tabs {
        tab.controller
            .update_settings(inner.current_settings.clone(), Some(variant));
    }

    if let Some(ref preferences) = inner.preferences {
        preferences.sync_settings(&inner.current_settings);
    }

    boxxy_themes::apply_palette(Some(&palette), is_dark);
}

pub struct HeaderbarChromeWidgets<'a> {
    pub window: &'a libadwaita::ApplicationWindow,
    pub content_header: &'a libadwaita::HeaderBar,
    pub split_view: &'a libadwaita::OverlaySplitView,
    pub floating_sidebar: &'a crate::widgets::floating_sidebar::FloatingSidebar,
    pub sidebar_overlay: &'a gtk4::Overlay,
    pub sidebar_header: &'a libadwaita::HeaderBar,
}

pub fn sync_headerbar_chrome(
    widgets: HeaderbarChromeWidgets<'_>,
    hide_headerbar: bool,
    is_non_terminal_page: bool,
    docked_sidebar_visible: bool,
    sidebar_visible: &mut bool,
) {
    let show_header = !hide_headerbar || is_non_terminal_page;
    widgets.content_header.set_visible(show_header);

    if hide_headerbar {
        widgets.window.add_css_class("headerless-mode");
    } else {
        widgets.window.remove_css_class("headerless-mode");
    }

    widgets
        .sidebar_header
        .set_show_start_title_buttons(!hide_headerbar);
    widgets
        .sidebar_header
        .set_show_end_title_buttons(!hide_headerbar);

    let in_floating = widgets.floating_sidebar.has_card();
    if hide_headerbar && !in_floating {
        // Entering chromeless mode: detach `sidebar_overlay` from `AdwOverlaySplitView`
        // and mount it inside `FloatingSidebar` so it pops open with a dialog-style
        // animation (zero `AdwOverlaySplitView` grey backing box or terminal dim scrim).
        widgets.split_view.set_pin_sidebar(true);
        widgets.split_view.set_show_sidebar(false);
        widgets.split_view.set_sidebar(None::<&gtk4::Widget>);
        widgets.split_view.set_pin_sidebar(false);
        widgets
            .floating_sidebar
            .set_card(Some(widgets.sidebar_overlay));
        *sidebar_visible = false;
    } else if !hide_headerbar && in_floating {
        // Leaving chromeless mode: detach from `FloatingSidebar` and re-dock into
        // `AdwOverlaySplitView`, restoring the user's last docked sidebar visibility.
        let _ = widgets.floating_sidebar.take_card();
        widgets.split_view.set_pin_sidebar(true);
        widgets
            .split_view
            .set_sidebar(Some(widgets.sidebar_overlay));
        widgets.sidebar_overlay.set_visible(docked_sidebar_visible);
        widgets.split_view.set_show_sidebar(docked_sidebar_visible);
        widgets.split_view.set_pin_sidebar(false);
        *sidebar_visible = docked_sidebar_visible;
    }
}

pub fn apply_headerbar_visibility(inner: &mut AppWindowInner) {
    let hide = inner.current_settings.hide_headerbar;
    let is_non_terminal_page =
        inner.tab_view.selected_page().is_some() && inner.active_tab().is_none();
    let docked_sidebar_visible = inner.docked_sidebar_visible;
    let mut sidebar_visible = inner.sidebar_visible;

    if (hide && !inner.floating_sidebar.has_card()) || (!hide && inner.floating_sidebar.has_card())
    {
        inner.sidebar_menu.widget().popdown();
    }

    sync_headerbar_chrome(
        HeaderbarChromeWidgets {
            window: &inner.window,
            content_header: &inner.content_header,
            split_view: &inner.split_view,
            floating_sidebar: &inner.floating_sidebar,
            sidebar_overlay: &inner.sidebar_overlay,
            sidebar_header: &inner.sidebar_header,
        },
        hide,
        is_non_terminal_page,
        docked_sidebar_visible,
        &mut sidebar_visible,
    );
    inner.sidebar_visible = sidebar_visible;
}

fn is_sidebar_shown(inner: &AppWindowInner) -> bool {
    if inner.current_settings.hide_headerbar {
        inner.floating_sidebar.is_open()
    } else {
        inner.split_view.shows_sidebar()
    }
}

fn set_sidebar_shown(inner: &mut AppWindowInner, show: bool) {
    if inner.current_settings.hide_headerbar {
        if show {
            inner.sidebar_visible = true;
            inner.floating_sidebar.open();
            if inner.view_stack.visible_child_name().as_deref() == Some("themes") {
                inner.theme_selector.ensure_populated();
            }
        } else {
            inner.sidebar_visible = false;
            inner.floating_sidebar.close();
        }
    } else {
        if show {
            inner.sidebar_overlay.set_visible(true);
        }
        inner.split_view.set_show_sidebar(show);
    }
}

pub fn sidebar_visible_changed(inner: &mut AppWindowInner, _reported_visible: bool) {
    let visible = is_sidebar_shown(inner);
    inner.sidebar_visible = visible;
    if !inner.current_settings.hide_headerbar {
        inner.docked_sidebar_visible = visible;
        inner.app_state.sidebar_visible = visible;
        inner.app_state.save();
        inner.sidebar_overlay.set_visible(visible);
    }
    if visible && inner.view_stack.visible_child_name().as_deref() == Some("themes") {
        inner.theme_selector.ensure_populated();
    }
    // `AdwOverlaySplitView` grabs focus inside its sidebar container when `show-sidebar`
    // flips to `true`; restore focus to the active terminal when the docked sidebar opens
    // with no modal/popover active, and when the sidebar closes.
    if (!visible || !inner.current_settings.hide_headerbar) && !inner.has_modal_or_popover_open() {
        super::tabs::focus_active_terminal(inner);
    }
}

pub fn sidebar_page_changed(inner: &mut AppWindowInner, name: String) {
    if name == "claw" {
        refresh_claw_maintenance_status(inner.tx.clone());
        inner.claw.refresh_past_sessions();
    } else if name == "themes" {
        inner.theme_selector.ensure_populated();
    }
    inner.app_state.active_sidebar_page = name;
    inner.app_state.save();
}

pub(crate) fn refresh_claw_maintenance_status(tx: async_channel::Sender<AppInput>) {
    gtk4::glib::spawn_future_local(async move {
        let agent = boxxy_terminal::get_agent().await;
        if let Ok((status, on_battery)) = agent.get_maintenance_status().await {
            let _ = tx
                .send(AppInput::RefreshMaintenanceStatus(status, on_battery))
                .await;
        }
        if let Ok(mcp_statuses) = agent.get_mcp_statuses().await {
            let _ = tx.send(AppInput::RefreshMcpStatuses(mcp_statuses)).await;
        }
    });
}

pub fn sidebar_width_changed(inner: &mut AppWindowInner, width: i32) {
    if inner.current_settings.ai_chat_width != width {
        inner.current_settings.ai_chat_width = width;
        Settings::update(|settings| {
            settings.ai_chat_width = width;
        });
    }
}

pub fn toggle_sidebar(inner: &mut AppWindowInner) {
    let shown = is_sidebar_shown(inner);
    set_sidebar_shown(inner, !shown);
}

pub fn open_sidebar(inner: &mut AppWindowInner) {
    if !is_sidebar_shown(inner) {
        set_sidebar_shown(inner, true);
    }
}

pub fn show_themes_sidebar(inner: &mut AppWindowInner) {
    inner.theme_selector.ensure_populated();
    inner.view_stack.set_visible_child_name("themes");
    if !is_sidebar_shown(inner) {
        set_sidebar_shown(inner, true);
    }
}

pub fn show_claw_sidebar(inner: &mut AppWindowInner) {
    if is_sidebar_shown(inner) && inner.view_stack.visible_child_name().as_deref() == Some("claw") {
        set_sidebar_shown(inner, false);
    } else {
        inner.view_stack.set_visible_child_name("claw");
        if !is_sidebar_shown(inner) {
            set_sidebar_shown(inner, true);
        }
        refresh_claw_maintenance_status(inner.tx.clone());
        inner.claw.refresh_past_sessions();
    }
}

pub fn show_bookmarks_sidebar(inner: &mut AppWindowInner) {
    inner.view_stack.set_visible_child_name("bookmarks");
    if !is_sidebar_shown(inner) {
        set_sidebar_shown(inner, true);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtk4 as gtk;
    use libadwaita as adw;

    #[test]
    fn only_ui_chrome_changed_recognizes_hide_headerbar() {
        let base = Settings::default();
        let mut next = base.clone();
        next.hide_headerbar = true;
        assert!(only_ui_chrome_changed(&base, &next));
    }

    #[gtk::test]
    fn hide_headerbar_mounts_floating_sidebar_hides_duplicate_csd_and_preserves_docked_state() {
        let _ = adw::init();
        let window = adw::ApplicationWindow::builder().build();
        let content_header = adw::HeaderBar::new();
        let sidebar_header = adw::HeaderBar::new();
        let floating_sidebar = crate::widgets::floating_sidebar::FloatingSidebar::new();

        let sidebar_overlay = gtk::Overlay::new();
        sidebar_overlay.set_visible(false);
        let sidebar_popover = gtk::PopoverMenu::builder().build();
        sidebar_popover.set_parent(&sidebar_overlay);

        let split_view = adw::OverlaySplitView::builder().show_sidebar(false).build();
        split_view.set_sidebar(Some(&sidebar_overlay));
        split_view.set_content(Some(&gtk::Box::new(gtk::Orientation::Vertical, 0)));

        let workspace_overlay = gtk::Overlay::new();
        workspace_overlay.set_child(Some(&split_view));
        workspace_overlay.add_overlay(&floating_sidebar);
        window.set_content(Some(&workspace_overlay));

        let mut sidebar_visible = false;

        // Enable chromeless mode (`hide_headerbar = true`) on a terminal tab
        sync_headerbar_chrome(
            HeaderbarChromeWidgets {
                window: &window,
                content_header: &content_header,
                split_view: &split_view,
                floating_sidebar: &floating_sidebar,
                sidebar_overlay: &sidebar_overlay,
                sidebar_header: &sidebar_header,
            },
            true,
            false,
            false,
            &mut sidebar_visible,
        );

        assert!(!content_header.is_visible());
        assert!(split_view.sidebar().is_none());
        assert!(floating_sidebar.has_card());
        assert!(!floating_sidebar.is_open());
        assert!(window.has_css_class("headerless-mode"));
        assert!(!sidebar_header.shows_start_title_buttons());
        assert!(!sidebar_header.shows_end_title_buttons());

        // Disable chromeless mode (`hide_headerbar = false`) when docked sidebar was closed:
        // must re-dock into `split_view` without surprise-opening a closed sidebar.
        sync_headerbar_chrome(
            HeaderbarChromeWidgets {
                window: &window,
                content_header: &content_header,
                split_view: &split_view,
                floating_sidebar: &floating_sidebar,
                sidebar_overlay: &sidebar_overlay,
                sidebar_header: &sidebar_header,
            },
            false,
            false,
            false,
            &mut sidebar_visible,
        );

        assert!(content_header.is_visible());
        assert!(split_view.sidebar().is_some());
        assert!(!floating_sidebar.has_card());
        assert!(!split_view.shows_sidebar());
        assert!(!sidebar_visible);
        assert!(!window.has_css_class("headerless-mode"));
        assert!(sidebar_header.shows_start_title_buttons());
        assert!(sidebar_header.shows_end_title_buttons());

        sidebar_popover.unparent();
        window.destroy();
    }

    #[gtk::test]
    fn non_terminal_tab_auto_reveals_headerbar_and_rehides_on_terminal_return() {
        let _ = adw::init();
        let window = adw::ApplicationWindow::builder().build();
        let content_header = adw::HeaderBar::new();
        let sidebar_header = adw::HeaderBar::new();
        let floating_sidebar = crate::widgets::floating_sidebar::FloatingSidebar::new();
        let sidebar_overlay = gtk::Overlay::new();
        let split_view = adw::OverlaySplitView::new();
        split_view.set_sidebar(Some(&sidebar_overlay));
        split_view.set_content(Some(&gtk::Box::new(gtk::Orientation::Vertical, 0)));
        let workspace_overlay = gtk::Overlay::new();
        workspace_overlay.set_child(Some(&split_view));
        workspace_overlay.add_overlay(&floating_sidebar);
        window.set_content(Some(&workspace_overlay));

        let mut sidebar_visible = true;

        // Start in chromeless mode on a terminal tab (`is_non_terminal_page = false`)
        sync_headerbar_chrome(
            HeaderbarChromeWidgets {
                window: &window,
                content_header: &content_header,
                split_view: &split_view,
                floating_sidebar: &floating_sidebar,
                sidebar_overlay: &sidebar_overlay,
                sidebar_header: &sidebar_header,
            },
            true,
            false,
            true,
            &mut sidebar_visible,
        );
        assert!(!content_header.is_visible());
        assert!(floating_sidebar.has_card());
        assert!(!sidebar_visible);

        // Switch to non-terminal `Bookmarks` page (`is_non_terminal_page = true`):
        // headerbar reveals so tab navigation out of `Bookmarks` remains accessible.
        sync_headerbar_chrome(
            HeaderbarChromeWidgets {
                window: &window,
                content_header: &content_header,
                split_view: &split_view,
                floating_sidebar: &floating_sidebar,
                sidebar_overlay: &sidebar_overlay,
                sidebar_header: &sidebar_header,
            },
            true,
            true,
            true,
            &mut sidebar_visible,
        );
        assert!(content_header.is_visible());
        assert!(window.has_css_class("headerless-mode"));

        // Switch back to any terminal tab (`is_non_terminal_page = false`):
        // headerbar hides cleanly again.
        sync_headerbar_chrome(
            HeaderbarChromeWidgets {
                window: &window,
                content_header: &content_header,
                split_view: &split_view,
                floating_sidebar: &floating_sidebar,
                sidebar_overlay: &sidebar_overlay,
                sidebar_header: &sidebar_header,
            },
            true,
            false,
            true,
            &mut sidebar_visible,
        );
        assert!(!content_header.is_visible());

        // Restore normal mode when `docked_sidebar_visible = true`: docked sidebar returns.
        sync_headerbar_chrome(
            HeaderbarChromeWidgets {
                window: &window,
                content_header: &content_header,
                split_view: &split_view,
                floating_sidebar: &floating_sidebar,
                sidebar_overlay: &sidebar_overlay,
                sidebar_header: &sidebar_header,
            },
            false,
            false,
            true,
            &mut sidebar_visible,
        );
        assert!(content_header.is_visible());
        assert!(split_view.sidebar().is_some());
        assert!(!floating_sidebar.has_card());
        assert!(split_view.shows_sidebar());
        assert!(sidebar_visible);

        window.destroy();
    }

    #[gtk::test]
    fn popover_close_idle_focus_survives_window_root_popdown_reset() {
        let _ = adw::init();
        let window = adw::ApplicationWindow::builder().build();
        let header = adw::HeaderBar::new();
        let term = gtk::Text::new();
        let toolbar = adw::ToolbarView::new();
        toolbar.add_top_bar(&header);
        toolbar.set_content(Some(&term));
        window.set_content(Some(&toolbar));
        window.present();

        let _ = term.grab_focus();
        assert_eq!(
            gtk::prelude::GtkWindowExt::focus(&window).as_ref(),
            Some(term.upcast_ref())
        );

        // Parent a popover directly to `window` (matching `CommandPaletteComponent`),
        // restoring terminal focus via `idle_add_local_once` on `closed`.
        let pop = gtk::Popover::new();
        let entry = gtk::SearchEntry::new();
        pop.set_child(Some(&entry));
        pop.set_parent(&window);

        let term_focus = term.clone();
        pop.connect_closed(move |_| {
            let term_idle = term_focus.clone();
            gtk::glib::idle_add_local_once(move || {
                let _ = term_idle.grab_focus();
            });
        });

        pop.popup();
        let _ = entry.grab_focus();
        while gtk::glib::MainContext::default().iteration(false) {}

        pop.popdown();
        for _ in 0..4 {
            while gtk::glib::MainContext::default().iteration(false) {}
            std::thread::sleep(std::time::Duration::from_millis(10));
        }

        assert_eq!(
            gtk::prelude::GtkWindowExt::focus(&window).as_ref(),
            Some(term.upcast_ref()),
            "focus must return to the terminal rather than AdwHeaderBar's close button"
        );

        pop.unparent();
        window.destroy();
    }
}
