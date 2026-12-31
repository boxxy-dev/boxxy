# `boxxy-keybindings` Agents & Architecture

## Responsibilities
Pure-Rust, zero-UI-dependency keyboard shortcut registry, custom `keybindings.toml` persistence, conflict and override diagnostics, and focus-scoped key dispatch for Rune (`App::on_key_capture` / `El::key_layer`).

## Architecture & Modules

- **`src/action.rs` (`ShortcutId`, `ShortcutCategory`, `ActionScope`, `TerminalInputMode`):**
  - Defines all 55 user-bindable actions across `General`, `Terminal`, `Split Panes`, and `Tabs` (including `Boxxy Store` via `win.boxxy-store`, `Toggle Header Bar` via `win.toggle-headerbar`, `Ctrl+Shift+G` for `Tab Overview`, `Ctrl+Shift+Space` for `Toggle Vi Mode`, `Alt+1`..`Alt+0` tab switching, `Ctrl+Shift+H` for `Conversation History`, and `Ctrl+Shift+B` for `Ask Side Question (/btw)`).
  - Declares explicit `ActionScope` tiers (`GlobalWindow` -> `PaneOrOverlay` -> `TerminalFocused`) so terminal-specific shortcuts (`Copy`, `Paste`, `Select All`, `PrevPrompt`, `NextPrompt`) never hijack text editing inside `MsgBar` or `Preferences` entries even when customized.
  - Uses `TerminalInputMode` (`Normal`, `Search`, `ViNormal`, `ViVisual`) in `controller.rs` so unmodified keys and Vi's single-Ctrl chords (`Ctrl+d/u/f/b/v/e/y/c`) pass cleanly to `TerminalView`'s Vi controller while `ToggleViMode` and global/pane shortcuts remain active.
- **`src/defaults.rs` (`ACTION_SPECS`, `spec_for`):**
  - Canonical static catalog of titles, `win.*` action targets, default chords, search keywords, and automatic numpad/layout fallback aliases (`KP_Add`, `equal`, `KP_Subtract`, `KP_0`, `Ctrl+Insert`).
- **`src/trigger.rs` (`Chord`, `KeyCode`, `Modifiers`):**
  - 100% pure-Rust parser and formatter with zero GTK/GDK dependencies (safe in `boxxy-cli`, headless tests, and `spawn_blocking`).
  - Accepts both human-readable strings (`"Ctrl+Shift+V"`, `"Ctrl+/"`, `"Ctrl++"`, `"performable:Ctrl+C"`) and legacy GTK accelerator strings (`"<Control><Shift>v"`, `"<Ctrl>slash"`) for 100% existing `keybindings.toml` compatibility.
  - Supports Ghostty-style `performable:` conditional pass-through (only consuming the key event when `ShortcutDispatchHost::can_perform` is `true`, enabling Smart Copy on `performable:Ctrl+C`).
- **`src/conflicts.rs` (`analyze_diagnostics`, `ChordStatus`, `OutgoingOverride`, `reserved_reason`):**
  - Deterministic override and conflict analyzer computing both action-vs-action shadowing (such as `Swap Up` `Ctrl+Shift+Up` overriding `Jump to Previous Command Block` while `Ctrl+Shift+PageUp` remains active) and terminal built-in signal shadows (`SIGINT` `^C`, `EOF` `^D`, bare `F1`–`F12` TUI keys, scrollback/selection keys).
  - `reserved_reason` says why keys cannot be a shortcut (typing, scrolling and selecting without Ctrl, Alt or Super). `terminal_builtin_label` and `is_usually_taken_by_desktop` only warn.
  - A chord that an action lists always beats another action's hidden alias (`implicit_aliases`).
- **`src/store.rs` (`keybindings.toml`):**
  - Sparse override persistence in `<config_dir>/keybindings.toml` (only customized or `"none"` unbound entries are written so untouched actions automatically track future defaults).
  - Atomic `0600` `.tmp` + `sync_data` + `rename` writes, mtime/size stamp hot-reloading, non-destructive syntax warning reporting, and one-time migration of legacy `settings.claw_msgbar_shortcut`.
- **`src/controller.rs` (`FocusContext`, `ShortcutDispatchHost`, `is_binding_eligible`, `resolve_shortcut`):**
  - Pure-Rust focus-scoped shortcut matcher consumed by Rune's `App::on_key_capture` / window key handler, reading the lock-free `KEYBINDINGS` `ArcSwap` directly on each key press with zero rebuilds.
- **`src/lib.rs` (`KEYBINDINGS`, `KEYBINDINGS_EVENT_BUS`):**
  - Lock-free `ArcSwap<CompiledKeymap>` paired with `KEYBINDINGS_EVENT_BUS` for live UI synchronization in `Preferences` and `CommandPalette`.
