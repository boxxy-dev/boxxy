//! Native Rune GPU `TerminalView` powered by `rune::grid` (`Rc<GridRow>`) and
//! lock-free `ArcSwap<RenderState>`.
//!
//! Renders the entire terminal screen as a single `rune::grid` element (`role = "terminal"`)
//! backed by a 2-generation `Rc<GridRow>` cache (`LaidRow` + scroll-invariant `DrawnRow`),
//! 3-layer Kitty Graphics placements (`BelowCellBg`, `BelowText`, `AboveText`), procedural
//! vector Box Drawing / Block / Powerline shapes, and lightweight dynamic overlays for
//! selection, search highlights, link hover underlines, and cursor shapes.

pub mod box_drawing;
pub mod cache;
pub mod clipboard;
pub mod input;
pub mod kitty;
pub mod metrics;
pub mod painter;
pub mod search;
pub mod vi;

#[cfg(test)]
mod tests;

use std::rc::Rc;
use std::sync::Arc;

use arc_swap::ArcSwap;
use rune::{El, GridRow, canvas, el, grid, text};

use crate::engine::ansi::CursorShape;
use crate::engine::term::RenderState;
use crate::terminal::kitty_layout::KittyLayer;
use crate::terminal::vi_controller::ViController;

pub use box_drawing::{is_procedural_cell_char, try_append_cell_shape};
pub use cache::{CachedRow, MAX_ROW_CACHE_ENTRIES, RowCacheEpochKey, RowPaintCache};
pub use clipboard::{
    encode_paste_for_mode, format_dropped_files, format_dropped_text, quote_posix_path,
    resolve_copy_text,
};
pub use input::{
    AUTOSCROLL_INTERVAL_MS, AUTOSCROLL_MAX_LINES_PER_TICK, HeadlessPointerTarget, KeyEventType,
    MouseButton, NoopPointerTarget, PointerDragInput, PointerDragOutcome, PointerInputState,
    SELECTION_DRAG_SLOP_PT, ScrollOutcome, TerminalKeyInput, TerminalKeyOutcome,
    TerminalPointerTarget, calculate_autoscroll_delta, encode_mouse_report, osc22_to_rune_cursor,
    physical_key_to_latin_char, pixel_to_selection_point, resolve_key_for_pty,
    resolve_latin_fallback_char, rune_button_to_mouse_button, translate_rune_key_event,
};
pub use kitty::{KittyTextureCache, decode_kitty_image_to_rgba, render_kitty_layer};
pub use metrics::{
    TerminalFontConfig, TerminalFontMetrics, is_generic_monospace_family,
    sanitize_font_family_name, snap_box_edges, snap_grid,
};
pub use painter::{
    MAX_VIEWPORT_SEARCH_SPANS, TerminalPalette, collect_viewport_search_matches, color_to_srgb_u8,
    color_to_srgba,
};
pub use search::{SearchViewportCache, append_search_match_rects, is_active_search_match};
pub use vi::{
    SwallowedViKey, extract_visible_vi_yank_line, handle_rune_vi_key, handle_rune_vi_key_input,
    rune_key_to_vi_keycode, rune_mods_to_keybindings,
};

use cache::hash_row_cells;
use painter::{
    append_hover_underline, append_selection_rects, append_vte_debug_grid, build_cached_row,
    build_cursor_overlay, resolve_visible_caret_cell,
};

/// Visual configuration for a `TerminalView` pane.
#[derive(Clone, Debug, PartialEq)]
pub struct TerminalViewConfig {
    pub font: TerminalFontConfig,
    /// Padding in logical points around the terminal grid.
    pub padding: f32,
    /// Whether `TerminalView` paints its own default background fill
    /// (`false` under Frosted Glass or Stage 1 background shaders).
    pub draw_background: bool,
    /// Default cursor shape when the app has not set one via `DECSCUSR`.
    pub default_cursor_shape: CursorShape,
    /// Default cursor blink setting (`Settings::cursor_blinking`) when `DECSCUSR` is unset.
    pub cursor_blinking: bool,
    /// Renders 5% white 1px cell-grid debug lines (`Settings::show_vte_grid`).
    pub show_vte_grid: bool,
    /// Whether `SGR 1` bold maps ANSI 0..7 to bright 8..15.
    pub bold_is_bright: bool,
    /// Luminance multiplier for `SGR 2` dim text (`0.66` default).
    pub dim_factor: f32,
    /// Inverts viewport scrollback wheel/touchpad direction (`Settings::invert_scroll`).
    pub invert_scroll: bool,
    /// Automatically jumps back to bottom (`display_offset = 0`) on PTY keystroke/IME commit.
    pub scroll_on_keystroke: bool,
}

impl Default for TerminalViewConfig {
    fn default() -> Self {
        Self {
            font: TerminalFontConfig::default(),
            padding: 10.0,
            draw_background: true,
            default_cursor_shape: CursorShape::Block,
            cursor_blinking: false,
            show_vte_grid: false,
            bold_is_bright: true,
            dim_factor: 0.66,
            invert_scroll: false,
            scroll_on_keystroke: true,
        }
    }
}

/// Stateful host for a single `TerminalView` surface.
///
/// Reads `ArcSwap<RenderState>` lock-free and maintains its two-generation
/// `RowPaintCache` (`Rc<GridRow>`) and `TerminalFontMetrics` across frames.
pub struct TerminalViewState {
    pub render_state: Arc<ArcSwap<RenderState>>,
    pub config: TerminalViewConfig,
    pub palette: TerminalPalette,
    pub metrics: TerminalFontMetrics,
    pub cache: RowPaintCache,
    pub kitty_cache: KittyTextureCache,
    pub search_cache: SearchViewportCache,
    pub pointer: PointerInputState,
    pub vi: ViController,
    /// Whether this pane currently has keyboard focus (controls hollow vs solid block cursor
    /// and focus-gated blink timer).
    pub focused: bool,
    /// Whether the pane is currently mapped/visible (0 Hz at rest when `false`).
    pub visible: bool,
    /// Current blink phase (`true` = visible, `false` = blinked off).
    pub cursor_blink_visible: bool,
    /// Active plain literal search substring (`Some` when `!use_regex && !whole_words` for SIMD fast path).
    pub search_query: Option<String>,
    /// Compiled regex pattern for full-scrollback `Search` / Vi `n`/`N`/`*`/`#` navigation.
    pub active_search_regex: Option<String>,
    /// Case-insensitive flag for viewport search highlighting & scrollback DFA search.
    pub search_case_insensitive: bool,
    /// Bypasses the 1-character passive alt-screen guard after explicit `FindNext`/`FindPrevious`.
    pub search_force_alt_screen: bool,
    /// Active hovered OSC 8 / regex match span `(row, start_col, end_col)`.
    pub hovered_link: Option<(usize, usize, usize)>,
    /// Active Wayland / desktop IME preedit string & byte cursor range drawn inline at the caret.
    pub ime_preedit: Option<(String, Option<(usize, usize)>)>,
    /// Key whose release should be swallowed after exiting Vi mode so `REPORT_EVENT_TYPES`
    /// never leaks a stray release escape to the PTY.
    pub vi_swallowed_release: Option<SwallowedViKey>,
}

impl TerminalViewState {
    #[must_use]
    pub fn new(render_state: Arc<ArcSwap<RenderState>>) -> Self {
        Self {
            render_state,
            config: TerminalViewConfig::default(),
            palette: TerminalPalette::default(),
            metrics: TerminalFontMetrics::default(),
            cache: RowPaintCache::default(),
            kitty_cache: KittyTextureCache::default(),
            search_cache: SearchViewportCache::new(),
            pointer: PointerInputState::default(),
            vi: ViController::new(),
            focused: true,
            visible: true,
            cursor_blink_visible: true,
            search_query: None,
            active_search_regex: None,
            search_case_insensitive: true,
            search_force_alt_screen: false,
            hovered_link: None,
            ime_preedit: None,
            vi_swallowed_release: None,
        }
    }

    /// Returns `true` when the cursor blink timer should be armed.
    /// Rests at **0 Hz** when unfocused, unmapped/hidden, or when the cursor is steady/hidden.
    #[must_use]
    pub fn cursor_should_blink(&self) -> bool {
        if !self.focused || !self.visible {
            return false;
        }
        let state = self.render_state.load();
        if state.mode.contains(crate::engine::term::TermMode::VI) || state.display_offset > 0 {
            return false;
        }
        if !state
            .mode
            .contains(crate::engine::term::TermMode::SHOW_CURSOR)
        {
            return false;
        }
        let shape = state
            .cursor_style
            .map_or(self.config.default_cursor_shape, |cs| cs.shape);
        if matches!(shape, CursorShape::Hidden) {
            return false;
        }
        state
            .cursor_style
            .map_or(self.config.cursor_blinking, |cs| cs.blinking)
    }

    /// Updates visibility, dropping cached `Rc<GridRow>`s, Kitty GPU textures, and search spans when hidden.
    pub fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
        if !visible {
            self.cache.clear();
            self.kitty_cache.clear();
            self.search_cache.clear();
        }
    }

    /// Returns the natural logical pixel size `(width, height)` for the current `RenderState` grid.
    #[must_use]
    pub fn preferred_size(&mut self, scale: f32) -> (f32, f32) {
        self.metrics.ensure_updated(&self.config.font, scale);
        let state = self.render_state.load();
        let pad = snap_grid(self.config.padding, scale);
        let w = pad * 2.0 + state.columns.max(1) as f32 * self.metrics.char_width;
        let h = pad * 2.0 + state.screen_lines.max(1) as f32 * self.metrics.char_height;
        (w, h)
    }

    /// Returns `true` when a TUI application currently owns pointer clicks/drags
    /// (`!vi_active && MOUSE_MODE && !shift_held`).
    #[must_use]
    pub fn app_owns_mouse(&self, shift_held: bool) -> bool {
        !self.vi.is_active()
            && self
                .render_state
                .load()
                .mode
                .intersects(crate::engine::term::TermMode::MOUSE_MODE)
            && !shift_held
    }

    /// Resolves copyable text from active native selection, passive TUI drag cells, or `OSC 52`.
    #[must_use]
    pub fn resolve_active_copy_text(&self) -> Option<String> {
        let state = self.render_state.load();
        resolve_copy_text(
            &state,
            self.pointer.tui_drag_span(),
            self.pointer.last_osc52_text.as_deref(),
        )
    }

    /// Processes a Rune `El::on_drag` transition (`Down`, `Move`, `Up`) across terminal
    /// selection (`Simple`, `Semantic`, `Lines`, `Block`, `Shift+Click`), 25 ms edge
    /// autoscroll, `OSC 133` prompt click-to-move-cursor, Vi `GotoPoint`, and full
    /// 3-button SGR/X10 `MOUSE_MODE` reporting + passive TUI drag extraction.
    pub fn handle_pointer_drag<T: TerminalPointerTarget>(
        &mut self,
        input: PointerDragInput,
        target: &mut T,
    ) -> PointerDragOutcome {
        use crate::engine::index::{Line, Point};
        use crate::engine::selection::{Selection, SelectionType};
        use crate::engine::term::TermMode;
        use rune::Phase;

        let Some(btn) = rune_button_to_mouse_button(input.button) else {
            return PointerDragOutcome::None;
        };

        let state = target.render_state();
        let pad = self.config.padding;
        let cw = self.metrics.char_width;
        let ch = self.metrics.char_height;
        let (col, row) =
            self.metrics
                .pixel_to_cell(input.x, input.y, pad, state.columns, state.screen_lines);
        let (sel_row, sel_col, side) = pixel_to_selection_point(
            input.x,
            input.y,
            pad,
            cw,
            ch,
            state.columns,
            state.screen_lines,
        );
        let is_vi = self.vi.is_active();
        let mods = input.press_mods;

        match input.phase {
            Phase::Down => {
                self.pointer.on_pointer_moved();
                self.pointer.mouse_pos = Some((input.x, input.y));
                self.pointer.active_button = Some(btn);
                self.pointer.mouse_pressed = true;

                let app_owns = !is_vi && state.mode.intersects(TermMode::MOUSE_MODE) && !mods.shift;
                self.pointer.gesture_owned_by_app = app_owns;

                if app_owns {
                    if target.has_selection() {
                        target.set_selection(None);
                    }
                    if btn == MouseButton::Left {
                        self.pointer.last_osc52_text = None;
                        self.pointer.tui_drag_start = Some((col, row));
                        self.pointer.tui_drag_end = if input.clicks >= 2 {
                            Some((col, row))
                        } else {
                            None
                        };
                    }
                    self.pointer.last_reported_cell = Some((col, row));
                    if let Some(seq) =
                        encode_mouse_report(btn, col, row, mods, true, false, state.mode)
                    {
                        target.write_pty(seq);
                    }
                    return PointerDragOutcome::None;
                }

                // Terminal owns this gesture.
                if btn != MouseButton::Left {
                    self.pointer.selection_dragged = false;
                    return PointerDragOutcome::None;
                }

                if is_vi {
                    let _ = self.vi.clear_visual();
                }
                self.pointer.last_osc52_text = None;
                self.pointer.tui_drag_start = None;
                self.pointer.tui_drag_end = None;
                self.pointer.drag_start_pos = Some((input.x, input.y));
                self.pointer.last_selection_point = Some((sel_row, sel_col, side));

                if input.clicks == 1 && mods.shift && target.has_selection() {
                    self.pointer.selection_dragged = true;
                    target.update_selection_viewport(sel_row, sel_col, side);
                    return PointerDragOutcome::None;
                }

                let point = Point::new(Line(sel_row as i32 - state.display_offset), sel_col);
                self.pointer.selection_dragged = input.clicks >= 2;
                let st = match input.clicks {
                    1 if mods.alt => SelectionType::Block,
                    1 => SelectionType::Simple,
                    2 => SelectionType::Semantic,
                    _ => SelectionType::Lines,
                };
                target.set_selection(Some(Selection::new(st, point, side)));
                PointerDragOutcome::None
            }
            Phase::Move => {
                self.pointer.on_pointer_moved();
                self.pointer.mouse_pos = Some((input.x, input.y));
                let active_btn = self.pointer.active_button.unwrap_or(btn);

                if self.pointer.gesture_owned_by_app {
                    if active_btn == MouseButton::Left
                        && self.pointer.tui_drag_start != Some((col, row))
                    {
                        self.pointer.tui_drag_end = Some((col, row));
                    }
                    if let Some(seq) = self.pointer.report_mouse_motion(
                        Some(active_btn),
                        col,
                        row,
                        input.live_mods,
                        state.mode,
                    ) {
                        target.write_pty(seq);
                    }
                    return PointerDragOutcome::None;
                }

                if active_btn != MouseButton::Left || !self.pointer.mouse_pressed {
                    return PointerDragOutcome::None;
                }

                if !self.pointer.selection_dragged {
                    let moved_enough = self.pointer.drag_start_pos.is_none_or(|(sx, sy)| {
                        (input.x - sx).hypot(input.y - sy) >= SELECTION_DRAG_SLOP_PT
                    });
                    if !moved_enough {
                        return PointerDragOutcome::None;
                    }
                    self.pointer.selection_dragged = true;
                }

                let sel_pt = (sel_row, sel_col, side);
                if !state.is_alt_screen {
                    let start_y = self
                        .pointer
                        .drag_start_pos
                        .map_or(input.start_y, |(_, sy)| sy);
                    let delta =
                        calculate_autoscroll_delta(input.y, start_y, input.pane_height, pad, ch);
                    if delta != 0 {
                        let max_offset =
                            state.total_lines.saturating_sub(state.screen_lines) as i32;
                        let can_scroll = (delta > 0 && state.display_offset < max_offset)
                            || (delta < 0 && state.display_offset > 0);
                        self.pointer.last_selection_point = Some(sel_pt);
                        if can_scroll {
                            target.scroll_and_update_selection(
                                crate::engine::grid::Scroll::Delta(delta),
                                sel_row,
                                sel_col,
                                side,
                            );
                        } else {
                            target.update_selection_viewport(sel_row, sel_col, side);
                        }
                        return PointerDragOutcome::ArmAutoscroll;
                    }
                }

                if self.pointer.last_selection_point != Some(sel_pt) {
                    self.pointer.last_selection_point = Some(sel_pt);
                    target.update_selection_viewport(sel_row, sel_col, side);
                }
                PointerDragOutcome::None
            }
            Phase::Up => {
                let was_pressed = std::mem::replace(&mut self.pointer.mouse_pressed, false);
                let was_dragged = std::mem::replace(&mut self.pointer.selection_dragged, false);
                let owned_by_app = std::mem::replace(&mut self.pointer.gesture_owned_by_app, false);
                let active_btn = self.pointer.active_button.take().unwrap_or(btn);
                self.pointer.drag_start_pos = None;
                self.pointer.last_selection_point = None;

                if owned_by_app {
                    if active_btn == MouseButton::Left
                        && self.pointer.tui_drag_start != Some((col, row))
                    {
                        self.pointer.tui_drag_end = Some((col, row));
                    }
                    self.pointer.last_reported_cell = Some((col, row));
                    if let Some(seq) = encode_mouse_report(
                        active_btn,
                        col,
                        row,
                        input.live_mods,
                        false,
                        false,
                        state.mode,
                    ) {
                        target.write_pty(seq);
                    }
                    return PointerDragOutcome::None;
                }

                if input.cancelled {
                    if !was_dragged && active_btn == MouseButton::Left {
                        target.set_selection(None);
                    }
                    return PointerDragOutcome::None;
                }

                match active_btn {
                    MouseButton::Middle => PointerDragOutcome::MiddleClickPaste,
                    MouseButton::Right => PointerDragOutcome::None,
                    MouseButton::Left => {
                        if was_pressed && was_dragged {
                            return PointerDragOutcome::PublishSelection;
                        }
                        // Unmodified or modified single-click release without drag: clear the
                        // transient 0-width selection anchor and check link/prompt/Vi actions.
                        target.set_selection(None);

                        let in_bounds = input.x >= 0.0
                            && input.y >= 0.0
                            && input.x < input.pane_width
                            && input.y < input.pane_height;
                        if was_pressed && !was_dragged && input.clicks == 1 && in_bounds {
                            if mods.ctrl && !mods.alt && !mods.shift && !mods.logo {
                                return PointerDragOutcome::CtrlClick { col, row };
                            }
                            if mods.shift && !mods.ctrl && !mods.alt && !mods.logo {
                                return PointerDragOutcome::ShiftClick { col, row };
                            }
                            if !mods.ctrl && !mods.alt && !mods.shift && !mods.logo {
                                let point = Point::new(
                                    Line(sel_row as i32 - state.display_offset),
                                    sel_col,
                                );
                                if is_vi {
                                    target.vi_goto_point(point);
                                    return PointerDragOutcome::ViMoved;
                                }
                                if let Some(seq) = state.calculate_navigation_sequence(point) {
                                    target.write_pty(seq.into_bytes());
                                    return PointerDragOutcome::Osc133Moved;
                                }
                            }
                        }
                        PointerDragOutcome::None
                    }
                    MouseButton::WheelUp | MouseButton::WheelDown => PointerDragOutcome::None,
                }
            }
        }
    }

    /// Evaluates idle pointer hover at `(x, y)`: restores typing-hidden cursor, forwards
    /// `1003` any-event `MOUSE_MOTION` reports when active, and updates `hovered_link`.
    /// Returns `true` strictly when visible UI state changed (0 Hz idle hover).
    pub fn handle_pointer_hover<T: TerminalPointerTarget>(
        &mut self,
        x: f32,
        y: f32,
        mods: rune::Mods,
        target: Option<&mut T>,
    ) -> bool {
        self.pointer.mouse_pos = Some((x, y));
        let was_hidden = std::mem::replace(&mut self.pointer.pointer_hidden_by_typing, false);
        if self.pointer.mouse_pressed {
            return was_hidden;
        }

        let state = self.render_state.load();
        let (col, row) = self.metrics.pixel_to_cell(
            x,
            y,
            self.config.padding,
            state.columns,
            state.screen_lines,
        );

        if !self.vi.is_active()
            && state
                .mode
                .contains(crate::engine::term::TermMode::MOUSE_MOTION)
            && !mods.shift
            && let Some(t) = target
            && let Some(seq) = self
                .pointer
                .report_mouse_motion(None, col, row, mods, state.mode)
        {
            t.write_pty(seq);
        }

        let next_hover = self
            .pointer
            .check_hover_link(&state, row, col, mods.ctrl)
            .map(|(_, span)| span);
        if self.hovered_link != next_hover {
            self.hovered_link = next_hover;
            true
        } else {
            was_hidden
        }
    }

    /// Clears hover state when the pointer leaves the terminal surface.
    /// Returns `true` strictly when visible UI state changed.
    pub fn handle_pointer_leave(&mut self) -> bool {
        let was_hidden = std::mem::replace(&mut self.pointer.pointer_hidden_by_typing, false);
        self.pointer.last_reported_cell = None;
        if !self.pointer.mouse_pressed {
            self.pointer.mouse_pos = None;
        }
        let had_link = self.hovered_link.take().is_some();
        was_hidden || had_link
    }

    /// Multiplies `config.font.zoom` by `factor`, clamped to `0.5..=4.0`.
    /// Returns `true` when `zoom` changed.
    pub fn zoom_by_factor(&mut self, factor: f32) -> bool {
        if !factor.is_finite() || factor <= 0.0 {
            return false;
        }
        let next = (self.config.font.zoom * factor).clamp(0.5, 4.0);
        if (next - self.config.font.zoom).abs() > 1e-4 {
            self.config.font.zoom = next;
            true
        } else {
            false
        }
    }

    /// Adjusts `config.font.zoom` by `steps` discrete zoom detents (`1.1^steps`, clamped to `0.5..=4.0`).
    pub fn zoom_step(&mut self, steps: f32) -> bool {
        if !steps.is_finite() || steps.abs() <= 1e-4 {
            return false;
        }
        self.zoom_by_factor(1.1_f32.powf(steps))
    }

    /// Resets `config.font.zoom` to `1.0` (100%).
    pub fn reset_zoom(&mut self) -> bool {
        if (self.config.font.zoom - 1.0).abs() > 1e-4 {
            self.config.font.zoom = 1.0;
            true
        } else {
            false
        }
    }

    /// Processes a Rune [`rune::WheelEvent`] across `Ctrl+Wheel` zoom, smooth touchpad &
    /// discrete wheel history scrolling, `MOUSE_MODE` (`64`/`65`), `ALTERNATE_SCROLL`
    /// (`DECSET 1007`), `invert_scroll`, and scroll-while-dragging selection.
    /// Returns `true` when visible UI state (zoom or scroll/selection) changed.
    pub fn handle_wheel_event<T: TerminalPointerTarget>(
        &mut self,
        ev: &rune::WheelEvent,
        target: &mut T,
    ) -> bool {
        let state = target.render_state();
        let pad = self.config.padding;
        let cw = self.metrics.char_width;
        let ch = self.metrics.char_height;
        let (col, row) =
            self.metrics
                .pixel_to_cell(ev.x, ev.y, pad, state.columns, state.screen_lines);

        match self.pointer.handle_rune_wheel(
            ev,
            ch,
            self.config.invert_scroll,
            self.vi.is_active(),
            col,
            row,
            state.mode,
            state.is_alt_screen,
        ) {
            ScrollOutcome::ZoomSteps(steps) => self.zoom_step(steps),
            ScrollOutcome::PtyBytes(bytes) => {
                target.write_pty(bytes);
                false
            }
            ScrollOutcome::History(scroll_delta) => {
                if self.pointer.mouse_pressed && !self.pointer.gesture_owned_by_app {
                    let (mx, my) = self.pointer.mouse_pos.unwrap_or((ev.x, ev.y));
                    let (sel_row, sel_col, side) = pixel_to_selection_point(
                        mx,
                        my,
                        pad,
                        cw,
                        ch,
                        state.columns,
                        state.screen_lines,
                    );
                    self.pointer.selection_dragged = true;
                    self.pointer.last_selection_point = Some((sel_row, sel_col, side));
                    target.scroll_and_update_selection(scroll_delta, sel_row, sel_col, side);
                } else {
                    target.scroll_display(scroll_delta);
                }
                true
            }
            ScrollOutcome::None => false,
        }
    }

    /// Processes a Rune [`rune::MagnifyEvent`] (trackpad pinch or `Ctrl + Wheel` magnify).
    /// Returns `true` when `font.zoom` changed.
    pub fn handle_magnify_event(&mut self, ev: &rune::MagnifyEvent) -> bool {
        if let Some(factor) = PointerInputState::magnify_to_zoom_factor(ev) {
            self.zoom_by_factor(factor)
        } else {
            false
        }
    }

    /// Processes a terminal-focused key-down/repeat event (selection `Escape` clear,
    /// `Ctrl+Insert` / `Shift+Insert`, `OSC 133` prompt jump, `Shift+Arrow/Home/End`
    /// `SelectionAdjust`, `Shift+PageUp/PageDown/Home/End` scrollback, full Kitty `CSI u`
    /// press/repeat/modifiers/alternate-keys, and non-Latin XKB layout fallback).
    pub fn handle_terminal_key_down<T: TerminalPointerTarget>(
        &mut self,
        input: &TerminalKeyInput,
        target: &mut T,
    ) -> TerminalKeyOutcome {
        use crate::engine::grid::Scroll;
        use crate::engine::index::Direction as VteDirection;
        use crate::engine::selection::SelectionAdjust;
        use rune::Key;

        let ev = &input.event;
        let mods = ev.mods;
        let state = target.render_state();

        // Reset cursor blink to solid on any key press.
        self.cursor_blink_visible = true;

        // 0. Intercept all keys while Vi / Copy Mode is active so zero keystrokes leak to the PTY.
        if self.vi.is_active() {
            if matches!(ev.key, Key::Modifier { .. }) {
                return TerminalKeyOutcome::Consumed;
            }
            use crate::engine::vi_actions::ViAction;
            use crate::terminal::vi_controller::ViCommand;

            let cmd = handle_rune_vi_key_input(&mut self.vi, input);
            if !self.vi.is_active() {
                self.vi_swallowed_release = Some(SwallowedViKey::from_input(input));
            }

            return match cmd {
                ViCommand::None => TerminalKeyOutcome::ViUpdated,
                ViCommand::Engine(action) => match action {
                    ViAction::Yank { .. } => {
                        if target.is_sync_target() {
                            TerminalKeyOutcome::ViYank(target.vi_action(action))
                        } else {
                            let pre_text = state
                                .selection_text()
                                .filter(|s| !s.trim_matches(['\n', '\r']).is_empty());
                            let _ = target.vi_action(action);
                            TerminalKeyOutcome::ViYank(pre_text)
                        }
                    }
                    ViAction::YankLine => {
                        if target.is_sync_target() {
                            TerminalKeyOutcome::ViYank(target.vi_action(action))
                        } else {
                            let pre_text = extract_visible_vi_yank_line(&state);
                            let _ = target.vi_action(action);
                            TerminalKeyOutcome::ViYank(pre_text)
                        }
                    }
                    other => {
                        let _ = target.vi_action(other);
                        TerminalKeyOutcome::ViUpdated
                    }
                },
                ViCommand::StartSearch { forward } => TerminalKeyOutcome::ViStartSearch { forward },
                ViCommand::SearchNext { forward } => {
                    let dir = if forward {
                        VteDirection::Right
                    } else {
                        VteDirection::Left
                    };
                    if let Some(ref pattern) = self.active_search_regex {
                        target.search_scrollback(
                            pattern.clone(),
                            dir,
                            self.search_case_insensitive,
                            true,
                        );
                    }
                    TerminalKeyOutcome::ViSearchNext { forward }
                }
                ViCommand::SearchWord { forward } => {
                    let dir = if forward {
                        VteDirection::Right
                    } else {
                        VteDirection::Left
                    };
                    let sync_word = target.vi_search_word_sync(dir);
                    if let Some(ref word) = sync_word {
                        self.search_query = None;
                        self.active_search_regex =
                            Some(crate::engine::vi_actions::build_word_search_regex(word));
                        self.search_case_insensitive = false;
                        self.search_force_alt_screen = true;
                    }
                    TerminalKeyOutcome::ViSearchWord { forward, sync_word }
                }
                ViCommand::OpenLink => TerminalKeyOutcome::ViOpenLink {
                    sync_uri: target.vi_open_link_sync(),
                },
                ViCommand::AskClaw => {
                    self.vi_swallowed_release = Some(SwallowedViKey::from_input(input));
                    let sync_text = if target.is_sync_target() {
                        let extracted = target.vi_extract_for_claw_sync();
                        let exit_act = self.vi.exit();
                        let _ = target.vi_action(exit_act);
                        extracted
                    } else {
                        None
                    };
                    TerminalKeyOutcome::ViAskClaw { sync_text }
                }
            };
        }

        // 1. Unmodified Escape clears active selection / passive TUI drag / OSC 52 without
        // sending `\x1b` to the shell when a selection was active.
        if ev.key == Key::Escape && !mods.ctrl && !mods.alt && !mods.shift && !mods.logo {
            let had_osc52 = self.pointer.last_osc52_text.take().is_some();
            let had_tui = self.pointer.tui_drag_span().is_some();
            self.pointer.tui_drag_start = None;
            self.pointer.tui_drag_end = None;
            if target.has_selection() {
                target.set_selection(None);
                return TerminalKeyOutcome::Consumed;
            }
            if had_tui || had_osc52 {
                return TerminalKeyOutcome::Consumed;
            }
        }

        // 2. Classic X11/Linux `Ctrl+Insert` (Copy) and `Shift+Insert` (Paste PRIMARY).
        if ev.key == Key::Insert && !mods.alt && !mods.logo {
            if mods.ctrl && !mods.shift {
                return TerminalKeyOutcome::CopyClipboard;
            }
            if mods.shift && !mods.ctrl {
                return TerminalKeyOutcome::PastePrimary;
            }
        }

        // 3. `Ctrl+Shift+Up/Down/PageUp/PageDown`: jump between `OSC 133` semantic prompts.
        if mods.ctrl && mods.shift && !mods.alt && !mods.logo && !state.is_alt_screen {
            match ev.key {
                Key::Up | Key::PageUp => {
                    target.scroll_to_prompt(VteDirection::Left);
                    return TerminalKeyOutcome::Consumed;
                }
                Key::Down | Key::PageDown => {
                    target.scroll_to_prompt(VteDirection::Right);
                    return TerminalKeyOutcome::Consumed;
                }
                _ => {}
            }
        }

        // 4. `Shift + Arrow/Home/End` selection adjustment & `Shift + PageUp/PageDown/Home/End` scrollback.
        if mods.shift && !mods.ctrl && !mods.alt && !mods.logo {
            if target.has_selection() {
                let adjust_op = match ev.key {
                    Key::Left => Some(SelectionAdjust::Left),
                    Key::Right => Some(SelectionAdjust::Right),
                    Key::Up => Some(SelectionAdjust::Up),
                    Key::Down => Some(SelectionAdjust::Down),
                    Key::Home => Some(SelectionAdjust::BeginningOfLine),
                    Key::End => Some(SelectionAdjust::EndOfLine),
                    _ => None,
                };
                if let Some(adj) = adjust_op {
                    target.adjust_selection(adj);
                    return TerminalKeyOutcome::SelectionAdjusted;
                }
            }

            if !state.is_alt_screen {
                let scroll_op = match ev.key {
                    Key::PageUp => Some(Scroll::PageUp),
                    Key::PageDown => Some(Scroll::PageDown),
                    Key::Home => Some(Scroll::Top),
                    Key::End => Some(Scroll::Bottom),
                    _ => None,
                };
                if let Some(op) = scroll_op {
                    if self.pointer.mouse_pressed && !self.pointer.gesture_owned_by_app {
                        let (mx, my) = self.pointer.mouse_pos.unwrap_or((0.0, 0.0));
                        let (sel_row, sel_col, side) = pixel_to_selection_point(
                            mx,
                            my,
                            self.config.padding,
                            self.metrics.char_width,
                            self.metrics.char_height,
                            state.columns,
                            state.screen_lines,
                        );
                        self.pointer.selection_dragged = true;
                        self.pointer.last_selection_point = Some((sel_row, sel_col, side));
                        target.scroll_and_update_selection(op, sel_row, sel_col, side);
                    } else {
                        target.scroll_display(op);
                    }
                    return TerminalKeyOutcome::Consumed;
                }
            }
        }

        // 5. Translate to PTY bytes (xterm / modifyOtherKeys / Kitty CSI u + XKB non-Latin fallback).
        let event_type = if input.repeat {
            KeyEventType::Repeat
        } else {
            KeyEventType::Press
        };
        let (effective_ev, base_char) = resolve_key_for_pty(
            ev,
            input.ext_mods,
            input.key_base,
            input.physical_key,
            state.mode,
        );
        if let Some(bytes) = translate_rune_key_event(
            &effective_ev,
            input.ext_mods,
            base_char,
            state.mode,
            event_type,
        ) {
            self.ime_preedit = None;
            if !state.is_alt_screen && self.config.scroll_on_keystroke && state.display_offset > 0 {
                target.scroll_display(Scroll::Bottom);
            }
            self.pointer.on_key_typed();
            target.write_pty(bytes);
            return TerminalKeyOutcome::Consumed;
        }

        TerminalKeyOutcome::NotHandled
    }

    /// Processes a key-release event (`App::on_key_up_capture`) for Kitty `REPORT_EVENT_TYPES`.
    /// Swallows the release of any key that just exited Vi mode (`vi_swallowed_release`).
    pub fn handle_terminal_key_up<T: TerminalPointerTarget>(
        &mut self,
        input: &TerminalKeyInput,
        target: &mut T,
    ) -> bool {
        // Standalone modifier releases already arrive through `App::modifier_keys()` in `on_key`
        // as `Key::Modifier { pressed: false }`.
        if matches!(input.event.key, rune::Key::Modifier { .. }) {
            return false;
        }
        if self
            .vi_swallowed_release
            .as_ref()
            .is_some_and(|k| k.matches(input))
        {
            self.vi_swallowed_release = None;
            return true;
        }
        if self.vi.is_active() {
            return false;
        }

        let state = target.render_state();
        if !state
            .mode
            .contains(crate::engine::term::TermMode::REPORT_EVENT_TYPES)
        {
            return false;
        }

        let (effective_ev, base_char) = resolve_key_for_pty(
            &input.event,
            input.ext_mods,
            input.key_base,
            input.physical_key,
            state.mode,
        );
        if let Some(bytes) = translate_rune_key_event(
            &effective_ev,
            input.ext_mods,
            base_char,
            state.mode,
            KeyEventType::Release,
        ) {
            target.write_pty(bytes);
            true
        } else {
            false
        }
    }

    /// Refreshes `Ctrl+hover` URL/path underline immediately when `Ctrl` is pressed or released
    /// while the pointer rests over the terminal (`App::on_modifiers`).
    /// Returns `true` strictly when `hovered_link` changed.
    pub fn handle_modifiers_changed(&mut self, mods: rune::Mods) -> bool {
        if self.pointer.mouse_pressed {
            return false;
        }
        let Some((mx, my)) = self.pointer.mouse_pos else {
            return false;
        };
        let state = self.render_state.load();
        let (col, row) = self.metrics.pixel_to_cell(
            mx,
            my,
            self.config.padding,
            state.columns,
            state.screen_lines,
        );
        let next_hover = self
            .pointer
            .check_hover_link(&state, row, col, mods.ctrl)
            .map(|(_, span)| span);
        if self.hovered_link != next_hover {
            self.hovered_link = next_hover;
            true
        } else {
            false
        }
    }

    /// Processes a Wayland / desktop [`rune::Ime`] event (`Ime::Preedit` inline composition &
    /// `Ime::Commit` PTY delivery). Returns `true` when visible UI state changed.
    pub fn handle_ime_event<T: TerminalPointerTarget>(
        &mut self,
        ime: &rune::Ime,
        target: &mut T,
    ) -> bool {
        use crate::engine::grid::Scroll;

        match ime {
            rune::Ime::Preedit(text, cursor, _clauses) => {
                if text.is_empty() {
                    self.ime_preedit.take().is_some()
                } else {
                    let next = Some((text.clone(), *cursor));
                    if self.ime_preedit != next {
                        self.ime_preedit = next;
                        true
                    } else {
                        false
                    }
                }
            }
            rune::Ime::Commit(text) => {
                let had_preedit = self.ime_preedit.take().is_some();
                if self.vi.is_active() {
                    if self.vi.is_awaiting_find_char()
                        && let Some(ch) = text.chars().next()
                        && !ch.is_control()
                    {
                        let ev = rune::KeyEvent {
                            key: rune::Key::Text(ch.to_string()),
                            mods: rune::Mods::NONE,
                        };
                        if let crate::terminal::vi_controller::ViCommand::Engine(act) =
                            handle_rune_vi_key(&mut self.vi, &ev)
                        {
                            let _ = target.vi_action(act);
                            return true;
                        }
                    }
                    return had_preedit;
                }
                if !text.is_empty() {
                    let state = target.render_state();
                    if !state.is_alt_screen
                        && self.config.scroll_on_keystroke
                        && state.display_offset > 0
                    {
                        target.scroll_display(Scroll::Bottom);
                    }
                    self.cursor_blink_visible = true;
                    self.pointer.on_key_typed();
                    target.write_pty(text.as_bytes().to_vec());
                    true
                } else {
                    had_preedit
                }
            }
            rune::Ime::Disabled => self.ime_preedit.take().is_some(),
            rune::Ime::Enabled | rune::Ime::Select(_) => false,
        }
    }
}

/// Builds the native Rune GPU element tree for `TerminalView` sized to its natural grid.
pub fn terminal_view(view: &mut TerminalViewState, key: &str, scale: f32) -> El {
    terminal_view_sized(view, key, scale, None)
}

/// Builds the native Rune GPU element tree for `TerminalView`, optionally filling an
/// explicit pane viewport `(width, height)` so the terminal background covers fractional
/// remainder pixels seamlessly.
pub fn terminal_view_sized(
    view: &mut TerminalViewState,
    key: &str,
    scale: f32,
    viewport_size: Option<(f32, f32)>,
) -> El {
    let scale = if scale.is_finite() && scale > 0.0 {
        scale
    } else {
        1.0
    };
    view.metrics.ensure_updated(&view.config.font, scale);
    let state = view.render_state.load();

    let pad = snap_grid(view.config.padding, scale);
    let cw = view.metrics.char_width;
    let ch = view.metrics.char_height;
    let baseline = view.metrics.baseline;
    let text_style = view.metrics.text_style;

    let osc_colors = state.custom_colors.as_deref();
    let bg_color = view.palette.resolved_background(osc_colors);
    let fg_color = view.palette.resolved_foreground(osc_colors);

    let grid_w = (state.columns as f32 * cw).max(cw);
    let grid_h = (state.screen_lines as f32 * ch).max(ch);
    let (total_w, total_h) = match viewport_size {
        Some((vw, vh)) => (vw.max(1.0), vh.max(1.0)),
        None => (pad * 2.0 + grid_w, pad * 2.0 + grid_h),
    };

    // Zero GPU / row-cache footprint while hidden or occluded (`set_visible(false)`).
    if !view.visible {
        return el().key(key).size(total_w, total_h);
    }

    // 1. Kitty Graphics 3-layer placements (`BelowCellBg`, `BelowText`, `AboveText`).
    // Resolve up front so we know whether `BelowText` placements are active; when absent
    // (the common case), cell backgrounds embed directly inside `GridRow::fill` for single-pass
    // `DrawnRow` GPU instance replay.
    let kitty_palette_epoch = view.palette.revision.wrapping_mul(31) ^ state.colors_generation;
    view.kitty_cache.retain_live(&state);
    let kitty_below_bg = render_kitty_layer(
        &state,
        KittyLayer::BelowCellBg,
        "bg",
        key,
        &mut view.kitty_cache,
        &view.palette,
        kitty_palette_epoch,
        pad,
        cw,
        ch,
        scale,
    );
    let kitty_below_text = render_kitty_layer(
        &state,
        KittyLayer::BelowText,
        "mid",
        key,
        &mut view.kitty_cache,
        &view.palette,
        kitty_palette_epoch,
        pad,
        cw,
        ch,
        scale,
    );
    let kitty_above_text = render_kitty_layer(
        &state,
        KittyLayer::AboveText,
        "top",
        key,
        &mut view.kitty_cache,
        &view.palette,
        kitty_palette_epoch,
        pad,
        cw,
        ch,
        scale,
    );
    let embed_fills_in_grid = kitty_below_text.is_empty();

    let epoch = RowCacheEpochKey {
        metrics_revision: view.metrics.revision,
        palette_revision: view.palette.revision,
        osc_colors_hash: state.colors_generation,
        dim_factor_bits: view.config.dim_factor.to_bits(),
        draw_background: view.config.draw_background,
        bold_is_bright: view.config.bold_is_bright,
        embed_fills_in_grid,
    };
    view.cache.sync_epoch(epoch);

    // 2. Build or reuse `Rc<GridRow>` for each visible row from the 2-generation cache.
    let mut bg_shape = rune::Shape::new();
    let mut grid_rows: Vec<Rc<GridRow>> = Vec::with_capacity(state.screen_lines);

    for row_idx in 0..state.screen_lines {
        let start = row_idx * state.columns;
        let end = start + state.columns;
        if end > state.cells.len() {
            break;
        }
        let row_cells = &state.cells[start..end];
        let row_hash = hash_row_cells(row_cells, state.columns);

        let cached = if let Some(hit) = view.cache.get(row_hash) {
            hit
        } else {
            let built = build_cached_row(
                row_cells,
                &view.palette,
                osc_colors,
                text_style,
                cw,
                ch,
                view.config.dim_factor,
                view.config.bold_is_bright,
                embed_fills_in_grid,
            );
            view.cache.insert(row_hash, built.clone());
            built
        };

        if !embed_fills_in_grid {
            let y0 = pad + row_idx as f32 * ch;
            let y1 = pad + (row_idx + 1) as f32 * ch;
            for &(s_col, e_col, rcol) in &cached.bg_spans {
                let rect = snap_box_edges(
                    pad + f32::from(s_col) * cw,
                    y0,
                    pad + f32::from(e_col) * cw,
                    y1,
                    scale,
                );
                bg_shape = bg_shape.rect(rect, rcol);
            }
        }

        grid_rows.push(cached.grid_row);
    }

    let caret_cell = resolve_visible_caret_cell(&state, view.config.default_cursor_shape);
    let grid_cols = state.columns.min(u16::MAX as usize) as u16;
    let mut grid_el = grid(grid_cols, cw, ch, grid_rows)
        .key(format!("{key}-grid"))
        .label("Terminal")
        .color(fg_color)
        .absolute(pad, pad);
    if let Some((caret_col, caret_row)) = caret_cell {
        grid_el = grid_el.grid_caret(caret_col, caret_row);
    }
    if view.focused {
        grid_el = grid_el
            .ime_cursor()
            .ime_purpose(rune::ImePurpose::Terminal)
            .ime_option_as_alt(true);
    }

    // 3. Dynamic overlays (selection, dual-path search highlights, link hover underline, debug grid):
    // kept strictly outside `RowPaintCache` so mouse drags, search typing, link hovers,
    // and cursor blinks reuse 100% of cached `Rc<GridRow>`s without reshaping!
    let mut overlay_shape = append_selection_rects(
        rune::Shape::new(),
        &state,
        view.palette.selection_bg,
        pad,
        cw,
        ch,
        scale,
    );

    if view.config.show_vte_grid {
        overlay_shape = append_vte_debug_grid(
            overlay_shape,
            state.columns,
            state.screen_lines,
            pad,
            cw,
            ch,
            scale,
        );
    }

    let effective_pattern = view
        .active_search_regex
        .clone()
        .or_else(|| view.search_query.as_deref().map(regex::escape));
    if let Some(ref pattern) = effective_pattern {
        let literal = view.search_query.as_deref();
        let matches = view.search_cache.resolve(
            &state,
            pattern,
            literal,
            view.search_case_insensitive,
            view.search_force_alt_screen,
        );
        overlay_shape = append_search_match_rects(
            overlay_shape,
            &state,
            matches,
            view.palette.search_match_bg,
            view.palette.search_active_bg,
            pad,
            cw,
            ch,
            scale,
        );
    } else {
        view.search_cache.clear();
    }

    if let Some((h_row, h_start, h_end)) = view.hovered_link {
        overlay_shape = append_hover_underline(
            overlay_shape,
            h_row,
            h_start,
            h_end,
            fg_color,
            pad,
            cw,
            ch,
            baseline,
            scale,
        );
    }

    // 4. Cursor overlay + reverse-video glyph under solid block cursor.
    let (cursor_shape, cursor_glyph) = build_cursor_overlay(
        &state,
        &view.palette,
        view.config.default_cursor_shape,
        view.config.cursor_blinking,
        view.focused,
        view.cursor_blink_visible,
        pad,
        cw,
        ch,
        scale,
    );

    let mut root = el().key(key).size(total_w, total_h).clip_rounded(0.0);
    if view.pointer.pointer_hidden_by_typing {
        root = root.cursor(rune::Cursor::Hidden);
    } else if view.hovered_link.is_some() {
        root = root.cursor(rune::Cursor::Pointer);
    } else if let Some(shape_name) = state.pointer_shape {
        root = root.cursor(osc22_to_rune_cursor(shape_name));
    } else {
        root = root.cursor(rune::Cursor::Text);
    }
    if view.config.draw_background {
        root = root.fill(bg_color);
    }

    // Layer order:
    //   Kitty(BelowCellBg) -> [optional cell bg canvas when BelowText Kitty active]
    //   -> Kitty(BelowText) -> rune::grid (fills + glyphs + decorations + box-drawing + a11y)
    //   -> Kitty(AboveText) -> selection/search/hover overlay -> cursor.
    for k_el in kitty_below_bg {
        root = root.child(k_el);
    }

    if !bg_shape.is_empty() {
        root = root.child(
            canvas(bg_shape)
                .key(format!("{key}-bg"))
                .absolute(0.0, 0.0)
                .size(total_w, total_h),
        );
    }

    for k_el in kitty_below_text {
        root = root.child(k_el);
    }

    root = root.child(grid_el);

    for k_el in kitty_above_text {
        root = root.child(k_el);
    }

    if !overlay_shape.is_empty() {
        root = root.child(
            canvas(overlay_shape)
                .key(format!("{key}-overlay"))
                .absolute(0.0, 0.0)
                .size(total_w, total_h),
        );
    }

    // Rune springs a keyed element to its new place and fades it in and out by default, so
    // everything that follows the cursor opts out of both.
    if !cursor_shape.is_empty() {
        root = root.child(
            canvas(cursor_shape)
                .key(format!("{key}-cursor"))
                .instant_changes()
                .transition(rune::Transition::none())
                .absolute(0.0, 0.0)
                .size(total_w, total_h),
        );
    }

    if let Some(cg) = cursor_glyph {
        let mut cstyle = text_style.tracking(0.0);
        if cg.bold {
            cstyle.weight = 700.0;
        }
        if cg.italic {
            cstyle.italic = true;
        }
        root = root.child(
            text(cg.text)
                .key(format!("{key}-cursor-glyph"))
                .instant_changes()
                .transition(rune::Transition::none())
                .font(cstyle)
                .color(cg.fg)
                .absolute(cg.x, cg.y)
                .size(cg.width + 2.0, cg.height),
        );
    }

    // Inline Wayland / Desktop IME preedit composition overlay at the active caret cell.
    if let Some((ref preedit_str, _)) = view.ime_preedit
        && !preedit_str.is_empty()
    {
        let (c_col, c_row) = caret_cell.unwrap_or((
            state.cursor_point.column.0.min(u16::MAX as usize) as u16,
            state.cursor_point.line.0.max(0).min(u16::MAX as i32) as u16,
        ));
        let pre_cols = preedit_str.chars().count().max(1) as f32;
        let [px, py, _pw, ph] = snap_box_edges(
            pad + f32::from(c_col) * cw,
            pad + f32::from(c_row) * ch,
            (pad + (f32::from(c_col) + pre_cols * 2.0) * cw).min(total_w - pad),
            pad + (f32::from(c_row) + 1.0) * ch,
            scale,
        );
        let cursor_col = view.palette.resolved_cursor(osc_colors);
        root = root.child(
            el().key(format!("{key}-ime-preedit"))
                .instant_changes()
                .transition(rune::Transition::none())
                .absolute(px, py)
                .h(ph)
                .fill(bg_color)
                .child(
                    text(preedit_str.clone())
                        .font(text_style)
                        .color(fg_color)
                        .text_decoration(
                            rune::text::TextDecoration::underline(0..preedit_str.len())
                                .color(cursor_col),
                        ),
                ),
        );
    }

    root
}

/// Builds a deterministic synthetic `RenderState` fixture showcasing ANSI 16/256/24-bit colors,
/// bold/italic/dim/inverse SGR, single/double/undercurl/dotted/dashed underlines with SGR 58
/// custom colors, OSC 8 hyperlinks, Emoji ZWJ (`👨‍👩‍👧‍👦`), flags (`🇺🇸`), skin tone (`👍🏽`), Powerline pills,
/// procedural box-drawing borders, and a block cursor.
#[must_use]
pub fn demo_terminal_fixture(cols: usize, rows: usize) -> Arc<ArcSwap<RenderState>> {
    use base64::Engine;

    let mut h = crate::terminal::HeadlessTerminal::new(cols, rows);
    let fixture = concat!(
        "\x1b[38;2;126;200;104m\u{e0b6}\x1b[48;2;126;200;104;38;2;29;29;32;1mboxxy-rune\x1b[0;38;2;126;200;104m\u{e0b4}\x1b[0m \x1b[38;2;125;196;228m~/projects/boxxy-rune\x1b[0m \x1b[33m(phase-4)\x1b[0m\r\n",
        "$ \x1b[1mANSI\x1b[0m \x1b[3mItalic\x1b[0m \x1b[2mDim\x1b[0m \x1b[7mInverse\x1b[0m \x1b[9mStrike\x1b[0m\r\n",
        "Underlines: \x1b[4mSingle\x1b[0m  \x1b[4:2mDouble\x1b[0m  \x1b[4:3;58:2::224:108:117mUndercurl\x1b[0m  \x1b[4:4;58:2::245:185:113mDotted\x1b[0m  \x1b[4:5;58:2::125:196:228mDashed\x1b[0m\r\n",
        "Emoji ZWJ: 👨‍👩‍👧‍👦  👍🏽  ❤️  🇺🇸  🇯🇵  日本語  ╭──┬──╮\r\n",
        "24-bit: \x1b[48;2;46;92;64m\x1b[38;2;235;237;240m PASS \x1b[0m \x1b[48;2;140;45;55m\x1b[38;2;255;255;255m ERR \x1b[0m \x1b]8;;https://boxxy.dev\x1b\\boxxy.dev\x1b]8;;\x1b\\\r\n",
        "$ cargo test -p boxxy-vte"
    );
    h.feed(fixture.as_bytes());

    // Place a 4x4 Kitty RGBA gradient and a 4x2 Kitty `f=8` palette-indexed banner on rows 7..10.
    if rows >= 10 && cols >= 30 {
        let mut rgba = Vec::with_capacity(4 * 4 * 4);
        for y in 0..4u8 {
            for x in 0..4u8 {
                rgba.extend_from_slice(&[80 + x * 45, 200 - y * 30, 120 + y * 35, 255]);
            }
        }
        let rgba_b64 = base64::engine::general_purpose::STANDARD.encode(&rgba);
        let indexed_b64 =
            base64::engine::general_purpose::STANDARD.encode([1u8, 2, 3, 4, 5, 6, 9, 10]);
        let kitty_seq = format!(
            "\x1b[8;3H\x1b_Gq=2,a=T,C=1,i=101,f=32,s=4,v=4,c=6,r=3;{rgba_b64}\x1b\\\
             \x1b[8;11H\x1b_Gq=2,a=T,C=1,i=102,f=8,s=4,v=2,c=8,r=3;{indexed_b64}\x1b\\\
             \x1b[6;26H"
        );
        h.feed(kitty_seq.as_bytes());
    }

    let mut rs = RenderState::default();
    rs.update_from(&mut h.term, 1);
    Arc::new(ArcSwap::from_pointee(rs))
}
