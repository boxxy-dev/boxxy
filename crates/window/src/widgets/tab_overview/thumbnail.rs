use gtk4 as gtk;
use gtk4::gdk;
use gtk4::prelude::*;

pub const THUMBNAIL_LOGICAL_WIDTH: f32 = 384.0;
pub const THUMBNAIL_LOGICAL_HEIGHT: f32 = 240.0;

/// Captures an aspect-preserving `16:10` top-aligned thumbnail of `widget` backed by an
/// opaque `bg_rgba` surface (preventing transparent/frosted-glass terminals from appearing
/// washed out when snapshotted offscreen).
///
/// When `widget` is realized on a native GDK surface with an active renderer, rasterizes
/// the snapshot immediately into a compact `GdkTexture` so background tabs never pin
/// full-window 4K `ShaderCompositor` `GdkGLTexture` FBOs in VRAM while unmapped.
#[must_use]
pub fn capture_widget_thumbnail(
    widget: &impl IsA<gtk::Widget>,
    bg_rgba: gdk::RGBA,
) -> Option<gdk::Paintable> {
    let w_ref: &gtk::Widget = widget.upcast_ref();
    let src_w = w_ref.width() as f32;
    let src_h = w_ref.height() as f32;
    if src_w <= 1.0 || src_h <= 1.0 {
        return None;
    }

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
    let wp = gtk::WidgetPaintable::new(Some(w_ref));
    gdk::prelude::PaintableExt::snapshot(&wp, &snap, f64::from(src_w), f64::from(src_h));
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
