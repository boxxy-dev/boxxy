# Boxxy Agent (`boxxy-agent`)

## Role

Host-level daemon that sits between the Boxxy UI and the operating system. It owns every privileged operation (PTY spawning, shell-side tools, clipboard, memory consolidation) and exposes them to the UI process over D-Bus on the user's session bus.

A single instance serves all open UI windows per instance namespace. It is launched by the UI on demand via `ensure_agent_running` and claims `boxxy_sys_utils::agent_bus_name()` (`dev.boxxy.BoxxyAgent` in production, `dev.boxxy.BoxxyAgent.Devel` with `--dev` / `BOXXY_DEV=1`, or `dev.boxxy.BoxxyAgent.Devel.i_<slug>` with `--instance <slug>` / `BOXXY_INSTANCE=<slug>`) on the session bus; a second launch in the same namespace detects the existing instance and exits. All CLI subcommands (`stop`, `restart`, `list-sessions`, `status`) accept `--dev`, `--instance <slug>`, and `--ephemeral`.

## No UI in the Agent (CRITICAL)

The agent is a daemon without a display. **UI code must never get into it, neither directly nor through another crate.**

- **Forbidden anywhere in its dependency tree:** `rune` and every `rune-*` crate, `naga`, any GUI toolkit (GTK, Libadwaita), and all Boxxy crates with UI: `boxxy-themes`, `boxxy-gpa`, `boxxy-core-widgets`, `boxxy-shaders`, `boxxy-preferences`, `boxxy-model-selection`, `boxxy-viewer`, `boxxy-terminal`, `boxxy-window`.
- **This covers the crates below it too**, such as `boxxy-claw`, `boxxy-ai-core`, `boxxy-core-toolbox`, `boxxy-mcp`, `boxxy-db` and `boxxy-claw-protocol`. One import of a type from a UI crate brings in all of that crate.
- **Data and logic that both sides need belong in a crate without UI**, such as `boxxy-settings` and `boxxy-models`. Do not hide UI behind a Cargo feature: the app and the agent are built in one command, so Cargo would switch the feature on for both.
- **The agent sends data, the UI draws it.** Colours, layout, icons, widgets and dialogs stay on the other side of D-Bus.
- **Why:** in the Flatpak, the agent is copied out of the sandbox and runs with the host's glibc and libraries. UI code raised its need from glibc 2.39 to 2.43, which stops it from starting on systems such as Ubuntu 24.04. It must run on glibc **2.39**.
- **Checks:** `crates/boxxy_agent/tests/no_ui.rs` fails if a UI crate gets into the dependency tree; `cargo tree -p boxxy-agent -e normal -i <crate>` shows where it comes from. `scripts/check_glibc.sh` fails the release and Flatpak builds if the agent needs a glibc newer than 2.39. Never raise that limit: find the crate that calls the function.

## Binary Entry Points & CLI Boundary

`boxxy-agent` is the low-level host daemon binary (managed automatically by `boxxy-terminal`). For everyday CLI inspection and control across Native, Nix, and Flatpak, users run `boxxy-terminal +agent <status|sessions|stop|restart>` (implemented in `boxxy-cli` on top of `boxxy_agent::cli_ops`).

The `boxxy-agent` binary itself also accepts subcommands (all supporting `--dev`, `--instance <slug>`, `--ephemeral`, `--sync-settings`, `--config-dir <path>`, and `--debug-context`):

- `boxxy-agent` / `boxxy-agent start`: claims the session-bus name and runs the daemon loop.
- `boxxy-agent stop`: talks to a running daemon over D-Bus, flushes telemetry, and requests a clean exit.
- `boxxy-agent restart`: tells a running daemon to `exec()` its own binary in-place (stripping `--background` and ` (deleted)`), picking up a newer version on disk without changing PID or sending `SIGHUP` to child shells. For that, shells are started and the `exec()` is made on the one thread of `pty/parent_thread.rs`.
- `boxxy-agent list-sessions`: prints every detached PTY session the daemon is hosting (`PID`, idle seconds, foreground process, input-wait state via `/proc/<fg_pid>/wchan`, CWD, and pane UUID).
- `boxxy-agent status`: prints daemon version, config directory, power source (AC/Battery), Dream Cycle state, active Claw pane count, and detached PTY count.
- `--background`: daemonizes (double-fork + setsid) before starting the runtime. Called by the UI-side `agent_deployer` when it needs a host-detached process.

In the Flatpak, `crates/app/src/agent_deployer.rs` copies `/app/libexec/boxxy-agent` to `~/.local/boxxy-terminal/boxxy-agent` on the host and starts it there, outside the sandbox.

## Subsystems

Each D-Bus interface lives in its own module under `src/`. All of them share an `AgentState` (cheap-clone via `Arc`) that carries the process-wide PTY registry, API keys, ollama URL, and power/ghost-mode watchers.

### `pty/` — `dev.boxxy.BoxxyTerminal.Agent.Pty`

Latency-critical terminal I/O. Exposes:

- `create_pty`, `spawn`: open a master PTY (`nix 0.32` `posix_openpt` / `grantpt` / `unlockpt` / thread-safe `ptsname_r` + `OwnedFd` I/O safety), set window size, inject zero-config shell integration (`pty/shell_integration.rs`) for interactive Bash (`--rcfile` with Bash 5.3 `${ ...; }` `PS0` and array `PROMPT_COMMAND` support), Zsh (`ZDOTDIR` shim), Fish (`XDG_DATA_DIRS` `vendor_conf.d` with self-cleaning `XDG_DATA_DIRS`), and Nushell (`XDG_DATA_DIRS` `nushell/vendor/autoload/boxxy.nu`) to emit `OSC 7` and `OSC 133;A/B/C/D` (`cl=line` / `click_events=1`; Bash adds `redraw=0` because Readline redraws only the last prompt line, and Zsh keeps its marks inside `PS1`/`PS2` so that they return with every redraw) without modifying user dotfiles, then `fork/exec` the shell. The daemon `dup()`s the master FD at spawn and keeps it in the session record — idle while a UI is attached, activated when `detach()` is called.
- `signal_process_group`, `get_foreground_process`, `get_cwd`, `get_running_processes`, `get_environment_variable`, `set_foreground_tracking`: host-side process introspection used by the UI + Claw. Linux `/proc` command-wrapper resolution (`sudo`, `env`, interpreter-wrapped CLIs), `tpgid`/`wchan` inspection, and $O(k)$ `/proc/<pid>/task/*/children` descendant traversal live in **`pty/procfs.rs`**.
- `set_persistence(pid, bool)`, `detach(pid)`, `reattach(pid)`, `list_detached_sessions()`, `list_detached_sessions_detailed()`, `get_exit_status(pid)`: persistent-shells and process exit status surface.
- Emits `Exited`, `ForegroundProcessChanged` signals that the UI subscribes to.

**`pty::registry::PtyRegistry`** holds one `PtySession` per spawned shell, keyed by PID. Each session tracks `owner_bus_name` (the D-Bus client currently attached), `initial_cwd`, `state` (`ProcessState::Running` or `ProcessState::Exited { exit_code, exited_at }` retained for 60s so late-subscribing or reconnecting panes can query exit codes), `viewer_count`, `persistence_enabled`, the captured master FD, a reader task (only while detached), a 4 MB byte ring buffer with UTF-8 / line-aligned eviction and SGR reset on overflow (only while detached), and `last_activity`. Detach is **process-aware** (`shell_has_active_process`): idle interactive shells with no running foreground or child processes are terminated on detach rather than kept alive as empty background shells. When a UI client disconnects or crashes, `client_tracker` calls `pty_registry.release_owner(bus_name)` to automatically detach busy shells (or `SIGTERM` idle/non-persistent shells) owned by that client. A 60-second zombie-sweeper task SIGTERMs any detached session idle longer than 4 hours and prunes expired `Exited` records.

### `claw/` — `dev.boxxy.BoxxyTerminal.Agent.Claw`

Host-side implementation of `ClawEnvironment`: shell execution, file I/O with path blacklisting (`claw/fs_ops.rs`), list/kill processes, clipboard access, and lazy on-demand `sysinfo 0.40` sampling (`claw::SystemSampler` for CPU/RAM/GPU/disk/thermal system info and per-process CPU/GPU/IO metrics with zero startup overhead), returning typed `AgentClawError` (`dev.boxxy.BoxxyTerminal.Agent.Error.*`) domain errors over `zbus 6.11`. Path blacklist merges built-in protected paths with custom rules from `~/.config/boxxy-terminal/boxxyclaw/BLACKLIST.md`, and truncated shell outputs spill into an owner-only (`0700`/`0600`) runtime directory.

**`claw/jobs.rs`** (`Jobs`, log in `jobs/log.rs`) runs the commands of `sys_shell_exec`: start, wait with a limit, read, list per conversation, stop and mark. The table is shared by all clones of `ClawSubsystem` and lives only in memory.
- A command counts as running until its whole process group has let go of the output, so `make &` is not done when its shell ends. A process that left the group (`setsid`) is not waited for.
- Stop sends `SIGTERM`, then `SIGKILL` after 3 seconds, to the group. `stop_all_commands` runs before the daemon ends or replaces itself, and then no new command starts.
- Normal and error output go into one log in `boxxy_sys_utils::tool_output_dir()`: the first 8 MiB, a note, the last 1 MiB, always valid UTF-8. The 24-hour clean-up of that folder skips logs in use (`is_live_log`).
- At most 8 commands run per conversation. Finished ones are kept for an hour, or 24 hours while the character does not know the result (`CommandInfo::needs_report`). `CommandMark::Hidden` only takes one off the user's list.

**`claw::CharacterRegistry`** is the volatile in-memory registry of all live character claims, keyed by `holder_id`. It is the daemon's single source of truth for who holds which character. Claims are never written to disk; they live only for the duration of the daemon process. Key methods: `try_claim(holder_id, holder_kind, character_id, owner_bus_name)` (atomic check-then-set under write lock), `release_holder(holder_id)`, `release_owner(owner_bus_name) -> Vec<CharacterClaim>` (bulk release on client disconnect), `snapshot()`, `subscribe()` (broadcast channel for push updates). The registry also handles orphan character migration at load time: sessions referencing a deleted character UUID are silently mapped to the first catalog entry.

**`claw::notifier`** wraps `org.freedesktop.Notifications` with a tiny zbus proxy so `ClawEngineEvent::TaskCompleted` and `LongTaskCompleted` (including `< 7s` autonomous background wakes) turn into native host desktop notifications across all Linux desktops (COSMIC, KDE, Sway, GNOME) whether a Boxxy window is open, unfocused, or running in Ghost Mode, passing the character's resolved `AVATAR.png` alongside the `"desktop-entry"` hint (`dev.boxxy.BoxxyTerminal`) and live character display names updated across session resumptions and catalog hot-reloads.

### `ipc/` — `dev.boxxy.BoxxyTerminal.Agent`

Top-level orchestration interface, split into focused submodules:
- **`ipc/proxy.rs`** — `AgentProxy` client trait (`dev.boxxy.BoxxyTerminal.Agent`).
- **`ipc/agent_service.rs`** — `AgentInterface` server RPC handlers, `do_claim`, and `do_reattach_holder`.
- **`ipc/session_manager.rs`** — `ClawSessionManager` actor table and unified `teardown_holder` / `cascade_workspace_cleanup` lifecycle helpers shared across explicit release, detached termination, client disconnect, and orphan GC.
- **`ipc/broadcasters.rs`** — background coalescing D-Bus signal emitters (`ClaimsChanged`, `DetachedSessionsChanged`, `PendingTasksChanged`, `McpStatusChanged`).

**Character claim RPC** (all results serialized as JSON strings over D-Bus):
- `claim_startup_token()` — increments the ghost-mode client counter and returns a `StartupToken` with daemon version, current registry revision, and shared telemetry session ID.
- `get_registry_snapshot()` — returns the full `RegistrySnapshot` (catalog + all claims + revision).
- `try_claim_character(holder_id, holder_kind: u8, character_id)` → `Result<ClaimedSession, ClaimError>`.
- `release_holder(holder_id)` — releases a single claim and cascades swarm lock cleanup for Pane holders.
- `resolve_peer(query_json: PeerQuery)` → `Option<PeerInfo>` — character-aware peer lookup for swarm tools.
- Signal `claims_changed(snapshot_json)` — broadcast after every registry mutation; UI mirrors update `CHARACTER_CACHE` and `CLAIMS_CACHE` from this.

**Session management**: `post_claw_message(session_id, message_json)` routes a `ClawMessage` to the named session; `list_claw_sessions()` returns `[(session_id, pane_id, agent_name)]` for active sessions. Session events flow back as `claw_event(session_id, event_json)` signals. Dead sessions are pruned on every map touch.

**Other**: `get_daemon_status()` (single-call JSON status snapshot for desktop companions, including live `thinking_holders` turn/approval statuses), `open_companion_session(character_id, force_new)` + `park_companion_holder(holder_id)` (persistent shared companion/terminal character sessions returning bounded `CompanionSessionSnapshot` views, preserving in-flight background turns across `force_new`, parking active threads on overlay close without blocking Dreaming, and seamlessly adopting active companion chats into `HolderKind::Pane` terminal tabs on claim), `request_spawn_character(character, cwd)` / `take_pending_character_spawns()` + `spawn_character_requested(character_id, cwd)` signal (focuses active character, continues active companion chat, or spawns a new Claw tab), `request_continue_session(holder_id, session_id, character_id, cwd)` / `take_pending_session_continuations()` + `continue_session_requested(...)` signal, `update_credentials` (UI → daemon API-key sync), `notify_settings_invalidated` (daemon reloads `settings.json`), `request_reload` / `request_stop` (using `zbus 6.4+` `ResponseDispatchNotifier::followed_by` + `Connection::release_name` + `Connection::flush` so callers receive `Ok(())` deterministically before `execvp` or `Connection::close`, closing the bus connection cleanly if `execvp` fails).

**`ipc/client_tracker.rs`** — `spawn_owner_tracker` subscribes to `org.freedesktop.DBus.NameOwnerChanged`, filters for unique bus names (`:…`) being released (`new_owner` is empty), auto-detaches (or terminates) any PTYs owned by that client via `pty_registry.release_owner`, and for character claims calls `release_owner`, shuts down the corresponding `ClawSession` actors via `ClawSessionManager::shutdown_pane` (flushing unflushed history to SQLite), and cascades `WorkspaceRegistry::release_all_locks` + `unregister_pane` for each released Pane claim.

### `maintenance/` — `dev.boxxy.BoxxyTerminal.Agent.Maintenance`

Background-work status surface. `get_maintenance_status()` returns one of `idle`, `disabled`, `paused_on_battery`, `paused_ui_attached`, `running`. `is_on_battery()` exposes the current UPower reading. `trigger_maintenance_now()` prunes expired `mcp_tool_cache` rows and flushes the telemetry journal. The actual maintenance work is driven by modules under `daemon/` (below).

### `daemon/` — lifecycle + scheduling primitives

- **`daemon::mcp_cache_store` (`DbMcpCatalogStore`)**: bridges `boxxy_mcp::manager::McpCatalogStore` to `boxxy-db`'s `mcp_tool_cache` table (attached to `global_manager()` at daemon startup alongside a D-Bus `McpStatusChanged` listener, and pruned on startup, periodic zombie-sweeper ticks, Dream Cycle completions, and `trigger_maintenance_now()`).

- **`daemon::power::PowerMonitor`**: subscribes to `org.freedesktop.UPower.OnBattery` on the **system** D-Bus (`Connection::system`) and streams `PropertiesChanged` events into a `watch::Receiver<bool>`, stopping cleanly on `Connection::is_closed()`. Graceful fallback to permanent-AC when the system bus or UPower isn't reachable (containers, VMs, minimal desktops) so unrelated work isn't accidentally blocked.
- **`daemon::lifecycle::GhostMode`**: derives a `client_count == 0` bool from a `watch::Sender<usize>` incremented by `claim_startup_token()` (each UI process calls this once on connect) and decremented via the `NameOwnerChanged` owner tracker on disconnect. Subsystems clone the receiver cheaply to gate their own work.
- **`daemon::priority`**: `set_current_thread_nice(19)` wrapper around `setpriority(PRIO_PROCESS, 0, ...)`. Called at the entry of the dreaming task and the zombie sweeper.
- **`daemon::dreaming`**: daemon-owned driver for the three-phase Dream Cycle running on a dedicated `niceness 19` `boxxy-dream` OS thread (`Handle::block_on`) owned by `DreamTaskHandle` so `DaemonCore` cancels active timers/cycles and joins the OS thread before dropping the Tokio runtime. After a 10 s warm-up it polls every minute: runs a cycle only when `enable_auto_dreaming` AND `!on_battery` AND `ghost_mode`. 15-minute cooldown between cycles (reclaiming freed `glibc` arena pages via `release_free_memory()`, paired with `tune_allocator()` at daemon `main()` entry and idle zombie-sweeper trims when `ClawSessionManager::has_in_flight_turn()` is `false`), queuing an edge-triggered `DaemonNotification` (`Select Models`) via `NotificationHub` on non-transient credential/model faults and auto-clearing on recovery. Publishes its current state into a shared `DreamStatusCell` read by `MaintenanceSubsystem`.
- **`daemon::notifications` (`NotificationHub`)**: bounded (16-slot), `dedup_key`-coalesced, edge-triggered daemon notification hub (`daemon_notification` D-Bus signal when UI clients are attached; queued in Ghost Mode / startup and drained via `take_pending_notifications()`, self-healing via `clear_fault` / `retain_faults_with_prefix` if resolved before a window opens). Surfaces character hot-reload parse errors, MCP permanent config/auth faults, Ghost-Mode Dreaming credential errors, OS `inotify` watch exhaustion, and legacy `< v15` database `.bak` resets.
- **`daemon::singleton`**: probes any existing owner via a 3 s `method_timeout` control connection (comparing both `GetVersion` and `GetConfigDir` without prematurely claiming/dropping the bus name), then `ipc::start_services_with_options` claims the name atomically via `Builder::serve_at` + `.replace_existing_names(false)` (handling `zbus::Error::NameTaken` races cleanly) and `DaemonCore::run` awaits `conn.closed()` so session-bus logouts never leave orphaned daemons.
- **`character_watcher`**: monitors `<config_dir>/boxxyclaw/characters/` via `notify-debouncer-mini 0.8` + `notify 9.0` (`tokio` unbounded channel handler with zero parked idle `spawn_blocking` threads, `EventKindMask::CORE` kernel-level read exclusion, `DebouncedEventBatch::Rescan` handling, `AnyContinuous` mid-write suppression, symlink-aware `walkdir 3.1` handle-relative `cursor::Cursor` snapshots, and `Watcher::update_paths` + `watched_paths` recovery across atomic directory replacements).

## Security Posture

- **Sandbox escape**: on Flatpak, the UI spawns `boxxy-agent` via `flatpak-spawn --host`. The binary lives at `~/.local/boxxy-terminal/boxxy-agent` and runs as the host user. The session bus is shared between sandbox and host, so D-Bus is the entire IPC surface.
- **Settings hydration**: the daemon calls `boxxy_settings::Settings::init()` before starting the runtime so the in-memory cache reads `settings.json` from disk. A `SettingsInvalidated` ClawMessage from the UI triggers `Settings::reload()` so the daemon picks up changes the UI just saved.
- **Credential sync**: `update_credentials(api_keys, ollama_url)` lets the UI push effective credentials to the daemon, and the claw engine also falls back to `Settings::load().get_effective_api_keys()` when the IPC-pushed keys are empty.
- **File I/O blacklist**: every `ClawSubsystem::read_file` / `write_file` / `delete_file` / `list_directory` call checks the path against `load_blacklist()` and rejects matches.

## Public Surface (UI-facing)

- `AgentProxy`: top-level interface — `Agent` (`dev.boxxy.BoxxyTerminal.Agent`).
- `AgentPtyProxy` + `SpawnOptions { cwd, argv, env, cols, rows, pane_id }`: PTY interface.
- `AgentClawProxy`: ClawEnvironment over D-Bus, used by `DbusClawEnvironment` in `boxxy-terminal`.
- `AgentMaintenanceProxy`: maintenance status queries.

## Testing

The crate has unit tests for the pieces that can be exercised without the full daemon loop: the PTY registry's ring buffer + detach/reattach semantics (including a real-PTY end-to-end test), the priority wrapper, power-monitor fallback, and ghost-mode transitions driven by the client-count watch channel. Run with `cargo test -p boxxy-agent --lib`.
