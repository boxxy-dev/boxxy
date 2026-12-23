//! GLSL 450 -> Naga -> WGSL compiler for Ghostty & Shadertoy terminal shaders.
//!
//! Parses user/bundled `mainImage(out vec4 fragColor, in vec2 fragCoord)` shaders
//! with `naga::front::glsl`, validates via `naga::valid::Validator`, extracts
//! [`ShaderCapabilities`] via AST introspection, and emits WebGPU-ready WGSL
//! (`@group(0) @binding(0..9)`) targeting `rune-gpu` (`wgpu`).

use crate::controls::{ControlGlslType, ParsedControls, parse_shader_controls};
use crate::error::{ShaderDiagnostic, ShaderError};
use crate::introspection::{ShaderCapabilities, inspect_module};
use crate::metadata::{ShaderMetadata, parse_shader_metadata};
use crate::noise::GeneratedNoiseTexture;
use crate::types::MAX_SHADER_SOURCE_BYTES;
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;
use std::sync::Arc;

/// Logical texture binding slots in `@group(0)` matching `build_vulkan_450_wrapper`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u32)]
pub enum SamplerSlot {
    Channel0 = 3,
    Channel1 = 4,
    Channel2 = 5,
    Channel3 = 6,
    PreviousFrame = 7,
}

impl SamplerSlot {
    #[must_use]
    pub const fn binding(self) -> u32 {
        self as u32
    }

    #[must_use]
    pub fn from_glsl_name(name: &str) -> Option<Self> {
        match name {
            "iChannel0" | "_boxxy_tex_iChannel0" => Some(Self::Channel0),
            "iChannel1" | "_boxxy_tex_iChannel1" => Some(Self::Channel1),
            "iChannel2" | "_boxxy_tex_iChannel2" => Some(Self::Channel2),
            "iChannel3" | "_boxxy_tex_iChannel3" => Some(Self::Channel3),
            "iPreviousFrame" | "_boxxy_tex_iPreviousFrame" => Some(Self::PreviousFrame),
            _ => None,
        }
    }
}

/// Exact uniform block and texture bindings discovered in the compiled WGSL shader.
#[derive(Debug, Clone, Default)]
pub struct CompiledStageBindings {
    pub has_globals: bool,
    pub has_boxxy_ext: bool,
    pub has_user_controls: bool,
    pub samplers: BTreeMap<SamplerSlot, String>,
    pub has_linear_sampler: bool,
}

/// Fully parsed, validated, introspected, and WGSL-transpiled shader artifact.
#[derive(Debug, Clone)]
pub struct CompiledShader {
    pub id: String,
    pub source_sha256: [u8; 32],
    pub metadata: ShaderMetadata,
    pub has_explicit_metadata: bool,
    pub controls: ParsedControls,
    pub capabilities: ShaderCapabilities,
    pub diagnostics: Vec<ShaderDiagnostic>,
    pub vertex_wgsl: String,
    pub fragment_wgsl: String,
    pub bindings: CompiledStageBindings,
    /// Pictures for `iChannel0..3`, which `load_and_compile_shader` fills in.
    pub channels: [Option<Arc<GeneratedNoiseTexture>>; 4],
}

const SHARED_UNIFORM_BODY: &str = r"    vec3  iResolution;
    float iTime;
    float iTimeDelta;
    float iFrameRate;
    int   iFrame;
    vec4  iChannelTime[4];
    vec4  iChannelResolution[4];
    vec4  iMouse;
    vec4  iDate;
    float iSampleRate;
    vec4  iCurrentCursor;
    vec4  iPreviousCursor;
    vec4  iCurrentCursorColor;
    vec4  iPreviousCursorColor;
    int   iCurrentCursorStyle;
    int   iPreviousCursorStyle;
    int   iCursorVisible;
    float iTimeCursorChange;
    float iTimeFocus;
    int   iFocus;
    vec4  iPalette[256];
    vec4  iBackgroundColor;
    vec4  iForegroundColor;
    vec4  iCursorColor;
    vec4  iCursorText;
    vec4  iSelectionForegroundColor;
    vec4  iSelectionBackgroundColor;";

const BOXXY_EXT_BODY: &str = r"    float iOpacity;
    float iTextOpacity;
    float iBrightness;
    float iFullContent;
    float iTimeKeyPress;
    float iCursorTrailDuration;
    float iCursorGlowRadius;
    float iCursorGlowIntensity;
    vec4  iCursorShaderColor;
    vec4  iCommand;
    vec4  iProgress;
    vec4  iScroll;
    vec4  iReadability;
    vec4  iBoxxyAccentColor;
    vec4  iBoxxySecondaryColor;
    vec4  iBoxxyHighlightColor;
    vec4  iBoxxyCharacterColor;
    vec4  iBoxxyClawState;
    vec4  _boxxyScreenRect;";

const COMMON_DEFINES: &str = r"#define CURSORSTYLE_BLOCK        0
#define CURSORSTYLE_BLOCK_HOLLOW 1
#define CURSORSTYLE_BAR          2
#define CURSORSTYLE_UNDERLINE    3
#define CURSORSTYLE_LOCK         4
#define texture2D                texture";

/// Generates the zero-VBO `@builtin(vertex_index)` fullscreen triangle vertex WGSL.
///
/// Emits `@location(0) local_uv: vec2<f32>` spanning `[0.0, 1.0]` across the active
/// viewport (`y = 0` at top, matching `wgpu` textures and `EffectSite::backdrop`).
#[must_use]
pub fn fullscreen_vertex_wgsl() -> String {
    r"struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) local_uv: vec2<f32>,
}

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VsOut {
    let x = select(-1.0, 3.0, idx == 1u);
    let y = select(-1.0, 3.0, idx == 2u);
    var out: VsOut;
    out.pos = vec4<f32>(x, y, 0.0, 1.0);
    // NDC (-1, 1) -> top-left UV (0, 0); NDC (1, -1) -> bottom-right UV (1, 1)
    out.local_uv = vec2<f32>(x * 0.5 + 0.5, 0.5 - y * 0.5);
    return out;
}
"
    .to_string()
}

/// Compiles, validates, introspects, and transpiles a `.glsl` shader source string to WGSL.
///
/// # Errors
/// Returns [`ShaderError`] if size limits, metadata, controls, or GLSL/WGSL validation fail.
pub fn compile_shader_source(
    id: &str,
    source: &str,
    _allow_driver_fallback: bool,
) -> Result<CompiledShader, ShaderError> {
    if source.len() > MAX_SHADER_SOURCE_BYTES {
        return Err(ShaderError::SourceTooLarge {
            actual: source.len(),
            max: MAX_SHADER_SOURCE_BYTES,
        });
    }

    let sha256: [u8; 32] = {
        use sha2::Digest as _;
        sha2::Sha256::digest(source.as_bytes()).into()
    };

    let stem = id.strip_suffix(".glsl").unwrap_or(id);
    let (metadata, has_explicit_metadata) = parse_shader_metadata(source, stem)?;
    let controls = parse_shader_controls(source, &metadata.defaults.uniforms)?;

    let sanitized_user = sanitize_user_source(source, &controls.hoisted_uniform_lines);
    let (vulkan_source, preamble_lines) =
        build_vulkan_450_wrapper(&sanitized_user, &controls, metadata.premultiplied);

    let (capabilities, fragment_wgsl, bindings) =
        compile_via_naga_wgsl(&vulkan_source, preamble_lines)?;

    Ok(CompiledShader {
        id: id.to_string(),
        source_sha256: sha256,
        metadata,
        has_explicit_metadata,
        controls,
        capabilities,
        diagnostics: Vec::new(),
        vertex_wgsl: fullscreen_vertex_wgsl(),
        fragment_wgsl,
        bindings,
        channels: Default::default(),
    })
}

/// Replaces hoisted `uniform ...;` lines, strips stray `#version` directives, and
/// normalizes explicit `in` function-parameter qualifiers while preserving exact line numbers.
#[must_use]
pub(crate) fn sanitize_user_source(source: &str, hoisted_lines: &[u32]) -> String {
    let hoisted: HashSet<u32> = hoisted_lines.iter().copied().collect();
    let mut out = String::with_capacity(source.len() + 64);
    for (idx, line) in source.lines().enumerate() {
        let line_no = (idx + 1) as u32;
        if hoisted.contains(&line_no) {
            out.push_str("// [boxxy hoisted control uniform]\n");
        } else if line.trim_start().starts_with("#version") {
            out.push_str("// [boxxy stripped user #version]\n");
        } else {
            out.push_str(&strip_noop_param_in_qualifier(line));
            out.push('\n');
        }
    }
    out
}

fn strip_noop_param_in_qualifier(line: &str) -> String {
    if !line.contains("in ") && !line.contains("in\t") {
        return line.to_string();
    }
    let bytes = line.as_bytes();
    let mut buf = bytes.to_vec();
    let mut i = 0;
    while i + 3 < buf.len() {
        if buf[i] == b'/' && buf[i + 1] == b'/' {
            break;
        }
        if buf[i] == b'(' || buf[i] == b',' {
            let mut j = i + 1;
            while j < buf.len() && (buf[j] == b' ' || buf[j] == b'\t') {
                j += 1;
            }
            if j + 3 <= buf.len()
                && buf[j] == b'i'
                && buf[j + 1] == b'n'
                && (buf[j + 2] == b' ' || buf[j + 2] == b'\t')
            {
                buf[j] = b' ';
                buf[j + 1] = b' ';
                i = j + 2;
                continue;
            }
        }
        i += 1;
    }
    String::from_utf8(buf).unwrap_or_else(|_| line.to_string())
}

fn write_user_controls_block(out: &mut String, controls: &ParsedControls) {
    if controls.specs.is_empty() {
        return;
    }
    out.push_str("layout(std140, set = 0, binding = 2) uniform UserControls {\n");
    for spec in &controls.specs {
        let ty = spec.glsl_type.ubo_member_glsl_type();
        if spec.glsl_type == ControlGlslType::Bool {
            let _ = writeln!(out, "    {ty} _boxxy_u_{};", spec.name);
        } else {
            let _ = writeln!(out, "    {ty} {};", spec.name);
        }
    }
    out.push_str("    vec4 _boxxy_ctrl_sentinel;\n};\n");
    for spec in &controls.specs {
        if spec.glsl_type == ControlGlslType::Bool {
            let _ = writeln!(out, "#define {} (_boxxy_u_{} != 0)", spec.name, spec.name);
        }
    }
}

fn write_epilogue_main(out: &mut String, premultiplied_override: Option<bool>) {
    let premul_stmt = if premultiplied_override == Some(true) {
        "    // Shader already outputs premultiplied RGBA.\n"
    } else {
        "    col.rgb *= col.a;\n"
    };

    let _ = write!(
        out,
        r"
void main() {{
    vec4 col = vec4(0.0);
    vec2 localFrag = vec2(_boxxyLocalUv.x, 1.0 - _boxxyLocalUv.y) * iResolution.xy;
    mainImage(col, localFrag);
    col = clamp(col, vec4(0.0), vec4(1.0));
    col.rgb *= iBrightness;
    if (iFullContent > 0.5) {{
        // The copied picture is premultiplied, so its translucent parts stay as they are.
        _boxxyFragColor = vec4(col.rgb, max(iOpacity, max(col.r, max(col.g, col.b))));
        return;
    }}
{premul_stmt}    _boxxyFragColor = col;
}}
"
    );
}

#[must_use]
pub(crate) fn build_vulkan_450_wrapper(
    sanitized_user: &str,
    controls: &ParsedControls,
    premultiplied: Option<bool>,
) -> (String, u32) {
    let mut pre = String::with_capacity(2048);
    pre.push_str("#version 450 core\n\n");
    pre.push_str("layout(location = 0) in vec2 _boxxyLocalUv;\n");
    pre.push_str("layout(location = 0) out vec4 _boxxyFragColor;\n\n");
    pre.push_str("layout(std140, set = 0, binding = 0) uniform Globals {\n");
    pre.push_str(SHARED_UNIFORM_BODY);
    pre.push_str("\n};\n\n");
    pre.push_str("layout(std140, set = 0, binding = 1) uniform BoxxyExt {\n");
    pre.push_str(BOXXY_EXT_BODY);
    pre.push_str("\n};\n\n");
    write_user_controls_block(&mut pre, controls);
    pre.push_str(
        r"
layout(set = 0, binding = 3) uniform texture2D _boxxy_tex_iChannel0;
layout(set = 0, binding = 4) uniform texture2D _boxxy_tex_iChannel1;
layout(set = 0, binding = 5) uniform texture2D _boxxy_tex_iChannel2;
layout(set = 0, binding = 6) uniform texture2D _boxxy_tex_iChannel3;
layout(set = 0, binding = 7) uniform texture2D _boxxy_tex_iPreviousFrame;
layout(set = 0, binding = 8) uniform sampler _boxxy_linear_sampler;
layout(set = 0, binding = 9) uniform sampler _boxxy_repeat_sampler;
#define iChannel0 sampler2D(_boxxy_tex_iChannel0, _boxxy_linear_sampler)
#define iChannel1 sampler2D(_boxxy_tex_iChannel1, _boxxy_repeat_sampler)
#define iChannel2 sampler2D(_boxxy_tex_iChannel2, _boxxy_repeat_sampler)
#define iChannel3 sampler2D(_boxxy_tex_iChannel3, _boxxy_repeat_sampler)
#define iPreviousFrame sampler2D(_boxxy_tex_iPreviousFrame, _boxxy_linear_sampler)
",
    );
    pre.push_str(COMMON_DEFINES);
    pre.push('\n');

    let preamble_lines = pre.bytes().filter(|&b| b == b'\n').count() as u32;
    let mut full = pre;
    full.push_str(sanitized_user);
    write_epilogue_main(&mut full, premultiplied);
    (full, preamble_lines)
}

fn compile_via_naga_wgsl(
    vulkan_source: &str,
    preamble_lines: u32,
) -> Result<(ShaderCapabilities, String, CompiledStageBindings), ShaderError> {
    let mut frontend = naga::front::glsl::Frontend::default();
    let options = naga::front::glsl::Options::from(naga::ShaderStage::Fragment);
    let module = frontend
        .parse(&options, vulkan_source)
        .map_err(|parse_errs| {
            let diagnostics: Vec<ShaderDiagnostic> = parse_errs
                .errors
                .iter()
                .map(|err| {
                    let loc = err.meta.location(vulkan_source);
                    let user_line = loc.line_number.saturating_sub(preamble_lines).max(1);
                    ShaderDiagnostic::error(
                        format!("{}", err.kind),
                        Some(user_line),
                        Some(loc.line_position),
                    )
                })
                .collect();
            let summary = diagnostics
                .first()
                .map(ToString::to_string)
                .unwrap_or_else(|| "GLSL parse error".to_string());
            ShaderError::GlslParse {
                summary,
                diagnostics,
            }
        })?;

    let capabilities = inspect_module(&module);

    let mut validator = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::default(),
    );
    let module_info = validator.validate(&module).map_err(|err| {
        let summary = err.emit_to_string(vulkan_source);
        let diag = ShaderDiagnostic::error(summary.clone(), None, None);
        ShaderError::Validation {
            summary,
            diagnostics: vec![diag],
        }
    })?;

    let mut bindings = CompiledStageBindings::default();
    for (_, gv) in module.global_variables.iter() {
        let Some(ref rb) = gv.binding else {
            continue;
        };
        if rb.group != 0 {
            continue;
        }
        match rb.binding {
            0 => bindings.has_globals = true,
            1 => bindings.has_boxxy_ext = true,
            2 => bindings.has_user_controls = true,
            3 => {
                bindings
                    .samplers
                    .insert(SamplerSlot::Channel0, gv.name.clone().unwrap_or_default());
            }
            4 => {
                bindings
                    .samplers
                    .insert(SamplerSlot::Channel1, gv.name.clone().unwrap_or_default());
            }
            5 => {
                bindings
                    .samplers
                    .insert(SamplerSlot::Channel2, gv.name.clone().unwrap_or_default());
            }
            6 => {
                bindings
                    .samplers
                    .insert(SamplerSlot::Channel3, gv.name.clone().unwrap_or_default());
            }
            7 => {
                bindings.samplers.insert(
                    SamplerSlot::PreviousFrame,
                    gv.name.clone().unwrap_or_default(),
                );
            }
            8 => bindings.has_linear_sampler = true,
            _ => {}
        }
    }

    let wgsl = naga::back::wgsl::write_string(
        &module,
        &module_info,
        naga::back::wgsl::WriterFlags::empty(),
    )
    .map_err(|e| ShaderError::Codegen(format!("WGSL emit error: {e}")))?;

    Ok((capabilities, flip_screen_samples(&wgsl), bindings))
}

/// Shaders count rows from the bottom, as in Ghostty and Shadertoy, and GPU textures from the top.
/// So the coordinates of the terminal picture and the previous frame are turned upside down here.
/// The terminal is also only a part of its texture, which has the whole window.
fn flip_screen_samples(wgsl: &str) -> String {
    let mut out = String::with_capacity(wgsl.len() + 512);
    let mut rest = wgsl;
    while let Some(at) = ["textureSample", "textureLoad"]
        .iter()
        .filter_map(|name| rest.find(name))
        .min()
    {
        let is_load = rest[at..].starts_with("textureLoad");
        let Some(open) = rest[at..].find('(').map(|i| at + i + 1) else {
            break;
        };
        out.push_str(&rest[..open]);
        rest = &rest[open..];
        let mut args = split_call_args(rest);
        let len = args.iter().map(|a| a.len() + 1).sum::<usize>() - 1;
        let texture = args[0].trim().to_string();
        let place = if texture.starts_with("_boxxy_tex_iChannel0") {
            Some("_boxxy_screen")
        } else if texture.starts_with("_boxxy_tex_iPreviousFrame") {
            Some("_boxxy_flip")
        } else {
            None
        };
        let coords = if is_load { 1 } else { 2 };
        if let Some(place) = place
            && args.len() > coords
        {
            let suffix = if is_load { "_texel" } else { "" };
            args[coords] = format!(
                " {place}{suffix}({}, textureDimensions({texture}))",
                args[coords].trim()
            )
            .into();
        }
        out.push_str(&args.join(","));
        rest = &rest[len..];
    }
    out.push_str(rest);
    // naga picks the name of the uniform block.
    let ext = wgsl
        .split_once(": BoxxyExt;")
        .and_then(|(before, _)| before.rsplit(' ').next())
        .unwrap_or("global_1");
    let _ = write!(
        out,
        r"
fn _boxxy_flip(uv: vec2<f32>, size: vec2<u32>) -> vec2<f32> {{
    return vec2<f32>(uv.x, 1.0 - uv.y);
}}

fn _boxxy_flip_texel(at: vec2<i32>, size: vec2<u32>) -> vec2<i32> {{
    return vec2<i32>(at.x, i32(size.y) - 1 - at.y);
}}

fn _boxxy_screen(uv: vec2<f32>, size: vec2<u32>) -> vec2<f32> {{
    if ({ext}.iFullContent < 0.5) {{
        return uv;
    }}
    let pane = {ext}._boxxyScreenRect;
    let at = vec2<f32>(uv.x, 1.0 - uv.y) * pane.zw;
    return (pane.xy + clamp(at, vec2<f32>(0.5), pane.zw - 0.5)) / vec2<f32>(size);
}}

fn _boxxy_screen_texel(at: vec2<i32>, size: vec2<u32>) -> vec2<i32> {{
    if ({ext}.iFullContent < 0.5) {{
        return at;
    }}
    let pane = vec4<i32>({ext}._boxxyScreenRect);
    return pane.xy + clamp(vec2<i32>(at.x, pane.w - 1 - at.y), vec2<i32>(0), pane.zw - 1);
}}
"
    );
    out
}

/// The arguments of a call, given everything after its opening parenthesis.
fn split_call_args(after_open: &str) -> Vec<std::borrow::Cow<'_, str>> {
    let (mut args, mut depth, mut start) = (Vec::new(), 0usize, 0);
    for (i, ch) in after_open.char_indices() {
        match ch {
            '(' | '[' => depth += 1,
            ')' if depth == 0 => {
                args.push(after_open[start..i].into());
                return args;
            }
            ')' | ']' => depth -= 1,
            ',' if depth == 0 => {
                args.push(after_open[start..i].into());
                start = i + 1;
            }
            _ => {}
        }
    }
    args.push(after_open[start..].into());
    args
}
