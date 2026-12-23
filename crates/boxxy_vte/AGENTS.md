# `boxxy-vte` Agents & Architecture

## Responsibilities
Pure-Rust, lock-free, async-first ANSI/Kitty terminal emulator engine and (Step 13–14) native Rune GPU `TerminalView` surface with zero GTK/Pango/GObject dependencies.

## Architecture & Modules
- **`src/engine/`**: Lock-free async ANSI/VT/Kitty terminal state machine:
  - `event_loop.rs`: Tokio `AsyncFd` PTY I/O loop publishing `ArcSwap<RenderState>` snapshots with `RenderPriority::{Immediate, Coalesced}` (8ms visible / 250ms hidden) and `spare_render_state` zero-alloc `Vec<Cell>` reuse.
  - `term/`: `Term<T>`, `RenderState`, `TermMode`, `Cell` (24 B), `DECSET 2027` grapheme clustering, `memchr` SIMD + `regex-automata` search, OSC 7/8/9/9;4/22/52/99/133/777/3008, `XTGETTCAP`, `DECSET 2048`.
  - `grid/`: Bidirectional reflowing scrollback/viewport ring buffer. `prompt.rs` keeps the live shell prompt out of reflow: rows remember where a prompt starts (`OSC 133;A`, or `133;P;k=s` for `PS2`), and a width change cuts or pads the prompt's rows instead of wrapping them.
  - `kitty/`: Kitty Graphics Protocol (`_G`) parser, LRU image store, `f=8`/`f=16` palette-indexed images, `U=1` Unicode virtual placeholders, and `ALT_SCREEN` placement isolation.
  - `tty/`: Unix PTY creation & `EventedPty` traits.
  - `vi_mode.rs` / `vi_actions.rs`: Alacritty-parity Vi cursor motions and actions.
- **`src/terminal/`**: Pure-Rust terminal backend, conformance harness, and UI-agnostic controllers:
  - `backend.rs`: `TerminalBackend`, `ProxyAgentPty`, `RuneEventProxy`, `RuneWaker` (wakes Rune's `poll` loop only when visible), and `encode_paste_bytes`.
  - `headless.rs`: Deterministic `HeadlessTerminal` conformance harness.
  - `kitty_layout.rs`: 3-layer `z`-index Kitty placement resolution, `U+10EEEE` virtual placeholder bounds, and 2D cell-slice coalescing.
  - `matcher.rs`: `MatchRule`, `builtin_match_regexes`, and `match_row_cells` (wide-char & combining-mark accurate).
  - `vi_controller.rs`: Pure-Rust `ViController` modal key interpreter built on `boxxy_keybindings::{KeyCode, Modifiers}`.
- **`src/view/`**: Native Rune GPU `TerminalView` surface:
  - `mod.rs`: `TerminalViewState`, `TerminalViewConfig`, `terminal_view` (single `rune::grid` `El` with `Rc<GridRow>` + `.grid_caret` + `.ime_cursor`, 3-layer Kitty `BelowCellBg` / `BelowText` / `AboveText`, and dynamic selection/search/hover/cursor/IME-preedit overlays).
  - `box_drawing.rs`: Procedural pixel-snapped vector `Shape` renderer for Box Drawing (`U+2500..=U+257F`), Block Elements (`U+2580..=U+259F`), and Powerline caps/separators (`U+E0B0..=U+E0BF`).
  - `metrics.rs`: `TerminalFontMetrics` (`size_pt` points → logical pixels once in `effective_size()` via `PX_PER_PT`, `rune::text` monospace advance, `font_epoch()` + `metrics_stamp()` async font invalidation, legacy Pango string sanitization, `cell_width_scale` tracking, `cell_height_scale` half-leading, and 1/64 device-pixel `snap_grid` / `snap_box_edges` across `1.0×`–`2.0×`).
  - `cache.rs`: Two-generation bounded `RowPaintCache` (`256 × 2` `Rc<GridRow>` rows hashed via `FxHasher`, retaining Rune's `LaidRow` + scroll-invariant `DrawnRow`).
  - `painter.rs`: `TerminalPalette` (`write_resolved_palette` 256-color + `OSC 4` resolver), SGR/OSC color resolution, `Rc<GridRow>` builder (`.byte_order(true)`, analytic SDF `TextDecoration` underlines & strikethrough, OSC 8 `Link`s, pinned wide/fallback `GridCell`s), `show_vte_grid` debug lines, and cursor overlay.
  - `search.rs`: `SearchViewportCache` (dual-path SIMD `memchr::memmem` literal fast-path + cached `regex::Regex` wrapped-line `Flags::WRAPLINE` multiline scanner with `#FF7800` Solar Amber active vs `#F5C211` Yellow passive match highlights).
  - `kitty.rs`: `KittyTextureCache` on Rune `Pixels` with `snap_box_edges` alignment, live `f=8`/`f=16` palette re-coloring, and instant clear on unmap.
  - `input.rs`: Full xterm/VT100, `modifyOtherKeys`, and Kitty Keyboard Protocol (`CSI u`) encoder with non-Latin XKB layout fallback, `PointerInputState` (click/drag/multi-click/block/`Shift+click` selection, 25ms `drag_repeat_after` edge autoscroll, `OSC 133` prompt click-to-move, high-res touchpad & wheel scroll accumulator, SGR/X10 mouse reporting, passive TUI drag tracking, `OSC 22` cursor mapping, `Ctrl+hover` URL and path matching (`set_path_regex` replaces the path rule, URLs always match), mouse autohide).
  - `clipboard.rs`, `vi.rs` & `tests.rs`: Bracketed paste, POSIX shell path & `text/uri-list` DnD formatting, passive TUI copy resolution, Rune `KeyEvent` → `ViController` bridge (with non-Latin XKB fallback & `SwallowedViKey` release guard), and unit + headless `Runtime` tests.

## Invariants
- **Zero GTK/GObject:** No `gtk4`, `gdk`, `glib`, `pango`, or `gsk` dependencies.
- **0 Hz Idle:** Background PTY `Event::Wakeup` notifications and `RuneWaker` invocations are suppressed while `set_visible(false)` is active and flushed immediately on `set_visible(true)`.
- **Lock-Free UI Reads:** UI rendering reads `ArcSwap<RenderState>` without ever locking the PTY task.
- **Live Prompt Is Not Reflowed:** On `SIGWINCH` a shell moves up by the rows it drew its prompt on, so those rows must not change in number. This applies from `OSC 133;A` until `C` or `D`, unless the shell sent `redraw=0`. Everything else on the primary screen reflows. Covered by `terminal/prompt_resize_tests.rs`.
