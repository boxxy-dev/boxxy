use adw::prelude::*;
use gtk::glib;
use gtk4 as gtk;
use libadwaita as adw;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::OnceLock;

use boxxy_bookmarks::manager::{BOOKMARKS_EVENT_BUS, BookmarksManager};
use boxxy_bookmarks::sidebar::BookmarksSidebarComponent;
use boxxy_claw_ui::ClawSidebarComponent;
use boxxy_command_palette::CommandPaletteComponent;
use boxxy_preferences::{AppState, Settings};
use boxxy_themes::ThemeSelectorComponent;

use crate::actions::setup_actions;
use crate::init::AppInit;
use crate::state::{AppInput, AppWindowInner};
use crate::tab_menu::{TabContextCallbacks, TabContextMenu};
use crate::widgets::tab_bar::BoxxyTabBar;
use crate::widgets::tab_overview::BoxxyTabOverview;

async fn sync_bookmarks_to_palette(cp: &CommandPaletteComponent) {
    let loaded = boxxy_sys_utils::runtime()
        .spawn_blocking(|| {
            let bookmarks = BookmarksManager::list();
            bookmarks
                .into_iter()
                .map(|bm| {
                    let script = BookmarksManager::get_script(&bm.filename).unwrap_or_default();
                    (bm.name, bm.filename, script)
                })
                .collect::<Vec<_>>()
        })
        .await;

    if let Ok(entries) = loaded {
        let commands = entries
            .into_iter()
            .map(|(name, filename, script)| {
                let param = (name.clone(), filename.clone(), script).to_variant();
                boxxy_command_palette::CommandItem::bookmark(&name, filename, param)
            })
            .collect();
        cp.set_dynamic_commands(commands);
    }
}

pub struct AppWindow {
    _window: adw::ApplicationWindow,
}

struct AppWindowShortcutHost {
    inner_weak: std::rc::Weak<RefCell<AppWindowInner>>,
}

impl boxxy_keybindings::WindowShortcutHost for AppWindowShortcutHost {
    fn can_perform(&self, id: boxxy_keybindings::ShortcutId) -> bool {
        let Some(rc) = self.inner_weak.upgrade() else {
            return false;
        };
        let Ok(inner) = rc.try_borrow() else {
            return false;
        };
        let Some(tab) = inner.active_tab() else {
            return false;
        };
        match id {
            boxxy_keybindings::ShortcutId::Copy => tab.controller.active_pane_has_selection(),
            boxxy_keybindings::ShortcutId::Paste => tab.controller.active_pane_has_clipboard_text(),
            boxxy_keybindings::ShortcutId::ClosePane
            | boxxy_keybindings::ShortcutId::ToggleMaximizePane
            | boxxy_keybindings::ShortcutId::EqualizeSplits => tab.controller.pane_count() > 1,
            _ => true,
        }
    }

    fn terminal_input_mode(&self) -> boxxy_keybindings::TerminalInputMode {
        let Some(rc) = self.inner_weak.upgrade() else {
            return boxxy_keybindings::TerminalInputMode::Normal;
        };
        let Ok(inner) = rc.try_borrow() else {
            return boxxy_keybindings::TerminalInputMode::Normal;
        };
        let Some(tab) = inner.active_tab() else {
            return boxxy_keybindings::TerminalInputMode::Normal;
        };
        if tab.controller.active_pane_is_vi_visual() {
            boxxy_keybindings::TerminalInputMode::ViVisual
        } else if tab.controller.active_pane_is_vi_mode() {
            boxxy_keybindings::TerminalInputMode::ViNormal
        } else {
            boxxy_keybindings::TerminalInputMode::Normal
        }
    }

    fn activate(
        &self,
        window: &adw::ApplicationWindow,
        id: boxxy_keybindings::ShortcutId,
        _focus: boxxy_keybindings::FocusContext,
    ) {
        let spec = boxxy_keybindings::spec_for(id);
        let _ = gtk::prelude::WidgetExt::activate_action(window, spec.action_name, None);
    }
}

impl AppWindow {
    pub fn new(app: &adw::Application, init: AppInit) -> Self {
        let current_settings = (*Settings::load()).clone();
        static APP_UI_INIT: OnceLock<()> = OnceLock::new();
        APP_UI_INIT.get_or_init(|| {
            let provider = gtk::CssProvider::new();
            provider.load_from_resource("/dev/boxxy/BoxxyTerminal/style.css");
            if let Some(display) = gtk::gdk::Display::default() {
                gtk::style_context_add_provider_for_display(
                    &display,
                    &provider,
                    gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
                );
                gtk::IconTheme::for_display(&display)
                    .add_resource_path("/dev/boxxy/BoxxyTerminal/icons");
            }
            boxxy_keybindings::init_with_legacy_claw_shortcut(
                &current_settings.claw_msgbar_shortcut,
            );
        });
        let app_state = AppState::load();

        let style_manager = adw::StyleManager::default();
        let fallback_scheme = match current_settings.color_scheme {
            boxxy_preferences::config::ColorScheme::Default => adw::ColorScheme::Default,
            boxxy_preferences::config::ColorScheme::Light => adw::ColorScheme::ForceLight,
            boxxy_preferences::config::ColorScheme::Dark => adw::ColorScheme::ForceDark,
        };
        boxxy_themes::app_theme::apply_app_theme(
            current_settings.app_theme_mode == boxxy_preferences::AppThemeMode::Boxxy,
            &current_settings.app_theme_id,
            current_settings.custom_accent_color.as_deref(),
            fallback_scheme,
        );

        let palette = boxxy_themes::load_palette(current_settings.theme.as_str());
        let is_dark = style_manager.is_dark();
        boxxy_themes::apply_palette(palette.as_ref(), is_dark);

        let is_drag_window = init.incoming_tab_view.is_some();
        let tab_view = init.incoming_tab_view.unwrap_or_default();

        // Unbounded single-consumer UI channel prevents main-thread deadlocks when
        // synchronous GTK signal handlers dispatch multiple `AppInput` messages in a burst.
        let (tx, rx) = async_channel::unbounded::<AppInput>();

        let tx_claw_cancel = tx.clone();
        let tx_claw_pause = tx.clone();
        let tx_claw_cancel_all = tx.clone();
        let tx_claw_soft_clear = tx.clone();
        let tx_claw_resume = tx.clone();
        let claw = ClawSidebarComponent::new(
            move |task_id| {
                let _ = tx_claw_cancel.send_blocking(AppInput::CancelTask(task_id, None));
            },
            move || {
                let _ = tx_claw_soft_clear.send_blocking(AppInput::ClearClawHistory(None));
            },
        );
        claw.set_on_toggle_pause_task(move |task_id| {
            let _ = tx_claw_pause.send_blocking(AppInput::TogglePauseTask(task_id, None));
        });
        claw.set_on_cancel_all_tasks(move || {
            let _ = tx_claw_cancel_all.send_blocking(AppInput::CancelAllTasks(None));
        });
        claw.set_on_resume_session(move |session_id, override_character_id| {
            let _ = tx_claw_resume.send_blocking(AppInput::ResumeClawSession(
                session_id,
                override_character_id,
            ));
        });

        let tx_bookmarks = tx.clone();
        let tx_open_bookmarks = tx.clone();
        let bookmarks_sidebar = BookmarksSidebarComponent::new(
            move |name, filename, script| {
                let _ =
                    tx_bookmarks.send_blocking(AppInput::ExecuteBookmark(name, filename, script));
            },
            move || {
                let _ = tx_open_bookmarks.send_blocking(AppInput::OpenBookmarks);
            },
        );

        let tx_theme = tx.clone();
        let theme_selector = ThemeSelectorComponent::new(move |palette| {
            let _ = tx_theme.send_blocking(AppInput::ThemeSelected(Box::new(palette)));
        });
        theme_selector.select_theme(current_settings.theme.as_str());
        if app_state.sidebar_visible && app_state.active_sidebar_page == "themes" {
            theme_selector.ensure_populated();
        }

        let command_palette = CommandPaletteComponent::new();

        let cp_sync = command_palette.clone();
        let tx_bm_guard = tx.clone();
        let mut bookmarks_rx = BOOKMARKS_EVENT_BUS.subscribe();
        glib::spawn_future_local(async move {
            loop {
                match bookmarks_rx.recv().await {
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
                if tx_bm_guard.is_closed() {
                    break;
                }
                sync_bookmarks_to_palette(&cp_sync).await;
            }
        });

        let window_title = match boxxy_sys_utils::dev_header_tag() {
            Some(ref tag) => format!("Boxxy Terminal {tag}"),
            None => "Boxxy Terminal".to_string(),
        };
        let window = adw::ApplicationWindow::builder()
            .application(app)
            .default_width(app_state.window_width)
            .default_height(app_state.window_height)
            .maximized(app_state.is_maximized)
            .title(window_title)
            .build();
        window.add_css_class("main-window");

        if current_settings.frosted_glass && current_settings.opacity < 1.0 {
            window.add_css_class("frosted-glass-active");
        }

        let tx_cp = tx.clone();
        command_palette.widget().connect_closed(move |_| {
            let tx_idle = tx_cp.clone();
            gtk::glib::idle_add_local_once(move || {
                let _ = tx_idle.send_blocking(AppInput::FocusActiveTerminal);
            });
        });

        let force_close = Rc::new(Cell::new(false));

        let tx_close = tx.clone();
        let force_close_clone = force_close.clone();
        window.connect_close_request(move |win| {
            if force_close_clone.get() {
                return gtk::glib::Propagation::Proceed;
            }
            let width = win.width();
            let height = win.height();
            let is_maximized = win.is_maximized();
            let _ = tx_close.send_blocking(AppInput::SaveWindowState {
                width,
                height,
                is_maximized,
            });
            let _ = tx_close.send_blocking(AppInput::CloseRequested);
            gtk::glib::Propagation::Stop
        });

        let tx_focus = tx.clone();
        window.connect_notify(Some("is-active"), move |win, _| {
            if win.is_active() && !AppWindowInner::is_dialog_or_popover_open(win) {
                let _ = tx_focus.send_blocking(AppInput::FocusActiveTerminal);
            }
        });

        {
            let tx_map = tx.clone();
            window.connect_map(move |_| {
                let _ = tx_map.send_blocking(AppInput::WindowAnimationStateChanged);
            });
            let tx_unmap = tx.clone();
            window.connect_unmap(move |_| {
                let _ = tx_unmap.send_blocking(AppInput::WindowAnimationStateChanged);
            });
        }

        let tx_suspended = tx.clone();
        window.connect_suspended_notify(move |win| {
            if win.is_suspended() {
                win.add_css_class("window-suspended");
            } else {
                win.remove_css_class("window-suspended");
            }
            let _ = tx_suspended.send_blocking(AppInput::WindowAnimationStateChanged);
        });

        // Centralized focus restoration (and deferred broadcast toast presentation)
        // whenever any `AdwDialog` / `AdwAlertDialog` finishes closing on this window.
        let tx_dialog_focus = tx.clone();
        window.connect_visible_dialog_notify(move |win| {
            use libadwaita::prelude::AdwApplicationWindowExt;
            if win.visible_dialog().is_none() {
                let tx_idle = tx_dialog_focus.clone();
                gtk::glib::idle_add_local_once(move || {
                    let _ = tx_idle.send_blocking(AppInput::FocusActiveTerminal);
                    let _ = tx_idle.send_blocking(AppInput::FlushDeferredNotifications);
                    let _ = tx_idle.send_blocking(AppInput::CheckPendingBroadcast);
                    let _ = tx_idle.send_blocking(AppInput::CheckPendingAssetUpdates);
                });
            }
        });

        let docked_sidebar_visible = app_state.sidebar_visible;
        let initial_show_sidebar = !current_settings.hide_headerbar && docked_sidebar_visible;

        let split_view = adw::OverlaySplitView::builder()
            .show_sidebar(initial_show_sidebar)
            .build();
        split_view.add_css_class("main-split-view");

        let tx_sidebar = tx.clone();
        split_view.connect_show_sidebar_notify(move |view| {
            let _ = tx_sidebar.send_blocking(AppInput::SidebarVisibleChanged(view.shows_sidebar()));
        });

        let (sidebar_overlay, sidebar_toolbar, sidebar_header, view_stack) = Self::build_sidebar(
            &tx,
            &claw,
            &bookmarks_sidebar,
            &theme_selector,
            &app_state,
            &current_settings,
        );
        sidebar_overlay.set_visible(initial_show_sidebar);
        let sidebar_menu = boxxy_terminal::AppMenuComponent::new();
        sidebar_menu.widget().set_parent(&sidebar_overlay);
        {
            let tx_sb_menu = tx.clone();
            sidebar_menu.widget().connect_closed(move |_| {
                let tx_idle = tx_sb_menu.clone();
                gtk::glib::idle_add_local_once(move || {
                    let _ = tx_idle.send_blocking(AppInput::FocusActiveTerminal);
                });
            });
        }
        {
            let sidebar_menu_destroy = sidebar_menu.clone();
            sidebar_overlay.connect_destroy(move |_| {
                sidebar_menu_destroy.unparent();
            });
        }
        sidebar_menu.bind_app_only_surface(&sidebar_overlay, false, || {});

        let floating_sidebar = crate::widgets::floating_sidebar::FloatingSidebar::new();
        {
            let tx_fs_closed = tx.clone();
            floating_sidebar.set_on_closed(move || {
                let _ = tx_fs_closed.send_blocking(AppInput::SidebarVisibleChanged(false));
            });
        }
        if current_settings.hide_headerbar {
            floating_sidebar.set_card(Some(&sidebar_overlay));
        } else {
            split_view.set_sidebar(Some(&sidebar_overlay));
        }

        let (content_toolbar, content_header, detached_btn, detached_count_lbl, tab_bar) =
            Self::build_content_area(&tx, &tab_view, &current_settings);

        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&content_toolbar));
        split_view.set_content(Some(&overlay));

        let tab_overview = BoxxyTabOverview::new(&tab_view);
        {
            let tx_ov_drop = tx.clone();
            tab_overview.set_on_pane_drop(move |source_pane_id, target_page_key| {
                let _ = tx_ov_drop.send_blocking(AppInput::DropPaneOnTab {
                    source_pane_id,
                    target_page_key,
                });
            });
            let tx_ov_detach = tx.clone();
            tab_overview.set_on_detach_to_new_window(move |page_key| {
                let _ = tx_ov_detach.send_blocking(AppInput::MoveTabToNewWindowRequest(page_key));
            });
            let tx_ov_closed = tx.clone();
            tab_overview.set_on_closed(move || {
                let _ = tx_ov_closed.send_blocking(AppInput::FocusActiveTerminal);
            });
        }

        let workspace_overlay = gtk::Overlay::new();
        workspace_overlay.add_css_class("workspace-overlay");
        workspace_overlay.set_child(Some(&split_view));
        workspace_overlay.add_overlay(&floating_sidebar);
        workspace_overlay.add_overlay(&tab_overview);

        let frosted_container = crate::widgets::frosted_glass::FrostedGlassContainer::new();
        frosted_container.set_child(Some(&workspace_overlay));
        frosted_container.set_frosted_glass(current_settings.frosted_glass);
        frosted_container.set_opacity(current_settings.opacity);

        let fallback_bg = if is_dark {
            gtk4::gdk::RGBA::new(0.08, 0.08, 0.1, 1.0)
        } else {
            gtk4::gdk::RGBA::new(0.98, 0.98, 0.99, 1.0)
        };
        let bg_rgba = if let Some(ref p) = palette {
            let variant = if is_dark { &p.dark } else { &p.light };
            gtk4::gdk::RGBA::parse(variant.background).unwrap_or(fallback_bg)
        } else {
            fallback_bg
        };
        frosted_container.set_tint_color(bg_rgba);

            let toast_overlay = adw::ToastOverlay::new();
        toast_overlay.set_child(Some(&frosted_container));

        window.set_content(Some(&toast_overlay));

        let tx_focus2 = tx.clone();
        let tab_view_for_focus = tab_view.clone();
        tab_view_for_focus.connect_selected_page_notify(move |_| {
            let _ = tx_focus2.send_blocking(AppInput::FocusActiveTerminal);
        });

        let mut event_rx = boxxy_terminal::TERMINAL_EVENT_BUS.subscribe();
        let tx_event = tx.clone();
        boxxy_sys_utils::runtime().spawn(async move {
            loop {
                match event_rx.recv().await {
                    Ok(event) => {
                        if tx_event
                            .send(AppInput::HandleTerminalEvent(Box::new(event)))
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(skipped)) => {
                        log::warn!("TERMINAL_EVENT_BUS lagged by {skipped} events; continuing");
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
            }
        });

        let mut settings_rx = boxxy_preferences::SETTINGS_EVENT_BUS.subscribe();
        let tx_settings = tx.clone();
        boxxy_sys_utils::runtime().spawn(async move {
            loop {
                let settings = match settings_rx.recv().await {
                    Ok(s) => s,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {
                        (*boxxy_preferences::Settings::load()).clone()
                    }
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                };
                if tx_settings
                    .send(AppInput::SettingsChanged(Box::new(settings)))
                    .await
                    .is_err()
                {
                    break;
                }
            }
        });

        let mut broadcast_rx = boxxy_broadcast::subscribe_events();
        let tx_broadcast = tx.clone();
        boxxy_sys_utils::runtime().spawn(async move {
            loop {
                match broadcast_rx.recv().await {
                    Ok(_) | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
                if tx_broadcast
                    .send(AppInput::CheckPendingBroadcast)
                    .await
                    .is_err()
                {
                    break;
                }
            }
        });

        let mut asset_update_rx =
            crate::update::asset_updates::ensure_asset_updater_initialized().subscribe();
        let tx_asset_updates = tx.clone();
        boxxy_sys_utils::runtime().spawn(async move {
            loop {
                match asset_update_rx.recv().await {
                    Ok(boxxy_asset_updater::AssetUpdateEvent::SnapshotUpdated(_))
                    | Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => {}
                    Ok(_) => continue,
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => break,
                }
                if tx_asset_updates
                    .send(AppInput::CheckPendingAssetUpdates)
                    .await
                    .is_err()
                {
                    break;
                }
            }
        });

        let inner = AppWindowInner {
            window: window.clone(),
            tabs: Vec::new(),
            tab_view,
            tab_bar: tab_bar.clone(),
            tab_overview: tab_overview.clone(),
            content_header,
            split_view,
            floating_sidebar: floating_sidebar.clone(),
            sidebar_overlay,
            sidebar_toolbar,
            sidebar_header,
            detached_btn,
            detached_count_lbl,
            view_stack,
            sidebar_visible: initial_show_sidebar,
            docked_sidebar_visible,
            preferences: None,
            tab_menu: None,
            sidebar_menu,
            claw,
            bookmarks_sidebar,
            bookmarks_controller: None,
            bookmarks_page: None,
            theme_selector,
            command_palette: command_palette.clone(),
            last_effective_keys: current_settings.get_effective_api_keys(),
            current_settings,
            app_state,
            claw_active: false,
            toast_overlay,
            frosted_container,
            active_update_notification: None,
            active_broadcast_toast: None,
            active_asset_update_toast: None,
            open_news_dialog: None,
            open_store_dialog: None,
            pending_daemon_notifications: std::collections::VecDeque::new(),
            last_notified_broken_default: None,
            initial_launch: Some(crate::init::TabLaunchSpec {
                working_dir: init.working_dir,
                command: init.initial_command.clone(),
                hold: init.hold,
                title: init.initial_title.clone(),
            }),
            force_close,
            close_in_flight: Rc::new(Cell::new(false)),
            tx: tx.clone(),
        };

        let is_interactive_launch = init.initial_command.is_none();
        let is_blank_initial_tab = is_interactive_launch
            && inner
                .initial_launch
                .as_ref()
                .is_none_or(|l| l.working_dir.is_none())
            && init.initial_title.is_none();

        let inner_ref = Rc::new(RefCell::new(inner));
        setup_actions(&window, &inner_ref, tx.clone());
        boxxy_keybindings::attach_window_controller(
            &window,
            Rc::new(AppWindowShortcutHost {
                inner_weak: Rc::downgrade(&inner_ref),
            }),
        );

        // Dismiss the chromeless floating sidebar card on `Escape` even if keyboard focus
        // stayed on the terminal, while deferring to dialogs, popovers, and non-empty inputs.
        {
            let fs_esc = floating_sidebar.downgrade();
            let ov_esc = tab_overview.downgrade();
            let cp_esc = command_palette.clone();
            let win_esc = gtk::EventControllerKey::new();
            win_esc.set_propagation_phase(gtk::PropagationPhase::Capture);
            win_esc.connect_key_pressed(move |ctrl, keyval, _, _| {
                if keyval != gtk::gdk::Key::Escape {
                    return gtk::glib::Propagation::Proceed;
                }
                let Some(fs) = fs_esc.upgrade() else {
                    return gtk::glib::Propagation::Proceed;
                };
                if !fs.is_open() {
                    return gtk::glib::Propagation::Proceed;
                }
                if ov_esc.upgrade().is_some_and(|ov| ov.is_open()) || cp_esc.widget().is_visible() {
                    return gtk::glib::Propagation::Proceed;
                }
                if let Some(win) = ctrl
                    .widget()
                    .and_then(|w| w.downcast::<adw::ApplicationWindow>().ok())
                {
                    if AppWindowInner::is_dialog_or_popover_open(&win) {
                        return gtk::glib::Propagation::Proceed;
                    }
                    if let Some(focused) = gtk::prelude::GtkWindowExt::focus(&win)
                        && let Some(editable) = focused
                            .clone()
                            .downcast::<gtk::Editable>()
                            .ok()
                            .or_else(|| {
                                focused
                                    .ancestor(gtk::SearchEntry::static_type())
                                    .and_then(|w| w.downcast::<gtk::Editable>().ok())
                            })
                        && !editable.text().is_empty()
                    {
                        return gtk::glib::Propagation::Proceed;
                    }
                }
                fs.close();
                gtk::glib::Propagation::Stop
            });
            window.add_controller(win_esc);
        }

        // Hot-reload `keybindings.toml` off the GTK main thread when the window regains focus
        // after external editor modifications.
        window.connect_is_active_notify(|win| {
            if win.is_active() {
                boxxy_sys_utils::runtime().spawn_blocking(|| {
                    let _ = boxxy_keybindings::reload_if_changed_on_disk();
                });
            }
        });

        // Snapshot the outgoing mapped terminal right before user-initiated tab switches.
        {
            let inner_before_bar = Rc::downgrade(&inner_ref);
            tab_bar.set_on_before_select(move |_| {
                if let Some(rc) = inner_before_bar.upgrade()
                    && let Ok(inner) = rc.try_borrow()
                {
                    crate::update::tab_bar_sync::capture_active_tab_thumbnail(&inner);
                }
            });
            let inner_before_ov = Rc::downgrade(&inner_ref);
            tab_overview.set_on_before_select(move |_| {
                if let Some(rc) = inner_before_ov.upgrade()
                    && let Ok(inner) = rc.try_borrow()
                {
                    crate::update::tab_bar_sync::capture_active_tab_thumbnail(&inner);
                }
            });
        }

        // In headerless mode (`hide_headerbar`), hovering a dragged split pane at the
        // top window edge (`y <= 12px`) for 350ms opens `BoxxyTabOverview` for cross-tab drops.
        {
            let top_edge_hover_src: Rc<RefCell<Option<glib::SourceId>>> =
                Rc::new(RefCell::new(None));
            let edge_drop_motion = gtk::DropControllerMotion::new();
            let hover_motion_slot = top_edge_hover_src.clone();
            let inner_for_edge = Rc::downgrade(&inner_ref);
            let tx_edge_ov = tx.clone();
            edge_drop_motion.connect_motion(move |ctrl, _, y| {
                let allow_edge_trigger = inner_for_edge
                    .upgrade()
                    .and_then(|rc| {
                        rc.try_borrow()
                            .ok()
                            .map(|i| i.current_settings.hide_headerbar && !i.tab_overview.is_open())
                    })
                    .unwrap_or(false);
                let is_pane_drag = allow_edge_trigger
                    && ctrl.drop().is_some_and(|d| {
                        d.formats()
                            .contains_type(boxxy_terminal::PaneDragPayload::static_type())
                    });
                if !is_pane_drag || y > 12.0 {
                    if let Some(prev) = hover_motion_slot.borrow_mut().take() {
                        prev.remove();
                    }
                    return;
                }
                if hover_motion_slot.borrow().is_some() {
                    return;
                }
                let hover_clear = hover_motion_slot.clone();
                let tx_open = tx_edge_ov.clone();
                let src = glib::timeout_add_local_once(
                    std::time::Duration::from_millis(350),
                    move || {
                        *hover_clear.borrow_mut() = None;
                        let _ = tx_open.send_blocking(AppInput::OpenTabOverview);
                    },
                );
                *hover_motion_slot.borrow_mut() = Some(src);
            });
            let hover_leave_slot = top_edge_hover_src.clone();
            edge_drop_motion.connect_leave(move |_| {
                if let Some(prev) = hover_leave_slot.borrow_mut().take() {
                    prev.remove();
                }
            });
            workspace_overlay.connect_destroy(move |_| {
                if let Some(prev) = top_edge_hover_src.borrow_mut().take() {
                    prev.remove();
                }
            });
            workspace_overlay.add_controller(edge_drop_motion);
        }

        let tv_weak = inner_ref.borrow().tab_view.downgrade();
        let tx_move = tx.clone();
        let tx_color = tx.clone();
        let tx_title = tx.clone();
        let tx_menu_focus = tx.clone();
        let ov_for_menu_close = tab_overview.downgrade();
        let inner_for_menu = Rc::downgrade(&inner_ref);
        let inner_for_menu_cwd = Rc::downgrade(&inner_ref);
        let context_tab_bar = inner_ref.borrow().tab_bar.clone();
        let context_tab_view = inner_ref.borrow().tab_view.clone();
        let tab_menu = TabContextMenu::new(
            &workspace_overlay,
            &context_tab_view,
            TabContextCallbacks {
                on_close_page: Box::new(move |page| {
                    if let Some(tv) = tv_weak.upgrade() {
                        tv.close_page(&page);
                    }
                }),
                on_move_to_new_window: Box::new(move |page| {
                    let key = page.child().as_ptr() as usize;
                    let _ = tx_move.send_blocking(AppInput::MoveTabToNewWindowRequest(key));
                }),
                on_set_color: Box::new(move |page, color| {
                    let key = page.child().as_ptr() as usize;
                    let _ = tx_color.send_blocking(AppInput::SetTabColor(key, color));
                }),
                on_set_title: Box::new(move |page, title| {
                    let key = page.child().as_ptr() as usize;
                    let _ = tx_title.send_blocking(AppInput::SetTabTitle(key, title));
                }),
                get_custom_title: Box::new(move |page| {
                    let inner_rc = inner_for_menu.upgrade()?;
                    let inner = inner_rc.borrow();
                    let key = page.child().as_ptr() as usize;
                    inner
                        .tab_by_widget_key(key)
                        .and_then(|t| t.custom_title.clone())
                }),
                get_cwd: Box::new(move |page| {
                    let inner_rc = inner_for_menu_cwd.upgrade()?;
                    let inner = inner_rc.borrow();
                    let key = page.child().as_ptr() as usize;
                    inner
                        .tab_by_widget_key(key)
                        .and_then(|t| t.cwd.clone().or_else(|| t.controller.working_dir()))
                }),
                on_menu_closed: Box::new(move || {
                    if let Some(ov) = ov_for_menu_close.upgrade()
                        && ov.is_open()
                    {
                        ov.restore_focus();
                    } else {
                        let _ = tx_menu_focus.send_blocking(AppInput::FocusActiveTerminal);
                    }
                }),
            },
        );
        {
            let menu_for_bar = tab_menu.clone();
            context_tab_bar.set_on_context_menu(move |tab_widget, page| {
                menu_for_bar.popup_for_widget(tab_widget, page);
            });
            let menu_for_ov = tab_menu.clone();
            tab_overview.set_on_context_menu(move |anchor_widget, page| {
                menu_for_ov.popup_for_widget(anchor_widget, page);
            });
        }
        inner_ref.borrow_mut().tab_menu = Some(tab_menu);

        // Close `rx` and unparent custom popovers on window destruction so the
        // `rx.recv()` task, subscriber tasks, and `AppWindowInner` are freed cleanly.
        {
            let rx_destroy = rx.clone();
            let inner_weak_destroy = Rc::downgrade(&inner_ref);
            window.connect_destroy(move |_| {
                if let Some(inner_rc) = inner_weak_destroy.upgrade()
                    && let Ok(mut inner) = inner_rc.try_borrow_mut()
                {
                    crate::update::broadcast::teardown_active_toast_programmatically(&mut inner);
                    crate::update::asset_updates::teardown_active_toast_programmatically(
                        &mut inner,
                    );
                    inner.command_palette.unparent();
                    inner.sidebar_menu.unparent();
                    if let Some(tm) = inner.tab_menu.take() {
                        tm.unparent();
                    }
                }
                rx_destroy.close();
            });
        }

        let tab_view_clone1 = inner_ref.borrow().tab_view.clone();
        let tx_detach = tx.clone();
        let inner_detach = Rc::downgrade(&inner_ref);
        tab_view_clone1.connect_page_detached(move |_, page, _| {
            let key = page.child().as_ptr() as usize;
            if let Some(inner_rc) = inner_detach.upgrade()
                && let Ok(mut inner) = inner_rc.try_borrow_mut()
            {
                crate::update::tabs::tab_page_detached(&mut inner, key);
            } else {
                let _ = tx_detach.send_blocking(AppInput::TabPageDetached(key));
            }
        });

        let tab_view_clone2 = inner_ref.borrow().tab_view.clone();
        let tx_attach = tx.clone();
        let inner_attach = Rc::downgrade(&inner_ref);
        tab_view_clone2.connect_page_attached(move |_, page, _| {
            let key = page.child().as_ptr() as usize;
            if let Some(inner_rc) = inner_attach.upgrade()
                && let Ok(mut inner) = inner_rc.try_borrow_mut()
            {
                crate::update::tabs::tab_page_attached(&mut inner, key);
            } else {
                let _ = tx_attach.send_blocking(AppInput::TabPageAttached(key));
            }
        });

        if is_drag_window {
            crate::update::update(&inner_ref, AppInput::AdoptOrphanTabs);
        }

        // Create the initial terminal tab synchronously before `window.present()` so the
        // terminal widget and its background color/opacity are rendered on Frame 1 with
        // zero transparent gap.
        let initial_tab_id = if !is_drag_window && inner_ref.borrow().tabs.is_empty() {
            crate::update::update(&inner_ref, AppInput::NewTab);
            is_blank_initial_tab
                .then(|| inner_ref.borrow().tabs.first().map(|t| t.id.clone()))
                .flatten()
        } else {
            None
        };

        // Apply headerbar/chromeless chrome before `window.present()` so Frame 1 never flashes
        // a visible headerbar when `hide_headerbar = true`.
        if let Ok(mut inner) = inner_ref.try_borrow_mut() {
            crate::update::window_state::apply_headerbar_visibility(&mut inner);
        }

        if !is_drag_window {
            let tx_startup = tx.clone();
            let window_weak = window.downgrade();
            let detached_btn_weak = inner_ref.borrow().detached_btn.downgrade();
            gtk::glib::spawn_future_local(async move {
                let agent = boxxy_terminal::get_agent().await;

                {
                    let agent_bg = agent.clone();
                    let tx_bg = tx_startup.clone();
                    gtk::glib::spawn_future_local(async move {
                        if let Ok((status, on_battery)) = agent_bg.get_maintenance_status().await {
                            let _ = tx_bg
                                .send(AppInput::RefreshMaintenanceStatus(status, on_battery))
                                .await;
                        }
                        if let Ok(mcp_statuses) = agent_bg.get_mcp_statuses().await {
                            let _ = tx_bg.send(AppInput::RefreshMcpStatuses(mcp_statuses)).await;
                        }
                    });
                }

                let mut restored_any = false;
                if let Ok(pending_restores) = agent.take_pending_restores().await
                    && !pending_restores.is_empty()
                {
                    if pending_restores.iter().any(|(pid, _)| *pid == 0) {
                        if let Ok(all_detached) = agent.list_detached_sessions_detailed().await
                            && !all_detached.is_empty()
                        {
                            restored_any = true;
                            let _ = tx_startup
                                .send(AppInput::ReattachDetachedBatch(all_detached))
                                .await;
                        }
                    } else {
                        for (pid, cwd) in pending_restores {
                            restored_any = true;
                            let cwd_opt = (!cwd.is_empty()).then_some(cwd);
                            let _ = tx_startup
                                .send(AppInput::ReattachDetachedSession(pid, cwd_opt))
                                .await;
                        }
                    }
                }
                if let Ok(pending_spawns) = agent.take_pending_character_spawns().await
                    && !pending_spawns.is_empty()
                {
                    for (char_id, cwd) in pending_spawns {
                        restored_any = true;
                        let cwd_opt = (!cwd.is_empty()).then_some(cwd);
                        let _ = tx_startup
                            .send(AppInput::SpawnCharacterTab(char_id, cwd_opt))
                            .await;
                    }
                }
                if let Ok(pending_conts) = agent.take_pending_session_continuations().await
                    && !pending_conts.is_empty()
                {
                    for (holder_id, session_id, char_id, cwd) in pending_conts {
                        restored_any = true;
                        let cwd_opt = (!cwd.is_empty()).then_some(cwd);
                        let _ = tx_startup
                            .send(AppInput::ContinueCharacterSessionTab {
                                holder_id,
                                session_id,
                                character_id: char_id,
                                cwd: cwd_opt,
                            })
                            .await;
                    }
                }
                if restored_any {
                    if let Some(init_id) = initial_tab_id {
                        let _ = tx_startup.send(AppInput::CloseTab(init_id)).await;
                    }
                } else {
                    let _ = tx_startup.send(AppInput::EnsureInitialTab).await;
                }

                // Perform first-boot / What's New marker inspection off the GTK main thread.
                let startup_dialog = boxxy_sys_utils::runtime()
                    .spawn_blocking(move || {
                        let whats_new =
                            crate::updater::whats_new::take_whats_new_pending().map(|pending| {
                                let cached =
                                    crate::updater::whats_new::load_cached_changelog_summary(
                                        &pending,
                                    );
                                (pending, cached)
                            });
                        if whats_new.is_some() {
                            return (whats_new, false);
                        }
                        let first_boot =
                            is_interactive_launch && boxxy_preferences::take_first_boot_pending();
                        if first_boot {
                            let _ = crate::sound::ensure_gstreamer_init();
                        }
                        (None, first_boot)
                    })
                    .await
                    .ok();
                if let Some((whats_new_opt, first_boot)) = startup_dialog {
                    if let Some((pending, cached)) = whats_new_opt {
                        let _ = tx_startup
                            .send(AppInput::ShowWhatsNewDialog(pending, cached.map(Box::new)))
                            .await;
                    } else if first_boot {
                        let _ = tx_startup.send(AppInput::ShowWelcomeDialog).await;
                    }
                }

                if let Ok(pending_notifs) = agent.take_pending_notifications().await {
                    for notif in pending_notifs {
                        let _ = tx_startup
                            .send(AppInput::PresentDaemonNotification(Box::new(notif)))
                            .await;
                    }
                }

                if let Ok(detached) = agent.list_detached_sessions_detailed().await {
                    let _ = tx_startup
                        .send(AppInput::UpdateDetachedSessionsBadge(detached))
                        .await;
                }

                // Session creation/removal arrives immediately via `DetachedSessionsChanged`
                // on D-Bus; only refresh `waiting_for_input` when at least one detached
                // background shell exists and this window is visible (`!is_suspended()`).
                loop {
                    gtk::glib::timeout_future(std::time::Duration::from_secs(3)).await;
                    let Some(win) = window_weak.upgrade() else {
                        break;
                    };
                    if tx_startup.is_closed() {
                        break;
                    }
                    let has_detached = detached_btn_weak
                        .upgrade()
                        .is_some_and(|btn| btn.is_visible());
                    if has_detached
                        && !win.is_suspended()
                        && tx_startup
                            .send(AppInput::RefreshDetachedSessions)
                            .await
                            .is_err()
                    {
                        break;
                    }
                }
            });
        }

        // Background update check (10s after startup, then once every hour)
        if !is_drag_window && boxxy_sys_utils::can_self_update() {
            let tx_update = tx.clone();
            tokio::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(10)).await;
                loop {
                    if tx_update.is_closed() {
                        break;
                    }
                    match crate::updater::Updater::check_for_update().await {
                        Ok(Some(info)) => {
                            let notification =
                                crate::widgets::notification::Notification::new_update(
                                    &info.current_commit,
                                    &info.new_commit,
                                    &info.date,
                                    &info.download_url,
                                    info.checksum_source,
                                );
                            if tx_update
                                .send(AppInput::PushGlobalNotification(Box::new(notification)))
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                        Ok(None) => {}
                        Err(e) => {
                            log::warn!("Background update check failed: {e:#}");
                        }
                    }

                    tokio::time::sleep(std::time::Duration::from_secs(3600)).await;
                }
            });
        } else if !boxxy_sys_utils::can_self_update() {
            log::debug!("Self-updater is disabled. Skipping update check.");
        }

        if !is_drag_window {
            boxxy_broadcast::start_background_poller();
            crate::update::asset_updates::start_background_poller();
        }

        window.present();

        if !is_drag_window && let Ok(mut inner) = inner_ref.try_borrow_mut() {
            crate::update::window_state::maybe_notify_broken_default_model(&mut inner);
        }

        // Hydrate Command Palette bookmarks asynchronously off the UI thread after
        // the window has presented on screen.
        let cp_initial = command_palette;
        gtk::glib::spawn_future_local(async move {
            sync_bookmarks_to_palette(&cp_initial).await;
        });

        gtk::glib::spawn_future_local({
            let inner_ref = inner_ref.clone();
            async move {
                while let Ok(msg) = rx.recv().await {
                    crate::update::update(&inner_ref, msg);
                }
            }
        });

        Self { _window: window }
    }

    fn build_sidebar(
        tx: &async_channel::Sender<AppInput>,
        claw: &ClawSidebarComponent,
        bookmarks_sidebar: &BookmarksSidebarComponent,
        theme_selector: &ThemeSelectorComponent,
        app_state: &AppState,
        current_settings: &Settings,
    ) -> (
        gtk::Overlay,
        adw::ToolbarView,
        adw::HeaderBar,
        adw::ViewStack,
    ) {
        let sidebar_toolbar = adw::ToolbarView::new();
        sidebar_toolbar.add_css_class("sidebar-toolbar");
        sidebar_toolbar.set_overflow(gtk::Overflow::Hidden);
        sidebar_toolbar.set_width_request(current_settings.ai_chat_width);

        let view_stack = adw::ViewStack::new();

        let claw_page = view_stack.add_titled(claw.widget(), Some("claw"), "Claw");
        claw_page.set_icon_name(Some("boxxy-boxxyclaw-symbolic"));

        let bookmarks_page =
            view_stack.add_titled(bookmarks_sidebar.widget(), Some("bookmarks"), "Bookmarks");
        bookmarks_page.set_icon_name(Some("boxxy-bookmark-filled-symbolic"));

        let themes_page = view_stack.add_titled(theme_selector.widget(), Some("themes"), "Colors");
        themes_page.set_icon_name(Some("boxxy-appearance-symbolic"));

        let initial_page = match app_state.active_sidebar_page.as_str() {
            "claw" | "bookmarks" | "themes" => app_state.active_sidebar_page.as_str(),
            _ => "claw",
        };
        view_stack.set_visible_child_name(initial_page);

        let tx_page = tx.clone();
        view_stack.connect_visible_child_name_notify(move |stack| {
            if let Some(name) = stack.visible_child_name() {
                let _ = tx_page.send_blocking(AppInput::SidebarPageChanged(name.to_string()));
            }
        });

        let switcher = adw::ViewSwitcher::builder()
            .stack(&view_stack)
            .policy(adw::ViewSwitcherPolicy::Narrow)
            .build();

        let sidebar_header = adw::HeaderBar::builder()
            .title_widget(&switcher)
            .show_start_title_buttons(!current_settings.hide_headerbar)
            .show_end_title_buttons(!current_settings.hide_headerbar)
            .build();
        sidebar_header.add_css_class("flat");
        sidebar_header.add_css_class("sidebar-header");

        let sidebar_content_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        sidebar_content_box.set_hexpand(true);
        sidebar_content_box.append(&sidebar_header);
        sidebar_content_box.append(&view_stack);

        sidebar_toolbar.set_content(Some(&sidebar_content_box));

        // Keep width at 4px so it sits strictly inside the 5px right margin of sidebar scrollbars
        // and never blocks grabbing or dragging the scrollbar thumb.
        let handle_event_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
        handle_event_box.set_width_request(4);
        handle_event_box.set_halign(gtk::Align::End);
        handle_event_box.set_vexpand(true);
        handle_event_box.add_css_class("sidebar-resize-handle");
        handle_event_box.set_cursor_from_name(Some("col-resize"));

        let drag = gtk::GestureDrag::new();
        let start_width = Rc::new(Cell::new(0));
        let last_width = Rc::new(Cell::new(0));

        drag.connect_drag_begin(glib::clone!(
            #[weak]
            sidebar_toolbar,
            #[strong]
            start_width,
            #[strong]
            last_width,
            move |_, _, _| {
                let w = sidebar_toolbar.width();
                start_width.set(w);
                last_width.set(w);
            }
        ));

        // Resize the widget smoothly during drag without persisting settings to disk on every motion step.
        drag.connect_drag_update(glib::clone!(
            #[weak]
            sidebar_toolbar,
            #[strong]
            start_width,
            #[strong]
            last_width,
            move |_, offset_x, _| {
                let true_offset_x = offset_x + f64::from(last_width.get() - start_width.get());
                let offset_snapped = (true_offset_x as i32 / 10) * 10;
                if offset_snapped == 0 {
                    return;
                }
                let target_width = (start_width.get() + offset_snapped).clamp(200, 800);
                if target_width != last_width.get() {
                    sidebar_toolbar.set_width_request(target_width);
                    last_width.set(target_width);
                }
            }
        ));

        let tx_drag_end = tx.clone();
        drag.connect_drag_end(glib::clone!(
            #[weak]
            sidebar_toolbar,
            #[strong]
            start_width,
            #[strong]
            last_width,
            move |_, offset_x, _| {
                let true_offset_x = offset_x + f64::from(last_width.get() - start_width.get());
                let offset_snapped = (true_offset_x as i32 / 10) * 10;
                let target_width = (start_width.get() + offset_snapped).clamp(200, 800);
                sidebar_toolbar.set_width_request(target_width);
                last_width.set(target_width);
                let _ = tx_drag_end.send_blocking(AppInput::SidebarWidthChanged(target_width));
            }
        ));
        handle_event_box.add_controller(drag);

        let sidebar_overlay = gtk::Overlay::new();
        sidebar_overlay.add_css_class("sidebar-shell");
        sidebar_overlay.set_child(Some(&sidebar_toolbar));
        sidebar_overlay.add_overlay(&handle_event_box);

        (sidebar_overlay, sidebar_toolbar, sidebar_header, view_stack)
    }

    fn build_content_area(
        tx: &async_channel::Sender<AppInput>,
        tab_view: &adw::TabView,
        _current_settings: &Settings,
    ) -> (
        adw::ToolbarView,
        adw::HeaderBar,
        gtk::Button,
        gtk::Label,
        BoxxyTabBar,
    ) {
        tab_view.add_css_class("terminal-tab-view");
        // Disable Libadwaita's implicit shortcuts (`Alt+1..9`, `Ctrl+Shift+PageUp/Down`, etc.)
        // so `boxxy-keybindings` is the single source of truth and never steals shell/TUI keys.
        tab_view.remove_shortcuts(adw::TabViewShortcuts::ALL_SHORTCUTS);

        let content_toolbar = adw::ToolbarView::new();
        content_toolbar.add_css_class("terminal-toolbar");
        content_toolbar.set_top_bar_style(adw::ToolbarStyle::Flat);

        let content_header = adw::HeaderBar::builder().show_title(false).build();
        content_header.add_css_class("flat");
        content_header.add_css_class("terminal-header");
        content_header.add_css_class("content-header");

        let tab_bar = BoxxyTabBar::new(tab_view);
        tab_bar.set_hexpand(true);
        tab_bar.set_margin_start(36);

        let tx_tab_drop = tx.clone();
        tab_bar.set_on_pane_drop(move |source_pane_id, target_page_key| {
            let _ = tx_tab_drop.send_blocking(AppInput::DropPaneOnTab {
                source_pane_id,
                target_page_key,
            });
        });

        let tx_tab_detach = tx.clone();
        tab_bar.set_on_detach_to_new_window(move |page_key| {
            let _ = tx_tab_detach.send_blocking(AppInput::MoveTabToNewWindowRequest(page_key));
        });

        let toggle_sidebar_btn = gtk::Button::builder()
            .icon_name("boxxy-dock-left-symbolic")
            .tooltip_text("Toggle Sidebar")
            .focus_on_click(false)
            .action_name("win.toggle-sidebar")
            .build();
        content_header.pack_start(&toggle_sidebar_btn);

        let tab_overview_btn = gtk::Button::builder()
            .icon_name("boxxy-tab-overview-symbolic")
            .css_classes(["image-button", "tab-overview-btn"])
            .tooltip_text("Tab Overview")
            .focus_on_click(false)
            .action_name("win.tab-overview")
            .build();
        {
            // Hovering a dragged split pane over the Tab Overview button auto-opens the
            // overview after 350ms so panes can be dropped onto any tab card.
            let hover_src: Rc<RefCell<Option<glib::SourceId>>> = Rc::new(RefCell::new(None));
            let drop_motion = gtk::DropControllerMotion::new();
            let hover_enter = hover_src.clone();
            let tx_hover_ov = tx.clone();
            drop_motion.connect_enter(move |ctrl, _, _| {
                let is_pane_drag = ctrl.drop().is_some_and(|d| {
                    d.formats()
                        .contains_type(boxxy_terminal::PaneDragPayload::static_type())
                });
                if !is_pane_drag {
                    return;
                }
                if let Some(prev) = hover_enter.borrow_mut().take() {
                    prev.remove();
                }
                let hover_clear = hover_enter.clone();
                let tx_open = tx_hover_ov.clone();
                let src = glib::timeout_add_local_once(
                    std::time::Duration::from_millis(350),
                    move || {
                        *hover_clear.borrow_mut() = None;
                        let _ = tx_open.send_blocking(AppInput::OpenTabOverview);
                    },
                );
                *hover_enter.borrow_mut() = Some(src);
            });
            drop_motion.connect_leave(move |_| {
                if let Some(prev) = hover_src.borrow_mut().take() {
                    prev.remove();
                }
            });
            tab_overview_btn.add_controller(drop_motion);
        }
        content_header.pack_end(&tab_overview_btn);

        // Slim status indicator pill for detached Background Shells
        let badge_content = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        badge_content.set_valign(gtk::Align::Center);
        let badge_icon = gtk::Image::builder()
            .icon_name("utilities-terminal-symbolic")
            .pixel_size(13)
            .valign(gtk::Align::Center)
            .build();
        let detached_count_lbl = gtk::Label::builder()
            .label("0")
            .valign(gtk::Align::Center)
            .css_classes(["monospace", "detached-shells-count"])
            .build();
        badge_content.append(&badge_icon);
        badge_content.append(&detached_count_lbl);

        let detached_btn = gtk::Button::builder()
            .child(&badge_content)
            .css_classes(["flat", "detached-shells-pill"])
            .valign(gtk::Align::Center)
            .focus_on_click(false)
            .margin_end(4)
            .tooltip_text("Background Shells")
            .action_name("win.detached-sessions")
            .visible(false)
            .build();
        detached_btn.set_cursor_from_name(Some("pointer"));
        content_header.pack_end(&detached_btn);

        if let Some(tag_text) = boxxy_sys_utils::dev_header_tag() {
            let tooltip = format!(
                "Isolated development instance ({})",
                boxxy_sys_utils::get_config_dir().display()
            );
            let dev_tag = gtk::Label::builder()
                .label(&tag_text)
                .valign(gtk::Align::Center)
                .css_classes(["monospace", "dev-mode-tag"])
                .tooltip_text(&tooltip)
                .build();
            content_header.pack_end(&dev_tag);
        }

        content_header.pack_start(&tab_bar);

        if let Some(start_box) = tab_bar.parent() {
            start_box.set_halign(gtk::Align::Fill);
            start_box.set_hexpand(true);
        }

        content_toolbar.add_top_bar(&content_header);
        content_toolbar.set_content(Some(tab_view));
        tab_bar.install_header_drag_guard();

        let tx_closetab = tx.clone();
        tab_view.connect_close_page(move |_, page| {
            let key = page.child().as_ptr() as usize;
            let _ = tx_closetab.send_blocking(AppInput::CloseTabRequest(key));
            gtk::glib::Propagation::Stop
        });

        (
            content_toolbar,
            content_header,
            detached_btn,
            detached_count_lbl,
            tab_bar,
        )
    }
}
