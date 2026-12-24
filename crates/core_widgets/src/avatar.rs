//! [`EditableAvatar`] (`52pt` circular user avatar with protruding pencil-edit & hover `×`
//! remove badges) and [`AvatarCropDialog`] (pan/zoom square cropper backed by `boxxy-assets`
//! [`AvatarSource`] and `rune::Pixels`, with off-thread save to `<config_dir>/user/AVATAR.png`).

#![forbid(unsafe_code)]

use std::path::PathBuf;

use boxxy_assets::AssetError;
use boxxy_assets::image::{AvatarOutput, AvatarSource, RegionCrop, crop_avatar_source};
use boxxy_assets::user::{get_user_avatar_path, get_user_dir};
use boxxy_themes::{boxxy_tokens, type_scale};
use rune::{Anim, Color, El, Pixels, TextStyle, col, el, row, text};
use rune_kit::Kit;

use crate::tactile::{PillCtaButton, TactileButton, TactileTone};

/// Standard [`EditableAvatar`] diameter in logical points (`52 pt`).
pub const EDITABLE_AVATAR_SIZE: f32 = 52.0;

/// Circular `52pt` user avatar with protruding bottom-right pencil-edit badge and optional
/// top-right `×` remove badge.
pub struct EditableAvatar {
    key: String,
    pixels: Option<Pixels>,
    initials: String,
    accent: Option<Color>,
    has_avatar: bool,
    size: f32,
}

impl EditableAvatar {
    #[must_use]
    pub fn new(key: impl Into<String>, initials: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            pixels: None,
            initials: initials.into(),
            accent: None,
            has_avatar: false,
            size: EDITABLE_AVATAR_SIZE,
        }
    }

    #[must_use]
    pub fn pixels(mut self, pixels: Option<Pixels>) -> Self {
        self.has_avatar = pixels.is_some();
        self.pixels = pixels;
        self
    }

    #[must_use]
    pub const fn accent(mut self, color: Color) -> Self {
        self.accent = Some(color);
        self
    }

    #[must_use]
    pub const fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    /// Builds the [`EditableAvatar`] element with separate edit and remove click callbacks.
    #[must_use]
    pub fn build<S: 'static>(
        self,
        kit: &Kit,
        on_edit: impl Fn(&mut S) + 'static,
        on_remove: impl Fn(&mut S) + 'static,
    ) -> El {
        let tok = boxxy_tokens(kit);
        let fill_color = self.accent.unwrap_or(tok.accent);
        let radius = self.size * 0.5;

        let circle = if let Some(ref px) = self.pixels {
            el().key(format!("{}-img", self.key))
                .size(self.size, self.size)
                .radius(radius)
                .clip_rounded(radius)
                .border(tok.border_width, tok.ink_border)
                .box_shadow(tok.shadow_control)
                .pixels(px)
        } else {
            el().key(format!("{}-monogram", self.key))
                .size(self.size, self.size)
                .center()
                .radius(radius)
                .fill(fill_color)
                .border(tok.border_width, tok.ink_border)
                .box_shadow(tok.shadow_control)
                .child(
                    text(self.initials.as_str())
                        .font(TextStyle::new(self.size * 0.36, 700.0))
                        .color(tok.accent_fg),
                )
        };

        let edit_badge = el()
            .key(format!("{}-edit", self.key))
            .role("button")
            .label("Edit avatar")
            .focusable(true)
            .size(22.0, 22.0)
            .center()
            .radius(11.0)
            .fill(tok.window_bg)
            .hover_fill(tok.accent)
            .border(tok.border_width, tok.ink_border)
            .box_shadow(tok.shadow_control)
            .hover_motion(Anim::INSTANT, Anim::INSTANT)
            .on_press(on_edit)
            .child(boxxy_gpa::icon_el("boxxy-pencil", 12.0, tok.window_fg));

        let mut badges = col().gap(6.0).items_center();
        if self.has_avatar {
            let remove_badge = el()
                .key(format!("{}-remove", self.key))
                .role("button")
                .label("Remove avatar")
                .focusable(true)
                .size(20.0, 20.0)
                .center()
                .radius(10.0)
                .fill(tok.window_bg)
                .hover_fill(tok.destructive_bg)
                .border(tok.border_width, tok.ink_border)
                .hover_motion(Anim::INSTANT, Anim::INSTANT)
                .on_press(on_remove)
                .child(boxxy_gpa::icon_el(
                    "boxxy-cross-small-symbolic",
                    11.0,
                    tok.window_fg,
                ));
            badges = badges.child(remove_badge);
        }
        badges = badges.child(edit_badge);

        row()
            .key(self.key)
            .items_center()
            .gap(6.0)
            .child(circle)
            .child(badges)
    }
}

/// Interactive pan/zoom square cropper state wrapping [`AvatarSource`].
#[derive(Clone)]
pub struct AvatarCropState {
    pub source: Option<AvatarSource>,
    /// Normalized horizontal pan offset in `[-1.0, 1.0]`.
    pub pan_x: f32,
    /// Normalized vertical pan offset in `[-1.0, 1.0]`.
    pub pan_y: f32,
    /// Zoom factor in `[1.0, 4.0]`.
    pub zoom: f32,
    /// Cached preview [`Pixels`] rendered from the current `(pan_x, pan_y, zoom)`.
    pub preview_pixels: Option<Pixels>,
}

impl std::fmt::Debug for AvatarCropState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AvatarCropState")
            .field("has_source", &self.source.is_some())
            .field("pan_x", &self.pan_x)
            .field("pan_y", &self.pan_y)
            .field("zoom", &self.zoom)
            .finish_non_exhaustive()
    }
}

impl Default for AvatarCropState {
    fn default() -> Self {
        Self {
            source: None,
            pan_x: 0.0,
            pan_y: 0.0,
            zoom: 1.0,
            preview_pixels: None,
        }
    }
}

impl AvatarCropState {
    /// Initializes crop state from a decoded [`AvatarSource`] and generates the initial preview.
    #[must_use]
    pub fn from_source(source: AvatarSource) -> Self {
        let mut s = Self {
            source: Some(source),
            pan_x: 0.0,
            pan_y: 0.0,
            zoom: 1.0,
            preview_pixels: None,
        };
        s.refresh_preview();
        s
    }

    pub fn set_zoom(&mut self, zoom: f32) {
        self.zoom = zoom.clamp(1.0, 4.0);
        self.refresh_preview();
    }

    pub fn pan_by(&mut self, dx: f32, dy: f32) {
        self.pan_x = (self.pan_x + dx).clamp(-1.0, 1.0);
        self.pan_y = (self.pan_y + dy).clamp(-1.0, 1.0);
        self.refresh_preview();
    }

    pub fn reset(&mut self) {
        self.pan_x = 0.0;
        self.pan_y = 0.0;
        self.zoom = 1.0;
        self.refresh_preview();
    }

    /// Computes the exact pixel [`RegionCrop`] for the current pan & zoom settings.
    #[must_use]
    pub fn current_crop(&self) -> Option<RegionCrop> {
        let src = self.source.as_ref()?;
        let w = src.width().max(1);
        let h = src.height().max(1);
        let base_side = w.min(h) as f32;
        let side = (base_side / self.zoom.clamp(1.0, 4.0))
            .round()
            .clamp(16.0, base_side) as u32;
        let max_x = w.saturating_sub(side);
        let max_y = h.saturating_sub(side);
        let norm_x = f32::midpoint(self.pan_x.clamp(-1.0, 1.0), 1.0);
        let norm_y = f32::midpoint(self.pan_y.clamp(-1.0, 1.0), 1.0);
        let x = ((max_x as f32) * norm_x).round() as u32;
        let y = ((max_y as f32) * norm_y).round() as u32;
        Some(RegionCrop::new(x, y, side, side))
    }

    /// Re-renders the square crop preview directly from [`AvatarSource`] into [`Pixels`].
    pub fn refresh_preview(&mut self) {
        let Some(ref src) = self.source else {
            self.preview_pixels = None;
            return;
        };
        let Some(crop) = self.current_crop() else {
            return;
        };
        let img = src.rgba();
        let src_w = src.width().max(1);
        let preview_side: u32 = 160;
        let mut rgba = vec![0u8; (preview_side * preview_side * 4) as usize];
        for py in 0..preview_side {
            let sy =
                (crop.y + (py * crop.height) / preview_side).min(src.height().saturating_sub(1));
            for px in 0..preview_side {
                let sx =
                    (crop.x + (px * crop.width) / preview_side).min(src.width().saturating_sub(1));
                let src_idx = ((sy * src_w + sx) * 4) as usize;
                let dst = ((py * preview_side + px) * 4) as usize;
                if src_idx + 4 <= img.len() {
                    rgba[dst..dst + 4].copy_from_slice(&img[src_idx..src_idx + 4]);
                }
            }
        }
        self.preview_pixels = Some(Pixels::from_rgba(preview_side, preview_side, rgba));
    }

    /// Crops and encodes the `256×256` PNG avatar synchronously (intended for worker threads).
    ///
    /// # Errors
    /// Returns [`AssetError`] if no source is loaded or encoding fails.
    pub fn crop_to_png(&self) -> Result<AvatarOutput, AssetError> {
        let src = self
            .source
            .as_ref()
            .ok_or_else(|| AssetError::ImageEncode("no avatar source loaded".to_string()))?;
        let crop = self
            .current_crop()
            .unwrap_or_else(|| RegionCrop::center_square(src.width(), src.height()));
        crop_avatar_source(src, crop)
    }

    /// Crops and writes the resulting `256×256` PNG atomically to `<config_dir>/user/AVATAR.png`
    /// on a Tokio blocking worker thread.
    pub fn save_to_user_avatar_async(
        &self,
        on_done: impl FnOnce(Result<PathBuf, String>) + Send + 'static,
    ) {
        let state = self.clone();
        boxxy_sys_utils::runtime().spawn_blocking(move || {
            let res = save_avatar_blocking(&state);
            on_done(res);
        });
    }
}

fn save_avatar_blocking(state: &AvatarCropState) -> Result<PathBuf, String> {
    let output = state.crop_to_png().map_err(|e| e.to_string())?;
    let user_dir = get_user_dir();
    std::fs::create_dir_all(&user_dir).map_err(|e| e.to_string())?;
    let dest = get_user_avatar_path();
    let tmp = dest.with_extension("png.tmp");
    std::fs::write(&tmp, &output.png_bytes).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &dest).map_err(|e| e.to_string())?;
    Ok(dest)
}

/// Neo-brutalist modal dialog for interactive square avatar cropping.
pub struct AvatarCropDialog<'a> {
    key: String,
    state: &'a AvatarCropState,
}

impl<'a> AvatarCropDialog<'a> {
    #[must_use]
    pub fn new(key: impl Into<String>, state: &'a AvatarCropState) -> Self {
        Self {
            key: key.into(),
            state,
        }
    }

    #[must_use]
    pub fn build<S: 'static>(
        self,
        kit: &Kit,
        on_zoom_out: impl Fn(&mut S) + 'static,
        on_zoom_in: impl Fn(&mut S) + 'static,
        on_cancel: impl Fn(&mut S) + 'static,
        on_save: impl Fn(&mut S) + 'static,
    ) -> El {
        let tok = boxxy_tokens(kit);
        let preview_size = 180.0;

        let preview = if let Some(ref px) = self.state.preview_pixels {
            el().key(format!("{}-preview", self.key))
                .size(preview_size, preview_size)
                .radius(preview_size * 0.5)
                .clip_rounded(preview_size * 0.5)
                .border(tok.border_width, tok.ink_border)
                .box_shadow(tok.shadow_card)
                .pixels(px)
        } else {
            el().key(format!("{}-empty", self.key))
                .size(preview_size, preview_size)
                .center()
                .radius(preview_size * 0.5)
                .fill(tok.card_bg)
                .border(tok.border_width, tok.ink_border)
                .child(
                    text("Choose an image")
                        .font(type_scale::BODY)
                        .color(tok.card_fg.alpha(0.7)),
                )
        };

        let zoom_controls = row()
            .items_center()
            .gap(10.0)
            .child(
                TactileButton::new(format!("{}-zoom-out", self.key), "−")
                    .compact_btn()
                    .build(kit)
                    .on_press(on_zoom_out),
            )
            .child(
                text(format!("{:.0}%", self.state.zoom * 100.0))
                    .font(type_scale::CAPTION)
                    .color(tok.popover_fg),
            )
            .child(
                TactileButton::new(format!("{}-zoom-in", self.key), "+")
                    .compact_btn()
                    .build(kit)
                    .on_press(on_zoom_in),
            );

        let footer = row()
            .w_full()
            .items_center()
            .justify_between()
            .gap(10.0)
            .child(
                PillCtaButton::new(format!("{}-cancel", self.key), "Cancel")
                    .tone(TactileTone::Default)
                    .build(kit)
                    .on_press(on_cancel),
            )
            .child(
                PillCtaButton::new(format!("{}-save", self.key), "Save Avatar")
                    .tone(TactileTone::Suggested)
                    .disabled(self.state.source.is_none())
                    .build(kit)
                    .on_press(on_save),
            );

        col()
            .key(self.key)
            .w(320.0)
            .px(18.0)
            .py(16.0)
            .gap(14.0)
            .items_center()
            .radius(kit.radius.xl)
            .fill(tok.popover_bg)
            .border(tok.border_width, tok.ink_border)
            .box_shadow(tok.shadow_popover)
            .child(
                text("Crop Avatar")
                    .font(type_scale::HEADING)
                    .color(tok.popover_fg),
            )
            .child(preview)
            .child(zoom_controls)
            .child(footer)
    }
}
