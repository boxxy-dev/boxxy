use crate::catalog::{get_shaders_dir, resolve_safe_shader_file};
use crate::noise::generate_builtin_noise;
use boxxy_assets::image::{ThumbnailSpec, generate_thumbnail};
use glow::HasContext as _;
use std::collections::{HashMap, HashSet};
use tokio::sync::mpsc;

const MAX_CHANNEL_TEXTURE_DIM: u32 = 2048;

#[derive(Clone, Copy, Debug)]
pub struct CachedGlTexture {
    pub texture: glow::NativeTexture,
    pub width: u32,
    pub height: u32,
}

struct DecodedChannelPayload {
    key: String,
    result: Option<(u32, u32, Vec<u8>)>,
}

/// GPU cache for `1×1` fallback, `builtin://noise/*`, and async-decoded user `iChannel` textures.
pub struct ChannelTextureCache {
    empty_tex: Option<CachedGlTexture>,
    entries: HashMap<String, CachedGlTexture>,
    in_flight: HashSet<String>,
    failed: HashSet<String>,
    tx: mpsc::UnboundedSender<DecodedChannelPayload>,
    rx: mpsc::UnboundedReceiver<DecodedChannelPayload>,
}

impl Default for ChannelTextureCache {
    fn default() -> Self {
        Self::new()
    }
}

impl ChannelTextureCache {
    #[must_use]
    pub fn new() -> Self {
        let (tx, rx) = mpsc::unbounded_channel();
        Self {
            empty_tex: None,
            entries: HashMap::new(),
            in_flight: HashSet::new(),
            failed: HashSet::new(),
            tx,
            rx,
        }
    }

    /// Uploads any completed background image decodes; returns `true` if a new texture became ready.
    pub fn poll_uploads(&mut self, gl: &glow::Context) -> bool {
        let mut uploaded_any = false;
        while let Ok(msg) = self.rx.try_recv() {
            self.in_flight.remove(&msg.key);
            if let Some((w, h, rgba)) = msg.result {
                if let Some(tex) = upload_rgba8_texture(gl, w, h, &rgba, true) {
                    if let Some(old) = self.entries.insert(msg.key, tex) {
                        // SAFETY: `gl` is current.
                        unsafe { gl.delete_texture(old.texture) };
                    }
                    uploaded_any = true;
                }
            } else {
                self.failed.insert(msg.key);
            }
        }
        uploaded_any
    }

    /// Returns the `1×1` transparent black fallback texture.
    pub fn fallback(&mut self, gl: &glow::Context) -> Option<CachedGlTexture> {
        if self.empty_tex.is_none() {
            self.empty_tex = upload_rgba8_texture(gl, 1, 1, &[0, 0, 0, 0], false);
        }
        self.empty_tex
    }

    /// Resolves a channel spec (`"builtin://noise/..."` or relative image path).
    ///
    /// Built-in noise generates synchronously on first request; user image files decode
    /// asynchronously on `boxxy_sys_utils::runtime()` and invoke `on_ready` on the GTK thread.
    pub fn get_or_request<F: Fn() + 'static>(
        &mut self,
        gl: &glow::Context,
        spec: &str,
        on_ready: F,
    ) -> Option<CachedGlTexture> {
        if let Some(&cached) = self.entries.get(spec) {
            return Some(cached);
        }
        if self.failed.contains(spec) {
            return self.fallback(gl);
        }

        if spec.starts_with("builtin://noise/") {
            if let Some(noise) = generate_builtin_noise(spec)
                && let Some(tex) =
                    upload_rgba8_texture(gl, noise.width, noise.height, &noise.rgba8, true)
            {
                self.entries.insert(spec.to_string(), tex);
                return Some(tex);
            }
            self.failed.insert(spec.to_string());
            return self.fallback(gl);
        }

        if self.in_flight.insert(spec.to_string()) {
            let key = spec.to_string();
            let tx = self.tx.clone();
            gtk4::glib::spawn_future_local(async move {
                let key_for_task = key.clone();
                let decoded = boxxy_sys_utils::runtime()
                    .spawn_blocking(move || decode_user_channel_image(&key_for_task))
                    .await
                    .ok()
                    .flatten();
                let is_some = decoded.is_some();
                let _ = tx.send(DecodedChannelPayload {
                    key,
                    result: decoded,
                });
                if is_some {
                    on_ready();
                }
            });
        }

        self.fallback(gl)
    }

    pub fn invalidate_all(&mut self, gl: &glow::Context) {
        for (_, entry) in self.entries.drain() {
            // SAFETY: `gl` is current.
            unsafe { gl.delete_texture(entry.texture) };
        }
        self.failed.clear();
    }

    pub fn destroy(&mut self, gl: &glow::Context) {
        self.invalidate_all(gl);
        if let Some(empty) = self.empty_tex.take() {
            // SAFETY: `gl` is current.
            unsafe { gl.delete_texture(empty.texture) };
        }
    }
}

fn decode_user_channel_image(rel_spec: &str) -> Option<(u32, u32, Vec<u8>)> {
    let shaders_dir = get_shaders_dir();
    let path = resolve_safe_shader_file(&shaders_dir, rel_spec).ok()?;
    let bytes = std::fs::read(path).ok()?;
    let thumb = generate_thumbnail(
        &bytes,
        ThumbnailSpec::new(MAX_CHANNEL_TEXTURE_DIM, MAX_CHANNEL_TEXTURE_DIM),
    )
    .ok()?;
    let (w, h) = (thumb.thumb_width, thumb.thumb_height);
    let row_bytes = (w as usize) * 4;
    let mut flipped = vec![0u8; thumb.rgba_bytes.len()];
    for (dst, src) in flipped
        .chunks_exact_mut(row_bytes)
        .zip(thumb.rgba_bytes.chunks_exact(row_bytes).rev())
    {
        dst.copy_from_slice(src);
    }
    Some((w, h, flipped))
}

fn upload_rgba8_texture(
    gl: &glow::Context,
    width: u32,
    height: u32,
    rgba: &[u8],
    repeat: bool,
) -> Option<CachedGlTexture> {
    let wrap = if repeat {
        glow::REPEAT as i32
    } else {
        glow::CLAMP_TO_EDGE as i32
    };
    // SAFETY: `gl` is current on the calling thread.
    unsafe {
        let texture = gl.create_texture().ok()?;
        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
        gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_MIN_FILTER,
            glow::LINEAR as i32,
        );
        gl.tex_parameter_i32(
            glow::TEXTURE_2D,
            glow::TEXTURE_MAG_FILTER,
            glow::LINEAR as i32,
        );
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_S, wrap);
        gl.tex_parameter_i32(glow::TEXTURE_2D, glow::TEXTURE_WRAP_T, wrap);
        gl.tex_image_2d(
            glow::TEXTURE_2D,
            0,
            glow::RGBA8 as i32,
            width as i32,
            height as i32,
            0,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            glow::PixelUnpackData::Slice(Some(rgba)),
        );
        gl.bind_texture(glow::TEXTURE_2D, None);
        Some(CachedGlTexture {
            texture,
            width,
            height,
        })
    }
}
