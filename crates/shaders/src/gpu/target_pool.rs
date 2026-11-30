use glow::HasContext as _;
use gtk4::gdk;
use gtk4::prelude::*;
use parking_lot::Mutex;
use std::num::NonZeroU32;
use std::sync::Arc;

/// Maximum retained presentation FBO slots per pool (triple-buffered for async Vulkan/NGL reads).
const MAX_PRESENT_SLOTS: usize = 3;

#[derive(Clone, Copy, Debug)]
pub struct FboTarget {
    pub texture: glow::NativeTexture,
    pub framebuffer: glow::NativeFramebuffer,
    pub width: i32,
    pub height: i32,
}

#[derive(Clone, Copy)]
struct ReturnedSlot {
    tex_id: u32,
    fbo_id: u32,
    width: i32,
    height: i32,
    sync_usize: usize,
}

/// Triple-buffered `GL_RGBA8` FBO pool synchronized via `glFenceSync` + `build_with_release_func`.
///
/// Guarantees zero per-frame texture allocations in steady state and zero `glFinish()` stalls.
pub struct RenderTargetPool {
    width: i32,
    height: i32,
    free_present: Vec<FboTarget>,
    returned: Arc<Mutex<Vec<ReturnedSlot>>>,
    live_textures: Vec<gtk4::glib::WeakRef<gdk::GLTexture>>,
    scratch_chain: [Option<FboTarget>; 2],
    history_pair: [Option<FboTarget>; 2],
    history_write_idx: usize,
    has_valid_history: bool,
}

impl Default for RenderTargetPool {
    fn default() -> Self {
        Self::new()
    }
}

impl RenderTargetPool {
    #[must_use]
    pub fn new() -> Self {
        Self {
            width: 0,
            height: 0,
            free_present: Vec::with_capacity(MAX_PRESENT_SLOTS),
            returned: Arc::new(Mutex::new(Vec::with_capacity(MAX_PRESENT_SLOTS + 2))),
            live_textures: Vec::with_capacity(MAX_PRESENT_SLOTS + 2),
            scratch_chain: [None, None],
            history_pair: [None, None],
            history_write_idx: 0,
            has_valid_history: false,
        }
    }

    /// Drains targets released asynchronously by GTK's render thread and adjusts pool size.
    ///
    /// Must be called on the GTK main thread while `gl` is current.
    pub fn prepare_frame(&mut self, gl: &glow::Context, width: i32, height: i32) {
        self.reclaim_returned(gl);
        self.live_textures.retain(|w| w.upgrade().is_some());

        if self.width != width || self.height != height {
            for target in self.free_present.drain(..) {
                delete_target(gl, target);
            }
            for slot in &mut self.scratch_chain {
                if let Some(t) = slot.take() {
                    delete_target(gl, t);
                }
            }
            for slot in &mut self.history_pair {
                if let Some(t) = slot.take() {
                    delete_target(gl, t);
                }
            }
            self.width = width;
            self.height = height;
            self.has_valid_history = false;
        }
    }

    /// Acquires a presentation FBO target for the final pass of a frame.
    pub fn acquire_present_target(&mut self, gl: &glow::Context) -> Option<FboTarget> {
        self.reclaim_returned(gl);
        if let Some(existing) = self.free_present.pop() {
            return Some(existing);
        }
        create_fbo_target(gl, self.width, self.height)
    }

    /// Acquires intermediate ping-pong scratch target `index` (`0` or `1`) for multi-pass chains.
    pub fn acquire_scratch_target(
        &mut self,
        gl: &glow::Context,
        index: usize,
    ) -> Option<FboTarget> {
        let idx = index & 1;
        if self.scratch_chain[idx].is_none() {
            self.scratch_chain[idx] = create_fbo_target(gl, self.width, self.height);
        }
        self.scratch_chain[idx]
    }

    /// Returns the previous frame's output texture (if valid) and the history write target
    /// for shaders reading `iPreviousFrame`.
    pub fn ensure_history_targets(
        &mut self,
        gl: &glow::Context,
    ) -> (Option<glow::NativeTexture>, Option<FboTarget>) {
        for slot in &mut self.history_pair {
            if slot.is_none() {
                *slot = create_fbo_target(gl, self.width, self.height);
            }
        }
        let read_idx = 1 - (self.history_write_idx & 1);
        let write_idx = self.history_write_idx & 1;
        let prev_tex = if self.has_valid_history {
            self.history_pair[read_idx].map(|t| t.texture)
        } else {
            None
        };
        (prev_tex, self.history_pair[write_idx])
    }

    pub const fn advance_history(&mut self) {
        self.history_write_idx = 1 - (self.history_write_idx & 1);
        self.has_valid_history = true;
    }

    /// Wraps a rendered [`FboTarget`] into a `gdk::Texture` with a GPU fence sync and
    /// thread-safe return callback.
    #[must_use]
    pub fn wrap_for_presentation(
        &mut self,
        gl: &glow::Context,
        gl_ctx: &gdk::GLContext,
        target: FboTarget,
    ) -> gdk::Texture {
        // SAFETY: `gl_ctx` is current on the main thread; `fence_sync` + `flush` synchronize
        // GPU commands without blocking the CPU (`glFinish` is never called).
        let sync_ptr: Option<*const libc::c_void> = unsafe {
            let fence = gl.fence_sync(glow::SYNC_GPU_COMMANDS_COMPLETE, 0).ok();
            gl.flush();
            fence.map(|f| f.0.cast_const().cast::<libc::c_void>())
        };

        let sync_usize = sync_ptr.map_or(0usize, |p| p as usize);
        let returned = Arc::clone(&self.returned);
        let tex_id = target.texture.0.get();
        let fbo_id = target.framebuffer.0.get();
        let (w, h) = (target.width, target.height);

        let builder = gdk::GLTextureBuilder::new()
            .set_context(Some(gl_ctx))
            .set_id(tex_id)
            .set_width(w)
            .set_height(h)
            .set_format(gdk::MemoryFormat::R8g8b8a8Premultiplied)
            .set_sync(sync_ptr);

        // SAFETY: `tex_id` is a valid RGBA8 2D texture in `gl_ctx` with dimensions `(w, h)`
        // and `sync_ptr` is a freshly created `GLsync` fence flushed above.
        let tex = unsafe {
            builder.build_with_release_func(move || {
                returned.lock().push(ReturnedSlot {
                    tex_id,
                    fbo_id,
                    width: w,
                    height: h,
                    sync_usize,
                });
            })
        };

        if let Ok(gl_tex) = tex.clone().downcast::<gdk::GLTexture>() {
            let weak = gtk4::glib::WeakRef::new();
            weak.set(Some(&gl_tex));
            self.live_textures.push(weak);
        }

        tex
    }

    /// Releases cached GPU targets when a terminal tab is unmapped to save background VRAM.
    pub fn trim_for_unmap(&mut self, gl: &glow::Context) {
        self.reclaim_returned(gl);
        for t in self.free_present.drain(..) {
            delete_target(gl, t);
        }
        for slot in &mut self.scratch_chain {
            if let Some(t) = slot.take() {
                delete_target(gl, t);
            }
        }
        for slot in &mut self.history_pair {
            if let Some(t) = slot.take() {
                delete_target(gl, t);
            }
        }
        self.has_valid_history = false;
    }

    /// Deterministically releases all outstanding `GdkGLTexture`s and deletes all GL objects
    /// before `GLContext` teardown in `WidgetImpl::unrealize()`.
    pub fn destroy(&mut self, gl: &glow::Context) {
        for weak in self.live_textures.drain(..) {
            if let Some(gl_tex) = weak.upgrade() {
                gl_tex.release();
            }
        }
        self.trim_for_unmap(gl);
    }

    fn reclaim_returned(&mut self, gl: &glow::Context) {
        let mut guard = self.returned.lock();
        if guard.is_empty() {
            return;
        }
        for slot in guard.drain(..) {
            if slot.sync_usize != 0 {
                // SAFETY: `gl` is current on the main thread; `sync_usize` came from `fence_sync`.
                unsafe {
                    gl.delete_sync(glow::NativeFence(
                        slot.sync_usize as *const std::ffi::c_void as _,
                    ));
                }
            }
            let (Some(tex_nz), Some(fbo_nz)) =
                (NonZeroU32::new(slot.tex_id), NonZeroU32::new(slot.fbo_id))
            else {
                continue;
            };
            let target = FboTarget {
                texture: glow::NativeTexture(tex_nz),
                framebuffer: glow::NativeFramebuffer(fbo_nz),
                width: slot.width,
                height: slot.height,
            };
            if slot.width == self.width
                && slot.height == self.height
                && self.free_present.len() < MAX_PRESENT_SLOTS
            {
                self.free_present.push(target);
            } else {
                delete_target(gl, target);
            }
        }
    }
}

pub fn create_fbo_target(gl: &glow::Context, width: i32, height: i32) -> Option<FboTarget> {
    if width <= 0 || height <= 0 {
        return None;
    }
    // SAFETY: Valid GL context is current on the calling thread.
    unsafe {
        let texture = gl.create_texture().ok()?;
        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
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
            width,
            height,
            0,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            glow::PixelUnpackData::Slice(None),
        );

        let framebuffer = gl.create_framebuffer().ok()?;
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
        gl.framebuffer_texture_2d(
            glow::FRAMEBUFFER,
            glow::COLOR_ATTACHMENT0,
            glow::TEXTURE_2D,
            Some(texture),
            0,
        );
        let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
        gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        gl.bind_texture(glow::TEXTURE_2D, None);

        if status != glow::FRAMEBUFFER_COMPLETE {
            gl.delete_framebuffer(framebuffer);
            gl.delete_texture(texture);
            return None;
        }

        Some(FboTarget {
            texture,
            framebuffer,
            width,
            height,
        })
    }
}

fn delete_target(gl: &glow::Context, target: FboTarget) {
    // SAFETY: `gl` is current on the calling thread.
    unsafe {
        gl.delete_framebuffer(target.framebuffer);
        gl.delete_texture(target.texture);
    }
}
