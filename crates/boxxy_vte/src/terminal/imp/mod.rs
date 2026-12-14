use crate::engine::event::Event;
use crate::terminal::backend::TerminalBackend;
use gtk4::glib;
use gtk4::prelude::*;
use gtk4::subclass::prelude::*;
use std::cell::{Cell, RefCell};
use std::collections::HashMap;

pub(crate) mod clipboard;
mod dnd;
mod gestures;
pub(crate) mod kitty;
mod painter;

// ─── Regex match rule ────────────────────────────────────────────────────────
pub struct MatchRule {
    pub id: i32,
    pub regex: regex::Regex,
    pub cursor_name: String,
}

#[derive(Default)]
pub struct SearchViewportCache {
    pub generation: u64,
    pub display_offset: i32,
    pub query: String,
    pub case_sensitive: bool,
    pub matches: Vec<crate::engine::selection::SelectionRange>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct RowCacheEpochKey {
    pub columns: usize,
    pub char_width_bits: u64,
    pub char_height_bits: u64,
    pub offset_y_bits: u32,
    pub scale_milli: u32,
    pub is_dimmed: bool,
    pub palette_generation: u64,
    pub colors_generation: u64,
    pub font_generation: u64,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ViewportGridCacheKey {
    pub generation: u64,
    pub display_offset: i32,
    pub epoch: RowCacheEpochKey,
    pub search_hash: u64,
}

pub(super) type TitleCallback = Box<dyn Fn(String) + 'static>;
pub(super) type CwdCallback = Box<dyn Fn(String) + 'static>;
pub(super) type ProgressCallback = Box<dyn Fn(u8, u8) + 'static>;
pub(super) type BellCallback = Box<dyn Fn() + 'static>;
pub(super) type ExitCallback = Box<dyn Fn(i32) + 'static>;

pub(super) type Osc133ACallback = Box<dyn Fn() + 'static>;
pub(super) type Osc133BCallback = Box<dyn Fn() + 'static>;
pub(super) type Osc133CCallback = Box<dyn Fn() + 'static>;
pub(super) type Osc133DCallback = Box<dyn Fn(Option<i32>) + 'static>;
pub(super) type AltScreenCallback = Box<dyn Fn(bool) + 'static>;
pub(super) type ContextMenuCallback = Box<dyn Fn(f64, f64) + 'static>;
pub(super) type ViModeCallback = Box<dyn Fn(crate::terminal::vi_controller::ViModeStatus) + 'static>;
pub(super) type ViSearchCallback = Box<dyn Fn(bool) + 'static>;
pub(super) type ViAskClawCallback = Box<dyn Fn(String) + 'static>;
pub(super) type ShaderEventWakeCallback = Box<dyn Fn() + 'static>;

pub struct TerminalWidget {
    pub backend: RefCell<Option<TerminalBackend>>,
    pub mouse_pressed: Cell<bool>,
    pub tui_drag_start: Cell<Option<(usize, usize)>>,
    pub tui_drag_end: Cell<Option<(usize, usize)>>,
    pub last_osc52_text: RefCell<Option<String>>,
    pub osc52_clipboard_fallback: RefCell<Option<String>>,
    pub clipboard_changed_handler: RefCell<Option<(gtk4::gdk::Clipboard, glib::SignalHandlerId)>>,
    pub fg_color: RefCell<Option<gtk4::gdk::RGBA>>,
    pub bg_color: RefCell<Option<gtk4::gdk::RGBA>>,
    pub palette: RefCell<Vec<gtk4::gdk::RGBA>>,
    pub show_grid: Cell<bool>,
    pub cell_width_scale: Cell<f64>,
    pub cell_height_scale: Cell<f64>,
    pub font_desc: RefCell<Option<gtk4::pango::FontDescription>>,
    pub padding: Cell<f32>,
    pub padding_handler_id: RefCell<Option<glib::SignalHandlerId>>,
    pub cursor_color: RefCell<Option<gtk4::gdk::RGBA>>,
    pub cursor_blinking: Cell<bool>,
    pub cursor_visible: Cell<bool>,
    pub cursor_blink_id: RefCell<Option<glib::SourceId>>,
    pub cursor_shape: Cell<crate::engine::ansi::CursorShape>,
    pub search_query: RefCell<Option<String>>,
    pub search_literal: RefCell<Option<String>>,
    pub search_case_sensitive: Cell<bool>,
    pub search_wrap_around: Cell<bool>,
    pub invert_scroll: Cell<bool>,
    pub scroll_accumulator: Cell<f64>,
    pub vadjustment: RefCell<Option<gtk4::Adjustment>>,
    pub vadjustment_handler: RefCell<Option<glib::SignalHandlerId>>,
    pub hadjustment: RefCell<Option<gtk4::Adjustment>>,
    pub hscroll_policy: Cell<gtk4::ScrollablePolicy>,
    pub vscroll_policy: Cell<gtk4::ScrollablePolicy>,
    pub match_rules: RefCell<Vec<MatchRule>>,
    pub next_match_tag: Cell<i32>,
    pub mouse_pos: Cell<Option<(f64, f64)>>,
    pub last_mouse_cell: Cell<Option<(usize, usize)>>,
    pub drag_start_pos: Cell<Option<(f64, f64)>>,
    pub selection_dragged: Cell<bool>,
    pub last_selection_point: Cell<
        Option<(
            usize,
            crate::engine::index::Column,
            crate::engine::index::Side,
        )>,
    >,
    pub autoscroll_source_id: RefCell<Option<glib::SourceId>>,
    pub hovered_hyperlink: RefCell<Option<String>>,
    pub hovered_regex_match: Cell<Option<(usize, usize, usize)>>, // (row, start_col, end_col)
    pub mouse_autohide: Cell<bool>,
    pub pointer_hidden_by_typing: Cell<bool>,
    pub applied_cursor_name: Cell<&'static str>,
    pub pressed_keycodes: RefCell<Vec<u32>>,
    pub scroll_on_keystroke: Cell<bool>,
    pub scroll_on_output: Cell<bool>,
    pub title_callback: RefCell<Option<TitleCallback>>,
    pub cwd_callback: RefCell<Option<CwdCallback>>,
    pub progress_callback: RefCell<Option<ProgressCallback>>,
    pub bell_callback: RefCell<Option<BellCallback>>,
    pub exit_callback: RefCell<Option<ExitCallback>>,
    pub osc_133_a_callback: RefCell<Option<Osc133ACallback>>,
    pub osc_133_b_callback: RefCell<Option<Osc133BCallback>>,
    pub osc_133_c_callback: RefCell<Option<Osc133CCallback>>,
    pub osc_133_d_callback: RefCell<Option<Osc133DCallback>>,
    pub alt_screen_callback: RefCell<Option<AltScreenCallback>>,
    pub last_alt_screen: Cell<bool>,
    pub context_menu_callback: RefCell<Option<ContextMenuCallback>>,
    pub vi_controller: RefCell<crate::terminal::vi_controller::ViController>,
    pub vi_swallowed_keycode: Cell<Option<u32>>,
    pub vi_mode_callback: RefCell<Option<ViModeCallback>>,
    pub vi_search_callback: RefCell<Option<ViSearchCallback>>,
    pub vi_ask_claw_callback: RefCell<Option<ViAskClawCallback>>,
    pub last_cwd: RefCell<Option<String>>,
    pub im_context: RefCell<gtk4::IMContext>,
    pub kitty_textures: RefCell<HashMap<u32, (u64, u64, gtk4::gdk::Texture)>>,
    pub is_dimmed: Cell<bool>,
    pub cached_search_regex: RefCell<Option<(String, bool, regex::Regex)>>,
    pub visible_search_matches: RefCell<Vec<crate::engine::selection::SelectionRange>>,
    pub search_viewport_cache: RefCell<SearchViewportCache>,
    pub cached_char_size: Cell<Option<(f64, f64)>>,
    pub cached_scale_milli: Cell<u32>,
    pub surface_scale_handler: RefCell<Option<(gtk4::gdk::Surface, glib::SignalHandlerId)>>,
    pub surface_state_handler: RefCell<Option<(gtk4::gdk::Surface, glib::SignalHandlerId)>>,
    pub cached_layout: RefCell<Option<gtk4::pango::Layout>>,
    pub frosted_glass: Cell<bool>,
    pub draw_background: Cell<bool>,
    pub cursor_hidden_by_shader: Cell<bool>,
    pub last_keystroke_instant: Cell<Option<std::time::Instant>>,
    pub last_focus_instant: Cell<Option<std::time::Instant>>,
    pub last_cursor_change_instant: Cell<Option<std::time::Instant>>,
    pub tracked_cursor_point: Cell<Option<(i32, usize, i32)>>,
    pub current_cursor_rect: Cell<[f32; 4]>,
    pub previous_cursor_rect: Cell<[f32; 4]>,
    pub current_cursor_style: Cell<i32>,
    pub previous_cursor_style: Cell<i32>,
    pub current_cursor_rgba: Cell<[f32; 4]>,
    pub previous_cursor_rgba: Cell<[f32; 4]>,
    pub osc133_shader_state: Cell<(u8, i32, Option<std::time::Instant>)>,
    pub osc9_shader_progress: Cell<(u8, u8)>,
    pub shader_event_wake_cb: RefCell<Option<ShaderEventWakeCallback>>,
    pub palette_generation: Cell<u64>,
    pub font_generation: Cell<u64>,
    pub row_cache_epoch: Cell<Option<RowCacheEpochKey>>,
    pub row_node_cache: RefCell<HashMap<u64, Option<gtk4::gsk::RenderNode>>>,
    pub row_node_cache_prev: RefCell<HashMap<u64, Option<gtk4::gsk::RenderNode>>>,
    pub cached_grid_node: RefCell<Option<(ViewportGridCacheKey, Option<gtk4::gsk::RenderNode>)>>,
}

impl Default for TerminalWidget {
    fn default() -> Self {
        Self {
            backend: RefCell::new(None),
            mouse_pressed: Cell::new(false),
            tui_drag_start: Cell::new(None),
            tui_drag_end: Cell::new(None),
            last_osc52_text: RefCell::new(None),
            osc52_clipboard_fallback: RefCell::new(None),
            clipboard_changed_handler: RefCell::new(None),
            fg_color: RefCell::new(None),
            bg_color: RefCell::new(None),
            palette: RefCell::new(Vec::new()),
            show_grid: Cell::new(false),
            cell_width_scale: Cell::new(1.0),
            cell_height_scale: Cell::new(1.0),
            font_desc: RefCell::new(None),
            padding: Cell::new(0.0),
            padding_handler_id: RefCell::new(None),
            cursor_color: RefCell::new(None),
            cursor_blinking: Cell::new(true),
            cursor_visible: Cell::new(true),
            cursor_blink_id: RefCell::new(None),
            cursor_shape: Cell::new(crate::engine::ansi::CursorShape::Block),
            search_query: RefCell::new(None),
            search_literal: RefCell::new(None),
            search_case_sensitive: Cell::new(false),
            search_wrap_around: Cell::new(true),
            invert_scroll: Cell::new(false),
            scroll_accumulator: Cell::new(0.0),
            vadjustment: RefCell::new(None),
            vadjustment_handler: RefCell::new(None),
            hadjustment: RefCell::new(None),
            hscroll_policy: Cell::new(gtk4::ScrollablePolicy::Minimum),
            vscroll_policy: Cell::new(gtk4::ScrollablePolicy::Minimum),
            match_rules: RefCell::new(Vec::new()),
            mouse_pos: Cell::new(None),
            last_mouse_cell: Cell::new(None),
            drag_start_pos: Cell::new(None),
            selection_dragged: Cell::new(false),
            last_selection_point: Cell::new(None),
            autoscroll_source_id: RefCell::new(None),
            hovered_hyperlink: RefCell::new(None),
            hovered_regex_match: Cell::new(None),
            mouse_autohide: Cell::new(false),
            pointer_hidden_by_typing: Cell::new(false),
            applied_cursor_name: Cell::new(""),
            pressed_keycodes: RefCell::new(Vec::new()),
            scroll_on_keystroke: Cell::new(true),
            scroll_on_output: Cell::new(false),
            next_match_tag: Cell::new(1),
            title_callback: RefCell::new(None),
            cwd_callback: RefCell::new(None),
            progress_callback: RefCell::new(None),
            bell_callback: RefCell::new(None),
            exit_callback: RefCell::new(None),
            osc_133_a_callback: RefCell::new(None),
            osc_133_b_callback: RefCell::new(None),
            osc_133_c_callback: RefCell::new(None),
            osc_133_d_callback: RefCell::new(None),
            alt_screen_callback: RefCell::new(None),
            last_alt_screen: Cell::new(false),
            context_menu_callback: RefCell::new(None),
            vi_controller: RefCell::new(crate::terminal::vi_controller::ViController::new()),
            vi_swallowed_keycode: Cell::new(None),
            vi_mode_callback: RefCell::new(None),
            vi_search_callback: RefCell::new(None),
            vi_ask_claw_callback: RefCell::new(None),
            last_cwd: RefCell::new(None),
            im_context: RefCell::new(gtk4::IMMulticontext::new().upcast::<gtk4::IMContext>()),
            kitty_textures: RefCell::new(HashMap::new()),
            is_dimmed: Cell::new(false),
            cached_search_regex: RefCell::new(None),
            visible_search_matches: RefCell::new(Vec::new()),
            search_viewport_cache: RefCell::new(SearchViewportCache::default()),
            cached_char_size: Cell::new(None),
            cached_scale_milli: Cell::new(0),
            surface_scale_handler: RefCell::new(None),
            surface_state_handler: RefCell::new(None),
            cached_layout: RefCell::new(None),
            frosted_glass: Cell::new(false),
            draw_background: Cell::new(true),
            cursor_hidden_by_shader: Cell::new(false),
            last_keystroke_instant: Cell::new(None),
            last_focus_instant: Cell::new(None),
            last_cursor_change_instant: Cell::new(None),
            tracked_cursor_point: Cell::new(None),
            current_cursor_rect: Cell::new([0.0; 4]),
            previous_cursor_rect: Cell::new([0.0; 4]),
            current_cursor_style: Cell::new(0),
            previous_cursor_style: Cell::new(0),
            current_cursor_rgba: Cell::new([0.85, 0.85, 0.85, 1.0]),
            previous_cursor_rgba: Cell::new([0.85, 0.85, 0.85, 1.0]),
            osc133_shader_state: Cell::new((0, 0, None)),
            osc9_shader_progress: Cell::new((0, 0)),
            shader_event_wake_cb: RefCell::new(None),
            palette_generation: Cell::new(0),
            font_generation: Cell::new(0),
            row_cache_epoch: Cell::new(None),
            row_node_cache: RefCell::new(HashMap::new()),
            row_node_cache_prev: RefCell::new(HashMap::new()),
            cached_grid_node: RefCell::new(None),
        }
    }
}

const PROP_VADJUSTMENT: usize = 1;
const PROP_HADJUSTMENT: usize = 2;
const PROP_VSCROLL_POLICY: usize = 3;
const PROP_HSCROLL_POLICY: usize = 4;

#[glib::object_subclass]
impl ObjectSubclass for TerminalWidget {
    const NAME: &'static str = "BoxxyTerminalWidget";
    type Type = super::TerminalWidget;
    type ParentType = gtk4::Widget;
    type Interfaces = (gtk4::Scrollable,);

    fn class_init(klass: &mut Self::Class) {
        klass.set_css_name("boxxyterminalwidget");
    }
}

impl ScrollableImpl for TerminalWidget {}

impl ObjectImpl for TerminalWidget {
    fn properties() -> &'static [glib::ParamSpec] {
        static PROPS: std::sync::OnceLock<Vec<glib::ParamSpec>> = std::sync::OnceLock::new();
        PROPS.get_or_init(|| {
            vec![
                glib::ParamSpecOverride::for_interface::<gtk4::Scrollable>("vadjustment"),
                glib::ParamSpecOverride::for_interface::<gtk4::Scrollable>("hadjustment"),
                glib::ParamSpecOverride::for_interface::<gtk4::Scrollable>("vscroll-policy"),
                glib::ParamSpecOverride::for_interface::<gtk4::Scrollable>("hscroll-policy"),
            ]
        })
    }

    fn set_property(&self, id: usize, value: &glib::Value, _pspec: &glib::ParamSpec) {
        match id {
            PROP_VADJUSTMENT => {
                let adj: Option<gtk4::Adjustment> = value.get().unwrap();
                self.obj().set_vadjustment(adj.as_ref());
            }
            PROP_HADJUSTMENT => {
                let adj: Option<gtk4::Adjustment> = value.get().unwrap();
                self.hadjustment.replace(adj);
                self.obj().notify("hadjustment");
            }
            PROP_VSCROLL_POLICY => {
                let policy: gtk4::ScrollablePolicy = value.get().unwrap();
                self.vscroll_policy.set(policy);
                self.obj().notify("vscroll-policy");
            }
            PROP_HSCROLL_POLICY => {
                let policy: gtk4::ScrollablePolicy = value.get().unwrap();
                self.hscroll_policy.set(policy);
                self.obj().notify("hscroll-policy");
            }
            _ => unimplemented!("Unknown property id {id}"),
        }
    }

    fn property(&self, id: usize, _pspec: &glib::ParamSpec) -> glib::Value {
        match id {
            PROP_VADJUSTMENT => self.vadjustment.borrow().to_value(),
            PROP_HADJUSTMENT => self.hadjustment.borrow().to_value(),
            PROP_VSCROLL_POLICY => self.vscroll_policy.get().to_value(),
            PROP_HSCROLL_POLICY => self.hscroll_policy.get().to_value(),
            _ => unimplemented!("Unknown property id {id}"),
        }
    }

    fn constructed(&self) {
        self.parent_constructed();
        let obj = self.obj();
        obj.set_hexpand(true);
        obj.set_vexpand(true);
        obj.set_focusable(true);
        obj.set_can_focus(true);

        self.setup_controllers();
        self.setup_drag_and_drop();
    }
}

impl TerminalWidget {
    #[inline]
    pub(crate) fn notify_shader_event_wake(&self) {
        if let Some(ref cb) = *self.shader_event_wake_cb.borrow() {
            cb();
        }
    }

    pub(crate) fn invalidate_font_metrics(&self) {
        self.cached_char_size.set(None);
        self.cached_layout.replace(None);
        self.font_generation
            .set(self.font_generation.get().wrapping_add(1));
        self.invalidate_row_cache();
    }

    pub(crate) fn invalidate_row_cache(&self) {
        self.row_cache_epoch.set(None);
        self.row_node_cache.borrow_mut().clear();
        self.row_node_cache_prev.borrow_mut().clear();
        self.cached_grid_node.replace(None);
    }

    #[inline]
    pub(crate) fn is_effectively_visible(&self, widget: &super::TerminalWidget) -> bool {
        if !widget.is_mapped() {
            return false;
        }
        if let Some(toplevel) = widget
            .native()
            .and_then(|n| n.surface())
            .and_then(|s| s.downcast::<gtk4::gdk::Toplevel>().ok())
        {
            return !toplevel
                .state()
                .contains(gtk4::gdk::ToplevelState::SUSPENDED);
        }
        true
    }

    pub(crate) fn sync_visibility(&self, widget: &super::TerminalWidget) {
        let visible = self.is_effectively_visible(widget);
        if let Some(b) = self.backend.borrow().as_ref() {
            b.set_visible(visible);
        }
        if visible {
            if widget.has_focus() {
                widget.start_cursor_blink();
            }
            widget.queue_draw();
            widget.update_scroll_adjustment();
        } else {
            self.stop_autoscroll();
            widget.stop_cursor_blink();
            self.kitty_textures.borrow_mut().clear();
            self.row_node_cache.borrow_mut().clear();
            self.row_node_cache_prev.borrow_mut().clear();
            self.cached_grid_node.replace(None);
        }
    }

    #[inline]
    pub(crate) fn fractional_scale(&self, widget: &super::TerminalWidget) -> f64 {
        widget
            .native()
            .and_then(|n| n.surface())
            .map(|s| s.scale())
            .filter(|&s| s > 0.0)
            .unwrap_or_else(|| (widget.scale_factor() as f64).max(1.0))
    }

    #[inline]
    pub(crate) fn scale_milli(&self, widget: &super::TerminalWidget) -> u32 {
        (self.fractional_scale(widget) * 1000.0).round() as u32
    }

    pub(crate) fn get_or_create_layout(
        &self,
        widget: &super::TerminalWidget,
    ) -> gtk4::pango::Layout {
        let scale_milli = self.scale_milli(widget);
        if self.cached_scale_milli.get() != scale_milli {
            self.cached_scale_milli.set(scale_milli);
            self.invalidate_font_metrics();
        }
        if let Some(layout) = self.cached_layout.borrow().as_ref() {
            return layout.clone();
        }
        let pango_ctx = widget.pango_context();
        let layout = gtk4::pango::Layout::new(&pango_ctx);
        if let Some(ref fd) = *self.font_desc.borrow() {
            layout.set_font_description(Some(fd));
        } else {
            let mut font_desc = gtk4::pango::FontDescription::new();
            font_desc.set_family("Monospace");
            font_desc.set_size(12 * gtk4::pango::SCALE);
            layout.set_font_description(Some(&font_desc));
        }
        self.cached_layout.replace(Some(layout.clone()));
        layout
    }

    pub(crate) fn get_char_size(&self, widget: &super::TerminalWidget) -> (f64, f64) {
        let scale_milli = self.scale_milli(widget);
        if self.cached_scale_milli.get() != scale_milli {
            self.cached_scale_milli.set(scale_milli);
            self.invalidate_font_metrics();
        }
        if let Some(cs) = self.cached_char_size.get() {
            return cs;
        }
        let layout = self.get_or_create_layout(widget);
        layout.set_attributes(None);
        layout.set_text("A");
        let (_, logical) = layout.extents();
        // Preserve Pango's exact logical advance width (in 1/1024 Pango units) so
        // multi-character text runs never drift from cell backgrounds, underlines,
        // or the cursor position.
        let w_pango = if (self.cell_width_scale.get() - 1.0).abs() > f64::EPSILON {
            let diff =
                (logical.width() as f64 * (self.cell_width_scale.get() - 1.0)).round() as i32;
            (logical.width() + diff).max(gtk4::pango::SCALE) as f64
        } else {
            logical.width() as f64
        };
        let raw_w = w_pango / gtk4::pango::SCALE as f64;
        let raw_h =
            (logical.height() as f64 / gtk4::pango::SCALE as f64) * self.cell_height_scale.get();
        let cs = (raw_w.max(1.0), raw_h.max(1.0));
        self.cached_char_size.set(Some(cs));
        cs
    }

    fn setup_event_loop(&self, receiver: async_channel::Receiver<Event>) {
        let obj_weak = self.obj().downgrade();
        glib::spawn_future_local(async move {
            fn handle_title(widget: &super::TerminalWidget, title: String) {
                if let Some(f) = widget.imp().title_callback.borrow().as_ref() {
                    f(title.clone());
                }
                let new_cwd = widget.imp().backend.borrow().as_ref().and_then(|b| b.cwd());
                if let Some(cwd) = new_cwd {
                    let mut last = widget.imp().last_cwd.borrow_mut();
                    if last.as_deref() != Some(cwd.as_str()) {
                        *last = Some(cwd.clone());
                        drop(last);
                        if let Some(f) = widget.imp().cwd_callback.borrow().as_ref() {
                            f(cwd);
                        }
                    }
                }
            }

            while let Ok(event) = receiver.recv().await {
                if let Some(widget) = obj_weak.upgrade() {
                    match event {
                        Event::Wakeup => {
                            let mut alt_changed = None;
                            let mut cursor_moved = false;
                            if let Some(backend) = widget.imp().backend.borrow().as_ref() {
                                backend.clear_pending_wakeups();
                                let is_alt = backend.is_alt_screen();
                                if widget.imp().last_alt_screen.replace(is_alt) != is_alt {
                                    alt_changed = Some(is_alt);
                                }
                                let state = backend.render_state.load();
                                let cp = if state.mode.contains(crate::engine::term::TermMode::VI) {
                                    state.vi_cursor_point
                                } else {
                                    state.cursor_point
                                };
                                let style_key = state
                                    .cursor_style
                                    .map_or(0, |s| s.shape as i32);
                                let cur_key = (cp.line.0, cp.column.0, style_key);
                                if widget.imp().tracked_cursor_point.replace(Some(cur_key))
                                    != Some(cur_key)
                                {
                                    cursor_moved = true;
                                }
                                if widget.imp().scroll_on_output.get()
                                    && !widget.imp().mouse_pressed.get()
                                    && !widget.is_vi_mode()
                                    && !is_alt
                                    && state.display_offset > 0
                                {
                                    backend.scroll_display(crate::engine::grid::Scroll::Bottom);
                                }
                            }
                            if cursor_moved {
                                widget
                                    .imp()
                                    .last_cursor_change_instant
                                    .set(Some(std::time::Instant::now()));
                                widget.imp().notify_shader_event_wake();
                            }
                            if let Some(is_alt) = alt_changed {
                                if widget.imp().vi_controller.borrow_mut().clear_visual() {
                                    widget.notify_vi_mode_changed();
                                }
                                if let Some(f) = widget.imp().alt_screen_callback.borrow().as_ref()
                                {
                                    f(is_alt);
                                }
                            }
                            if widget.imp().is_effectively_visible(&widget) {
                                if widget.imp().mouse_pos.get().is_some() {
                                    widget.imp().refresh_mouse_cursor(&widget);
                                }
                                widget.queue_draw();
                                widget.update_scroll_adjustment();
                            }
                        }
                        Event::MouseCursorDirty => {
                            if widget.imp().mouse_pos.get().is_some() {
                                widget.imp().refresh_mouse_cursor(&widget);
                            }
                        }
                        Event::PtyWrite(text) => {
                            if let Some(backend) = widget.imp().backend.borrow().as_ref() {
                                backend.write_to_pty(text.into_bytes());
                            }
                        }
                        Event::Title(title) => {
                            handle_title(&widget, title);
                        }
                        Event::CwdChanged(cwd) => {
                            let mut last = widget.imp().last_cwd.borrow_mut();
                            if last.as_deref() != Some(cwd.as_str()) {
                                *last = Some(cwd.clone());
                                drop(last);
                                if let Some(f) = widget.imp().cwd_callback.borrow().as_ref() {
                                    f(cwd);
                                }
                            }
                        }
                        Event::ProgressChanged { state, progress } => {
                            widget.imp().osc9_shader_progress.set((state, progress));
                            if let Some(f) = widget.imp().progress_callback.borrow().as_ref() {
                                f(state, progress);
                            }
                        }
                        Event::Osc133A => {
                            if let Some(f) = widget.imp().osc_133_a_callback.borrow().as_ref() {
                                f();
                            }
                        }
                        Event::Osc133B => {
                            if let Some(f) = widget.imp().osc_133_b_callback.borrow().as_ref() {
                                f();
                            }
                        }
                        Event::Osc133C => {
                            widget.imp().osc133_shader_state.set((
                                1,
                                0,
                                Some(std::time::Instant::now()),
                            ));
                            widget.imp().notify_shader_event_wake();
                            if let Some(f) = widget.imp().osc_133_c_callback.borrow().as_ref() {
                                f();
                            }
                        }
                        Event::Osc133D(ec) => {
                            let code = ec.unwrap_or(0);
                            let st = if code == 0 { 2 } else { 3 };
                            widget.imp().osc133_shader_state.set((
                                st,
                                code,
                                Some(std::time::Instant::now()),
                            ));
                            widget.imp().notify_shader_event_wake();
                            if let Some(f) = widget.imp().osc_133_d_callback.borrow().as_ref() {
                                f(ec);
                            }
                        }
                        Event::ResetTitle => {
                            handle_title(&widget, "Terminal".to_string());
                        }
                        Event::Bell => {
                            if let Some(f) = widget.imp().bell_callback.borrow().as_ref() {
                                f();
                            }
                        }
                        Event::ChildExit(code) => {
                            if let Some(f) = widget.imp().exit_callback.borrow().as_ref() {
                                f(code.code().unwrap_or(0));
                            }
                        }
                        Event::Exit => {
                            if let Some(f) = widget.imp().exit_callback.borrow().as_ref() {
                                f(0);
                            }
                        }
                        Event::ClipboardStore(ty, text) => {
                            widget.imp().handle_clipboard_store(&widget, ty, text);
                        }
                        Event::ClipboardLoad(ty, formatter) => {
                            let (cb, fallback) =
                                if ty == crate::engine::term::ClipboardType::Selection {
                                    (widget.display().primary_clipboard(), None)
                                } else {
                                    (
                                        widget.clipboard(),
                                        widget.imp().osc52_clipboard_fallback.borrow().clone(),
                                    )
                                };
                            let widget_weak = widget.downgrade();
                            glib::spawn_future_local(async move {
                                if let Some(text) =
                                    clipboard::read_clipboard_text_resilient(&cb, fallback).await
                                    && let Some(widget) = widget_weak.upgrade()
                                {
                                    let response = formatter(&text);
                                    if let Some(backend) = widget.imp().backend.borrow().as_ref() {
                                        backend.write_to_pty(response.into_bytes());
                                    }
                                }
                            });
                        }
                        Event::ColorRequest(index, formatter) => {
                            let imp = widget.imp();
                            let dfg = (*imp.fg_color.borrow())
                                .unwrap_or_else(|| gtk4::gdk::RGBA::new(0.8, 0.8, 0.8, 1.0));
                            let dbg = (*imp.bg_color.borrow())
                                .unwrap_or_else(|| gtk4::gdk::RGBA::new(0.05, 0.05, 0.05, 1.0));
                            let rgba = if index == 256 {
                                dfg
                            } else if index == 257 {
                                dbg
                            } else if index == 258 {
                                (*imp.cursor_color.borrow()).unwrap_or(dfg)
                            } else {
                                imp.palette.borrow().get(index).cloned().unwrap_or(dfg)
                            };
                            let rgb = crate::engine::ansi::Rgb {
                                r: (rgba.red() * 255.0).round() as u8,
                                g: (rgba.green() * 255.0).round() as u8,
                                b: (rgba.blue() * 255.0).round() as u8,
                            };
                            let resp = formatter(rgb);
                            if let Some(backend) = widget.imp().backend.borrow().as_ref() {
                                backend.write_to_pty(resp.into_bytes());
                            }
                        }
                        Event::TextAreaSizeRequest(formatter) => {
                            let cs = widget.imp().get_char_size(&widget);
                            let pad = widget.imp().padding.get() as f64;
                            let inner_w = (widget.width() as f64 - 2.0 * pad).max(1.0);
                            let inner_h = (widget.height() as f64 - 2.0 * pad).max(1.0);
                            let cols = (inner_w / cs.0).floor().max(1.0) as u16;
                            let lines = (inner_h / cs.1).floor().max(1.0) as u16;
                            let resp = formatter(crate::engine::event::WindowSize {
                                num_cols: cols,
                                num_lines: lines,
                                cell_width: cs.0.round().max(1.0) as u16,
                                cell_height: cs.1.round().max(1.0) as u16,
                                pixel_width: (cols as f64 * cs.0).round().max(1.0) as u16,
                                pixel_height: (lines as f64 * cs.1).round().max(1.0) as u16,
                            });
                            if let Some(backend) = widget.imp().backend.borrow().as_ref() {
                                backend.write_to_pty(resp.into_bytes());
                            }
                        }
                        _ => {}
                    }
                } else {
                    break;
                }
            }
        });
    }

    pub fn set_dimmed(&self, dimmed: bool) {
        if self.is_dimmed.get() != dimmed {
            self.is_dimmed.set(dimmed);
            self.obj().queue_draw();
        }
    }

    pub(crate) fn detach_pty(&self) {
        self.backend.replace(None);
    }

    pub(crate) fn attach_pty(&self, master_fd: std::os::unix::io::OwnedFd) {
        self.attach_pty_with_replay(master_fd, Vec::new());
    }

    pub(crate) fn attach_pty_with_replay(
        &self,
        master_fd: std::os::unix::io::OwnedFd,
        replay_bytes: Vec<u8>,
    ) {
        self.detach_pty();
        let (sender, receiver) = async_channel::unbounded::<Event>();
        let backend = TerminalBackend::from_fd_with_replay(sender, master_fd, replay_bytes);
        backend.set_visible(self.is_effectively_visible(&self.obj()));
        self.backend.replace(Some(backend));
        let (w, h) = (self.obj().width(), self.obj().height());
        if w > 0 && h > 0 {
            let cs = self.get_char_size(&self.obj());
            let pad = self.padding.get() as f64;
            let cols = ((w as f64 - 2.0 * pad) / cs.0).floor().max(1.0) as usize;
            let lines = ((h as f64 - 2.0 * pad) / cs.1).floor().max(1.0) as usize;
            let grid_px_w = (cols as f64 * cs.0).round().max(1.0) as i32;
            let grid_px_h = (lines as f64 * cs.1).round().max(1.0) as i32;
            if let Some(b) = self.backend.borrow().as_ref() {
                b.resize(cols, lines, cs.0, cs.1, grid_px_w, grid_px_h);
            }
        }
        self.setup_event_loop(receiver);
        self.obj().queue_draw();
    }

    pub(crate) fn spawn(&self, working_dir: Option<&str>, command: &[&str]) {
        let (sender, receiver) = async_channel::unbounded::<Event>();
        let mut opts = crate::engine::tty::Options::default();
        opts.env
            .insert("TERM".to_string(), "xterm-256color".to_string());
        opts.env
            .insert("COLORTERM".to_string(), "truecolor".to_string());
        if let Some(wd) = working_dir {
            opts.working_directory = Some(std::path::PathBuf::from(wd));
        }
        if !command.is_empty() {
            opts.shell = Some(crate::engine::tty::Shell::new(
                command[0].to_string(),
                command[1..].iter().map(|s| s.to_string()).collect(),
            ));
        }
        let backend = TerminalBackend::new(sender, opts);
        backend.set_visible(self.is_effectively_visible(&self.obj()));
        self.backend.replace(Some(backend));
        self.setup_event_loop(receiver);
        self.obj().queue_draw();
    }

    pub(crate) fn selected_text(&self) -> Option<String> {
        let backend_ref = self.backend.borrow();
        let backend = backend_ref.as_ref()?;
        let state = backend.render_state.load();
        if let Some(text) = state.selection_text() {
            return Some(text);
        }
        if let Some(text) = self
            .last_osc52_text
            .borrow()
            .clone()
            .filter(|s| !s.is_empty())
        {
            return Some(text);
        }
        if state
            .mode
            .intersects(crate::engine::term::TermMode::MOUSE_MODE)
            && let (Some(start), Some(end)) = (self.tui_drag_start.get(), self.tui_drag_end.get())
        {
            return state.extract_tui_selection(start, end);
        }
        None
    }

    pub(crate) fn copy_clipboard(&self) {
        if let Some(text) = self.selected_text() {
            self.osc52_clipboard_fallback.replace(None);
            clipboard::set_clipboard_text_utf8(&self.obj().display().primary_clipboard(), &text);
            clipboard::set_clipboard_text_utf8(&self.obj().clipboard(), &text);
            return;
        }
        if let Some(backend) = self.backend.borrow().as_ref() {
            backend.copy_selection(crate::engine::term::ClipboardType::Clipboard);
        }
    }

    pub(crate) fn has_selection(&self) -> bool {
        if self
            .backend
            .borrow()
            .as_ref()
            .is_some_and(|b| b.has_selection())
        {
            return true;
        }
        self.selected_text().is_some()
    }

    pub(crate) fn export_ansi_snapshot(&self) -> Vec<u8> {
        let backend_ref = self.backend.borrow();
        let Some(backend) = backend_ref.as_ref() else {
            return Vec::new();
        };
        backend.render_state.load().export_ansi_snapshot()
    }

    pub(crate) fn paste_text(&self, text: &str) {
        if text.is_empty() {
            return;
        }
        self.obj().exit_vi_mode();
        if let Some(b) = self.backend.borrow().as_ref() {
            if !b.is_alt_screen() && self.scroll_on_keystroke.get() {
                b.scroll_display(crate::engine::grid::Scroll::Bottom);
            }
            b.paste(text.to_string());
        }
    }

    pub(crate) fn has_clipboard_text(&self) -> bool {
        let cb = self.obj().clipboard();
        if clipboard::clipboard_has_text_format(&cb) {
            return true;
        }
        !cb.is_local()
            && !clipboard::clipboard_formats_non_empty(&cb.formats())
            && self
                .osc52_clipboard_fallback
                .borrow()
                .as_ref()
                .is_some_and(|s| !s.is_empty())
    }

    pub(crate) fn paste_clipboard(&self) {
        let cb = self.obj().clipboard();
        let fallback = self.osc52_clipboard_fallback.borrow().clone();
        let ow = self.obj().downgrade();
        glib::spawn_future_local(async move {
            if let Some(text) = clipboard::read_clipboard_text_resilient(&cb, fallback).await
                && !text.is_empty()
                && let Some(w) = ow.upgrade()
            {
                w.imp().paste_text(text.as_str());
            }
        });
    }

    pub(crate) fn search(&self, dir: crate::engine::index::Direction) {
        if let Some(q) = self.search_query.borrow().clone()
            && let Some(b) = self.backend.borrow().as_ref()
        {
            b.search(
                q,
                dir,
                !self.search_case_sensitive.get(),
                self.search_wrap_around.get(),
            );
        }
    }
}

impl WidgetImpl for TerminalWidget {
    fn measure(&self, _: gtk4::Orientation, _: i32) -> (i32, i32, i32, i32) {
        (100, 400, -1, -1)
    }

    fn size_allocate(&self, width: i32, height: i32, baseline: i32) {
        self.parent_size_allocate(width, height, baseline);
        let cs = self.get_char_size(&self.obj());
        let pad = self.padding.get() as f64;
        if cs.0 > 0.0 && cs.1 > 0.0 {
            let cols = ((width as f64 - 2.0 * pad) / cs.0).floor().max(1.0) as usize;
            let lines = ((height as f64 - 2.0 * pad) / cs.1).floor().max(1.0) as usize;
            let grid_px_w = (cols as f64 * cs.0).round().max(1.0) as i32;
            let grid_px_h = (lines as f64 * cs.1).round().max(1.0) as i32;
            if let Some(b) = self.backend.borrow().as_ref() {
                b.resize(cols, lines, cs.0, cs.1, grid_px_w, grid_px_h);
            }
        }
        self.obj().update_scroll_adjustment();
    }

    fn snapshot(&self, snapshot: &gtk4::Snapshot) {
        self.paint_snapshot(snapshot);
    }

    fn map(&self) {
        self.parent_map();
        self.sync_visibility(&self.obj());
    }

    fn unmap(&self) {
        self.parent_unmap();
        self.sync_visibility(&self.obj());
    }

    fn realize(&self) {
        self.parent_realize();
        self.bind_clipboard_observer(&self.obj());
        if let Some(surface) = self.obj().native().and_then(|n| n.surface()) {
            let obj_weak = self.obj().downgrade();
            let id = surface.connect_notify_local(Some("scale"), move |_, _| {
                if let Some(widget) = obj_weak.upgrade() {
                    widget.imp().invalidate_font_metrics();
                    widget.queue_resize();
                    widget.queue_draw();
                }
            });
            self.surface_scale_handler
                .replace(Some((surface.clone(), id)));

            let obj_weak_state = self.obj().downgrade();
            let state_id = surface.connect_notify_local(Some("state"), move |_, _| {
                if let Some(widget) = obj_weak_state.upgrade() {
                    widget.imp().sync_visibility(&widget);
                }
            });
            self.surface_state_handler
                .replace(Some((surface, state_id)));
        }
        let im = self.im_context.borrow();
        im.set_client_widget(Some(&*self.obj()));
        if self.obj().has_focus() {
            im.focus_in();
            drop(im);
            self.obj().start_cursor_blink();
        }
    }

    fn unrealize(&self) {
        self.unbind_clipboard_observer();
        self.stop_autoscroll();
        self.obj().stop_cursor_blink();
        if let Some((surface, id)) = self.surface_scale_handler.borrow_mut().take() {
            surface.disconnect(id);
        }
        if let Some((surface, id)) = self.surface_state_handler.borrow_mut().take() {
            surface.disconnect(id);
        }
        self.im_context
            .borrow()
            .set_client_widget(None::<&gtk4::Widget>);
        self.parent_unrealize();
    }
}
