---
name: Boxxy Shader Creator
description: Design, write, and lint custom Ghostty and Shadertoy GLSL shaders (.glsl) with live Preferences controls in the Boxxy shaders folder.
triggers:
  - shader
  - shaders
  - glsl
  - shadertoy
  - crt shader
  - cursor trail
  - cursor shader
  - postprocess
  - background shader
pinned: false
---
# Boxxy Shader Creator Instructions

Follow these instructions when the user asks you to create, port, customize, or debug a **Boxxy Terminal Shader** (`.glsl` background backdrop, full-terminal CRT/post-process filter, or event-driven cursor trail/ripple).

## 1. Where to Save the Shader
Write a `.glsl` file using `file_write` into:
`~/.config/boxxy-terminal/shaders/<slug>.glsl`
*(If `$BOXXY_CONFIG_DIR` is set in the environment, write to `$BOXXY_CONFIG_DIR/shaders/<slug>.glsl` instead).*

- `<slug>` must be lowercase `snake_case` or `kebab-case` (`[a-z0-9_-]`, e.g., `matrix_rain.glsl`, `vhs_tracking.glsl`, `cursor_sparks.glsl`).
- **Never** start filenames with `.` (hidden files are rejected) and never overwrite `README.md`.
- Avoid built-in slugs (`bg_boxxy_aurora`, `bg_starfield`, `bg_cyber_grid`, `bg_film_grain`, `crt_classic`, `phosphor_bloom`, `command_glitch`, `cursor_blaze`, `cursor_glow`, `cursor_ripple`) unless the user explicitly wants to shadow a built-in preset.

## 2. Shader Entry Point & Architecture Stages
Every Boxxy shader defines `void mainImage(out vec4 fragColor, in vec2 fragCoord)` — **never** include `#version`, `void main()`, or custom `layout(...)` blocks (Boxxy wraps `mainImage` automatically for both OpenGL 3.3 Core and OpenGL ES 3.0).

Choose the right pipeline stage for what the user wants:
1. **Stage 1 Background (`category = "background"`, `mode = "background"`):**
   - Renders behind crisp native Pango glyphs and Kitty images (`draw_background = false`).
   - Blend your effect over `iBackgroundColor.rgb` and **preserve `iBackgroundColor.a`** (`fragColor = vec4(col, iBackgroundColor.a);`) so window opacity and Wayland Frosted Glass continue to work.
2. **Stage 1 Cursor / Event Overlay (`category = "cursor"`, `mode = "background"`, `animation = "on_event"`):**
   - Renders an alpha-blended overlay triggered by cursor movement, keystrokes, or shell events, then sleeps at **0% GPU** after `settle_seconds`.
   - Output straight RGBA (`fragColor = vec4(glowRgb, alpha);` and `vec4(0.0)` for untouched pixels — Boxxy premultiplies `col.rgb *= col.a` automatically unless `premultiplied = true` is set in metadata).
   - **Coordinate System (CRITICAL):** `fragCoord` is in **bottom-up** physical pixels (`(0, 0)` = bottom-left), and `iCurrentCursor` / `iPreviousCursor` are `[left_x, top_y_bottom_up, width, height]`. Compute cursor center as:
     ```glsl
     vec2 curCenter = iCurrentCursor.xy + vec2(iCurrentCursor.z, -iCurrentCursor.w) * 0.5;
     ```
   - Always early-return `fragColor = vec4(0.0);` when `iCursorVisible == 0` or `dt >= settle_seconds`.
3. **Stage 2 Full-Content Post-Process (`category = "postprocess"`, `mode = "full_content"`):**
   - Samples the rendered HiDPI terminal texture from `iChannel0`:
     ```glsl
     vec2 res = max(iResolution.xy, vec2(1.0));
     vec2 uv = fragCoord / res;
     vec4 term = texture(iChannel0, uv);
     ```
   - `iPreviousFrame` is also available when you want phosphor persistence or motion trails (`vec3 prev = texture(iPreviousFrame, uv).rgb;`). Preserve `term.a` in `fragColor.a` so translucent windows stay translucent.

## 3. Metadata Header & Live Preferences Controls (`/*! boxxy-shader ... */` & `// control`)
Include a `/*! boxxy-shader ... */` TOML header and `// control` uniform annotations so the shader gets a rich title, full description, category placement, and live interactive UI controls in **Preferences → Shaders**:

```glsl
/*! boxxy-shader
name = "Matrix Rain"
author = "Boxxy Claw"
description = "Theme-reactive digital rain backdrop that stays subtle and readable behind terminal text."
version = "1.0.0"
category = "background" # "background" | "postprocess" | "cursor"
mode = "background"     # "background" | "full_content"
animation = "continuous" # "static" | "continuous" | "on_event"
settle_seconds = 0.65   # Used when animation = "on_event" (0.05..=30.0)
badges = ["text_safe"]  # Optional: "battery_friendly", "text_safe", "high_motion", "photosensitive_warning"

[defaults]
brightness = 0.35       # Optional (0.05..=1.0)
animation_speed = 1.0   # Optional (0.0..=10.0)
channel0 = "builtin://noise/fbm-256" # Only for background/cursor passes (in full_content, iChannel0 is the terminal!)

[defaults.uniforms]
uFallSpeed = 1.10
uColumns = 48
uMatchTheme = true
uRainColor = "#7DC4E4"
uStyle = 0
*/

// control slider min=0.10 max=3.00 step=0.05 label="Fall Speed"
uniform float uFallSpeed;

// control int min=16 max=120 step=4 label="Column Density"
uniform int uColumns;

// control checkbox label="Match Boxxy Theme Accent"
uniform bool uMatchTheme;

// control color label="Custom Rain Color"
uniform vec3 uRainColor;

// control select options="Classic,Dense,Minimal" label="Rain Preset"
uniform int uStyle;
```

### `// control` & Texture Channel Rules (CRITICAL)
- Every `// control <kind> ...` comment **must** be followed immediately on the next non-empty line by a matching `uniform` declaration (up to 32 controls total):
  - `slider` → `uniform float <name>;` (`min < max`)
  - `int` → `uniform int <name>;` (`min <= max`)
  - `checkbox` → `uniform bool <name>;`
  - `color` → `uniform vec3 <name>;` (`#RRGGBB`) or `uniform vec4 <name>;` (`#RRGGBBAA`)
  - `select` → `uniform int <name>;` with `options="Option A,Option B,..."` (`0`-based index in GLSL)
- Built-in zero-I/O procedural tileable RGBA8 noise URIs for `channel0..3`:
  - `builtin://noise/value-128`
  - `builtin://noise/value-256`
  - `builtin://noise/fbm-256`
  - `builtin://noise/fbm-512`
  - `builtin://noise/cellular-256`
  *(Or place a `.png`/`.webp`/`.jpg` texture inside the `shaders/` folder and reference it via relative path).*

## 4. Available Built-In Uniforms (`Globals` & `BoxxyExt`)
- **Shadertoy (`Globals`):** `vec3 iResolution`, `float iTime`, `float iTimeDelta`, `float iFrameRate`, `int iFrame`, `vec4 iChannelTime[4]`, `vec4 iChannelResolution[4]`, `vec4 iMouse` (`xy` current, `zw` click, bottom-up px), `vec4 iDate`, `sampler2D iChannel0..3`, `sampler2D iPreviousFrame`.
- **Ghostty Terminal (`Globals`):** `vec4 iCurrentCursor`, `vec4 iPreviousCursor`, `vec4 iCurrentCursorColor`, `vec4 iPreviousCursorColor`, `int iCurrentCursorStyle` (`CURSORSTYLE_BLOCK=0`, `CURSORSTYLE_BLOCK_HOLLOW=1`, `CURSORSTYLE_BAR=2`, `CURSORSTYLE_UNDERLINE=3`, `CURSORSTYLE_LOCK=4`), `int iPreviousCursorStyle`, `int iCursorVisible`, `float iTimeCursorChange`, `float iTimeFocus`, `int iFocus`, `vec4 iPalette[256]`, `vec4 iBackgroundColor`, `vec4 iForegroundColor`, `vec4 iCursorColor`, `vec4 iCursorText`, `vec4 iSelectionForegroundColor`, `vec4 iSelectionBackgroundColor`.
- **Boxxy Native (`BoxxyExt`):**
  - Theme triad: `vec4 iBoxxyAccentColor`, `vec4 iBoxxySecondaryColor`, `vec4 iBoxxyHighlightColor`.
  - Claw character reactive: `vec4 iBoxxyCharacterColor`, `vec4 iBoxxyClawState` (`x`: `0.0`=off, `1.0`=waiting, `2.0`=working, `3.0`=pending/fault, `4.0`=sleep; `y`: state change `iTime`).
  - Shell & input telemetry: `float iTimeKeyPress`, `vec4 iCommand` (`OSC 133` — `x`: `0.0`=idle, `1.0`=running, `2.0`=success, `3.0`=error; `y`: exit code; `z`: change `iTime`; `w`: `1.0` while running), `vec4 iProgress` (`OSC 9;4` — `x`: state, `y`: fraction `0.0..1.0`, `z`: active `0.0/1.0`), `vec4 iScroll` (`[display_offset, screen_lines, history_size, normalized_depth]`).

## 5. Strict Naga GLSL Validation & Linting (MANDATORY)
Boxxy compiles shaders through **`naga` (Vulkan GLSL 450 → GLSL 330 Core + GLES 300 es)**. Keep your GLSL strictly typed so it passes with **zero** driver-fallback warnings:
1. **No implicit `int` → `float` conversions:** Always write `0.0`, `1.0`, `vec2(1.0)`, `vec3(0.0)`, and cast integers explicitly (`float(iFrame)`, `float(uColumns)`).
2. **Safe math:** Guard denominators with `max(denom, 1e-4)` and clamp bases before `pow(max(x, 0.0), y)`.
3. **Lint before finishing:** After writing `<slug>.glsl`, validate it using `boxxy-terminal +shader lint <full_path_to_shader.glsl>` if shell execution is available, and fix any reported line/column diagnostics until it reports `OK`.
4. **Wrap up clearly:** Tell the user the shader hot-reloads automatically and is ready to pick under **Preferences → Shaders** (noting whether to enable **Enable Terminal Shaders** and pick it under **Background and Post-Process** or **Cursor Effect**), and mention the live **Shader Controls** sliders you exposed for tuning!
