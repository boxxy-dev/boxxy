//! End-to-end Vi / Copy Mode (`Ctrl+Shift+Space`) orchestration for [`super::PaneState`]:
//! modal toggle/exit with `SwallowedViKey` release protection, `.vi-mode-osd` badge & visual
//! highlight state, `/` & `?` search bar integration, `n`/`N` scrollback DFA navigation,
//! `*`/`#` word-under-cursor regex search, `Enter`/`gx` URL & path opener via Rune [`Tx`],
//! and `a` Ask Boxxy-Claw command-block/selection extraction.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};

use boxxy_claw_widget::ComposerOp;
use boxxy_vte::engine::event_loop::Msg as VteLoopMsg;
use boxxy_vte::engine::index::Direction as VteDirection;
use boxxy_vte::engine::term::TermMode;
use boxxy_vte::engine::vi_actions::build_word_search_regex;
use boxxy_vte::view::{SwallowedViKey, TerminalKeyInput};
use rune::Tx;

use super::PaneState;

/// In-flight oneshot query dispatched to `EventLoop` by a Vi command on a live `TerminalBackend`.
pub enum PaneViAsyncOp {
    SearchWord(tokio::sync::oneshot::Receiver<Option<String>>),
    OpenLink(tokio::sync::oneshot::Receiver<Option<String>>),
    AskClaw(tokio::sync::oneshot::Receiver<Option<String>>),
}

impl PaneState {
    /// Toggles Vi / Copy Mode (`Ctrl+Shift+Space`), recording `trigger_key` when exiting so
    /// its subsequent `key_up` is swallowed under `TermMode::REPORT_EVENT_TYPES`.
    pub fn toggle_vi_mode_with_input(&mut self, trigger_key: Option<&TerminalKeyInput>) {
        self.view.ime_preedit = None;
        let act = self.view.vi.toggle();
        let now_active = self.view.vi.is_active();
        if now_active {
            self.vi_pending_enter = true;
            if let Some(ref backend) = self.backend {
                backend.vi_action(act);
            }
            self.sync_vi_osd();
        } else {
            if let Some(input) = trigger_key {
                self.view.vi_swallowed_release = Some(SwallowedViKey::from_input(input));
            }
            if let Some(ref backend) = self.backend {
                backend.vi_action(act);
            }
            self.on_vi_mode_exited();
        }
    }

    /// Toggles Vi / Copy Mode without a specific trigger key event (e.g. Command Palette).
    pub fn toggle_vi_mode(&mut self) {
        self.toggle_vi_mode_with_input(None);
    }

    /// Explicitly exits Vi / Copy Mode if active.
    pub fn exit_vi_mode_with_input(&mut self, trigger_key: Option<&TerminalKeyInput>) {
        if !self.view.vi.is_active() {
            return;
        }
        if let Some(input) = trigger_key {
            self.view.vi_swallowed_release = Some(SwallowedViKey::from_input(input));
        }
        let act = self.view.vi.exit();
        if let Some(ref backend) = self.backend {
            backend.vi_action(act);
        }
        self.on_vi_mode_exited();
    }

    /// Updates `.vi-mode-osd` (`osd.vi_badge` and `osd.vi_is_visual`) directly from `self.view.vi`.
    pub fn sync_vi_osd(&mut self) {
        let status = self.view.vi.status();
        if status.active {
            self.osd.vi_is_visual = status.visual.is_some();
            self.osd.vi_badge = Some(status.display_label());
        } else {
            self.osd.vi_is_visual = false;
            self.osd.vi_badge = None;
        }
    }

    /// Reconciles UI `ViController` state on `VteEvent::Wakeup` (e.g. when `RIS` `\x1bc` resets
    /// `TermMode::VI` or an alt-screen swap clears `Term::selection`).
    pub(crate) fn reconcile_vi_on_wakeup(&mut self, mode: TermMode, has_selection: bool) {
        if mode.contains(TermMode::VI) {
            self.vi_pending_enter = false;
            if self.view.vi.is_visual() && !has_selection && !self.vi_pending_visual {
                let _ = self.view.vi.clear_visual();
            }
            if has_selection {
                self.vi_pending_visual = false;
            }
            self.sync_vi_osd();
        } else if !self.vi_pending_enter && self.view.vi.is_active() {
            let _ = self.view.vi.exit();
            self.on_vi_mode_exited();
        }
    }

    /// Cleans up Vi OSD badge and transient `*`/`#`/`/` search highlight when Vi mode exits
    /// while the Search Bar itself is hidden (matching `gtk-boxxy` `on_vi_mode_changed`).
    pub fn on_vi_mode_exited(&mut self) {
        self.vi_pending_enter = false;
        self.vi_pending_visual = false;
        self.osd.vi_badge = None;
        self.osd.vi_is_visual = false;
        let search_bar_open = self.aux.as_ref().is_some_and(|a| a.search_bar.open);
        if !search_bar_open {
            self.view.search_query = None;
            self.view.active_search_regex = None;
        }
    }

    /// Applies the word extracted by Vi `*` or `#` (`Msg::ViSearchWord`) onto the viewport
    /// highlighter and `n`/`N` regex state.
    pub fn apply_vi_word_search_highlight(&mut self, word: &str) {
        if word.is_empty() {
            return;
        }
        let regex = build_word_search_regex(word);
        self.view.search_query = None;
        self.view.active_search_regex = Some(regex);
        self.view.search_case_insensitive = false;
        self.view.search_force_alt_screen = true;
    }

    /// Reveals this pane's `TerminalOverlay` Claw drawer (`Ctrl+/` or Vi `a`) and optionally
    /// pre-populates `MsgBarState` with extracted selection or `OSC 133` command-block text.
    pub fn open_claw_with_extracted_text(&mut self, extracted: Option<&str>) {
        let agent_name = self.passive_badge.character_name.clone();
        let aux = self.aux_mut();
        aux.claw_overlay.show_input_only(agent_name);
        aux.claw_drawer_open = true;
        aux.claw_input_focused = true;
        aux.claw_overlay.msgbar.queue(ComposerOp::Focus);
        if let Some(raw) = extracted {
            let trimmed = raw.trim_end();
            if !trimmed.is_empty() {
                aux.claw_overlay
                    .msgbar
                    .queue(ComposerOp::Paste(trimmed.to_string()));
            }
        }
        self.sync_claw_badge();
    }

    /// Closes this pane's `TerminalOverlay` Claw drawer (`Escape`). A running turn or a waiting
    /// proposal is still there when it opens again.
    pub fn close_claw_drawer(&mut self) {
        if let Some(ref mut aux) = self.aux {
            aux.claw_drawer_open = false;
            aux.claw_input_focused = false;
            aux.claw_overlay.msgbar.queue(ComposerOp::Blur);
            aux.claw_overlay.close();
        }
        self.sync_claw_badge();
    }

    /// Enqueues `Msg::ViSearchWord` onto the live `TerminalBackend` and returns its receiver.
    pub(crate) fn enqueue_vi_search_word(&self, forward: bool) -> Option<PaneViAsyncOp> {
        let backend = self.backend.as_ref()?;
        let dir = if forward {
            VteDirection::Right
        } else {
            VteDirection::Left
        };
        let (tx, rx) = tokio::sync::oneshot::channel();
        backend
            .notifier
            .0
            .send(VteLoopMsg::ViSearchWord(dir, tx))
            .ok()?;
        Some(PaneViAsyncOp::SearchWord(rx))
    }

    /// Enqueues `Msg::ViOpenLink` onto the live `TerminalBackend` and returns its receiver.
    pub(crate) fn enqueue_vi_open_link(&self) -> Option<PaneViAsyncOp> {
        let backend = self.backend.as_ref()?;
        let (tx, rx) = tokio::sync::oneshot::channel();
        backend.notifier.0.send(VteLoopMsg::ViOpenLink(tx)).ok()?;
        Some(PaneViAsyncOp::OpenLink(rx))
    }

    /// Enqueues `Msg::ViExtractForClaw` **ahead** of `Msg::ViAction(ViAction::Exit)` in strict
    /// FIFO channel order on `backend.notifier.0`, exits Vi mode immediately on the UI thread,
    /// opens the Claw drawer, and returns the extraction receiver.
    pub(crate) fn enqueue_vi_ask_claw_and_exit(&mut self) -> Option<PaneViAsyncOp> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        let sent = if let Some(ref backend) = self.backend {
            backend
                .notifier
                .0
                .send(VteLoopMsg::ViExtractForClaw(tx))
                .is_ok()
        } else {
            false
        };
        let exit_act = self.view.vi.exit();
        if let Some(ref backend) = self.backend {
            backend.vi_action(exit_act);
        }
        self.on_vi_mode_exited();
        self.open_claw_with_extracted_text(None);
        sent.then_some(PaneViAsyncOp::AskClaw(rx))
    }
}

/// Opens an `OSC 8` URI, `http(s)://` URL, `file://` URI, or local path through Rune's [`Tx`]
/// (`tx.open_url` / `tx.open_path`), keeping headless `Runtime` tests side-effect-free and
/// inspectable via `Runtime::take_url_requests()` / `Runtime::take_path_requests()`.
pub fn open_uri_or_path_with_tx(raw: &str, working_dir: Option<&str>, tx: &mut Tx) -> bool {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return false;
    }
    if let Some(rest) = trimmed.strip_prefix("file://") {
        let path_part = if rest.starts_with('/') {
            rest
        } else if let Some(slash_idx) = rest.find('/') {
            &rest[slash_idx..]
        } else {
            rest
        };
        let decoded = percent_decode_utf8(path_part);
        return tx.open_path(Path::new(&decoded)).is_ok();
    }
    if trimmed.starts_with("https://")
        || trimmed.starts_with("http://")
        || trimmed.starts_with("mailto:")
    {
        return tx.open_url(trimmed).is_ok();
    }
    if trimmed.starts_with("www.") {
        let full = format!("https://{trimmed}");
        return tx.open_url(&full).is_ok();
    }

    // Local filesystem path (absolute, `~/...`, or relative to `working_dir`), stripping optional `:line[:col]`.
    let path_only = strip_line_col_suffix(trimmed);
    let candidate: PathBuf = if let Some(home_rel) = path_only.strip_prefix("~/") {
        if let Ok(home) = std::env::var("HOME") {
            PathBuf::from(home).join(home_rel)
        } else {
            PathBuf::from(path_only)
        }
    } else if Path::new(path_only).is_absolute() {
        PathBuf::from(path_only)
    } else if let Some(cwd) = working_dir {
        Path::new(cwd).join(path_only)
    } else {
        PathBuf::from(path_only)
    };
    tx.open_path(&candidate).is_ok()
}

fn strip_line_col_suffix(s: &str) -> &str {
    // Strip trailing `:line` or `:line:col` when numeric.
    if let Some((before1, after1)) = s.rsplit_once(':')
        && !after1.is_empty()
        && after1.bytes().all(|b| b.is_ascii_digit())
    {
        if let Some((before2, after2)) = before1.rsplit_once(':')
            && !after2.is_empty()
            && after2.bytes().all(|b| b.is_ascii_digit())
        {
            return before2;
        }
        return before1;
    }
    s
}

fn percent_decode_utf8(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_nibble(bytes[i + 1]), hex_nibble(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

const fn hex_nibble(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}
