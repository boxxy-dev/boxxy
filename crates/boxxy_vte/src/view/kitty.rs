//! Kitty Graphics Protocol (`_G`) GPU rendering onto Rune `Pixels` / `ImageAtlas`.
//!
//! Supports 3-layer `z`-index ordering (`BelowCellBg`, `BelowText`, `AboveText`),
//! sub-cell `X`/`Y` offsets, source-rect cropping, seamless 2D cell-slice coalescing,
//! `U+10EEEE` virtual placeholders, live `f=8`/`f=16` palette re-coloring on theme
//! or `OSC 4` changes, and instant GPU texture release on tab unmap (`clear()`).

use std::collections::HashMap;

use rune::{El, Pixels, el};

use crate::engine::ansi::{Color as AnsiColor, NamedColor};
use crate::engine::kitty::{KittyImage, KittyImageData};
use crate::engine::term::RenderState;
use crate::engine::term::color::Colors;
use crate::terminal::kitty_layout::{KittyLayer, compute_kitty_draw_rects, resolve_layer_quads};

use super::metrics::snap_box_edges;
use super::painter::TerminalPalette;

struct CachedKittyTexture {
    unique_id: u64,
    palette_epoch: u64,
    width: u32,
    height: u32,
    pixels: Pixels,
}

/// Per-pane GPU texture cache for Kitty Graphics Protocol images.
#[derive(Default)]
pub struct KittyTextureCache {
    entries: HashMap<u32, CachedKittyTexture>,
}

impl KittyTextureCache {
    /// Drops all cached GPU `Pixels` handles (e.g. when a background tab unmaps).
    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Number of currently cached GPU textures.
    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Returns or uploads a `Pixels` texture for `img`, re-coloring `f=8`/`f=16`
    /// indexed images automatically whenever `palette_epoch` changes.
    pub fn get_or_upload(
        &mut self,
        img: &KittyImage,
        palette: &TerminalPalette,
        osc_colors: Option<&Colors>,
        palette_epoch: u64,
    ) -> Option<(u32, u32, Pixels)> {
        let needs_palette = img.data.is_indexed();
        if let Some(cached) = self.entries.get(&img.id)
            && cached.unique_id == img.unique_id
            && (!needs_palette || cached.palette_epoch == palette_epoch)
        {
            return Some((cached.width, cached.height, cached.pixels.clone()));
        }

        let (width, height, rgba) = decode_kitty_image_to_rgba(&img.data, palette, osc_colors)?;
        let pixels = Pixels::from_rgba(width, height, rgba);
        self.entries.insert(
            img.id,
            CachedKittyTexture {
                unique_id: img.unique_id,
                palette_epoch,
                width,
                height,
                pixels: pixels.clone(),
            },
        );
        Some((width, height, pixels))
    }

    /// Retains only images still present in `state.kitty_images`.
    pub fn retain_live(&mut self, state: &RenderState) {
        self.entries
            .retain(|id, _| state.kitty_images.contains_key(id));
    }
}

/// Converts any [`KittyImageData`] variant (`RawRgb`, `RawRgba`, `Png`, `Indexed` `f=8`/`f=16`)
/// into tightly packed RGBA8 pixels.
#[must_use]
pub fn decode_kitty_image_to_rgba(
    data: &KittyImageData,
    palette: &TerminalPalette,
    osc_colors: Option<&Colors>,
) -> Option<(u32, u32, Vec<u8>)> {
    match data {
        KittyImageData::RawRgba {
            width,
            height,
            data,
        } => {
            let expected = (*width as usize)
                .checked_mul(*height as usize)?
                .checked_mul(4)?;
            if *width == 0 || *height == 0 || data.len() < expected {
                return None;
            }
            Some((*width, *height, data[..expected].to_vec()))
        }
        KittyImageData::RawRgb {
            width,
            height,
            data,
        } => {
            let pixels = (*width as usize).checked_mul(*height as usize)?;
            let expected = pixels.checked_mul(3)?;
            if *width == 0 || *height == 0 || data.len() < expected {
                return None;
            }
            let mut rgba = Vec::with_capacity(pixels * 4);
            for chunk in data[..expected].as_chunks::<3>().0 {
                rgba.extend_from_slice(&[chunk[0], chunk[1], chunk[2], 255]);
            }
            Some((*width, *height, rgba))
        }
        KittyImageData::Dynamic(img) => {
            let rgba = img.to_rgba8();
            let (w, h) = rgba.dimensions();
            if w == 0 || h == 0 {
                return None;
            }
            Some((w, h, rgba.into_raw()))
        }
        KittyImageData::Indexed {
            width,
            height,
            has_alpha,
            data,
        } => {
            let pixel_count = (*width as usize).checked_mul(*height as usize)?;
            let stride = if *has_alpha { 2 } else { 1 };
            let expected = pixel_count.checked_mul(stride)?;
            if *width == 0 || *height == 0 || data.len() < expected {
                return None;
            }

            // Resolve 256-entry RGBA lookup table from active TerminalPalette + OSC 4 overrides.
            let mut lut = [[0u8; 3]; 256];
            for (idx, slot) in lut.iter_mut().enumerate() {
                let c = palette.resolve_ansi(AnsiColor::Indexed(idx as u8), osc_colors, true);
                *slot = linear_to_srgb_u8(c);
            }
            let default_fg = linear_to_srgb_u8(palette.resolve_ansi(
                AnsiColor::Named(NamedColor::Foreground),
                osc_colors,
                true,
            ));

            let mut rgba = Vec::with_capacity(pixel_count * 4);
            if *has_alpha {
                for pair in data[..expected].as_chunks::<2>().0 {
                    let idx = pair[0];
                    let alpha = pair[1];
                    let rgb = lut.get(idx as usize).copied().unwrap_or(default_fg);
                    rgba.extend_from_slice(&[rgb[0], rgb[1], rgb[2], alpha]);
                }
            } else {
                for &idx in &data[..expected] {
                    let rgb = lut.get(idx as usize).copied().unwrap_or(default_fg);
                    rgba.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
                }
            }
            Some((*width, *height, rgba))
        }
    }
}

#[inline]
fn linear_to_srgb_u8(c: rune::Color) -> [u8; 3] {
    let encode = |v: f32| -> u8 {
        let v = v.clamp(0.0, 1.0);
        let s = if v <= 0.003_130_8 {
            v * 12.92
        } else {
            1.055 * v.powf(1.0 / 2.4) - 0.055
        };
        (s * 255.0).round().clamp(0.0, 255.0) as u8
    };
    [encode(c.r), encode(c.g), encode(c.b)]
}

/// Builds Rune [`El`] image placements for a single [`KittyLayer`], snapping cell/quad
/// edges onto Rune's 1/64 device-pixel grid at `scale` so tiled placements match
/// `rune::grid` columns seamlessly across `1.0×`–`2.0×` fractional DPI.
#[allow(clippy::too_many_arguments)]
pub fn render_kitty_layer(
    state: &RenderState,
    layer: KittyLayer,
    layer_tag: &str,
    key_prefix: &str,
    cache: &mut KittyTextureCache,
    palette: &TerminalPalette,
    palette_epoch: u64,
    pad: f32,
    char_width: f32,
    char_height: f32,
    scale: f32,
) -> Vec<El> {
    if state.kitty_placements.is_empty() {
        return Vec::new();
    }

    let quads = resolve_layer_quads(state, layer, state.display_offset, char_height);
    if quads.is_empty() {
        return Vec::new();
    }

    let osc_colors = state.custom_colors.as_deref();
    let mut elements = Vec::with_capacity(quads.len());

    for (idx, quad) in quads.iter().enumerate() {
        let Some(img) = state.kitty_images.get(&quad.image_id) else {
            continue;
        };
        let Some((tex_w, tex_h, pixels)) =
            cache.get_or_upload(img, palette, osc_colors, palette_epoch)
        else {
            continue;
        };
        let Some((full_rect, clip_opt)) =
            compute_kitty_draw_rects(quad, tex_w, tex_h, char_width, char_height)
        else {
            continue;
        };

        let [fx, fy, fw, fh] = snap_box_edges(
            pad + full_rect.x,
            pad + full_rect.y,
            pad + full_rect.x + full_rect.width,
            pad + full_rect.y + full_rect.height,
            scale,
        );
        if fw <= 0.0 || fh <= 0.0 {
            continue;
        }

        let elem = if let Some(clip) = clip_opt {
            let [cx, cy, cw, ch] = snap_box_edges(
                pad + clip.x,
                pad + clip.y,
                pad + clip.x + clip.width,
                pad + clip.y + clip.height,
                scale,
            );
            if cw <= 0.0 || ch <= 0.0 {
                continue;
            }
            el().key(format!("{key_prefix}-k-{layer_tag}-{idx}"))
                .absolute(cx, cy)
                .size(cw, ch)
                .clip_rounded(0.0)
                .child(
                    el().key(format!("{key_prefix}-k-{layer_tag}-{idx}-img"))
                        .absolute(fx - cx, fy - cy)
                        .size(fw, fh)
                        .pixels(&pixels),
                )
        } else {
            el().key(format!("{key_prefix}-k-{layer_tag}-{idx}"))
                .absolute(fx, fy)
                .size(fw, fh)
                .pixels(&pixels)
        };
        elements.push(elem);
    }

    elements
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;

    #[test]
    fn indexed_f8_and_f16_recolor_on_palette_epoch_change_and_clear_on_unmap() {
        let mut h = crate::terminal::HeadlessTerminal::new(40, 10);
        // 2x1 `f=8` indexed image using ANSI color index 1 (Red) and index 2 (Green).
        let b64 = base64::engine::general_purpose::STANDARD.encode([1u8, 2u8]);
        h.feed(format!("\x1b_Gq=2,a=T,i=55,f=8,s=2,v=1,c=2,r=1;{b64}\x1b\\").as_bytes());

        let state = h.render_state();
        let img = state.kitty_images.get(&55).expect("expected image 55");

        let mut cache = KittyTextureCache::default();
        let pal1 = TerminalPalette::boxxy_dark();
        let (w, h_px, px1) = cache.get_or_upload(img, &pal1, None, 1).unwrap();
        assert_eq!((w, h_px), (2, 1));
        assert_eq!(cache.len(), 1);
        let rgba1 = px1.rgba();
        assert_eq!(rgba1.len(), 8);
        assert_eq!(rgba1[3], 255);

        // Changing palette & bumping epoch re-colors indexed pixels.
        let mut pal2 = pal1.clone();
        pal2.ansi[1] = rune::Color::srgb_u8(10, 20, 250);
        let (_, _, px2) = cache.get_or_upload(img, &pal2, None, 2).unwrap();
        let rgba2 = px2.rgba();
        assert_ne!(rgba1[0..3], rgba2[0..3]);

        // Unmap clears GPU textures immediately.
        cache.clear();
        assert!(cache.is_empty());
    }
}
