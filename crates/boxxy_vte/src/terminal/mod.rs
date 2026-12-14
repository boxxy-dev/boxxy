pub mod backend;
pub mod headless;
mod imp;
pub mod input;
pub mod vi_controller;

use crate::engine::index::{Column, Line, Point};
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::subclass::prelude::ObjectSubclassIsExt;

pub use crate::engine::ansi::CursorShape;
pub use vi_controller::{ViModeStatus, ViVisualKind};

/// Lightweight $O(1)$ cache key identifying the exact visual output of `TerminalWidget`,
/// allowing external GPU post-processors to skip re-capturing stationary terminal frames.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Default)]
pub struct TerminalCaptureKey {
    pub generation: u64,
    pub kitty_generation: u64,
    pub display_offset: i32,
    pub palette_generation: u64,
    pub colors_generation: u64,
    pub font_generation: u64,
    pub scale_milli: u32,
    pub width: i32,
    pub height: i32,
    pub is_dimmed: bool,
    pub cursor_visible_phase: bool,
    pub cursor_hidden_by_shader: bool,
    pub draw_background: bool,
    pub is_focused: bool,
    pub selection_hash: u64,
    pub hover_hash: u64,
}

/// Zero-allocation snapshot of terminal geometry, cursor state, colors, and shell
/// integration telemetry consumed by external shader compositors.
#[derive(Clone, Copy, Debug)]
pub struct TerminalShaderTelemetry {
    pub logical_width: f32,
    pub logical_height: f32,
    pub scale: f64,
    /// Current cursor `[x, y_top_down, w, h]` in logical widget pixels.
    pub current_cursor_rect: [f32; 4],
    /// Previous cursor `[x, y_top_down, w, h]` in logical widget pixels.
    pub previous_cursor_rect: [f32; 4],
    pub current_cursor_color: [f32; 4],
    pub previous_cursor_color: [f32; 4],
    /// Style ID (`0=Block, 1=Hollow, 2=Bar, 3=Underline`).
    pub current_cursor_style: i32,
    pub previous_cursor_style: i32,
    pub cursor_visible: bool,
    pub last_cursor_change: Option<std::time::Instant>,
    pub last_keystroke: Option<std::time::Instant>,
    pub last_focus_change: Option<std::time::Instant>,
    pub has_focus: bool,
    pub background_color: [f32; 4],
    pub foreground_color: [f32; 4],
    pub configured_cursor_color: [f32; 4],
    pub cursor_text_color: [f32; 4],
    pub selection_fg_color: [f32; 4],
    pub selection_bg_color: [f32; 4],
    pub palette_generation: u64,
    pub colors_generation: u64,
    pub mouse_pos: Option<(f64, f64)>,
    pub mouse_click_pos: Option<(f64, f64)>,
    pub mouse_pressed: bool,
    /// `[display_offset, screen_lines, history_size, normalized_depth]`.
    pub scroll_metrics: [f32; 4],
    /// `(state: 0=idle,1=running,2=ok,3=err, exit_code, change_instant)`.
    pub osc133_command: (u8, i32, Option<std::time::Instant>),
    /// `(state: 0..4, progress_pct: 0..100)`.
    pub osc9_progress: (u8, u8),
    pub is_alt_screen: bool,
}

glib::wrapper! {
    pub struct TerminalWidget(ObjectSubclass<imp::TerminalWidget>)
        @extends gtk4::Widget,
        // gtk::Scrollable tells ScrolledWindow to give us the full allocation
        // and drive our vadjustment/hadjustment properties directly, instead
        // of wrapping us in an invisible Viewport.
        @implements gtk4::Accessible, gtk4::Buildable, gtk4::ConstraintTarget,
                    gtk4::Scrollable;
}

impl TerminalWidget {
    pub fn new() -> Self {
        glib::Object::builder().build()
    }

    pub fn spawn_async(&self, working_dir: Option<&str>, command: &[&str]) {
        self.imp().spawn(working_dir, command);
    }

    pub fn attach_pty(&self, master_fd: impl Into<std::os::unix::io::OwnedFd>) {
        self.imp().attach_pty(master_fd.into());
    }

    pub fn attach_pty_with_replay(
        &self,
        master_fd: impl Into<std::os::unix::io::OwnedFd>,
        replay_bytes: Vec<u8>,
    ) {
        self.imp()
            .attach_pty_with_replay(master_fd.into(), replay_bytes);
    }

    /// Snapshots the current lock-free terminal viewport directly into `snapshot`
    /// without relying on GTK's cached widget `GskRenderNode` (which is cleared to
    /// `None` whenever `queue_draw()` is pending between VSync frames, e.g. during
    /// continuous TUI redraws like `top` or cursor blinks).
    pub fn snapshot_terminal_content(&self, snapshot: &gtk4::Snapshot) {
        self.imp().paint_snapshot(snapshot);
    }

    /// Immediately shuts down the background PTY `EventLoop` task and closes
    /// this widget's `master_fd` handle so a closed or detached pane never
    /// continues reading from the PTY.
    pub fn detach_pty(&self) {
        self.imp().detach_pty();
    }

    pub fn copy_clipboard(&self) {
        self.imp().copy_clipboard();
    }

    pub fn copy_last_command_output(&self) {
        if let Some(backend) = self.imp().backend.borrow().as_ref() {
            backend.copy_last_command_output(crate::engine::term::ClipboardType::Clipboard);
        }
    }

    pub fn scroll_to_prev_prompt(&self) {
        if let Some(backend) = self.imp().backend.borrow().as_ref() {
            backend.scroll_to_prompt(crate::engine::index::Direction::Left);
        }
    }

    pub fn scroll_to_next_prompt(&self) {
        if let Some(backend) = self.imp().backend.borrow().as_ref() {
            backend.scroll_to_prompt(crate::engine::index::Direction::Right);
        }
    }

    pub fn paste_clipboard(&self) {
        self.imp().paste_clipboard();
    }

    pub fn has_clipboard_text(&self) -> bool {
        self.imp().has_clipboard_text()
    }

    pub fn paste_text(&self, text: &str) {
        self.imp().paste_text(text);
    }

    pub fn has_selection(&self) -> bool {
        self.imp().has_selection()
    }

    pub fn selected_text(&self) -> Option<String> {
        self.imp().selected_text()
    }

    pub fn clear_scrollback(&self) {
        if let Some(backend) = self.imp().backend.borrow().as_ref() {
            backend.clear_scrollback();
            self.queue_draw();
        }
    }

    pub fn reset_terminal(&self) {
        self.exit_vi_mode();
        let imp = self.imp();
        imp.last_osc52_text.replace(None);
        imp.osc52_clipboard_fallback.replace(None);
        imp.tui_drag_start.set(None);
        imp.tui_drag_end.set(None);
        if let Some(backend) = imp.backend.borrow().as_ref() {
            backend.reset_state();
            self.queue_draw();
        }
    }

    pub async fn dump_buffer(&self, include_scrollback: bool) -> Option<String> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let sent = if let Some(backend) = self.imp().backend.borrow().as_ref() {
            backend
                .notifier
                .0
                .send(crate::engine::event_loop::Msg::DumpBuffer(
                    include_scrollback,
                    tx,
                ))
                .is_ok()
        } else {
            false
        };
        if sent { rx.await.ok() } else { None }
    }

    pub fn export_ansi_snapshot(&self) -> Vec<u8> {
        self.imp().export_ansi_snapshot()
    }

    pub fn select_all(&self) {
        if let Some(backend) = self.imp().backend.borrow().as_ref() {
            let state = backend.render_state.load();
            if state.columns == 0 || state.screen_lines == 0 {
                return;
            }
            backend.select_all();
            backend.copy_selection(crate::engine::term::ClipboardType::Selection);
            self.queue_draw();
        }
    }

    pub fn column_count(&self) -> usize {
        if let Some(backend) = self.imp().backend.borrow().as_ref() {
            backend.render_state.load().columns
        } else {
            80
        }
    }

    pub fn row_count(&self) -> usize {
        if let Some(backend) = self.imp().backend.borrow().as_ref() {
            backend.render_state.load().screen_lines
        } else {
            24
        }
    }

    // Stubs for VTE compatibility
    pub fn set_cursor_blink_mode(&self, mode: bool) {
        let imp = self.imp();
        imp.cursor_blinking.set(mode);
        if mode {
            self.start_cursor_blink();
        } else {
            self.stop_cursor_blink();
            imp.cursor_visible.set(true);
            if imp.is_effectively_visible(self) {
                self.queue_draw();
            }
        }
    }

    pub(crate) fn start_cursor_blink(&self) {
        let imp = self.imp();
        self.stop_cursor_blink();

        // Immediately make the cursor visible when starting/resetting the blink timer
        imp.cursor_visible.set(true);
        if !imp.is_effectively_visible(self) {
            return;
        }
        self.queue_draw();

        if imp.cursor_blinking.get() && self.has_focus() {
            let obj_weak = self.downgrade();
            let source_id =
                glib::timeout_add_local(std::time::Duration::from_millis(600), move || {
                    let Some(obj) = obj_weak.upgrade() else {
                        return glib::ControlFlow::Break;
                    };
                    let imp = obj.imp();
                    if !obj.has_focus() || !imp.is_effectively_visible(&obj) {
                        imp.cursor_visible.set(true);
                        let _ = imp.cursor_blink_id.borrow_mut().take();
                        return glib::ControlFlow::Break;
                    }
                    imp.cursor_visible.set(!imp.cursor_visible.get());

                    // Only queue a redraw if the cursor is actually visible and blinking
                    // (e.g. skip wakeups when hidden by DECTCEM `?25l` or set to steady by DECSCUSR).
                    let should_draw = imp
                        .backend
                        .borrow()
                        .as_ref()
                        .map(|b| {
                            let state = b.render_state.load();
                            let is_vi = state.mode.contains(crate::engine::term::TermMode::VI);
                            let shown = state
                                .mode
                                .contains(crate::engine::term::TermMode::SHOW_CURSOR);
                            let blinking = state
                                .cursor_style
                                .map(|s| s.blinking)
                                .unwrap_or_else(|| imp.cursor_blinking.get());
                            !is_vi && shown && blinking
                        })
                        .unwrap_or(true);
                    if should_draw {
                        obj.queue_draw();
                    }
                    glib::ControlFlow::Continue
                });
            imp.cursor_blink_id.replace(Some(source_id));
        }
    }

    pub(crate) fn stop_cursor_blink(&self) {
        let imp = self.imp();
        if let Some(source_id) = imp.cursor_blink_id.borrow_mut().take() {
            source_id.remove();
        }
    }
    pub fn set_mouse_autohide(&self, autohide: bool) {
        let imp = self.imp();
        imp.mouse_autohide.set(autohide);
        if !autohide && imp.pointer_hidden_by_typing.replace(false) {
            imp.refresh_mouse_cursor(self);
        }
    }

    pub fn set_scroll_on_output(&self, scroll: bool) {
        self.imp().scroll_on_output.set(scroll);
    }

    pub fn set_scroll_on_keystroke(&self, scroll: bool) {
        self.imp().scroll_on_keystroke.set(scroll);
    }
    /// Enable OSC 8 hyperlink support and register the built-in URL / path
    /// matchers so that `check_match_at` works without any extra setup.
    pub fn set_allow_hyperlink(&self, allow: bool) {
        if !allow {
            return;
        }

        // Only register defaults once (guard via next_match_tag still being 1).
        let imp = self.imp();
        if imp.next_match_tag.get() > 1 {
            return;
        }

        // Reuse process-wide compiled regexes (`Regex::clone` is an O(1) `Arc` clone) so
        // creating new terminal tabs or splits never recompiles Unicode NFAs on the GTK thread.
        let mut rules = imp.match_rules.borrow_mut();
        for re in builtin_match_regexes() {
            let tag = imp.next_match_tag.get();
            imp.next_match_tag.set(tag + 1);
            rules.push(imp::MatchRule {
                id: tag,
                regex: re.clone(),
                cursor_name: String::from("pointer"),
            });
        }
    }
    pub fn set_font(&self, font: Option<&gtk4::pango::FontDescription>) {
        let imp = self.imp();
        imp.font_desc.replace(font.cloned());
        imp.invalidate_font_metrics();
        self.queue_resize();
    }
    pub fn set_cell_height_scale(&self, scale: f64) {
        let imp = self.imp();
        if (imp.cell_height_scale.get() - scale).abs() > f64::EPSILON {
            imp.cell_height_scale.set(scale);
            imp.invalidate_font_metrics();
            self.queue_resize();
        }
    }

    pub fn set_cell_width_scale(&self, scale: f64) {
        let imp = self.imp();
        if (imp.cell_width_scale.get() - scale).abs() > f64::EPSILON {
            imp.cell_width_scale.set(scale);
            imp.invalidate_font_metrics();
            self.queue_resize();
        }
    }
    pub fn set_cursor_shape(&self, shape: crate::engine::ansi::CursorShape) {
        let imp = self.imp();
        imp.cursor_shape.set(shape);
        self.queue_draw();
    }
    pub fn set_padding(&self, padding: f32) {
        let imp = self.imp();
        if (imp.padding.get() - padding).abs() > f32::EPSILON {
            imp.padding.set(padding);
            self.queue_resize();
        }
    }

    pub fn set_show_grid(&self, show: bool) {
        let imp = self.imp();
        imp.show_grid.set(show);
        self.queue_draw();
    }

    pub fn set_invert_scroll(&self, invert: bool) {
        self.imp().invert_scroll.set(invert);
    }

    pub fn set_dimmed(&self, dimmed: bool) {
        self.imp().set_dimmed(dimmed);
    }

    pub fn set_frosted_glass(&self, enabled: bool) {
        let imp = self.imp();
        if imp.frosted_glass.get() != enabled {
            imp.frosted_glass.set(enabled);
            self.queue_draw();
        }
    }

    /// Controls whether `TerminalWidget` paints its solid default background fill.
    ///
    /// Disabled when a Stage 1 background shader or `transparent_backdrop` post-processor
    /// renders beneath crisp native terminal text.
    pub fn set_draw_background(&self, draw: bool) {
        let imp = self.imp();
        if imp.draw_background.get() != draw {
            imp.draw_background.set(draw);
            self.queue_draw();
        }
    }

    /// Controls whether `TerminalWidget` suppresses its built-in GSK cursor overlay
    /// because an active cursor shader owns cursor rendering.
    pub fn set_cursor_hidden_by_shader(&self, hidden: bool) {
        let imp = self.imp();
        if imp.cursor_hidden_by_shader.get() != hidden {
            imp.cursor_hidden_by_shader.set(hidden);
            self.queue_draw();
        }
    }

    /// Registers an optional listener fired on keystrokes, cursor jumps, focus transitions,
    /// and `OSC 133` command state changes so event-driven shaders can wake immediately.
    pub fn on_shader_event_wake<F: Fn() + 'static>(&self, f: Option<F>) {
        self.imp()
            .shader_event_wake_cb
            .replace(f.map(|cb| Box::new(cb) as imp::ShaderEventWakeCallback));
    }

    /// Computes an $O(1)$ fingerprint of the terminal's current visual output.
    pub fn shader_capture_key(&self) -> TerminalCaptureKey {
        use std::hash::{Hash, Hasher};
        let imp = self.imp();
        let mut sel_hasher = std::collections::hash_map::DefaultHasher::new();
        let mut hover_hasher = std::collections::hash_map::DefaultHasher::new();

        if let Some(ref uri) = *imp.hovered_hyperlink.borrow() {
            uri.hash(&mut hover_hasher);
        }
        imp.hovered_regex_match.get().hash(&mut hover_hasher);
        if let Some(ref q) = *imp.search_query.borrow() {
            q.hash(&mut hover_hasher);
            imp.search_case_sensitive.get().hash(&mut hover_hasher);
        }

        let (generation, kitty_generation, display_offset, colors_generation) =
            if let Some(backend) = imp.backend.borrow().as_ref() {
                let state = backend.render_state.load();
                if let Some(r) = state.selection_range {
                    (
                        r.start.line.0,
                        r.start.column.0,
                        r.end.line.0,
                        r.end.column.0,
                        r.is_block,
                    )
                        .hash(&mut sel_hasher);
                }
                if state.mode.contains(crate::engine::term::TermMode::VI) {
                    (state.vi_cursor_point.line.0, state.vi_cursor_point.column.0)
                        .hash(&mut sel_hasher);
                }
                (
                    state.generation,
                    state.kitty_generation,
                    state.display_offset,
                    state.colors_generation,
                )
            } else {
                (0, 0, 0, 0)
            };

        TerminalCaptureKey {
            generation,
            kitty_generation,
            display_offset,
            palette_generation: imp.palette_generation.get(),
            colors_generation,
            font_generation: imp.font_generation.get(),
            scale_milli: imp.scale_milli(self),
            width: self.width(),
            height: self.height(),
            is_dimmed: imp.is_dimmed.get(),
            cursor_visible_phase: imp.cursor_visible.get(),
            cursor_hidden_by_shader: imp.cursor_hidden_by_shader.get(),
            draw_background: imp.draw_background.get() && !imp.frosted_glass.get(),
            is_focused: self.has_focus(),
            selection_hash: sel_hasher.finish(),
            hover_hash: hover_hasher.finish(),
        }
    }

    /// Writes the active 256-color ANSI palette (merging `OSC 4` dynamic color overrides)
    /// into `out`.
    pub fn write_resolved_palette(&self, out: &mut [[f32; 4]; 256]) {
        let imp = self.imp();
        let palette = imp.palette.borrow();
        let state_guard = imp
            .backend
            .borrow()
            .as_ref()
            .map(|b| b.render_state.load_full());
        let custom = state_guard
            .as_deref()
            .and_then(|s| s.custom_colors.as_deref());

        for (idx, slot) in out.iter_mut().enumerate() {
            if let Some(rgb) = custom.and_then(|c| c.get(idx)) {
                *slot = [
                    f32::from(rgb.r) / 255.0,
                    f32::from(rgb.g) / 255.0,
                    f32::from(rgb.b) / 255.0,
                    1.0,
                ];
            } else if let Some(rgba) = palette.get(idx) {
                *slot = [rgba.red(), rgba.green(), rgba.blue(), 1.0];
            } else {
                *slot = [0.0, 0.0, 0.0, 1.0];
            }
        }
    }

    /// Collects current cursor, color, scroll, mouse, and shell-integration telemetry
    /// in $O(1)$ without locking the PTY parser thread.
    pub fn shader_telemetry(&self) -> TerminalShaderTelemetry {
        let imp = self.imp();
        let rgba_arr = |c: gtk4::gdk::RGBA| [c.red(), c.green(), c.blue(), c.alpha()];
        let bg = self.background_color();
        let fg = self.foreground_color();
        let cfg_cursor = (*imp.cursor_color.borrow()).unwrap_or(fg);

        let mut cursor_visible = false;
        let mut colors_generation = 0u64;
        let mut scroll_metrics = [0.0, 24.0, 0.0, 0.0];
        let mut is_alt_screen = false;
        let mut cur_rect = imp.current_cursor_rect.get();

        if let Some(backend) = imp.backend.borrow().as_ref() {
            let state = backend.render_state.load();
            colors_generation = state.colors_generation;
            is_alt_screen = state.is_alt_screen;
            let history = state.total_lines.saturating_sub(state.screen_lines);
            let norm_scroll = if history > 0 {
                (state.display_offset as f32 / history as f32).clamp(0.0, 1.0)
            } else {
                0.0
            };
            scroll_metrics = [
                state.display_offset as f32,
                state.screen_lines as f32,
                history as f32,
                norm_scroll,
            ];

            let is_vi = state.mode.contains(crate::engine::term::TermMode::VI);
            let shape = if is_vi {
                crate::engine::ansi::CursorShape::Block
            } else {
                state
                    .cursor_style
                    .map_or_else(|| imp.cursor_shape.get(), |s| s.shape)
            };
            let cp = if is_vi {
                state.vi_cursor_point
            } else {
                state.cursor_point
            };
            let cr = cp.line.0 + state.display_offset;
            if (is_vi
                || state
                    .mode
                    .contains(crate::engine::term::TermMode::SHOW_CURSOR))
                && shape != crate::engine::ansi::CursorShape::Hidden
                && cr >= 0
                && cr < state.screen_lines as i32
            {
                cursor_visible = true;
                if cur_rect[2] <= 0.0 {
                    let (cw, ch) = imp.get_char_size(self);
                    let pad = imp.padding.get();
                    cur_rect = [
                        pad + cp.column.0 as f32 * cw as f32,
                        pad + cr as f32 * ch as f32,
                        cw as f32,
                        ch as f32,
                    ];
                }
            }
        }

        let prev_rect = {
            let p = imp.previous_cursor_rect.get();
            if p[2] > 0.0 { p } else { cur_rect }
        };

        TerminalShaderTelemetry {
            logical_width: (self.width() as f32).max(1.0),
            logical_height: (self.height() as f32).max(1.0),
            scale: imp.fractional_scale(self),
            current_cursor_rect: cur_rect,
            previous_cursor_rect: prev_rect,
            current_cursor_color: imp.current_cursor_rgba.get(),
            previous_cursor_color: imp.previous_cursor_rgba.get(),
            current_cursor_style: imp.current_cursor_style.get(),
            previous_cursor_style: imp.previous_cursor_style.get(),
            cursor_visible,
            last_cursor_change: imp.last_cursor_change_instant.get(),
            last_keystroke: imp.last_keystroke_instant.get(),
            last_focus_change: imp.last_focus_instant.get(),
            has_focus: self.has_focus(),
            background_color: rgba_arr(bg),
            foreground_color: rgba_arr(fg),
            configured_cursor_color: rgba_arr(cfg_cursor),
            cursor_text_color: [bg.red(), bg.green(), bg.blue(), 1.0],
            selection_fg_color: [1.0, 1.0, 1.0, 1.0],
            selection_bg_color: [0.2, 0.4, 0.6, 0.5],
            palette_generation: imp.palette_generation.get(),
            colors_generation,
            mouse_pos: imp.mouse_pos.get(),
            mouse_click_pos: imp.drag_start_pos.get(),
            mouse_pressed: imp.mouse_pressed.get(),
            scroll_metrics,
            osc133_command: imp.osc133_shader_state.get(),
            osc9_progress: imp.osc9_shader_progress.get(),
            is_alt_screen,
        }
    }

    pub fn foreground_color(&self) -> gtk4::gdk::RGBA {
        (*self.imp().fg_color.borrow())
            .unwrap_or_else(|| gtk4::gdk::RGBA::new(0.85, 0.85, 0.85, 1.0))
    }

    pub fn background_color(&self) -> gtk4::gdk::RGBA {
        (*self.imp().bg_color.borrow())
            .unwrap_or_else(|| gtk4::gdk::RGBA::new(0.08, 0.08, 0.1, 1.0))
    }

    pub fn set_colors(
        &self,
        fg: Option<&gtk4::gdk::RGBA>,
        bg: Option<&gtk4::gdk::RGBA>,
        palette: &[&gtk4::gdk::RGBA],
    ) {
        let imp = self.imp();
        let prev_bg = *imp.bg_color.borrow();
        imp.fg_color.replace(fg.copied());
        imp.bg_color.replace(bg.copied());

        // If the application subscribed to DECSET 2031 (Color Scheme Updates) and the
        // background luminance crossed the dark/light threshold, notify the PTY live.
        if let Some(new_bg) = bg {
            let to_rgb = |rgba: gtk4::gdk::RGBA| crate::engine::ansi::Rgb {
                r: (rgba.red() * 255.0).round() as u8,
                g: (rgba.green() * 255.0).round() as u8,
                b: (rgba.blue() * 255.0).round() as u8,
            };
            let new_rgb = to_rgb(*new_bg);
            let new_dark = crate::engine::term::is_dark_rgb(new_rgb);
            let prev_dark = prev_bg.map(|p| crate::engine::term::is_dark_rgb(to_rgb(p)));
            if prev_dark != Some(new_dark)
                && let Some(backend) = imp.backend.borrow().as_ref()
                && backend
                    .render_state
                    .load()
                    .mode
                    .contains(crate::engine::term::TermMode::COLOR_SCHEME_UPDATES)
            {
                let report = crate::engine::term::color_scheme_report(new_rgb);
                backend.write_to_pty(report.as_bytes().to_vec());
            }
        }

        // ── Pre-compute the full 256-color palette ───────────────────────────
        // We generate the entire XTerm-compatible color space ahead of time.
        // This allows the render loop to perform O(1) array lookups instead of
        // recalculating RGB values for every character cell in every frame.
        let mut full_palette: Vec<gtk4::gdk::RGBA> = Vec::with_capacity(256);

        // 0-15: Standard and high-intensity theme colors (ANSI 16)
        for i in 0..16 {
            if i < palette.len() {
                full_palette.push(*palette[i]);
            } else {
                full_palette.push(gtk4::gdk::RGBA::BLACK); // Fallback if theme is incomplete
            }
        }

        // 16-231: 6x6x6 RGB color cube (Extended ANSI)
        // These are mathematically derived colors used by many CLI tools.
        for i in 0..216 {
            let r = (i / 36) as f32 / 5.0;
            let g = ((i / 6) % 6) as f32 / 5.0;
            let b = (i % 6) as f32 / 5.0;
            full_palette.push(gtk4::gdk::RGBA::new(r, g, b, 1.0));
        }

        // 232-255: 24-step grayscale ramp
        // Fine-grained gray shades from near-black to near-white.
        for i in 0..24 {
            let v = (i as f32 * 10.0 + 8.0) / 255.0;
            full_palette.push(gtk4::gdk::RGBA::new(v, v, v, 1.0));
        }

        imp.palette.replace(full_palette);
        imp.palette_generation
            .set(imp.palette_generation.get().wrapping_add(1));
        imp.invalidate_row_cache();
        self.queue_draw();
    }
    pub fn set_color_cursor(&self, color: Option<&gtk4::gdk::RGBA>) {
        let imp = self.imp();
        imp.cursor_color.replace(color.copied());
        imp.palette_generation
            .set(imp.palette_generation.get().wrapping_add(1));
        self.queue_draw();
    }

    /// Returns the exact pixel rectangle of the cursor relative to the widget's top-left corner.
    pub fn get_cursor_rect(&self) -> Option<gtk4::graphene::Rect> {
        let imp = self.imp();
        let backend = imp.backend.borrow();
        let backend = backend.as_ref()?;
        let state = backend.render_state.load();

        let display_offset = state.display_offset;
        let cp = state.cursor_point;
        let cr = cp.line.0 + display_offset;

        if cr >= 0 && cr < state.screen_lines as i32 {
            let (char_width, char_height) = imp.get_char_size(self);
            let padding = imp.padding.get() as f64;
            let x = (cp.column.0 as f64 * char_width + padding) as f32;
            let y = (cr as f64 * char_height + padding) as f32;
            Some(gtk4::graphene::Rect::new(
                x,
                y,
                char_width as f32,
                char_height as f32,
            ))
        } else {
            None
        }
    }
    // ── OSC 8 hyperlink detection ─────────────────────────────────────────────

    /// Return the OSC 8 URI attached to the terminal cell at pixel position
    /// `(x, y)`, or `None` if the cell carries no hyperlink.
    pub fn check_hyperlink_at(&self, x: f64, y: f64) -> Option<String> {
        let imp = self.imp();
        let backend_ref = imp.backend.borrow();
        let backend = backend_ref.as_ref()?;
        let state = backend.render_state.load();

        let char_size = imp.get_char_size(self);
        let padding = imp.padding.get() as f64;
        let col = ((x - padding) / char_size.0).floor() as isize;
        let row = ((y - padding) / char_size.1).floor() as isize;

        if row < 0
            || col < 0
            || (row as usize) >= state.screen_lines
            || (col as usize) >= state.columns
        {
            return None;
        }
        let (col, row) = (col as usize, row as usize);

        let display_offset = state.display_offset;
        let point = Point::new(Line(row as i32 - display_offset), Column(col));
        state.cell(point).hyperlink().map(|h| h.uri().to_string())
    }

    // ── Regex match detection ─────────────────────────────────────────────────

    /// Return the regex-matched text at pixel position `(x, y)` together with
    /// the tag ID of the rule that matched and its `(row, start_col, end_col)`
    /// span, or `(None, 0, None)` if no rule matched.
    pub fn check_match_at(
        &self,
        x: f64,
        y: f64,
    ) -> (Option<String>, i32, Option<(usize, usize, usize)>) {
        let imp = self.imp();
        let backend_ref = imp.backend.borrow();
        let Some(backend) = backend_ref.as_ref() else {
            return (None, 0, None);
        };
        let state = backend.render_state.load();

        let char_size = imp.get_char_size(self);
        let padding = imp.padding.get() as f64;
        let col = ((x - padding) / char_size.0).floor() as isize;
        let row = ((y - padding) / char_size.1).floor() as isize;

        if row < 0
            || col < 0
            || (row as usize) >= state.screen_lines
            || (col as usize) >= state.columns
        {
            return (None, 0, None);
        }
        let (col, row) = (col as usize, row as usize);

        let row_start = row * state.columns;
        let row_end = row_start + state.columns;
        let Some(row_cells) = state.cells.get(row_start..row_end) else {
            return (None, 0, None);
        };

        let rules = imp.match_rules.borrow();
        match_row_cells(row_cells, row, col, &rules)
    }

    // ── Regex rule registration ───────────────────────────────────────────────

    /// Register a new regex pattern and return its tag ID (≥ 1).
    ///
    /// `flags` is a bitmask compatible with PCRE2 flags used by the VTE shim:
    ///   - bit 3 (`0x08`) → case-insensitive (`(?i)` prefix).
    ///
    /// Returns `0` if the pattern fails to compile.
    pub fn add_match_regex_str(&self, pattern: &str, flags: u32) -> i32 {
        let imp = self.imp();

        let case_insensitive = (flags & 0x08) != 0;
        let built = regex::RegexBuilder::new(pattern)
            .case_insensitive(case_insensitive)
            .size_limit(1 << 20)
            .build();

        match built {
            Ok(re) => {
                let tag = imp.next_match_tag.get();
                imp.next_match_tag.set(tag + 1);
                imp.match_rules.borrow_mut().push(imp::MatchRule {
                    id: tag,
                    regex: re,
                    cursor_name: String::from("pointer"),
                });
                tag
            }
            Err(e) => {
                log::warn!(
                    "add_match_regex_str: failed to compile {:?}: {}",
                    pattern,
                    e
                );
                0
            }
        }
    }

    /// Update the cursor name shown for an existing match tag.
    pub fn match_set_cursor_name(&self, tag: i32, name: &str) {
        let imp = self.imp();
        let mut rules = imp.match_rules.borrow_mut();
        if let Some(rule) = rules.iter_mut().find(|r| r.id == tag) {
            rule.cursor_name = name.to_string();
        }
    }

    // ── Terminal event callbacks ──────────────────────────────────────────────

    /// Register a callback that is invoked on the GTK main loop whenever the
    /// shell sets a new window title (OSC 0 / OSC 2).
    /// Only one callback is stored; calling this again replaces the previous one.
    pub fn on_title_changed<F: Fn(String) + 'static>(&self, f: F) {
        self.imp().title_callback.replace(Some(Box::new(f)));
    }

    /// Register a callback that is invoked when the child process's current
    /// working directory changes.
    ///
    /// Detection works by reading `/proc/{child_pid}/cwd` each time the shell
    /// emits a title event.  This is accurate on native Linux; on Flatpak the
    /// child is `host-spawn`, whose CWD does not follow `cd` commands inside
    /// the host shell, so callers should skip this on Flatpak builds.
    pub fn on_cwd_changed<F: Fn(String) + 'static>(&self, f: F) {
        self.imp().cwd_callback.replace(Some(Box::new(f)));
    }

    /// Register a callback that is invoked whenever an OSC 9;4 progress event is emitted.
    pub fn on_progress_changed<F: Fn(u8, u8) + 'static>(&self, f: F) {
        self.imp().progress_callback.replace(Some(Box::new(f)));
    }

    /// Register a callback that is invoked whenever the terminal bell fires.
    pub fn on_bell<F: Fn() + 'static>(&self, f: F) {
        self.imp().bell_callback.replace(Some(Box::new(f)));
    }

    /// Register a callback that is invoked when the child shell process exits.
    /// The argument is the exit status code reported by the process.
    pub fn on_exit<F: Fn(i32) + 'static>(&self, f: F) {
        self.imp().exit_callback.replace(Some(Box::new(f)));
    }

    pub fn on_osc_133_a<F: Fn() + 'static>(&self, f: F) {
        self.imp().osc_133_a_callback.replace(Some(Box::new(f)));
    }

    pub fn on_osc_133_b<F: Fn() + 'static>(&self, f: F) {
        self.imp().osc_133_b_callback.replace(Some(Box::new(f)));
    }

    pub fn is_alt_screen(&self) -> bool {
        if let Some(backend) = self.imp().backend.borrow().as_ref() {
            backend.is_alt_screen()
        } else {
            false
        }
    }

    pub fn on_alt_screen_changed<F: Fn(bool) + 'static>(&self, f: F) {
        self.imp().alt_screen_callback.replace(Some(Box::new(f)));
    }

    /// Returns true when the running application has enabled any mouse
    /// reporting mode (1000/1002/1003).  Used to decide who owns mouse events.
    pub fn is_mouse_mode(&self) -> bool {
        if let Some(backend) = self.imp().backend.borrow().as_ref() {
            backend
                .render_state
                .load()
                .mode
                .intersects(crate::engine::term::TermMode::MOUSE_MODE)
        } else {
            false
        }
    }

    pub fn on_osc_133_c<F: Fn() + 'static>(&self, f: F) {
        self.imp().osc_133_c_callback.replace(Some(Box::new(f)));
    }

    pub fn on_osc_133_d<F: Fn(Option<i32>) + 'static>(&self, f: F) {
        self.imp().osc_133_d_callback.replace(Some(Box::new(f)));
    }

    /// Register a callback invoked when the terminal engine decides the
    /// terminal (not the running app) owns a right-click event.  The arguments
    /// are the pixel coordinates of the click within the widget.
    pub fn on_context_menu<F: Fn(f64, f64) + 'static>(&self, f: F) {
        self.imp().context_menu_callback.replace(Some(Box::new(f)));
    }

    /// Return the current working directory of the child process by reading
    /// `/proc/{pid}/cwd`, or `None` if unavailable (Flatpak, process already
    /// exited, or `/proc` not mounted).
    pub fn cwd(&self) -> Option<String> {
        self.imp().backend.borrow().as_ref().and_then(|b| b.cwd())
    }

    pub fn paste_primary(&self) {
        let primary = self.display().primary_clipboard();
        let fallback_cb = self.clipboard();
        let osc52_fallback = self.imp().osc52_clipboard_fallback.borrow().clone();
        let obj_weak = self.downgrade();
        glib::spawn_future_local(async move {
            let text_opt = match imp::clipboard::read_clipboard_text_resilient(&primary, None).await
            {
                Some(text) if !text.is_empty() => Some(text),
                _ => imp::clipboard::read_clipboard_text_resilient(&fallback_cb, osc52_fallback)
                    .await
                    .filter(|t| !t.is_empty()),
            };
            if let Some(text) = text_opt {
                log::info!(
                    "Terminal: Pasting text from PRIMARY/fallback, len={}",
                    text.len()
                );
                if let Some(widget) = obj_weak.upgrade() {
                    widget.imp().paste_text(text.as_str());
                }
            } else {
                log::warn!("Terminal: PRIMARY paste failed or empty");
            }
        });
    }

    /// Write raw bytes directly into the PTY (injects input into the terminal).
    pub fn write_all(&self, bytes: Vec<u8>) {
        if let Some(backend) = self.imp().backend.borrow().as_ref() {
            backend.write_to_pty(bytes);
        }
    }

    pub fn search_set_regex(&self, regex: Option<&str>, flags: u32) {
        let imp = self.imp();
        if let Some(r) = regex {
            let case_sensitive = (flags & 0x00000008) == 0; // PCRE2_CASELESS
            let changed = imp.search_query.borrow().as_deref() != Some(r)
                || imp.search_literal.borrow().is_some()
                || imp.search_case_sensitive.get() != case_sensitive;
            if changed {
                imp.search_query.replace(Some(r.to_string()));
                imp.search_literal.replace(None);
                imp.search_case_sensitive.set(case_sensitive);
                if !self.is_vi_mode()
                    && let Some(backend) = imp.backend.borrow().as_ref()
                {
                    backend.clear_selection();
                }
                self.queue_draw();
            }
        } else {
            let had_query = imp.search_query.replace(None).is_some();
            imp.search_literal.replace(None);
            if !self.is_vi_mode()
                && let Some(backend) = imp.backend.borrow().as_ref()
            {
                backend.clear_selection();
            }
            if had_query {
                self.queue_draw();
            }
        }
    }

    /// Sets a plain literal substring query so viewport highlighting can use
    /// the zero-regex SIMD `memchr::memmem` fast path while keeping `escaped_regex`
    /// ready for full-scrollback `Enter` / `^` / `v` navigation.
    pub fn search_set_literal(&self, literal: &str, escaped_regex: &str, case_sensitive: bool) {
        if literal.is_empty() {
            self.search_set_regex(None, 0);
            return;
        }
        let imp = self.imp();
        let changed = imp.search_literal.borrow().as_deref() != Some(literal)
            || imp.search_query.borrow().as_deref() != Some(escaped_regex)
            || imp.search_case_sensitive.get() != case_sensitive;
        if changed {
            imp.search_query.replace(Some(escaped_regex.to_string()));
            imp.search_literal.replace(Some(literal.to_string()));
            imp.search_case_sensitive.set(case_sensitive);
            if !self.is_vi_mode()
                && let Some(backend) = imp.backend.borrow().as_ref()
            {
                backend.clear_selection();
            }
            self.queue_draw();
        }
    }

    /// Clears any active viewport search highlight without altering terminal selection.
    pub fn clear_search_highlight(&self) {
        let imp = self.imp();
        let had_query = imp.search_query.replace(None).is_some();
        let had_lit = imp.search_literal.replace(None).is_some();
        if had_query || had_lit {
            self.queue_draw();
        }
    }

    pub fn search_set_wrap_around(&self, wrap: bool) {
        self.imp().search_wrap_around.set(wrap);
    }

    pub fn search_find_next(&self) {
        self.imp().search(crate::engine::index::Direction::Right);
    }

    pub fn search_find_previous(&self) {
        self.imp().search(crate::engine::index::Direction::Left);
    }

    // ─── Vi / Copy Mode ──────────────────────────────────────────────────────

    /// Returns `true` when Vi/Copy Mode is currently active on this terminal.
    #[must_use]
    pub fn is_vi_mode(&self) -> bool {
        self.imp().vi_controller.borrow().is_active()
    }

    /// Returns `true` when Vi/Copy Mode is active with a visual selection (`v`/`V`/`Ctrl+v`).
    #[must_use]
    pub fn is_vi_visual(&self) -> bool {
        self.imp().vi_controller.borrow().is_visual()
    }

    /// Toggle Vi/Copy Mode on or off.
    pub fn toggle_vi_mode(&self) {
        self.imp().im_context.borrow().reset();
        let action = self.imp().vi_controller.borrow_mut().toggle();
        if let Some(backend) = self.imp().backend.borrow().as_ref() {
            backend.vi_action(action);
        }
        self.notify_vi_mode_changed();
        self.queue_draw();
    }

    /// Explicitly exit Vi/Copy Mode if active.
    pub fn exit_vi_mode(&self) {
        if !self.is_vi_mode() {
            return;
        }
        let action = self.imp().vi_controller.borrow_mut().exit();
        if let Some(backend) = self.imp().backend.borrow().as_ref() {
            backend.vi_action(action);
        }
        self.notify_vi_mode_changed();
        self.queue_draw();
    }

    /// Register a callback fired whenever Vi mode activates, deactivates, switches
    /// visual flavor, or updates pending count/prefix keys.
    pub fn on_vi_mode_changed<F: Fn(ViModeStatus) + 'static>(&self, f: F) {
        self.imp().vi_mode_callback.replace(Some(Box::new(f)));
    }

    /// Register a callback fired when `/` or `?` is pressed in Vi mode.
    pub fn on_vi_search<F: Fn(bool) + 'static>(&self, f: F) {
        self.imp().vi_search_callback.replace(Some(Box::new(f)));
    }

    /// Register a callback fired when `a` is pressed in Vi mode to send the active
    /// selection or OSC 133 command block to Ask Boxxy-Claw.
    pub fn on_vi_ask_claw<F: Fn(String) + 'static>(&self, f: F) {
        self.imp().vi_ask_claw_callback.replace(Some(Box::new(f)));
    }

    /// Record the direction of a search started from the search bar so `n`/`N` stay in sync.
    pub fn set_vi_search_forward(&self, forward: bool) {
        self.imp()
            .vi_controller
            .borrow_mut()
            .set_last_search_forward(forward);
    }

    pub(crate) fn notify_vi_mode_changed(&self) {
        let status = self.imp().vi_controller.borrow().status();
        if let Some(cb) = self.imp().vi_mode_callback.borrow().as_ref() {
            cb(status);
        }
    }

    pub(crate) fn dispatch_vi_command(&self, cmd: vi_controller::ViCommand) {
        use crate::engine::index::Direction;
        use vi_controller::ViCommand;

        match cmd {
            ViCommand::None => {}
            ViCommand::Engine(action) => {
                if let Some(backend) = self.imp().backend.borrow().as_ref() {
                    backend.vi_action(action);
                }
            }
            ViCommand::StartSearch { forward } => {
                if let Some(cb) = self.imp().vi_search_callback.borrow().as_ref() {
                    cb(forward);
                }
            }
            ViCommand::SearchNext { forward } => {
                if forward {
                    self.search_find_next();
                } else {
                    self.search_find_previous();
                }
            }
            ViCommand::SearchWord { forward } => {
                let dir = if forward {
                    Direction::Right
                } else {
                    Direction::Left
                };
                let weak = self.downgrade();
                glib::spawn_future_local(async move {
                    let Some(term) = weak.upgrade() else { return };
                    let (tx, rx) = tokio::sync::oneshot::channel();
                    let sent = term
                        .imp()
                        .backend
                        .borrow()
                        .as_ref()
                        .map(|b| {
                            b.notifier
                                .0
                                .send(crate::engine::event_loop::Msg::ViSearchWord(dir, tx))
                                .is_ok()
                        })
                        .unwrap_or(false);
                    if sent && let Ok(Some(word)) = rx.await {
                        let escaped = crate::engine::vi_actions::build_word_search_regex(&word);
                        let imp = term.imp();
                        imp.search_query.replace(Some(escaped));
                        imp.search_literal.replace(None);
                        imp.search_case_sensitive.set(true);
                        imp.search_wrap_around.set(true);
                        term.queue_draw();
                    }
                });
            }
            ViCommand::OpenLink => {
                let weak = self.downgrade();
                glib::spawn_future_local(async move {
                    let Some(term) = weak.upgrade() else { return };
                    let (tx, rx) = tokio::sync::oneshot::channel();
                    let sent = term
                        .imp()
                        .backend
                        .borrow()
                        .as_ref()
                        .map(|b| {
                            b.notifier
                                .0
                                .send(crate::engine::event_loop::Msg::ViOpenLink(tx))
                                .is_ok()
                        })
                        .unwrap_or(false);
                    if sent && let Ok(Some(uri)) = rx.await {
                        let launcher = gtk4::UriLauncher::new(&uri);
                        let parent = term.root().and_downcast::<gtk4::Window>();
                        launcher.launch(parent.as_ref(), gtk4::gio::Cancellable::NONE, |_| {});
                    }
                });
            }
            ViCommand::AskClaw => {
                let weak = self.downgrade();
                glib::spawn_future_local(async move {
                    let Some(term) = weak.upgrade() else { return };
                    let (tx, rx) = tokio::sync::oneshot::channel();
                    let sent = term
                        .imp()
                        .backend
                        .borrow()
                        .as_ref()
                        .map(|b| {
                            b.notifier
                                .0
                                .send(crate::engine::event_loop::Msg::ViExtractForClaw(tx))
                                .is_ok()
                        })
                        .unwrap_or(false);
                    if sent && let Ok(Some(text)) = rx.await {
                        term.exit_vi_mode();
                        if let Some(cb) = term.imp().vi_ask_claw_callback.borrow().as_ref() {
                            cb(text);
                        }
                    }
                });
            }
        }

        self.notify_vi_mode_changed();
        self.queue_draw();
    }

    pub async fn get_text_snapshot(&self, max_lines: usize, offset_lines: usize) -> Option<String> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let sent = if let Some(backend) = self.imp().backend.borrow().as_ref() {
            backend
                .notifier
                .0
                .send(crate::engine::event_loop::Msg::GetTextSnapshot(
                    max_lines,
                    offset_lines,
                    tx,
                ))
                .is_ok()
        } else {
            false
        };

        if sent { rx.await.ok() } else { None }
    }
    pub fn set_vadjustment(&self, adjustment: Option<&gtk4::Adjustment>) {
        let imp = self.imp();

        // Disconnect the old handler before swapping the adjustment out.
        if let Some(old_adj) = imp.vadjustment.borrow().as_ref()
            && let Some(handler_id) = imp.vadjustment_handler.borrow_mut().take()
        {
            old_adj.disconnect(handler_id);
        }

        imp.vadjustment.replace(adjustment.cloned());

        if let Some(adj) = adjustment {
            let obj = self.clone();
            let handler_id = adj.connect_value_changed(move |adj| {
                let imp = obj.imp();
                if let Some(backend) = imp.backend.borrow().as_ref() {
                    let state = backend.render_state.load();

                    // Display offset: 0 = bottom (newest), increases = older.
                    // GTK adjustment value: 0 = top of range, upper-page_size = bottom.
                    // We map: GTK value → display_offset = max_value - gtk_value
                    let total_lines = state.total_lines as f64;
                    let screen_lines = state.screen_lines as f64;
                    let max_value = (total_lines - screen_lines).max(0.0);
                    let target_offset = (max_value - adj.value()).round() as usize;

                    let current_offset = state.display_offset as usize;
                    if current_offset != target_offset {
                        let delta = target_offset as i32 - current_offset as i32;
                        backend.scroll_display(crate::engine::grid::Scroll::Delta(delta));
                    }
                }
            });
            imp.vadjustment_handler.replace(Some(handler_id));
        }

        // Notify GObject listeners (e.g. ScrolledWindow) that the property changed.
        self.notify("vadjustment");
        self.update_scroll_adjustment();
    }

    pub(crate) fn update_scroll_adjustment(&self) {
        let imp = self.imp();
        if let Some(adj) = imp.vadjustment.borrow().as_ref()
            && let Some(backend) = imp.backend.borrow().as_ref()
        {
            let state = backend.render_state.load();

            let total_lines = state.total_lines as f64;
            let screen_lines = state.screen_lines as f64;
            let display_offset = state.display_offset as f64;

            let value = (total_lines - screen_lines - display_offset).max(0.0);

            // Block signal handler while updating to prevent feedback loop
            if let Some(handler_id) = imp.vadjustment_handler.borrow().as_ref() {
                adj.block_signal(handler_id);
                adj.configure(
                    value,
                    0.0,
                    total_lines.max(screen_lines),
                    1.0,
                    screen_lines,
                    screen_lines,
                );
                adj.unblock_signal(handler_id);
            }
        }
    }
}

impl Default for TerminalWidget {
    fn default() -> Self {
        Self::new()
    }
}

/// Pure helper that matches regex rules against a single row of `Cell`s and maps
/// UTF-8 byte offsets back to terminal column indices, accurately handling
/// wide characters (`WIDE_CHAR` + `WIDE_CHAR_SPACER`) and combining marks (`zerowidth`).
pub(crate) fn match_row_cells(
    row_cells: &[crate::engine::term::cell::Cell],
    row: usize,
    col: usize,
    rules: &[imp::MatchRule],
) -> (Option<String>, i32, Option<(usize, usize, usize)>) {
    use crate::engine::term::cell::Flags;

    let cols = row_cells.len();
    if col >= cols || rules.is_empty() {
        return (None, 0, None);
    }

    let mut line_text = String::with_capacity(cols);
    let mut byte_to_col: Vec<usize> = Vec::with_capacity(cols + 1);

    for (c, cell) in row_cells.iter().enumerate() {
        if cell
            .flags
            .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
        {
            // Wide-char spacer cells do not emit a separate character in the logical string.
            continue;
        }
        let start_byte = line_text.len();
        line_text.push(if cell.c == '\0' { ' ' } else { cell.c });
        if let Some(zw) = cell.zerowidth() {
            for &ch in zw {
                line_text.push(ch);
            }
        }
        let end_byte = line_text.len();
        byte_to_col.resize(end_byte, c);
        if end_byte == start_byte {
            byte_to_col.push(c);
        }
    }
    byte_to_col.push(cols); // sentinel

    for rule in rules {
        for m in rule.regex.find_iter(&line_text) {
            let trimmed_str = m.as_str().trim_end();
            if trimmed_str.is_empty() {
                continue;
            }
            let trimmed_end = m.start() + trimmed_str.len();
            let start_col = byte_to_col.get(m.start()).copied().unwrap_or(0);
            let last_col = byte_to_col
                .get(trimmed_end.saturating_sub(1))
                .copied()
                .unwrap_or(cols.saturating_sub(1));
            let end_col = if row_cells
                .get(last_col)
                .is_some_and(|cell| cell.flags.contains(Flags::WIDE_CHAR))
            {
                (last_col + 2).min(cols)
            } else {
                (last_col + 1).min(cols)
            };

            if col >= start_col && col < end_col {
                return (
                    Some(trimmed_str.to_string()),
                    rule.id,
                    Some((row, start_col, end_col)),
                );
            }
        }
    }

    (None, 0, None)
}

/// Built-in URL and path matchers compiled once per process via `regex::regex!`.
fn builtin_match_regexes() -> [&'static regex::Regex; 3] {
    [
        // 1. HTTP / HTTPS URLs (excluding whitespace, box-drawing/Powerline PUA, and URL terminators)
        regex::regex!(
            r#"https?://[^\s)>\]'"\u{2500}-\u{259F}\u{E000}-\u{F8FF}\u{F0000}-\u{10FFFF}]+"#
        ),
        // 2. file:// URIs
        regex::regex!(
            r#"file://[^\s)>\]'"\u{2500}-\u{259F}\u{E000}-\u{F8FF}\u{F0000}-\u{10FFFF}]+"#
        ),
        // 3. Bare absolute / relative / home-relative Unix paths (with optional :line[:col] suffix)
        regex::regex!(
            r#"(?:(?:~|\.{1,2}|[A-Za-z0-9._-]+)/[^\s:,;)>\]|*?\\'"\u{2500}-\u{259F}\u{E000}-\u{F8FF}\u{F0000}-\u{10FFFF}]*|/[^\s:,;)>\]|*?\\'"\u{2500}-\u{259F}\u{E000}-\u{F8FF}\u{F0000}-\u{10FFFF}]+)(?::\d+(?::\d+)?)?"#
        ),
    ]
}

#[cfg(test)]
mod tests {
    use super::{builtin_match_regexes, imp, match_row_cells};
    use crate::engine::term::cell::{Cell, Flags};

    fn default_rules() -> Vec<imp::MatchRule> {
        builtin_match_regexes()
            .into_iter()
            .enumerate()
            .map(|(idx, re)| imp::MatchRule {
                id: (idx + 1) as i32,
                regex: re.clone(),
                cursor_name: String::from("pointer"),
            })
            .collect()
    }

    fn row_from_str(s: &str, width: usize) -> Vec<Cell> {
        let mut cells = vec![Cell::default(); width];
        let mut col = 0;
        for ch in s.chars() {
            let cw = unicode_width::UnicodeWidthChar::width(ch).unwrap_or(1);
            if col + cw > width {
                break;
            }
            cells[col].c = ch;
            if cw == 2 {
                cells[col].flags.insert(Flags::WIDE_CHAR);
                cells[col + 1].c = ' ';
                cells[col + 1].flags.insert(Flags::WIDE_CHAR_SPACER);
            }
            col += cw;
        }
        cells
    }

    #[test]
    fn match_row_cells_matches_relative_directory_path_in_full() {
        let rules = default_rules();
        let row = row_from_str("cd workspace/subdir/", 40);

        // Clicking on the leading segment ("workspace") or trailing segment ("subdir/")
        // must match the entire relative path "workspace/subdir/".
        let (matched_start, _, bounds_start) = match_row_cells(&row, 0, 3, &rules);
        assert_eq!(matched_start.as_deref(), Some("workspace/subdir/"));
        assert_eq!(bounds_start, Some((0, 3, 20)));

        let (matched_end, _, bounds_end) = match_row_cells(&row, 0, 15, &rules);
        assert_eq!(matched_end.as_deref(), Some("workspace/subdir/"));
        assert_eq!(bounds_end, Some((0, 3, 20)));
    }

    #[test]
    fn match_row_cells_excludes_powerline_caps_and_leading_emoji_icons() {
        let rules = default_rules();
        // Simulate a prompt pill: `\u{E0B6}📁~/workspace/subdir\u{E0B4}`
        let row = row_from_str("\u{E0B6}📁~/workspace/subdir\u{E0B4}", 40);

        let (matched, _, bounds) = match_row_cells(&row, 1, 5, &rules);
        assert_eq!(matched.as_deref(), Some("~/workspace/subdir"));
        // Col 0 is `\u{E0B6}`, cols 1..3 are wide `📁`, cols 3..21 are `~/workspace/subdir`, col 21 is `\u{E0B4}`.
        assert_eq!(bounds, Some((1, 3, 21)));
    }
}
