# Boxxy-Shaders (`boxxy-shaders`)

## Overview
Modular GPU shader compiler, `std140` uniform buffer ABI, dynamic UI control parser, hot-reloader, and GTK4/GDK4 OpenGL 3.3 Core & GLES 3.0 compositor for Boxxy-Terminal.

Decouples shader compilation and GPU post-processing from `boxxy-vte` so the terminal widget stays chrome-free while headless consumers (`boxxy-cli`, `boxxy-preferences` with `default-features = false`) can parse metadata, build dynamic Libadwaita control rows and categorized `ShaderPickerPage` subpages, and validate `.glsl` shaders (including custom shaders authored via the bundled default-off `boxxy-shader-creator` skill) without opening an OpenGL context.

## Architecture & Modules

```text
crates/shaders/
├── bundled/                # 10 built-in MIT GLSL presets embedded via `include_str!`
└── src/
    ├── lib.rs              # Public exports, feature gates (`default = ["gtk"]`), & ABI layout tests
    ├── error.rs            # `ShaderError`, `ShaderDiagnostic`, `DiagnosticSeverity`
    ├── types.rs            # `ShaderCategory`, `ShaderMode`, `ShaderExecutionMode`, `AnimationKind`, `GlTarget`
    ├── metadata.rs         # Optional `/*! boxxy-shader ... */` TOML parser & channel path guards
    ├── controls.rs         # `// control slider|int|checkbox|color|select` parser & `UserControlsUbo` packer
    ├── introspection.rs    # Live `naga::Module` expression walker -> `ShaderCapabilities`
    ├── compiler.rs         # 2-tier `naga` (`glsl-in` -> `glsl-out` GL 330 / GLES 300) + driver fallback
    ├── uniforms.rs         # `#[repr(C)]` `Pod` `std140` `GlobalsUbo` (4496 B), `BoxxyExtUbo` (192 B), `UserControlsUbo`
    ├── noise.rs            # Deterministic tileable RGBA8 `builtin://noise/{value,fbm,cellular}-*` generators
    ├── catalog.rs          # Bundled + `<config_dir>/shaders/` discovery, symlink/traversal guards, `README.md` sync
    ├── watcher.rs          # 150 ms `notify-debouncer-mini` hot-reload watcher
    └── gpu/                # `#[cfg(feature = "gtk")]` GTK4 + GDK4 + `glow` GPU execution engine
        ├── loader.rs       # Zero-build-dep `libepoxy.so.0` / `libEGL.so.1` symbol loader for `glow`
        ├── target_pool.rs  # Triple-buffered `GL_RGBA8` FBO pool with `glFenceSync` + `build_with_release_func`
        ├── texture_cache.rs# `builtin://` noise & off-thread `boxxy-assets` user `iChannel0..3` textures
        ├── bridge.rs       # `capture_token`-deduplicated HiDPI `gsk::GLRenderer` `RenderNode` -> `GLuint` bridge
        ├── pipeline.rs     # Shared VAO/UBOs, `ReflectionInfo` block/sampler bindings, `glBlitFramebuffer` history
        └── compositor.rs   # `ShaderCompositor` GTK4 `BinLayout` widget (Stage 1 & Stage 2 + 5-gate scheduler)
```

## Key Invariants

1. **Drop-In Ghostty + Shadertoy Compatibility:**
   - `GlobalsUbo` (`binding = 0`) matches Ghostty `v1.4.0`'s `std140` layout byte-for-byte (`iPalette[256]` at offset `304`, `iBackgroundColor` at `4400`, total `4496` bytes), verified against both `std::mem::offset_of!` and `naga` struct layout reflection.
   - `BoxxyExtUbo` (`binding = 1`) adds Boxxy's live 3-color theme triad (`iBoxxyAccentColor`, `iBoxxySecondaryColor`, `iBoxxyHighlightColor`), Claw character color/state (`iBoxxyCharacterColor`, `iBoxxyClawState`), `iTimeKeyPress`, `OSC 133` `iCommand`, `OSC 9;4` `iProgress`, and `iScroll`.
   - `UserControlsUbo` (`binding = 2`, 512 bytes) backs `// control` uniforms via `< 0.01 ms` `glBufferSubData` updates without recompiling shaders.
2. **Two-Stage Rendering Pipeline:**
   - **Stage 1 (`Background` + Optional `Cursor` Overlay):** Renders background passes behind `TerminalWidget` (`draw_background = false`) while native Pango/GSK glyphs and Kitty images remain razor-sharp on top, plus an optional cursor trail/glow overlay pass.
   - **Stage 2 (`FullContent` Post-Processing & Multi-Pass Chaining):** Captures the child `gsk::RenderNode` at physical HiDPI resolution via `TerminalTextureBridge` strictly when `capture_token` changes (0 GSK rasterization on stationary `iTime` ticks), sharing a single display-scoped `gsk::GLRenderer` across Stage 2 splits (unrealized automatically when the last Stage 2 bridge unmaps) and a single transient `STAGE2_FLIP_SCRATCH` buffer (freed after 3s idle or on unmap), chains up to 4 passes across ping-pong FBOs, and lazily allocates `iPreviousFrame` history buffers only when AST introspection detects `uses_previous_frame`.
3. **Power & Lifecycle Discipline:**
   - **Zero-Cost Inactive & Settled `OnEvent` Fast Path:** When `enable_shaders` is `false`, no shader is configured, or all configured passes are settled `AnimationKind::OnEvent` shaders (`passthrough_when_settled = true` by default in `ShaderMetadata`, e.g. `bundled:command_glitch` or `bundled:cursor_blaze` at rest), `ShaderCompositor::snapshot` delegates directly to `snapshot_child` *before* realizing a `gdk::GLContext` — allocating 0 GL contexts, 0 FBOs, and 0 Stage 2 bridges across idle tabs until a matching event (`osc133_command`, `last_cursor_change`, `last_keystroke`, or `last_focus_change`) actually fires.
   - **Full `GlRuntime` Teardown on `unmap()`:** Unmapping a background tab calls `destroy_gl_runtime()`, releasing the pane's `gdk::GLContext`, FBO pools, channel textures, and Stage 2 bridge reference while keeping `COMPILED_SHADER_CACHE` warm so re-mapping rebuilds GL pipelines in ~1 ms.
   - **AST-Driven Cadence:** Static shaders schedule **0** tick callbacks; event-driven shaders (`AnimationKind::OnEvent`) wake strictly on their matching AST event uniforms and remove their `FrameClock` tick callback (queuing one final native GSK draw) after `settle_seconds`; unfocused panes, unmapped tabs, Wayland-suspended surfaces, and battery-paused sessions schedule 0 frames.
   - **Non-Stalling GPU Sync & Clean `unrealize()`:** Uses `glFenceSync` + `glFlush()` (never `glFinish()`) and releases all `GdkGLTexture`s and GL resources inside `WidgetImpl::unmap()` / `WidgetImpl::unrealize()` before `parent_unrealize()`.
