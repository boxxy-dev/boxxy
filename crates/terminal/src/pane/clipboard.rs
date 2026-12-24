//! Clipboard (`Copy` / `Paste` / `PRIMARY` / `OSC 52` Store & Load), OS File / URI / Text
//! Drag-and-Drop, `Ctrl+Click` URL & `:line:col` local path opener, context-menu actions,
//! and `Settings::image_preview_trigger` (`Shift+Click` vs `Hover` vs `None`) OSC 8 media
//! preview orchestration for [`super::PaneState`].

#![forbid(unsafe_code)]

use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;

use arc_swap::ArcSwap;
use boxxy_settings::ImagePreviewTrigger;
use boxxy_vte::engine::event_loop::{EventLoopSender, Msg as VteLoopMsg};
use boxxy_vte::engine::grid::Scroll as VteScroll;
use boxxy_vte::engine::term::{ClipboardType, RenderState, TermMode};
use boxxy_vte::terminal::{encode_paste_bytes, matcher::match_row_cells};
use boxxy_vte::view::{
    TerminalPointerTarget, encode_paste_for_mode, format_dropped_files, format_dropped_text,
};
use rune::Tx;

use crate::pane::vi::open_uri_or_path_with_tx;
use crate::preview::{classify_media_uri, normalize_file_uri, resolve_local_path};

use super::PaneState;

impl PaneState {
    /// Pastes from Linux `PRIMARY` selection (falling back to clipboard / `OSC 52` fallback
    /// when `PRIMARY` is empty or unavailable).
    pub fn paste_primary_with_tx(&self, tx: &mut Tx) {
        let Some(ref backend) = self.backend else {
            return;
        };
        let notifier = backend.notifier.0.clone();
        let rs = backend.render_state.clone();
        let osc52_fallback = self.view.pointer.osc52_clipboard_fallback.clone();
        let ext_tracker = self.last_external_clipboard.clone();

        tx.read_primary_selection_erased(move |_, primary_opt, tx2| {
            if let Some(text) = primary_opt.filter(|s| !s.is_empty()) {
                send_paste_bytes(&notifier, &rs, &text);
                tx2.live_only();
                return;
            }
            let notifier2 = notifier.clone();
            let rs2 = rs.clone();
            let ext_tracker2 = ext_tracker.clone();
            tx2.read_clipboard_erased(move |_, content, tx3| {
                let text = content.text();
                if !text.is_empty() {
                    *ext_tracker2.borrow_mut() = Some(text.to_string());
                    send_paste_bytes(&notifier2, &rs2, text);
                } else if let Some(ref fallback) = osc52_fallback
                    && !fallback.is_empty()
                {
                    send_paste_bytes(&notifier2, &rs2, fallback);
                }
                tx3.live_only();
            });
        });
    }

    /// Pastes from the system clipboard (falling back to `osc52_clipboard_fallback` on Wayland).
    pub fn paste_clipboard_with_tx(&self, tx: &mut Tx) {
        let Some(ref backend) = self.backend else {
            return;
        };
        let notifier = backend.notifier.0.clone();
        let rs = backend.render_state.clone();
        let osc52_fallback = self.view.pointer.osc52_clipboard_fallback.clone();
        let ext_tracker = self.last_external_clipboard.clone();

        tx.read_clipboard_erased(move |_, content, tx2| {
            let text = content.text();
            if !text.is_empty() {
                *ext_tracker.borrow_mut() = Some(text.to_string());
                send_paste_bytes(&notifier, &rs, text);
            } else if let Some(ref fallback) = osc52_fallback
                && !fallback.is_empty()
            {
                send_paste_bytes(&notifier, &rs, fallback);
            }
            tx2.live_only();
        });
    }

    /// Returns `true` when this pane currently has an active native selection, passive TUI drag
    /// selection, or stored `OSC 52` payload (`performable:Ctrl+C` eligibility check).
    #[must_use]
    pub fn has_copyable_selection(&self) -> bool {
        let state = self.view.render_state.load();
        state.selection_range.is_some()
            || self.view.pointer.tui_drag_span().is_some()
            || self.view.pointer.last_osc52_text.is_some()
    }

    /// Copies the active native selection, passive TUI drag cells, or `OSC 52` payload to the
    /// clipboard (and offers `PRIMARY` selection). Returns `true` when a copy was initiated.
    pub fn copy_selection_with_tx<S: 'static>(&mut self, tx: &mut Tx) -> bool {
        if let Some(text) = self.view.resolve_active_copy_text()
            && !text.is_empty()
        {
            self.copy_literal_with_tx::<S>(text, tx);
            return true;
        }
        if let Some(ref backend) = self.backend
            && backend.has_selection()
        {
            backend.copy_selection(ClipboardType::Clipboard);
            return true;
        }
        false
    }

    /// Publishes `text` directly to both `PRIMARY` selection and the system clipboard.
    pub fn copy_literal_with_tx<S: 'static>(&mut self, text: String, tx: &mut Tx) {
        if text.is_empty() {
            return;
        }
        self.view.pointer.osc52_clipboard_fallback = None;
        *self.last_external_clipboard.borrow_mut() = None;
        let text_for_primary = text.clone();
        tx.offer_primary_selection(move |_: &S| text_for_primary.clone());
        tx.copy(text);
    }

    /// Selects the entire scrollback + viewport (`Select All`) and publishes to `PRIMARY`.
    pub fn select_all_with_tx<S: 'static>(&self, tx: &mut Tx) {
        if let Some(ref backend) = self.backend {
            backend.select_all();
            backend.copy_selection(ClipboardType::Selection);
        }
        let rs = self.view.render_state.clone();
        tx.offer_primary_selection(move |_: &S| rs.load().selection_text().unwrap_or_default());
    }

    /// Resets terminal state (`RIS`) and exits Vi mode cleanly (`AppMenuAction::ResetTerminal`).
    pub fn reset_terminal(&mut self) {
        self.exit_vi_mode_with_input(None);
        self.view.pointer.last_osc52_text = None;
        self.view.pointer.tui_drag_start = None;
        self.view.pointer.tui_drag_end = None;
        if let Some(ref backend) = self.backend {
            backend.reset_state();
        }
    }

    /// Opens this pane's active working directory (or `fallback_cwd` / `$HOME`) in the host
    /// file manager via Rune's `Tx::open_path`.
    pub fn open_working_dir_in_files(&self, fallback_cwd: Option<&str>, tx: &mut Tx) -> bool {
        let raw_dir = self
            .working_dir
            .as_deref()
            .or(fallback_cwd)
            .map(normalize_file_uri);
        if let Some(ref d) = raw_dir {
            let clean = d.strip_prefix("file://").unwrap_or(d);
            if !clean.is_empty() {
                return tx.open_path(Path::new(clean)).is_ok();
            }
        }
        if let Ok(home) = std::env::var("HOME")
            && !home.is_empty()
        {
            return tx.open_path(Path::new(&home)).is_ok();
        }
        false
    }

    /// Handles `VteEvent::ClipboardStore(ty, text)`:
    /// - Updates `last_osc52_text` and `osc52_clipboard_fallback`
    /// - Publishes to `tx.offer_primary_selection` (`Selection`) or `tx.copy` (`Clipboard`),
    ///   guarding against unfocused Wayland seat-rejection races and redundant re-claims over
    ///   an identical external `wl-copy` offer.
    pub fn handle_vte_clipboard_store<S: 'static>(
        &mut self,
        clipboard_type: ClipboardType,
        text: String,
        tx: Option<&mut Tx>,
    ) {
        if text.is_empty() {
            self.view.pointer.last_osc52_text = None;
            if clipboard_type == ClipboardType::Clipboard {
                self.view.pointer.osc52_clipboard_fallback = None;
            }
            return;
        }

        self.view.pointer.last_osc52_text = Some(text.clone());
        if clipboard_type == ClipboardType::Clipboard {
            self.view.pointer.osc52_clipboard_fallback = Some(text.clone());
        }

        let Some(t) = tx else {
            return;
        };
        match clipboard_type {
            ClipboardType::Selection => {
                if self.window_focused.get() {
                    let primary_text = text;
                    t.offer_primary_selection(move |_: &S| primary_text.clone());
                }
            }
            ClipboardType::Clipboard => {
                let already_copied = self
                    .last_sync_yank_dedup
                    .as_deref()
                    .is_some_and(|prev| prev == text);
                self.last_sync_yank_dedup = None;
                if already_copied || !self.window_focused.get() {
                    return;
                }
                // Guard against clobbering an identical external `wl-copy` offer.
                if self.last_external_clipboard.borrow().as_deref() == Some(text.as_str()) {
                    return;
                }
                t.copy(text);
            }
        }
    }

    /// Handles `VteEvent::ClipboardLoad(ty, formatter)`:
    /// reads asynchronously from `tx.read_clipboard_erased` / `tx.read_primary_selection_erased`
    /// (falling back to `osc52_clipboard_fallback` when external clipboard is empty on Wayland)
    /// and writes the formatted `OSC 52` response bytes back into the PTY.
    pub fn handle_vte_clipboard_load(
        &self,
        clipboard_type: ClipboardType,
        formatter: Arc<dyn Fn(&str) -> String + Sync + Send>,
        tx: Option<&mut Tx>,
    ) {
        let (Some(backend), Some(t)) = (self.backend.as_ref(), tx) else {
            return;
        };
        let notifier = backend.notifier.0.clone();
        match clipboard_type {
            ClipboardType::Selection => {
                t.read_primary_selection_erased(move |_, primary_opt, tx2| {
                    if let Some(text) = primary_opt.filter(|s| !s.is_empty()) {
                        let resp = formatter(&text);
                        let _ = notifier.send(VteLoopMsg::Input(resp.into_bytes().into()));
                    }
                    tx2.live_only();
                });
            }
            ClipboardType::Clipboard => {
                let osc52_fallback = self.view.pointer.osc52_clipboard_fallback.clone();
                let ext_tracker = self.last_external_clipboard.clone();
                t.read_clipboard_erased(move |_, content, tx2| {
                    let ext = content.text();
                    let resolved = if ext.is_empty() {
                        osc52_fallback.as_deref().filter(|s| !s.is_empty())
                    } else {
                        *ext_tracker.borrow_mut() = Some(ext.to_string());
                        Some(ext)
                    };
                    if let Some(text) = resolved {
                        let resp = formatter(text);
                        let _ = notifier.send(VteLoopMsg::Input(resp.into_bytes().into()));
                    }
                    tx2.live_only();
                });
            }
        }
    }

    /// Formats and pastes OS-dropped file paths (`El::on_drop_files`) into this pane's PTY,
    /// honoring `TermMode::BRACKETED_PASTE` and scrolling to bottom on primary screen.
    pub fn apply_drop_files(&mut self, paths: &[PathBuf]) -> bool {
        if paths.is_empty() {
            return false;
        }
        let payload = format_dropped_files(paths);
        if payload.is_empty() {
            return false;
        }
        if let Some(ref backend) = self.backend {
            send_paste_bytes(&backend.notifier.0, &backend.render_state, &payload);
            true
        } else {
            false
        }
    }

    /// Formats and pastes OS-dropped files into an explicit [`TerminalPointerTarget`] (for headless unit tests).
    pub fn apply_drop_files_on_target<T: TerminalPointerTarget>(
        &mut self,
        paths: &[PathBuf],
        target: &mut T,
    ) -> bool {
        if paths.is_empty() {
            return false;
        }
        let payload = format_dropped_files(paths);
        if payload.is_empty() {
            return false;
        }
        let state = target.render_state();
        if !state.is_alt_screen && state.display_offset > 0 {
            target.scroll_display(VteScroll::Bottom);
        }
        target.write_pty(encode_paste_for_mode(&payload, state.mode));
        true
    }

    /// Formats and pastes OS-dropped text or `text/uri-list` (`El::on_drop_text`) into this pane's PTY.
    pub fn apply_drop_text(&mut self, raw_text: &str) -> bool {
        let Some(payload) = format_dropped_text(raw_text) else {
            return false;
        };
        if let Some(ref backend) = self.backend {
            send_paste_bytes(&backend.notifier.0, &backend.render_state, &payload);
            true
        } else {
            false
        }
    }

    /// Formats and pastes OS-dropped text or `text/uri-list` into an explicit [`TerminalPointerTarget`].
    pub fn apply_drop_text_on_target<T: TerminalPointerTarget>(
        &mut self,
        raw_text: &str,
        target: &mut T,
    ) -> bool {
        let Some(payload) = format_dropped_text(raw_text) else {
            return false;
        };
        let state = target.render_state();
        if !state.is_alt_screen && state.display_offset > 0 {
            target.scroll_display(VteScroll::Bottom);
        }
        target.write_pty(encode_paste_for_mode(&payload, state.mode));
        true
    }

    /// Handles `Ctrl + Click` at cell `(col, row)`:
    /// 1. Explicit OSC 8 hyperlink (`file://hostname/path` normalized via `normalize_file_uri`)
    /// 2. Regex-matched `http(s)://` / `file://` / `mailto:` / `www.` URL
    /// 3. Regex-matched local path (`~/`, `./`, `../`, ancestor CWD walk, `:line:col` stripped)
    ///    verified via `resolve_local_path` and opened with `Tx::open_path`.
    pub fn handle_ctrl_click_at_cell(&self, col: usize, row: usize, tx: &mut Tx) -> bool {
        let state = self.view.render_state.load();
        if row >= state.screen_lines || col >= state.columns {
            return false;
        }
        let row_start = row * state.columns;
        let Some(row_cells) = state.cells.get(row_start..row_start + state.columns) else {
            return false;
        };

        if let Some(link) = row_cells[col].hyperlink() {
            let normalized = normalize_file_uri(link.uri());
            return open_uri_or_path_with_tx(&normalized, self.working_dir.as_deref(), tx);
        }

        let (matched, _, _) = match_row_cells(row_cells, row, col, &self.view.pointer.match_rules);
        if let Some(raw_match) = matched {
            if raw_match.starts_with("http://")
                || raw_match.starts_with("https://")
                || raw_match.starts_with("file://")
                || raw_match.starts_with("mailto:")
                || raw_match.starts_with("www.")
            {
                let normalized = normalize_file_uri(&raw_match);
                return open_uri_or_path_with_tx(&normalized, self.working_dir.as_deref(), tx);
            }
            if let Some(resolved) = resolve_local_path(&raw_match, self.working_dir.as_deref()) {
                return tx.open_path(&resolved).is_ok();
            }
        }
        false
    }

    /// Handles `Shift + Click` at `(col, row)` (`x, y` logical points):
    /// pins `MediaPreviewState` when `image_preview_trigger == ImagePreviewTrigger::Click`
    /// and the clicked cell carries an OSC 8 media hyperlink; clears any open preview otherwise.
    pub fn handle_shift_click_preview(&mut self, col: usize, row: usize, x: f32, y: f32) -> bool {
        if self.image_preview_trigger == ImagePreviewTrigger::Click
            && let Some(uri) = self.osc8_hyperlink_at(row, col)
        {
            let normalized = normalize_file_uri(&uri);
            if classify_media_uri(&normalized).is_some() {
                return self.aux_mut().media_preview.show(&normalized, x, y, false);
            }
        }
        if let Some(ref mut aux) = self.aux
            && aux.media_preview.active_uri.is_some()
        {
            aux.media_preview.clear();
            return true;
        }
        false
    }

    /// Updates hover OSC 8 media preview at `(x, y)` when
    /// `image_preview_trigger == ImagePreviewTrigger::Hover`.
    /// Returns `true` strictly when visible preview state changed (0 Hz idle hover).
    pub fn update_hover_media_preview(&mut self, x: f32, y: f32) -> bool {
        if self.image_preview_trigger != ImagePreviewTrigger::Hover
            || self.view.pointer.mouse_pressed
        {
            return false;
        }
        let state = self.view.render_state.load();
        let (col, row) = self.view.metrics.pixel_to_cell(
            x,
            y,
            self.view.config.padding,
            state.columns,
            state.screen_lines,
        );
        drop(state);

        if let Some(uri) = self.osc8_hyperlink_at(row, col) {
            let normalized = normalize_file_uri(&uri);
            if classify_media_uri(&normalized).is_some() {
                let prev_uri = self
                    .aux
                    .as_ref()
                    .and_then(|a| a.media_preview.active_uri.clone());
                let _ = self.aux_mut().media_preview.show(&normalized, x, y, true);
                let next_uri = self
                    .aux
                    .as_ref()
                    .and_then(|a| a.media_preview.active_uri.clone());
                return prev_uri != next_uri;
            }
        }

        if let Some(ref mut aux) = self.aux
            && aux.media_preview.active_uri.is_some()
            && !aux.media_preview.is_pinned
        {
            aux.media_preview.hide_if_not_pinned();
            return true;
        }
        false
    }

    /// Resolves `path_to_copy` at `(row, col)` on explicit right-click menu open (OSC 8 URI,
    /// `http(s)://` URL, or `resolve_local_path` verified path).
    #[must_use]
    pub fn resolve_context_menu_target_at(&self, row: usize, col: usize) -> Option<String> {
        let state = self.view.render_state.load();
        if row >= state.screen_lines || col >= state.columns {
            return None;
        }
        let row_start = row * state.columns;
        let row_cells = state.cells.get(row_start..row_start + state.columns)?;

        if let Some(link) = row_cells[col].hyperlink() {
            let normalized = normalize_file_uri(link.uri());
            if let Some(local) = normalized.strip_prefix("file://") {
                return Some(local.to_string());
            }
            return Some(normalized);
        }

        let (matched, _, _) = match_row_cells(row_cells, row, col, &self.view.pointer.match_rules);
        let raw = matched?;
        if raw.starts_with("http://") || raw.starts_with("https://") || raw.starts_with("mailto:") {
            return Some(raw);
        }
        if raw.starts_with("file://") {
            let normalized = normalize_file_uri(&raw);
            return Some(
                normalized
                    .strip_prefix("file://")
                    .unwrap_or(&normalized)
                    .to_string(),
            );
        }
        resolve_local_path(&raw, self.working_dir.as_deref())
            .map(|p| p.to_string_lossy().into_owned())
            .or(Some(raw))
    }

    #[allow(clippy::redundant_closure_for_method_calls)]
    fn osc8_hyperlink_at(&self, row: usize, col: usize) -> Option<String> {
        let state = self.view.render_state.load();
        if row >= state.screen_lines || col >= state.columns {
            return None;
        }
        let idx = row * state.columns + col;
        state
            .cells
            .get(idx)
            .and_then(|c| c.hyperlink())
            .map(|l| l.uri().to_string())
    }
}

pub(crate) fn new_window_focus_flag() -> Rc<Cell<bool>> {
    Rc::new(Cell::new(true))
}

pub(crate) fn send_paste_bytes(
    notifier: &EventLoopSender,
    render_state: &Arc<ArcSwap<RenderState>>,
    text: &str,
) {
    if text.is_empty() {
        return;
    }
    let snap = render_state.load();
    if !snap.is_alt_screen {
        let _ = notifier.send(VteLoopMsg::Scroll(VteScroll::Bottom));
    }
    let bracketed = snap.mode.contains(TermMode::BRACKETED_PASTE);
    let bytes = encode_paste_bytes(text, bracketed);
    let _ = notifier.send(VteLoopMsg::Input(bytes.into()));
}
