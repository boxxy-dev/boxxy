# Boxxy Agents & Architecture

**Boxxy Terminal** is a GPU-rendered Linux terminal with built-in AI characters, written in Rust on **Rune** (`anomalyco/rune`). Version 1 was built on GTK 4 / Libadwaita; version 2 replaced that UI and kept its features and neo-brutalist look (`Boxxy Dark`, `Boxxy Light`, Custom Accent Overrides, Community **Themes v2** & legacy `.toml`, and 889 Terminal ANSI Palettes).

## Technology Stack
- **Language:** Rust 2024 (`rustc 1.98+`). Development uses the nightly pinned in `rust-toolchain.toml` because it compiles faster, but releases are built with stable, so never use unstable features.
- **UI & GPU Framework:** Rune (`rune`, `rune-kit`, `rune-headless`, `rune-highlights`, `rune-mermaid`, `rune-fx`, `rune-media-av`, `rune-svg`) pinned to `c136049a5c497a4d310222edb371b208baa542b8`.
- **Zero C/GObject UI Stack:** No `gtk4`, `libadwaita`, `glib`, `gio`, `pango`, `gdk`, `gsk`, `sourceview5`, `gstreamer`, or `glow`. No `.ui` XML, `.css`, or `.gresource.xml` files.
- **Concurrency & IPC:** `tokio` v1.55, `async-channel` v2.5, `zbus` v6.11 (`default-features = false`, Tokio-native).
- **Shaders:** `naga` (`glsl-in` → `wgsl-out`) targeting `rune-gpu` (`wgpu` Vulkan / Metal / DX12) via Rune `Compositor` & `El::effect`.

## Mandatory Rune Engineering Invariants
1. **Fast Frame-1 Startup:** Call `rune::prewarm_gpu()` at process start (skipped on headless `+action` CLI exits), use `CpuFirst::Auto` for instant Frame-1 presentation while Vulkan warms, move D-Bus/DB/updater/network hydration into `App::on_ready`, and apply initial post-launch hydration via `tx.instant()`.
2. **Zero Work at Rest (0 Hz Idle):** `poll` returns `true` **only** when visible state actually changed. Shaders (`Compositor::animating`) and `.gpa` icons return `false` when settled, unfocused, or occluded. Never perform file I/O (`stat`, `read`, `write`, `rename`) inside `view` or `poll`.
3. **Rune Flexbox Discipline:** Rune defaults to `flex-shrink: 0` — apply `.shrink()` / `.truncate*()` explicitly on labels and pills. Every flex column ancestor above a `.grow(..).scroll(..)` viewport **must** carry `.min_h(0.0)` and a bounded height (`.h_full()`). Cross-axis `.items_center()` centers horizontally in `col()` and vertically in `row()`.
4. **Fractional-Scale Pixel Stability:** Keep chrome, tab strips, and terminal glyph grids free of `±1` device-pixel jitter across `1.0×`–`2.0×` fractional Wayland scales (`motion_gate` `< 0.25 px` stationary drift).
5. **Headless Verification from Day 1:** Every UI component, theme, shader, overlay, and dialog must be verifiable without a display server via `--snap`, `--tree`, `--script`, `--scene`, and `App::headless_runtime` unit tests. Scripts that start the real binary must keep telemetry off (`--dev`, `--ephemeral`, or `"enable_telemetry": false` in their `settings.json`), or every run counts as a new user.
6. **File & Module Hygiene:** Keep source files cohesive and under ~800 non-test lines; put tests in sibling `tests.rs` modules. **Never** commit hardcoded local paths, user data, or session artifacts in code or tests.
7. **Per-Crate `AGENTS.md`:** Every workspace crate maintains its own `AGENTS.md` documenting its responsibilities, module layout, invariants, and Rune integration points.
8. **Shared Text Styles:** New text uses `boxxy_themes::type_scale` (`TITLE_1`–`TITLE_4`, `HEADING`, `BODY`, `SUBTITLE`, `CAPTION`, `CAPTION_HEADING`, or `em(factor, weight)` for a Boxxy CSS `em` size), matched to the GTK label's class. Don't hardcode `TextStyle::new(..)` sizes, except for text that scales with its box (avatar initials, mini previews) or follows a user font setting.
9. **No UI in `boxxy-agent`:** The agent, and every crate it depends on, must never depend on Rune or a crate with UI, not even behind a Cargo feature. Shared data and logic go into crates without UI. See `crates/boxxy_agent/AGENTS.md`.
10. **Three Styles, Tactile, Soft and Glass:** Every screen must look right in all of them. Take outlines, shadows, hovers and fills from `BoxxyTokens`, never from fixed numbers: `control_border` for buttons, `panel_border` with `panel(fill, below)` for lists and cards, `field_border(focused)` with `field(fill, below)` for text fields, and `.surface(&tok, Surface::Popup)` (or `Dialog`, `Sidebar`, …) for whole surfaces. Never check `tok.style` in a widget. `below` is the background the part is really on; a wrong one makes it invisible in Soft, and no test notices. So look at new UI in every style, dark and light: `BOXXY_STYLE=soft BOXXY_THEME=boxxy-light boxxy-terminal --ephemeral --scene <name> --snap out.png`. `crates/scenario_runner/tests/style_rules.rs` fails on fixed borders and shadows, style checks and directly filled surfaces. See "Styles" in `crates/themes/BOXXY_THEME_API.md`.

## Checks
- **While working:** `cargo test -p <package> --locked [name]`. Packages use the names in brackets under "Workspace Crates", not the folder names (`crates/app` is `boxxy-app`).
- **Engine workflows with a mock model:** `cargo test -p scenario-runner --locked --test workflows [name]`. A new file in `tests/workflows/` must also be added to `tests/workflows.rs`.
- **Before you finish:** `cargo fmt --check`, `cargo check --workspace --all-targets --locked`, `cargo clippy -p <package> --all-targets --locked` without new warnings for each crate you touched, then `cargo test --workspace --locked`. No CI runs these for you.

## Git & Commit Messages
- **NEVER COMMIT (CRITICAL):** The AI must NEVER EVER commit changes, push to any branch, or rewrite history. The user does all commits and other Git operations by hand.
- **Commit Message Style (When Requested):** Commit titles and bodies are shown to end users in Boxxy's **What's New** dialog and fed into **Read What's New** LLM summaries, so always draft commit messages using:
  1. **Conventional Title Tags:** `<type>(<scope>): <concise summary>` (e.g., `ui(preferences): ...`, `fix(claw): ...`, `feat(vte): ...`, `refactor(mcp): ...`, `docs(agents): ...`).
  2. **User-Friendly & Proportional Length:** Write clear, human-friendly prose about what changed for the user, not internal struct or variable names. Keep the length proportional to the change: a single short sentence or title only for small fixes, and at most 1–2 brief paragraphs for larger features.
  3. **Full-Width Unwrapped Paragraphs:** Never hard-wrap paragraph lines at 72/80 columns. Write each paragraph as a single unwrapped line, separated by a blank line, so dialogs, GitHub, and mobile screens wrap the text naturally.

## Releases
- `.github/workflows/nightly.yml` (started by hand) builds in a Fedora 44 container with `scripts/build_release.sh` and replaces the `nightly` release. `scripts/install.sh` and the updaters of the GTK version and this one all read that release, so the archive's name and folders are fixed.
- The script refuses a build that needs a newer glibc than allowed (2.43 of Fedora 44 for `boxxy-terminal`, 2.39 for `boxxy-agent`) or any library besides glibc and libgcc, has the wrong commit or layout, does not start, or is over 100 MB (the GTK updater gives up after 120 seconds).
- `cargo install-app` builds the working tree with the same script and installs it with `scripts/install.sh`, over the user's installed Boxxy. Only run it when the user asks for that.

## Theme Policy (GTK Themes Dropped)
- **Kept:** `Boxxy Dark`, `Boxxy Light`, `Follow System (Boxxy Dark / Light)`, Custom Accent Color overrides, Community Themes v2 (`<slug>/{manifest.toml,THEME.toml,custom.toml}`) and legacy v1 `.toml`, and all 889 compiled Terminal ANSI Palettes.
- **Dropped:** Legacy GTK/Libadwaita themes (`AppThemeMode::DefaultGtk`, `System Follow/Dark/Light` Adwaita chrome, CSS providers, SourceView XML). Legacy `settings.json` values migrate transparently to `Boxxy Dark` / `Boxxy Light`.

## Workspace Crates
- **`crates/app` (`boxxy-app`)**: Binary entry point (`boxxy-terminal`). See `crates/app/AGENTS.md`.
- **`crates/sys_utils` (`boxxy-sys-utils`)**: Leaf system env registry, config dir, dev/ephemeral isolation, allocator tuning, Tokio runtime, and ambient fetchers. See `crates/sys_utils/AGENTS.md`.
- **`crates/boxxy_assets` (`boxxy-assets`)**: Bounded EXIF-aware image decoder, avatar/portrait cropper, and two-stage `Lanczos3` thumbnailer. See `crates/boxxy_assets/AGENTS.md`.
- **`crates/keybindings` (`boxxy-keybindings`)**: Pure-Rust zero-UI keyboard shortcut registry, `keybindings.toml` store, conflict analyzer, and focus-scoped dispatch engine. See `crates/keybindings/AGENTS.md`.
- **`crates/db` (`boxxy-db`)**: SQLite WAL + FTS5 persistence, journaled migrations, and daemon/UI connection pool profiles. See `crates/db/AGENTS.md`.
- **`crates/telemetry` (`boxxy-telemetry`)**: Coalesced SQLite metric journal and OTLP/HTTP JSON delta exporter with local model/MCP redaction. See `crates/telemetry/AGENTS.md`.
- **`crates/broadcast` (`boxxy-broadcast`)**: Offline-capable Boxxy News PostgREST client, Markdown/origin validator, and SQLite sync service. See `crates/broadcast/AGENTS.md`.
- **`crates/themes` (`boxxy-themes`)**: Zero-GTK Boxxy neo-brutalist theme engine (`Boxxy Dark`/`Boxxy Light`, Themes v2, legacy `.toml`, OKLCH helpers, Rune `Kit` + `BoxxyTokens`) and 889 compiled terminal ANSI palettes. See `crates/themes/AGENTS.md`.
- **`crates/gpa` (`boxxy-gpa`)**: Pure-Rust compile-time SVG/PNG index and GTK Grappa (`.gpa`) animated vector icon engine with 0 Hz idle discipline. See `crates/gpa/AGENTS.md`.
- **`crates/core_widgets` (`boxxy-core-widgets`)**: Boxxy neo-brutalist Rune core widgets (`TactileButton`, `PillCtaButton`, `LinkedStrip`, `BoxedList`, `BoxxySwitch`, `ColorDot`, `PortraitBanner`, `AutocompletePopover`, `EditableAvatar`, `AvatarCropDialog`, `DialogToast`, and `rune-register` `--playground` stories). See `crates/core_widgets/AGENTS.md`.
- **`crates/settings` (`boxxy-settings`)**: `Settings` / `AppState` persistence, legacy GTK theme migration, API keys and models in effect, Vibe Mode validation, and seeded files (`BLACKLIST.md`, bundled skills), without any UI. See `crates/settings/AGENTS.md`.
- **`crates/preferences` (`boxxy-preferences`)**: GNOME integration installers and the lazy 13-category Rune Preferences `SplitView` UI (`PreferencesDialogHost` + global search + zero GTK themes). See `crates/preferences/AGENTS.md`.
- **`crates/models` (`boxxy-models`)**: Dynamic catalog-driven AI model types, `AiProvider` registry, and single-flight `LiveModelsCache`, without any UI. See `crates/models/AGENTS.md`.
- **`crates/model_selection` (`boxxy-model-selection`)**: Native Rune `SingleModelSelector` + `GlobalModelSelectorDialog` (`GlobalModelSelectorHost`). See `crates/model_selection/AGENTS.md`.
- **`crates/ai_core` (`boxxy-ai-core`)**: Unified `rig 0.47` multi-provider LLM client, OAuth (`ChatGPT`/`Copilot`), native search, image generation, and tier-aware pricing. See `crates/ai_core/AGENTS.md`.
- **`crates/boxxy_mcp` (`boxxy-mcp`)**: Direct `rmcp` MCP client manager, adaptive inline/deferred catalog planner, SQLite cache port, and `rig` tool bridge. See `crates/boxxy_mcp/AGENTS.md`.
- **`crates/boxxy_claw_protocol` (`boxxy-claw-protocol`)**: D-Bus DTOs, Characters v2 & Skills v2 loaders, `ArcSwap` caches, and `TurnTraceItem` coalescing. See `crates/boxxy_claw_protocol/AGENTS.md`.
- **`crates/core_toolbox` (`boxxy-core-toolbox`)**: Agent file/search/process/system/HTTP/Tavily tools, `BLACKLIST.md`, `/undo` snapshots, and `ApprovalHandler`. See `crates/core_toolbox/AGENTS.md`.
- **`crates/boxxy_claw` (`boxxy-claw`)**: Per-pane `ClawSession` actor, Red Pony swarm, Dreaming, Roundtable, `/btw`, `/incognito`, multimodal turns, the project's `AGENTS.md`, commands that outlive a turn, and the decision whether a command may run without asking (Vibe Mode, commands that only read, and what the user always allows in a project). See `crates/boxxy_claw/AGENTS.md`.
- **`crates/boxxy_agent` (`boxxy-agent`)**: Host-privileged `zbus` D-Bus daemon (`Agent`, `Pty`, `Claw`, `Maintenance`), PTY ring buffers, the runner for long commands, and character watcher. See `crates/boxxy_agent/AGENTS.md`.
- **`crates/asset_updater` (`boxxy-asset-updater`)**: Unified ETag-cached GitHub & Store asset auto-updater factory (`AssetUpdateRegistry`, `AssetUpdateService`). See `crates/asset_updater/AGENTS.md`.
- **`crates/boxxy_store` (`boxxy-store`)**: Store static registry client, `.store-receipt.json` provenance, SHA-256 atomic `RENAME_EXCHANGE` `.tar.gz` installer, and (Step 25) Rune Store dialog. See `crates/boxxy_store/AGENTS.md`.
- **`crates/cli` (`boxxy-cli`)**: Ghostty-style `+action` CLI parser (`+version`, `+doctor`, `+env`, `+keybinds`, `+agent`, `+completions`, `+shader`) and `LaunchRequest` router. See `crates/cli/AGENTS.md`.
- **`crates/spotlight` (`boxxy-spotlight`)**: Character Spotlight over the desktop (`+spotlight`), a process of its own from the same program file: layer-shell overlay, or a window placed by the Boxxy extension on GNOME. Hands conversations over to the terminal. See `crates/spotlight/AGENTS.md`.
- **`crates/scenario_runner` (`scenario-runner`)**: Deterministic headless E2E harness (`MockLlmServer`, `TurnGate`, POSIX PTYs, `ClawSession`, CLI workflow suite). See `crates/scenario_runner/AGENTS.md`.
- **`crates/boxxy_vte` (`boxxy-vte`)**: Lock-free async ANSI/Kitty terminal engine (`ArcSwap<RenderState>`, `RuneWaker`, `HeadlessTerminal`, `ViController`) and native Rune GPU `TerminalView`. See `crates/boxxy_vte/AGENTS.md`.
- **`crates/shaders` (`boxxy-shaders`)**: Ghostty/Shadertoy GLSL 450 → Naga → WGSL compiler, 6 bundled effects (Aurora, Starfield, CRT, Command Glitch, Cursor Blaze, Cursor Sparks), `std140` UBOs, AST introspection, hot-reloader, and Rune `wgpu` `BoxxyShaderCompositor`. See `crates/shaders/AGENTS.md`.
- **`crates/terminal` (`boxxy-terminal`)**: Multi-pane terminal lifecycle, $O(1)$ `AgentManager` D-Bus signal router, lazy pane overlays (`SearchBar`, `AppMenu`, OSC 8 preview, passive Claw/Error badge, OSD pills), and recursive binary `SplitTree` with 4-way drag-and-drop. See `crates/terminal/AGENTS.md`.
- **`crates/window` (`boxxy-window`)**: Native Rune MVU `AppWindow` shell, `BoxxyTabBar`, Smart Tab Naming, Close Protection, Background Shells dialog, and multi-window tear-off. See `crates/window/AGENTS.md`.
- **`crates/viewer` (`boxxy-viewer`)**: Native Rune structured Markdown, `rune-highlights` 190-language code blocks, `rune-mermaid` diagrams, GFM tables, responsive Split/Compact `DiffCard`, and `GalleryGrid` with `LinkSafetyPolicy`. See `crates/viewer/AGENTS.md`.
- **`crates/boxxy_claw_widget` (`boxxy-claw-widget`)**: Surface-agnostic native Rune `TerminalOverlay`, `CharacterPicker`, `ClawIndicator` (thinking pill), `MsgBar` (`Mark::Pill` inline attachments + 6 autocomplete providers), and `/btw` dialog. See `crates/boxxy_claw_widget/AGENTS.md`.
- **`crates/boxxy_claw_ui` (`boxxy-claw-ui`)**: Native Rune virtualized `TurnTrace` conversation timeline (`El::virtual_rows`), trailing FIFO follow-up prompt queue rows, and `ClawSidebar` (character and reminders, or the searchable history of conversations). See `crates/boxxy_claw_ui/AGENTS.md`.
- **`crates/command_palette` (`boxxy-command-palette`)**: Native Rune searchable `Ctrl+Shift+P` Command Palette (`El::virtual_rows`, tiered + `frizbee` SIMD fuzzy scoring, 44 of the 55 shortcut actions with their live keys, 13 Preferences deep-links, bookmarks and past conversations). See `crates/command_palette/AGENTS.md`.
- **`crates/boxxy_bookmarks` (`boxxy-bookmarks`)**: Script bookmarks manager (`bookmarks.json` + in-memory cache + `BOOKMARKS_EVENT_BUS`), `{{{var}}}` parser, `BookmarksSidebar` (search, `⋮` menu, drag to reorder), `BookmarkEditor` with "Generate with AI", and runtime `BookmarkPromptForm`. See `crates/boxxy_bookmarks/AGENTS.md`.
- **`crates/xtask` (`xtask`)**: Development commands behind Cargo aliases (`cargo install-app`). Never shipped. See `crates/xtask/AGENTS.md`.
