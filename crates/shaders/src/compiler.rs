use crate::controls::{ControlGlslType, ParsedControls, parse_shader_controls};
use crate::error::{ShaderDiagnostic, ShaderError};
use crate::introspection::{ShaderCapabilities, inspect_module};
use crate::metadata::{ShaderMetadata, parse_shader_metadata};
use crate::types::{GlTarget, MAX_SHADER_SOURCE_BYTES};
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write as _;

/// Logical texture unit bindings expected by the GPU pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
#[repr(u32)]
pub enum SamplerSlot {
    Channel0 = 0,
    Channel1 = 1,
    Channel2 = 2,
    Channel3 = 3,
    PreviousFrame = 4,
}

impl SamplerSlot {
    #[must_use]
    pub const fn unit(self) -> i32 {
        self as i32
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

/// Exact uniform block and sampler identifiers in a compiled GLSL fragment shader.
#[derive(Debug, Clone, Default)]
pub struct CompiledStageBindings {
    pub globals_block: Option<String>,
    pub boxxy_ext_block: Option<String>,
    pub user_controls_block: Option<String>,
    pub samplers: BTreeMap<SamplerSlot, Vec<String>>,
}

/// Target-specific fragment + vertex GLSL pair ready for `glCompileShader`.
#[derive(Debug, Clone)]
pub struct TargetGlsl {
    pub vertex_glsl: String,
    pub fragment_glsl: String,
    pub bindings: CompiledStageBindings,
    pub used_driver_fallback: bool,
}

/// Fully parsed, validated, introspected, and transpiled shader artifact.
#[derive(Debug, Clone)]
pub struct CompiledShader {
    pub id: String,
    pub source_sha256: [u8; 32],
    pub metadata: ShaderMetadata,
    pub has_explicit_metadata: bool,
    pub controls: ParsedControls,
    pub capabilities: ShaderCapabilities,
    pub diagnostics: Vec<ShaderDiagnostic>,
    pub desktop_330: TargetGlsl,
    pub embedded_300_es: TargetGlsl,
}

impl CompiledShader {
    #[must_use]
    pub const fn target_glsl(&self, target: GlTarget) -> &TargetGlsl {
        match target {
            GlTarget::Desktop330 => &self.desktop_330,
            GlTarget::Embedded300Es => &self.embedded_300_es,
        }
    }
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
    vec4  iBoxxyClawState;";

const COMMON_DEFINES: &str = r"#define CURSORSTYLE_BLOCK        0
#define CURSORSTYLE_BLOCK_HOLLOW 1
#define CURSORSTYLE_BAR          2
#define CURSORSTYLE_UNDERLINE    3
#define CURSORSTYLE_LOCK         4
#define texture2D                texture";

/// Generates the zero-VBO `gl_VertexID` fullscreen triangle vertex shader for `target`.
#[must_use]
pub fn fullscreen_vertex_glsl(target: GlTarget) -> String {
    let header = match target {
        GlTarget::Desktop330 => "#version 330 core\n",
        GlTarget::Embedded300Es => "#version 300 es\nprecision highp float;\n",
    };
    format!(
        "{header}void main() {{\n    vec2 pos = vec2((gl_VertexID == 1) ? 3.0 : -1.0, (gl_VertexID == 2) ? 3.0 : -1.0);\n    gl_Position = vec4(pos, 0.0, 1.0);\n}}\n"
    )
}

/// Compiles, validates, introspects, and transpiles a `.glsl` shader source string.
///
/// Runs a 2-tier compilation pipeline:
/// 1. Primary path: wraps `mainImage` in Vulkan GLSL 450, parses via `naga::front::glsl`,
///    validates via `naga::valid::Validator`, extracts [`ShaderCapabilities`], and emits
///    clean `#version 330 core` and `#version 300 es` GLSL with exact reflection bindings.
/// 2. Permissive fallback (optional via `allow_driver_fallback`): if a legacy Shadertoy
///    shorthand trips `naga`'s strict GLSL 450 parser while basic structure (`mainImage`)
///    is valid, emits direct `#version 330 core` / `#version 300 es` wrappers and records
///    a diagnostic hint.
///
/// # Errors
/// Returns [`ShaderError`] if size limits, metadata, controls, or GLSL validation fail.
pub fn compile_shader_source(
    id: &str,
    source: &str,
    allow_driver_fallback: bool,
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

    match compile_via_naga(&vulkan_source, preamble_lines) {
        Ok((capabilities, desktop_330, embedded_300_es)) => Ok(CompiledShader {
            id: id.to_string(),
            source_sha256: sha256,
            metadata,
            has_explicit_metadata,
            controls,
            capabilities,
            diagnostics: Vec::new(),
            desktop_330,
            embedded_300_es,
        }),
        Err(naga_err) => {
            if allow_driver_fallback && looks_like_shadertoy_main_image(&sanitized_user) {
                let fallback_hint = ShaderDiagnostic::hint(format!(
                    "Using driver GLSL fallback (strict Naga lint reported: {naga_err})"
                ));
                let desktop_330 = build_direct_driver_target(
                    GlTarget::Desktop330,
                    &sanitized_user,
                    &controls,
                    metadata.premultiplied,
                );
                let embedded_300_es = build_direct_driver_target(
                    GlTarget::Embedded300Es,
                    &sanitized_user,
                    &controls,
                    metadata.premultiplied,
                );
                let capabilities = conservative_fallback_capabilities(&sanitized_user);
                return Ok(CompiledShader {
                    id: id.to_string(),
                    source_sha256: sha256,
                    metadata,
                    has_explicit_metadata,
                    controls,
                    capabilities,
                    diagnostics: vec![fallback_hint],
                    desktop_330,
                    embedded_300_es,
                });
            }
            Err(naga_err)
        }
    }
}

/// Replaces hoisted `uniform ...;` lines, strips stray `#version` directives, and
/// normalizes explicit `in` function-parameter qualifiers (which are no-ops in GLSL
/// but unimplemented in `naga::front::glsl`) while preserving exact line numbers.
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

/// Replaces `(in <type>` / `, in <type>` parameter qualifiers with spaces of identical
/// byte length so `naga::front::glsl` parses standard `mainImage(out vec4, in vec2)`
/// signatures while keeping column numbers 100% intact.
fn strip_noop_param_in_qualifier(line: &str) -> String {
    if !line.contains("in ") && !line.contains("in\t") {
        return line.to_string();
    }
    let bytes = line.as_bytes();
    let mut buf = bytes.to_vec();
    let mut i = 0;
    while i + 3 < buf.len() {
        // Stop if we hit a `//` line comment.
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

fn write_user_controls_block(out: &mut String, controls: &ParsedControls, with_vulkan_set: bool) {
    if controls.specs.is_empty() {
        return;
    }
    if with_vulkan_set {
        out.push_str("layout(std140, set = 0, binding = 2) uniform UserControls {\n");
    } else {
        out.push_str("layout(std140) uniform UserControls {\n");
    }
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
    // Default to premultiplied output so alpha<1.0 shaders composite cleanly with GTK4's
    // R8g8b8a8Premultiplied textures and FrostedGlassContainer Wayland blur.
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
    mainImage(col, gl_FragCoord.xy);
    col = clamp(col, vec4(0.0), vec4(1.0));
    col.rgb *= iBrightness;
    if (iFullContent > 0.5) {{
        col.a *= iOpacity;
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
    pre.push_str("layout(location = 0) out vec4 _boxxyFragColor;\n\n");
    pre.push_str("layout(std140, set = 0, binding = 0) uniform Globals {\n");
    pre.push_str(SHARED_UNIFORM_BODY);
    pre.push_str("\n};\n\n");
    pre.push_str("layout(std140, set = 0, binding = 1) uniform BoxxyExt {\n");
    pre.push_str(BOXXY_EXT_BODY);
    pre.push_str("\n};\n\n");
    write_user_controls_block(&mut pre, controls, true);
    pre.push_str(
        r"
layout(set = 0, binding = 3) uniform texture2D _boxxy_tex_iChannel0;
layout(set = 0, binding = 4) uniform texture2D _boxxy_tex_iChannel1;
layout(set = 0, binding = 5) uniform texture2D _boxxy_tex_iChannel2;
layout(set = 0, binding = 6) uniform texture2D _boxxy_tex_iChannel3;
layout(set = 0, binding = 7) uniform texture2D _boxxy_tex_iPreviousFrame;
layout(set = 0, binding = 8) uniform sampler _boxxy_linear_sampler;
#define iChannel0 sampler2D(_boxxy_tex_iChannel0, _boxxy_linear_sampler)
#define iChannel1 sampler2D(_boxxy_tex_iChannel1, _boxxy_linear_sampler)
#define iChannel2 sampler2D(_boxxy_tex_iChannel2, _boxxy_linear_sampler)
#define iChannel3 sampler2D(_boxxy_tex_iChannel3, _boxxy_linear_sampler)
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

fn build_direct_driver_target(
    target: GlTarget,
    sanitized_user: &str,
    controls: &ParsedControls,
    premultiplied: Option<bool>,
) -> TargetGlsl {
    let mut frag = String::with_capacity(sanitized_user.len() + 2048);
    match target {
        GlTarget::Desktop330 => {
            frag.push_str("#version 330 core\n");
        }
        GlTarget::Embedded300Es => {
            frag.push_str("#version 300 es\nprecision highp float;\nprecision highp int;\n");
        }
    }
    frag.push_str("layout(location = 0) out vec4 _boxxyFragColor;\n\n");
    frag.push_str("layout(std140) uniform Globals {\n");
    frag.push_str(SHARED_UNIFORM_BODY);
    frag.push_str("\n};\n\n");
    frag.push_str("layout(std140) uniform BoxxyExt {\n");
    frag.push_str(BOXXY_EXT_BODY);
    frag.push_str("\n};\n\n");
    write_user_controls_block(&mut frag, controls, false);
    frag.push('\n');
    frag.push_str(COMMON_DEFINES);
    frag.push_str(
        r"
uniform sampler2D iChannel0;
uniform sampler2D iChannel1;
uniform sampler2D iChannel2;
uniform sampler2D iChannel3;
uniform sampler2D iPreviousFrame;
",
    );
    frag.push_str(sanitized_user);
    write_epilogue_main(&mut frag, premultiplied);

    let mut samplers = BTreeMap::new();
    samplers.insert(SamplerSlot::Channel0, vec!["iChannel0".to_string()]);
    samplers.insert(SamplerSlot::Channel1, vec!["iChannel1".to_string()]);
    samplers.insert(SamplerSlot::Channel2, vec!["iChannel2".to_string()]);
    samplers.insert(SamplerSlot::Channel3, vec!["iChannel3".to_string()]);
    samplers.insert(
        SamplerSlot::PreviousFrame,
        vec!["iPreviousFrame".to_string()],
    );

    TargetGlsl {
        vertex_glsl: fullscreen_vertex_glsl(target),
        fragment_glsl: frag,
        bindings: CompiledStageBindings {
            globals_block: Some("Globals".to_string()),
            boxxy_ext_block: Some("BoxxyExt".to_string()),
            user_controls_block: (!controls.specs.is_empty())
                .then(|| "UserControls".to_string()),
            samplers,
        },
        used_driver_fallback: true,
    }
}

fn compile_via_naga(
    vulkan_source: &str,
    preamble_lines: u32,
) -> Result<(ShaderCapabilities, TargetGlsl, TargetGlsl), ShaderError> {
    let mut frontend = naga::front::glsl::Frontend::default();
    let options = naga::front::glsl::Options::from(naga::ShaderStage::Fragment);

    let module = frontend.parse(&options, vulkan_source).map_err(|parse_errs| {
        let mut diags = Vec::with_capacity(parse_errs.errors.len());
        for err in &parse_errs.errors {
            let (line, col) = span_to_user_line_col(vulkan_source, err.meta, preamble_lines);
            diags.push(ShaderDiagnostic::error(err.kind.to_string(), line, col));
        }
        let summary = diags
            .first()
            .map_or_else(|| "unknown GLSL syntax error".to_string(), ToString::to_string);
        ShaderError::GlslParse {
            summary,
            diagnostics: diags,
        }
    })?;

    let mut validator = naga::valid::Validator::new(
        naga::valid::ValidationFlags::all(),
        naga::valid::Capabilities::empty(),
    );
    let info = validator.validate(&module).map_err(|val_err| {
        let span = val_err
            .spans()
            .next()
            .map_or(naga::Span::UNDEFINED, |(s, _)| *s);
        let (line, col) = span_to_user_line_col(vulkan_source, span, preamble_lines);
        let msg = val_err.as_inner().to_string();
        let diag = ShaderDiagnostic::error(msg, line, col);
        let summary = diag.to_string();
        ShaderError::Validation {
            summary,
            diagnostics: vec![diag],
        }
    })?;

    let capabilities = inspect_module(&module);
    let desktop_330 = emit_naga_glsl(&module, &info, GlTarget::Desktop330)?;
    let embedded_300_es = emit_naga_glsl(&module, &info, GlTarget::Embedded300Es)?;

    Ok((capabilities, desktop_330, embedded_300_es))
}

fn emit_naga_glsl(
    module: &naga::Module,
    info: &naga::valid::ModuleInfo,
    target: GlTarget,
) -> Result<TargetGlsl, ShaderError> {
    let version = match target {
        GlTarget::Desktop330 => naga::back::glsl::Version::Desktop(330),
        GlTarget::Embedded300Es => naga::back::glsl::Version::new_gles(300),
    };
    let options = naga::back::glsl::Options {
        version,
        writer_flags: naga::back::glsl::WriterFlags::empty(),
        binding_map: naga::back::glsl::BindingMap::default(),
        zero_initialize_workgroup_memory: false,
    };
    let pipeline_options = naga::back::glsl::PipelineOptions {
        shader_stage: naga::ShaderStage::Fragment,
        entry_point: "main".to_string(),
        multiview: None,
    };

    let mut fragment_glsl = String::with_capacity(4096);
    let mut writer = naga::back::glsl::Writer::new(
        &mut fragment_glsl,
        module,
        info,
        &options,
        &pipeline_options,
        naga::proc::BoundsCheckPolicies::default(),
    )
    .map_err(|e| ShaderError::Codegen(e.to_string()))?;

    let reflection = writer
        .write()
        .map_err(|e| ShaderError::Codegen(e.to_string()))?;

    let mut bindings = CompiledStageBindings::default();
    for (gv_handle, emitted_block_name) in reflection.uniforms {
        let ty_name = module.types[module.global_variables[gv_handle].ty]
            .name
            .as_deref();
        match ty_name {
            Some("Globals") => bindings.globals_block = Some(emitted_block_name),
            Some("BoxxyExt") => bindings.boxxy_ext_block = Some(emitted_block_name),
            Some("UserControls") => bindings.user_controls_block = Some(emitted_block_name),
            _ => {}
        }
    }

    for (glsl_sampler_name, mapping) in reflection.texture_mapping {
        if let Some(orig_name) = module.global_variables[mapping.texture].name.as_deref()
            && let Some(slot) = SamplerSlot::from_glsl_name(orig_name)
        {
            bindings
                .samplers
                .entry(slot)
                .or_default()
                .push(glsl_sampler_name);
        }
    }
    for names in bindings.samplers.values_mut() {
        names.sort();
    }

    Ok(TargetGlsl {
        vertex_glsl: fullscreen_vertex_glsl(target),
        fragment_glsl,
        bindings,
        used_driver_fallback: false,
    })
}

fn span_to_user_line_col(
    combined_source: &str,
    span: naga::Span,
    preamble_lines: u32,
) -> (Option<u32>, Option<u32>) {
    let loc = span.location(combined_source);
    if loc.line_number == 0 {
        return (None, None);
    }
    if loc.line_number <= preamble_lines {
        return (Some(1), Some(loc.line_position));
    }
    let user_line = loc.line_number - preamble_lines;
    (Some(user_line), Some(loc.line_position))
}

fn looks_like_shadertoy_main_image(source: &str) -> bool {
    source.contains("mainImage")
}

fn conservative_fallback_capabilities(source: &str) -> ShaderCapabilities {
    ShaderCapabilities {
        uses_continuous_time: source.contains("iTime")
            || source.contains("iFrame")
            || source.contains("iDate"),
        uses_cursor: source.contains("Cursor"),
        uses_cursor_time: source.contains("iTimeCursorChange"),
        uses_keypress_time: source.contains("iTimeKeyPress"),
        uses_focus_time: source.contains("iTimeFocus"),
        uses_command_state: source.contains("iCommand"),
        uses_mouse: source.contains("iMouse"),
        uses_palette: source.contains("iPalette"),
        uses_boxxy_theme: source.contains("iBoxxy"),
        samples_channel: [
            source.contains("iChannel0"),
            source.contains("iChannel1"),
            source.contains("iChannel2"),
            source.contains("iChannel3"),
        ],
        uses_previous_frame: source.contains("iPreviousFrame"),
    }
}
