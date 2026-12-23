//! The main event loop which performs I/O on the pseudoterminal.

use std::borrow::Cow;
use std::collections::VecDeque;
use std::fmt::{self, Display, Formatter};
use std::fs::File;
use std::io::{self, ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::sync::Arc;
use std::time::Duration;

use crate::engine::ansi;
use crate::engine::event::{self, Event, EventListener, WindowSize};
use crate::engine::grid::Scroll;
use crate::engine::index::{Column, Direction, Point, Side};
use crate::engine::selection::{Selection, SelectionAdjust, SelectionType};
use crate::engine::term::ClipboardType;
use crate::engine::term::{RenderState, Term};
use crate::engine::tty;
use crate::engine::tty::{EventedPty, EventedReadWrite};
use crate::engine::vi_actions::ViAction;
use arc_swap::ArcSwap;
use log::error;
use tokio::io::unix::AsyncFd;

/// Max bytes to read in a single `read()` syscall from the PTY.
pub(crate) const READ_BUFFER_SIZE: usize = 0x1_0000;

/// Max cumulative bytes to process from the PTY before yielding to check UI messages.
const MAX_LOCKED_READ: usize = 0x4_0000;

/// Minimum interval between coalesced (parser-driven) snapshots (~120 Hz).
/// Interactive UI events (scrolling, selection, search, resize) bypass this
/// throttle via `RenderPriority::Immediate`.
pub(crate) const MIN_SNAPSHOT_INTERVAL: Duration = Duration::from_millis(8);

/// Relaxed snapshot interval while the terminal widget is unmapped/hidden (~4 Hz),
/// avoiding 120 Hz cell copies on background tabs while keeping `RenderState`
/// fresh for detached snapshots and status queries.
pub(crate) const HIDDEN_SNAPSHOT_INTERVAL: Duration = Duration::from_millis(250);

/// Priority level for publishing a new `RenderState` snapshot to the UI thread.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderPriority {
    /// Immediate publication for user interactions (selection, scroll, search, resize, exit).
    Immediate,
    /// Coalesced publication for high-throughput PTY parser output.
    Coalesced,
}

/// Messages that may be sent to the `EventLoop`.
#[derive(Debug)]
pub enum Msg {
    /// Data that should be written to the PTY.
    Input(Cow<'static, [u8]>),

    /// Buffered PTY output captured by the daemon while detached, replayed
    /// directly into the VTE state machine on reattach.
    ReplayOutput(Vec<u8>),

    /// Indicates that the `EventLoop` should shut down.
    Shutdown,

    /// Instruction to resize the PTY.
    Resize(WindowSize, bool),

    // RCU UI Actions
    Scroll(Scroll),
    ScrollToPrompt(Direction),
    UpdateSelection(Option<Selection>),
    UpdateSelectionExt(Point, Side),
    UpdateSelectionViewport(usize, Column, Side),
    ScrollAndSelect(Scroll, usize, Column, Side),
    AdjustSelection(SelectionAdjust),
    SelectAll,
    ClearSelection,
    ClearScrollback,
    ResetState,
    SetVisible(bool),
    SetOsc52(crate::engine::term::Osc52),
    CopySelection(ClipboardType),
    CopyLastCommandOutput(ClipboardType),
    Search(String, Direction, bool, bool),
    ViAction(ViAction),
    ViExtractForClaw(tokio::sync::oneshot::Sender<Option<String>>),
    ViOpenLink(tokio::sync::oneshot::Sender<Option<String>>),
    ViSearchWord(Direction, tokio::sync::oneshot::Sender<Option<String>>),
    GetTextSnapshot(usize, usize, tokio::sync::oneshot::Sender<String>),
    DumpBuffer(bool, tokio::sync::oneshot::Sender<String>),
}

/// The main event loop.
///
/// Handles all the PTY I/O and runs the PTY parser which updates terminal
/// state.
pub struct EventLoop<T: tty::EventedPty, U: EventListener> {
    pty: T,
    rx: async_channel::Receiver<Msg>,
    tx: Option<async_channel::Sender<Msg>>,
    terminal: Term<U>,
    render_state: Arc<ArcSwap<RenderState>>,
    spare_render_state: Option<Arc<RenderState>>,
    next_generation: u64,
    event_proxy: U,
    drain_on_exit: bool,
    ref_test: bool,
}

pub type EventLoopResult<T, U> = io::Result<(EventLoop<T, U>, Arc<ArcSwap<RenderState>>)>;

impl<T, U> EventLoop<T, U>
where
    T: EventedReadWrite + EventedPty + event::OnResize + Send + 'static,
    U: EventListener + Send + 'static,
{
    /// Create a new event loop.
    pub fn new(
        mut terminal: Term<U>,
        event_proxy: U,
        pty: T,
        drain_on_exit: bool,
        ref_test: bool,
    ) -> EventLoopResult<T, U> {
        let (tx, rx) = async_channel::unbounded();
        let mut initial_state = RenderState::default();
        initial_state.update_from(&mut terminal, 1);
        let render_state = Arc::new(ArcSwap::from_pointee(initial_state));
        Ok((
            EventLoop {
                pty,
                tx: Some(tx),
                rx,
                terminal,
                render_state: render_state.clone(),
                spare_render_state: None,
                next_generation: 2,
                event_proxy,
                drain_on_exit,
                ref_test,
            },
            render_state,
        ))
    }

    pub fn channel(&self) -> EventLoopSender {
        EventLoopSender {
            sender: self
                .tx
                .as_ref()
                .expect("channel() called after spawn()")
                .clone(),
        }
    }

    /// Spawn the event loop as a background Tokio task.
    pub fn spawn(mut self) -> tokio::task::JoinHandle<(Self, State)> {
        // Drop internal sender clone so `self.rx.recv()` observes channel
        // closure as soon as all external `EventLoopSender`s are dropped.
        self.tx = None;

        tokio::spawn(async move {
            let mut state = State::default();
            let mut buf = vec![0u8; READ_BUFFER_SIZE];

            let pty_fd = self.pty.reader().as_raw_fd();
            // SAFETY: `self.pty` owns `pty_fd` and `child_event_fd`, and both
            // `AsyncFd` registrations are explicitly dropped before `self` is returned.
            let async_pty_reader = unsafe {
                AsyncFd::register(pty_fd).expect("Failed to register AsyncFd for PTY reader")
            };

            let async_signals = self.pty.child_event_fd().map(|fd| unsafe {
                AsyncFd::register_with_interest(fd, tokio::io::Interest::READABLE)
                    .expect("Failed to register AsyncFd for signals")
            });

            let mut pipe = if self.ref_test {
                Some(File::create("./boxxy.recording").expect("create boxxy recording"))
            } else {
                None
            };

            let mut resize_pending: Option<(WindowSize, bool)> = None;
            let mut last_snapshot_at: Option<tokio::time::Instant> = None;
            let mut pending_coalesced_render = false;
            let mut pty_closed = false;

            let resize_sleep = tokio::time::sleep(Duration::from_millis(25));
            tokio::pin!(resize_sleep);
            let coalesce_sleep = tokio::time::sleep(MIN_SNAPSHOT_INTERVAL);
            tokio::pin!(coalesce_sleep);

            'event_loop: loop {
                let sync_timeout = state.parser.sync_timeout().sync_timeout();
                let needs_write = state.needs_write();
                if needs_write {
                    log::trace!(
                        "EventLoop: loop start, needs_write=true, write_list_len={}, writing={}",
                        state.write_list.len(),
                        state.writing.is_some()
                    );
                }

                let sleep_fut = async {
                    if let Some(timeout) = sync_timeout {
                        tokio::time::sleep_until(tokio::time::Instant::from_std(timeout)).await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                };

                // The timeout for resize coalescing
                let resize_sleep_fut = async {
                    if resize_pending.is_some() {
                        resize_sleep.as_mut().await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                };

                // Trailing flush timer for coalesced PTY parser updates
                let coalesce_sleep_fut = async {
                    if pending_coalesced_render {
                        coalesce_sleep.as_mut().await;
                    } else {
                        std::future::pending::<()>().await;
                    }
                };

                let needs_write = state.needs_write();

                let write_fut = async {
                    if !pty_closed && needs_write {
                        // The PTY reader and writer use the same underlying FD in our implementation.
                        // Return the readiness guard so we only clear edge-triggered EPOLLOUT
                        // readiness if `pty_write` actually observes `WouldBlock`.
                        async_pty_reader.writable().await
                    } else {
                        std::future::pending().await
                    }
                };

                let read_fut = async {
                    if pty_closed {
                        std::future::pending().await
                    } else {
                        async_pty_reader.readable().await
                    }
                };

                tokio::select! {
                    biased; // Prioritize UI messages to keep it snappy

                    msg = self.rx.recv() => {
                        let mut needs_render = false;
                        match msg {
                            Ok(Msg::Input(input)) => {
                                if !pty_closed {
                                    log::trace!("EventLoop: received Msg::Input, len={}", input.len());
                                    state.write_list.push_back(input);
                                }
                            },
                            Ok(Msg::ReplayOutput(bytes)) => {
                                state.parser.advance(&mut self.terminal, &bytes);
                                needs_render = true;
                            },
                            Ok(Msg::Resize(window_size, resize_grid)) => {
                                // Coalesce resize
                                if resize_pending.is_none() {
                                    resize_sleep
                                        .as_mut()
                                        .reset(tokio::time::Instant::now() + Duration::from_millis(25));
                                }
                                resize_pending = Some((window_size, resize_grid));
                            },
                            Ok(Msg::Scroll(scroll)) => {
                                if self.terminal.mode().contains(crate::engine::term::TermMode::ALT_SCREEN) {
                                    let is_app_cursor = self.terminal.mode().contains(crate::engine::term::TermMode::APP_CURSOR);
                                    let seq_up = if is_app_cursor { b"\x1bOA" } else { b"\x1b[A" };
                                    let seq_down = if is_app_cursor { b"\x1bOB" } else { b"\x1b[B" };

                                    let lines = match scroll {
                                        Scroll::Delta(d) => d,
                                        Scroll::PageUp => 5,
                                        Scroll::PageDown => -5,
                                        Scroll::Top => 50,
                                        Scroll::Bottom => -50,
                                    };

                                    if !pty_closed {
                                        if lines > 0 {
                                            for _ in 0..lines {
                                                state.write_list.push_back(Cow::Borrowed(seq_up));
                                            }
                                        } else if lines < 0 {
                                            for _ in 0..-lines {
                                                state.write_list.push_back(Cow::Borrowed(seq_down));
                                            }
                                        }
                                    }
                                } else {
                                    self.terminal.scroll_display(scroll);
                                    needs_render = true;
                                }
                            },
                            Ok(Msg::ScrollToPrompt(direction)) => {
                                if self.terminal.scroll_to_prompt(direction) {
                                    needs_render = true;
                                }
                            },
                            Ok(Msg::UpdateSelection(sel)) => {
                                self.terminal.selection = sel;
                                needs_render = true;
                            },
                            Ok(Msg::UpdateSelectionExt(point, side)) => {
                                if let Some(ref mut selection) = self.terminal.selection {
                                    selection.update(point, side);
                                    needs_render = true;
                                }
                            },
                            Ok(Msg::UpdateSelectionViewport(row, col, side)) => {
                                needs_render = self.update_selection_at_viewport(row, col, side);
                            },
                            Ok(Msg::ScrollAndSelect(scroll, row, col, side)) => {
                                if !self.terminal.mode().contains(crate::engine::term::TermMode::ALT_SCREEN) {
                                    self.terminal.scroll_display(scroll);
                                    self.update_selection_at_viewport(row, col, side);
                                    needs_render = true;
                                }
                            },
                            Ok(Msg::SelectAll) => {
                                self.terminal.select_all();
                                needs_render = true;
                            },
                            Ok(Msg::AdjustSelection(adjust)) => {
                                if self.terminal.adjust_selection(adjust) {
                                    needs_render = true;
                                }
                            },
                            Ok(Msg::ClearSelection) => {
                                self.terminal.selection = None;
                                needs_render = true;
                            },
                            Ok(Msg::ClearScrollback) => {
                                use crate::engine::ansi::Handler;
                                self.terminal.clear_screen(ansi::ClearMode::Saved);
                                needs_render = true;
                            },
                            Ok(Msg::ResetState) => {
                                use crate::engine::ansi::Handler;
                                self.terminal.reset_state();
                                needs_render = true;
                            },
                            Ok(Msg::SetVisible(visible)) => {
                                if self.terminal.is_visible != visible {
                                    self.terminal.is_visible = visible;
                                    if !pty_closed && self.terminal.mode().contains(crate::engine::term::TermMode::VISIBILITY_REPORTS) {
                                        let report = crate::engine::term::visibility_report(visible);
                                        state.write_list.push_back(Cow::Borrowed(report.as_bytes()));
                                    }
                                    if visible && pending_coalesced_render {
                                        needs_render = true;
                                    }
                                }
                            },
                            Ok(Msg::SetOsc52(policy)) => {
                                self.terminal.set_osc52(policy);
                            },
                            Ok(Msg::CopySelection(clipboard_type)) => {
                                if let Some(text) = self
                                    .terminal
                                    .selection_to_string()
                                    .filter(|s| !s.trim_matches(['\n', '\r']).is_empty())
                                {
                                    self.event_proxy.send_event(Event::ClipboardStore(clipboard_type, text));
                                } else {
                                    log::debug!("EventLoop: Copy requested but selection is empty");
                                }
                            },
                            Ok(Msg::CopyLastCommandOutput(clipboard_type)) => {
                                if let Some(text) = self.terminal.last_command_output() {
                                    self.event_proxy
                                        .send_event(Event::ClipboardStore(clipboard_type, text));
                                }
                            },
                            Ok(Msg::Search(query, direction, case_insensitive, wrap_around)) => {
                                let searcher_ok = if let Some((ref q, ci, _)) = state.cached_search
                                    && *q == query
                                    && ci == case_insensitive
                                {
                                    true
                                } else if let Ok(compiled) =
                                    crate::engine::term::search::RegexSearch::new(&query, case_insensitive)
                                {
                                    state.cached_search = Some((query, case_insensitive, compiled));
                                    true
                                } else {
                                    false
                                };

                                if searcher_ok
                                    && let Some((_, _, ref mut searcher)) = state.cached_search
                                {
                                    use crate::engine::grid::Dimensions;
                                    use crate::engine::index::Line;
                                    // Anchor initial search at the user's current viewport rather
                                    // than the live cursor so searching while scrolled up finds
                                    // matches on or right above the visible screen first.
                                    let display_offset = self.terminal.grid().display_offset() as i32;
                                    let mut origin = if direction == Direction::Right {
                                        Point::new(Line(-display_offset), Column(0))
                                    } else {
                                        Point::new(
                                            Line(self.terminal.screen_lines() as i32 - 1 - display_offset),
                                            self.terminal.last_column(),
                                        )
                                    };
                                    let is_vi = self
                                        .terminal
                                        .mode()
                                        .contains(crate::engine::term::TermMode::VI);
                                    let mut at_unwrapped_end = false;
                                    if is_vi {
                                        let cur = self.terminal.vi_mode_cursor.point;
                                        let boundary = if wrap_around {
                                            crate::engine::index::Boundary::None
                                        } else {
                                            crate::engine::index::Boundary::Grid
                                        };
                                        if direction == Direction::Right {
                                            let last = Point::new(
                                                self.terminal.bottommost_line(),
                                                self.terminal.last_column(),
                                            );
                                            if cur >= last && !wrap_around {
                                                at_unwrapped_end = true;
                                            }
                                            origin = cur.add(&self.terminal, boundary, 1);
                                        } else {
                                            let first =
                                                Point::new(self.terminal.topmost_line(), Column(0));
                                            if cur <= first && !wrap_around {
                                                at_unwrapped_end = true;
                                            }
                                            origin = cur.sub(&self.terminal, boundary, 1);
                                        }
                                    } else if let Some(ref sel) = self.terminal.selection
                                        && let Some(range) = sel.to_range(&self.terminal)
                                    {
                                        if direction == Direction::Right {
                                            let last = Point::new(
                                                self.terminal.bottommost_line(),
                                                self.terminal.last_column(),
                                            );
                                            if range.end >= last && !wrap_around {
                                                at_unwrapped_end = true;
                                            }
                                            origin = range.end.add(
                                                &self.terminal,
                                                crate::engine::index::Boundary::Grid,
                                                1,
                                            );
                                        } else {
                                            let first =
                                                Point::new(self.terminal.topmost_line(), Column(0));
                                            if range.start <= first && !wrap_around {
                                                at_unwrapped_end = true;
                                            }
                                            origin = range.start.sub(
                                                &self.terminal,
                                                crate::engine::index::Boundary::Grid,
                                                1,
                                            );
                                        }
                                    }

                                    // `Term::search_next(..., None)` already wraps around the full
                                    // grid in a single pass; no second full-buffer scan is needed.
                                    let match_opt = if at_unwrapped_end {
                                        None
                                    } else {
                                        self.terminal
                                            .search_next(searcher, origin, direction, Side::Left, None)
                                            .filter(|m| {
                                                wrap_around
                                                    || match direction {
                                                        Direction::Right => *m.start() >= origin,
                                                        Direction::Left => *m.start() <= origin,
                                                    }
                                            })
                                    };

                                    if let Some(m) = match_opt {
                                        if is_vi {
                                            self.terminal.vi_jump_to_match(*m.start());
                                        } else {
                                            self.terminal.selection = Some(Selection::new(SelectionType::Simple, *m.start(), Side::Left));
                                            if let Some(ref mut sel) = self.terminal.selection {
                                                sel.update(*m.end(), Side::Right);
                                            }
                                            self.terminal.scroll_to_point(*m.start());
                                        }
                                        needs_render = true;
                                    }
                                }
                            },
                            Ok(Msg::ViAction(action)) => {
                                let outcome = self.terminal.vi_apply_action(action);
                                if let Some(text) = outcome.clipboard_text {
                                    self.event_proxy.send_event(Event::ClipboardStore(
                                        ClipboardType::Selection,
                                        text.clone(),
                                    ));
                                    self.event_proxy.send_event(Event::ClipboardStore(
                                        ClipboardType::Clipboard,
                                        text,
                                    ));
                                }
                                if outcome.needs_render {
                                    needs_render = true;
                                }
                            },
                            Ok(Msg::ViExtractForClaw(sender)) => {
                                let text = self.terminal.vi_extract_for_claw();
                                let _ = sender.send(text);
                            },
                            Ok(Msg::ViOpenLink(sender)) => {
                                let uri = self.terminal.vi_hyperlink_at_cursor();
                                let _ = sender.send(uri);
                            },
                            Ok(Msg::ViSearchWord(direction, sender)) => {
                                let span = self.terminal.vi_word_span_at_cursor();
                                let word = span.as_ref().map(|(w, _, _)| w.clone());
                                if let Some((ref w, start, end)) = span {
                                    let escaped =
                                        crate::engine::vi_actions::build_word_search_regex(w);
                                    if let Ok(mut searcher) =
                                        crate::engine::term::search::RegexSearch::new(&escaped, false)
                                    {
                                        let origin = if direction == Direction::Right {
                                            end.add(
                                                &self.terminal,
                                                crate::engine::index::Boundary::None,
                                                1,
                                            )
                                        } else {
                                            start.sub(
                                                &self.terminal,
                                                crate::engine::index::Boundary::None,
                                                1,
                                            )
                                        };
                                        if let Some(m) = self.terminal.search_next(
                                            &mut searcher,
                                            origin,
                                            direction,
                                            Side::Left,
                                            None,
                                        ) {
                                            self.terminal.vi_jump_to_match(*m.start());
                                            needs_render = true;
                                        }
                                        state.cached_search = Some((escaped, false, searcher));
                                    }
                                }
                                let _ = sender.send(word);
                            },
                            Ok(Msg::GetTextSnapshot(max_lines, offset_lines, sender)) => {
                                use crate::engine::grid::Dimensions;
                                use crate::engine::index::{Line, Column};

                                let bottom = self.terminal.bottommost_line();
                                let topmost = self.terminal.topmost_line().0;

                                let mut end_line_idx = bottom.0 - offset_lines as i32;
                                if end_line_idx < topmost {
                                    end_line_idx = topmost;
                                }
                                let mut start_line_idx = end_line_idx - max_lines as i32 + 1;

                                if start_line_idx < topmost {
                                    start_line_idx = topmost;
                                }

                                let start_point = Point::new(Line(start_line_idx), Column(0));
                                let end_point = Point::new(Line(end_line_idx), self.terminal.last_column());

                                let text = self.terminal.semantic_bounds_to_string(start_point, end_point);
                                let _ = sender.send(text);
                            },
                            Ok(Msg::DumpBuffer(include_scrollback, sender)) => {
                                let text = self.terminal.dump_buffer_to_string(include_scrollback);
                                let _ = sender.send(text);
                            },
                            Ok(Msg::Shutdown) | Err(_) => {
                                core::hint::cold_path();
                                break 'event_loop;
                            }
                        }

                        if needs_render {
                            self.publish_render_state(
                                RenderPriority::Immediate,
                                &mut last_snapshot_at,
                                &mut pending_coalesced_render,
                            );
                        }
                    }

                    _ = resize_sleep_fut => {
                        if let Some((window_size, resize_grid)) = resize_pending.take() {
                            if !pty_closed {
                                self.pty.on_resize(window_size);
                            }
                            if resize_grid {
                                self.terminal.resize(window_size);
                                self.publish_render_state(
                                    RenderPriority::Immediate,
                                    &mut last_snapshot_at,
                                    &mut pending_coalesced_render,
                                );
                            }
                        }
                    }

                    write_guard = write_fut => {
                        let Ok(mut guard) = write_guard else {
                            break 'event_loop;
                        };
                        // Write to PTY; only clear edge-triggered writable readiness
                        // if the kernel PTY buffer filled (`WouldBlock`).
                        match self.pty_write(&mut state) {
                            Ok(true) => guard.clear_ready(),
                            Ok(false) => {}
                            Err(err) => {
                                #[cfg(target_os = "linux")]
                                if err.raw_os_error() == Some(libc::EIO) {
                                    guard.clear_ready();
                                    pty_closed = true;
                                    state.write_list.clear();
                                    state.writing = None;
                                    continue 'event_loop;
                                }
                                error!("Error writing to PTY in event loop: {err}");
                                break 'event_loop;
                            }
                        }
                    }

                    read_guard = read_fut => {
                        let Ok(mut guard) = read_guard else {
                            break 'event_loop;
                        };
                        let interval = self.snapshot_interval();
                        let in_coalesce_window =
                            last_snapshot_at.is_some_and(|last| last.elapsed() < interval);
                        match self.pty_read(&mut state, &mut buf, pipe.as_mut(), in_coalesce_window) {
                            Ok((false, _, _)) => {
                                // EOF reached: disarm PTY I/O, notify listener, and keep
                                // servicing UI scroll/selection/search/snapshot messages
                                // until `detach_pty()` sends `Msg::Shutdown`.
                                guard.clear_ready();
                                pty_closed = true;
                                state.write_list.clear();
                                state.writing = None;
                                self.event_proxy.send_event(Event::Exit);
                                self.terminal.exit();
                                self.publish_render_state(
                                    RenderPriority::Immediate,
                                    &mut last_snapshot_at,
                                    &mut pending_coalesced_render,
                                );
                            }
                            Ok((true, needs_coalesced_render, would_block)) => {
                                if needs_coalesced_render {
                                    let was_pending = pending_coalesced_render;
                                    self.publish_render_state(
                                        RenderPriority::Coalesced,
                                        &mut last_snapshot_at,
                                        &mut pending_coalesced_render,
                                    );
                                    if !was_pending
                                        && pending_coalesced_render
                                        && let Some(last) = last_snapshot_at
                                    {
                                        coalesce_sleep
                                            .as_mut()
                                            .reset(last + self.snapshot_interval());
                                    }
                                }
                                // Only clear edge-triggered readable readiness if we actually
                                // drained until WouldBlock; if we paused at MAX_LOCKED_READ to
                                // yield to UI messages, keep readiness armed for the next turn.
                                if would_block {
                                    guard.clear_ready();
                                }
                            }
                            Err(err) => {
                                #[cfg(target_os = "linux")]
                                if err.raw_os_error() == Some(libc::EIO) {
                                    // PTY slave closed: disarm PTY I/O while keeping UI
                                    // scroll/selection/search/snapshot handling live for `--hold`.
                                    guard.clear_ready();
                                    pty_closed = true;
                                    state.write_list.clear();
                                    state.writing = None;
                                    self.event_proxy.send_event(Event::Exit);
                                    self.terminal.exit();
                                    self.publish_render_state(
                                        RenderPriority::Immediate,
                                        &mut last_snapshot_at,
                                        &mut pending_coalesced_render,
                                    );
                                    continue 'event_loop;
                                }
                                error!("Error reading from PTY in event loop: {err}");
                                break 'event_loop;
                            }
                        }
                    }

                    _ = coalesce_sleep_fut => {
                        if pending_coalesced_render {
                            self.publish_render_state(
                                RenderPriority::Immediate,
                                &mut last_snapshot_at,
                                &mut pending_coalesced_render,
                            );
                        }
                    }

                    sig_guard = async {
                        match (&async_signals, pty_closed) {
                            (Some(signals), false) => signals.readable().await.unwrap(),
                            _ => std::future::pending().await,
                        }
                    } => {
                        let mut guard = sig_guard;
                        if let Some(tty::ChildEvent::Exited(status)) = self.pty.next_child_event() {
                            if let Some(status) = status {
                                self.event_proxy.send_event(Event::ChildExit(status));
                            }
                            if self.drain_on_exit {
                                let _ = self.pty_read(&mut state, &mut buf, pipe.as_mut(), false);
                            }
                            pty_closed = true;
                            state.write_list.clear();
                            state.writing = None;
                            self.terminal.exit();
                            self.publish_render_state(
                                RenderPriority::Immediate,
                                &mut last_snapshot_at,
                                &mut pending_coalesced_render,
                            );
                        }
                        guard.clear_ready();
                    }

                    _ = sleep_fut => {
                        // Sync timeout reached
                        state.parser.stop_sync(&mut self.terminal);
                        self.publish_render_state(
                            RenderPriority::Immediate,
                            &mut last_snapshot_at,
                            &mut pending_coalesced_render,
                        );
                    }
                }
            }

            drop(async_pty_reader);
            drop(async_signals);
            (self, state)
        })
    }

    #[inline]
    fn update_selection_at_viewport(&mut self, row: usize, col: Column, side: Side) -> bool {
        use crate::engine::grid::Dimensions;
        let display_offset = self.terminal.grid().display_offset() as i32;
        let clamped_row = row.min(self.terminal.screen_lines().saturating_sub(1)) as i32;
        let clamped_col = Column(col.0.min(self.terminal.columns().saturating_sub(1)));
        if let Some(ref mut selection) = self.terminal.selection {
            let point = Point::new(
                crate::engine::index::Line(clamped_row - display_offset),
                clamped_col,
            );
            selection.update(point, side);
            true
        } else {
            false
        }
    }

    #[inline]
    fn snapshot_interval(&self) -> Duration {
        if self.terminal.is_visible {
            MIN_SNAPSHOT_INTERVAL
        } else {
            HIDDEN_SNAPSHOT_INTERVAL
        }
    }

    #[inline]
    fn swap_updated_render_state(&mut self) {
        let generation = self.next_generation;
        self.next_generation = self.next_generation.wrapping_add(1);
        let current_alt = self
            .terminal
            .mode()
            .contains(crate::engine::term::TermMode::ALT_SCREEN);

        let new_arc = if let Some(mut spare) = self.spare_render_state.take()
            && let Some(reusable) = Arc::get_mut(&mut spare)
        {
            reusable.update_from(&mut self.terminal, generation);
            spare
        } else {
            let mut fresh = RenderState::default();
            fresh.update_from(&mut self.terminal, generation);
            Arc::new(fresh)
        };

        let previous = self.render_state.swap(new_arc);
        let alt_changed = previous.is_alt_screen != current_alt;
        self.spare_render_state = Some(previous);

        // Suppress GTK main-thread wakeups while unmapped in a background tab unless
        // alternate-screen state transitioned (so `on_alt_screen_changed` stays live).
        if self.terminal.is_visible || alt_changed {
            self.event_proxy.send_event(Event::Wakeup);
        }
    }

    #[inline]
    fn publish_render_state(
        &mut self,
        priority: RenderPriority,
        last_snapshot_at: &mut Option<tokio::time::Instant>,
        pending_coalesced_render: &mut bool,
    ) {
        let now = tokio::time::Instant::now();
        let interval = self.snapshot_interval();
        match priority {
            RenderPriority::Immediate => {
                *pending_coalesced_render = false;
                *last_snapshot_at = Some(now);
                self.swap_updated_render_state();
            }
            RenderPriority::Coalesced => {
                let elapsed_ok = last_snapshot_at
                    .map(|last| now.saturating_duration_since(last) >= interval)
                    .unwrap_or(true);
                if elapsed_ok {
                    *pending_coalesced_render = false;
                    *last_snapshot_at = Some(now);
                    self.swap_updated_render_state();
                } else {
                    *pending_coalesced_render = true;
                }
            }
        }
    }

    #[inline]
    fn pty_read<X>(
        &mut self,
        state: &mut State,
        buf: &mut [u8],
        mut writer: Option<&mut X>,
        in_coalesce_window: bool,
    ) -> io::Result<(bool, bool, bool)>
    where
        X: Write,
    {
        let mut processed = 0;
        let mut eof = false;
        let mut would_block = false;
        let mut empty_retries = 0u32;

        loop {
            match self.pty.reader().read(buf) {
                Ok(0) => {
                    if processed == 0 {
                        eof = true;
                    }
                    break;
                }
                Ok(got) => {
                    empty_retries = 0;
                    if let Some(writer) = &mut writer {
                        writer.write_all(&buf[..got]).unwrap();
                    }

                    state.parser.advance(&mut self.terminal, &buf[..got]);
                    processed += got;

                    if processed >= MAX_LOCKED_READ {
                        break;
                    }

                    // If `read()` returned only a single `n_tty` page or less (< 4095 bytes)
                    // while streaming, briefly pacing before the next `read()` lets
                    // `n_tty_write` get ahead so the next `read()` drains a multi-page batch
                    // in a single syscall without `ldata->output_lock` contention.
                    if got < 4095 && (in_coalesce_window || processed >= 4095) && self.rx.is_empty()
                    {
                        for _ in 0..1024 {
                            std::hint::spin_loop();
                        }
                    }
                }
                Err(err) => match err.kind() {
                    ErrorKind::Interrupted => continue,
                    ErrorKind::WouldBlock => {
                        if (in_coalesce_window || processed >= 4095)
                            && processed < MAX_LOCKED_READ
                            && empty_retries < 16
                            && self.rx.is_empty()
                        {
                            empty_retries += 1;
                            for _ in 0..(128 * empty_retries) {
                                std::hint::spin_loop();
                            }
                            continue;
                        }
                        would_block = true;
                        break;
                    }
                    _ => {
                        if processed == 0 {
                            return Err(err);
                        }
                        break;
                    }
                },
            }
        }

        let needs_coalesced_render = state.parser.sync_bytes_count() < processed && processed > 0;
        Ok((!eof, needs_coalesced_render, would_block))
    }

    /// Writes queued input buffers to the PTY.
    /// Returns `Ok(true)` if the write loop stopped due to `ErrorKind::WouldBlock`.
    #[inline]
    fn pty_write(&mut self, state: &mut State) -> io::Result<bool> {
        state.ensure_next();

        'write_many: while let Some(mut current) = state.take_current() {
            if current.finished() {
                state.goto_next();
                continue 'write_many;
            }

            log::trace!(
                "EventLoop: pty_write current chunk len={}",
                current.remaining_bytes().len()
            );
            'write_one: loop {
                match self.pty.writer().write(current.remaining_bytes()) {
                    Ok(0) => {
                        state.set_current(Some(current));
                        return Ok(true);
                    }
                    Ok(n) => {
                        log::trace!(
                            "EventLoop: wrote {} bytes to PTY: {:?}",
                            n,
                            &current.remaining_bytes()[..n]
                        );
                        current.advance(n);
                        if current.finished() {
                            state.goto_next();
                            break 'write_one;
                        }
                    }
                    Err(err) => match err.kind() {
                        ErrorKind::Interrupted => continue 'write_one,
                        ErrorKind::WouldBlock => {
                            state.set_current(Some(current));
                            return Ok(true);
                        }
                        _ => {
                            state.set_current(Some(current));
                            return Err(err);
                        }
                    },
                }
            }
        }

        Ok(false)
    }
}

/// Helper type which tracks how much of a buffer has been written.
struct Writing {
    source: Cow<'static, [u8]>,
    written: usize,
}

pub struct Notifier(pub EventLoopSender);

impl event::Notify for Notifier {
    fn notify<B>(&self, bytes: B) -> std::io::Result<()>
    where
        B: Into<Cow<'static, [u8]>>,
    {
        let bytes = bytes.into();
        if bytes.is_empty() {
            return Ok(());
        }

        self.0
            .send(Msg::Input(bytes))
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::BrokenPipe, e.to_string()))
    }
}

impl event::OnResize for Notifier {
    fn on_resize(&mut self, window_size: WindowSize) {
        let _ = self.0.send(Msg::Resize(window_size, false));
    }
}

#[derive(Debug)]
pub enum EventLoopSendError {
    /// Error sending a message to the event loop.
    Send(async_channel::SendError<Msg>),
}

impl Display for EventLoopSendError {
    fn fmt(&self, f: &mut Formatter<'_>) -> fmt::Result {
        match self {
            EventLoopSendError::Send(err) => err.fmt(f),
        }
    }
}

impl std::error::Error for EventLoopSendError {}

#[derive(Clone)]
pub struct EventLoopSender {
    sender: async_channel::Sender<Msg>,
}

impl EventLoopSender {
    pub fn send(&self, msg: Msg) -> Result<(), EventLoopSendError> {
        self.sender.try_send(msg).map_err(|e| match e {
            async_channel::TrySendError::Full(m) | async_channel::TrySendError::Closed(m) => {
                EventLoopSendError::Send(async_channel::SendError(m))
            }
        })
    }

    pub fn close(&self) {
        self.sender.close();
    }
}

/// All of the mutable state needed to run the event loop.
#[derive(Default)]
pub struct State {
    write_list: VecDeque<Cow<'static, [u8]>>,
    writing: Option<Writing>,
    parser: ansi::Processor,
    cached_search: Option<(String, bool, crate::engine::term::search::RegexSearch)>,
}

impl State {
    #[inline]
    fn ensure_next(&mut self) {
        if self.writing.is_none() {
            self.goto_next();
        }
    }

    #[inline]
    fn goto_next(&mut self) {
        self.writing = self.write_list.pop_front().map(Writing::new);
    }

    #[inline]
    fn take_current(&mut self) -> Option<Writing> {
        self.writing.take()
    }

    #[inline]
    fn needs_write(&self) -> bool {
        self.writing.is_some() || !self.write_list.is_empty()
    }

    #[inline]
    fn set_current(&mut self, new: Option<Writing>) {
        self.writing = new;
    }
}

impl Writing {
    #[inline]
    fn new(c: Cow<'static, [u8]>) -> Writing {
        Writing {
            source: c,
            written: 0,
        }
    }

    #[inline]
    fn advance(&mut self, n: usize) {
        self.written += n;
    }

    #[inline]
    fn remaining_bytes(&self) -> &[u8] {
        &self.source[self.written..]
    }

    #[inline]
    fn finished(&self) -> bool {
        self.written >= self.source.len()
    }
}
