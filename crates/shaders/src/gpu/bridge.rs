use glow::HasContext as _;
use gtk4::prelude::*;
use gtk4::{gdk, graphene, gsk};

/// Captures a terminal `gsk::RenderNode` at physical `HiDPI` resolution into a bottom-up
/// OpenGL `GL_RGBA8` texture (`iChannel0`), deduplicating strictly by `capture_token`.
///
/// On stationary terminal frames (e.g. 120 Hz shader animation while idle), `capture`
/// returns the resident GPU texture in $O(1)$ with zero GSK rendering or uploads.
pub struct TerminalTextureBridge {
    renderer: Option<gsk::GLRenderer>,
    renderer_failed: bool,
    texture: Option<glow::NativeTexture>,
    width: i32,
    height: i32,
    last_token: Option<u64>,
    flipped_staging: Vec<u8>,
}

impl Default for TerminalTextureBridge {
    fn default() -> Self {
        Self::new()
    }
}

impl TerminalTextureBridge {
    #[must_use]
    pub const fn new() -> Self {
        Self {
            renderer: None,
            renderer_failed: false,
            texture: None,
            width: 0,
            height: 0,
            last_token: None,
            flipped_staging: Vec::new(),
        }
    }

    /// Returns `true` if a valid GPU texture is already cached for `(capture_token, phys_w, phys_h)`.
    #[must_use]
    pub fn is_up_to_date(&self, capture_token: u64, phys_w: i32, phys_h: i32) -> bool {
        self.texture.is_some()
            && self.width == phys_w
            && self.height == phys_h
            && self.last_token == Some(capture_token)
    }

    #[must_use]
    pub const fn cached_texture(&self) -> Option<glow::NativeTexture> {
        self.texture
    }

    /// Rasterizes `logical_node` at `dpi_scale` into `(phys_w, phys_h)` and uploads it into
    /// the cached `GL_RGBA8` texture, restoring `gl_ctx` as current before returning.
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub fn capture_node(
        &mut self,
        display: &gdk::Display,
        gl_ctx: &gdk::GLContext,
        gl: &glow::Context,
        logical_node: &gsk::RenderNode,
        dpi_scale: f64,
        phys_w: i32,
        phys_h: i32,
        capture_token: u64,
    ) -> Option<glow::NativeTexture> {
        if phys_w <= 0 || phys_h <= 0 || self.renderer_failed {
            return None;
        }
        if self.is_up_to_date(capture_token, phys_w, phys_h) {
            return self.texture;
        }

        if self.renderer.is_none() {
            let r = gsk::GLRenderer::new();
            if let Err(e) = r.realize_for_display(display) {
                log::warn!("Shader bridge: GLRenderer::realize_for_display failed: {e}");
                self.renderer_failed = true;
                gl_ctx.make_current();
                return None;
            }
            self.renderer = Some(r);
        }
        let renderer = self.renderer.as_ref()?;

        let scaled_snap = gtk4::Snapshot::new();
        let s = dpi_scale as f32;
        if (s - 1.0).abs() > 1e-4 {
            scaled_snap.scale(s, s);
        }
        scaled_snap.append_node(logical_node);
        let Some(scaled_node) = scaled_snap.to_node() else {
            gl_ctx.make_current();
            return None;
        };

        let viewport = graphene::Rect::new(0.0, 0.0, phys_w as f32, phys_h as f32);
        let gdk_tex = renderer.render_texture(&scaled_node, Some(&viewport));

        let row_bytes = (phys_w as usize) * 4;
        let total_bytes = row_bytes * (phys_h as usize);
        if self.flipped_staging.len() != total_bytes {
            self.flipped_staging.resize(total_bytes, 0);
        }

        let mut downloader = gdk::TextureDownloader::new(&gdk_tex);
        downloader.set_format(gdk::MemoryFormat::R8g8b8a8Premultiplied);
        let (bytes, stride) = downloader.download_bytes();
        let src_slice: &[u8] = bytes.as_ref();

        // Convert top-down GSK pixel rows (honoring `stride`) into tight bottom-up OpenGL
        // texture rows so `texture(iChannel0, fragCoord / iResolution.xy)` samples upright.
        for (y, dst_row) in self.flipped_staging.chunks_exact_mut(row_bytes).enumerate() {
            let src_y = (phys_h as usize) - 1 - y;
            let src_off = src_y * stride;
            if let Some(src_row) = src_slice.get(src_off..src_off + row_bytes) {
                dst_row.copy_from_slice(src_row);
            }
        }

        // `renderer.render_texture` switches current GLContext internally; restore ours first.
        gl_ctx.make_current();

        // SAFETY: `gl_ctx` is current on the calling GTK main thread.
        unsafe {
            if self.texture.is_none() || self.width != phys_w || self.height != phys_h {
                if let Some(old) = self.texture.take() {
                    gl.delete_texture(old);
                }
                let tex = gl.create_texture().ok()?;
                gl.bind_texture(glow::TEXTURE_2D, Some(tex));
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
                gl.tex_parameter_i32(
                    glow::TEXTURE_2D,
                    glow::TEXTURE_WRAP_S,
                    glow::CLAMP_TO_EDGE as i32,
                );
                gl.tex_parameter_i32(
                    glow::TEXTURE_2D,
                    glow::TEXTURE_WRAP_T,
                    glow::CLAMP_TO_EDGE as i32,
                );
                gl.tex_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    glow::RGBA8 as i32,
                    phys_w,
                    phys_h,
                    0,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(Some(&self.flipped_staging)),
                );
                gl.bind_texture(glow::TEXTURE_2D, None);
                self.texture = Some(tex);
                self.width = phys_w;
                self.height = phys_h;
            } else if let Some(tex) = self.texture {
                gl.bind_texture(glow::TEXTURE_2D, Some(tex));
                gl.pixel_store_i32(glow::UNPACK_ALIGNMENT, 4);
                gl.tex_sub_image_2d(
                    glow::TEXTURE_2D,
                    0,
                    0,
                    0,
                    phys_w,
                    phys_h,
                    glow::RGBA,
                    glow::UNSIGNED_BYTE,
                    glow::PixelUnpackData::Slice(Some(&self.flipped_staging)),
                );
                gl.bind_texture(glow::TEXTURE_2D, None);
            }
        }

        self.last_token = Some(capture_token);
        self.texture
    }

    pub fn trim_for_unmap(&mut self, gl: &glow::Context) {
        if let Some(tex) = self.texture.take() {
            // SAFETY: `gl` is current.
            unsafe { gl.delete_texture(tex) };
        }
        self.last_token = None;
        self.flipped_staging = Vec::new();
    }

    pub fn destroy(&mut self, gl: &glow::Context) {
        self.trim_for_unmap(gl);
        if let Some(renderer) = self.renderer.take() {
            renderer.unrealize();
        }
    }
}
