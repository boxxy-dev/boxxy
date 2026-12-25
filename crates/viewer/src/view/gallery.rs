//! Picture, video and audio cards: alone, in a grid, or in a table cell.

use std::path::Path;

use boxxy_assets::image::ThumbnailSpec;
use boxxy_themes::type_scale;
use rune::{Cursor, El, PointerPress, SurfaceFit, Tx, col, el, row, text};

use super::{BlockId, ViewCx, ViewerAction};
use crate::cache::{
    CachedThumbnail, MediaKind, detect_media_kind, is_allowed_media_url, local_media_path,
};
use crate::media::{CARD_SPEC, GALLERY_SPEC, MediaState, known_size, lookup};
use crate::parser::blocks::GalleryItem;
use crate::parser::markdown::strip_pango_markup;

const GALLERY_SPACING: f32 = 12.0;
const GALLERY_CARD_MIN_W: f32 = 200.0;
const GALLERY_CARD_MAX_W: f32 = 280.0;
const GALLERY_MIN_PREVIEW_H: f32 = 125.0;
const GALLERY_MAX_PREVIEW_H: f32 = 175.0;
const FOOTER_HEIGHT: f32 = 28.0;
const FAILED_SIZE: [f32; 2] = [220.0, 44.0];
const MENU_BUTTON: f32 = 26.0;

/// Space for a preview, footer not included.
#[derive(Clone, Copy)]
enum CardLayout {
    /// The grid decides the size.
    Gallery([f32; 2]),
    Standalone,
    TableCell,
}

impl CardLayout {
    const fn spec(self) -> ThumbnailSpec {
        match self {
            Self::Gallery(_) => GALLERY_SPEC,
            Self::Standalone | Self::TableCell => CARD_SPEC,
        }
    }

    /// The size of a card whose picture is `size` pixels, or unknown.
    fn preview_size(self, size: Option<[u32; 2]>) -> [f32; 2] {
        let (max, loading) = match self {
            Self::Gallery(size) => return size,
            Self::Standalone => ([320.0, 200.0], [260.0, 162.0]),
            Self::TableCell => ([200.0, 125.0], [176.0, 110.0]),
        };
        size.map_or(loading, |size| fit_preview(size, max))
    }
}

/// Scales a picture down into `max`, but never so far that the footer cannot show.
#[allow(clippy::cast_precision_loss)]
fn fit_preview([w, h]: [u32; 2], max: [f32; 2]) -> [f32; 2] {
    if w == 0 || h == 0 {
        return max;
    }
    let (w, h) = (w as f32, h as f32);
    let scale = (max[0] / w).min(max[1] / h).min(1.0);
    [
        (w * scale).round().clamp(140.0, max[0]),
        (h * scale).round().clamp(90.0, max[1]),
    ]
}

/// Computes `(cols, col_width, preview_height)` for a responsive media gallery.
#[must_use]
pub fn compute_gallery_metrics(avail_width: f32, item_count: usize) -> (usize, f32, f32) {
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let fit_cols = (((avail_width + GALLERY_SPACING) / (GALLERY_CARD_MIN_W + GALLERY_SPACING))
        .floor() as usize)
        .max(1);
    let cols = fit_cols.min(item_count.max(1));
    #[allow(clippy::cast_precision_loss)]
    let (gaps, count) = ((cols - 1) as f32 * GALLERY_SPACING, cols as f32);
    let col_w = ((avail_width - gaps).max(140.0) / count).min(GALLERY_CARD_MAX_W);
    let preview_h = (col_w * 10.0 / 16.0).clamp(GALLERY_MIN_PREVIEW_H, GALLERY_MAX_PREVIEW_H);
    (cols, col_w, preview_h)
}

impl<S: 'static> ViewCx<'_, S> {
    /// A picture on its own, or nothing when the policy does not allow it.
    pub(super) fn standalone_image(&self, id: &BlockId, url: &str, title: &str, alt: &str) -> El {
        let item = GalleryItem {
            url: url.to_string(),
            title: title.to_string(),
            alt: alt.to_string(),
            caption: None,
        };
        self.gallery(id, std::slice::from_ref(&item), 0.0)
    }

    /// Cards in as many columns as fit. A single picture keeps its shape instead.
    pub(super) fn gallery(&self, id: &BlockId, items: &[GalleryItem], width: f32) -> El {
        let items: Vec<GalleryItem> = items
            .iter()
            .filter(|item| is_allowed_media_url(&item.url, self.state.link_safety))
            .cloned()
            .collect();
        match items.as_slice() {
            [] => return el().key(format!("gallery-empty-{id}")),
            [_] => {
                return self.media_card(
                    format!("gallery-card-{id}-0"),
                    &items,
                    0,
                    CardLayout::Standalone,
                );
            }
            _ => {}
        }
        let (cols, col_w, preview_h) = compute_gallery_metrics(width, items.len());
        let mut grid = col()
            .key(format!("gallery-grid-{id}"))
            .w_full()
            .gap(GALLERY_SPACING);
        for start in (0..items.len()).step_by(cols) {
            let end = (start + cols).min(items.len());
            grid = grid.child(row().gap(GALLERY_SPACING).children((start..end).map(|i| {
                self.media_card(
                    format!("gallery-card-{id}-{i}"),
                    &items,
                    i,
                    CardLayout::Gallery([col_w, preview_h]),
                )
            })));
        }
        grid
    }

    pub(super) fn table_cell_image(&self, key: String, item: &GalleryItem) -> Option<El> {
        is_allowed_media_url(&item.url, self.state.link_safety)
            .then(|| self.media_card(key, std::slice::from_ref(item), 0, CardLayout::TableCell))
    }

    fn media_card(
        &self,
        key: String,
        items: &[GalleryItem],
        index: usize,
        layout: CardLayout,
    ) -> El {
        let tok = self.tok;
        let item = &items[index];
        let kind = detect_media_kind(&item.url);
        let state = lookup(&item.url, layout.spec(), self.state.link_safety);
        let failed = kind == MediaKind::Image && matches!(state, MediaState::Failed);
        let [w, h] = match (&state, layout) {
            (MediaState::Failed, CardLayout::Standalone | CardLayout::TableCell) if failed => {
                FAILED_SIZE
            }
            (MediaState::Ready(thumb), _) => layout.preview_size(Some([thumb.width, thumb.height])),
            _ => layout.preview_size(known_size(&item.url, layout.spec())),
        };
        let caption = display_caption(item);
        let mut tooltip = local_media_path(&item.url);
        if let (MediaState::Ready(thumb), MediaKind::Image) = (&state, kind) {
            tooltip = format!(
                "{tooltip} ({}×{})",
                thumb.original_width, thumb.original_height
            );
        }

        let mut preview = el()
            .key(format!("{key}-preview"))
            .role("button")
            .label(format!("Open {caption}"))
            .help(tooltip.clone())
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .w(w)
            .h(h)
            .center()
            .fill(tok.sidebar_bg);
        preview = match &state {
            MediaState::Ready(CachedThumbnail { pixels, .. }) => {
                let fit = if kind == MediaKind::Image && !matches!(layout, CardLayout::Gallery(_)) {
                    SurfaceFit::Fit
                } else {
                    SurfaceFit::Fill
                };
                preview.pixels_fit(pixels, fit)
            }
            MediaState::Loading if kind == MediaKind::Image => preview.child(
                text("Loading…")
                    .font(tok.scaled(type_scale::CAPTION))
                    .color(tok.sidebar_fg.alpha(0.6)),
            ),
            MediaState::Failed if failed => preview.px(10.0).child(
                text(if item.alt.trim().is_empty() {
                    &item.url
                } else {
                    &item.alt
                })
                .shrink()
                .truncate()
                .font(tok.scaled(type_scale::BODY))
                .color(tok.accent),
            ),
            MediaState::Loading | MediaState::Failed => preview,
        };
        if kind != MediaKind::Image {
            preview = preview.child(self.media_badge(kind));
        }
        let opens = if kind == MediaKind::Image && !failed {
            open_images(items, index)
        } else {
            ViewerAction::OpenMedia(item.url.clone())
        };
        let on_menu = self.on_action.clone();
        let menu_item = item.clone();
        preview = self
            .on_press(preview, move || opens.clone())
            .on_secondary_press(move |s: &mut S, p: PointerPress, tx: &mut Tx| {
                let item = menu_item.clone();
                let at = window_point(p.x, p.y);
                on_menu(s, ViewerAction::OpenMediaMenu { item, at }, tx);
            });

        let footer = row().w(w).h(FOOTER_HEIGHT).px(8.0).items_center().child(
            text(caption)
                .shrink()
                .truncate()
                .font(tok.scaled(type_scale::em(0.82, 500.0)))
                .color(tok.card_fg)
                .help(tooltip),
        );
        col()
            .key(key.clone())
            .self_start()
            .hover_group()
            .radius(8.0)
            .fill(tok.card_bg)
            .border(tok.border_width, tok.ink_border)
            .border_layout()
            .box_shadow(tok.shadow_control)
            .child(
                col()
                    .clip_rounded((8.0 - tok.border_width).max(0.0))
                    .child(preview)
                    .child(super::chrome::rule(tok))
                    .child(footer),
            )
            .child(self.menu_button(&key, item, w))
    }

    fn menu_button(&self, key: &str, item: &GalleryItem, card_w: f32) -> El {
        let tok = self.tok;
        let (item, on_action) = (item.clone(), self.on_action.clone());
        // Where a menu opened from the keyboard goes; the pointer knows better.
        el().key(format!("{key}-menu"))
            .role("button")
            .label("Media options")
            .help("Media options")
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .absolute(card_w - MENU_BUTTON - 6.0, 6.0)
            .size(MENU_BUTTON, MENU_BUTTON)
            .radius(MENU_BUTTON / 2.0)
            .center()
            .fill(tok.card_bg)
            .hover_fill(tok.surface_hover)
            .border(tok.thin_border, tok.ink_border)
            .group_opacity(0.0, 1.0)
            .on_press(move |s: &mut S, tx: &mut Tx| {
                let at = tx
                    .press_point()
                    .map_or([80, 80], |p| window_point(p.window_x, p.window_y));
                let item = item.clone();
                on_action(s, ViewerAction::OpenMediaMenu { item, at }, tx);
            })
            .child(
                text("⋮")
                    .font(tok.scaled(type_scale::HEADING))
                    .color(tok.card_fg),
            )
    }

    fn media_badge(&self, kind: MediaKind) -> El {
        let tok = self.tok;
        let glyph = if kind == MediaKind::Video {
            boxxy_gpa::icon_el("boxxy-media-playback-start-symbolic", 24.0, tok.card_fg)
        } else {
            text("♪").font(type_scale::TITLE_2).color(tok.card_fg)
        };
        el().size(44.0, 44.0)
            .radius(22.0)
            .center()
            .fill(tok.card_bg.alpha(0.88))
            .border(tok.thin_border, tok.ink_border)
            .child(glyph)
    }
}

#[allow(clippy::cast_possible_truncation)]
fn window_point(x: f32, y: f32) -> [i32; 2] {
    [x.round() as i32, y.round() as i32]
}

/// Opens `items[index]`, leaving out what the lightbox cannot show.
fn open_images(items: &[GalleryItem], index: usize) -> ViewerAction {
    let is_image = |item: &&GalleryItem| detect_media_kind(&item.url) == MediaKind::Image;
    ViewerAction::OpenImages {
        index: items[..index].iter().filter(is_image).count(),
        items: items.iter().filter(is_image).cloned().collect(),
    }
}

/// The caption, title, file name or description of a picture, in that order.
#[must_use]
pub fn display_caption(item: &GalleryItem) -> String {
    let caption = item.caption.as_deref().map(|c| strip_pango_markup(c, true));
    if let Some(caption) = caption.filter(|c| !c.trim().is_empty()) {
        return caption;
    }
    if !item.title.trim().is_empty() {
        return item.title.trim().to_string();
    }
    let path = local_media_path(&item.url);
    let name = path.split(['?', '#']).next().unwrap_or(&path);
    if let Some(name) = Path::new(name).file_name().and_then(|n| n.to_str()) {
        return name.to_string();
    }
    if item.alt.trim().is_empty() {
        item.url.clone()
    } else {
        item.alt.trim().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(url: &str, caption: Option<&str>) -> GalleryItem {
        GalleryItem {
            url: url.into(),
            title: String::new(),
            alt: "alt text".into(),
            caption: caption.map(Into::into),
        }
    }

    #[test]
    fn captions_prefer_explicit_then_file_name() {
        let url = "file:///tmp/my%20folder/wall-01.jpg";
        assert_eq!(display_caption(&item(url, Some("<b>Custom</b>"))), "Custom");
        assert_eq!(display_caption(&item(url, None)), "wall-01.jpg");
    }

    #[test]
    fn previews_keep_their_shape() {
        assert_eq!(
            CardLayout::Standalone.preview_size(Some([640, 360])),
            [320.0, 180.0]
        );
        assert_eq!(
            CardLayout::TableCell.preview_size(Some([640, 360])),
            [200.0, 113.0]
        );
        assert_eq!(CardLayout::Standalone.preview_size(None), [260.0, 162.0]);
    }

    #[test]
    fn the_lightbox_gets_only_pictures() {
        let items = [
            item("/a.mp4", None),
            item("/b.png", None),
            item("/c.png", None),
        ];
        let ViewerAction::OpenImages { items, index } = open_images(&items, 2) else {
            panic!("expected OpenImages");
        };
        assert_eq!((items.len(), index), (2, 1));
    }
}
