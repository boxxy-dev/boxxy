use crate::engine::ansi::Color;
use crate::engine::term::RenderState;
use crate::engine::term::cell::Cell;
use gtk4::glib;
use gtk4::prelude::*;

/// Unicode Private Use Area codepoint reserved by the Kitty Graphics Protocol
/// for virtual image placements (`U=1`).
pub(crate) const KITTY_UNICODE_PLACEHOLDER: char = '\u{10EEEE}';

/// Kitty `z`-index threshold (`-(1 << 30)`): placements below this render beneath
/// non-default cell backgrounds; placements in `-1_073_741_824..0` render above
/// non-default cell backgrounds and beneath text.
pub(crate) const KITTY_Z_BELOW_BG_THRESHOLD: i32 = -1_073_741_824;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum KittyLayer {
    BelowCellBg,
    BelowText,
    AboveText,
}

impl KittyLayer {
    #[inline]
    pub(crate) fn matches(self, z_index: i32) -> bool {
        match self {
            Self::BelowCellBg => z_index < KITTY_Z_BELOW_BG_THRESHOLD,
            Self::BelowText => (KITTY_Z_BELOW_BG_THRESHOLD..0).contains(&z_index),
            Self::AboveText => z_index >= 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct ResolvedKittyQuad {
    pub image_id: u32,
    pub z_index: i32,
    pub row: i32,
    pub col: usize,
    pub cols: Option<u32>,
    pub rows: Option<u32>,
    pub placeholder_span: Option<(u32, u32)>,
    pub x_offset: u32,
    pub y_offset: u32,
    pub src_x: u32,
    pub src_y: u32,
    pub src_width: u32,
    pub src_height: u32,
}

#[inline]
fn color_matches_kitty_id(color: Color, id: u32) -> bool {
    match color {
        Color::Spec(rgb) => {
            let encoded = ((rgb.r as u32) << 16) | ((rgb.g as u32) << 8) | (rgb.b as u32);
            (id & 0x00FF_FFFF) == encoded
        }
        Color::Indexed(idx) => (id & 0xFF) == (idx as u32),
        Color::Named(named) if (named as usize) < 256 => (id & 0xFF) == (named as u32),
        _ => false,
    }
}

#[inline]
fn cell_matches_kitty_placement(cell: &Cell, image_id: u32, placement_id: u32) -> bool {
    if cell.c != KITTY_UNICODE_PLACEHOLDER || !color_matches_kitty_id(cell.fg, image_id) {
        return false;
    }
    if placement_id != 0
        && let Some(ul) = cell.underline_color()
    {
        return color_matches_kitty_id(ul, placement_id);
    }
    true
}

/// Find the viewport bounding box `(min_row, min_col, cols, rows)` of `\u{10EEEE}`
/// placeholder cells matching `(image_id, placement_id)` in `state.cells`.
fn find_unicode_placeholder_bounds(
    state: &RenderState,
    image_id: u32,
    placement_id: u32,
) -> Option<(i32, usize, u32, u32)> {
    if state.columns == 0 || state.screen_lines == 0 {
        return None;
    }
    let mut min_row = usize::MAX;
    let mut max_row = 0usize;
    let mut min_col = usize::MAX;
    let mut max_col = 0usize;
    let mut found = false;

    for row in 0..state.screen_lines {
        let row_slice = &state.cells[row * state.columns..(row + 1) * state.columns];
        for (col, cell) in row_slice.iter().enumerate() {
            if cell_matches_kitty_placement(cell, image_id, placement_id) {
                found = true;
                min_row = min_row.min(row);
                max_row = max_row.max(row);
                min_col = min_col.min(col);
                max_col = max_col.max(col);
            }
        }
    }

    if found {
        let cols = (max_col - min_col + 1) as u32;
        let rows = (max_row - min_row + 1) as u32;
        Some((min_row as i32, min_col, cols, rows))
    } else {
        None
    }
}

#[inline]
fn is_grid_tile(q: &ResolvedKittyQuad) -> bool {
    q.cols.is_some_and(|c| c > 0)
        && q.rows.is_some_and(|r| r > 0)
        && q.x_offset == 0
        && q.y_offset == 0
        && q.placeholder_span.is_none()
}

fn tiles_are_disjoint(tiles: &[ResolvedKittyQuad]) -> bool {
    if tiles.len() <= 1 {
        return true;
    }
    if tiles.iter().all(|t| t.rows == Some(1)) {
        return tiles.windows(2).all(|w| {
            w[0].row != w[1].row || w[0].col + (w[0].cols.unwrap_or(1) as usize) <= w[1].col
        });
    }
    for i in 0..tiles.len() {
        let a = &tiles[i];
        let a_col_end = a.col + a.cols.unwrap_or(1) as usize;
        let a_row_end = a.row + a.rows.unwrap_or(1) as i32;
        for b in &tiles[i + 1..] {
            if b.row >= a_row_end {
                break;
            }
            let b_col_end = b.col + b.cols.unwrap_or(1) as usize;
            let b_row_end = b.row + b.rows.unwrap_or(1) as i32;
            if a.col < b_col_end && b.col < a_col_end && a.row < b_row_end && b.row < a_row_end {
                return false;
            }
        }
    }
    true
}

/// Coalesces adjacent per-cell Kitty image slices (such as Yazi's `c=1,r=1` grid placements)
/// that share `(z_index, image_id)` and contiguous source coordinates into unified 2D quads.
/// This eliminates hundreds of redundant GSK clip/texture nodes, integer crop rounding jitter,
/// and anti-aliased clip seams under fractional scaling.
pub(crate) fn coalesce_kitty_quads(quads: &mut Vec<ResolvedKittyQuad>) {
    if quads.len() <= 1 {
        return;
    }

    // Kitty spec: placements within a layer are ordered by ascending `z_index`,
    // preserving creation order for equal `z_index`.
    quads.sort_by_key(|q| q.z_index);

    let mut out: Vec<ResolvedKittyQuad> = Vec::with_capacity(quads.len());
    let mut idx = 0;
    while idx < quads.len() {
        if !is_grid_tile(&quads[idx]) {
            out.push(quads[idx]);
            idx += 1;
            continue;
        }

        let z = quads[idx].z_index;
        let img_id = quads[idx].image_id;
        let start = idx;
        idx += 1;
        while idx < quads.len()
            && quads[idx].z_index == z
            && quads[idx].image_id == img_id
            && is_grid_tile(&quads[idx])
        {
            idx += 1;
        }

        let run = &mut quads[start..idx];
        if run.len() == 1 {
            out.push(run[0]);
            continue;
        }

        // Only reorder by `(row, col)` if all tiles in this `(z_index, image_id)` batch are disjoint.
        let mut sorted: Vec<ResolvedKittyQuad> = run.to_vec();
        sorted.sort_by_key(|q| (q.row, q.col));
        let can_reorder = tiles_are_disjoint(&sorted);
        let working = if can_reorder { &sorted[..] } else { &run[..] };

        // Pass 1: merge horizontally contiguous cell slices on the same row.
        let mut h_merged: Vec<ResolvedKittyQuad> = Vec::with_capacity(working.len());
        for &tile in working {
            if let Some(prev) = h_merged.last_mut()
                && let (Some(ca), Some(ra), Some(cb), Some(rb)) =
                    (prev.cols, prev.rows, tile.cols, tile.rows)
                && ra == rb
                && prev.row == tile.row
                && prev.col + (ca as usize) == tile.col
                && prev.src_y == tile.src_y
                && prev.src_height == tile.src_height
                && prev.src_x + prev.src_width == tile.src_x
                && ((prev.src_width as f32 / ca as f32) - (tile.src_width as f32 / cb as f32)).abs()
                    <= 2.5
            {
                prev.cols = Some(ca + cb);
                prev.src_width += tile.src_width;
            } else {
                h_merged.push(tile);
            }
        }

        // Pass 2: merge vertically contiguous row strips sharing `(col, cols)`.
        if can_reorder && h_merged.len() > 1 {
            h_merged.sort_by_key(|q| (q.col, q.cols, q.row));
        }
        let v_start = out.len();
        for strip in h_merged {
            if out.len() > v_start
                && let Some(top) = out.last_mut()
                && let (Some(ct), Some(rt), Some(cb), Some(rb)) =
                    (top.cols, top.rows, strip.cols, strip.rows)
                && ct == cb
                && top.col == strip.col
                && top.row + (rt as i32) == strip.row
                && top.src_x == strip.src_x
                && top.src_width == strip.src_width
                && top.src_y + top.src_height == strip.src_y
                && ((top.src_height as f32 / rt as f32) - (strip.src_height as f32 / rb as f32))
                    .abs()
                    <= 2.5
            {
                top.rows = Some(rt + rb);
                top.src_height += strip.src_height;
            } else {
                out.push(strip);
            }
        }
        if can_reorder && out.len() - v_start > 1 {
            out[v_start..].sort_by_key(|q| (q.row, q.col));
        }
    }

    *quads = out;
}

/// Computes `(full_texture_rect, optional_clip_rect)` in grid-local logical coordinates
/// (already translated by widget padding) for a resolved Kitty quad.
pub(crate) fn compute_kitty_draw_rects(
    quad: &ResolvedKittyQuad,
    tex_w: u32,
    tex_h: u32,
    char_width: f32,
    char_height: f32,
) -> Option<(gtk4::graphene::Rect, Option<gtk4::graphene::Rect>)> {
    if tex_w == 0
        || tex_h == 0
        || quad.src_width == 0
        || quad.src_height == 0
        || quad.src_x >= tex_w
        || quad.src_y >= tex_h
        || char_width <= 0.0
        || char_height <= 0.0
    {
        return None;
    }

    let clamped_src_w = quad.src_width.min(tex_w - quad.src_x);
    let clamped_src_h = quad.src_height.min(tex_h - quad.src_y);
    let src_w = clamped_src_w as f32;
    let src_h = clamped_src_h as f32;

    let dst_x = quad.col as f32 * char_width + quad.x_offset as f32;
    let dst_y = quad.row as f32 * char_height + quad.y_offset as f32;

    let (mut dst_w, mut dst_h) = match (quad.cols, quad.rows) {
        (Some(c), Some(r)) => {
            // Compute far edges from `(col + c) * char_width` when sub-cell offset is 0
            // so abutting regions share bit-exact floating-point boundaries.
            let w = if quad.x_offset == 0 {
                ((quad.col + c as usize) as f32 * char_width) - dst_x
            } else {
                c as f32 * char_width
            };
            let h = if quad.y_offset == 0 {
                ((quad.row + r as i32) as f32 * char_height) - dst_y
            } else {
                r as f32 * char_height
            };
            (w, h)
        }
        (Some(c), None) => {
            let w = c as f32 * char_width;
            (w, w * (src_h / src_w))
        }
        (None, Some(r)) => {
            let h = r as f32 * char_height;
            (h * (src_w / src_h), h)
        }
        (None, None) => (src_w, src_h),
    };

    // If placed via Unicode placeholders (`U=1`) without explicit `c`/`r`,
    // clamp proportionally to the placeholder cell bounding box if the source
    // image exceeds it (e.g. HiDPI physical pixel buffers).
    if quad.cols.is_none()
        && quad.rows.is_none()
        && let Some((p_cols, p_rows)) = quad.placeholder_span
    {
        let max_w = p_cols as f32 * char_width;
        let max_h = p_rows as f32 * char_height;
        if dst_w > max_w + 1.0 || dst_h > max_h + 1.0 {
            let scale = (max_w / dst_w.max(1.0)).min(max_h / dst_h.max(1.0));
            dst_w *= scale;
            dst_h *= scale;
        }
    }

    if dst_w <= 0.0 || dst_h <= 0.0 {
        return None;
    }

    let is_full_texture =
        quad.src_x == 0 && quad.src_y == 0 && clamped_src_w == tex_w && clamped_src_h == tex_h;
    if is_full_texture {
        Some((gtk4::graphene::Rect::new(dst_x, dst_y, dst_w, dst_h), None))
    } else {
        let sx = dst_w / src_w;
        let sy = dst_h / src_h;
        let full_x = dst_x - (quad.src_x as f32) * sx;
        let full_y = dst_y - (quad.src_y as f32) * sy;
        let full_w = (tex_w as f32) * sx;
        let full_h = (tex_h as f32) * sy;
        Some((
            gtk4::graphene::Rect::new(full_x, full_y, full_w, full_h),
            Some(gtk4::graphene::Rect::new(dst_x, dst_y, dst_w, dst_h)),
        ))
    }
}

pub(crate) fn resolve_layer_quads(
    state: &RenderState,
    layer: KittyLayer,
    display_offset: i32,
    char_height: f32,
) -> Vec<ResolvedKittyQuad> {
    let mut quads = Vec::new();
    for placement in &state.kitty_placements {
        if !layer.matches(placement.z_index)
            || !state.kitty_images.contains_key(&placement.image_id)
        {
            continue;
        }

        let (row, col, placeholder_span) = if placement.unicode_placeholder {
            let Some((p_row, p_col, p_cols, p_rows)) =
                find_unicode_placeholder_bounds(state, placement.image_id, placement.placement_id)
            else {
                continue;
            };
            (p_row, p_col, Some((p_cols, p_rows)))
        } else {
            (
                placement.point.line.0 + display_offset,
                placement.point.column.0,
                None,
            )
        };

        let approx_height_cells = placement
            .height
            .or_else(|| placeholder_span.map(|(_, r)| r))
            .unwrap_or_else(|| {
                if char_height > 0.0 {
                    ((placement.visible_height + placement.y_offset) as f32 / char_height).ceil()
                        as u32
                } else {
                    1
                }
            })
            .max(1);

        if row >= -(approx_height_cells as i32) && row < state.screen_lines as i32 {
            quads.push(ResolvedKittyQuad {
                image_id: placement.image_id,
                z_index: placement.z_index,
                row,
                col,
                cols: placement.width,
                rows: placement.height,
                placeholder_span,
                x_offset: placement.x_offset,
                y_offset: placement.y_offset,
                src_x: placement.src_x,
                src_y: placement.src_y,
                src_width: placement.src_width,
                src_height: placement.src_height,
            });
        }
    }

    coalesce_kitty_quads(&mut quads);
    quads
}

/// Returns the viewport `(row_start..row_end, col_start..col_end)` cell span covered by `quad`.
pub(super) fn quad_viewport_cell_bounds(
    quad: &ResolvedKittyQuad,
    state: &RenderState,
    char_width: f32,
    char_height: f32,
) -> Option<(usize, usize, usize, usize)> {
    if state.columns == 0 || state.screen_lines == 0 || char_width <= 0.0 || char_height <= 0.0 {
        return None;
    }
    let img_dims = state
        .kitty_images
        .get(&quad.image_id)
        .map(|i| (i.data.width(), i.data.height()))?;
    let (_, clip_opt) =
        compute_kitty_draw_rects(quad, img_dims.0, img_dims.1, char_width, char_height)?;
    let rect = clip_opt.unwrap_or_else(|| {
        compute_kitty_draw_rects(quad, img_dims.0, img_dims.1, char_width, char_height)
            .unwrap()
            .0
    });

    let c0 = ((rect.x() / char_width).floor().max(0.0) as usize).min(state.columns);
    let c1 = (((rect.x() + rect.width()) / char_width).ceil().max(0.0) as usize).min(state.columns);
    let r0 = ((rect.y() / char_height).floor().max(0.0) as usize).min(state.screen_lines);
    let r1 = (((rect.y() + rect.height()) / char_height).ceil().max(0.0) as usize)
        .min(state.screen_lines);
    if r0 < r1 && c0 < c1 {
        Some((r0, r1, c0, c1))
    } else {
        None
    }
}

#[inline]
fn rgba_to_rgb_u8(c: gtk4::gdk::RGBA) -> [u8; 3] {
    [
        (c.red().clamp(0.0, 1.0) * 255.0).round() as u8,
        (c.green().clamp(0.0, 1.0) * 255.0).round() as u8,
        (c.blue().clamp(0.0, 1.0) * 255.0).round() as u8,
    ]
}

/// Builds the 256-entry RGB lookup table defined by Kitty 0.50's Indexed Color Data spec:
/// - `0..=247`: SGR 256-color table (16 ANSI + 6x6x6 cube + first 16 grayscale shades)
/// - `248`: Default background color (always opaque before `f=16` pixel alpha)
/// - `249`: Default foreground color
/// - `250`: Selection background color
/// - `251`: Selection foreground color
/// - `252`: Cursor color
/// - `253`: Cursor text color
/// - `254`: URL hover highlight color
/// - `255`: Reserved (currently default foreground color)
pub(crate) fn build_indexed_color_lut(
    palette: &[gtk4::gdk::RGBA],
    custom_colors: Option<&crate::engine::term::color::Colors>,
    fg_opt: Option<gtk4::gdk::RGBA>,
    bg_opt: Option<gtk4::gdk::RGBA>,
    cursor_opt: Option<gtk4::gdk::RGBA>,
) -> [[u8; 3]; 256] {
    use crate::engine::ansi::NamedColor;

    let default_bg = custom_colors
        .and_then(|c| c.get(NamedColor::Background as usize))
        .map(|rgb| [rgb.r, rgb.g, rgb.b])
        .or_else(|| bg_opt.map(rgba_to_rgb_u8))
        .unwrap_or([13, 13, 13]);

    let default_fg = custom_colors
        .and_then(|c| c.get(NamedColor::Foreground as usize))
        .map(|rgb| [rgb.r, rgb.g, rgb.b])
        .or_else(|| fg_opt.map(rgba_to_rgb_u8))
        .unwrap_or([204, 204, 204]);

    let cursor_rgb = custom_colors
        .and_then(|c| c.get(NamedColor::Cursor as usize))
        .map(|rgb| [rgb.r, rgb.g, rgb.b])
        .or_else(|| cursor_opt.map(rgba_to_rgb_u8))
        .unwrap_or(default_fg);

    let url_hover_rgb = custom_colors
        .and_then(|c| c.get(12))
        .map(|rgb| [rgb.r, rgb.g, rgb.b])
        .or_else(|| palette.get(12).copied().map(rgba_to_rgb_u8))
        .unwrap_or(default_fg);

    let mut lut = [[0u8; 3]; 256];
    for (idx, slot) in lut.iter_mut().enumerate().take(248) {
        if let Some(rgb) = custom_colors.and_then(|c| c.get(idx)) {
            *slot = [rgb.r, rgb.g, rgb.b];
        } else if let Some(&rgba) = palette.get(idx) {
            *slot = rgba_to_rgb_u8(rgba);
        } else if (16..232).contains(&idx) {
            let c = idx - 16;
            *slot = [
                ((c / 36) * 51) as u8,
                (((c / 6) % 6) * 51) as u8,
                ((c % 6) * 51) as u8,
            ];
        } else if idx >= 232 {
            let v = ((idx - 232) * 10 + 8) as u8;
            *slot = [v, v, v];
        }
    }

    lut[248] = default_bg;
    lut[249] = default_fg;
    lut[250] = [51, 102, 153];
    lut[251] = [255, 255, 255];
    lut[252] = cursor_rgb;
    lut[253] = default_bg;
    lut[254] = url_hover_rgb;
    lut[255] = default_fg;
    lut
}

/// Expands `f=8` (1-byte index) or `f=16` (2-byte `[index, alpha]`) pixel buffers into
/// unpremultiplied RGBA8 bytes using `lut`.
pub(crate) fn expand_indexed_pixels(
    data: &[u8],
    width: u32,
    height: u32,
    has_alpha: bool,
    lut: &[[u8; 3]; 256],
) -> Vec<u8> {
    let pixel_count = (width as usize).saturating_mul(height as usize);
    let mut rgba = Vec::with_capacity(pixel_count.saturating_mul(4));
    if has_alpha {
        for &[idx, alpha] in data.as_chunks::<2>().0.iter().take(pixel_count) {
            let [r, g, b] = lut[idx as usize];
            rgba.extend_from_slice(&[r, g, b, alpha]);
        }
    } else {
        for &idx in data.iter().take(pixel_count) {
            let [r, g, b] = lut[idx as usize];
            rgba.extend_from_slice(&[r, g, b, 255]);
        }
    }
    rgba
}

impl super::TerminalWidget {
    #[inline]
    fn indexed_palette_epoch(&self, state: &RenderState) -> u64 {
        let mix = self
            .palette_generation
            .get()
            .rotate_left(32)
            .wrapping_add(0x9e37_79b9_7f4a_7c15)
            ^ state.colors_generation;
        if mix == 0 { 1 } else { mix }
    }

    pub(super) fn prune_kitty_textures(&self, state: &RenderState) {
        if state.kitty_images.is_empty() && self.kitty_textures.borrow().is_empty() {
            return;
        }
        let indexed_epoch = self.indexed_palette_epoch(state);
        // Prune textures that are no longer in the engine's image set, whose `unique_id`
        // changed, or (for `f=8`/`f=16` indexed images only) whose palette epoch changed.
        self.kitty_textures
            .borrow_mut()
            .retain(|id, (cached_uid, cached_epoch, _)| {
                state.kitty_images.get(id).is_some_and(|img| {
                    let expected_epoch = if img.data.is_indexed() {
                        indexed_epoch
                    } else {
                        0
                    };
                    img.unique_id == *cached_uid && *cached_epoch == expected_epoch
                })
            });
    }

    pub(super) fn draw_kitty_quads(
        &self,
        snapshot: &gtk4::Snapshot,
        state: &RenderState,
        quads: &[ResolvedKittyQuad],
        char_width: f32,
        char_height: f32,
    ) {
        if quads.is_empty() {
            return;
        }
        let indexed_epoch = self.indexed_palette_epoch(state);
        let mut lazy_lut: Option<[[u8; 3]; 256]> = None;
        let mut texture_cache = self.kitty_textures.borrow_mut();

        for quad in quads {
            let texture = if let Some((_, _, tex)) = texture_cache.get(&quad.image_id) {
                Some(tex.clone())
            } else if let Some(img) = state.kitty_images.get(&quad.image_id) {
                let (epoch, tex) = match &img.data {
                    crate::engine::kitty::KittyImageData::Dynamic(dyn_img) => {
                        let rgba = dyn_img.to_rgba8();
                        let (w, h) = (rgba.width() as i32, rgba.height() as i32);
                        let t = gtk4::gdk::MemoryTexture::new(
                            w,
                            h,
                            gtk4::gdk::MemoryFormat::R8g8b8a8,
                            &glib::Bytes::from(&rgba.into_raw()),
                            (w * 4) as usize,
                        )
                        .upcast::<gtk4::gdk::Texture>();
                        (0, t)
                    }
                    crate::engine::kitty::KittyImageData::Indexed {
                        width,
                        height,
                        has_alpha,
                        data,
                    } => {
                        let lut = lazy_lut.get_or_insert_with(|| {
                            let pal = self.palette.borrow();
                            build_indexed_color_lut(
                                &pal,
                                state.custom_colors.as_deref(),
                                *self.fg_color.borrow(),
                                *self.bg_color.borrow(),
                                *self.cursor_color.borrow(),
                            )
                        });
                        let rgba = expand_indexed_pixels(data, *width, *height, *has_alpha, lut);
                        let (w, h) = (*width as i32, *height as i32);
                        let t = gtk4::gdk::MemoryTexture::new(
                            w,
                            h,
                            gtk4::gdk::MemoryFormat::R8g8b8a8,
                            &glib::Bytes::from_owned(rgba),
                            (w * 4) as usize,
                        )
                        .upcast::<gtk4::gdk::Texture>();
                        (indexed_epoch, t)
                    }
                    crate::engine::kitty::KittyImageData::RawRgb {
                        width,
                        height,
                        data,
                    } => {
                        let (w, h) = (*width as i32, *height as i32);
                        let pixel_count = (*width as usize) * (*height as usize);
                        let mut rgba = Vec::with_capacity(pixel_count * 4);
                        for &[r, g, b] in data.as_chunks::<3>().0.iter().take(pixel_count) {
                            rgba.extend_from_slice(&[r, g, b, 255]);
                        }
                        let t = gtk4::gdk::MemoryTexture::new(
                            w,
                            h,
                            gtk4::gdk::MemoryFormat::R8g8b8a8,
                            &glib::Bytes::from_owned(rgba),
                            (w * 4) as usize,
                        )
                        .upcast::<gtk4::gdk::Texture>();
                        (0, t)
                    }
                    crate::engine::kitty::KittyImageData::RawRgba {
                        width,
                        height,
                        data,
                    } => {
                        let (w, h) = (*width as i32, *height as i32);
                        let t = gtk4::gdk::MemoryTexture::new(
                            w,
                            h,
                            gtk4::gdk::MemoryFormat::R8g8b8a8,
                            &glib::Bytes::from_owned(data.to_vec()),
                            (w * 4) as usize,
                        )
                        .upcast::<gtk4::gdk::Texture>();
                        (0, t)
                    }
                };
                texture_cache.insert(quad.image_id, (img.unique_id, epoch, tex.clone()));
                Some(tex)
            } else {
                None
            };

            if let Some(tex) = texture
                && let Some((tex_rect, clip_opt)) = compute_kitty_draw_rects(
                    quad,
                    tex.width() as u32,
                    tex.height() as u32,
                    char_width,
                    char_height,
                )
            {
                if let Some(clip_rect) = clip_opt {
                    snapshot.push_clip(&clip_rect);
                    snapshot.append_texture(&tex, &tex_rect);
                    snapshot.pop();
                } else {
                    snapshot.append_texture(&tex, &tex_rect);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn coalesces_cell_sliced_grid_into_single_unclipped_quad() {
        // Simulate a 26x13 grid of 1x1 cell slices covering a 256x256 image with integer
        // rounding boundaries (alternating 9px/10px widths and 19px/20px heights).
        let mut quads = Vec::new();
        for r in 0..13u32 {
            let y0 = (r * 256) / 13;
            let y1 = ((r + 1) * 256) / 13;
            for c in 0..26u32 {
                let x0 = (c * 256) / 26;
                let x1 = ((c + 1) * 256) / 26;
                quads.push(ResolvedKittyQuad {
                    image_id: 42,
                    z_index: -1,
                    row: 2 + r as i32,
                    col: 50 + c as usize,
                    cols: Some(1),
                    rows: Some(1),
                    placeholder_span: None,
                    x_offset: 0,
                    y_offset: 0,
                    src_x: x0,
                    src_y: y0,
                    src_width: x1 - x0,
                    src_height: y1 - y0,
                });
            }
        }

        assert_eq!(quads.len(), 338);
        coalesce_kitty_quads(&mut quads);
        assert_eq!(quads.len(), 1);
        assert_eq!(quads[0].row, 2);
        assert_eq!(quads[0].col, 50);
        assert_eq!(quads[0].cols, Some(26));
        assert_eq!(quads[0].rows, Some(13));
        assert_eq!(quads[0].src_x, 0);
        assert_eq!(quads[0].src_y, 0);
        assert_eq!(quads[0].src_width, 256);
        assert_eq!(quads[0].src_height, 256);

        let (tex_rect, clip_opt) =
            compute_kitty_draw_rects(&quads[0], 256, 256, 10.0, 20.0).unwrap();
        assert!(clip_opt.is_none());
        assert_eq!(tex_rect.x(), 500.0);
        assert_eq!(tex_rect.y(), 40.0);
        assert_eq!(tex_rect.width(), 260.0);
        assert_eq!(tex_rect.height(), 260.0);
    }

    #[test]
    fn cropped_subrect_maps_source_pixels_to_cell_clip_and_preserves_aspect_ratio() {
        // Right-half slice (`x=128..256, y=64..192`) placed into a 4x3 cell box at `(row=1, col=2)`
        let quad = ResolvedKittyQuad {
            image_id: 7,
            z_index: -1,
            row: 1,
            col: 2,
            cols: Some(4),
            rows: Some(3),
            placeholder_span: None,
            x_offset: 0,
            y_offset: 0,
            src_x: 128,
            src_y: 64,
            src_width: 128,
            src_height: 128,
        };

        let (tex_rect, clip_opt) = compute_kitty_draw_rects(&quad, 256, 256, 10.0, 20.0).unwrap();
        let clip = clip_opt.expect("sub-rectangle must push a clip");
        assert_eq!(
            (clip.x(), clip.y(), clip.width(), clip.height()),
            (20.0, 20.0, 40.0, 60.0)
        );
        // `sx = 40 / 128 = 0.3125`, `sy = 60 / 128 = 0.46875`
        // `full_x = 20 - 128 * 0.3125 = -20`, `full_w = 256 * 0.3125 = 80`
        // `full_y = 20 - 64 * 0.46875 = -10`, `full_h = 256 * 0.46875 = 120`
        assert!((tex_rect.x() - -20.0).abs() < 1e-4);
        assert!((tex_rect.y() - -10.0).abs() < 1e-4);
        assert!((tex_rect.width() - 80.0).abs() < 1e-4);
        assert!((tex_rect.height() - 120.0).abs() < 1e-4);

        // Single-axis `cols: Some(10), rows: None` scales height proportionally (`2:1` source -> `50px` tall)
        let aspect_quad = ResolvedKittyQuad {
            cols: Some(10),
            rows: None,
            src_x: 0,
            src_y: 0,
            src_width: 200,
            src_height: 100,
            ..quad
        };
        let (ar_rect, ar_clip) =
            compute_kitty_draw_rects(&aspect_quad, 200, 100, 10.0, 20.0).unwrap();
        assert!(ar_clip.is_none());
        assert!((ar_rect.width() - 100.0).abs() < 1e-4);
        assert!((ar_rect.height() - 50.0).abs() < 1e-4);
    }

    #[test]
    fn indexed_color_lut_and_pixel_expansion_follow_theme_and_osc4_overrides() {
        use crate::engine::ansi::{NamedColor, Rgb};
        use crate::engine::term::color::Colors;

        let mut custom = Colors::default();
        custom[1] = Some(Rgb {
            r: 220,
            g: 40,
            b: 60,
        });
        custom[NamedColor::Cursor as usize] = Some(Rgb {
            r: 10,
            g: 200,
            b: 180,
        });

        let dark_fg = gtk4::gdk::RGBA::new(0.9, 0.9, 0.9, 1.0);
        let dark_bg = gtk4::gdk::RGBA::new(0.1, 0.1, 0.12, 0.4); // translucent window bg -> 248 is still opaque!
        let lut_dark = build_indexed_color_lut(&[], Some(&custom), Some(dark_fg), Some(dark_bg), None);

        assert_eq!(lut_dark[1], [220, 40, 60]);
        assert_eq!(lut_dark[248], [26, 26, 31]);
        assert_eq!(lut_dark[249], [230, 230, 230]);
        assert_eq!(lut_dark[252], [10, 200, 180]);
        assert_eq!(lut_dark[255], [230, 230, 230]);

        // `f=8` expansion: 2x1 pixels `[1, 248]` -> opaque `255` alpha
        let rgba8 = expand_indexed_pixels(&[1, 248], 2, 1, false, &lut_dark);
        assert_eq!(rgba8, vec![220, 40, 60, 255, 26, 26, 31, 255]);

        // `f=16` expansion: 2x1 pixels `[249, 128, 252, 0]` -> preserves exact alpha
        let rgba16 = expand_indexed_pixels(&[249, 128, 252, 0], 2, 1, true, &lut_dark);
        assert_eq!(rgba16, vec![230, 230, 230, 128, 10, 200, 180, 0]);

        // Switching to a light theme automatically remaps semantic indices `248`/`249`
        let light_fg = gtk4::gdk::RGBA::new(0.1, 0.1, 0.1, 1.0);
        let light_bg = gtk4::gdk::RGBA::new(0.98, 0.98, 0.98, 1.0);
        let lut_light = build_indexed_color_lut(&[], None, Some(light_fg), Some(light_bg), None);
        let rgba8_light = expand_indexed_pixels(&[248, 249], 2, 1, false, &lut_light);
        assert_eq!(rgba8_light, vec![250, 250, 250, 255, 26, 26, 26, 255]);
    }
}
