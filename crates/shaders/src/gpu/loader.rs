use crate::error::ShaderError;
use crate::types::GlTarget;
use gtk4::gdk;
use gtk4::prelude::*;
use std::ffi::{CStr, CString, c_char, c_void};
use std::sync::OnceLock;

type GetProcAddressFn = unsafe extern "C" fn(*const c_char) -> *const c_void;

struct GlSymbolLoader {
    epoxy_handle: usize,
    gl_handle: usize,
    egl_get_proc: Option<GetProcAddressFn>,
    glx_get_proc: Option<GetProcAddressFn>,
}

impl GlSymbolLoader {
    fn init() -> Self {
        // SAFETY: Opening already-resident shared libraries (`RTLD_LAZY | RTLD_LOCAL`) with
        // static NUL-terminated SONAMEs is safe on POSIX/Linux; `libgtk-4.so.1` already links
        // `libepoxy.so.0` in-process.
        unsafe {
            let flags = libc::RTLD_LAZY | libc::RTLD_LOCAL;
            let open = |soname: &[u8]| -> *mut c_void {
                libc::dlopen(soname.as_ptr().cast::<c_char>(), flags)
            };

            let epoxy = open(b"libepoxy.so.0\0");
            let egl = open(b"libEGL.so.1\0");
            let glx = open(b"libGLX.so.0\0");
            let gl = {
                let h = open(b"libGL.so.1\0");
                if h.is_null() {
                    open(b"libGLESv2.so.2\0")
                } else {
                    h
                }
            };

            let egl_get_proc = if egl.is_null() {
                None
            } else {
                let sym = libc::dlsym(egl, c"eglGetProcAddress".as_ptr());
                (!sym.is_null()).then(|| std::mem::transmute::<*mut c_void, GetProcAddressFn>(sym))
            };

            let glx_source = if glx.is_null() { gl } else { glx };
            let glx_get_proc = if glx_source.is_null() {
                None
            } else {
                let sym = libc::dlsym(glx_source, c"glXGetProcAddressARB".as_ptr());
                (!sym.is_null()).then(|| std::mem::transmute::<*mut c_void, GetProcAddressFn>(sym))
            };

            Self {
                epoxy_handle: epoxy as usize,
                gl_handle: gl as usize,
                egl_get_proc,
                glx_get_proc,
            }
        }
    }

    fn load(&self, name: &CStr) -> *const c_void {
        // SAFETY: `name` is a valid NUL-terminated C string supplied by `glow`.
        unsafe {
            if let Some(egl_fn) = self.egl_get_proc {
                let p = egl_fn(name.as_ptr());
                if !p.is_null() {
                    return p;
                }
            }
            if self.epoxy_handle != 0 {
                // `libepoxy` exports `epoxy_<glFunc>` trampolines and standard `gl*` symbols.
                let sym = libc::dlsym(self.epoxy_handle as *mut c_void, name.as_ptr());
                if !sym.is_null() {
                    return sym;
                }
                if let Ok(s) = name.to_str()
                    && let Some(stripped) = s.strip_prefix("gl")
                    && let Ok(epoxy_name) = CString::new(format!("epoxy_gl{stripped}"))
                {
                    let ep_sym =
                        libc::dlsym(self.epoxy_handle as *mut c_void, epoxy_name.as_ptr());
                    if !ep_sym.is_null() {
                        return ep_sym;
                    }
                }
            }
            if let Some(glx_fn) = self.glx_get_proc {
                let p = glx_fn(name.as_ptr());
                if !p.is_null() {
                    return p;
                }
            }
            if self.gl_handle != 0 {
                let sym = libc::dlsym(self.gl_handle as *mut c_void, name.as_ptr());
                if !sym.is_null() {
                    return sym;
                }
            }
            let global = libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr());
            if !global.is_null() {
                return global;
            }
            std::ptr::null()
        }
    }
}

fn global_loader() -> &'static GlSymbolLoader {
    static LOADER: OnceLock<GlSymbolLoader> = OnceLock::new();
    LOADER.get_or_init(GlSymbolLoader::init)
}

/// Realizes a `gdk::GLContext` for `surface`, makes it current, and constructs a `glow::Context`.
///
/// # Errors
/// Returns [`ShaderError::GpuCompile`] if the surface cannot realize an OpenGL 3.3+ or GLES 3.0+ context.
pub fn create_gl_context_for_surface(
    surface: &gdk::Surface,
) -> Result<(gdk::GLContext, glow::Context, GlTarget, i32), ShaderError> {
    let gl_ctx = surface
        .create_gl_context()
        .map_err(|e| ShaderError::GpuCompile(format!("create_gl_context failed: {e}")))?;
    gl_ctx
        .realize()
        .map_err(|e| ShaderError::GpuCompile(format!("GLContext::realize failed: {e}")))?;
    gl_ctx.make_current();

    let api = gl_ctx.api();
    let target = if api.contains(gdk::GLAPI::GLES) {
        GlTarget::Embedded300Es
    } else {
        GlTarget::Desktop330
    };

    let loader = global_loader();
    // SAFETY: `gl_ctx.make_current()` succeeded on the calling GTK main thread immediately above.
    let gl = unsafe { glow::Context::from_loader_function_cstr(|name| loader.load(name)) };
    let max_tex_size = {
        use glow::HasContext as _;
        // SAFETY: `gl_ctx` is current.
        unsafe { gl.get_parameter_i32(glow::MAX_TEXTURE_SIZE) }.clamp(256, 16_384)
    };

    Ok((gl_ctx, gl, target, max_tex_size))
}
