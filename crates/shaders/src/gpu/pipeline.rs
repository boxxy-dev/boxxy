use crate::compiler::{CompiledShader, SamplerSlot};
use crate::error::{ShaderDiagnostic, ShaderError};
use crate::types::GlTarget;
use crate::uniforms::{BoxxyExtUbo, GlobalsUbo, USER_CONTROLS_UBO_BYTES, UserControlsUbo};
use glow::HasContext as _;
use std::collections::HashMap;

const BINDING_GLOBALS: u32 = 0;
const BINDING_BOXXY_EXT: u32 = 1;
const BINDING_USER_CONTROLS: u32 = 2;

struct CompiledGlProgram {
    source_sha256: [u8; 32],
    program: glow::NativeProgram,
    user_controls_ubo: Option<glow::NativeBuffer>,
    last_controls_bytes: Option<[u8; USER_CONTROLS_UBO_BYTES]>,
}

enum ProgramEntry {
    Ready(Box<CompiledGlProgram>),
    Faulted {
        source_sha256: [u8; 32],
        diagnostic: ShaderDiagnostic,
    },
}

/// Manages OpenGL 3.3 Core / GLES 3.0 shader programs, `std140` UBOs, and fullscreen draws.
pub struct GlShaderPipeline {
    target: GlTarget,
    vao: glow::NativeVertexArray,
    globals_ubo: glow::NativeBuffer,
    boxxy_ext_ubo: glow::NativeBuffer,
    programs: HashMap<String, ProgramEntry>,
}

impl GlShaderPipeline {
    /// Allocates the shared empty VAO and `Globals` / `BoxxyExt` uniform buffers.
    ///
    /// # Errors
    /// Returns [`ShaderError::GpuCompile`] if VAO or UBO allocation fails.
    pub fn new(gl: &glow::Context, target: GlTarget) -> Result<Self, ShaderError> {
        // SAFETY: Valid GL context is current on the calling thread.
        unsafe {
            let vao = gl
                .create_vertex_array()
                .map_err(|e| ShaderError::GpuCompile(format!("create_vertex_array: {e}")))?;

            let globals_ubo = gl
                .create_buffer()
                .map_err(|e| ShaderError::GpuCompile(format!("create_buffer(Globals): {e}")))?;
            gl.bind_buffer(glow::UNIFORM_BUFFER, Some(globals_ubo));
            gl.buffer_data_size(
                glow::UNIFORM_BUFFER,
                std::mem::size_of::<GlobalsUbo>() as i32,
                glow::DYNAMIC_DRAW,
            );
            gl.bind_buffer_base(glow::UNIFORM_BUFFER, BINDING_GLOBALS, Some(globals_ubo));

            let boxxy_ext_ubo = gl
                .create_buffer()
                .map_err(|e| ShaderError::GpuCompile(format!("create_buffer(BoxxyExt): {e}")))?;
            gl.bind_buffer(glow::UNIFORM_BUFFER, Some(boxxy_ext_ubo));
            gl.buffer_data_size(
                glow::UNIFORM_BUFFER,
                std::mem::size_of::<BoxxyExtUbo>() as i32,
                glow::DYNAMIC_DRAW,
            );
            gl.bind_buffer_base(glow::UNIFORM_BUFFER, BINDING_BOXXY_EXT, Some(boxxy_ext_ubo));
            gl.bind_buffer(glow::UNIFORM_BUFFER, None);

            Ok(Self {
                target,
                vao,
                globals_ubo,
                boxxy_ext_ubo,
                programs: HashMap::new(),
            })
        }
    }

    /// Uploads `GlobalsUbo` to GPU memory. When `upload_palette` is `false`, skips the
    /// 4,096-byte `iPalette[256]` span (`304..4400`) and updates only the 400 dynamic bytes.
    pub fn upload_globals(
        &self,
        gl: &glow::Context,
        globals: &GlobalsUbo,
        upload_palette: bool,
    ) {
        let bytes = bytemuck::bytes_of(globals);
        // SAFETY: `gl` is current; `globals_ubo` was allocated with `size_of::<GlobalsUbo>()`.
        unsafe {
            gl.bind_buffer(glow::UNIFORM_BUFFER, Some(self.globals_ubo));
            if upload_palette {
                gl.buffer_sub_data_u8_slice(glow::UNIFORM_BUFFER, 0, bytes);
            } else {
                gl.buffer_sub_data_u8_slice(glow::UNIFORM_BUFFER, 0, &bytes[..304]);
                gl.buffer_sub_data_u8_slice(glow::UNIFORM_BUFFER, 4400, &bytes[4400..]);
            }
            gl.bind_buffer(glow::UNIFORM_BUFFER, None);
        }
    }

    pub fn upload_boxxy_ext(&self, gl: &glow::Context, ext: &BoxxyExtUbo) {
        let bytes = bytemuck::bytes_of(ext);
        // SAFETY: `gl` is current; `boxxy_ext_ubo` has exact size `size_of::<BoxxyExtUbo>()`.
        unsafe {
            gl.bind_buffer(glow::UNIFORM_BUFFER, Some(self.boxxy_ext_ubo));
            gl.buffer_sub_data_u8_slice(glow::UNIFORM_BUFFER, 0, bytes);
            gl.bind_buffer(glow::UNIFORM_BUFFER, None);
        }
    }

    /// Ensures `shader` is compiled and linked on the GPU for `(id, source_sha256)`.
    ///
    /// # Errors
    /// Returns `Err(ShaderDiagnostic)` if driver compilation fails, caching the failure for
    /// that `source_sha256` so subsequent frames skip retries until the file is edited.
    pub fn ensure_program(
        &mut self,
        gl: &glow::Context,
        shader: &CompiledShader,
    ) -> Result<(), ShaderDiagnostic> {
        if let Some(existing) = self.programs.get(&shader.id) {
            match existing {
                ProgramEntry::Ready(p) if p.source_sha256 == shader.source_sha256 => return Ok(()),
                ProgramEntry::Faulted {
                    source_sha256,
                    diagnostic,
                } if *source_sha256 == shader.source_sha256 => {
                    return Err(diagnostic.clone());
                }
                _ => {}
            }
        }

        if let Some(ProgramEntry::Ready(old)) = self.programs.remove(&shader.id) {
            delete_compiled_program(gl, &old);
        }

        match link_gl_program(gl, self.target, shader) {
            Ok(compiled) => {
                self.programs
                    .insert(shader.id.clone(), ProgramEntry::Ready(Box::new(compiled)));
                Ok(())
            }
            Err(diag) => {
                self.programs.insert(
                    shader.id.clone(),
                    ProgramEntry::Faulted {
                        source_sha256: shader.source_sha256,
                        diagnostic: diag.clone(),
                    },
                );
                Err(diag)
            }
        }
    }

    /// Executes a single fullscreen triangle pass into `target_fbo`.
    #[allow(clippy::too_many_arguments)]
    pub fn execute_pass(
        &mut self,
        gl: &glow::Context,
        shader_id: &str,
        target_fbo: glow::NativeFramebuffer,
        phys_w: i32,
        phys_h: i32,
        user_controls: Option<&UserControlsUbo>,
        textures: [glow::NativeTexture; 5],
    ) -> bool {
        let Some(ProgramEntry::Ready(prog)) = self.programs.get_mut(shader_id) else {
            return false;
        };

        // SAFETY: `gl` is current on the calling thread.
        unsafe {
            gl.bind_framebuffer(glow::FRAMEBUFFER, Some(target_fbo));
            gl.viewport(0, 0, phys_w, phys_h);
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::SCISSOR_TEST);
            gl.disable(glow::CULL_FACE);
            gl.disable(glow::BLEND);

            gl.use_program(Some(prog.program));
            gl.bind_buffer_base(glow::UNIFORM_BUFFER, BINDING_GLOBALS, Some(self.globals_ubo));
            gl.bind_buffer_base(
                glow::UNIFORM_BUFFER,
                BINDING_BOXXY_EXT,
                Some(self.boxxy_ext_ubo),
            );

            if let (Some(ubo_buf), Some(ctrl_data)) = (prog.user_controls_ubo, user_controls) {
                let raw = ctrl_data.as_bytes();
                if prog.last_controls_bytes.as_ref() != Some(raw) {
                    gl.bind_buffer(glow::UNIFORM_BUFFER, Some(ubo_buf));
                    gl.buffer_sub_data_u8_slice(glow::UNIFORM_BUFFER, 0, raw);
                    gl.bind_buffer(glow::UNIFORM_BUFFER, None);
                    prog.last_controls_bytes = Some(*raw);
                }
                gl.bind_buffer_base(glow::UNIFORM_BUFFER, BINDING_USER_CONTROLS, Some(ubo_buf));
            }

            for (unit, &tex) in textures.iter().enumerate() {
                gl.active_texture(glow::TEXTURE0 + (unit as u32));
                gl.bind_texture(glow::TEXTURE_2D, Some(tex));
            }
            gl.active_texture(glow::TEXTURE0);

            gl.bind_vertex_array(Some(self.vao));
            gl.draw_arrays(glow::TRIANGLES, 0, 3);
            gl.bind_vertex_array(None);
            gl.use_program(None);
            gl.bind_framebuffer(glow::FRAMEBUFFER, None);
        }

        true
    }

    /// Copies `src_fbo` into `dst_fbo` via hardware `glBlitFramebuffer` (core in GL 3.3 & GLES 3.0)
    /// to populate `iPreviousFrame` history buffers without an extra shader pass.
    pub fn blit_fbo(
        &self,
        gl: &glow::Context,
        src_fbo: glow::NativeFramebuffer,
        dst_fbo: glow::NativeFramebuffer,
        width: i32,
        height: i32,
    ) {
        // SAFETY: `gl` is current; both FBOs are complete `GL_RGBA8` targets of `(width, height)`.
        unsafe {
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, Some(src_fbo));
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, Some(dst_fbo));
            gl.blit_framebuffer(
                0,
                0,
                width,
                height,
                0,
                0,
                width,
                height,
                glow::COLOR_BUFFER_BIT,
                glow::NEAREST,
            );
            gl.bind_framebuffer(glow::READ_FRAMEBUFFER, None);
            gl.bind_framebuffer(glow::DRAW_FRAMEBUFFER, None);
        }
    }

    pub fn invalidate_programs(&mut self, gl: &glow::Context) {
        for (_, entry) in self.programs.drain() {
            if let ProgramEntry::Ready(prog) = entry {
                delete_compiled_program(gl, &prog);
            }
        }
    }

    pub fn destroy(&mut self, gl: &glow::Context) {
        self.invalidate_programs(gl);
        // SAFETY: `gl` is current during `unrealize()` before `GLContext` teardown.
        unsafe {
            gl.delete_buffer(self.globals_ubo);
            gl.delete_buffer(self.boxxy_ext_ubo);
            gl.delete_vertex_array(self.vao);
        }
    }
}

fn link_gl_program(
    gl: &glow::Context,
    target: GlTarget,
    shader: &CompiledShader,
) -> Result<CompiledGlProgram, ShaderDiagnostic> {
    let stage = shader.target_glsl(target);
    // SAFETY: `gl` is current on the calling thread.
    unsafe {
        let vs = compile_single_stage(gl, glow::VERTEX_SHADER, &stage.vertex_glsl)?;
        let fs = match compile_single_stage(gl, glow::FRAGMENT_SHADER, &stage.fragment_glsl) {
            Ok(s) => s,
            Err(diag) => {
                gl.delete_shader(vs);
                return Err(diag);
            }
        };

        let program = match gl.create_program() {
            Ok(p) => p,
            Err(e) => {
                gl.delete_shader(vs);
                gl.delete_shader(fs);
                return Err(ShaderDiagnostic::error(e, None, None));
            }
        };

        gl.attach_shader(program, vs);
        gl.attach_shader(program, fs);
        gl.link_program(program);
        gl.detach_shader(program, vs);
        gl.detach_shader(program, fs);
        gl.delete_shader(vs);
        gl.delete_shader(fs);

        if !gl.get_program_link_status(program) {
            let log = gl.get_program_info_log(program);
            gl.delete_program(program);
            return Err(ShaderDiagnostic::error(
                format!("GL link failed: {}", log.trim()),
                None,
                None,
            ));
        }

        // Bind std140 UBO blocks by exact reflected block names (`Globals`, `BoxxyExt`, `UserControls`).
        if let Some(ref block_name) = stage.bindings.globals_block
            && let Some(idx) = gl.get_uniform_block_index(program, block_name)
        {
            gl.uniform_block_binding(program, idx, BINDING_GLOBALS);
        }
        if let Some(ref block_name) = stage.bindings.boxxy_ext_block
            && let Some(idx) = gl.get_uniform_block_index(program, block_name)
        {
            gl.uniform_block_binding(program, idx, BINDING_BOXXY_EXT);
        }

        let user_controls_ubo = stage
            .bindings
            .user_controls_block
            .as_ref()
            .and_then(|block_name| {
                if let Some(idx) = gl.get_uniform_block_index(program, block_name) {
                    gl.uniform_block_binding(program, idx, BINDING_USER_CONTROLS);
                }
                gl.create_buffer().ok().inspect(|&buf| {
                    gl.bind_buffer(glow::UNIFORM_BUFFER, Some(buf));
                    gl.buffer_data_size(
                        glow::UNIFORM_BUFFER,
                        USER_CONTROLS_UBO_BYTES as i32,
                        glow::DYNAMIC_DRAW,
                    );
                    gl.bind_buffer(glow::UNIFORM_BUFFER, None);
                })
            });

        // Bind sampler uniforms (`iChannel0..3`, `iPreviousFrame`) to texture units `0..4`.
        gl.use_program(Some(program));
        for (&slot, var_names) in &stage.bindings.samplers {
            let unit = slot.unit();
            for var_name in var_names {
                if let Some(loc) = gl.get_uniform_location(program, var_name) {
                    gl.uniform_1_i32(Some(&loc), unit);
                }
            }
        }
        // Fallback probe for direct driver-compiled shaders if reflection didn't list a slot.
        if stage.used_driver_fallback {
            for (name, slot) in [
                ("iChannel0", SamplerSlot::Channel0),
                ("iChannel1", SamplerSlot::Channel1),
                ("iChannel2", SamplerSlot::Channel2),
                ("iChannel3", SamplerSlot::Channel3),
                ("iPreviousFrame", SamplerSlot::PreviousFrame),
            ] {
                if let Some(loc) = gl.get_uniform_location(program, name) {
                    gl.uniform_1_i32(Some(&loc), slot.unit());
                }
            }
        }
        gl.use_program(None);

        Ok(CompiledGlProgram {
            source_sha256: shader.source_sha256,
            program,
            user_controls_ubo,
            last_controls_bytes: None,
        })
    }
}

unsafe fn compile_single_stage(
    gl: &glow::Context,
    stage_ty: u32,
    source: &str,
) -> Result<glow::NativeShader, ShaderDiagnostic> {
    unsafe {
        let sh = gl
            .create_shader(stage_ty)
            .map_err(|e| ShaderDiagnostic::error(e, None, None))?;
        gl.shader_source(sh, source);
        gl.compile_shader(sh);
        if !gl.get_shader_compile_status(sh) {
            let log = gl.get_shader_info_log(sh);
            gl.delete_shader(sh);
            return Err(ShaderDiagnostic::error(log.trim().to_string(), None, None));
        }
        Ok(sh)
    }
}

fn delete_compiled_program(gl: &glow::Context, prog: &CompiledGlProgram) {
    // SAFETY: `gl` is current.
    unsafe {
        if let Some(buf) = prog.user_controls_ubo {
            gl.delete_buffer(buf);
        }
        gl.delete_program(prog.program);
    }
}
