use gtk4 as gtk;
use gtk4::gdk;
use gtk4::prelude::*;

pub const THUMBNAIL_LOGICAL_WIDTH: f32 = 384.0;
pub const THUMBNAIL_LOGICAL_HEIGHT: f32 = 240.0;

/// Captures an aspect-preserving `16:10` top-aligned thumbnail of `widget` backed by an
/// opaque `bg_rgba` surface (preventing transparent/frosted-glass terminals from appearing
/// washed out when snapshotted offscreen).
///
/// Uses a 3-tier content capture strategy so continuously redrawing TUIs (`top`, `btop`),
/// shaders, and blinking cursors never produce a blank preview when `queue_draw()` has
/// cleared GTK's transient widget `GskRenderNode`:
///   1. Persistent `live_paintable` (retains the last completed GSK frame across `queue_draw()`).
///   2. Synchronous `WidgetPaintable::new(Some(widget))` (Frame-1 pre-promotion render node).
///   3. Direct `fallback_snapshot` (lock-free `ArcSwap<RenderState>` terminal cell grid).
///
/// When `widget` is realized on a native GDK surface with an active renderer, rasterizes
/// the snapshot immediately into a compact `GdkTexture` so background tabs never pin
/// full-window 4K `ShaderCompositor` `GdkGLTexture` FBOs in VRAM while unmapped.
#[must_use]
pub fn capture_widget_thumbnail_with_fallback(
    widget: &impl IsA<gtk::Widget>,
    live_paintable: Option<&gtk::WidgetPaintable>,
    fallback_snapshot: impl FnOnce(&gtk::Snapshot),
    bg_rgba: gdk::RGBA,
) -> Option<gdk::Paintable> {
    let w_ref: &gtk::Widget = widget.upcast_ref();
    let src_w = w_ref.width() as f32;
    let src_h = w_ref.height() as f32;
    if src_w <= 1.0 || src_h <= 1.0 {
        return None;
    }

    let content_node = snapshot_live_content_node(w_ref, live_paintable, src_w, src_h, fallback_snapshot)?;

    let renderer_opt = w_ref
        .is_mapped()
        .then(|| w_ref.native().and_then(|n| n.renderer()))
        .flatten();

    let hidpi = if renderer_opt.is_some() {
        (w_ref.scale_factor().max(1) as f32).min(2.0)
    } else {
        1.0
    };

    let dst_w = THUMBNAIL_LOGICAL_WIDTH * hidpi;
    let dst_h = THUMBNAIL_LOGICAL_HEIGHT * hidpi;
    let bounds = gtk::graphene::Rect::new(0.0, 0.0, dst_w, dst_h);

    // Fill the 16:10 frame edge-to-edge while anchoring vertically at y = 0 so active
    // shell prompts and top split headers remain visible.
    let scale = (dst_w / src_w).max(dst_h / src_h);
    let offset_x = (dst_w - src_w * scale) * 0.5;

    let mut solid_bg = bg_rgba;
    solid_bg.set_alpha(1.0);

    let snap = gtk::Snapshot::new();
    snap.push_clip(&bounds);
    snap.append_color(&solid_bg, &bounds);
    snap.save();
    snap.translate(&gtk::graphene::Point::new(offset_x, 0.0));
    snap.scale(scale, scale);
    snap.append_node(&content_node);
    snap.restore();
    snap.pop();

    if let Some(renderer) = renderer_opt {
        snap.to_node()
            .map(|node| renderer.render_texture(&node, Some(&bounds)).upcast())
    } else {
        snap.to_paintable(Some(&gtk::graphene::Size::new(
            THUMBNAIL_LOGICAL_WIDTH,
            THUMBNAIL_LOGICAL_HEIGHT,
        )))
    }
}

#[must_use]
pub fn capture_widget_thumbnail(
    widget: &impl IsA<gtk::Widget>,
    bg_rgba: gdk::RGBA,
) -> Option<gdk::Paintable> {
    capture_widget_thumbnail_with_fallback(widget, None, |_| {}, bg_rgba)
}

fn snapshot_live_content_node(
    w_ref: &gtk::Widget,
    live_paintable: Option<&gtk::WidgetPaintable>,
    src_w: f32,
    src_h: f32,
    fallback_snapshot: impl FnOnce(&gtk::Snapshot),
) -> Option<gtk::gsk::RenderNode> {
    let w = f64::from(src_w);
    let h = f64::from(src_h);

    if let Some(lp) = live_paintable {
        let snap = gtk::Snapshot::new();
        gdk::prelude::PaintableExt::snapshot(lp, &snap, w, h);
        if let Some(node) = snap.to_node() {
            return Some(node);
        }
    }

    let wp = gtk::WidgetPaintable::new(Some(w_ref));
    let fresh_snap = gtk::Snapshot::new();
    gdk::prelude::PaintableExt::snapshot(&wp, &fresh_snap, w, h);
    if let Some(node) = fresh_snap.to_node() {
        return Some(node);
    }

    let fb_snap = gtk::Snapshot::new();
    fallback_snapshot(&fb_snap);
    fb_snap.to_node()
}

/// Builds a lightweight solid `16:10` paintable tinted with the active terminal background
/// for tabs spawned in the background that have not been mapped yet.
#[must_use]
pub fn solid_backdrop_paintable(bg_rgba: gdk::RGBA) -> Option<gdk::Paintable> {
    let mut solid_bg = bg_rgba;
    solid_bg.set_alpha(1.0);
    let bounds = gtk::graphene::Rect::new(0.0, 0.0, THUMBNAIL_LOGICAL_WIDTH, THUMBNAIL_LOGICAL_HEIGHT);
    let snap = gtk::Snapshot::new();
    snap.append_color(&solid_bg, &bounds);
    snap.to_paintable(Some(&gtk::graphene::Size::new(
        THUMBNAIL_LOGICAL_WIDTH,
        THUMBNAIL_LOGICAL_HEIGHT,
    )))
}
