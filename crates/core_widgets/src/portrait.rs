//! 16:9 Character portrait stages ([`PortraitBanner`], [`SidebarPortraitFrame`]) and a 2-second
//! stat-TTL [`PortraitImageCache`] backed by `boxxy-assets` WebP/PNG decoding and `rune::Pixels`.
//!
//! Strictly observes Rune's zero-I/O-in-`view` invariant: [`PortraitImageCache::get_cached`] reads
//! only in-memory [`Pixels`], while file `stat` and decoding run on background worker threads.

#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use boxxy_themes::{boxxy_tokens, type_scale};
use parking_lot::Mutex;
use rune::{Color, El, ImageCache, Pixels, col, el, text};
use rune_kit::Kit;

/// Standard `16:9` character card portrait stage dimensions (`256 × 144 pt`).
pub const PORTRAIT_BANNER_SIZE: (f32, f32) = (256.0, 144.0);

/// Standard `16:9` Claw sidebar hero portrait dimensions (`240 × 135 pt`).
pub const SIDEBAR_PORTRAIT_SIZE: (f32, f32) = (240.0, 135.0);

/// Stat-check TTL before re-checking mtime/size on disk (`2 seconds`).
pub const PORTRAIT_STAT_TTL: Duration = Duration::from_secs(2);

#[derive(Clone)]
struct CachedEntry {
    pixels: Pixels,
    mtime: Option<SystemTime>,
    len: u64,
    checked_at: Instant,
}

/// Thread-safe, 2-second stat-TTL image cache for character portraits and avatars.
#[derive(Clone, Default)]
pub struct PortraitImageCache {
    inner: Arc<Mutex<HashMap<PathBuf, CachedEntry>>>,
}

impl PortraitImageCache {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Returns cached [`Pixels`] if resident in memory. Performs **zero disk I/O** and is safe
    /// to call directly inside Rune `view`.
    #[must_use]
    pub fn get_cached(&self, path: &Path) -> Option<Pixels> {
        self.inner.lock().get(path).map(|e| e.pixels.clone())
    }

    /// Inserts pre-decoded [`Pixels`] directly into the cache (useful for synthetic test fixtures
    /// and headless scenes).
    pub fn insert_pixels(&self, path: PathBuf, pixels: Pixels) {
        self.inner.lock().insert(
            path,
            CachedEntry {
                pixels,
                mtime: None,
                len: 0,
                checked_at: Instant::now(),
            },
        );
    }

    /// Returns whether `path` is within its 2-second stat TTL and does not need a background check.
    #[must_use]
    pub fn is_fresh(&self, path: &Path) -> bool {
        self.inner
            .lock()
            .get(path)
            .is_some_and(|e| e.checked_at.elapsed() < PORTRAIT_STAT_TTL)
    }

    /// Schedules an off-thread `stat` + `boxxy-assets` WebP/PNG/JPEG decode when `path` is missing
    /// or past its 2-second stat TTL. Invokes `on_ready` only if new pixels were loaded.
    pub fn request_load(&self, path: PathBuf, on_ready: impl FnOnce() + Send + 'static) {
        if self.is_fresh(&path) {
            return;
        }
        let cache = self.clone();
        boxxy_sys_utils::runtime().spawn_blocking(move || {
            if cache.load_or_refresh_blocking(&path) {
                on_ready();
            }
        });
    }

    /// Synchronously stats and decodes `path` on a background/test thread. Returns `true` when
    /// the cached [`Pixels`] changed.
    pub fn load_or_refresh_blocking(&self, path: &Path) -> bool {
        let Ok(meta) = std::fs::metadata(path) else {
            return false;
        };
        let mtime = meta.modified().ok();
        let len = meta.len();

        {
            let mut guard = self.inner.lock();
            if let Some(entry) = guard.get_mut(path)
                && entry.mtime == mtime
                && entry.len == len
            {
                entry.checked_at = Instant::now();
                return false;
            }
        }

        let Ok(bytes) = std::fs::read(path) else {
            return false;
        };
        let Ok(decoded) = boxxy_assets::image::decode_character_asset_rgba(&bytes) else {
            return false;
        };
        let Some(pixels) = mipmapped_pixels(decoded.width, decoded.height, decoded.rgba) else {
            return false;
        };
        self.inner.lock().insert(
            path.to_path_buf(),
            CachedEntry {
                pixels,
                mtime,
                len,
                checked_at: Instant::now(),
            },
        );
        true
    }

    /// Drops one picture, whose file is gone.
    pub fn forget(&self, path: &Path) {
        self.inner.lock().remove(path);
    }

    /// Drops all cached entries (called on idle memory trim).
    pub fn clear(&self) {
        self.inner.lock().clear();
    }
}

/// Builds [`Pixels`] with prefiltered mip levels, blocking the calling worker until they are ready.
///
/// `Pixels::from_rgba` keeps only the full-size level, so a `256 px` avatar drawn at `34 pt` skips
/// most source texels and looks pixelated.
pub(crate) fn mipmapped_pixels(width: u32, height: u32, rgba: Vec<u8>) -> Option<Pixels> {
    const MIP_BUILD_TIMEOUT: Duration = Duration::from_secs(10);

    let (tx, rx) = std::sync::mpsc::channel();
    let builder = ImageCache::new(Arc::new(move || {
        let _ = tx.send(());
    }));
    let pixels = Pixels::new();
    builder.try_rgba_into(&pixels, width, height, rgba).ok()?;
    rx.recv_timeout(MIP_BUILD_TIMEOUT).ok()?;
    Some(pixels)
}

/// `256 × 144` (`16:9`) neo-brutalist character card portrait stage.
pub struct PortraitBanner {
    key: String,
    pixels: Option<Pixels>,
    fallback_title: String,
    accent: Option<Color>,
    badge: Option<String>,
    width: f32,
    height: f32,
}

impl PortraitBanner {
    #[must_use]
    pub fn new(key: impl Into<String>, fallback_title: impl Into<String>) -> Self {
        Self {
            key: key.into(),
            pixels: None,
            fallback_title: fallback_title.into(),
            accent: None,
            badge: None,
            width: PORTRAIT_BANNER_SIZE.0,
            height: PORTRAIT_BANNER_SIZE.1,
        }
    }

    #[must_use]
    pub fn pixels(mut self, pixels: Option<Pixels>) -> Self {
        self.pixels = pixels;
        self
    }

    #[must_use]
    pub const fn accent(mut self, color: Color) -> Self {
        self.accent = Some(color);
        self
    }

    #[must_use]
    pub fn badge(mut self, badge: impl Into<String>) -> Self {
        self.badge = Some(badge.into());
        self
    }

    #[must_use]
    pub const fn size(mut self, width: f32, height: f32) -> Self {
        self.width = width;
        self.height = height;
        self
    }

    #[must_use]
    pub fn build(self, kit: &Kit) -> El {
        let tok = boxxy_tokens(kit);
        let stage_accent = self.accent.unwrap_or(tok.accent);

        let stage = if let Some(ref px) = self.pixels {
            el().w_full().h_full().pixels(px)
        } else {
            col()
                .w_full()
                .h_full()
                .center()
                .gap(6.0)
                .fill(stage_accent.alpha(0.18))
                .child(boxxy_gpa::icon_el("boxxy-boxxyclaw", 34.0, stage_accent))
                .child(
                    text(self.fallback_title.as_str())
                        .shrink()
                        .font(type_scale::CAPTION_HEADING)
                        .color(tok.card_fg),
                )
        };

        let mut frame = el()
            .key(self.key)
            .size(self.width, self.height)
            .radius(kit.radius.md)
            .clip_rounded(kit.radius.md)
            .fill(tok.card_bg)
            .border(tok.border_width, tok.ink_border)
            .box_shadow(tok.shadow_control)
            .child(stage);

        if let Some(ref badge_text) = self.badge {
            frame = frame.child(
                el().px(7.0)
                    .py(2.0)
                    .radius(5.0)
                    .fill(tok.highlight)
                    .border(tok.thin_border, tok.control_border)
                    .child(
                        text(badge_text.as_str())
                            .font(type_scale::em(0.70, 700.0))
                            .color(tok.highlight_fg),
                    ),
            );
        }

        frame
    }
}

/// `240 × 135` (`16:9`) Claw sidebar hero portrait frame.
pub struct SidebarPortraitFrame;

impl SidebarPortraitFrame {
    #[must_use]
    #[allow(clippy::new_ret_no_self)]
    pub fn new(key: impl Into<String>, fallback_title: impl Into<String>) -> PortraitBanner {
        PortraitBanner::new(key, fallback_title)
            .size(SIDEBAR_PORTRAIT_SIZE.0, SIDEBAR_PORTRAIT_SIZE.1)
    }
}
