//! Shared UI filter enums, badge styling, portal-safe URI/folder launchers, and
//! decoupled [`StoreThemeHost`] integration callbacks for `BoxxyStoreDialog`.

use crate::schema::LocalInstallState;
use gtk4 as gtk;
use gtk4::gio;
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use std::path::PathBuf;
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum StatusFilter {
    All,
    Installed,
    Updates,
}

impl StatusFilter {
    pub(super) fn from_name(raw: Option<&str>) -> Self {
        match raw {
            Some("installed") => Self::Installed,
            Some("updates") => Self::Updates,
            _ => Self::All,
        }
    }
}

/// Query callback returning `(is_boxxy_theme_mode, active_app_theme_slug, active_terminal_palette_name)`.
pub type QueryActiveThemeFn = Rc<dyn Fn() -> (bool, String, String)>;
/// Callback activating a Boxxy theme slug or terminal palette name.
pub type ApplyNamedThemeFn = Rc<dyn Fn(&str)>;
/// Callback notifying the host after a theme package is updated (`None`) or removed (`Some((slug, was_dark))`).
pub type ThemesChangedFn = Rc<dyn Fn(Option<(&str, bool)>)>;

/// Decoupled host integration callbacks allowing `BoxxyStoreDialog` to inspect and apply
/// active Boxxy themes and terminal ANSI palettes without `boxxy-store` depending on `boxxy-preferences`.
#[derive(Clone, Default)]
pub struct StoreThemeHost {
    /// Returns `(is_boxxy_theme_mode, active_app_theme_slug, active_terminal_palette_name)`.
    pub query_active: Option<QueryActiveThemeFn>,
    /// Activates `AppThemeMode::Boxxy` with `app_theme_id = slug` across all windows.
    pub apply_app_theme: Option<ApplyNamedThemeFn>,
    /// Applies a built-in terminal ANSI palette by display name (`Settings.theme`).
    pub apply_terminal_palette: Option<ApplyNamedThemeFn>,
    /// Invoked after a theme package is updated or removed on disk (`Some((removed_slug, was_dark))`
    /// on removal, `None` on in-place update) so the host can safely fall back if the removed
    /// theme was active and broadcast `Settings::notify_changed()`.
    pub on_themes_changed: Option<ThemesChangedFn>,
}

impl StoreThemeHost {
    #[must_use]
    pub fn is_theme_active(&self, slug: &str) -> bool {
        self.query_active
            .as_ref()
            .is_some_and(|q| {
                let (is_boxxy, active_slug, _) = q();
                is_boxxy && active_slug.eq_ignore_ascii_case(slug)
            })
    }

    #[must_use]
    pub fn is_palette_active(&self, palette_name: &str) -> bool {
        self.query_active.as_ref().is_some_and(|q| {
            let (_, _, active_pal) = q();
            active_pal.trim().eq_ignore_ascii_case(palette_name.trim())
        })
    }
}

pub(super) fn apply_row_badge(
    badge: &gtk::Label,
    state: &LocalInstallState,
    is_busy: bool,
    is_active_theme: bool,
) {
    badge.remove_css_class("model-badge-default");
    badge.remove_css_class("model-badge-custom");
    badge.remove_css_class("boxxy-badge-highlight");

    if is_busy {
        badge.set_label("…");
        badge.add_css_class("model-badge-custom");
        badge.set_visible(true);
        return;
    }

    match state {
        LocalInstallState::NotInstalled | LocalInstallState::Incompatible { .. } => {
            badge.set_visible(false);
        }
        LocalInstallState::Installed { .. } => {
            if is_active_theme {
                badge.set_label("Active");
                badge.add_css_class("model-badge-custom");
            } else {
                badge.set_label("Installed");
                badge.add_css_class("model-badge-default");
            }
            badge.set_visible(true);
        }
        LocalInstallState::UpdateAvailable { .. } => {
            badge.set_label("Update");
            badge.add_css_class("boxxy-badge-highlight");
            badge.set_visible(true);
        }
    }
}

pub(super) fn show_store_toast(overlay: &adw::ToastOverlay, message: &str) {
    let toast = adw::Toast::builder()
        .title(message)
        .use_markup(false)
        .timeout(3)
        .build();
    overlay.add_toast(toast);
}

pub(super) fn launch_uri(widget: &impl IsA<gtk::Widget>, url: &str) {
    let win = widget.root().and_downcast::<gtk::Window>();
    let launcher = gtk::UriLauncher::new(url);
    glib::spawn_future_local(async move {
        if let Err(err) = launcher.launch_future(win.as_ref()).await {
            log::warn!("Failed launching URI: {err}");
        }
    });
}

pub(super) fn launch_directory<F: Fn(&str) + 'static>(
    widget: &impl IsA<gtk::Widget>,
    dir: PathBuf,
    on_error: F,
) {
    let widget_weak = widget.downgrade();
    glib::spawn_future_local(async move {
        if let Err(err) = tokio::fs::create_dir_all(&dir).await {
            log::warn!("Failed creating directory {}: {err}", dir.display());
        }
        let Some(w) = widget_weak.upgrade() else {
            return;
        };
        let win = w.root().and_downcast::<gtk::Window>();
        let file = gio::File::for_path(&dir);
        let launcher = gtk::FileLauncher::new(Some(&file));
        if let Err(err) = launcher.launch_future(win.as_ref()).await {
            log::warn!("Failed opening folder {}: {err}", dir.display());
            on_error("Could not open folder in file manager.");
        }
    });
}
