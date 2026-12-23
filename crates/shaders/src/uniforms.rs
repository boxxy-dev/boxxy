use bytemuck::{Pod, Zeroable};

/// Maximum byte size of `UserControls` uniform buffer (32 `vec4`-aligned slots = 512 bytes).
pub const USER_CONTROLS_UBO_BYTES: usize = 512;

/// Ghostty `v1.4.0` + Shadertoy compatible `Globals` `std140` uniform block (`binding = 0`).
///
/// Every field offset is verified at compile time to match Ghostty's `shadertoy_prefix.glsl`
/// layout byte-for-byte (`4496` bytes total).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct GlobalsUbo {
    /// Physical `[width, height, 1.0]` in pixels (offset 0).
    pub i_resolution: [f32; 3],
    /// Seconds elapsed since shader activation, or `0.0` when static (offset 12).
    pub i_time: f32,
    /// Seconds elapsed since previous frame (offset 16).
    pub i_time_delta: f32,
    /// Smoothed frames per second (offset 20).
    pub i_frame_rate: f32,
    /// Monotonic rendered frame counter (offset 24).
    pub i_frame: i32,
    pub(crate) pad0: u32,
    /// Per-channel playback time in `.x` (`std140` 16-byte array stride, offset 32).
    pub i_channel_time: [[f32; 4]; 4],
    /// Per-channel `[width, height, 1.0, 0.0]` in pixels (`std140` 16-byte stride, offset 96).
    pub i_channel_resolution: [[f32; 4]; 4],
    /// Mouse coordinates in physical bottom-up pixels: `xy` = current/drag, `zw` = click (offset 160).
    pub i_mouse: [f32; 4],
    /// Local wall-clock `[year, month(0..11), day(1..31), seconds_since_midnight]` (offset 176).
    pub i_date: [f32; 4],
    /// Audio sample rate (`0.0` — audio unused, offset 192).
    pub i_sample_rate: f32,
    pub(crate) pad1: [u32; 3],
    /// Current cursor `[left_x, top_y_bottom_up, width, height]` in physical pixels (offset 208).
    pub i_current_cursor: [f32; 4],
    /// Previous cursor rectangle prior to the last cursor movement/shape change (offset 224).
    pub i_previous_cursor: [f32; 4],
    /// Current cursor RGBA in linear/sRGB `0..1` (offset 240).
    pub i_current_cursor_color: [f32; 4],
    /// Previous cursor RGBA (offset 256).
    pub i_previous_cursor_color: [f32; 4],
    /// Current cursor style (`0=Block, 1=Hollow, 2=Bar, 3=Underline`, offset 272).
    pub i_current_cursor_style: i32,
    /// Previous cursor style (offset 276).
    pub i_previous_cursor_style: i32,
    /// `1` if cursor is visible and within the viewport, else `0` (offset 280).
    pub i_cursor_visible: i32,
    /// `iTime` snapshot when the cursor last moved or changed shape (offset 284).
    pub i_time_cursor_change: f32,
    /// `iTime` snapshot when pane/window focus last changed (offset 288).
    pub i_time_focus: f32,
    /// `1` if both the window is active and this terminal pane holds focus, else `0` (offset 292).
    pub i_focus: i32,
    pub(crate) pad2: [u32; 2],
    /// Resolved 256-color ANSI palette (`.rgb`, `.a = 1.0`, offset 304).
    pub i_palette: [[f32; 4]; 256],
    /// Terminal default background color (`.rgb` + effective opacity `.a`, offset 4400).
    pub i_background_color: [f32; 4],
    /// Terminal default foreground color (offset 4416).
    pub i_foreground_color: [f32; 4],
    /// Configured cursor color (offset 4432).
    pub i_cursor_color: [f32; 4],
    /// Text color drawn under solid block cursors (offset 4448).
    pub i_cursor_text: [f32; 4],
    /// Selection foreground color (offset 4464).
    pub i_selection_foreground_color: [f32; 4],
    /// Selection background color (offset 4480).
    pub i_selection_background_color: [f32; 4],
}

impl Default for GlobalsUbo {
    fn default() -> Self {
        let mut s = Self::zeroed();
        s.i_resolution = [1.0, 1.0, 1.0];
        s.i_frame_rate = 60.0;
        s.i_channel_resolution.fill([1.0, 1.0, 1.0, 0.0]);
        for entry in &mut s.i_palette {
            entry[3] = 1.0;
        }
        s.i_background_color = [0.05, 0.05, 0.06, 1.0];
        s.i_foreground_color = [0.85, 0.85, 0.85, 1.0];
        s.i_cursor_color = [0.85, 0.85, 0.85, 1.0];
        s.i_cursor_text = [0.05, 0.05, 0.06, 1.0];
        s.i_selection_foreground_color = [1.0, 1.0, 1.0, 1.0];
        s.i_selection_background_color = [0.2, 0.4, 0.6, 0.5];
        s
    }
}

const _: () = {
    assert!(std::mem::offset_of!(GlobalsUbo, i_resolution) == 0);
    assert!(std::mem::offset_of!(GlobalsUbo, i_time) == 12);
    assert!(std::mem::offset_of!(GlobalsUbo, i_time_delta) == 16);
    assert!(std::mem::offset_of!(GlobalsUbo, i_frame_rate) == 20);
    assert!(std::mem::offset_of!(GlobalsUbo, i_frame) == 24);
    assert!(std::mem::offset_of!(GlobalsUbo, i_channel_time) == 32);
    assert!(std::mem::offset_of!(GlobalsUbo, i_channel_resolution) == 96);
    assert!(std::mem::offset_of!(GlobalsUbo, i_mouse) == 160);
    assert!(std::mem::offset_of!(GlobalsUbo, i_date) == 176);
    assert!(std::mem::offset_of!(GlobalsUbo, i_sample_rate) == 192);
    assert!(std::mem::offset_of!(GlobalsUbo, i_current_cursor) == 208);
    assert!(std::mem::offset_of!(GlobalsUbo, i_previous_cursor) == 224);
    assert!(std::mem::offset_of!(GlobalsUbo, i_current_cursor_color) == 240);
    assert!(std::mem::offset_of!(GlobalsUbo, i_previous_cursor_color) == 256);
    assert!(std::mem::offset_of!(GlobalsUbo, i_current_cursor_style) == 272);
    assert!(std::mem::offset_of!(GlobalsUbo, i_previous_cursor_style) == 276);
    assert!(std::mem::offset_of!(GlobalsUbo, i_cursor_visible) == 280);
    assert!(std::mem::offset_of!(GlobalsUbo, i_time_cursor_change) == 284);
    assert!(std::mem::offset_of!(GlobalsUbo, i_time_focus) == 288);
    assert!(std::mem::offset_of!(GlobalsUbo, i_focus) == 292);
    assert!(std::mem::offset_of!(GlobalsUbo, i_palette) == 304);
    assert!(std::mem::offset_of!(GlobalsUbo, i_background_color) == 4400);
    assert!(std::mem::offset_of!(GlobalsUbo, i_foreground_color) == 4416);
    assert!(std::mem::offset_of!(GlobalsUbo, i_cursor_color) == 4432);
    assert!(std::mem::offset_of!(GlobalsUbo, i_cursor_text) == 4448);
    assert!(std::mem::offset_of!(GlobalsUbo, i_selection_foreground_color) == 4464);
    assert!(std::mem::offset_of!(GlobalsUbo, i_selection_background_color) == 4480);
    assert!(std::mem::size_of::<GlobalsUbo>() == 4496);
};

/// Boxxy-native theme, shell integration, and Claw AI telemetry UBO (`binding = 1`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct BoxxyExtUbo {
    /// Window/pane background opacity (`0.0..=1.0`; `0.0` on intermediate chain passes).
    pub i_opacity: f32,
    /// Text layer opacity (`0.0..=1.0`).
    pub i_text_opacity: f32,
    /// User brightness multiplier (`0.05..=1.0`).
    pub i_brightness: f32,
    /// `1.0` in Stage 2 Full-Content mode, `0.0` in Stage 1 Background/Cursor mode.
    pub i_full_content: f32,
    /// `iTime` snapshot of the last key press in this pane (`-1000.0` before first key).
    pub i_time_key_press: f32,
    /// Configured cursor trail duration in seconds.
    pub i_cursor_trail_duration: f32,
    /// Configured cursor glow radius in physical pixels.
    pub i_cursor_glow_radius: f32,
    /// Configured cursor glow intensity (`0.0..=1.0`).
    pub i_cursor_glow_intensity: f32,
    /// Optional user cursor-shader override color.
    pub i_cursor_shader_color: [f32; 4],
    /// `OSC 133` shell state: `[state(0=idle,1=running,2=ok,3=err), exit_code, change_time, is_running]`.
    pub i_command: [f32; 4],
    /// `OSC 9;4` progress state: `[state(0..4), fraction(0..1), active(0/1), 1.0]`.
    pub i_progress: [f32; 4],
    /// Scroll metrics: `[display_offset, screen_lines, history_size, normalized_depth]`.
    pub i_scroll: [f32; 4],
    /// `[0.0, 0.0, dpi_scale, 0.0]`; the zeros were settings of the GTK version.
    pub i_readability: [f32; 4],
    /// Active Boxxy theme primary accent RGBA.
    pub i_boxxy_accent_color: [f32; 4],
    /// Active Boxxy theme secondary RGBA.
    pub i_boxxy_secondary_color: [f32; 4],
    /// Active Boxxy theme highlight RGBA.
    pub i_boxxy_highlight_color: [f32; 4],
    /// Active Claw character signature RGBA (falls back to accent when Claw is off).
    pub i_boxxy_character_color: [f32; 4],
    /// Claw state: `[state(0=off,1=waiting,2=working,3=action,4=sleep), change_time, 0.0, 0.0]`.
    pub i_boxxy_claw_state: [f32; 4],
    /// Where the pane is in the copied window picture, in physical pixels: `[x, y, width, height]`.
    /// The compositor fills it in.
    pub screen_rect: [f32; 4],
}

impl Default for BoxxyExtUbo {
    fn default() -> Self {
        Self {
            i_opacity: 1.0,
            i_text_opacity: 1.0,
            i_brightness: 1.0,
            i_full_content: 0.0,
            i_time_key_press: -1000.0,
            i_cursor_trail_duration: 0.35,
            i_cursor_glow_radius: 48.0,
            i_cursor_glow_intensity: 0.65,
            i_cursor_shader_color: [0.486, 0.361, 1.0, 1.0],
            i_command: [0.0, 0.0, -1000.0, 0.0],
            i_progress: [0.0, 0.0, 0.0, 1.0],
            i_scroll: [0.0, 24.0, 0.0, 0.0],
            i_readability: [0.0, 0.0, 1.0, 0.0],
            i_boxxy_accent_color: [0.486, 0.361, 1.0, 1.0],
            i_boxxy_secondary_color: [0.235, 0.784, 0.706, 1.0],
            i_boxxy_highlight_color: [1.0, 0.549, 0.412, 1.0],
            i_boxxy_character_color: [0.486, 0.361, 1.0, 1.0],
            i_boxxy_claw_state: [0.0, 0.0, 0.0, 0.0],
            screen_rect: [0.0; 4],
        }
    }
}

const _: () = {
    assert!(std::mem::offset_of!(BoxxyExtUbo, i_opacity) == 0);
    assert!(std::mem::offset_of!(BoxxyExtUbo, i_time_key_press) == 16);
    assert!(std::mem::offset_of!(BoxxyExtUbo, i_cursor_shader_color) == 32);
    assert!(std::mem::offset_of!(BoxxyExtUbo, i_command) == 48);
    assert!(std::mem::offset_of!(BoxxyExtUbo, i_progress) == 64);
    assert!(std::mem::offset_of!(BoxxyExtUbo, i_scroll) == 80);
    assert!(std::mem::offset_of!(BoxxyExtUbo, i_readability) == 96);
    assert!(std::mem::offset_of!(BoxxyExtUbo, i_boxxy_accent_color) == 112);
    assert!(std::mem::offset_of!(BoxxyExtUbo, i_boxxy_secondary_color) == 128);
    assert!(std::mem::offset_of!(BoxxyExtUbo, i_boxxy_highlight_color) == 144);
    assert!(std::mem::offset_of!(BoxxyExtUbo, i_boxxy_character_color) == 160);
    assert!(std::mem::offset_of!(BoxxyExtUbo, i_boxxy_claw_state) == 176);
    assert!(std::mem::offset_of!(BoxxyExtUbo, screen_rect) == 192);
    assert!(std::mem::size_of::<BoxxyExtUbo>() == 208);
};

/// Fixed-capacity `std140` buffer backing dynamic `// control` uniforms (`binding = 2`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Pod, Zeroable)]
pub struct UserControlsUbo {
    pub slots: [[f32; 4]; 32],
}

impl Default for UserControlsUbo {
    fn default() -> Self {
        Self::zeroed()
    }
}

impl UserControlsUbo {
    #[inline]
    #[must_use]
    pub fn as_bytes(&self) -> &[u8; USER_CONTROLS_UBO_BYTES] {
        bytemuck::cast_ref(self)
    }

    #[inline]
    pub fn as_bytes_mut(&mut self) -> &mut [u8; USER_CONTROLS_UBO_BYTES] {
        bytemuck::cast_mut(self)
    }
}

const _: () = {
    assert!(std::mem::size_of::<UserControlsUbo>() == USER_CONTROLS_UBO_BYTES);
    assert!(std::mem::align_of::<UserControlsUbo>() == 4);
};
