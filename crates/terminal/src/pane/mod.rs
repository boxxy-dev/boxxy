//! Per-pane state, lazy auxiliary UI allocation, OSD state, and PTY/Claw lifecycle.

#![forbid(unsafe_code)]

pub mod claw;
pub mod clipboard;
pub mod close;
pub mod command;
mod drag;
pub mod shaders;
pub mod spawn;
pub mod vi;
pub mod view;
mod workspace;

pub use command::RunningCommand;
pub use shaders::{PaneShaderState, set_shader_on_battery_cached};
pub use vi::{PaneViAsyncOp, open_uri_or_path_with_tx};

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use arc_swap::ArcSwap;
use boxxy_claw_protocol::{AgentStatus, ClawMessage};
use boxxy_settings::{
    CursorShape as PrefCursorShape, ImagePreviewTrigger, PaneMoveHandleMode, Settings,
};
use boxxy_themes::{load_palette, parse_rune_color};
use boxxy_vte::engine::ansi::CursorShape as VteCursorShape;
use boxxy_vte::engine::event::{Event as VteEvent, WindowSize};
use boxxy_vte::engine::event_loop::Msg as VteLoopMsg;
use boxxy_vte::engine::grid::Scroll as VteScroll;
use boxxy_vte::engine::term::{ClipboardType, RenderState, TermMode};
use boxxy_vte::terminal::TerminalBackend;
use boxxy_vte::view::{
    AUTOSCROLL_INTERVAL_MS, NoopPointerTarget, PointerDragInput, PointerDragOutcome,
    TerminalKeyInput, TerminalKeyOutcome, TerminalPalette, TerminalViewState,
};
use rune::{Color, Ime, MagnifyEvent, Mods, Phase, Tx, WakeKey, WheelEvent};

/// Duration (`750 ms`) the terminal overlay scrollbar remains revealed after a scroll gesture
/// returns to `display_offset == 0`, matching Rune `ScrollBarStyle` (`HOLD`) and GTK4 overlay scrolling.
pub const TERMINAL_SCROLLBAR_HOLD_SECS: f64 = 0.75;

/// Shared [`WakeKey`] used to expire transient terminal scrollback overlay indicator pulses at 0 Hz rest.
pub const WAKE_TERMINAL_SCROLLBAR: WakeKey = WakeKey::new(0xB0CC_0601);

use crate::agent_manager::SubscriptionGuard;
use crate::app_menu::{AppMenuAction, AppMenuContext, AppMenuState, AppMenuSurface};
use crate::events::PaneOutput;
use crate::preview::MediaPreviewState;
use crate::search_bar::{SearchBarAction, SearchBarKeyEffect, SearchBarState};
use crate::split_tree::Direction;
use boxxy_vte::engine::index::Direction as VteDirection;

/// Isolated drag payload for split-pane drag-and-drop so external OS file/text drags
/// never match or flash the split drop-zone overlay.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PaneDragPayload {
    pub pane_id: String,
    pub tab_id: String,
}

/// Lightweight passive corner indicator state kept on every pane without
/// allocating `TerminalOverlay`, `SearchBar`, or `AppMenu`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PassiveClawBadge {
    pub visible: bool,
    pub character_name: Option<String>,
    pub character_hex: Option<String>,
    pub active_tool: Option<String>,
    /// A command the user typed has failed. The agent looks at it only when asked.
    pub lazy_error: bool,
    pub is_evicted: bool,
}

/// `OSC 9;4` terminal progress bar state.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Osc94Progress {
    #[default]
    Hidden,
    Normal(f32),
    Error(f32),
    Indeterminate,
    Paused(f32),
}

/// Pass-through (`hit_test: false`) OSD overlays for a terminal pane.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct OsdState {
    /// Transient `Cols × Rows` resize dimensions pill.
    pub resize_dims: Option<(usize, usize)>,
    /// Vi / Copy Mode status badge (e.g. `"VI NORMAL"`, `"VI VISUAL · 3"`, `"VI LINE"`, `"VI BLOCK"`).
    pub vi_badge: Option<String>,
    /// Whether the active Vi badge represents a Visual mode (`v`, `V`, `Ctrl+v`) for amber styling.
    pub vi_is_visual: bool,
    /// `OSC 9;4` taskbar/pane progress bar.
    pub progress: Osc94Progress,
}

/// Lazily allocated auxiliary UI state for a pane.
/// Fresh shell panes hold `aux: None` so they allocate zero `SearchBar`, `AppMenu`,
/// `MediaPreview`, or Claw drawer state until first activation.
#[derive(Clone, Debug, Default)]
pub struct PaneAuxUi {
    pub search_bar: SearchBarState,
    pub app_menu: AppMenuState,
    pub media_preview: MediaPreviewState,
    pub claw_drawer_open: bool,
    pub claw_input_focused: bool,
    pub claw_overlay: boxxy_claw_widget::TerminalOverlayState,
}

/// UI actions emitted by [`view::terminal_pane_view`] back to the owning tab/window.
#[derive(Clone, Debug, PartialEq)]
pub enum PaneAction {
    Focus(String),
    PointerDrag {
        pane_id: String,
        input: PointerDragInput,
    },
    PointerHover {
        pane_id: String,
        x: f32,
        y: f32,
        mods: Mods,
    },
    PointerLeave(String),
    SecondaryPress {
        pane_id: String,
        x: f32,
        y: f32,
        /// The same point in window points, where the menu opens.
        window: (f32, f32),
        mods: Mods,
    },
    Wheel {
        pane_id: String,
        event: WheelEvent,
    },
    Magnify {
        pane_id: String,
        event: MagnifyEvent,
    },
    ScrollbarHover {
        pane_id: String,
        hovered: bool,
    },
    ScrollbarDrag {
        pane_id: String,
        phase: Phase,
        dy: f32,
        pane_height: f32,
        cancelled: bool,
    },
    /// A right-click on the Claw drawer, in window points.
    OpenDrawerMenu {
        pane_id: String,
        x: f32,
        y: f32,
    },
    DropFiles {
        pane_id: String,
        paths: Vec<PathBuf>,
    },
    DropText {
        pane_id: String,
        text: String,
    },
    Search(String, SearchBarAction),
    Menu(String, AppMenuAction),
    ClawOverlay(String, boxxy_claw_widget::OverlayAction),
    /// Ask the agent about the failed command.
    ClickLazyError(String),
    DismissLazyError(String),
    /// An action from a row of the Claw conversation.
    ClawTimeline(String, boxxy_claw_ui::TimelineAction),
    StartPaneDrag(PaneDragPayload),
    /// The drag ended, with or without a drop.
    EndPaneDrag,
    /// The pointer over this pane, in its points, or none after it left.
    HoverDragLane {
        pane_id: String,
        y: Option<f32>,
        /// Whether a mouse button is down.
        pressing: bool,
    },
    /// The side of this pane that a dragged pane would take, or none after it left.
    HoverDropZone(String, Option<Direction>),
    CompleteDrop {
        source: String,
        target: String,
        direction: Direction,
    },
}

/// Complete per-pane state wrapping [`TerminalViewState`], optional live [`TerminalBackend`],
/// passive Claw/OSD indicators, and strictly lazy [`PaneAuxUi`].
pub struct PaneState {
    pub id: String,
    pub layout_tag: String,
    pub view: TerminalViewState,
    pub backend: Option<TerminalBackend>,
    pub pid: Option<u32>,
    pub working_dir: Option<String>,
    pub title: Option<String>,
    pub foreground_process: Option<String>,
    /// The command that the shell is running, if any.
    pub running_command: Option<RunningCommand>,
    pub hold_on_exit: bool,
    pub force_terminate_on_close: bool,
    pub is_claw_active: bool,
    pub is_proactive: bool,
    pub is_pinned: bool,
    pub is_web_search: bool,
    pub is_vibe: bool,
    pub session_status: AgentStatus,
    /// Claw conversation, allocated on first use.
    pub claw: Option<Box<claw::ClawPaneState>>,
    /// How the user appears in the conversation.
    claw_user: boxxy_claw_ui::character_style::Speaker,
    pub passive_badge: PassiveClawBadge,
    pub osd: OsdState,
    /// Shows the character in the corner only when it has something to say.
    pub hide_character_badge: bool,
    /// Whether the `OSC 9;4` bar shows.
    pub show_progress: bool,
    /// The largest picture a link preview shows, in logical pixels.
    pub preview_max: (f32, f32),
    /// Lazily allocated on first `Ctrl+Shift+F`, right-click, OSC 8 preview, or `Ctrl+/`.
    pub aux: Option<Box<PaneAuxUi>>,
    pub drag_lane_hovered: bool,
    pub shader_mark: Option<u32>,
    pub last_command: Option<String>,
    /// Whether the overlay vertical scrollbar is hidden (mirrors `Settings::hide_scrollbars`).
    pub hide_scrollbars: bool,
    /// Whether the pointer is hovering over the overlay vertical scrollbar track/thumb.
    pub scrollbar_hovered: bool,
    /// Whether the user is actively dragging the overlay vertical scrollbar thumb.
    pub scrollbar_dragging: bool,
    /// Whether the pointer is inside the right-edge reveal strip (`[width - 22, width]`).
    pub scrollbar_edge_revealed: bool,
    /// Rune virtual-clock deadline (`tx.clock() + 0.75`) holding the overlay scrollbar visible after scrolling.
    pub scrollbar_pulse_until: Option<f64>,
    /// Saved `display_offset` on scrollbar drag `Phase::Down` for smooth scrubbing & cancel restore.
    pub scrollbar_drag_start_offset: i32,
    pub(crate) last_viewport_width: f32,
    /// Configured OSC 8 media preview trigger (`Click` via `Shift+Click`, `Hover`, or `None`).
    pub image_preview_trigger: ImagePreviewTrigger,
    /// Whether the enclosing OS window currently holds focus (Wayland `OSC 52` seat guard).
    pub window_focused: Rc<Cell<bool>>,
    /// Whether this pane currently holds effective terminal focus (`pane && tab && window && !overview`).
    pub effective_pty_focused: bool,
    /// Live Stage 1/2 `BoxxyShaderCompositor` pass cache & event telemetry.
    pub shaders: PaneShaderState,
    /// Most recent text observed on the external clipboard (avoids clobbering identical `wl-copy`).
    pub last_external_clipboard: Rc<RefCell<Option<String>>>,
    /// Last resolved dark-vs-light background state for `DECSET 2031` (`COLOR_SCHEME_UPDATES`).
    pub(crate) last_bg_is_dark: Option<bool>,
    /// Drawer settings, kept here because the drawer itself is allocated later.
    pub(crate) overlay_prefs: boxxy_claw_widget::OverlayPrefs,
    /// Last `(cols, rows, char_width_bits, char_height_bits)` sent to `backend.resize(...)`.
    pub(crate) last_pty_grid: Option<(usize, usize, u32, u32)>,
    pub(crate) vi_pending_enter: bool,
    pub(crate) vi_pending_visual: bool,
    pub(crate) last_sync_yank_dedup: Option<String>,
    pub(crate) _subscriptions: Vec<SubscriptionGuard>,
}

/// A pane id unique across tabs, windows and processes: the daemon keys character claims by it.
#[must_use]
pub fn new_pane_id() -> String {
    format!("pane-{}", uuid::Uuid::new_v4().simple())
}

impl PaneState {
    /// Creates a new pane backed by a lock-free `ArcSwap<RenderState>` (for headless tests,
    /// visual scenes, or pre-spawn initial frames). Allocates **zero** auxiliary UI state.
    #[must_use]
    pub fn new_with_render_state(
        id: impl Into<String>,
        render_state: Arc<ArcSwap<RenderState>>,
    ) -> Self {
        let id = id.into();
        Self {
            layout_tag: id.clone(),
            id,
            view: TerminalViewState::new(render_state),
            backend: None,
            pid: None,
            working_dir: None,
            title: None,
            foreground_process: None,
            running_command: None,
            hold_on_exit: false,
            force_terminate_on_close: false,
            is_claw_active: false,
            is_proactive: false,
            is_pinned: false,
            is_web_search: false,
            is_vibe: false,
            session_status: AgentStatus::Off,
            claw: None,
            passive_badge: PassiveClawBadge::default(),
            osd: OsdState::default(),
            hide_character_badge: false,
            show_progress: true,
            preview_max: (320.0, 240.0),
            aux: None,
            drag_lane_hovered: false,
            shader_mark: None,
            last_command: None,
            hide_scrollbars: true,
            scrollbar_hovered: false,
            scrollbar_dragging: false,
            scrollbar_edge_revealed: false,
            scrollbar_pulse_until: None,
            scrollbar_drag_start_offset: 0,
            last_viewport_width: 0.0,
            image_preview_trigger: ImagePreviewTrigger::Click,
            window_focused: clipboard::new_window_focus_flag(),
            effective_pty_focused: true,
            shaders: PaneShaderState::new(),
            last_external_clipboard: Rc::new(RefCell::new(None)),
            last_bg_is_dark: None,
            overlay_prefs: boxxy_claw_widget::OverlayPrefs::default(),
            claw_user: claw::user_speaker(&boxxy_settings::UserProfile::default()),
            last_pty_grid: None,
            vi_pending_enter: false,
            vi_pending_visual: false,
            last_sync_yank_dedup: None,
            _subscriptions: Vec::new(),
        }
    }

    /// Creates a fresh blank shell pane with an empty `RenderState`.
    #[must_use]
    pub fn new_blank(id: impl Into<String>) -> Self {
        Self::new_with_render_state(id, Arc::new(ArcSwap::from_pointee(RenderState::default())))
    }

    /// Returns `true` if lazy auxiliary UI state (`SearchBar`/`AppMenu`/`MediaPreview`/Claw drawer)
    /// has been allocated for this pane.
    #[must_use]
    pub const fn is_aux_allocated(&self) -> bool {
        self.aux.is_some()
    }

    /// Lazily initializes and returns mutable access to [`PaneAuxUi`].
    pub fn aux_mut(&mut self) -> &mut PaneAuxUi {
        let prefs = self.overlay_prefs;
        self.aux.get_or_insert_with(|| {
            let mut aux = Box::<PaneAuxUi>::default();
            aux.claw_overlay.apply_prefs(prefs);
            aux
        })
    }

    /// Opens the standard `Ctrl+Shift+F` search bar (lazily allocating `aux`).
    pub fn open_search_bar(&mut self) {
        self.aux_mut().search_bar.open_standard();
        self.sync_search_query_to_view(false);
    }

    /// Opens the Vi `/` or `?` search bar (lazily allocating `aux`).
    pub fn open_vi_search(&mut self, forward: bool) {
        self.aux_mut().search_bar.open_vi(forward);
        self.sync_search_query_to_view(false);
    }

    /// Applies a [`SearchBarAction`] and synchronizes the viewport search query & scrollback search.
    pub fn apply_search_action(&mut self, action: SearchBarAction) {
        let is_alt = self.is_full_screen();
        match action {
            SearchBarAction::FocusInput => {
                self.aux_mut().search_bar.focused = true;
            }
            SearchBarAction::QueryChanged(q) => {
                self.aux_mut().search_bar.query = q;
                self.sync_search_query_to_view(false);
                if !self.view.vi.is_active()
                    && let Some(ref backend) = self.backend
                {
                    backend.clear_selection();
                }
            }
            SearchBarAction::FindPrevious => {
                self.sync_search_query_to_view(true);
                self.run_scrollback_search(VteDirection::Left);
            }
            SearchBarAction::FindNext => {
                self.sync_search_query_to_view(true);
                self.run_scrollback_search(VteDirection::Right);
            }
            SearchBarAction::ToggleMatchCase => {
                let sb = &mut self.aux_mut().search_bar;
                sb.match_case = !sb.match_case;
                self.view.search_case_insensitive = !sb.match_case;
                self.sync_search_query_to_view(is_alt);
                if !self.view.vi.is_active()
                    && let Some(ref backend) = self.backend
                {
                    backend.clear_selection();
                }
            }
            SearchBarAction::ToggleWholeWords => {
                let sb = &mut self.aux_mut().search_bar;
                sb.whole_words = !sb.whole_words;
                self.sync_search_query_to_view(false);
                if !self.view.vi.is_active()
                    && let Some(ref backend) = self.backend
                {
                    backend.clear_selection();
                }
            }
            SearchBarAction::ToggleRegex => {
                let sb = &mut self.aux_mut().search_bar;
                sb.use_regex = !sb.use_regex;
                self.sync_search_query_to_view(false);
                if !self.view.vi.is_active()
                    && let Some(ref backend) = self.backend
                {
                    backend.clear_selection();
                }
            }
            SearchBarAction::ToggleOptionsPopover => {
                let sb = &mut self.aux_mut().search_bar;
                sb.options_open = !sb.options_open;
            }
            SearchBarAction::Dismiss => {
                if let Some(ref mut aux) = self.aux {
                    aux.search_bar.dismiss(true);
                }
                self.view.search_query = None;
                self.view.active_search_regex = None;
                self.view.search_force_alt_screen = false;
                self.view.search_cache.clear();
                if !self.view.vi.is_active()
                    && let Some(ref backend) = self.backend
                {
                    backend.clear_selection();
                }
            }
        }
    }

    /// Applies a [`SearchBarAction`] against an explicit synchronous [`boxxy_vte::view::TerminalPointerTarget`].
    pub fn apply_search_action_on_target<T: boxxy_vte::view::TerminalPointerTarget>(
        &mut self,
        action: SearchBarAction,
        target: &mut T,
    ) {
        let dir_opt = match &action {
            SearchBarAction::FindPrevious => Some(VteDirection::Left),
            SearchBarAction::FindNext => Some(VteDirection::Right),
            _ => None,
        };
        let clear_sel = matches!(
            action,
            SearchBarAction::QueryChanged(_)
                | SearchBarAction::ToggleMatchCase
                | SearchBarAction::ToggleWholeWords
                | SearchBarAction::ToggleRegex
                | SearchBarAction::Dismiss
        );
        self.apply_search_action(action);
        if clear_sel && !self.view.vi.is_active() {
            target.set_selection(None);
        }
        if let (Some(dir), Some(pattern)) = (dir_opt, self.view.active_search_regex.clone()) {
            target.search_scrollback(pattern, dir, self.view.search_case_insensitive, true);
        }
    }

    /// Runs a full-scrollback regex search in `direction` when an `active_search_regex` is set.
    pub fn run_scrollback_search(&self, direction: VteDirection) {
        if let (Some(backend), Some(pattern)) = (
            self.backend.as_ref(),
            self.view.active_search_regex.as_ref(),
        ) {
            backend.search(
                pattern.clone(),
                direction,
                self.view.search_case_insensitive,
                true,
            );
        }
    }

    /// Returns `true` when this pane's floating Search Bar is open and owns keyboard input focus.
    #[must_use]
    pub fn is_search_input_focused(&self) -> bool {
        self.aux
            .as_ref()
            .is_some_and(|a| a.search_bar.open && a.search_bar.focused)
    }

    /// Returns `true` when this pane's Claw `TerminalOverlay` composer owns keyboard input focus.
    #[must_use]
    pub fn is_claw_input_focused(&self) -> bool {
        self.aux
            .as_ref()
            .is_some_and(|a| a.claw_drawer_open && a.claw_input_focused)
    }

    /// Routes a key press into the focused Search Bar. Keys aimed at the Claw composer are consumed
    /// here without effect: Rune edits that field, and none may reach the PTY.
    pub fn handle_focused_overlay_key(&mut self, ev: &rune::KeyEvent) -> bool {
        if self.is_search_input_focused() {
            let effect = self
                .aux
                .as_mut()
                .and_then(|a| a.search_bar.handle_focused_key(ev));
            if let Some(eff) = effect {
                match eff {
                    SearchBarKeyEffect::QueryUpdated => {
                        self.sync_search_query_to_view(false);
                    }
                    SearchBarKeyEffect::SubmitVi { forward } => {
                        self.view.vi.set_last_search_forward(forward);
                        self.sync_search_query_to_view(true);
                        self.run_scrollback_search(if forward {
                            VteDirection::Right
                        } else {
                            VteDirection::Left
                        });
                    }
                    SearchBarKeyEffect::FindPrevious => {
                        self.apply_search_action(SearchBarAction::FindPrevious);
                    }
                    SearchBarKeyEffect::FindNext => {
                        self.apply_search_action(SearchBarAction::FindNext);
                    }
                    SearchBarKeyEffect::Dismiss => {
                        self.apply_search_action(SearchBarAction::Dismiss);
                    }
                }
            }
            return true;
        }
        self.is_claw_input_focused()
    }

    fn sync_search_query_to_view(&mut self, force_on_alt_screen: bool) {
        let is_alt = self.is_full_screen();
        if let Some(ref aux) = self.aux {
            let sb = &aux.search_bar;
            let eff_q = sb.effective_viewport_query(is_alt, force_on_alt_screen);
            let has_eff_q = eff_q.is_some();
            self.view.search_query = if !sb.use_regex && !sb.whole_words {
                eff_q
            } else {
                None
            };
            self.view.active_search_regex = if has_eff_q {
                sb.compiled_pattern()
            } else {
                None
            };
            self.view.search_case_insensitive = !sb.match_case;
            self.view.search_force_alt_screen = force_on_alt_screen;
        }
    }

    /// Opens the right-click context menu at `(x, y)` (lazily allocating `aux`).
    pub fn open_context_menu(&mut self, x: f32, y: f32, context: AppMenuContext) {
        self.aux_mut().app_menu.show(x, y, context);
    }

    /// Dismisses any open context menu or unpinned media preview.
    pub fn dismiss_popovers(&mut self) {
        if let Some(ref mut aux) = self.aux {
            aux.app_menu.dismiss();
            aux.media_preview.hide_if_not_pinned();
        }
    }

    /// Processes a pointer press/drag/release gesture on this pane's terminal surface,
    /// wiring 25 ms `tx.drag_repeat_after` edge autoscroll, `PRIMARY` + clipboard
    /// auto-publish on selection completion, middle-click `PRIMARY` paste, `OSC 133`
    /// prompt click-to-move-cursor, Vi `GotoPoint`, and 3-button `MOUSE_MODE` reporting.
    pub fn apply_pointer_drag<S: 'static>(
        &mut self,
        input: PointerDragInput,
        tx: &mut Tx,
    ) -> PointerDragOutcome {
        if input.phase == rune::Phase::Down {
            self.dismiss_popovers();
            if let Some(ref mut aux) = self.aux {
                aux.search_bar.focused = false;
                aux.claw_input_focused = false;
                if !input.press_mods.shift {
                    aux.media_preview.clear();
                }
            }
        }

        let outcome = if let Some(ref mut backend) = self.backend {
            self.view.handle_pointer_drag(input, backend)
        } else {
            let rs = self.view.render_state.clone();
            let mut noop = NoopPointerTarget(&rs);
            self.view.handle_pointer_drag(input, &mut noop)
        };

        match outcome {
            PointerDragOutcome::ArmAutoscroll => {
                tx.drag_repeat_after(std::time::Duration::from_millis(AUTOSCROLL_INTERVAL_MS));
            }
            PointerDragOutcome::PublishSelection => {
                self.view.pointer.osc52_clipboard_fallback = None;
                let rs = self.view.render_state.clone();
                tx.offer_primary_selection(move |_: &S| {
                    rs.load().selection_text().unwrap_or_default()
                });
                if let Some(text) = self.view.render_state.load().selection_text()
                    && !text.is_empty()
                {
                    tx.copy(text);
                } else if let Some(ref backend) = self.backend {
                    backend.copy_selection(ClipboardType::Selection);
                    backend.copy_selection(ClipboardType::Clipboard);
                }
            }
            PointerDragOutcome::MiddleClickPaste => {
                self.paste_primary_with_tx(tx);
            }
            PointerDragOutcome::CtrlClick { col, row } => {
                let _ = self.handle_ctrl_click_at_cell(col, row, tx);
            }
            PointerDragOutcome::ShiftClick { col, row } => {
                let _ = self.handle_shift_click_preview(col, row, input.x, input.y);
            }
            PointerDragOutcome::ViMoved => {
                self.sync_vi_osd();
            }
            PointerDragOutcome::None | PointerDragOutcome::Osc133Moved => {}
        }

        outcome
    }

    /// Processes a terminal-focused key-down/repeat event on this pane, returning `(handled, async_vi_op)`.
    pub fn apply_key_down_with_vi<S: 'static>(
        &mut self,
        input: &TerminalKeyInput,
        tx: &mut Tx,
    ) -> (bool, Option<PaneViAsyncOp>) {
        if self.handle_focused_overlay_key(&input.event) {
            return (true, None);
        }

        self.shaders.last_keystroke_secs = Some(self.shaders.elapsed_secs());
        let outcome = if let Some(ref mut backend) = self.backend {
            self.view.handle_terminal_key_down(input, backend)
        } else {
            let rs = self.view.render_state.clone();
            let mut noop = NoopPointerTarget(&rs);
            self.view.handle_terminal_key_down(input, &mut noop)
        };

        self.finish_key_down_outcome::<S>(outcome, tx)
    }

    /// Processes a terminal-focused key-down/repeat event against an explicit synchronous
    /// [`boxxy_vte::view::TerminalPointerTarget`] (e.g. `HeadlessPointerTarget` in unit tests).
    pub fn apply_key_down_on_target<S: 'static, T: boxxy_vte::view::TerminalPointerTarget>(
        &mut self,
        input: &TerminalKeyInput,
        target: &mut T,
        tx: &mut Tx,
    ) -> bool {
        if self.handle_focused_overlay_key(&input.event) {
            return true;
        }
        let outcome = self.view.handle_terminal_key_down(input, target);
        self.finish_key_down_outcome::<S>(outcome, tx).0
    }

    /// Processes a terminal-focused key-down/repeat event on this pane.
    pub fn apply_key_down<S: 'static>(&mut self, input: &TerminalKeyInput, tx: &mut Tx) -> bool {
        self.apply_key_down_with_vi::<S>(input, tx).0
    }

    fn finish_key_down_outcome<S: 'static>(
        &mut self,
        outcome: TerminalKeyOutcome,
        tx: &mut Tx,
    ) -> (bool, Option<PaneViAsyncOp>) {
        match outcome {
            TerminalKeyOutcome::NotHandled => (false, None),
            TerminalKeyOutcome::Consumed => (true, None),
            TerminalKeyOutcome::SelectionAdjusted => {
                let rs = self.view.render_state.clone();
                tx.offer_primary_selection(move |_: &S| {
                    rs.load().selection_text().unwrap_or_default()
                });
                (true, None)
            }
            TerminalKeyOutcome::CopyClipboard => {
                let _ = self.copy_selection_with_tx::<S>(tx);
                (true, None)
            }
            TerminalKeyOutcome::PastePrimary => {
                self.paste_primary_with_tx(tx);
                (true, None)
            }
            TerminalKeyOutcome::ViUpdated => {
                if self.view.vi.is_active() {
                    self.vi_pending_visual = self.view.vi.is_visual();
                    self.sync_vi_osd();
                } else {
                    self.on_vi_mode_exited();
                }
                (true, None)
            }
            TerminalKeyOutcome::ViYank(opt_text) => {
                if self.view.vi.is_active() {
                    self.sync_vi_osd();
                } else {
                    self.on_vi_mode_exited();
                }
                if let Some(text) = opt_text.filter(|s| !s.is_empty()) {
                    self.view.pointer.osc52_clipboard_fallback = None;
                    self.last_sync_yank_dedup = Some(text.clone());
                    let text_primary = text.clone();
                    tx.offer_primary_selection(move |_: &S| text_primary.clone());
                    tx.copy(text);
                }
                (true, None)
            }
            TerminalKeyOutcome::ViStartSearch { forward } => {
                self.open_vi_search(forward);
                self.sync_vi_osd();
                (true, None)
            }
            TerminalKeyOutcome::ViSearchNext { .. } => {
                self.sync_vi_osd();
                (true, None)
            }
            TerminalKeyOutcome::ViSearchWord { forward, sync_word } => {
                self.sync_vi_osd();
                if let Some(word) = sync_word {
                    self.apply_vi_word_search_highlight(&word);
                    (true, None)
                } else {
                    (true, self.enqueue_vi_search_word(forward))
                }
            }
            TerminalKeyOutcome::ViOpenLink { sync_uri } => {
                self.sync_vi_osd();
                if let Some(uri) = sync_uri {
                    let _ = open_uri_or_path_with_tx(&uri, self.working_dir.as_deref(), tx);
                    (true, None)
                } else {
                    (true, self.enqueue_vi_open_link())
                }
            }
            TerminalKeyOutcome::ViAskClaw { sync_text } => {
                if self.view.vi.is_active() {
                    (true, self.enqueue_vi_ask_claw_and_exit())
                } else {
                    self.on_vi_mode_exited();
                    self.open_claw_with_extracted_text(sync_text.as_deref());
                    (true, None)
                }
            }
        }
    }

    /// Processes a key-release event (`App::on_key_up_capture`) for Kitty `REPORT_EVENT_TYPES`.
    pub fn apply_key_up(&mut self, input: &TerminalKeyInput, tx: &mut Tx) -> bool {
        let handled = if let Some(ref mut backend) = self.backend {
            self.view.handle_terminal_key_up(input, backend)
        } else {
            let rs = self.view.render_state.clone();
            let mut noop = NoopPointerTarget(&rs);
            self.view.handle_terminal_key_up(input, &mut noop)
        };
        tx.live_only();
        handled
    }

    /// Updates `Ctrl+hover` link underlining immediately when modifier keys change.
    pub fn apply_modifiers_changed(&mut self, mods: Mods, tx: &mut Tx) {
        if !self.view.handle_modifiers_changed(mods) {
            tx.live_only();
        }
    }

    /// Snapshots up to 10,000 lines of scrollback off the UI thread and opens it in the host editor.
    pub fn open_scrollback_in_editor(&self) {
        let Some(ref backend) = self.backend else {
            return;
        };
        let notifier = backend.notifier.0.clone();
        let pane_id = self.id.clone();
        boxxy_sys_utils::runtime().spawn(async move {
            let (stx, srx) = tokio::sync::oneshot::channel();
            if notifier
                .send(VteLoopMsg::GetTextSnapshot(10_000, 0, stx))
                .is_ok()
                && let Ok(snapshot) = srx.await
            {
                let path = std::env::temp_dir().join(format!("boxxy-scrollback-{pane_id}.txt"));
                if std::fs::write(&path, snapshot).is_ok() {
                    let _ = rune::open_path(&path);
                }
            }
        });
    }

    /// Processes a Wayland / desktop [`Ime`] event (`Preedit` inline overlay & `Commit` PTY write).
    pub fn apply_ime(&mut self, ime: &Ime, tx: &mut Tx) -> bool {
        if matches!(ime, Ime::Commit(s) if !s.is_empty()) {
            self.shaders.last_keystroke_secs = Some(self.shaders.elapsed_secs());
        }
        let changed = if let Some(ref mut backend) = self.backend {
            self.view.handle_ime_event(ime, backend)
        } else {
            let rs = self.view.render_state.clone();
            let mut noop = NoopPointerTarget(&rs);
            self.view.handle_ime_event(ime, &mut noop)
        };
        if !changed {
            tx.live_only();
        }
        matches!(ime, Ime::Preedit(..) | Ime::Commit(..)) || changed
    }

    /// Updates hover link underline, OSC 8 hover media preview (`ImagePreviewTrigger::Hover`),
    /// right-edge overlay scrollbar reveal zone, & `1003` any-event mouse motion reporting at `(x, y)`.
    /// Calls `tx.live_only()` when visible UI state is unchanged (0 Hz idle hover).
    pub fn apply_pointer_hover(&mut self, x: f32, y: f32, mods: Mods, tx: &mut Tx) {
        let changed_link = self
            .view
            .handle_pointer_hover(x, y, mods, self.backend.as_mut());
        let changed_preview = self.update_hover_media_preview(x, y);
        let can_reveal_sb = !self.hide_scrollbars && {
            let s = self.view.render_state.load();
            s.total_lines > s.screen_lines && s.screen_lines > 0 && !s.is_alt_screen
        };
        let in_reveal_strip = can_reveal_sb
            && self.last_viewport_width > 40.0
            && x >= (self.last_viewport_width - 22.0).max(0.0);
        let changed_sb = if self.scrollbar_edge_revealed == in_reveal_strip {
            false
        } else {
            self.scrollbar_edge_revealed = in_reveal_strip;
            true
        };
        if !changed_link && !changed_preview && !changed_sb {
            tx.live_only();
        }
    }

    /// Arms a `750 ms` overlay scrollbar hold pulse and schedules a one-shot [`WAKE_TERMINAL_SCROLLBAR`]
    /// deadline so the indicator disappears cleanly back to 0 Hz once idle at `display_offset == 0`.
    pub fn arm_scrollbar_pulse(&mut self, tx: &mut Tx) {
        let due = tx.clock() + TERMINAL_SCROLLBAR_HOLD_SECS;
        self.scrollbar_pulse_until = Some(due);
        tx.wake_at_key(WAKE_TERMINAL_SCROLLBAR, due);
    }

    /// Expires `scrollbar_pulse_until` once `now >= due`, returning `true` when the pulse ended.
    pub fn tick_scrollbar_pulse(&mut self, now: f64) -> bool {
        if let Some(due) = self.scrollbar_pulse_until
            && now + 1e-4 >= due
        {
            self.scrollbar_pulse_until = None;
            return true;
        }
        false
    }

    /// Processes a Rune [`WheelEvent`] (`Ctrl+Wheel` zoom, smooth touchpad & discrete wheel
    /// scrollback, `MOUSE_MODE` `64`/`65`, `ALTERNATE_SCROLL`, `invert_scroll`, and
    /// scroll-while-dragging selection).
    pub fn apply_wheel(&mut self, event: &WheelEvent, tx: &mut Tx) {
        let prev_offset = self.view.render_state.load().display_offset;
        let changed = if let Some(ref mut backend) = self.backend {
            self.view.handle_wheel_event(event, backend)
        } else {
            let rs = self.view.render_state.clone();
            let mut noop = NoopPointerTarget(&rs);
            self.view.handle_wheel_event(event, &mut noop)
        };
        if !self.hide_scrollbars {
            let snap = self.view.render_state.load();
            if snap.total_lines > snap.screen_lines
                && !snap.is_alt_screen
                && snap.display_offset != prev_offset
            {
                self.arm_scrollbar_pulse(tx);
            }
        }
        if !changed {
            tx.live_only();
        }
    }

    /// Processes a Rune [`MagnifyEvent`] (trackpad two-finger pinch or `Ctrl + Wheel` zoom).
    pub fn apply_magnify(&mut self, event: &MagnifyEvent, tx: &mut Tx) {
        if !self.view.handle_magnify_event(event) {
            tx.live_only();
        }
    }

    /// Updates hover expansion (`6 pt` -> `12 pt`) on the overlay vertical scrollbar thumb.
    pub fn apply_scrollbar_hover(&mut self, hovered: bool, tx: &mut Tx) {
        if self.scrollbar_hovered == hovered {
            tx.live_only();
        } else {
            self.scrollbar_hovered = hovered;
        }
    }

    /// Scrubs `display_offset` across `0..=history_size` during an overlay scrollbar thumb drag.
    pub fn apply_scrollbar_drag(
        &mut self,
        phase: Phase,
        dy: f32,
        pane_height: f32,
        cancelled: bool,
    ) {
        if let Some(ref mut backend) = self.backend {
            Self::scrub_scrollbar_target(
                &mut self.scrollbar_dragging,
                &mut self.scrollbar_drag_start_offset,
                phase,
                dy,
                pane_height,
                cancelled,
                backend,
            );
        } else {
            let rs = self.view.render_state.clone();
            let mut noop = NoopPointerTarget(&rs);
            Self::scrub_scrollbar_target(
                &mut self.scrollbar_dragging,
                &mut self.scrollbar_drag_start_offset,
                phase,
                dy,
                pane_height,
                cancelled,
                &mut noop,
            );
        }
    }

    /// Generic scrollbar thumb scrubber usable with both live `TerminalBackend` and
    /// synchronous `HeadlessPointerTarget` in unit tests.
    pub fn scrub_scrollbar_target<T: boxxy_vte::view::TerminalPointerTarget>(
        dragging: &mut bool,
        start_offset: &mut i32,
        phase: Phase,
        dy: f32,
        pane_height: f32,
        cancelled: bool,
        target: &mut T,
    ) {
        let state = target.render_state();
        let history_size = state.total_lines.saturating_sub(state.screen_lines);
        if history_size == 0 || state.screen_lines == 0 {
            *dragging = false;
            return;
        }
        let track_h = (pane_height - 6.0).max(24.0);
        let thumb_h =
            ((state.screen_lines as f32 / state.total_lines as f32) * track_h).clamp(24.0, track_h);
        let usable_travel = (track_h - thumb_h).max(1.0);

        match phase {
            Phase::Down => {
                *dragging = true;
                *start_offset = state.display_offset;
            }
            Phase::Move => {
                if !*dragging {
                    return;
                }
                let delta_offset = -((dy / usable_travel) * (history_size as f32)).round() as i32;
                let desired = (*start_offset + delta_offset).clamp(0, history_size as i32);
                let steps = desired - state.display_offset;
                if steps != 0 {
                    target.scroll_display(VteScroll::Delta(steps));
                }
            }
            Phase::Up => {
                *dragging = false;
                if cancelled {
                    let restore = *start_offset - state.display_offset;
                    if restore != 0 {
                        target.scroll_display(VteScroll::Delta(restore));
                    }
                }
            }
        }
    }

    /// Clears hover state on pointer leave, skipping view rebuilds when nothing was hovered.
    pub fn apply_pointer_leave(&mut self, tx: &mut Tx) {
        let mut changed = self.view.handle_pointer_leave();
        if self.scrollbar_edge_revealed {
            self.scrollbar_edge_revealed = false;
            changed = true;
        }
        if let Some(ref mut aux) = self.aux
            && aux.media_preview.active_uri.is_some()
            && !aux.media_preview.is_pinned
        {
            aux.media_preview.hide_if_not_pinned();
            changed = true;
        }
        if !changed {
            tx.live_only();
        }
    }

    /// Handles a right-button press at `(x, y)`: yields cleanly to TUI apps when `MOUSE_MODE`
    /// is active without `Shift`, and opens Boxxy's context menu otherwise (including on
    /// `Shift + Right-Click` inside TUIs).
    #[allow(clippy::too_many_arguments)]
    pub fn apply_secondary_press(
        &mut self,
        x: f32,
        y: f32,
        window: (f32, f32),
        mods: Mods,
        has_splits: bool,
        is_maximized: bool,
        chromeless: bool,
    ) {
        if self.view.app_owns_mouse(mods.shift) {
            return;
        }
        let ctx = self.build_context_menu_info(x, y, has_splits, is_maximized, chromeless);
        self.open_context_menu(window.0, window.1, ctx);
    }

    /// Resolves `AppMenuContext` (`has_selection`, `path_to_copy`, split/chromeless flags)
    /// at pane-local coordinates `(x, y)`.
    #[must_use]
    pub fn build_context_menu_info(
        &self,
        x: f32,
        y: f32,
        has_splits: bool,
        is_maximized: bool,
        chromeless: bool,
    ) -> AppMenuContext {
        let state = self.view.render_state.load();
        let (col, row) = self.view.metrics.pixel_to_cell(
            x,
            y,
            self.view.config.padding,
            state.columns,
            state.screen_lines,
        );
        let has_selection = state.selection_range.is_some()
            || self.view.pointer.tui_drag_span().is_some()
            || self.view.pointer.last_osc52_text.is_some();
        drop(state);
        let path_to_copy = self.resolve_context_menu_target_at(row, col);

        AppMenuContext {
            surface: AppMenuSurface::Terminal,
            has_splits,
            is_maximized,
            path_to_copy,
            has_selection,
            chromeless,
        }
    }

    /// Shows the transient `Cols × Rows` resize OSD pill.
    pub fn set_resize_osd(&mut self, cols: usize, rows: usize) {
        self.osd.resize_dims = Some((cols, rows));
    }

    pub fn clear_resize_osd(&mut self) {
        self.osd.resize_dims = None;
    }

    /// Updates the `OSC 9;4` progress bar state.
    pub fn set_progress(&mut self, progress: Osc94Progress) {
        self.osd.progress = progress;
    }

    /// Whether the Ghostty-style top drag handle should be enabled for this pane
    /// given `PaneMoveHandleMode` and whether the tab currently has multiple splits.
    #[must_use]
    pub const fn drag_handle_enabled(&self, mode: PaneMoveHandleMode, has_splits: bool) -> bool {
        match mode {
            PaneMoveHandleMode::Always => true,
            PaneMoveHandleMode::SplitPanesOnly => has_splits,
            PaneMoveHandleMode::Never => false,
        }
    }

    /// Shows the move handle while the pointer is near the top edge. The first points stay free
    /// for the divider above, and the zone is larger once the handle shows so it does not flicker.
    /// Returns whether that changed anything.
    pub fn hover_drag_lane(&mut self, y: Option<f32>, pressed: bool) -> bool {
        let shown = self.drag_lane_hovered;
        let covered = self.is_claw_drawer_visible()
            || self.aux.as_ref().is_some_and(|aux| aux.search_bar.open);
        self.drag_lane_hovered = !covered
            && y.is_some_and(|y| {
                if shown {
                    (0.0..=22.0).contains(&y)
                } else {
                    !pressed && (3.0..=18.0).contains(&y)
                }
            });
        self.drag_lane_hovered != shown
    }

    /// Updates effective terminal focus (`DECSET 1004` `FOCUS_IN_OUT` `\x1b[I` / `\x1b[O`,
    /// cursor blink reset, hollow-vs-solid block cursor, and `iTimeFocus` shader telemetry).
    pub fn set_effective_focus(&mut self, focused: bool) {
        if self.effective_pty_focused == focused {
            return;
        }
        self.effective_pty_focused = focused;
        self.view.focused = focused;
        self.view.cursor_blink_visible = true;
        self.shaders.last_focus_change_secs = Some(self.shaders.elapsed_secs());
        if let Some(ref backend) = self.backend
            && self
                .view
                .render_state
                .load()
                .mode
                .contains(TermMode::FOCUS_IN_OUT)
        {
            let report: &[u8] = if focused { b"\x1b[I" } else { b"\x1b[O" };
            backend.write_to_pty(report.to_vec());
        }
    }

    /// Updates effective terminal focus against an explicit [`boxxy_vte::view::TerminalPointerTarget`].
    pub fn set_effective_focus_on_target<T: boxxy_vte::view::TerminalPointerTarget>(
        &mut self,
        focused: bool,
        target: &mut T,
    ) {
        if self.effective_pty_focused == focused {
            return;
        }
        self.effective_pty_focused = focused;
        self.view.focused = focused;
        self.view.cursor_blink_visible = true;
        self.shaders.last_focus_change_secs = Some(self.shaders.elapsed_secs());
        if target.render_state().mode.contains(TermMode::FOCUS_IN_OUT) {
            let report: &[u8] = if focused { b"\x1b[I" } else { b"\x1b[O" };
            target.write_pty(report.to_vec());
        }
    }

    /// Updates pane visibility (`DECSET 2033` `VISIBILITY_REPORTS` `\x1b[?999;1n` / `\x1b[?999;2n`),
    /// immediately releasing `RowPaintCache`, `KittyTextureCache`, and `SearchViewportCache`
    /// when hidden (`!visible`).
    pub fn set_visible(&mut self, visible: bool) {
        if self.view.visible == visible {
            return;
        }
        self.view.set_visible(visible);
        if visible {
            self.view.cursor_blink_visible = true;
        }
        if let Some(ref backend) = self.backend {
            backend.set_visible(visible);
        }
    }

    /// The color behind the text, which programs can change (`OSC 11`).
    #[must_use]
    pub fn background(&self) -> Color {
        let snap = self.view.render_state.load();
        let palette = &self.view.palette;
        palette.resolved_background(snap.custom_colors.as_deref())
    }

    /// Applies live Boxxy [`Settings`] (font, size, cell scales, padding, ANSI palette,
    /// opacity, cursor shape/color/blinking, `show_vte_grid`, `DECSET 2031` color-scheme
    /// notifications, and Stage 1/2 shader configuration) onto this pane.
    /// Pure in-memory update (zero disk I/O); bumps `view.palette.revision` only when changed.
    pub fn apply_settings(&mut self, settings: &Settings, is_dark: bool) {
        self.view.config.font.family.clone_from(&settings.font_name);
        self.view.config.font.size_pt = f32::from(settings.font_size.clamp(6, 72));
        self.view.config.font.cell_width_scale = settings.cell_width_scale as f32;
        self.view.config.font.cell_height_scale = settings.cell_height_scale as f32;
        self.view.config.padding = settings.padding.clamp(0, 64) as f32;
        self.view.config.default_cursor_shape = match settings.cursor_shape {
            PrefCursorShape::Block => VteCursorShape::Block,
            PrefCursorShape::IBeam => VteCursorShape::Beam,
            PrefCursorShape::Underline => VteCursorShape::Underline,
        };
        self.view.config.cursor_blinking = settings.cursor_blinking;
        self.view.config.show_vte_grid = settings.show_vte_grid;
        self.view.config.draw_background = !(settings.frosted_glass && settings.opacity < 1.0);
        self.view.config.invert_scroll = settings.invert_scroll;
        self.view.pointer.mouse_autohide = settings.mouse_autohide;
        self.view.pointer.set_path_regex(settings.own_path_regex());
        self.hide_scrollbars = settings.hide_scrollbars;
        self.image_preview_trigger = settings.image_preview_trigger;
        self.show_progress = settings.enable_progress_bar;
        self.preview_max = (
            settings.preview_max_width as f32,
            settings.preview_max_height as f32,
        );

        let opacity = (settings.opacity as f32).clamp(0.0, 1.0);
        let mut next_palette = if let Some(parsed) = load_palette(&settings.theme) {
            let variant = if is_dark { parsed.dark } else { parsed.light };
            let fallback = if is_dark {
                TerminalPalette::boxxy_dark()
            } else {
                TerminalPalette::boxxy_light()
            };
            let mut ansi = fallback.ansi;
            for (dst, hex) in ansi.iter_mut().zip(variant.colors.iter()) {
                *dst = parse_rune_color(hex, *dst);
            }
            let fg = parse_rune_color(variant.foreground, fallback.foreground);
            let bg = parse_rune_color(variant.background, fallback.background).alpha(opacity);
            let cursor = parse_rune_color(variant.cursor, fg);
            TerminalPalette {
                ansi,
                foreground: fg,
                background: bg,
                cursor,
                selection_bg: fallback.selection_bg,
                search_match_bg: fallback.search_match_bg,
                search_active_bg: fallback.search_active_bg,
                revision: self.view.palette.revision,
            }
        } else {
            let mut pal = if is_dark {
                TerminalPalette::boxxy_dark()
            } else {
                TerminalPalette::boxxy_light()
            };
            pal.background = pal.background.alpha(opacity);
            pal.revision = self.view.palette.revision;
            pal
        };

        if settings.cursor_color_override
            && let Some(override_col) = parse_css_or_hex_color(&settings.cursor_color)
        {
            next_palette.cursor = override_col;
        }

        // `DECSET 2031` (`COLOR_SCHEME_UPDATES`): notify subscribed apps live when background
        // luminance crosses between dark (`?997;1n`) and light (`?997;2n`).
        let bg_rgb = boxxy_vte::view::color_to_srgb_u8(next_palette.background);
        let new_bg_dark = boxxy_vte::engine::term::is_dark_rgb(bg_rgb);
        let crossed_scheme = self
            .last_bg_is_dark
            .is_some_and(|prev_dark| prev_dark != new_bg_dark);
        self.last_bg_is_dark = Some(new_bg_dark);

        if next_palette != self.view.palette {
            next_palette.revision = self.view.palette.revision.wrapping_add(1);
            self.view.palette = next_palette;
        }

        if crossed_scheme
            && let Some(ref backend) = self.backend
            && self
                .view
                .render_state
                .load()
                .mode
                .contains(TermMode::COLOR_SCHEME_UPDATES)
        {
            let report = boxxy_vte::engine::term::color_scheme_report(bg_rgb);
            backend.write_to_pty(report.as_bytes().to_vec());
        }

        self.hide_character_badge = settings.hide_character_badge;
        self.overlay_prefs = boxxy_claw_widget::OverlayPrefs {
            bottom_gap: settings.overlay_bottom_gap,
            enable_tips: settings.enable_tips,
            font_scale: settings.overlay_font_scale as f32 / 100.0,
            web_search_available: settings.enable_web_search,
        };
        if let Some(ref mut aux) = self.aux {
            aux.claw_overlay.apply_prefs(self.overlay_prefs);
        }

        let user = claw::user_speaker(&settings.user_profile);
        if user.name != self.claw_user.name || user.color_hex != self.claw_user.color_hex {
            self.claw_user = user.clone();
            if let Some(ref mut claw) = self.claw {
                std::rc::Rc::make_mut(&mut claw.timeline).set_user(user);
            }
        }

        self.shaders.system_dark = is_dark;
        self.apply_shader_settings(settings);
    }

    /// Attaches a newly spawned or reattached [`TerminalBackend`], resetting the cached
    /// PTY grid size so the next viewport sync immediately sends `TIOCSWINSZ`.
    pub fn attach_backend(&mut self, pid: u32, backend: TerminalBackend) {
        self.view.render_state = backend.render_state.clone();
        self.backend = Some(backend);
        self.pid = Some(pid);
        self.last_pty_grid = None;
    }

    /// Synchronizes the PTY and VTE grid dimensions with the pane's current logical viewport
    /// `(width, height)` and display `scale`. No-ops at rest when dimensions are unchanged.
    pub fn sync_viewport_size(&mut self, width: f32, height: f32, scale: f32) {
        self.last_viewport_width = width;
        self.view
            .metrics
            .ensure_updated(&self.view.config.font, scale);
        let Some(ref backend) = self.backend else {
            return;
        };
        if width <= 1.0 || height <= 1.0 {
            return;
        }
        let pad = self.view.config.padding;
        let (cols, rows) = self.view.metrics.grid_dimensions(width, height, pad);
        let cw = self.view.metrics.char_width;
        let ch = self.view.metrics.char_height;
        let key = (cols, rows, cw.to_bits(), ch.to_bits());
        if self.last_pty_grid == Some(key) {
            return;
        }
        self.last_pty_grid = Some(key);
        let grid_px_w = (cols as f32 * cw).round().max(1.0) as i32;
        let grid_px_h = (rows as f32 * ch).round().max(1.0) as i32;
        backend.resize(
            cols,
            rows,
            f64::from(cw),
            f64::from(ch),
            grid_px_w,
            grid_px_h,
        );
    }

    /// Catches up with what the terminal did on its own, like a reset that ends Vi mode.
    pub fn follow_terminal(&mut self) {
        let state = self.view.render_state.load();
        self.reconcile_vi_on_wakeup(state.mode, state.selection_range.is_some());
    }

    /// Handles a VTE engine event, returning optional upstream [`PaneOutput`] and
    /// optionally forwarding `OSC 133;D` command-completion telemetry to Claw.
    pub fn handle_vte_event(
        &mut self,
        event: VteEvent,
        claw_tx: Option<&async_channel::Sender<ClawMessage>>,
    ) -> Option<PaneOutput> {
        self.handle_vte_event_with_tx::<()>(event, claw_tx, None)
    }

    /// Handles a VTE engine event with optional Rune [`Tx`] access for clipboard/PRIMARY
    /// publishing (`ViAction::Yank`, `CopySelection`, `CopyLastCommandOutput`, `OSC 52`).
    pub fn handle_vte_event_with_tx<S: 'static>(
        &mut self,
        event: VteEvent,
        claw_tx: Option<&async_channel::Sender<ClawMessage>>,
        tx: Option<&mut Tx>,
    ) -> Option<PaneOutput> {
        match event {
            VteEvent::Wakeup => {
                if let Some(ref backend) = self.backend {
                    backend.clear_pending_wakeups();
                }
                self.follow_terminal();
                None
            }
            VteEvent::ClipboardStore(clipboard_type, text) => {
                self.handle_vte_clipboard_store::<S>(clipboard_type, text, tx);
                None
            }
            VteEvent::ClipboardLoad(clipboard_type, formatter) => {
                self.handle_vte_clipboard_load(clipboard_type, formatter, tx);
                None
            }
            VteEvent::PtyWrite(text) => {
                if let Some(ref backend) = self.backend {
                    backend.write_to_pty(text.into_bytes());
                }
                None
            }
            VteEvent::ColorRequest(index, formatter) => {
                if let Some(ref backend) = self.backend {
                    let state = self.view.render_state.load();
                    let osc_colors = state.custom_colors.as_deref();
                    let rgb = self.view.palette.rgb_for_color_request(index, osc_colors);
                    let resp = formatter(rgb);
                    backend.write_to_pty(resp.into_bytes());
                }
                None
            }
            VteEvent::TextAreaSizeRequest(formatter) => {
                if let Some(ref backend) = self.backend {
                    let state = self.view.render_state.load();
                    let cols = state.columns.max(1) as u16;
                    let lines = state.screen_lines.max(1) as u16;
                    let cw = self.view.metrics.char_width.max(1.0);
                    let ch = self.view.metrics.char_height.max(1.0);
                    let resp = formatter(WindowSize {
                        num_cols: cols,
                        num_lines: lines,
                        cell_width: cw.round().max(1.0) as u16,
                        cell_height: ch.round().max(1.0) as u16,
                        pixel_width: (f32::from(cols) * cw).round().max(1.0) as u16,
                        pixel_height: (f32::from(lines) * ch).round().max(1.0) as u16,
                    });
                    backend.write_to_pty(resp.into_bytes());
                }
                None
            }
            VteEvent::Title(title) => {
                self.title = (!title.is_empty()).then(|| title.clone());
                Some(PaneOutput::TitleChanged(self.id.clone(), title))
            }
            VteEvent::ResetTitle => {
                self.title = None;
                Some(PaneOutput::TitleChanged(self.id.clone(), String::new()))
            }
            VteEvent::CwdChanged(dir) => {
                self.working_dir = Some(dir.clone());
                self.report_working_dir();
                Some(PaneOutput::DirectoryChanged(self.id.clone(), dir))
            }
            VteEvent::AltScreenChanged(entered) => {
                self.follow_alt_screen(entered);
                Some(PaneOutput::AltScreenChanged(self.id.clone(), entered))
            }
            VteEvent::Bell => Some(PaneOutput::BellRung(self.id.clone())),
            VteEvent::ProgressChanged { state, progress } => {
                let frac = (f32::from(progress) / 100.0).clamp(0.0, 1.0);
                self.shaders.osc9_progress = (state, frac);
                self.osd.progress = match state {
                    0 => Osc94Progress::Hidden,
                    1 => Osc94Progress::Normal(frac),
                    2 => Osc94Progress::Error(frac),
                    3 => Osc94Progress::Indeterminate,
                    4 => Osc94Progress::Paused(frac),
                    _ => Osc94Progress::Hidden,
                };
                None
            }
            VteEvent::Osc133A => {
                // The prompt comes right after a finished command, whose result shaders still show.
                if self.shaders.osc133_command.0 == 1 {
                    self.shaders.osc133_command = (0, 0, self.shaders.elapsed_secs());
                }
                self.foreground_process = None;
                Some(PaneOutput::Osc133A(self.id.clone()))
            }
            VteEvent::Osc133B => Some(PaneOutput::Osc133B(self.id.clone())),
            VteEvent::Osc133C => {
                self.shaders.osc133_command = (1, 0, self.shaders.elapsed_secs());
                self.start_command(None);
                Some(PaneOutput::Osc133C(self.id.clone()))
            }
            VteEvent::Osc133D(exit_code) => {
                let code_val = exit_code.unwrap_or(0);
                let cmd_state = if code_val == 0 { 2 } else { 3 };
                // Enter at an empty prompt reports the last command again.
                if self.shaders.osc133_command.0 < 2 {
                    self.shaders.osc133_command =
                        (cmd_state, code_val, self.shaders.elapsed_secs());
                }
                if let Some(code) = exit_code {
                    if code == 0 {
                        self.passive_badge.lazy_error = false;
                    }
                    if let Some(tx) = claw_tx {
                        let cwd = self.working_dir.clone().unwrap_or_default();
                        let _ = tx.try_send(ClawMessage::CommandFinished {
                            exit_code: code,
                            snapshot: String::new(),
                            cwd,
                        });
                    }
                }
                self.foreground_process = None;
                self.title = None;
                Some(PaneOutput::Osc133D(self.id.clone(), exit_code))
            }
            VteEvent::ChildExit(status) => Some(PaneOutput::Exited(
                self.id.clone(),
                status.code().unwrap_or(0),
            )),
            VteEvent::Exit => Some(PaneOutput::Exited(self.id.clone(), 0)),
            _ => None,
        }
    }
}

/// Parses either `#rrggbb` hex or `rgb(r, g, b)` / `rgba(r, g, b, a)` CSS strings.
fn parse_css_or_hex_color(raw: &str) -> Option<Color> {
    let s = raw.trim();
    if s.starts_with('#') {
        let parsed = parse_rune_color(s, Color::TRANSPARENT);
        return (parsed.a > 0.0).then_some(parsed);
    }
    let inner = s
        .strip_prefix("rgb(")
        .or_else(|| s.strip_prefix("rgba("))?
        .strip_suffix(')')?;
    let parts: Vec<&str> = inner.split(',').map(str::trim).collect();
    if parts.len() < 3 {
        return None;
    }
    let r: u8 = parts[0].parse().ok()?;
    let g: u8 = parts[1].parse().ok()?;
    let b: u8 = parts[2].parse().ok()?;
    Some(Color::srgb_u8(r, g, b))
}
