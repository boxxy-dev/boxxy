//! Live `PaneShaderSlot` telemetry & shader-pass cache bridging [`super::PaneState`]
//! into `boxxy_shaders::BoxxyShaderCompositor`.
//!
//! Tracks `current_cursor_rect`, `previous_cursor_rect`, `last_cursor_change`,
//! `last_keystroke`, `last_focus_change`, `osc133_command`, `osc9_progress`,
//! `scroll_metrics`, cached 256-color `write_resolved_palette` (with `OSC 4`
//! dynamic overrides), `capture_token` and `draw_background`, waking Stage 1 (`Background` / `Cursor`) and
//! Stage 2 (`FullContent`) shaders on live terminal events and settling cleanly
//! back to **0 Hz** at rest.

#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::time::Instant;

use boxxy_claw_protocol::AgentStatus;
use boxxy_claw_protocol::characters::CHARACTER_CACHE;
use boxxy_settings::Settings;
use boxxy_shaders::{
    BoxxyExtUbo, CompiledShader, GlobalsUbo, PaneShaderSlot, ShaderExecutionMode, ShaderMode,
    UserControlsUbo, cached_shader, parse_hex_rgba,
};
use boxxy_vte::engine::ansi::CursorShape;
use boxxy_vte::engine::term::TermMode;
use rune::Color;

use super::PaneState;

/// Monotonic allocator for per-pane Rune `El::effect(mark)` identifiers.
/// Starts at `100` so `1..99` remain reserved for headless showcase marks (`MARK_SHADER_*`).
static NEXT_PANE_SHADER_MARK: AtomicU32 = AtomicU32::new(100);

/// Process-wide cached battery flag updated off-thread (never in `view` or `poll`).
static ON_BATTERY_CACHED: AtomicBool = AtomicBool::new(false);

/// Updates the process-wide cached battery flag for `pause_shaders_on_battery`.
pub fn set_shader_on_battery_cached(on_battery: bool) {
    ON_BATTERY_CACHED.store(on_battery, Ordering::Release);
}

/// A shader in use, with the user's values for its controls.
#[derive(Clone)]
pub struct ActiveShader {
    pub shader: Arc<CompiledShader>,
    pub controls: UserControlsUbo,
}

impl ActiveShader {
    fn load(id: Option<&str>, settings: &Settings) -> Option<Self> {
        let id = id?.trim();
        let shader = cached_shader(id).filter(|_| settings.enable_shaders)?;
        let none = HashMap::new();
        let values = settings
            .shader_configs
            .get(id)
            .map_or(&none, |config| &config.uniforms);
        let controls = shader.controls.pack_ubo(values);
        Some(Self { shader, controls })
    }
}

/// Per-pane compiled shader passes, `El::effect(mark)` IDs, and live event/cursor telemetry.
pub struct PaneShaderState {
    pub bg_or_full_mark: u32,
    pub cursor_mark: u32,
    pub origin_instant: Instant,
    pub screen: Option<ActiveShader>,
    /// Whether [`Self::screen`] draws behind the text or over the whole terminal.
    pub screen_mode: ShaderMode,
    pub cursor: Option<ActiveShader>,
    pub pause_on_battery: bool,
    pub window_opacity: f32,
    /// Whether the theme is dark, which decides the theme while following the system.
    pub system_dark: bool,
    pub theme_accent: [f32; 4],
    pub theme_secondary: [f32; 4],
    pub theme_highlight: [f32; 4],
    // Live viewport & event telemetry
    pub logical_width: f32,
    pub logical_height: f32,
    pub scale: f32,
    pub current_cursor_rect: [f32; 4],
    pub previous_cursor_rect: [f32; 4],
    pub current_cursor_color: [f32; 4],
    pub previous_cursor_color: [f32; 4],
    pub current_cursor_style: i32,
    pub previous_cursor_style: i32,
    last_cursor_cell: Option<(i32, usize, i32)>,
    pub last_cursor_change_secs: Option<f32>,
    pub last_keystroke_secs: Option<f32>,
    pub last_focus_change_secs: Option<f32>,
    /// `(state: 0=idle, 1=running, 2=ok, 3=err, exit_code, change_time_secs)`.
    pub osc133_command: (u8, i32, f32),
    /// `(state: 0..4, fraction: 0.0..=1.0)`.
    pub osc9_progress: (u8, f32),
    pub last_claw_change_secs: f32,
    cached_palette_epoch: (u64, u64),
    cached_palette_256: Box<[[f32; 4]; 256]>,
}

impl Default for PaneShaderState {
    fn default() -> Self {
        Self::new()
    }
}

impl PaneShaderState {
    #[must_use]
    pub fn new() -> Self {
        let base = NEXT_PANE_SHADER_MARK.fetch_add(2, Ordering::Relaxed);
        let mut pal = Box::new([[0.0_f32; 4]; 256]);
        for slot in pal.iter_mut() {
            slot[3] = 1.0;
        }
        Self {
            bg_or_full_mark: base,
            cursor_mark: base + 1,
            origin_instant: Instant::now(),
            screen: None,
            screen_mode: ShaderMode::Background,
            cursor: None,
            pause_on_battery: true,
            window_opacity: 1.0,
            system_dark: true,
            theme_accent: [0.494, 0.784, 0.408, 1.0],
            theme_secondary: [0.490, 0.769, 0.894, 1.0],
            theme_highlight: [0.961, 0.725, 0.443, 1.0],
            logical_width: 800.0,
            logical_height: 480.0,
            scale: 1.0,
            current_cursor_rect: [0.0; 4],
            previous_cursor_rect: [0.0; 4],
            current_cursor_color: [0.85, 0.85, 0.85, 1.0],
            previous_cursor_color: [0.85, 0.85, 0.85, 1.0],
            current_cursor_style: 0,
            previous_cursor_style: 0,
            last_cursor_cell: None,
            last_cursor_change_secs: None,
            last_keystroke_secs: None,
            last_focus_change_secs: None,
            osc133_command: (0, 0, -1000.0),
            osc9_progress: (0, 0.0),
            last_claw_change_secs: 0.0,
            cached_palette_epoch: (0, 0),
            cached_palette_256: pal,
        }
    }

    /// Monotonic elapsed seconds since this pane's shader clock started.
    #[inline]
    #[must_use]
    pub fn elapsed_secs(&self) -> f32 {
        self.origin_instant.elapsed().as_secs_f32()
    }
}

impl PaneState {
    /// Takes over the chosen shaders and their controls. Compiled shaders are shared and kept.
    pub fn apply_shader_settings(&mut self, settings: &Settings) {
        self.shaders.screen = ActiveShader::load(settings.screen_shader.as_deref(), settings);
        self.shaders.cursor = ActiveShader::load(settings.cursor_shader.as_deref(), settings);
        self.shaders.screen_mode = self.shaders.screen.as_ref().map_or(
            ShaderMode::Background,
            |ActiveShader { shader, .. }| {
                shader.capabilities.effective_mode(
                    &shader.metadata,
                    ShaderExecutionMode::Auto,
                    shader.metadata.defaults.channel0.is_some(),
                )
            },
        );
        self.shaders.pause_on_battery = settings.pause_shaders_on_battery;
        self.shaders.window_opacity = (settings.opacity as f32).clamp(0.0, 1.0);

        let def = boxxy_themes::resolve_effective_app_theme(
            &settings.app_theme_id,
            settings.follow_system_scheme,
            self.shaders.system_dark,
        );
        let mut accent = parse_hex_rgba(&def.colors.accent).unwrap_or(self.shaders.theme_accent);
        if let Some(ref custom_hex) = settings.custom_accent_color
            && let Some(parsed) = parse_hex_rgba(custom_hex)
        {
            accent = parsed;
        }
        self.shaders.theme_accent = accent;
        self.shaders.theme_secondary =
            parse_hex_rgba(&def.colors.secondary).unwrap_or(self.shaders.theme_secondary);
        self.shaders.theme_highlight =
            parse_hex_rgba(&def.colors.highlight).unwrap_or(self.shaders.theme_highlight);

        self.refresh_shader_view_flags(settings.frosted_glass && settings.opacity < 1.0);
    }

    /// A background shader paints what is behind the text, so the terminal must not.
    fn refresh_shader_view_flags(&mut self, frosted_translucent: bool) {
        let has_background_shader =
            self.shaders.screen.is_some() && self.shaders.screen_mode == ShaderMode::Background;
        self.view.config.draw_background = !has_background_shader && !frosted_translucent;
    }

    /// Returns `(stage1_bg_mark, stage2_full_mark, stage1_cursor_mark)` for `terminal_pane_view`.
    #[must_use]
    pub fn active_shader_marks(&self) -> (Option<u32>, Option<u32>, Option<u32>) {
        if let Some(explicit) = self.shader_mark {
            return (None, Some(explicit), None);
        }
        let screen = self
            .shaders
            .screen
            .as_ref()
            .map(|_| self.shaders.bg_or_full_mark);
        let (bg, full) = match self.shaders.screen_mode {
            ShaderMode::Background => (screen, None),
            ShaderMode::FullContent => (None, screen),
        };
        let cursor = self
            .shaders
            .cursor
            .as_ref()
            .map(|_| self.shaders.cursor_mark);
        (bg, full, cursor)
    }

    /// Records a cursor movement or shape transition for `OnEvent` cursor shaders (`cursor_blaze`, etc.).
    pub fn update_shader_cursor_telemetry(&mut self, width: f32, height: f32, scale: f32) {
        self.shaders.logical_width = width.max(1.0);
        self.shaders.logical_height = height.max(1.0);
        self.shaders.scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };

        let state = self.view.render_state.load();
        let is_vi = state.mode.contains(TermMode::VI);
        let shape = if is_vi {
            CursorShape::Block
        } else {
            state
                .cursor_style
                .map_or(self.view.config.default_cursor_shape, |cs| cs.shape)
        };
        let style_id = match shape {
            CursorShape::Block => {
                if self.effective_pty_focused {
                    0
                } else {
                    1
                }
            }
            CursorShape::HollowBlock => 1,
            CursorShape::Beam => 2,
            CursorShape::Underline => 3,
            CursorShape::Hidden => 0,
        };
        let cp = if is_vi {
            state.vi_cursor_point
        } else {
            state.cursor_point
        };
        let vis_row = if is_vi {
            cp.line.0 + state.display_offset
        } else {
            cp.line.0
        };
        let pad = self.view.config.padding;
        let cw = self.view.metrics.char_width.max(1.0);
        let ch = self.view.metrics.char_height.max(1.0);
        let osc_colors = state.custom_colors.as_deref();
        let cur_col = color_to_rgba(self.view.palette.resolved_cursor(osc_colors));

        // Physical bottom-up pixel coordinates matching Ghostty's `iCurrentCursor`.
        let phys_h = (self.shaders.logical_height * self.shaders.scale).max(1.0);
        let left_px = (pad + cp.column.0 as f32 * cw) * self.shaders.scale;
        let top_y_top_down_px = (pad + vis_row.max(0) as f32 * ch) * self.shaders.scale;
        let top_y_bottom_up_px = (phys_h - top_y_top_down_px).max(0.0);
        let rect_px = [
            left_px,
            top_y_bottom_up_px,
            cw * self.shaders.scale,
            ch * self.shaders.scale,
        ];

        let cell_sig = (vis_row, cp.column.0, style_id);
        if self.shaders.last_cursor_cell != Some(cell_sig) {
            if self.shaders.last_cursor_cell.is_some() {
                self.shaders.previous_cursor_rect = self.shaders.current_cursor_rect;
                self.shaders.previous_cursor_color = self.shaders.current_cursor_color;
                self.shaders.previous_cursor_style = self.shaders.current_cursor_style;
                self.shaders.last_cursor_change_secs = Some(self.shaders.elapsed_secs());
            } else {
                self.shaders.previous_cursor_rect = rect_px;
                self.shaders.previous_cursor_color = cur_col;
                self.shaders.previous_cursor_style = style_id;
            }
            self.shaders.current_cursor_rect = rect_px;
            self.shaders.current_cursor_color = cur_col;
            self.shaders.current_cursor_style = style_id;
            self.shaders.last_cursor_cell = Some(cell_sig);
        } else {
            self.shaders.current_cursor_rect = rect_px;
            self.shaders.current_cursor_color = cur_col;
        }

        // Refresh cached 256-color resolved palette only when palette or OSC 4 epoch changed.
        let epoch = (self.view.palette.revision, state.colors_generation);
        if self.shaders.cached_palette_epoch != epoch {
            self.view
                .palette
                .write_resolved_palette(osc_colors, &mut self.shaders.cached_palette_256);
            self.shaders.cached_palette_epoch = epoch;
        }
    }

    /// Builds a live [`PaneShaderSlot`] for `mark` at `now_secs` (elapsed since `shaders.origin_instant`),
    /// enforcing Boxxy's 5-gate 0 Hz power discipline.
    #[must_use]
    pub fn build_shader_slot(&self, mark: u32, now_secs: f32) -> Option<PaneShaderSlot> {
        let (active, mode) = if mark == self.shaders.bg_or_full_mark {
            (self.shaders.screen.as_ref()?, self.shaders.screen_mode)
        } else if mark == self.shaders.cursor_mark {
            (self.shaders.cursor.as_ref()?, ShaderMode::Background)
        } else {
            return None;
        };
        let defaults = &active.shader.metadata.defaults;

        let state = self.view.render_state.load();
        let osc_colors = state.custom_colors.as_deref();
        let bg = color_to_rgba(self.view.palette.resolved_background(osc_colors));
        let fg = color_to_rgba(self.view.palette.resolved_foreground(osc_colors));
        let cfg_cursor = color_to_rgba(self.view.palette.resolved_cursor(osc_colors));
        let sel_bg = color_to_rgba(self.view.palette.selection_bg);

        let is_vi = state.mode.contains(TermMode::VI);
        let shape = if is_vi {
            CursorShape::Block
        } else {
            state
                .cursor_style
                .map_or(self.view.config.default_cursor_shape, |cs| cs.shape)
        };
        let vis_row = if is_vi {
            state.vi_cursor_point.line.0 + state.display_offset
        } else {
            state.cursor_point.line.0
        };
        let cursor_visible = (is_vi
            || (state.mode.contains(TermMode::SHOW_CURSOR) && state.display_offset == 0))
            && !matches!(shape, CursorShape::Hidden)
            && vis_row >= 0
            && vis_row < state.screen_lines as i32;

        let speed = defaults.animation_speed.unwrap_or(1.0).max(0.0);
        let effective_time = now_secs * speed;

        let phys_w = (self.shaders.logical_width * self.shaders.scale).max(1.0);
        let phys_h = (self.shaders.logical_height * self.shaders.scale).max(1.0);
        let mouse_ubo = {
            let (mx, my) = self.view.pointer.mouse_pos.map_or((0.0, 0.0), |(x, y)| {
                (
                    x * self.shaders.scale,
                    (phys_h - y * self.shaders.scale).max(0.0),
                )
            });
            let (cx, cy) = self
                .view
                .pointer
                .drag_start_pos
                .map_or((0.0, 0.0), |(x, y)| {
                    let sign = if self.view.pointer.mouse_pressed {
                        1.0
                    } else {
                        -1.0
                    };
                    (
                        sign * x * self.shaders.scale,
                        sign * (phys_h - y * self.shaders.scale).max(0.0),
                    )
                });
            [mx, my, cx, cy]
        };

        let mut globals = GlobalsUbo::default();
        globals.i_resolution = [phys_w, phys_h, 1.0];
        globals.i_time = effective_time;
        globals.i_mouse = mouse_ubo;
        globals.i_current_cursor = self.shaders.current_cursor_rect;
        globals.i_previous_cursor = self.shaders.previous_cursor_rect;
        globals.i_current_cursor_color = self.shaders.current_cursor_color;
        globals.i_previous_cursor_color = self.shaders.previous_cursor_color;
        globals.i_current_cursor_style = self.shaders.current_cursor_style;
        globals.i_previous_cursor_style = self.shaders.previous_cursor_style;
        globals.i_cursor_visible = i32::from(cursor_visible);
        globals.i_time_cursor_change = self
            .shaders
            .last_cursor_change_secs
            .map_or(0.0, |t| t * speed);
        globals.i_time_focus = self
            .shaders
            .last_focus_change_secs
            .map_or(0.0, |t| t * speed);
        globals.i_focus = i32::from(self.effective_pty_focused);
        globals.i_palette = *self.shaders.cached_palette_256;
        globals.i_background_color = [bg[0], bg[1], bg[2], self.shaders.window_opacity];
        globals.i_foreground_color = fg;
        globals.i_cursor_color = cfg_cursor;
        globals.i_cursor_text = [bg[0], bg[1], bg[2], 1.0];
        globals.i_selection_foreground_color = [1.0, 1.0, 1.0, 1.0];
        globals.i_selection_background_color = sel_bg;

        let history = state.total_lines.saturating_sub(state.screen_lines);
        let norm_scroll = if history > 0 {
            (state.display_offset as f32 / history as f32).clamp(0.0, 1.0)
        } else {
            0.0
        };
        let scroll_metrics = [
            state.display_offset as f32,
            state.screen_lines as f32,
            history as f32,
            norm_scroll,
        ];

        let (cmd_state, cmd_exit, cmd_time) = self.shaders.osc133_command;
        let (prog_state, prog_frac) = self.shaders.osc9_progress;
        let claw_code = match self.session_status {
            AgentStatus::Off => 0.0,
            AgentStatus::Waiting => 1.0,
            AgentStatus::Working | AgentStatus::Locking { .. } => 2.0,
            AgentStatus::Faulted { .. } => 3.0,
            AgentStatus::Sleep => 4.0,
        };
        let char_color = self
            .passive_badge
            .character_hex
            .as_deref()
            .and_then(parse_hex_rgba)
            .or_else(|| {
                self.passive_badge
                    .character_name
                    .as_deref()
                    .and_then(resolve_character_rgba)
            })
            .unwrap_or(self.shaders.theme_accent);

        let mut ext = BoxxyExtUbo::default();
        ext.i_opacity = self.shaders.window_opacity;
        ext.i_brightness = defaults.brightness.unwrap_or(1.0);
        ext.i_full_content = if mode == ShaderMode::FullContent {
            1.0
        } else {
            0.0
        };
        ext.i_time_key_press = self
            .shaders
            .last_keystroke_secs
            .map_or(-1000.0, |t| t * speed);
        ext.i_command = [
            f32::from(cmd_state),
            cmd_exit as f32,
            cmd_time * speed,
            if cmd_state == 1 { 1.0 } else { 0.0 },
        ];
        ext.i_progress = [
            f32::from(prog_state),
            prog_frac,
            if prog_state != 0 { 1.0 } else { 0.0 },
            1.0,
        ];
        ext.i_scroll = scroll_metrics;
        ext.i_readability = [0.0, 0.0, self.shaders.scale, 0.0];
        ext.i_boxxy_accent_color = self.shaders.theme_accent;
        ext.i_boxxy_secondary_color = self.shaders.theme_secondary;
        ext.i_boxxy_highlight_color = self.shaders.theme_highlight;
        ext.i_boxxy_character_color = char_color;
        ext.i_boxxy_claw_state = [
            claw_code,
            self.shaders.last_claw_change_secs * speed,
            0.0,
            0.0,
        ];

        let latest_event = [
            self.shaders.last_cursor_change_secs,
            self.shaders.last_keystroke_secs,
            self.shaders.last_focus_change_secs,
            (cmd_time >= 0.0).then_some(cmd_time),
        ]
        .into_iter()
        .flatten()
        .fold(None::<f32>, |acc, t| Some(acc.map_or(t, |a| a.max(t))));

        let seconds_since_event = latest_event.map_or(f32::INFINITY, |t| (now_secs - t).max(0.0));

        let mut h = std::collections::hash_map::DefaultHasher::new();
        state.generation.hash(&mut h);
        state.display_offset.hash(&mut h);
        self.view.palette.revision.hash(&mut h);
        state.colors_generation.hash(&mut h);
        self.view.focused.hash(&mut h);
        self.view.cursor_blink_visible.hash(&mut h);
        self.view.hovered_link.hash(&mut h);
        if let Some(sel) = state.selection_range {
            (
                sel.start.line.0,
                sel.start.column.0,
                sel.end.line.0,
                sel.end.column.0,
                sel.is_block,
            )
                .hash(&mut h);
        }
        let capture_token = h.finish();

        let battery_paused =
            self.shaders.pause_on_battery && ON_BATTERY_CACHED.load(Ordering::Acquire);

        Some(PaneShaderSlot {
            shader: active.shader.clone(),
            mode,
            globals,
            boxxy_ext: ext,
            user_controls: active.controls,
            focused: self.effective_pty_focused,
            visible: self.view.visible,
            battery_paused,
            seconds_since_event,
            capture_token,
        })
    }
}

#[inline]
fn color_to_rgba(c: Color) -> [f32; 4] {
    boxxy_vte::view::color_to_srgba(c)
}

fn resolve_character_rgba(agent_name: &str) -> Option<[f32; 4]> {
    let trimmed = agent_name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let catalog = CHARACTER_CACHE.load();
    let found = catalog.iter().find(|c| {
        c.config.id == trimmed
            || c.config.name.eq_ignore_ascii_case(trimmed)
            || c.config.display_name.eq_ignore_ascii_case(trimmed)
    })?;
    parse_hex_rgba(&found.config.color)
}
