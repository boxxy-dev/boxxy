use crate::state::{AppInput, AppWindowInner};
use crate::update::asset_updates::{
    ensure_asset_updater_initialized, teardown_active_toast_programmatically,
};
use boxxy_claw_protocol::skill_loader::is_skill_disabled;
use boxxy_preferences::{AppThemeMode, Settings};
use boxxy_store::{StoreSkillHost, StoreThemeHost};
use std::rc::Rc;

fn build_store_theme_host() -> StoreThemeHost {
    StoreThemeHost {
        query_active: Some(Rc::new(|| {
            let s = Settings::load();
            (
                s.app_theme_mode == AppThemeMode::Boxxy,
                s.app_theme_id.clone(),
                s.theme.clone(),
            )
        })),
        apply_app_theme: Some(Rc::new(|slug| {
            let slug_owned = slug.to_string();
            Settings::update(move |s| {
                s.app_theme_mode = AppThemeMode::Boxxy;
                s.app_theme_id.clone_from(&slug_owned);
            });
        })),
        apply_terminal_palette: Some(Rc::new(|palette_name| {
            let pal_owned = palette_name.to_string();
            Settings::update(move |s| {
                s.theme.clone_from(&pal_owned);
            });
        })),
        on_themes_changed: Some(Rc::new(|removed| {
            if let Some((removed_slug, was_dark)) = removed {
                let current = Settings::load();
                if current.app_theme_mode == AppThemeMode::Boxxy
                    && current.app_theme_id.eq_ignore_ascii_case(removed_slug)
                {
                    let fallback = if was_dark {
                        "boxxy-dark"
                    } else {
                        "boxxy-light"
                    };
                    Settings::update(move |s| {
                        s.app_theme_id = fallback.to_string();
                    });
                    return;
                }
            }
            Settings::notify_changed();
        })),
    }
}

fn build_store_skill_host() -> StoreSkillHost {
    StoreSkillHost {
        query_enabled: Some(Rc::new(|slug, display_name| {
            let s = Settings::load();
            !is_skill_disabled(&s.disabled_skills, slug, display_name)
        })),
        set_enabled: Some(Rc::new(|slug, display_name, enabled| {
            let slug_owned = slug.trim().to_string();
            let name_owned = display_name.trim().to_string();
            Settings::update(move |s| {
                if enabled {
                    s.disabled_skills.retain(|d| {
                        let dt = d.trim();
                        dt != slug_owned && dt != name_owned
                    });
                } else if !is_skill_disabled(&s.disabled_skills, &slug_owned, &name_owned) {
                    s.disabled_skills.push(slug_owned.clone());
                }
            });
        })),
        on_skills_changed: Some(Rc::new(|removed| {
            if let Some((removed_slug, removed_name)) = removed {
                let slug_owned = removed_slug.trim().to_string();
                let name_owned = removed_name.trim().to_string();
                let was_disabled = {
                    let s = Settings::load();
                    is_skill_disabled(&s.disabled_skills, &slug_owned, &name_owned)
                };
                if was_disabled {
                    Settings::update(move |s| {
                        s.disabled_skills.retain(|d| {
                            let dt = d.trim();
                            dt != slug_owned && dt != name_owned
                        });
                    });
                    return;
                }
            }
            Settings::notify_changed();
        })),
    }
}

fn route_store_target(
    dialog: &boxxy_store::BoxxyStoreDialog,
    initial_tab: Option<&str>,
    focus_slug: Option<&str>,
    force_updates_check: bool,
) {
    if initial_tab == Some("updates") {
        dialog.open_asset_updates(force_updates_check);
        return;
    }
    if initial_tab == Some("themes") {
        if let Some(slug) = focus_slug {
            dialog.focus_theme(slug);
        } else {
            dialog.set_visible_tab("themes");
        }
        return;
    }
    if initial_tab == Some("skills") {
        if let Some(slug) = focus_slug {
            dialog.focus_skill(slug);
        } else {
            dialog.set_visible_tab("skills");
        }
        return;
    }
    if let Some(tab) = initial_tab {
        dialog.set_visible_tab(tab);
    }
    if let Some(slug) = focus_slug {
        dialog.focus_character(slug);
    }
}

/// Opens the in-app **Boxxy Store** dialog (`Characters`, `Themes`, `Skills`, and `Asset Updates`),
/// reusing any already-open instance on this window instead of stacking duplicate modal sheets.
pub fn open_store_dialog(
    inner: &mut AppWindowInner,
    initial_tab: Option<&str>,
    focus_slug: Option<&str>,
    force_updates_check: bool,
) {
    let _ = ensure_asset_updater_initialized();

    if let Some(ref prefs) = inner.preferences {
        prefs.hide();
    }

    if initial_tab == Some("updates") {
        teardown_active_toast_programmatically(inner);
    }

    if let Some(ref existing) = inner.open_store_dialog {
        route_store_target(existing, initial_tab, focus_slug, force_updates_check);
        return;
    }

    let dialog = boxxy_store::BoxxyStoreDialog::new();
    dialog.set_theme_host(build_store_theme_host());
    dialog.set_skill_host(build_store_skill_host());

    {
        let tx_prefs = inner.tx.clone();
        dialog.connect_open_preferences_page(move |page_id| {
            let _ = tx_prefs.send_blocking(AppInput::OpenPreferencesPage(page_id));
        });
    }

    {
        let tx_toast = inner.tx.clone();
        dialog.connect_updates_tab_visited(move || {
            let _ = tx_toast.send_blocking(AppInput::DismissActiveAssetUpdateToast);
        });
    }

    route_store_target(&dialog, initial_tab, focus_slug, force_updates_check);

    let tx_close = inner.tx.clone();
    dialog.connect_closed(move || {
        let _ = tx_close.send_blocking(AppInput::StoreClosed);
    });

    dialog.present(Some(&inner.window));
    inner.open_store_dialog = Some(dialog);
}

pub fn handle_store_closed(inner: &mut AppWindowInner) {
    inner.open_store_dialog = None;
    boxxy_sys_utils::schedule_idle_memory_trim(boxxy_sys_utils::DEFAULT_IDLE_TRIM_DELAY);
    notifications::flush_if_no_modal(inner);
    if !AppWindowInner::is_dialog_or_popover_open(&inner.window)
        && let Some(tc) = inner.active_tab()
    {
        tc.grab_focus();
    }
}

mod notifications {
    use crate::state::AppWindowInner;

    pub(super) fn flush_if_no_modal(inner: &mut AppWindowInner) {
        if !inner.has_modal_or_popover_open() {
            super::super::notifications::flush_deferred_daemon_notifications(inner);
        }
    }
}
