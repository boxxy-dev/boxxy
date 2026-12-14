# boxxy-vte — Headless Terminal Emulator Widget

## Overview

`boxxy-vte` is a 100% Rust, headless GTK4 terminal emulator widget. It features a fully internalized, async-first ANSI state machine and terminal engine (absorbed from an upstream project and customized). It replaces the C-based `libvte` with a custom `gtk4::Widget` subclass that renders the terminal grid directly via GTK4's GSK scene graph (`snapshot()`).

The crate exposes a single public widget — `TerminalWidget` — that provides a lock-free, double-buffered rendering model for silky smooth performance.

---

## Architecture

```
┌─────────────────────────────────────────┐
│            TerminalWidget               │  ← public GObject wrapper (mod.rs)
│  (ObjectSubclass<imp::TerminalWidget>)  │
│  @implements gtk::Scrollable            │
└───────────────────┬─────────────────────┘
                    │ sends messages to
        ┌───────────▼────────────┐
        │      EventLoop         │  ← engine/event_loop.rs
        │  (PTY reader/parser)   │  ← Background Tokio Task
        │  Owns Term state       │
        └───────────┬────────────┘
                    │ pushes RenderState
        ┌───────────▼────────────┐
        │      RenderState       │  ← Lock-free snapshot
        │      (ArcSwap)         │  ← engine/term/render_state.rs
        └────────────────────────┘
```

### Internalized ANSI Engine

The core terminal logic is located in `src/engine/`, with `src/engine/term/` organized into focused modules (`mod.rs`, `render_state.rs`, `modes.rs`, `cursor.rs`, `buffer.rs`, `handler.rs`, `cell.rs`, `color.rs`, `search.rs`, `tests.rs`) and the GTK widget implementation in `src/terminal/imp/` (`mod.rs`, `painter.rs`, `gestures.rs`, `clipboard.rs`, `dnd.rs`, `kitty.rs`). We have fully absorbed and refactored the terminal engine to be:
1. **Asynchronous:** Uses `tokio::io::unix::AsyncFd` for non-blocking PTY I/O.
2. **Lock-Free:** The UI thread never blocks on the PTY thread. Instead, it reads a cheap, atomic snapshot of the visible grid (`RenderState`) via `arc-swap`.
3. **Event-Driven CWD:** Natively parses **OSC 7** sequences to provide instantaneous directory tracking that works over SSH and through Flatpak sandboxes.

### `src/terminal/mod.rs` — Public API

The `TerminalWidget` GObject wrapper.

**Key public methods:**

| Method | Description |
|---|---|
| `new()` | Construct an empty terminal widget. |
| `attach_pty(master_fd)` | Wrap a provided PTY master file descriptor and start the async event loop. |
| `set_vadjustment(adj)` | Connect a `gtk::Adjustment` for vertical scrolling. |
| `set_font(desc)` | Set the Pango font; triggers a resize recalculation. |
| `set_colors(...)` | Apply a 16-colour ANSI palette + default fg/bg. |
| `on_cwd_changed(f)` | Register a callback for OSC 7 (primary) and /proc (fallback) CWD updates. |
| `on_title_changed(f)` | Fired on OSC 0/2 title events. |
| `on_bell(f)` / `on_exit(f)` | Fired on terminal bell and child process exit. |
| `on_context_menu(f)` | Register a callback fired when the terminal decides a right-click belongs to the terminal (not the running app). Receives `(x, y)` in widget coordinates. |
| `copy_clipboard()` | Copies the full current selection (including off-screen scrollback history) to the clipboard via `RenderState::selection_text()` and `Msg::CopySelection`. |
| `select_all()` | Selects all non-empty scrollback and viewport lines (`Msg::SelectAll`) without appending trailing blank rows below the cursor. |
| `clear_scrollback()` / `reset_terminal()` | Clears scrollback history (`CSI 3 J`) or performs a full terminal state reset (`RIS`, clearing stuck mouse modes and alternate screen). |
| `dump_buffer(include_scrollback)` | Asynchronously extracts the visible screen or full scrollback + screen plain text. |
| `paste_clipboard()` / `paste_primary()` / `paste_text(text)` | Paste from clipboard, primary selection, or direct text/file drops (`clipboard.rs` + `dnd.rs`: explicit UTF-8 `GdkContentProvider` unions, Wayland OSC 52 vs. external `wl-copy` race-free deduplication & cancelled-offer fallback, `gdk::FileList`, `gio::File`, `file://` URI lists, and plain text with POSIX shell quoting) using xterm/Ghostty C0 control-byte sanitization, unbracketed `\n` → `\r` conversion, and automatic bracketed-paste wrapping (`\x1b[200~...\x1b[201~`) when `BRACKETED_PASTE` mode is enabled. |
| `set_frosted_glass(bool)` / `set_draw_background(bool)` / `set_cursor_hidden_by_shader(bool)` | Toggle background fill and native cursor rendering alongside `shader_telemetry()`, `shader_capture_key()`, `write_resolved_palette()`, and `on_shader_event_wake()` hooks for external GPU shader compositors. |
| `is_mouse_mode()` | Returns `true` if the running app has enabled any mouse-reporting mode (1000/1002/1003). |

---

## Threading & Synchronization

- **GTK Main Thread:** Handles rendering (`snapshot`), input events, and UI state. It consumes a `RenderState` snapshot produced by the background thread.
- **Tokio Background Task:** Runs the `EventLoop`. It reads from the PTY, updates the `Term` state machine, and pushes `RenderState` snapshots to the UI thread using a dual-priority scheme (`RenderPriority`):
  - **`Immediate`:** User-driven interactions (mouse selection, viewport scrolling, search, resize, process exit) publish a snapshot immediately with zero throttle latency.
  - **`Coalesced`:** High-throughput PTY parser updates are coalesced to an 8ms minimum interval (`MIN_SNAPSHOT_INTERVAL`, ~120 Hz) when visible — or relaxed to 250ms (`HIDDEN_SNAPSHOT_INTERVAL`, ~4 Hz) with UI `Event::Wakeup` notifications suppressed while unmapped/hidden, flushing immediately on remap (`Msg::SetVisible(true)`).
- **Lock-Free RCU with Buffer & Selection Reuse:** We use Read-Copy-Update (RCU) via `arc-swap`. The background thread retains the swapped-out `Arc<RenderState>` (`spare_render_state`) and reuses its inner `Vec<Cell>` allocation in-place via `Arc::get_mut` whenever the UI thread is not actively reading it, achieving zero heap allocations in steady-state rendering. Extracted selection text is cached on `Term` as a shared `Arc<str>` keyed by `(SelectionRange, grid_epoch)` so 120 Hz snapshots do not re-walk scrollback history when selected rows are unchanged.
- **Viewport Search & Font Metrics Caching:** `TerminalWidget` caches character glyph metrics (`cached_char_size`, preserving Pango's exact logical advance width so multi-character runs never drift from cell backgrounds, underlines, or cursor coordinates, and invalidating on fractional `gdk::Surface::scale()` transitions) and a reusable `pango::Layout` (invalidated on font, cell-scale, or fractional DPI scale changes), caches viewport regex search matches (`SearchViewportCache`), and caches compiled `RegexSearch` DFAs in the background `EventLoop` (honoring `search_wrap_around`).
- **Hidden-Tab & Suspended-Surface Resource Release (`map` / `unmap` / `ToplevelState::SUSPENDED`):** When a terminal widget is unmapped (e.g. inside a background tab) or its Wayland toplevel is suspended, it pauses its cursor blink timer (armed strictly while focused and effectively visible), drops cached GPU `kitty_textures`, viewport `cached_grid_node`, and row `gsk::RenderNode`s (`row_node_cache` / `row_node_cache_prev`), and suppresses background PTY `Event::Wakeup` redraws until visible again.

---

## Features

- **Bidirectional Reflow & Unicode Grapheme Clustering (`DECSET 2027`):** Full word wrapping and unwrapping on resize, paired with `TermMode::GRAPHEME_CLUSTERING` (`?2027h` / `?2027$p`, enabled by default) to cluster Emoji ZWJ sequences (`\u{200D}`), Fitzpatrick skin-tone modifiers (`\u{1F3FB}`..`\u{1F3FF}`), Variation Selector-16 (`\u{FE0F}` emoji widening), and Regional Indicator flag pairs (`\u{1F1E6}`..`\u{1F1FF}`) into accurate 2-column cells without increasing `sizeof(Cell)` (24 bytes).
- **Advanced Regex & SIMD Literal Search:** Uses `memchr::memmem` for zero-regex SIMD viewport highlighting of plain substring queries (capped at 256 visible spans, with a 2-char passive threshold on alternate screens like `top`) and `regex-automata` 0.4 for full-scrollback navigation (`Enter` / `Shift+Enter`), anchored at the currently visible viewport (`display_offset`) with full Unicode support, zero-cost wrap-around, and word boundaries (`\b`).
- **OSC 8 Hyperlinks:** Hover-only underlines and native URI support.
- **OSC 9;4 Progress Bars & OSC 9 / 99 / 777 Notifications:** Intercepts `OSC 9;4` progress sequences (e.g. from Flatpak, Cargo) to render a native GTK progress bar indicating normal, error, warning, or indeterminate states, and routes `OSC 9;<msg>` (Ghostty/iTerm2), `OSC 99` (Kitty, ignoring `p=?` capability probes and `d=0` partial chunks), and `OSC 777;notify` notification escapes to `Event::Bell`.
- **OSC 7 CWD Tracking:** Robust, event-driven directory tracking.
- **OSC 133 Semantic Prompt Tracking & Navigation:** Native support for shell integration markers. The terminal engine automatically tracks semantic boundaries (Prompt, Command, Output) directly within the cell grid (`Flags::SEMANTIC_*`), enabling structured context extraction for AI agents, `Ctrl+Shift+PageUp` / `Ctrl+Shift+PageDown` prompt jumping (`scroll_to_prev_prompt` / `scroll_to_next_prompt`), and command output extraction (`copy_last_command_output`).
- **Smooth High-Resolution Touchpad Scrolling:** `EventControllerScroll` processes continuous `gdk::ScrollUnit::Surface` pixel deltas on Wayland touchpads (alongside discrete `ScrollUnit::Wheel` ticks) via fractional line accumulation (`scroll_accumulator`) with instant direction-reversal reset across history scrolling, `MOUSE_MODE`, and `ALTERNATE_SCROLL`.
- **Kitty Graphics Protocol ([`KITTY_PROTOCOLS.md`](KITTY_PROTOCOLS.md)):** Natively supports Kitty images (`_G` APC sequences) including Kitty 0.50 palette-indexed formats (`f=8` and `f=16`, automatically re-colored on live theme or `OSC 4/10/11/12` changes), protocol feature queries (`a=q,e=<action>,...`), hardened file/temp-file/shared-memory (`t=f`/`t=t`/`t=s`) slice loading (`O=`/`S=`), source-rectangle cropping (`x`/`y`/`w`/`h`), sub-cell pixel offsets (`X`/`Y`), seamless 2D coalescing of cell-sliced placements (such as Yazi previews) with selective deletion (`d=a/A,i/I,n/N,c/C,p/P,q/Q,r/R,x/X,y/Y,z/Z`), Unicode virtual placeholders (`U=1` / `U+10EEEE`), 3-layer `z-index` ordering, and High-DPI scaling directly through GTK4 memory textures.
- **OSC 22 Mouse Pointer Shapes:** Implements Kitty's `OSC 22` pointer shape protocol (`=`, `>` push, `<` pop, `?` capability/`__current__` queries, 30 CSS names + legacy X11 aliases, and primary/`ALT_SCREEN` stack isolation) with $O(1)$ cursor deduplication.
- **GSK Rendering, Viewport Grid Node & Two-Generation Row `RenderNode` Caching:** `TerminalWidget` caches both a full-viewport static cell-grid `gsk::RenderNode` (`cached_grid_node`, making cursor blinks, selection drags, and link hover underlines $O(1)$ with zero cell hashing) and a two-generation bounded per-row `gsk::RenderNode` cache (`row_node_cache` + `row_node_cache_prev`, 256 entries each, hashed via inline `FxHasher` with no full-cache wipe spikes on scroll). Caches invalidate only when row cells change or on global epoch changes (`RowCacheEpochKey`: font, scale, palette, `OSC 4/10/11/12` dynamic colors, dimming). Custom GSK geometry (`gsk::PathBuilder` + `gsk::Stroke`) renders distinct single, double, undercurl, dotted, and dashed underlines with SGR 58/59 underline colors, while the cursor overlay honors `DECTCEM` (`?25l`/`?25h`), `DECSCUSR` (`CSI Ps SP q`), `OSC 12` cursor color, reverse-video text legibility under solid block cursors, and a hollow block outline when unfocused.
- **Keyboard Protocols & Selection Shortcuts:** Supports `Ctrl+Shift+A` (Select All), `Ctrl+Shift+C`/`Ctrl+Insert` (Copy), `Ctrl+Shift+V`/`Shift+Insert` (Paste), `Ctrl+Shift+Space` (**Vi / Copy Mode** via `engine/vi_actions.rs` + `terminal/vi_controller.rs`: full Alacritty-parity `ViModeCursor` grid navigation with count prefixes `10j`/`5w`/`3G`, word/semantic/bracket/paragraph motions, `f`/`F`/`t`/`T` + `;`/`,` inline char find, `zz`/`zt`/`zb` viewport alignment, `v`/`V`/`Ctrl+v`/`o` visual selections, `y`/`yy`/`Y` yank, `[[`/`]]` OSC 133 prompt jumps, `/`/`?`/`n`/`N`/`*`/`#` search integration, `Enter`/`gx` link open, `a` Ask Boxxy-Claw extraction, and XKB non-Latin layout fallback), and `Shift+Arrow`/`Shift+Home`/`Shift+End` keyboard selection adjustment (`SelectionAdjust`) whenever a selection is active. Also supports legacy xterm/VT100 key encodings (including `Shift+Tab` via `ISO_Left_Tab`, `Alt+Backspace`, `Ctrl+Backspace`, `Alt+Return`, modified `F1`–`F12`, non-alpha C0 control combinations, and `DECBKM` backarrow mode `67`), `xterm` `modifyOtherKeys` (`CSI > 4 ; Pv m` and `CSI ? 4 m` query), and the full Kitty Keyboard Protocol (`CSI u` via `translate_key_event` supporting `DISAMBIGUATE_ESC_CODES`, `REPORT_EVENT_TYPES` press/repeat/release, `REPORT_ALTERNATE_KEYS` base:shifted codepoints, `REPORT_ALL_KEYS_AS_ESC` including standalone modifier keys, `REPORT_ASSOCIATED_TEXT`, and `Super`/`Meta` modifier bits).
- **Focus, Visibility, Alternate Scroll, Color Scheme, `DECSTR`, `XTGETTCAP`, `DECSET 2048` & `OSC 3008`:** Emits `\x1b[I` / `\x1b[O` on widget focus transitions when `TermMode::FOCUS_IN_OUT` (DECSET `1004`) is active, supports `DECSET 2033` (`TermMode::VISIBILITY_REPORTS`) + `CSI ? 998 n` surface visibility reports (`\x1b[?999;1n` when mapped/visible, `\x1b[?999;2n` when unmapped/hidden or Wayland-suspended), translates mouse wheel ticks on the alternate screen into `Up`/`Down` cursor keys when `TermMode::ALTERNATE_SCROLL` (DECSET `1007`) is active without `MOUSE_MODE`, and supports `DECSET 2031` (`TermMode::COLOR_SCHEME_UPDATES`) + `CSI ? 996 n` dark/light mode queries (`\x1b[?997;1n` for dark, `\x1b[?997;2n` for light) with live notifications on theme change. Supports soft terminal reset (`DECSTR`, `CSI ! p`), extended cursor position reports (`DECXCPR`, `CSI ? 6 n`), screen character size reports (`CSI 19 t`), responds to `XTGETTCAP` (`DCS + q <hex> ST`) in-band capability queries (`TN`, `RGB`, `Tc`, `Smulx`, `Setulc`, `Ss`, `Se`, `Ms`, `Sync`), emits `DECSET 2048` (`\x1b[48;rows;cols;h;wt`) in-band resize notifications, and parses `OSC 3008` (`systemd` v258+ / `sudo`) hierarchical process context metadata.
- **Zero-Paint Idle Hover & Mouse Autohide:** Idle pointer motion over the terminal only queues a redraw when the hovered OSC 8 hyperlink or `Ctrl+hover` regex match span actually changes, and regex row matching (`match_row_cells`, with wide-character and combining-mark byte-to-column mapping) only runs when `Control` is held. `set_mouse_autohide(true)` hides the pointer while typing and restores it on pointer motion; `set_scroll_on_keystroke` and `set_scroll_on_output` control automatic viewport scrolling.
- **Headless Conformance Harness (`terminal/headless.rs`):** Provides `HeadlessTerminal` for deterministic chunk-boundary, query-response, and grid regression testing without a GTK display.
- **Mouse Ownership & Passive TUI Selection:** The internal `click_gesture` always calls `gesture.set_state(Claimed)` to prevent click events from bubbling to parent widgets. Ownership is decided by `MOUSE_MODE` only (not `is_alt_screen`) — apps must explicitly enable mouse reporting to receive clicks, and cell motion events (`1002` / `1003`) are deduplicated by `(col, row)`. When a user drags (or multi-clicks) with the left mouse button in `MOUSE_MODE` without holding `Shift`, `TerminalWidget` forwards mouse reports to the TUI app while recording the `(col, row)` drag endpoints (`tui_drag_start` / `tui_drag_end`) and tracking any OSC 52 `ClipboardStore` payload (`last_osc52_text`). On context-menu open (`has_selection()`) or copy (`copy_clipboard()`), `RenderState::extract_tui_selection` extracts only the TUI-highlighted cells on demand (excluding line-number gutters or adjacent split panes, and falling back to the plain cell range) so `Shift+Right-Click` → `Copy` and `Ctrl+Shift+C` work seamlessly inside TUI apps like `opencode` and `msedit` with zero runtime overhead during mouse events.
