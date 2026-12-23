# `boxxy-shaders` Agents & Architecture

## Responsibilities
Ghostty/Shadertoy GLSL 450 → Naga → WGSL compiler, 6 bundled effects (Aurora, Starfield, CRT, Command Glitch, Cursor Blaze, Cursor Sparks; more are meant to come from the Store), `/*! boxxy-shader */` metadata + `// control` UBO parser, AST capability introspection, procedural noise textures, 150 ms directory hot-reloader, and native Rune GPU (`wgpu`) `BoxxyShaderCompositor`.

## Architecture & Modules
- **`src/compiler.rs`**: Wraps `mainImage(out vec4, in vec2)` in Vulkan GLSL 450 (`@group(0) @binding(0..9)`), parses via `naga::front::glsl`, validates via `naga::valid::Validator`, and emits WebGPU WGSL via `naga::back::wgsl::write_string` paired with a zero-VBO fullscreen triangle vertex shader (`vs_main`). `fragCoord` counts rows from the bottom, as in Ghostty and Shadertoy, so `flip_screen_samples` rewrites every sample of the terminal picture and of `iPreviousFrame` in the generated WGSL. It also maps `iChannel0` onto the pane, because Rune's backdrop texture has the size of the whole window.
- **`src/uniforms.rs`**: `std140` `offset_of!`-verified `GlobalsUbo` (4496 B), `BoxxyExtUbo` (208 B), and `UserControlsUbo` (512 B).
- **`src/introspection.rs`**: Naga AST walker classifying `AnimationKind::{Static, OnEvent, Continuous}`, `samples_channel[0..4]`, `uses_previous_frame`, and `uses_cursor_time`.
- **`src/compositor.rs`**: `BoxxyShaderCompositor<S>` implementing `rune::compose::Compositor<S>` for `El::effect(mark)` slots:
  - **Stage 1 (`Background` / `Cursor`)**: Draws inside the open render pass behind/over `TerminalView` with premultiplied alpha blending.
  - **Stage 2 (`FullContent`)**: Samples Rune's bounded `EffectSite::backdrop` as `iChannel0`, lazily allocates `iPreviousFrame` only when `uses_previous_frame == true`, and enforces the 5-gate 0 Hz power discipline (`Compositor::animating`, `passthrough_when_settled`, `trim_caches`, and unseen-mark FBO reclamation).
  - **The slot is `EffectSite::instance.rect`**: `EffectSite::origin` and `size` are those of the whole render target (`slot_rect`). While a pane fades, as on a tab switch, that target is a layer with its own origin, but `EffectSite::backdrop` still covers the whole window (`backdrop_rect`). Mixing the two up shifts the picture.
  - **History**: `EffectPhase::Backdrop` draws the frame into one of two textures, which the next frame reads as `iPreviousFrame`.
  - **At rest**: only `OnEvent` cursor and full-content shaders stop drawing (`PaneShaderSlot::is_asleep`). Static ones like CRT must draw in every frame that Rune paints, but never ask for one. Battery pause stops only `Continuous` shaders, since a trail would freeze half drawn.
- **`src/catalog.rs` / `src/watcher.rs` / `src/noise.rs`**: Bundled + `<config_dir>/shaders/` discovery, path-traversal guards, `builtin://noise/*` generators, and 150 ms hot-reloader. `cached_shader` compiles each shader once per process, together with its channel pictures; call `clear_shader_cache` after files change.
