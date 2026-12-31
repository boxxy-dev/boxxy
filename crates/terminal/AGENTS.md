# `boxxy-terminal` Agents & Architecture

## Responsibilities
Manages the multi-pane terminal environment on Rune: recursive binary `SplitTree` layouts, per-pane PTY & detached-shell lifecycle, $O(1)$ `zbus` D-Bus signal routing (`AgentManager`), lazy auxiliary UI state (`SearchBar`, `AppMenu`, OSC 8 media preview, passive Claw/Error badge), pass-through OSD pills (`Cols × Rows`, Vi mode, `OSC 9;4` progress), and 4-way pane drag-and-drop re-splitting.

## Module Layout
- **`src/lib.rs`**: Crate root, `TERMINAL_EVENT_BUS`, `AGENT_MANAGER`, `register_agent_ensure_hook` (starts the daemon; runs again on the next call if it fails), `get_agent` / `try_get_agent` (reports a missing daemon instead of panicking), and `get_host_shell`.
- **`src/events.rs`**: `TerminalInit`, `TerminalEvent`, `TerminalEventKind`, `TerminalProposal`, `PaneInit`, and `PaneOutput`.
- **`src/agent_manager/`**:
  - `signal_router.rs`: Lock-free-await `SignalRouter<K, V>`, RAII `SubscriptionGuard`, and lossless `PendingCaptureGuard<K, V>` for claim/reattach events.
  - `supervisor.rs`: `supervise`, the one reconnect loop of all signals: reads a stream, and after it ends waits, catches up on missed state and subscribes again until the connection closes.
  - `connection.rs`: `AgentConnection` (single process-wide session-bus signal streams, including one daemon-loss watch behind `daemon_lost()`). A new signal is one more `watch_*` function there.
  - `mod.rs`: `AgentManager` and `DbusClawEnvironment`.
  - `tests.rs`: Deterministic async unit tests for `SignalRouter`, `PendingCaptureGuard`, and `supervise`.
- **`src/search_bar.rs`**: Lazy `SearchBarState` and neo-brutalist Rune `search_bar_view` overlay (literal/regex/whole-word/match-case toggles, alt-screen 2-char passive guard, Vi `/` & `?` mode).
- **`src/preview.rs`**: Zero-alloc `classify_media_uri`, `MediaKind`, `MediaPreviewState`, OSC 8 hover/click preview card (`media_preview_card`, pictures through `boxxy_viewer::media::lookup`, no larger than `PaneState::preview_max`), `normalize_file_uri`, and `:line:col`-aware `resolve_local_path`.
- **`src/app_menu.rs`**: Lazy right-click `AppMenuContext`, `AppMenuAction`, `AppMenuState`, `AppMenuSurface` (terminal, Claw drawer or sidebar, which decides the items), and `app_menu_view`, which the window mounts at its root so no pane clips it. Over the terminal it opens when the right button goes down, not on release. It opens and closes without a transition, stays whole inside the window, and any click outside only closes it (`Copy`/`Copy Link`/`Copy Path`, `Paste`/`Select All`/`Reset`, 4 split icon controls, conditional chromeless `Open Sidebar` / `Close Sidebar` + `Tabs Overview`, `Open in Files`, `Command Palette`, `Preferences`).
- **`src/pane/`**:
  - `mod.rs`: `PaneState`, lazy `Option<Box<PaneAuxUi>>`, `PassiveClawBadge`, `OsdState` (`Resize`, `Vi`, `Osc9;4` progress), `DECSET 1004 / 2031 / 2033` lifecycle reports, `PaneDragPayload`, and `PaneAction`.
  - `vi.rs`: End-to-end Vi / Copy Mode (`Ctrl+Shift+Space`) orchestration, `.vi-mode-osd` transitions, `/` & `?` search handoff, `*`/`#` word search, `Enter`/`gx` URL/path opener, and `a` Ask Boxxy-Claw extraction.
  - `claw/`: The pane's Claw conversation. Nothing here does I/O on the UI thread; functions change `PaneState` and return `ClawEffect`s, which `boxxy-app` runs after releasing the window.
    - `session.rs`: `ClawSession` (`None → Claiming → Active → Evicted`), submit, failure and daemon loss. Prompts sent while claiming are held in order; unanswered ones return to the composer. Each open has an `attempt` number, and events from any other attempt are ignored.
    - `reduce.rs`: `reduce(pane, event)`. The match is exhaustive on purpose: never add a `_ =>` arm.
    - `slash.rs`: What each `/` command does (an exhaustive match), `command_context`, `refresh_completions`, `resume_claw_session` for conversations picked in the sidebar, and `take_over_claw_session` / `start_claw_with` for those asked for outside the terminal. Also `offer_folder` for a resumed conversation that was elsewhere.
    - `btw.rs`: Side questions (`/btw`): opening the session they need, sending, cancelling, and failing them when the session is lost. They never touch the turn, the queue or the timeline.
    - `vibe_trust.rs`: Turns Vibe Mode on, asking first in a folder that is not trusted.
    - `always_allow.rs`: "Always allow" and "Trust this folder": saves the rule or folder (`ClawEffect::AllowCommand`, `TrustVibeFolder`) before the answer goes out, and works both out again when the user edits the command. It uses `boxxy-claw`'s `offer_for_command`, so both sides agree.
    - `actions.rs`: Drawer buttons, proposal replies, and conversation row actions.
    - `picker.rs`: `PickerSources` and `refresh_claw_picker`, which build the character cards while the picker shows. `show_recent_conversations` adds the last conversations and selects their character.
    - `profile.rs`: The user's name and colour in the conversation.
    - `daemon.rs`: `open_session`, the ordered `run_outbox`, `announce_settings_changed` (API keys, then the settings), and `Outgoing`. Runs on Tokio only.
  - `clipboard.rs`: `OSC 52` `ClipboardStore` & `ClipboardLoad` (with Wayland `osc52_clipboard_fallback` & `wl-copy` race guard), `PRIMARY` & clipboard paste, OS file / `text/uri-list` DnD, `Ctrl+Click` link/path opener, and `ImagePreviewTrigger` (`Shift+Click` / `Hover`).
  - `shaders.rs`: `PaneShaderState` live Stage 1 (`Background` / `Cursor`) & Stage 2 (`FullContent`) `PaneShaderSlot` telemetry (`current`/`previous_cursor_rect`, `iTimeCursorChange`, `iTimeKeyPress`, `iTimeFocus`, `iCommand`, `iProgress`, `iScroll`, 256-color `OSC 4` `iPalette`, and 5-gate 0 Hz settle). A pane has one screen and one cursor shader (`ActiveShader`); the shader's own metadata decides between Stage 1 and 2.
  - `spawn.rs`: `pane_env` (Boxxy's environment plus `TERM` and friends; the agent sets none of them), async PTY spawn (`OwnedFd::try_clone` with `F_DUPFD_CLOEXEC`), detached-shell reattachment, and exit & foreground-process watchers. The pane id goes to the daemon as the session's owner; the layout tag set after it (`TabTerminalState::layout_tag`, always with `::`) only groups the panes of a tab. `pane_argv` picks what runs: the command given for the pane (a single string goes through the shell), then the custom command of the settings, then the shell.
  - `command.rs`: `RunningCommand`, the command in front of the shell (from `OSC 133;C` or the agent's foreground reports), and the title that goes away with its program.
  - `workspace.rs`: tells the daemon the folder, program and finished commands of panes without an agent, through one queue so that reports stay in order.
  - `close.rs`: `PaneState::close` lets go of the shell and the conversation, and `ClosedPane::settle` tells the daemon to keep them in the background or end them. A pane dropped without it leaves its shell running until the app exits.
  - `drag.rs`: Moving a pane by hand: the top hover drag lane + centered 3-dots handle (`PaneMoveHandleMode`; shows near the top edge via `PaneState::hover_drag_lane`, stays while it is held, and carries a `PaneDragPayload` through Rune's app drag), the live thumbnail of the terminal under the pointer (`PanePreview`), and the drop zone, a faint tint of the text color over half of the target pane, without border or label.
  - `view.rs`: `terminal_pane_view_with_tx` composing `TerminalView`, Stage 1/2 `El::effect` shader layers, non-destructive `DropFeedback::copy()` file/text drop targets, passive top-right Claw badge or failed-command notice (while the drawer is closed and no full-screen program runs), pass-through (`hit_test: false`) OSD pills, lazy `TerminalOverlay` / `SearchBar` / OSC 8 preview card, and the shade over inactive panes (the active pane has no border). `keyboard_elsewhere` keeps the cursor hollow while something over the panes has the keyboard.
- **`src/split_tree/`**:
  - `mod.rs`: Pure-Rust recursive binary `SplitTree` (`SplitNode::Leaf` / `SplitNode::Split`), `Direction`, `SplitOrientation`, normalized `PaneRect` geometry, draggable divider ratio updates, directional neighbor focus & swap, maximize/unmaximize, and pane detach/reparenting.
  - `preview.rs`: `tab_preview_view`, a tab scaled down with nothing to press, for the Tabs Overview.
  - `view.rs`: `TabTerminalState` and `tab_terminal_view` rendering the seamless tab-wide background image underlay, recursive `SplitTree` with dividers (a faint `1pt` line inside a wider invisible strip that takes the pointer; drag resizes, Escape restores, double-click evens out; `TabAction::DividerDrag` carries the absolute ratio), maximized pane mode, and 4-way drag-and-drop drop-zone preview. The tab's root uses `Transition::none()` and `mount_whole()`: with Rune's default fades, switching tabs crossfades two terminals and flashes.
- **`src/tests.rs`**: Unit and `App::headless_runtime` scripted tests covering 4-way splitting, divider drag resize, pane maximize, search bar overlay, and 4-way drag-and-drop drop-zone preview.

## Mandatory Rune Invariants
1. **Failed Commands:** Only the engine decides whether a failed command is worth a notice (`LazyErrorIndicator`). It costs no tokens until `diagnose_lazy_error`.
2. **Lazy Auxiliary UI Allocation:** Fresh shell panes hold `aux: Option<Box<PaneAuxUi>> = None`, allocating zero search bar, context menu, media preview, or Claw drawer state until first activation.
3. **Pass-Through OSDs:** Resize dimensions, Vi mode pill, `OSC 9;4` progress bar, and the passive corner Claw badge carry `.hit_test(false)` so they never intercept pointer clicks or drag selection on the terminal grid.
4. **0 Hz Idle & Zero Disk I/O in `view`:** `view` is pure and allocation-light; PTY I/O, D-Bus RPCs, and image decodes execute strictly on Tokio / worker threads.
5. **Shared Text Styles:** Pane overlays use `boxxy_themes::type_scale` styles, not hardcoded sizes. The terminal grid itself is sized in points by `TerminalFontConfig`.
