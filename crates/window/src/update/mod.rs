pub mod asset_updates;
pub mod broadcast;
pub mod broadcast_dialog;
pub mod claw;
pub mod close_dialog;
pub mod detached_sessions;
pub mod events;
pub mod notifications;
pub mod split;
pub mod store;
pub mod tab_bar_sync;
pub mod tabs;
pub mod welcome_dialog;
pub mod whats_new_dialog;
pub mod window_state;

use gtk4::prelude::*;
use libadwaita as adw;
use std::cell::RefCell;
use std::rc::Rc;

use crate::state::{AppInput, AppWindowInner, ToastRequest};

fn is_active_tab_claw_drawer_visible(inner: &AppWindowInner) -> bool {
    inner
        .active_tab()
        .is_some_and(|t| t.controller.is_active_claw_drawer_visible())
}

fn open_preferences_page(inner: &mut AppWindowInner, page: Option<&str>) {
    let win: gtk4::Window = inner.window.clone().upcast();
    let prefs = inner.ensure_preferences();
    if let Some(page_name) = page {
        prefs.show_page(page_name);
    }
    prefs.show(&win);
}

pub fn update(inner_ref: &Rc<RefCell<AppWindowInner>>, input: AppInput) {
    let mut inner = inner_ref.borrow_mut();
    match input {
        AppInput::NewWindow => {
            window_state::new_window(&inner);
        }
        AppInput::NewTab => {
            tabs::new_tab(&mut inner);
        }
        AppInput::NextTab => {
            let n = inner.tab_view.n_pages();
            if n > 1
                && let Some(cur) = inner.tab_view.selected_page()
            {
                tab_bar_sync::capture_active_tab_thumbnail(&inner);
                let pos = inner.tab_view.page_position(&cur);
                let next = inner.tab_view.nth_page((pos + 1) % n);
                inner.tab_view.set_selected_page(&next);
            }
        }
        AppInput::PrevTab => {
            let n = inner.tab_view.n_pages();
            if n > 1
                && let Some(cur) = inner.tab_view.selected_page()
            {
                tab_bar_sync::capture_active_tab_thumbnail(&inner);
                let pos = inner.tab_view.page_position(&cur);
                let prev = inner.tab_view.nth_page((pos + n - 1) % n);
                inner.tab_view.set_selected_page(&prev);
            }
        }
        AppInput::ToggleTabOverview => {
            if inner.tab_overview.is_open() {
                inner.tab_overview.close();
            } else {
                if inner.floating_sidebar.is_open() {
                    inner.floating_sidebar.close_immediate();
                    inner.sidebar_visible = false;
                }
                tab_bar_sync::capture_active_tab_thumbnail(&inner);
                inner.tab_overview.open();
                tab_bar_sync::sync_tab_titles(&mut inner);
            }
        }
        AppInput::OpenTabOverview => {
            if !inner.tab_overview.is_open() {
                if inner.floating_sidebar.is_open() {
                    inner.floating_sidebar.close_immediate();
                    inner.sidebar_visible = false;
                }
                tab_bar_sync::capture_active_tab_thumbnail(&inner);
                inner.tab_overview.open();
                tab_bar_sync::sync_tab_titles(&mut inner);
            }
        }
        AppInput::CloseTabOverview => {
            if inner.tab_overview.is_open() {
                inner.tab_overview.close();
            }
        }
        AppInput::SelectTabIndex(idx) => {
            if idx >= 0 && idx < inner.tab_view.n_pages() {
                tab_bar_sync::capture_active_tab_thumbnail(&inner);
                if inner.tab_overview.is_open() {
                    inner.tab_overview.close();
                }
                let page = inner.tab_view.nth_page(idx);
                inner.tab_view.set_selected_page(&page);
            }
        }
        AppInput::EnsureInitialTab => {
            if inner.tabs.is_empty() {
                tabs::new_tab(&mut inner);
            }
        }
        AppInput::NewTabLaunch(spec) => {
            tabs::new_tab_launch(&mut inner, spec);
        }
        AppInput::CloseTabRequest(key) => {
            tabs::close_tab_request(inner_ref, &mut inner, key);
        }
        AppInput::CloseTab(id) => {
            tabs::close_tab(&mut inner, id);
        }
        AppInput::CloseActiveTab => {
            if let Some(page) = inner.tab_view.selected_page() {
                inner.tab_view.close_page(&page);
            }
        }
        AppInput::HandleTerminalEvent(event) => {
            events::handle_terminal_event(&mut inner, *event);
        }
        AppInput::MoveTabToNewWindowRequest(key) => {
            tabs::move_tab_to_new_window_request(&mut inner, key);
        }
        AppInput::SetTabColor(key, color) => {
            tabs::set_tab_color(&mut inner, key, color);
        }
        AppInput::SetTabTitle(key, title) => {
            tabs::set_tab_title(&mut inner, key, title);
        }
        AppInput::AdoptOrphanTabs => {
            tabs::adopt_orphan_tabs(&mut inner);
        }
        AppInput::FocusActiveTerminal => {
            tabs::focus_active_terminal(&mut inner);
        }
        AppInput::TabPageAttached(key) => {
            tabs::tab_page_attached(&mut inner, key);
        }
        AppInput::TabPageDetached(key) => {
            tabs::tab_page_detached(&mut inner, key);
        }
        AppInput::ToggleHeaderBar => {
            let settings = boxxy_preferences::Settings::update(|s| {
                s.hide_headerbar = !s.hide_headerbar;
            });
            let hidden = settings.hide_headerbar;
            window_state::settings_changed(&mut inner, (*settings).clone());
            let toast_msg = if hidden {
                "Header bar hidden — press Ctrl+Shift+G or right-click for Tabs Overview"
            } else {
                "Header bar visible"
            };
            let toast = adw::Toast::new(toast_msg);
            toast.set_use_markup(false);
            toast.set_timeout(2);
            inner.toast_overlay.add_toast(toast);
        }
        AppInput::ToggleSidebar => {
            window_state::toggle_sidebar(&mut inner);
        }
        AppInput::OpenSidebar => {
            window_state::open_sidebar(&mut inner);
        }
        AppInput::SidebarVisibleChanged(visible) => {
            window_state::sidebar_visible_changed(&mut inner, visible);
        }
        AppInput::SidebarPageChanged(page) => {
            window_state::sidebar_page_changed(&mut inner, page);
        }
        AppInput::OpenPreferences => {
            open_preferences_page(&mut inner, None);
        }
        AppInput::OpenPreferencesPage(ref page) => {
            open_preferences_page(&mut inner, Some(page));
        }
        AppInput::OpenThemesPreferences => {
            open_preferences_page(&mut inner, Some("themes"));
        }
        AppInput::OpenApisPreferences => {
            open_preferences_page(&mut inner, Some("apis"));
        }
        AppInput::OpenMcpPreferences => {
            open_preferences_page(&mut inner, Some("mcp"));
        }
        AppInput::OpenShortcuts => {
            open_preferences_page(&mut inner, Some("shortcuts"));
        }
        AppInput::OpenAbout => {
            open_preferences_page(&mut inner, Some("about"));
        }
        AppInput::OpenBookmarks => {
            tabs::open_bookmarks(&mut inner);
        }
        AppInput::CloseBookmarks => {
            tabs::close_bookmarks(&mut inner);
        }
        AppInput::OpenWelcome => {
            welcome_dialog::open_welcome(&inner);
        }
        AppInput::OpenWhatsNew => {
            whats_new_dialog::open_whats_new(&inner);
        }
        AppInput::OpenBroadcasts => {
            broadcast_dialog::open_broadcasts(inner_ref, &mut inner);
        }
        AppInput::OpenBroadcastArticle(article_id) => {
            broadcast_dialog::open_broadcast_article(inner_ref, &mut inner, article_id);
        }
        AppInput::CheckPendingBroadcast => {
            drop(inner);
            broadcast::check_pending_broadcast(inner_ref);
        }
        AppInput::CheckPendingAssetUpdates => {
            drop(inner);
            asset_updates::check_pending_asset_updates(inner_ref);
        }
        AppInput::OpenAssetUpdates { force_check } => {
            store::open_store_dialog(&mut inner, Some("updates"), None, force_check);
        }
        AppInput::DismissActiveAssetUpdateToast => {
            asset_updates::teardown_active_toast_programmatically(&mut inner);
        }
        AppInput::OpenInFiles => {
            if let Some(tc) = inner.active_tab() {
                tc.controller.open_in_files();
            }
        }
        AppInput::CommandPalette => {
            inner.command_palette.show(&inner.window);
        }
        AppInput::SettingsChanged(settings) => {
            window_state::settings_changed(&mut inner, *settings);
        }
        AppInput::ToggleClawCodeBlocks => {
            let settings = boxxy_preferences::Settings::update(|s| {
                s.always_show_code_blocks = !s.always_show_code_blocks;
            });
            let enabled = settings.always_show_code_blocks;
            window_state::settings_changed(&mut inner, (*settings).clone());
            let toast_msg = if enabled {
                "Claw Code & Diff Blocks: Always Expanded"
            } else {
                "Claw Code & Diff Blocks: Collapsed in Trace"
            };
            let toast = adw::Toast::new(toast_msg);
            toast.set_use_markup(false);
            toast.set_timeout(3);
            inner.toast_overlay.add_toast(toast);
        }
        AppInput::ToggleShaders => {
            let settings = boxxy_preferences::Settings::update(|s| {
                s.enable_shaders = !s.enable_shaders;
            });
            let enabled = settings.enable_shaders;
            window_state::settings_changed(&mut inner, (*settings).clone());
            let toast_msg = if enabled {
                "Terminal Shaders: Enabled"
            } else {
                "Terminal Shaders: Disabled"
            };
            let toast = adw::Toast::new(toast_msg);
            toast.set_use_markup(false);
            toast.set_timeout(3);
            inner.toast_overlay.add_toast(toast);
        }
        AppInput::ToggleShaderReadability => {
            let settings = boxxy_preferences::Settings::update(|s| {
                s.shader_readability_mode = !s.shader_readability_mode;
            });
            let enabled = settings.shader_readability_mode;
            window_state::settings_changed(&mut inner, (*settings).clone());
            let toast_msg = if enabled {
                "Shader Readability Dimming: Enabled"
            } else {
                "Shader Readability Dimming: Disabled"
            };
            let toast = adw::Toast::new(toast_msg);
            toast.set_use_markup(false);
            toast.set_timeout(3);
            inner.toast_overlay.add_toast(toast);
        }
        AppInput::ReloadCustomShaders => {
            boxxy_terminal::reload_all_live_pane_shaders();
            let toast = adw::Toast::new("Reloaded custom shaders");
            toast.set_use_markup(false);
            toast.set_timeout(3);
            inner.toast_overlay.add_toast(toast);
        }
        AppInput::ZoomIn => {
            if is_active_tab_claw_drawer_visible(&inner) {
                boxxy_terminal::TerminalComponent::zoom_in_claw_overlay();
                return;
            }
            let settings = boxxy_preferences::Settings::update(|s| {
                s.font_size += 1;
            });
            window_state::settings_changed(&mut inner, (*settings).clone());
        }
        AppInput::ZoomOut => {
            if is_active_tab_claw_drawer_visible(&inner) {
                boxxy_terminal::TerminalComponent::zoom_out_claw_overlay();
                return;
            }
            if boxxy_preferences::Settings::load().font_size > 4 {
                let settings = boxxy_preferences::Settings::update(|s| {
                    if s.font_size > 4 {
                        s.font_size -= 1;
                    }
                });
                window_state::settings_changed(&mut inner, (*settings).clone());
            }
        }
        AppInput::ResetZoom => {
            if is_active_tab_claw_drawer_visible(&inner) {
                boxxy_terminal::TerminalComponent::reset_claw_overlay_zoom();
                return;
            }
            let default_font_size = boxxy_preferences::Settings::default().font_size;
            let settings = boxxy_preferences::Settings::update(|s| {
                s.font_size = default_font_size;
            });
            window_state::settings_changed(&mut inner, (*settings).clone());
        }
        AppInput::SplitVertical => {
            split::split_vertical(&mut inner);
        }
        AppInput::SplitHorizontal => {
            split::split_horizontal(&mut inner);
        }
        AppInput::CloseSplit => {
            split::close_split(inner_ref, &mut inner);
        }
        AppInput::ToggleMaximize => {
            split::toggle_maximize(&mut inner);
        }
        AppInput::FocusLeft => {
            split::focus(&mut inner, boxxy_terminal::Direction::Left);
        }
        AppInput::FocusRight => {
            split::focus(&mut inner, boxxy_terminal::Direction::Right);
        }
        AppInput::FocusUp => {
            split::focus(&mut inner, boxxy_terminal::Direction::Up);
        }
        AppInput::FocusDown => {
            split::focus(&mut inner, boxxy_terminal::Direction::Down);
        }
        AppInput::SwapLeft => {
            split::swap(&mut inner, boxxy_terminal::Direction::Left);
        }
        AppInput::SwapRight => {
            split::swap(&mut inner, boxxy_terminal::Direction::Right);
        }
        AppInput::SwapUp => {
            split::swap(&mut inner, boxxy_terminal::Direction::Up);
        }
        AppInput::SwapDown => {
            split::swap(&mut inner, boxxy_terminal::Direction::Down);
        }
        AppInput::MovePaneToSplit {
            source_pane_id,
            target_pane_id,
            direction,
        } => {
            split::move_pane_to_split(&mut inner, source_pane_id, target_pane_id, direction);
        }
        AppInput::DropPaneOnTab {
            source_pane_id,
            target_page_key,
        } => {
            split::drop_pane_on_tab(&mut inner, source_pane_id, target_page_key);
        }
        AppInput::ShowThemesSidebar => {
            window_state::show_themes_sidebar(&mut inner);
        }
        AppInput::ShowClawSidebar => {
            window_state::show_claw_sidebar(&mut inner);
        }
        AppInput::ShowBookmarksSidebar => {
            window_state::show_bookmarks_sidebar(&mut inner);
        }
        AppInput::ExecuteBookmark(name, filename, script) => {
            let template = boxxy_bookmarks::parser::BookmarkTemplate::parse(&script);
            if let Some(tab) = inner.active_tab() {
                tab.controller.show_bookmark_proposal(
                    &name,
                    &filename,
                    &script,
                    template.placeholders,
                );
            }
        }
        AppInput::ExecuteInNewTab(name, filename, script) => {
            let template = boxxy_bookmarks::parser::BookmarkTemplate::parse(&script);
            let placeholders = template.placeholders;
            tabs::new_tab(&mut inner);

            if let Some(tab) = inner.active_tab() {
                let tc = tab.controller.clone();
                gtk4::glib::timeout_add_local_once(
                    std::time::Duration::from_millis(150),
                    move || {
                        tc.show_bookmark_proposal(&name, &filename, &script, placeholders);
                    },
                );
            }
        }
        AppInput::SetClawActive(active, pane_id) => {
            claw::set_claw_active(&mut inner, active, pane_id);
        }
        AppInput::SetClawActiveGlobal(active) => {
            claw::set_claw_active_global(&mut inner, active);
        }
        AppInput::ThemeSelected(palette) => {
            window_state::theme_selected(&mut inner, *palette);
        }
        AppInput::ReloadEngine => {
            claw::reload_engine(&mut inner);
        }
        AppInput::ModelSelection => {
            claw::open_model_selection(&inner, None, false);
        }
        AppInput::ModelSelectionFor(character_id) => {
            claw::open_model_selection(&inner, character_id, false);
        }
        AppInput::ModelSelectionDreams => {
            claw::open_model_selection(&inner, None, true);
        }
        AppInput::OpenStore {
            initial_tab,
            focus_slug,
        } => {
            store::open_store_dialog(
                &mut inner,
                initial_tab.as_deref(),
                focus_slug.as_deref(),
                false,
            );
        }
        AppInput::StoreClosed => {
            store::handle_store_closed(&mut inner);
        }
        AppInput::FocusPaneById(pane_id) => {
            notifications::focus_pane_by_id(&mut inner, &pane_id);
        }
        AppInput::CloseRequested => {
            window_state::handle_close_request(inner_ref, &mut inner);
        }
        AppInput::SidebarWidthChanged(width) => {
            window_state::sidebar_width_changed(&mut inner, width);
        }
        AppInput::SaveWindowState {
            width,
            height,
            is_maximized,
        } => {
            window_state::save_window_state(&mut inner, width, height, is_maximized);
        }
        AppInput::ShowToast(ToastRequest {
            message,
            timeout_secs,
        }) => {
            let toast = adw::Toast::new(&message);
            toast.set_use_markup(false);
            toast.set_timeout(timeout_secs);
            inner.toast_overlay.add_toast(toast);
        }
        AppInput::PushGlobalNotification(ready) => {
            notifications::push_global_notification(&mut inner, *ready);
        }
        AppInput::PresentDaemonNotification(notif) => {
            notifications::present_daemon_notification(&mut inner, *notif);
        }
        AppInput::FlushDeferredNotifications => {
            notifications::flush_deferred_daemon_notifications(&mut inner);
        }
        AppInput::DismissNotification(id) => {
            notifications::dismiss_notification(&mut inner, &id);
        }
        AppInput::StartUpdateDownload(url, date, new_commit, checksum_url) => {
            notifications::start_update_download(&inner, url, date, new_commit, checksum_url);
        }
        AppInput::UpdateDownloaded(_path) => {
            notifications::update_downloaded(&mut inner);
        }
        AppInput::ApplyUpdateAndRestart => {
            notifications::apply_update_and_restart(&inner);
        }
        AppInput::ShowWelcomeDialog => {
            welcome_dialog::show_welcome_dialog(&inner);
        }
        AppInput::ShowWhatsNewDialog(pending, summary) => {
            whats_new_dialog::show_whats_new_dialog(&inner, pending, summary.map(|b| *b));
        }
        AppInput::StartWhatsNewClaw(prompt) => {
            whats_new_dialog::start_whats_new_claw(&mut inner, prompt);
        }
        AppInput::CancelTask(task_id, pane_id) => {
            claw::cancel_task(&inner, task_id, pane_id);
        }
        AppInput::TogglePauseTask(task_id, pane_id) => {
            claw::toggle_pause_task(&inner, task_id, pane_id);
        }
        AppInput::CancelAllTasks(pane_id) => {
            claw::cancel_all_tasks(&inner, pane_id);
        }
        AppInput::ClearClawHistory(pane_id) => {
            claw::clear_claw_history(&inner, pane_id);
        }
        AppInput::ResumeClawSession(session_id, override_character_id) => {
            claw::resume_claw_session(&inner, &session_id, override_character_id);
        }
        AppInput::RefreshMaintenanceStatus(status, on_battery) => {
            inner.claw.set_maintenance_status(&status, on_battery);
        }
        AppInput::RefreshMcpStatuses(statuses) => {
            inner.claw.set_mcp_statuses(statuses);
        }
        AppInput::WindowAnimationStateChanged => {
            tab_bar_sync::sync_tab_running_icons(&inner);
        }
        AppInput::PreferencesClosed => {
            inner.preferences = None;
            boxxy_sys_utils::schedule_idle_memory_trim(boxxy_sys_utils::DEFAULT_IDLE_TRIM_DELAY);
            if !AppWindowInner::is_dialog_or_popover_open(&inner.window)
                && let Some(tc) = inner.active_tab()
            {
                tc.grab_focus();
            }
        }
        AppInput::ReattachDetachedSession(pid, cwd) => {
            detached_sessions::reattach_session(&mut inner, pid, cwd);
        }
        AppInput::ReattachDetachedBatch(sessions) => {
            detached_sessions::reattach_batch(&mut inner, sessions);
        }
        AppInput::SpawnCharacterTab(character_id, cwd) => {
            let _ = tabs::new_tab_with_character(&mut inner, character_id, cwd);
        }
        AppInput::ContinueCharacterSessionTab {
            holder_id,
            session_id,
            character_id,
            cwd,
        } => {
            let _ = tabs::new_tab_continue_session(
                &mut inner,
                holder_id,
                session_id,
                character_id,
                cwd,
            );
        }
        AppInput::RefreshDetachedSessions => {
            detached_sessions::refresh_detached_sessions(&inner);
        }
        AppInput::UpdateDetachedSessionsBadge(sessions) => {
            detached_sessions::update_badge(&inner, &sessions);
        }
        AppInput::ShowDetachedSessions => {
            detached_sessions::show_detached_sessions_dialog(&inner);
        }
    }
}
