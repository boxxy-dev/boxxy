# Settings Crate (`boxxy-settings`)

## Responsibility
`Settings` (`settings.json`) and `AppState` (`state.json`): loading, migration, caching, saving and change events. Also Vibe Mode folder checks and the files Boxxy writes on startup. It has no UI, because `boxxy-agent` depends on it. The Preferences dialog is in `boxxy-preferences`.

## Module Layout
All modules are private; import everything as `boxxy_settings::Name`.
- **`src/types.rs`**: `CursorShape`, `ImagePreviewTrigger`, `PaneMoveHandleMode`, `Currency`, `ColorScheme`, `UserProfile`, `PerShaderConfig`, `ProjectPermissions`, and `ModelConfigState`.
- **`src/settings.rs`**: The `Settings` struct, its defaults, `from_json_migrated` (GTK/Adwaita themes, old shader lists), `differs_for_agent`, `is_dir_vibe_trusted`, `may_vibe_in` (also true in `$HOME`, which is never trusted itself), and `allowed_commands` / `allow_command` for `project_permissions` (what the user always allows, by project; same folder checks as Vibe Mode).
- **`src/store.rs`**: `SETTINGS_CACHE`, `SETTINGS_EVENT_BUS`, `Settings::{init, load, reload, update, try_update, preview, save, notify_changed}` (`try_update` reports when the file cannot be written and then changes nothing; `update` only logs it), atomic `.tmp` + `rename` writes, telemetry/broadcast preference sync, and the first-boot marker.
- **`src/model_state.rs`**: What is in effect: API keys (`ENV_API_KEYS`, environment, OAuth) and models (`resolve_character_model`, `resolve_model_state`, the reasons for broken models).
- **`src/web_search.rs`**: `Settings::web_search_engine`, the only place that decides which `WebSearchEngine` a model uses. The agent, the session line and the sidebar all ask it. OpenCode search is for OpenCode models only, because it costs money for each search.
- **`src/app_state.rs`**: `AppState` (window size, sidebar, interface font).
- **`src/vibe.rs`**: `is_home_dir`, `normalize_vibe_dir_path` and `validate_vibe_trusted_dir` (rejecting `/`, system directories, bare `$HOME` and ancestors, sensitive credential directories, and Boxxy's own config directory).
- **`src/seed.rs`**: Files Boxxy writes on startup and after a reset: `BLACKLIST.md`, the bundled skills and the Nautilus extension (`Settings::ensure_claw_skills`, `ensure_blacklist_file`, `Settings::sync_nautilus_extension`). They block on the disk.

## Key Invariants
1. **No UI:** Never depend on Rune or a crate with UI, not even behind a Cargo feature. `crates/boxxy_agent/tests/no_ui.rs` checks it. `Settings` stores ids and values; the UI turns them into colours, a `Kit` or a shader.
2. **Built-in Shaders:** `BUNDLED_SHADER_IDS` repeats the ids of `boxxy-shaders`, which must not be a dependency. A test in `boxxy-preferences` compares the two, so change both together.
3. **One Cache per Process:** `Settings::load()` reads `ArcSwap<Settings>` without locking. `Settings::update(|s| ...)` skips no-op writes, persists atomically via a PID+generation-stamped `.tmp` + `rename`, syncs the `boxxy-telemetry` and `boxxy-broadcast` opt-in state, and broadcasts once on `SETTINGS_EVENT_BUS`. `Settings::preview` changes memory only.
4. **Old Files Keep Loading:** Legacy `settings.json` files carrying `"app_theme_mode": "default_gtk"` or `"app_theme_id": "system-*"` migrate on load to `"boxxy-dark"` / `"boxxy-light"` (with `follow_system_scheme: true` for `"system-follow"` or the `Default` color scheme).
5. **One `install_id` per User:** The first start saves a new `install_id` under a lock on the config directory, so the app and the agent share it. A `settings.json` that cannot be read is never overwritten for this; such a run has no id and records no telemetry.
6. **Zero Blocking UI I/O:** Callers never trigger disk reloads inside Rune `view` or `poll`.
