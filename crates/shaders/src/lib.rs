#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss
)]

pub mod catalog;
pub mod compiler;
#[cfg(feature = "rune")]
pub mod compositor;
pub mod controls;
pub mod error;
pub mod introspection;
pub mod metadata;
pub mod noise;
pub mod types;
pub mod uniforms;
pub mod watcher;

pub use catalog::{
    BUNDLED_PREFIX, BUNDLED_SHADERS, BundledShaderEntry, ShaderOrigin, ShaderSummary,
    cached_shader, clear_shader_cache, discover_shader_catalog, discover_shader_catalog_in,
    ensure_shaders_dir_in, get_shaders_dir, load_and_compile_shader, load_and_compile_shader_in,
    resolve_safe_shader_file, summarize_shader_path,
};
pub use compiler::{
    CompiledShader, CompiledStageBindings, SamplerSlot, compile_shader_source,
    fullscreen_vertex_wgsl,
};
#[cfg(feature = "rune")]
pub use compositor::{BoxxyShaderCompositor, PaneShaderSlot, SlotProvider};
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
    use std::sync::Arc;

    #[test]
    fn bundled_shaders_compile_to_valid_wgsl() {
        for bundled in BUNDLED_SHADERS {
            let compiled = compile_shader_source(bundled.id, bundled.source, false)
                .unwrap_or_else(|e| panic!("bundled shader '{}' failed: {e}", bundled.id));
            assert!(
                compiled.fragment_wgsl.contains("@fragment"),
                "missing @fragment entry point in WGSL for {}",
                bundled.id
            );
            assert!(
                compiled.vertex_wgsl.contains("@vertex"),
                "missing @vertex entry point in WGSL for {}",
                bundled.id
            );
            assert!(
                compiled.bindings.has_globals,
                "expected Globals binding in {}",
                bundled.id
            );
        }
    }

    #[test]
    fn globals_and_boxxy_ext_std140_layouts_match_naga_struct_offsets_exactly() {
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
        let controls = parse_shader_controls(src, &std::collections::BTreeMap::new()).unwrap();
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
        assert_eq!(
            g["iResolution"] as usize,
            offset_of!(GlobalsUbo, i_resolution)
        );
        assert_eq!(g["iTime"] as usize, offset_of!(GlobalsUbo, i_time));
        assert_eq!(g["iFrame"] as usize, offset_of!(GlobalsUbo, i_frame));
        assert_eq!(
            g["iChannelTime"] as usize,
            offset_of!(GlobalsUbo, i_channel_time)
        );
        assert_eq!(
            g["iChannelResolution"] as usize,
            offset_of!(GlobalsUbo, i_channel_resolution)
        );
        assert_eq!(g["iMouse"] as usize, offset_of!(GlobalsUbo, i_mouse));
        assert_eq!(
            g["iCurrentCursor"] as usize,
            offset_of!(GlobalsUbo, i_current_cursor)
        );
        assert_eq!(
            g["iTimeCursorChange"] as usize,
            offset_of!(GlobalsUbo, i_time_cursor_change)
        );
        assert_eq!(g["iFocus"] as usize, offset_of!(GlobalsUbo, i_focus));
        assert_eq!(g["iPalette"] as usize, offset_of!(GlobalsUbo, i_palette));
        assert_eq!(
            g["iBackgroundColor"] as usize,
            offset_of!(GlobalsUbo, i_background_color)
        );
        assert_eq!(
            g["iSelectionBackgroundColor"] as usize,
            offset_of!(GlobalsUbo, i_selection_background_color)
        );

        let b = find_member_offsets("BoxxyExt");
        assert_eq!(b["iOpacity"] as usize, offset_of!(BoxxyExtUbo, i_opacity));
        assert_eq!(
            b["iTimeKeyPress"] as usize,
            offset_of!(BoxxyExtUbo, i_time_key_press)
        );
        assert_eq!(b["iCommand"] as usize, offset_of!(BoxxyExtUbo, i_command));
        assert_eq!(
            b["iBoxxyAccentColor"] as usize,
            offset_of!(BoxxyExtUbo, i_boxxy_accent_color)
        );
        assert_eq!(
            b["iBoxxyClawState"] as usize,
            offset_of!(BoxxyExtUbo, i_boxxy_claw_state)
        );

        assert_eq!(controls.specs[0].byte_offset, 0);
        assert_eq!(controls.specs[1].byte_offset, 4);
        assert_eq!(controls.specs[2].byte_offset, 16);
    }

    #[test]
    fn ast_introspection_and_five_gate_power_discipline() {
        let crt = load_and_compile_shader("bundled:crt_classic").unwrap();
        assert_eq!(
            crt.capabilities.effective_animation(&crt.metadata),
            AnimationKind::Static
        );
        assert!(crt.capabilities.samples_channel[0]);

        let cursor = load_and_compile_shader("bundled:cursor_blaze").unwrap();
        assert!(cursor.capabilities.uses_cursor_time);
        assert_eq!(
            cursor.capabilities.effective_animation(&cursor.metadata),
            AnimationKind::OnEvent
        );

        #[cfg(feature = "rune")]
        {
            let mut slot = PaneShaderSlot {
                shader: Arc::new(cursor),
                mode: ShaderMode::Background,
                globals: GlobalsUbo::default(),
                boxxy_ext: BoxxyExtUbo::default(),
                user_controls: UserControlsUbo::default(),
                focused: true,
                visible: true,
                battery_paused: false,
                seconds_since_event: 0.1,
                capture_token: 1,
            };
            assert!(slot.should_animate());
            // Settled OnEvent -> 0 Hz
            slot.seconds_since_event = 2.0;
            assert!(!slot.should_animate());
            // Unfocused -> 0 Hz
            slot.seconds_since_event = 0.1;
            slot.focused = false;
            assert!(!slot.should_animate());
            // Hidden / occluded -> 0 Hz
            slot.focused = true;
            slot.visible = false;
            assert!(!slot.should_animate());
            // Battery only stops what never sleeps: a short trail would freeze half drawn.
            slot.visible = true;
            slot.battery_paused = true;
            assert!(slot.should_animate());
            slot.shader = Arc::new(load_and_compile_shader("bundled:bg_boxxy_aurora").unwrap());
            assert!(!slot.should_animate());
            slot.battery_paused = false;
            assert!(slot.should_animate());
        }
    }

    #[test]
    fn screen_samples_are_flipped_and_other_channels_are_not() {
        let source = "void mainImage(out vec4 c, in vec2 p) {
            vec2 uv = p / iResolution.xy;
            c = texture(iChannel0, uv + vec2(0.1, 0.2)) + texture(iPreviousFrame, uv)
                + texture(iChannel1, uv) + texelFetch(iChannel0, ivec2(p), 0);
        }";
        let shader = compile_shader_source("flip", source, false).unwrap();
        let wgsl = &shader.fragment_wgsl;
        assert_eq!(wgsl.matches(" _boxxy_screen(").count(), 2, "{wgsl}");
        assert_eq!(wgsl.matches(" _boxxy_screen_texel(").count(), 2, "{wgsl}");
        naga::front::wgsl::parse_str(wgsl).expect("still valid WGSL");
    }

    #[test]
    fn channels_come_from_noise_and_the_shaders_folder() {
        let dir = tempfile::tempdir().unwrap();
        let png = boxxy_assets::image::encode_rgba_to_png(&[9; 4 * 4 * 2], 4, 2).unwrap();
        std::fs::write(dir.path().join("paper.png"), png).unwrap();
        std::fs::write(
            dir.path().join("mine.glsl"),
            "/*! boxxy-shader
            name = \"Mine\"
            [defaults]
            channel0 = \"builtin://noise/value-128\"
            channel1 = \"paper.png\"
            channel2 = \"missing.png\"
            */
            void mainImage(out vec4 c, in vec2 p) { c = texture(iChannel1, p); }",
        )
        .unwrap();
        let shader = load_and_compile_shader_in("mine.glsl", dir.path()).unwrap();
        let sizes = shader
            .channels
            .map(|c| c.map(|picture| (picture.width, picture.height)));
        assert_eq!(sizes, [Some((128, 128)), Some((4, 2)), None, None]);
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
}
