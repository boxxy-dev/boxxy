# Claw Widget Crate (`boxxy-claw-widget`)

## Responsibility
The reusable Claw drawer UI. Owns every widget the user sees when interacting with an agent in a pane: the slide-down overlay drawer, the floating `ClawIndicator` badge, the merged input bar (formerly the standalone `boxxy-msgbar` crate), the neutral `Proposal` enum, and the event-dispatch loop that turns a `ClawEngineEvent` stream into widget mutations.

The crate is **surface-agnostic**. It talks to its host — the thing that owns the PTY / scrollback / focus target / agent channel — exclusively through the `ClawHost` trait. Today the terminal pane is the only implementor (`boxxy_terminal::PaneClawHost`), but any future surface (a standalone chat window, a mobile shell, a remote-session viewer) can drive the same UI by implementing the trait.

## Architecture

```
boxxy_claw_widget/
├── overlay.rs          drawer UI (TerminalOverlay) — loaded from
│                       /dev/boxxy/BoxxyTerminal/ui/claw_overlay.ui
├── btw_dialog.rs       ephemeral /btw button + AdwDialog (claw_btw_dialog.ui)
├── zoom.rs             display-wide overlay font-size zoom CSS provider
├── character_picker.rs centered empty-state character banner cards (model + thinking pills) + left-aligned Models Selection • Open Characters • Boxxy Store links
├── claw_indicator.rs   floating status pill / badge (ClawIndicator)
├── msgbar/             merged input bar (formerly a crate)
│   ├── mod.rs          MsgBarComponent constructor + status / update_ui + TextTag highlighting
│   ├── attachment/     cursor-anchored [Image N] / [File N] / [Snippet N] tokens, stash sync & bounded ingest
│   ├── autocomplete.rs @file / :character / /debate / /drama / /resume completion providers
│   ├── file_index.rs   async ignore::WalkBuilder file indexer + frizbee fuzzy matcher + frecency
│   └── history.rs      lazy-loaded MsgHistory backed by boxxy-db
├── dispatch.rs         spawn_dispatch(rx, host, overlay, …) event loop
├── claw_host.rs        ClawHost trait — the decoupling boundary
├── proposal.rs         Proposal enum (UI shape)
└── lib.rs              re-exports the public surface
```

### The `ClawHost` trait (`claw_host.rs`)
The single boundary between widget code and surface-specific code. Core methods include `host_id`, `inject_line`, `execute_script`, `snapshot` (async), `grab_focus`, `set_focusable`, `is_busy`, `working_dir`, `send_claw`, `focus_sidebar`, `open_model_selection`, `cd`, `notify`, `forward_event`, and `request_character`. The trait is `!Send` / `!Sync` — GTK widgets are single-threaded and every call happens on the main thread; a `Send` bound would be a lie and would force `Arc<Mutex<…>>` ceremony in impls.

### The drawer (`overlay.rs`)
Defines `TerminalOverlay` and `OverlayMode { Claw, Bookmark }`. Constructed via `TerminalOverlay::new(indicator, msg_bar, host, pending_character)`. The `.ui` file wires most of the layout; Rust code attaches `ClawIndicator::widget()` into `indicator_slot`, appends `msg_bar.widget` into `msgbar_slot`, and stitches up button handlers (each one is two lines of `host.xyz()`).

`TerminalOverlay::sync_action_state()` is the single source of truth for the bottom action row (`file_action_box`, `action_box`, `ok_btn`, `accept_btn`, `reject_btn`, `indicator_slot`, `tips_cycle`, and `msg_bar.set_input_sensitive`):
- `OverlayState::Idle` — `ok_btn` visible, `indicator_slot` hidden, input sensitive.
- `OverlayState::Thinking` — `indicator_slot` visible (spinner pill + Cancel `×`), `ok_btn` and proposal buttons hidden, input remains enabled and focused (`"… (Enter to queue · Esc Esc to interrupt)"`) so follow-up messages enqueue as inline `Queued · Edit · Cancel` User rows at the tail of the virtualized conversation list (with parked `Paused · Send · Edit · Cancel` controls on manual turn interrupt or error, graduating in-place when their turn starts).
- `btw_slot` (`BTW` / `BTW…` / `● BTW Ready`) — visible across all active session states (`Thinking`, `Action`, `Pending`, and `Idle` once a conversation has started; hidden only on the empty `CharacterPicker` screen and in `Bookmark` preview mode), allowing 1-click side questions both while a turn is running and while inspecting pending file/command proposals without steering/cancelling them.
- `OverlayState::Pending` — `ok_btn` visible + pending tips, `indicator_slot` hidden, input sensitive.
- `OverlayState::Action(Proposal)` — only the proposal's approval/reject buttons visible, `ok_btn` and `indicator_slot` hidden, input sensitive so the user can steer the proposal by typing a follow-up instruction.

- `show_chat_only(agent_name)` — opens the drawer in an empty-proposal state (used when the agent starts thinking before producing output).
- `show_input_only(agent_name)` — the `Ctrl+/` entry point. Reveals the drawer if closed; focuses the input if sensitive; never hides or clobbers an active `Thinking` or `Action` state. The Okay/Reject/Accept buttons are the explicit dismiss paths — silent hiding would strand the user when the agent is waiting for a message.
- `enter_waiting_state()` — collapses proposal controls and transitions immediately to `OverlayState::Thinking` so the drawer reads as "thinking…" the moment the user submits a reply or approves an in-turn tool proposal.
- `reset_for_exit()` — sets `pending_exit_reset` and initiates the 220 ms crossfade hide first while keeping the conversation view intact so `CharacterPicker` never flashes during fade-out, wiping session state once `child-revealed` settles to `false` (or immediately on early reopen).
- **Split-safe click-to-focus (`handle_pane_click_release`)**: a single pane-level click release hook inspects `root.focus()` after native GTK4 click dispatch — if focus did not land inside `revealer` (or landed on a selectable `GtkLabel` with no active selection), it focuses `msg_bar.entry` when sensitive or `indicator.grab_cancel_focus()` / `main_drawer` while `Thinking`, preserving native caret placement, popovers, and drag/double-click text selections. Programmatic background hides/updates check `pane_owns_focus()` so inactive split panes never steal focus.

The character selector (`character_picker.rs`) renders centered wide `16:9` banner cards (`PortraitBanner` `256×144` `ConstantSize` wrapper around `GtkPicture` + `AdwWrapBox`, displaying `portrait.webp`/`.png` artwork or a character-tinted circular avatar stage when no portrait is present, alongside resolved model and thinking level pills), a deterministic zero-token character greeting quote (`greetings` from `CHARACTER.toml`), and a left-aligned `"Models Selection • Open Characters"` links row (wired to `ClawHost::open_model_selection` and `win.open-preferences-page` with `"characters"`) when no session or history is active yet. It reads coherently from `load_coherent_registry()` and live-refreshes via `RegistrySnapshot` push signals and `SETTINGS_EVENT_BUS` updates without polling, updating selection state in-place on click.

### History list + sticky-bottom auto-scroll
The drawer's scrollable history is a `gtk::ListView` over a `gio::ListStore` (`history_store`, synced from `full_history_store` via a `clear_offset` tail slice so temporary `/clear` preserves session history). Virtualization means `adj.upper()` grows asynchronously as rows realize and Markdown/diff blocks measure.

To keep streaming pinned to the true bottom without stealing focus across split panes: `arm_sticky_scroll` maintains a single cancellable 1200 ms `SourceId` on `items_changed` and `scroll_to_latest()`, snapping `adj.set_value(new_upper - page_size)` on `notify::upper` while sticky, and immediately cancelling sticky mode if the user scrolls upward manually.

### The merged msgbar (`msgbar/`)
Formerly the `boxxy-msgbar` crate — folded in during phase 2. The `MsgBarComponent` is a full-width horizontal input bar with the `+` options/attachment popover on the left, an auto-wrapping `gtk::TextView` (`Enter` submits, `Shift+Enter` inserts a newline), and trailing Sleep/Vibe status icons on the right.

- **Embedded flag**: `msg_bar.set_embedded(true)` suppresses self-hide and terminal focus handoff on Enter / Escape so the drawer owns visibility and proposal Escape resolution (`OverlayState::Action` rejects active proposals on `Escape`).
- **Attachments (`msgbar/attachment/{mod,tokens,ingest}.rs`)**: `AttachmentManager` handles the native multi-file chooser (`Add photos & files`), Ctrl+V clipboard pastes (textures, `file://` / shell-escaped / multi-line image paths, and multi-line or `> 100`-char text collapses), and file drops off the GTK main thread (validating `<= 10 MiB` per file, `<= 20 MiB` total and `<= 16` attachments per message, `PNG/JPEG/WebP/GIF` magic bytes, UTF-8/binary guards, and generation-guarded cancellation across local files and Flatpak portal streams, surfacing errors via `ClawHost::notify`). Attachments live directly inside the `GtkTextView` as `gtk::TextTag`-highlighted inline tokens (`[Image N · filename]`, `[Image N]`, `[File N · filename]`, `[Pasted ~N lines]`, reusing existing tokens on duplicate pastes) with hover preview tooltips, atomic `Backspace` / `Delete` / `Left` / `Right` key handling, Undo / Cut-Paste stash recovery, and no redundant chip row above the bar. `build_payload(base_text)` returns `AttachmentPayload { text, images, image_meta }` ordered by inline reading position.
- **Autocomplete**: six providers sorted by trigger-length descending — `FileCompletionProvider` (`@file`, backed by `file_index.rs` using `Arc<[WorkspaceEntry]>` bounded root caches, `ignore 0.4.35`, `frizbee 0.13.0` SIMD Smith-Waterman fuzzy matching, merged `BLACKLIST.md` rules, frecency boosting, `#L1-L2` / `:L1-L2` line-range preservation, and directory drilling), `AgentCompletionProvider` (`:character`), `DebateCompletionProvider` (`/debate `), `DramaCompletionProvider` (`/drama `), `CommandCompletionProvider` (`/resume`, `/vibe`, etc.), and `ResumeCompletionProvider` (lists recent sessions from the DB with LLM-generated titles + relative timestamps + agent colors).
- **History**: `MsgHistory` — lazily loaded from `boxxy-db` on the first up/down key. Capped at 100 entries in memory, dropping image attachments older than the 20 most recent entries so recalled items never contain invalid base64 data.

### The `ClawIndicator` (`claw_indicator.rs`)
Two surfaces:
1. **Floating top-right terminal overlay (`badge()`)**: constructed immediately on `ClawIndicator::new()` (~11 lightweight widgets, `0` `gtk::Svg` allocations). Hosts both the passive character badge (pass-through `can_target: false`) and the interactive `alert_revealer` pill (`"Error Detected · Diagnose"` / `"Diagnosis Ready · View"`, temporarily enabling `can_target: true` only while an alert is visible over a closed drawer).
2. **In-drawer thinking pill (`widget()`, lazy `DrawerPill`)**: constructed lazily on the first `widget()` or `show_thinking()` call (`is_drawer_pill_mounted()`) and embedded inside `indicator_slot` in the drawer's bottom action row, loading `boxxy-spinner.gpa` (`gtk::Svg`, paused automatically when unmapped, hidden, or Wayland-suspended), real-time tool names, and the Cancel (`×`) button.

Badge and spinner colors use `boxxy_claw_ui`'s shared `DynamicColorRegistry` (`is_safe_hex_color`-validated classes) so tool calls never reload display-wide `GtkCssProvider`s.

### The dispatch loop (`dispatch.rs`)
`spawn_dispatch(rx, host, overlay, indicator, msg_bar, id, session_status, is_pinned, is_web_search, is_vibe, agent_name, session_usage, pending_tasks)` — a single `while let Ok(event) = rx.recv().await` that matches every `ClawEngineEvent` variant. Each branch either mutates widget UI, appends overlay-visible rows to the overlay's full-session backing store (which syncs to the visible `history_store`), or delegates to the host. Resuming a session restores the full conversation history. Every event, including ones with no widget reaction (`RequestSpawnAgent`, `InjectKeystrokes`), is forwarded via `host.forward_event(event)` at the tail so non-UI consumers (tab badges, swarm router) see the full stream.

**User-typed error handling.** On `LazyErrorIndicator`, dispatch calls `indicator.show_lazy_error()` — a small red `"Error Detected · Diagnose"` pill appears on `indicator.badge()` at the top-right corner of the terminal pane while the drawer remains closed. **No drawer opens, no LLM call.** Clicking `"Diagnose"` dismisses the alert pill and fires `on_lazy_click` → the pane sends `ClawMessage::RequestLazyDiagnosis` → engine drains its stashed prompt and runs the diagnosis pipeline → next `DiagnosisComplete` opens the drawer normally.

### The neutral `Proposal` enum (`proposal.rs`)
UI-shaped, host-agnostic variants: `None`, `Command`, `Bookmark`, `FileWrite`, `FileDelete`, `KillProcess`, `BackgroundCommand`, `GetClipboard`, `SetClipboard`. The terminal's own `TerminalProposal` converts via `.into()` at the call-site boundary in `pane/claw.rs` (the `From` impl lives in `crates/terminal/src/claw_proposal.rs` because `TerminalProposal` is local to that crate — orphan rule).

## Dependencies

```
boxxy-claw-widget
├── async-channel, parking_lot, frizbee, ignore, home
├── chrono, serde, serde_json, uuid
├── glib, gtk4, libadwaita
├── log, tokio
├── boxxy-sys-utils        (Tokio runtime & config dir)
├── boxxy-claw-protocol    (DTOs: ClawMessage, ClawEngineEvent, AgentStatus, CHARACTER_CACHE)
├── boxxy-claw-ui          (virtualized message list, shared character CSS & avatar caches)
├── boxxy-core-widgets     (AutocompleteController + CompletionProvider trait)
├── boxxy-db               (MsgHistory & ResumeCompletionProvider persistence)
├── boxxy-preferences      (read settings: enable_tips, overlay_font_scale, …)
├── boxxy-themes           (active mention token colors)
└── boxxy-viewer           (StructuredViewer for diagnosis rendering)
```

Verified via `cargo tree -p boxxy-claw-widget`: **no** `boxxy-claw`, **no** `boxxy-vte`, **no** `boxxy-agent`, **no** `boxxy-terminal` back-edges. The dep graph is acyclic and free of reasoning-engine SDKs.
