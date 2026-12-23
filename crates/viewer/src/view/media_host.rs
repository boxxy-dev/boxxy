//! The lightbox and the media menu. A window has one [`MediaHost`], above everything else in it.

use boxxy_themes::{boxxy_tokens, type_scale};
use rune::{Color, El, Key, KeyEvent, SurfaceFit, Tx, el, row, text};
use rune_kit::{ImageZoom, Kit, Menu, MenuItem, Preview};

use super::chrome::button;
use super::gallery::display_caption;
use crate::cache::{MediaKind, detect_media_kind, is_remote_url, local_media_path};
use crate::media::{FULL_SPEC, MediaState, lookup, peek, release_full};
use crate::parser::blocks::{GalleryItem, LinkSafetyPolicy};

const IMAGE_KEY: &str = "lightbox-image";
/// The size of the frame while a picture's own size is unknown.
const PLACEHOLDER: [f32; 2] = [480.0, 300.0];

/// What the media menu asks for. Paths are plain paths, not URLs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MediaCommand {
    Open(String),
    OpenWith(String),
    ShowInFolder(String),
    CopyImage(String, LinkSafetyPolicy),
    CopyText(String),
}

#[derive(Clone)]
struct Lightbox {
    items: Vec<GalleryItem>,
    index: usize,
    policy: LinkSafetyPolicy,
}

#[derive(Clone)]
struct OpenMenu {
    item: GalleryItem,
    at: [i32; 2],
    policy: LinkSafetyPolicy,
}

/// The picture shown over the window, and the menu of a picture.
#[derive(Default)]
pub struct MediaHost {
    zoom: ImageZoom,
    lightbox: Option<Lightbox>,
    menu: Option<OpenMenu>,
}

impl Clone for MediaHost {
    /// A copy shows the same picture, at its fitted size.
    fn clone(&self) -> Self {
        Self {
            zoom: ImageZoom::new(),
            lightbox: self.lightbox.clone(),
            menu: self.menu.clone(),
        }
    }
}

impl MediaHost {
    pub fn open_images(&mut self, items: Vec<GalleryItem>, index: usize, policy: LinkSafetyPolicy) {
        self.close();
        if index < items.len() {
            self.lightbox = Some(Lightbox {
                items,
                index,
                policy,
            });
        }
    }

    pub fn open_menu(&mut self, item: GalleryItem, at: [i32; 2], policy: LinkSafetyPolicy) {
        self.menu = Some(OpenMenu { item, at, policy });
    }

    /// Whether something here holds the keyboard.
    #[must_use]
    pub const fn is_open(&self) -> bool {
        self.lightbox.is_some() || self.menu.is_some()
    }

    /// The picture in the lightbox.
    #[must_use]
    pub fn shown(&self) -> Option<&GalleryItem> {
        let lightbox = self.lightbox.as_ref()?;
        lightbox.items.get(lightbox.index)
    }

    pub fn close(&mut self) {
        self.menu = None;
        if let Some(item) = self.shown() {
            release_full(&item.url);
        }
        self.lightbox = None;
        self.zoom.reset();
    }

    /// Goes `by` pictures on, and stops at the ends.
    pub fn step(&mut self, by: isize) {
        let Some(lightbox) = self.lightbox.as_mut() else {
            return;
        };
        let last = lightbox.items.len() - 1;
        let next = lightbox.index.saturating_add_signed(by).min(last);
        if next != lightbox.index {
            release_full(&lightbox.items[lightbox.index].url);
            lightbox.index = next;
            self.zoom.reset();
        }
    }

    /// Moves the zoom. Returns `true` while it moves.
    pub fn poll(&mut self, now: f64, tx: &mut Tx) -> bool {
        self.zoom.gliding() && self.zoom.poll(now, tx)
    }
}

/// Draws what is open, or nothing.
#[must_use]
pub fn media_host_view<S: 'static>(
    host: &MediaHost,
    kit: &Kit,
    window: [f32; 2],
    reduced_motion: bool,
    lens: impl for<'a> Fn(&'a mut S) -> &'a mut MediaHost + Clone + 'static,
    on_command: impl Fn(&mut S, MediaCommand, &mut Tx) + Clone + 'static,
) -> Vec<El> {
    let mut layers = Vec::new();
    if let Some(lightbox) = &host.lightbox {
        let [w, h] = window;
        layers.push(
            el().key("lightbox-scrim")
                .absolute(0.0, 0.0)
                .size(w, h)
                .fill(Color::BLACK.alpha(0.72)),
        );
        layers.push(lightbox_view(
            host,
            lightbox,
            kit,
            window,
            reduced_motion,
            lens.clone(),
        ));
    }
    if let Some(open) = &host.menu {
        media_menu(open, lens, on_command).build_overlay(kit, &mut layers);
    }
    layers
}

fn lightbox_view<S: 'static>(
    host: &MediaHost,
    lightbox: &Lightbox,
    kit: &Kit,
    window: [f32; 2],
    reduced_motion: bool,
    lens: impl for<'a> Fn(&'a mut S) -> &'a mut MediaHost + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let item = &lightbox.items[lightbox.index];
    let frame = |message: &str| {
        el().key(IMAGE_KEY)
            .center()
            .fill(tok.card_bg)
            .border(tok.border_width, tok.ink_border)
            .child(
                text(message)
                    .font(tok.scaled(type_scale::BODY))
                    .color(tok.card_fg),
            )
    };
    let (picture, message) = match lookup(&item.url, FULL_SPEC, lightbox.policy) {
        MediaState::Ready(full) => (Some(full), ""),
        // The small picture stands in until the full one is there.
        MediaState::Loading => (peek(&item.url), "Loading…"),
        MediaState::Failed => (None, "This picture cannot be shown."),
    };
    #[allow(clippy::cast_precision_loss)]
    let (size, image) = match picture {
        Some(p) => (
            [p.original_width as f32, p.original_height as f32],
            el().key(IMAGE_KEY).pixels_fit(&p.pixels, SurfaceFit::Fit),
        ),
        None => (PLACEHOLDER, frame(message)),
    };

    let (zoom, close, keys) = (lens.clone(), lens.clone(), lens.clone());
    let caption = display_caption(item);
    let count = lightbox.items.len();
    let mut preview = Preview::new(move |s: &mut S| &mut zoom(s).zoom, size, image)
        .label(caption)
        .on_close(move |s: &mut S, _| close(s).close())
        .on_key(move |s: &mut S, ev: &KeyEvent, _| {
            let by = match ev.key {
                Key::Left => -1,
                Key::Right => 1,
                _ => return false,
            };
            keys(s).step(by);
            true
        });
    if count > 1 {
        let nav = |key: &str, label: &str, title: &str, by: isize| {
            let lens = lens.clone();
            button(key.to_string(), label, title, &tok)
                .on_press(move |s: &mut S, _: &mut Tx| lens(s).step(by))
        };
        let place = text(format!("{} / {count}", lightbox.index + 1))
            .font(tok.scaled(type_scale::CAPTION))
            .color(tok.card_fg);
        preview = preview
            .leading(nav("lightbox-previous", "Previous picture", "‹", -1))
            .trailing(
                row()
                    .gap(8.0)
                    .items_center()
                    .child(nav("lightbox-next", "Next picture", "›", 1))
                    .child(
                        el().px(7.0)
                            .py(2.0)
                            .radius(5.0)
                            .fill(tok.card_bg)
                            .child(place),
                    ),
            );
    }
    preview.build(&host.zoom, kit, window, reduced_motion)
}

fn media_menu<S: 'static>(
    open: &OpenMenu,
    lens: impl for<'a> Fn(&'a mut S) -> &'a mut MediaHost + Clone + 'static,
    on_command: impl Fn(&mut S, MediaCommand, &mut Tx) + Clone + 'static,
) -> Menu {
    let entry = |label: &str, command: MediaCommand| {
        let (lens, on_command) = (lens.clone(), on_command.clone());
        MenuItem::new(label).on_select_tx(move |s: &mut S, tx: &mut Tx| {
            lens(s).menu = None;
            on_command(s, command.clone(), tx);
        })
    };
    let url = open.item.url.trim();
    let is_image = detect_media_kind(url) == MediaKind::Image;
    let close = lens.clone();
    #[allow(clippy::cast_precision_loss)]
    let mut menu = Menu::new("media-menu")
        .label("Media options")
        .at(open.at[0] as f32, open.at[1] as f32)
        .open(true)
        .on_close(move |s: &mut S| close(s).menu = None);
    let copy = if is_remote_url(url) {
        menu = menu.item(entry("Open", MediaCommand::Open(url.to_string())));
        entry("Copy URL", MediaCommand::CopyText(url.to_string()))
    } else {
        let path = local_media_path(url);
        menu = menu
            .item(entry("Open", MediaCommand::Open(path.clone())))
            .item(entry("Open With…", MediaCommand::OpenWith(path.clone())))
            .item(entry(
                "Show in Folder",
                MediaCommand::ShowInFolder(path.clone()),
            ));
        entry("Copy Path", MediaCommand::CopyText(path))
    };
    menu = menu.separator();
    if is_image {
        let command = MediaCommand::CopyImage(url.to_string(), open.policy);
        menu = menu.item(entry("Copy Image", command));
    }
    menu.item(copy)
}
