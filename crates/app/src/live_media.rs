//! Carries out what viewers ask for: copies, links, pictures and the media menu.

#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::os::fd::AsFd;
use std::path::Path;

use boxxy_claw_widget::ComposerOp;
use boxxy_terminal::PaneState;
use boxxy_viewer::cache::ThumbnailCacheKey;
use boxxy_viewer::media::{FULL_SPEC, load, set_media_notifier};
use boxxy_viewer::{
    LinkSafetyPolicy, MediaCommand, MediaHost, StructuredViewerState, ViewerEffect,
};
use boxxy_window::{AppWindowState, BoxxyNewsAction, WindowAction};
use rune::{ClipboardOffer, Tx};

use crate::live::{LiveEvent, LiveSession};
use crate::windows;

/// Viewers of the window whose copy buttons may show a tick.
fn viewers(win: &mut AppWindowState) -> impl Iterator<Item = &mut StructuredViewerState> {
    let active = win.active_tab_idx;
    let news = Some(&mut win.boxxy_news_dialog.viewer);
    let answers = win
        .tabs
        .get_mut(active)
        .into_iter()
        .flat_map(|t| t.terminal.panes.values_mut())
        .filter_map(PaneState::btw_viewer_mut);
    news.into_iter().chain(answers)
}

/// Takes expired ticks off copy buttons. Returns `true` when one went.
pub(crate) fn tick_viewers(win: &mut AppWindowState, now: f64) -> bool {
    viewers(win).fold(false, |changed, viewer| viewer.tick(now) || changed)
}

pub(crate) fn viewers_due(win: &mut AppWindowState) -> Option<f64> {
    viewers(win)
        .filter_map(|viewer| viewer.next_due())
        .min_by(f64::total_cmp)
}

impl LiveSession {
    /// Lets views load pictures, and redraws when one arrives.
    pub(crate) fn watch_media(&self) {
        let updates = self.updates();
        set_media_notifier(move || {
            windows::send_to_all(&updates, || LiveEvent::MediaLoaded);
        });
    }

    /// Takes the actions of viewers in window dialogs. Gives back any other action.
    pub(crate) fn take_viewer_action(&self, action: WindowAction) -> Option<WindowAction> {
        let effect = {
            let mut win = self.window.borrow_mut();
            match action {
                WindowAction::BoxxyNews(BoxxyNewsAction::Viewer(action)) => {
                    win.boxxy_news_dialog.viewer.apply_action(action)
                }
                other => return Some(other),
            }
        };
        if let Some(effect) = effect {
            self.updates().send(LiveEvent::Viewer { effect, cwd: None });
        }
        None
    }

    /// Gives the keyboard back to the composer once the lightbox is gone.
    pub(crate) fn focus_open_composer(&self) {
        let mut win = self.window.borrow_mut();
        let pane = win
            .active_tab_mut()
            .and_then(|t| t.terminal.active_pane_mut());
        if let Some(pane) = pane.filter(|p| p.is_claw_drawer_visible())
            && let Some(aux) = pane.aux.as_mut()
        {
            aux.claw_overlay.msgbar.queue(ComposerOp::Focus);
        }
    }

    /// Runs an effect in `poll`, which can reach the lightbox.
    pub(crate) fn run_viewer_effect(
        &self,
        host: &mut MediaHost,
        effect: ViewerEffect,
        cwd: Option<&str>,
        tx: &mut Tx,
    ) {
        match effect {
            ViewerEffect::Copy(text) => tx.copy(text),
            ViewerEffect::OpenLink(url) | ViewerEffect::OpenMedia(url) => {
                if !boxxy_terminal::open_uri_or_path_with_tx(&url, cwd, tx) {
                    self.notify("Cannot open this link".to_string(), Some(url));
                }
            }
            ViewerEffect::OpenImages {
                items,
                index,
                policy,
            } => {
                host.open_images(items, index, policy);
                tx.animated();
            }
            ViewerEffect::OpenMediaMenu { item, at, policy } => host.open_menu(item, at, policy),
        }
    }

    pub(crate) fn run_media_command(&self, command: MediaCommand, tx: &mut Tx) {
        match command {
            MediaCommand::Open(target) => {
                if !boxxy_terminal::open_uri_or_path_with_tx(&target, None, tx) {
                    self.notify("Cannot open this file".to_string(), Some(target));
                }
            }
            MediaCommand::CopyText(text) => tx.copy(text),
            MediaCommand::CopyImage(url, policy) => self.copy_image(url, policy),
            MediaCommand::OpenWith(path) => self.ask_portal("OpenFile", path),
            MediaCommand::ShowInFolder(path) => self.ask_portal("OpenDirectory", path),
        }
    }

    fn copy_image(&self, url: String, policy: LinkSafetyPolicy) {
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn(async move {
            let key = ThumbnailCacheKey {
                url,
                spec: FULL_SPEC,
            };
            let png = match load(key, policy).await {
                Some(image) => tokio::task::spawn_blocking(move || image.pixels.to_png().ok())
                    .await
                    .ok()
                    .flatten(),
                None => None,
            };
            updates.send(LiveEvent::ImageToCopy(png));
        });
    }

    /// Puts a picture loaded by [`Self::copy_image`] on the clipboard.
    pub(crate) fn copy_png(&self, png: Option<Vec<u8>>, tx: &mut Tx) {
        match png {
            Some(png) => tx.copy_formats(ClipboardOffer::new().mime("image/png", png)),
            None => self.notify("Cannot copy this picture".to_string(), None),
        }
    }

    /// Hands a file to the desktop: `OpenFile` asks which application to use, `OpenDirectory`
    /// shows the file in its folder.
    fn ask_portal(&self, method: &'static str, path: String) {
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn(async move {
            let Err(err) = call_portal(method, Path::new(&path)).await else {
                return;
            };
            log::warn!("{method} failed for {path}: {err:#}");
            if method == "OpenDirectory"
                && let Some(dir) = Path::new(&path).parent()
                && tokio::process::Command::new("xdg-open")
                    .arg(dir)
                    .status()
                    .await
                    .is_ok_and(|status| status.success())
            {
                return;
            }
            updates.send(LiveEvent::Notice {
                title: "The desktop could not open this file".to_string(),
                body: Some(path),
            });
        });
    }
}

async fn call_portal(method: &str, path: &Path) -> anyhow::Result<()> {
    let file = tokio::fs::File::open(path).await?.into_std().await;
    let conn = zbus::Connection::session().await?;
    let mut options = HashMap::new();
    if method == "OpenFile" {
        options.insert("ask", zbus::Variant::from(true));
    }
    conn.call_method(
        Some("org.freedesktop.portal.Desktop"),
        "/org/freedesktop/portal/desktop",
        Some("org.freedesktop.portal.OpenURI"),
        method,
        &("", zbus::Fd::from(file.as_fd()), options),
    )
    .await?;
    Ok(())
}
