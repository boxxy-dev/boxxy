# boxxy-themes Agents & Architecture

## Responsibilities
Pure-Rust palette-driven terminal theme engine (`palettes.rs`), persistent background image helper (`backgrounds.rs`), Boxxy App Theme engine (`app_theme/`), and `rune_kit::Kit` + `BoxxyTokens` design-token bridge (`kit_bridge.rs`) with **zero GTK / Libadwaita / SourceView / CSS dependencies**. Legacy Adwaita / `DefaultGtk` themes are permanently removed; Boxxy's neo-brutalist visual grammar (`Boxxy Dark`, `Boxxy Light`, `Follow System`, Custom Accent Color overrides, Community **Themes v2** packages, legacy v1 `.toml` themes, and all 889 compiled terminal ANSI palettes) drives Rune directly.

> **Full Design Reference:** See [`BOXXY_THEME_API.md`](./BOXXY_THEME_API.md) for the `Boxxy Dark` / `Boxxy Light` 18-token & 3-color triad tables (`accent`, `secondary`, `highlight`), `BoxxyTokens` → `rune_kit::Kit` (`Kit::metrics`) mapping, Shadow vs. Non-Shadow geometry rules, and the **Themes v2 Package API** (`manifest.toml` + `THEME.toml` + `custom.toml`).

## Module Layout
- **`build.rs`**: Compiles all 889 TOML files in `resources/palettes/` into `$OUT_DIR/generated_themes.rs` containing compact deduplicated `PaletteVariantStatic` / `ParsedPaletteStatic` constants.
- **`src/lib.rs`**: Top-level crate facade re-exporting `palettes`, `backgrounds`, `kit_bridge` (aliased as `rune_kit_bridge`), and `effective_app_theme_id` / `resolve_effective_app_theme`.
- **`src/palettes.rs`**: `PaletteVariantStatic`, `ParsedPaletteStatic`, `list_palettes()`, `load_palette()`, and zero-per-item-allocation `filter_palettes(query)` across all 889 compiled ANSI palettes.
- **`src/backgrounds.rs`**: `copy_background_image()` and canonicalized `delete_background_image()` under `<config_dir>/backgrounds/`.
- **`src/kit_bridge.rs`** (+ **`src/kit_bridge_tests.rs`**): `BoxxyTokens` (`impl rune_kit::KitExt`), `boxxy_tokens()`, `build_boxxy_kit_for_definition()` (wiring `Kit::c`, `Kit::elevation`, `Kit::radius`, `Kit::motion`, `Kit::ring = None`, and `Kit::metrics` for `Popover`, `Dialog`, `PopupRow`, `Field`, `Checkbox`, `SwitchLook`, `Menu`, and `PopupBackdrop`), O(1) revision-stamped `build_boxxy_kit()`, `hard_shadow()`, and GTK-parity auto-hiding overlay `ScrollBarStyle` (`overlay_scrollbar()` / `overlay_scrollbar_horizontal()`: `0.0` opacity at rest, `6.0 pt` thumb on scroll with `750 ms` hold, `12.0 pt` `accent` thumb + `window_bg @ 78%` trough on hover/drag, `5.0 pt` right-edge clearance, `0 Hz` settled idle).
- **`src/style_tokens.rs`**: What `ThemeStyle` (`Tactile`, `Soft`) decides: outlines, shadows, corners, hover and press colors, plus `BoxxyTokens::{hover_on, press_on, lift}`. `build_boxxy_kit_styled()` draws a theme in another style than its own. Widgets take these from the tokens and never write them as numbers.
- **`src/chrome.rs`**: `BoxxyChrome` for `El`. `boxxy_scroll_bar(&tok)` is the overlay scroll bar with an ink outline and the style's corners (GTK's `2 pt` when tactile), which `ScrollBarStyle` can't express. `dialog_layer(&tok)` (or `dialog_scrim` + `dialog_motion` when they belong on different elements) gives a dialog Adwaita's zoom, fade and dimming (`BoxxyTokens::dialog_dim`). Use these for every scroll viewport and dialog.
- **`src/type_scale.rs`**: Shared `TextStyle`s (`TITLE_1`–`TITLE_4`, `HEADING`, `BODY`, `SUBTITLE`, `CAPTION`, `CAPTION_HEADING`, and `em()` for Boxxy CSS `em` sizes) matching GTK at an 11 pt interface font. Sizes are fixed; the window zoom handles the user's font size, so never combine them with `Kit::with_text_scale`. `kit_bridge.rs` also applies them to `Kit::ty` (`ui*`, `small*`).
- **`src/app_theme/`**:
  - **`mod.rs`**: Public re-exports plus `system_theme_pair()` (a theme and its `partner_theme` for Follow System), `effective_app_theme_id[_in]()` and `resolve_effective_app_theme()`.
  - **`colors.rs`**: `AppThemeColors` (18 tokens, `preview_dots()`, `inspectable_tokens()` [14 Store tokens], `all_tokens()` [18 tokens], `with_accent_override()`, `card_is_dark()`, `readable_secondary_and_highlight()`), `ThemeStatusColors` (optional `[status]` colors), `AppThemeDefinition`, `ACCENT_PRESETS`, and `builtin_app_themes()` (`boxxy-dark`, `boxxy-light`).
  - **`style.rs`**: `ThemeStyle`, the optional `style` of `THEME.toml` and `custom.toml`.
  - **`oklch.rs`**: Pure-Rust sRGB ↔ OKLCH math, WCAG luminance & `contrast_fg_for_hex()`, `is_hex_dark()`, `readable_color_on_surface()`, and strict `sanitize_hex_color()`.
  - **`schema.rs`**: Themes v2 `<slug>/{manifest.toml,THEME.toml,custom.toml}` DTOs, SemVer/slug/UUIDv4/relative-path validators, pre-derivation `custom.toml` override merging, 5→18 WCAG derivation, and `load_theme_package_dir()`.
  - **`community.rs`**: `<config_dir>/themes` discovery (`discover_community_themes[_in]`, `resolve_app_theme`), `(mtime, size)` metadata stamp cache (`invalidate_community_theme_cache`, `community_theme_revision`), auto-synced `SEEDED_README`, legacy v1 `.toml` parsing, and symlink-safe `remove_community_theme[_in]()`.
  - **`diagnostics.rs`**: `ThemeDirDiagnostic`, `validate_theme_package_dir()`, and `+doctor` `diagnose_themes_dir()`.
  - **`tests.rs`**: Comprehensive sibling unit test suite for `app_theme/*`.
- **`src/tests.rs`**: Sibling unit test suite for `palettes` and crate root exports.

## Key Invariants
1. **Zero GTK / Adwaita / CSS:** No `AppThemeMode::DefaultGtk`, no CSS string generation, and no GtkSourceView XML generation.
2. **Zero Disk I/O in `view`:** `build_boxxy_kit()` hits an O(1) in-memory `KIT_CACHE` keyed by `(app_theme_id, system_dark while following it, style, accent, community_theme_revision())`; `effective_app_theme_id()` can look at the themes folder, so `view` must not call it; `filter_palettes()` scans compiled static data with zero per-item heap allocations.
3. **Strict Hex Validation:** Every community theme token and accent override passes `sanitize_hex_color()` (opaque 6-digit `#rrggbb`) so external themes can never produce invisible surfaces or invalid colors.
4. **Hybrid Theme Legibility:** `AppThemeColors::card_is_dark()` follows `is_hex_dark(&self.card_bg)` rather than `window_bg`, keeping code/diff blocks and standalone `secondary`/`highlight` text legible even on hybrid light-card / dark-chrome themes.
5. **Cohesive Module Sizes:** Every source file in `crates/themes/src/` stays well under 800 non-test lines, with all unit tests placed in sibling `tests.rs` / `kit_bridge_tests.rs` modules.
