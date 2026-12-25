//! Preferences > Terminal work that needs the host: installed fonts, the background image and
//! see-through windows.

#![forbid(unsafe_code)]

use std::path::PathBuf;

use boxxy_assets::image::{ThumbnailSpec, generate_thumbnail};
use boxxy_preferences::{FontFamily, load_font_families};
use boxxy_settings::{InterfaceStyle, Settings};
use boxxy_window::{AppWindowState, TabColor};
use rune::{FileDialogOptions, Pixels, Tx, WindowBackdrop};

use crate::BootstrapState;
use crate::live::{LiveEvent, LiveSession};

/// Larger pictures are scaled down to this before they reach the GPU.
const WALLPAPER_SPEC: ThumbnailSpec = ThumbnailSpec::new(3840, 3840);

pub(crate) enum AppearanceUpdate {
    /// The user wants to choose a background image. Only `poll` can open the file picker.
    BrowseBackground,
    /// The chosen image is in the config folder, or could not be copied there.
    BackgroundCopied(Option<String>),
    WallpaperLoaded {
        path: String,
        pixels: Option<Pixels>,
    },
    FontsLoaded(Vec<FontFamily>),
    WindowGlass(WindowGlass),
}

/// How the window mixes with what is behind it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct WindowGlass {
    pub(crate) see_through: bool,
    /// The compositor can blur. Without that the window is only translucent, as in GTK.
    pub(crate) can_blur: bool,
}

pub(crate) fn is_glass(settings: &Settings) -> bool {
    settings.frosted_glass && settings.opacity < 1.0
}

/// Whether the first window should be see-through from the start, which avoids a change later.
pub(crate) fn starts_see_through(settings: &Settings) -> bool {
    is_glass(settings) || settings.interface_style == InterfaceStyle::Glass
}

/// A random color among those the fewest tabs have.
pub(crate) fn random_tab_color(win: &AppWindowState) -> TabColor {
    let uses = |color: TabColor| {
        win.tabs
            .iter()
            .filter(|t| t.meta.color == Some(color))
            .count()
    };
    let fewest = TabColor::ALL.into_iter().map(uses).min().unwrap_or(0);
    let candidates: Vec<_> = TabColor::ALL
        .into_iter()
        .filter(|color| uses(*color) == fewest)
        .collect();
    candidates[uuid::Uuid::new_v4().as_u128() as usize % candidates.len()]
}

fn read_wallpaper(path: &str) -> Option<Pixels> {
    let bytes = std::fs::read(path)
        .inspect_err(|err| log::warn!("Could not read the background image {path}: {err}"))
        .ok()?;
    let image = generate_thumbnail(&bytes, WALLPAPER_SPEC)
        .inspect_err(|err| log::warn!("Could not decode the background image {path}: {err}"))
        .ok()?;
    Some(Pixels::from_shared(
        image.thumb_width,
        image.thumb_height,
        image.rgba_bytes.into(),
    ))
}

impl LiveSession {
    pub(crate) fn load_fonts(&self) {
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn_blocking(move || {
            updates.send(LiveEvent::Appearance(AppearanceUpdate::FontsLoaded(
                load_font_families(),
            )));
        });
    }

    pub(crate) fn browse_background(&self) {
        self.updates()
            .send(LiveEvent::Appearance(AppearanceUpdate::BrowseBackground));
    }

    pub(crate) fn delete_background(path: String) {
        boxxy_sys_utils::runtime().spawn_blocking(move || {
            boxxy_themes::delete_background_image(&path);
        });
    }

    /// Loads the background image when the settings name another one. Waits for
    /// [`Self::start`], because nothing would redraw the window before.
    pub(crate) fn sync_wallpaper(&self, settings: &Settings) {
        let path = &settings.background_image_path;
        if self.waker.borrow().is_none() || *self.wallpaper_path.borrow() == *path {
            return;
        }
        self.wallpaper_path.borrow_mut().clone_from(path);
        let Some(path) = path.clone() else {
            self.window.borrow_mut().background_image = None;
            return;
        };
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn_blocking(move || {
            let pixels = read_wallpaper(&path);
            updates.send(LiveEvent::Appearance(AppearanceUpdate::WallpaperLoaded {
                path,
                pixels,
            }));
        });
    }

    /// Asks `poll` to change the native window when `glass` is not what it has.
    pub(crate) fn sync_glass(&self, glass: WindowGlass) {
        if self.glass.replace(glass) != glass {
            self.updates()
                .send(LiveEvent::Appearance(AppearanceUpdate::WindowGlass(glass)));
        }
    }

    pub(crate) fn handle_appearance_update(&self, update: AppearanceUpdate, tx: &mut Tx) {
        match update {
            AppearanceUpdate::BrowseBackground => self.pick_background(tx),
            AppearanceUpdate::BackgroundCopied(Some(path)) => self.use_background(path),
            AppearanceUpdate::BackgroundCopied(None) => {
                self.notify("Could not use this picture".to_string(), None);
            }
            AppearanceUpdate::WallpaperLoaded { path, pixels } => {
                if self.wallpaper_path.borrow().as_ref() == Some(&path) {
                    self.window.borrow_mut().background_image = pixels;
                }
            }
            AppearanceUpdate::FontsLoaded(families) => {
                let mut prefs = self.prefs.borrow_mut();
                if let Some(chooser) = prefs.inner.as_mut().and_then(|p| p.font_chooser.as_mut()) {
                    chooser.set_families(families);
                    let (scope, row) = chooser.chosen_row();
                    tx.scroll_into_view_in(scope, row);
                }
            }
            AppearanceUpdate::WindowGlass(glass) => {
                tx.set_window_transparent(glass.see_through);
                tx.set_window_backdrop(if glass.see_through && glass.can_blur {
                    WindowBackdrop::Blur
                } else {
                    WindowBackdrop::None
                });
            }
        }
    }

    fn pick_background(&self, tx: &mut Tx) {
        let options = FileDialogOptions {
            title: "Select Background Image".into(),
            ..Default::default()
        }
        .filter("Images", &["png", "jpg", "jpeg", "webp"]);
        tx.open_file(options, move |s: &mut BootstrapState, answer, _tx| {
            let live = s.live.clone();
            match answer {
                Ok(Some(picked)) => live.copy_background(picked),
                Ok(None) => {}
                Err(err) => {
                    live.notify(
                        "Could not open the file picker".into(),
                        Some(err.to_string()),
                    );
                }
            }
        });
    }

    fn copy_background(&self, picked: PathBuf) {
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn_blocking(move || {
            let copied = boxxy_themes::copy_background_image(&picked);
            updates.send(LiveEvent::Appearance(AppearanceUpdate::BackgroundCopied(
                copied,
            )));
        });
    }

    fn use_background(&self, path: String) {
        let old = Settings::load().background_image_path.clone();
        let change = |s: &mut Settings| {
            s.background_image_path = Some(path.clone());
            s.make_translucent_if_opaque();
        };
        let _ = Settings::update(change);
        // Preferences keeps its own copy and would write the old one back.
        if let Some(prefs) = self.prefs.borrow_mut().inner.as_mut() {
            change(&mut prefs.settings);
        }
        if let Some(old) = old {
            Self::delete_background(old);
        }
    }
}

#[cfg(test)]
#[path = "live_appearance_tests.rs"]
mod tests;
