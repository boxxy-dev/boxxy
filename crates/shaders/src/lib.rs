#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)]

pub mod catalog;
pub mod compiler;
pub mod controls;
pub mod error;
#[cfg(feature = "gtk")]
pub mod gpu;
pub mod introspection;
pub mod metadata;
pub mod noise;
pub mod types;
pub mod uniforms;
pub mod watcher;

pub use catalog::{
    BUNDLED_PREFIX, BUNDLED_SHADERS, BundledShaderEntry, ShaderOrigin, ShaderSummary,
    discover_shader_catalog, discover_shader_catalog_in, ensure_shaders_dir_in, get_shaders_dir,
    load_and_compile_shader, load_and_compile_shader_in, resolve_safe_shader_file,
    summarize_shader_path,
};
pub use compiler::{
    CompiledShader, CompiledStageBindings, SamplerSlot, TargetGlsl, compile_shader_source,
    fullscreen_vertex_glsl,
};
pub use controls::{
    ControlGlslType, ControlKind, MAX_SHADER_CONTROLS, ParsedControls, ShaderControlSpec,
    SliderScale, format_hex_rgba, parse_hex_rgba, parse_shader_controls,
};
pub use error::{DiagnosticSeverity, ShaderDiagnostic, ShaderError};
pub use introspection::{ShaderCapabilities, inspect_module};
pub use metadata::{
    ShaderDefaults, ShaderMetadata, humanize_shader_stem, parse_shader_metadata,
    validate_channel_source,
};
pub use noise::{GeneratedNoiseTexture, generate_builtin_noise, is_supported_builtin_noise};
pub use types::{
    AnimationKind, ClawShaderState, CursorStyleId, GlTarget, MAX_SHADER_SOURCE_BYTES, SafetyBadge,
    ShaderAnimationMode, ShaderCategory, ShaderExecutionMode, ShaderMode,
};
pub use uniforms::{BoxxyExtUbo, GlobalsUbo, USER_CONTROLS_UBO_BYTES, UserControlsUbo};
pub use watcher::{ShaderWatcherGuard, spawn_shader_watcher};

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::mem::offset_of;

    #[test]
    fn all_ten_bundled_shaders_compile_to_desktop_330_and_gles_300() {
        assert_eq!(BUNDLED_SHADERS.len(), 10);
        for bundled in BUNDLED_SHADERS {
            let compiled = compile_shader_source(bundled.id, bundled.source, false)
                .unwrap_or_else(|e| panic!("bundled shader '{}' failed: {e}", bundled.id));
            assert!(
                compiled
                    .desktop_330
                    .fragment_glsl
                    .starts_with("#version 330"),
                "unexpected desktop header for {}",
                bundled.id
            );
            assert!(
                compiled
                    .embedded_300_es
                    .fragment_glsl
                    .starts_with("#version 300 es"),
                "unexpected gles header for {}",
                bundled.id
            );
            assert!(!compiled.desktop_330.used_driver_fallback);
            assert!(!compiled.embedded_300_es.used_driver_fallback);
        }
    }

    #[test]
    fn globals_and_boxxy_ext_std140_layouts_match_naga_struct_offsets_exactly() {
        // Parse a probe shader referencing both uniform blocks and inspect Naga's exact
        // computed `StructMember.offset` values against our Rust `#[repr(C)]` `Pod` structs.
        let src = r"
            // control slider min=0.0 max=2.0 step=0.1
            uniform float uAlpha;
            // control checkbox label=Flag
            uniform bool uFlag;
            // control color
            uniform vec3 uTint;

            void mainImage(out vec4 fragColor, in vec2 fragCoord) {
                vec3 col = iSelectionBackgroundColor.rgb + iBoxxyClawState.xyz + uTint;
                if (uFlag) {
                    col *= uAlpha;
                }
                fragColor = vec4(col, 1.0);
            }
        ";
        let controls =
            parse_shader_controls(src, &std::collections::BTreeMap::new()).unwrap();
        let sanitized = compiler::sanitize_user_source(src, &controls.hoisted_uniform_lines);
        let (vk, _) = compiler::build_vulkan_450_wrapper(&sanitized, &controls, None);

        let mut fe = naga::front::glsl::Frontend::default();
        let module = fe
            .parse(
                &naga::front::glsl::Options::from(naga::ShaderStage::Fragment),
                &vk,
            )
            .expect("probe parse");

        let find_member_offsets = |block_name: &str| -> HashMap<String, u32> {
            for (_, ty) in module.types.iter() {
                if ty.name.as_deref() == Some(block_name)
                    && let naga::TypeInner::Struct { ref members, .. } = ty.inner
                {
                    return members
                        .iter()
                        .filter_map(|m| Some((m.name.clone()?, m.offset)))
                        .collect();
                }
            }
            panic!("missing struct {block_name}");
        };

        let g = find_member_offsets("Globals");
        assert_eq!(g["iResolution"] as usize, offset_of!(GlobalsUbo, i_resolution));
        assert_eq!(g["iTime"] as usize, offset_of!(GlobalsUbo, i_time));
        assert_eq!(g["iFrame"] as usize, offset_of!(GlobalsUbo, i_frame));
        assert_eq!(g["iChannelTime"] as usize, offset_of!(GlobalsUbo, i_channel_time));
        assert_eq!(g["iChannelResolution"] as usize, offset_of!(GlobalsUbo, i_channel_resolution));
        assert_eq!(g["iMouse"] as usize, offset_of!(GlobalsUbo, i_mouse));
        assert_eq!(g["iCurrentCursor"] as usize, offset_of!(GlobalsUbo, i_current_cursor));
        assert_eq!(g["iTimeCursorChange"] as usize, offset_of!(GlobalsUbo, i_time_cursor_change));
        assert_eq!(g["iFocus"] as usize, offset_of!(GlobalsUbo, i_focus));
        assert_eq!(g["iPalette"] as usize, offset_of!(GlobalsUbo, i_palette));
        assert_eq!(g["iBackgroundColor"] as usize, offset_of!(GlobalsUbo, i_background_color));
        assert_eq!(
            g["iSelectionBackgroundColor"] as usize,
            offset_of!(GlobalsUbo, i_selection_background_color)
        );

        let b = find_member_offsets("BoxxyExt");
        assert_eq!(b["iOpacity"] as usize, offset_of!(BoxxyExtUbo, i_opacity));
        assert_eq!(b["iTimeKeyPress"] as usize, offset_of!(BoxxyExtUbo, i_time_key_press));
        assert_eq!(b["iCommand"] as usize, offset_of!(BoxxyExtUbo, i_command));
        assert_eq!(b["iBoxxyAccentColor"] as usize, offset_of!(BoxxyExtUbo, i_boxxy_accent_color));
        assert_eq!(b["iBoxxyClawState"] as usize, offset_of!(BoxxyExtUbo, i_boxxy_claw_state));

        // Verify control byte offsets match std140 rules (float@0, bool->int@4, vec3@16).
        assert_eq!(controls.specs[0].byte_offset, 0);
        assert_eq!(controls.specs[1].byte_offset, 4);
        assert_eq!(controls.specs[2].byte_offset, 16);
    }

    #[test]
    fn ast_introspection_distinguishes_static_event_and_continuous_shaders() {
        let static_shader = compile_shader_source(
            "static_scanline.glsl",
            r"void mainImage(out vec4 fragColor, in vec2 fragCoord) {
                vec2 uv = fragCoord / iResolution.xy;
                vec4 tex = texture(iChannel0, uv);
                fragColor = vec4(tex.rgb * 0.95, tex.a);
            }",
            false,
        )
        .unwrap();
        assert!(!static_shader.capabilities.uses_continuous_time);
        assert!(static_shader.capabilities.samples_channel[0]);
        assert!(!static_shader.capabilities.uses_previous_frame);
        assert_eq!(
            static_shader
                .capabilities
                .effective_animation(&static_shader.metadata),
            AnimationKind::Static
        );
        assert_eq!(
            static_shader.capabilities.effective_mode(
                &static_shader.metadata,
                ShaderExecutionMode::Auto,
                false
            ),
            ShaderMode::FullContent
        );

        let burnin = load_and_compile_shader("bundled:crt_classic").unwrap();
        assert!(burnin.capabilities.uses_previous_frame);
        assert!(burnin.capabilities.samples_channel[0]);

        let cursor = load_and_compile_shader("bundled:cursor_blaze").unwrap();
        assert!(cursor.capabilities.uses_cursor_time);
        assert_eq!(
            cursor.capabilities.effective_animation(&cursor.metadata),
            AnimationKind::OnEvent
        );
    }

    #[test]
    fn ghostty_and_shadertoy_drop_in_shaders_compile_unmodified() {
        let ghostty_shader = r"
            void mainImage(out vec4 fragColor, in vec2 fragCoord) {
                vec2 uv = fragCoord / iResolution.xy;
                vec4 term = texture(iChannel0, uv);
                vec2 center = iCurrentCursor.xy + vec2(iCurrentCursor.z, -iCurrentCursor.w) * 0.5;
                float d = distance(fragCoord, center);
                float glow = exp(-d * 0.05) * float(iCursorVisible);
                fragColor = term + iCurrentCursorColor * glow * 0.25;
            }
        ";
        let compiled = compile_shader_source("ghostty_dropin.glsl", ghostty_shader, false).unwrap();
        assert!(compiled.desktop_330.bindings.globals_block.is_some());
        assert!(
            compiled
                .desktop_330
                .bindings
                .samplers
                .contains_key(&SamplerSlot::Channel0)
        );

        let shadertoy_bg = r"
            void mainImage(out vec4 fragColor, in vec2 fragCoord) {
                vec2 uv = fragCoord / iResolution.xy;
                vec3 col = 0.5 + 0.5 * cos(iTime + uv.xyx + vec3(0.0, 2.0, 4.0));
                fragColor = vec4(col, 1.0);
            }
        ";
        let bg_compiled = compile_shader_source("plasma.glsl", shadertoy_bg, false).unwrap();
        assert!(bg_compiled.capabilities.uses_continuous_time);
        assert_eq!(
            bg_compiled.capabilities.effective_mode(
                &bg_compiled.metadata,
                ShaderExecutionMode::Auto,
                false
            ),
            ShaderMode::Background
        );
    }

    #[test]
    fn path_traversal_and_malformed_glsl_are_rejected_cleanly() {
        let tmp = tempfile::tempdir().unwrap();
        assert!(resolve_safe_shader_file(tmp.path(), "../secret.glsl").is_err());
        assert!(resolve_safe_shader_file(tmp.path(), "/etc/passwd").is_err());
        assert!(resolve_safe_shader_file(tmp.path(), ".hidden.glsl").is_err());
        assert!(validate_channel_source("../escape.png").is_err());
        assert!(validate_channel_source("builtin://noise/fbm-256").is_ok());

        let broken_path = tmp.path().join("broken.glsl");
        std::fs::write(
            &broken_path,
            "void mainImage(out vec4 fragColor, in vec2 fragCoord) {\n    fragColor = unknownVar;\n}\n",
        )
        .unwrap();
        let summary = summarize_shader_path(&broken_path);
        assert!(!summary.valid);
        assert_eq!(summary.diagnostics[0].line, Some(2));
    }

    #[test]
    fn procedural_noise_generators_produce_valid_rgba8_buffers() {
        for id in ["value-128", "value-256", "fbm-256", "cellular-256"] {
            let uri = format!("builtin://noise/{id}");
            let tex = generate_builtin_noise(&uri).unwrap();
            assert_eq!(tex.rgba8.len(), (tex.width * tex.height * 4) as usize);
        }
    }

    #[test]
    fn shader_creator_skill_template_compiles_cleanly_to_both_targets() {
        let skill_md = include_str!("../../../resources/skills/boxxy-shader-creator/SKILL.md");
        let fence_marker = "```glsl\n/*! boxxy-shader";
        let start = skill_md
            .find(fence_marker)
            .expect("skill must contain fenced boxxy-shader header example")
            + "```glsl\n".len();
        let block = &skill_md[start..];
        let end = block
            .find("```")
            .expect("skill glsl fence must close cleanly");
        let header_and_controls = &block[..end];
        let full_src = format!(
            "{header_and_controls}\nvoid mainImage(out vec4 fragColor, in vec2 fragCoord) {{\n    vec2 uv = fragCoord / max(iResolution.xy, vec2(1.0));\n    float n = texture(iChannel0, uv * float(uColumns) * 0.05 + vec2(0.0, -iTime * uFallSpeed)).r;\n    vec3 tint = uMatchTheme ? iBoxxyAccentColor.rgb : uRainColor;\n    float boost = (uStyle == 1) ? 1.25 : 0.85;\n    vec3 col = mix(iBackgroundColor.rgb, iBackgroundColor.rgb + tint * n * boost, 0.35);\n    fragColor = vec4(clamp(col, vec3(0.0), vec3(1.0)), iBackgroundColor.a);\n}}\n"
        );
        let compiled = compile_shader_source("matrix_rain.glsl", &full_src, false)
            .expect("skill example header and controls must compile cleanly");
        assert_eq!(compiled.controls.specs.len(), 5);
        assert!(!compiled.desktop_330.used_driver_fallback);
        assert!(!compiled.embedded_300_es.used_driver_fallback);
    }
}
