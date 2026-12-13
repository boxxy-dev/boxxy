# CLI Crate (`boxxy-cli`)

## Responsibility
Provides the Ghostty-inspired `boxxy-terminal [+action] [options] [dir] [-e <command> [args...]]` command-line parser, headless `+action` dispatcher, and structured diagnostic tooling.

Designed to stay **100% free of GTK / Libadwaita / GResource initialization** so CLI actions execute in milliseconds over headless SSH, scripts, and TTYs without opening windows or touching Wayland/X11 displays.

## Architecture

- **`parser.rs`**:
  - Splits greedy command tails (`-e <cmd> [args...]`, `--command=<cmd>`, and `-- <cmd> [args...]`) before flag parsing so flags belonging to child programs (such as `nvim -u NONE +42` or `tool --help`) never collide with `boxxy-terminal` options.
  - Detects Ghostty-style `+action` tokens at the first positional slot. `+new-window` and `+new-tab` map cleanly into `LaunchRequest`, while headless `+actions` (`+version`, `+doctor`, `+env`, `+agent`, `+completions`, `+help`) run immediately and return `ParseOutcome::Exit(ExitCode)`.
  - Encodes validated `LaunchRequest` payloads via `LaunchRequest::to_gapplication_args` (`-- __boxxy_launch_v1__:<json>`) for `gio::Application::run_with_args`, preventing GLib's internal `GOptionContext` from hijacking child `--help`/`--version` flags while preserving native single-instance D-Bus forwarding, `--gapplication-replace`, and Wayland `XDG_ACTIVATION_TOKEN` focus handoff.
  - Renders tiered help: concise everyday summary on `-h` and full reference (including isolated `--dev` flags and environment pointers) on `--help`.
- **`output.rs`**: TTY- and `NO_COLOR`-aware `TermStyle` helper plus `OutputFormat` (`Human` vs `--json`).
- **`actions/`**:
  - **`actions/mod.rs` (`ActionContext`)**: Shared context carrying `CliDevOverrides`, `TermStyle`, and a lightweight single-threaded Tokio runner (`run_async`) for on-demand session D-Bus RPCs to `boxxy-agent`.
  - **`actions/version.rs` (`+version`)**: Version, git commit hash, build channel (`native`, `flatpak`, `system-package`), OS/arch, and self-update availability.
  - **`actions/doctor/` (`+doctor`)**: Health check covering resolved paths/SQLite DB, strict `settings.json` JSON validation, Themes v2 (`<slug>/{manifest.toml,THEME.toml,custom.toml}`) & legacy v1 `.toml` community theme validation (emitting actionable migration/shadowed warnings on legacy `.toml` files), Characters v2 package validation (`CHARACTER.toml` + `manifest.toml` schema/asset/color checks), MCP server `stdio` binary / `http(s)` URL sanity checks, AI model key readiness, shell integration status, and live `boxxy-agent` D-Bus status & version/config-dir match (`mod.rs`). Read-only by default; the only destructive path is the explicit `--clean` flag.
    - **`doctor/assets.rs` ("Cache & Assets")**: Reports orphaned files as a `WARN` (never `FAIL`) and permanently deletes them with `+doctor --clean`, across four categories: generated images in `boxxyclaw/generated/` not referenced by any persisted conversation text (looked up by file name via `Db::open_read_only` + single-pass SIMD `Store::find_referenced_names`, opening the database only when generated images exist), Store artwork in `cache/store/assets/<sha256>.<ext>` whose digest no longer appears across any cached `cache/store/*.json` catalog (`store.json`, `characters.json`, `themes.json`, and future categories), leftover `boxxyclaw/characters/.store-staging/` and `themes/.store-staging/` install directories, and `backgrounds/` images other than `settings.background_image_path`. Safety rules: a category whose reference source is missing or unreadable (database, Store catalog JSONs, malformed `settings.json`) is skipped rather than cleaned (and reflected in the summary headline); entries younger than a grace period (24 h for generated images so pending Character Creator previews survive, 1 h otherwise) or with an unknown/future mtime are kept; symlinks, sockets, and unexpected subdirectories are never touched; and each removal re-checks that the entry is still a non-symlink direct child of one of its category's allowed directories.
  - **`actions/env_cmd.rs` (`+env`)**: Renders the canonical `boxxy_sys_utils::env::ENV_SPECS` registry (plus custom endpoint `api_key_env` vars), showing live values with secrets masked (`--internal` includes child-PTY plumbing vars).
  - **`actions/keybinds.rs` (`+keybinds` / `+list-keybinds`)**: Prints active, factory-default (`--default`), or customized (`--custom`) shortcuts from `boxxy-keybindings` along with override diagnostics (`--json` supported).
  - **`actions/shader.rs` (`+shader`)**: Lists bundled and `<config_dir>/shaders/` GLSL shaders (`+shader list`) and validates metadata, `// control` declarations, and `naga` GLSL 330 / GLES 300 compilation headlessly (`+shader lint [file]`, `--json` supported).
  - **`actions/agent.rs` (`+agent`)**: User-facing D-Bus control plane (`status`, `sessions`, `stop`, `restart`) backed by `boxxy_agent::cli_ops`, working identically across Native, Nix, and Flatpak.
  - **`actions/completions.rs` (`+completions`)**: Generates shell completions (including `+action` completion hooks) for `bash`, `zsh`, `fish`, and `nushell`.

## Future Extension (`+claw`)
Because `ClawSession`, `CharacterRegistry`, `WorkspaceRegistry`, and `boxxy-core-toolbox` run inside the headless `boxxy-agent` daemon over session D-Bus, future CLI Claw workflows (`actions/claw.rs` / `ActionSubcommand::Claw`) plug directly into `ActionContext::run_async` without any parser or GTK changes.
