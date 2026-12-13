# boxxy-themes Agents & Architecture

## Responsibilities
Palette-driven terminal theme engine and modular Custom Boxxy App Theme engine (`app_theme/{mod,colors,oklch,manifest,community,cascade}.rs` + `color_dot.rs`), with GTK4/Libadwaita/SourceView gated behind `default = ["ui"]` so headless consumers (`boxxy-store --no-default-features` and `boxxy-cli`) share the exact Themes v2 loader, validator, and terminal palette table without linking GTK.
> **Full Specification:** See [`BOXXY_THEME_API.md`](./BOXXY_THEME_API.md) for the complete 4-layer CSS cascade, `Boxxy Dark` / `Boxxy Light` 3-color triad tables (`accent`, `secondary`, `highlight`), `@define-color` variable-to-component mapping, Shadow vs. Non-Shadow matrix, unified button geometry rules, and the **Themes v2 Package API** (`manifest.toml` + `THEME.toml` + `custom.toml`) & legacy `.toml` compatibility.
- **Terminal Palettes:** The terminal palette is the single source of truth for terminal foreground/background, ANSI 16 colors, `.terminal-header` / `.claw-drawer` CSS overrides, and GtkSourceView XML schemes formatted on demand only for the active palette.
- **Custom Boxxy App Themes (`app_theme/`):** Styles the application chrome (Sidebars, Preferences, HeaderBars, Popovers, Dialogs, Buttons, Navigation pills, Tags, and Discovery Badges) independently of the terminal canvas using a 4-layer GTK `CssProvider` cascade:
  1. `resources/style.css` (`PRIORITY_APPLICATION` = 600) — Always-active geometry and Default GTK fallback (including native Adwaita `@define-color` fallbacks for `@boxxy_secondary_*`, `@boxxy_highlight_*`, and `@boxxy_search_match_*`).
  2. `resources/themes/boxxy_skeleton.css` + `resources/themes/boxxy/*.css` (`STYLE_PROVIDER_PRIORITY_USER` = 800) — Modular playful neo-brutalist Boxxy skeleton loaded via native GTK `@import` statements into a single `CssProvider` when `AppThemeMode::Boxxy` is active (`tokens.css`, `reset.css`, `chrome.css`, `tabs.css`, `sidebar.css`, `buttons.css`, `inputs.css`, `lists-cards.css`, `menus-popovers.css`, `scrollbars.css`, `claw.css`, `dialogs-widgets.css`). Auto-bundled into `resources/resources.gresource.xml` by `crates/app/build.rs`.
  3. Theme Color Tokens (`STYLE_PROVIDER_PRIORITY_USER + 10` = 810) — Generated `@define-color` CSS block (including the 3-color identity triad `accent` / `secondary` / `highlight` with OKLCH lightness-clamped standalone colors, derived subtle/search-match tokens, and Libadwaita semantic destructive/warning/success tokens whose foreground contrast follows WCAG `is_hex_dark(card_bg)` and publishes `"boxxy-card-is-dark"` on `gdk::Display::default()` so `boxxy-viewer` syntax highlighting adapts even on hybrid themes) from the two official built-in presets (`boxxy-dark`, `boxxy-light`), **Themes v2** `<slug>/{manifest.toml,THEME.toml}` package folders (with pre-derivation `custom.toml` user overrides and `[pairing].recommended_palette` metadata), or legacy v1 `.toml` files discovered in `boxxy_sys_utils::get_config_dir().join("themes")` (`~/.config/boxxy-terminal/themes/`, with an auto-refreshed `README.md`, mtime/size directory stamp cache, `invalidate_community_theme_cache()`, and `diagnose_themes_dir()` for `+doctor`). In `AppThemeMode::DefaultGtk` (Legacy Adwaita), Layer 3 supplies only `@boxxy_secondary_*`, `@boxxy_highlight_*`, and `@boxxy_search_match_*` (`generate_adwaita_tokens_css`, tracking live OS dark/light switches via `AdwStyleManager::connect_dark_notify`) while leaving surfaces and `@accent_*` bound to native Libadwaita and the OS system accent color. Community themes are strictly validated hex color definitions (`sanitize_hex_color` / `AppThemeColors::sanitize`) so they can never inject arbitrary CSS or break widget geometry.
  4. Custom Accent Color Override (`STYLE_PROVIDER_PRIORITY_USER + 20` = 820) — Optional user accent color override (`@accent_color`, `@accent_bg_color`, and auto-contrasted `@accent_fg_color`), kept independent of `secondary` and `highlight`.
- **`ColorDot` (`color_dot.rs`):** Lightweight `gtk::Widget` subclass that renders circular swatch fills via `GskRoundedRect` in `snapshot()`, eliminating per-dot global `GtkCssProvider` registrations in Preferences.
- **Texture Cache:** Provides centralized texture caching for efficient background image rendering.

## Data Structures

### `PaletteVariantStatic`
A compact statically allocated light-or-dark variant of a palette:
```rust
pub struct PaletteVariantStatic {
    pub background: &'static str,  // hex
    pub foreground: &'static str,
    pub cursor:     &'static str,
    pub colors:     [&'static str; 16],  // ANSI Color0–Color15
}
```

### `ParsedPaletteStatic`
A complete palette generated at compile time:
```rust
pub struct ParsedPaletteStatic {
    pub name: &'static str,   // display name, e.g. "Dracula"
    pub id:   &'static str,   // slug, e.g. "dracula"
    pub light: PaletteVariantStatic,
    pub dark:  PaletteVariantStatic,
}
```

### `TextureCache`
A global thread-safe cache (`Arc<parking_lot::Mutex<HashMap<String, gdk::Texture>>>`) for background images. Ensures that even if multiple terminal tabs use the same high-resolution background image, the texture is only decoded and uploaded to the GPU (VRAM) once.

## Public API

### `list_palettes() -> Vec<ParsedPaletteStatic>`
Enumerates all palettes compiled into the binary via `build.rs`.

### `load_palette(name: &str) -> Option<ParsedPaletteStatic>`
Loads a single palette by exact or normalized display name stored in settings (e.g. "Dracula",
"Adventure Time"). Returns `None` for "System" / "" (pure Adwaita, no custom palette).

### `apply_palette(palette: Option<&ParsedPaletteStatic>, dark_mode: bool)`
Applies GTK/Libadwaita theming derived from the active palette by formatting CSS on demand via `generate_gtk_css` when `(palette.id, dark_mode)` changes (`LAST_PALETTE_KEY`).
- Manages a `thread_local!` `CssProvider` so old providers are removed before the new one is added.
- Passing `None` clears the custom CSS provider.

### `apply_sourceview_palette(buffer: &sourceview5::Buffer, palette: Option<&ParsedPaletteStatic>, dark_mode: bool)`
Formats the active GtkSourceView XML style scheme on demand via `generate_sourceview_xml` (caching written `(id, dark_mode)` pairs in `WRITTEN_SCHEMES`), writes `~/.config/boxxy-terminal/styles/{id}.xml`, and activates it on the buffer.

### Background Image Helpers
- `get_texture_from_path(path: &str) -> Option<gdk::Texture>`: Retrieves a texture from the global cache, loading it from disk if necessary.
- `copy_background_image(src_path: &Path) -> Option<String>`: Copies a user-selected image into `~/.config/boxxy-terminal/backgrounds/` to bypass Flatpak sandbox portal limitations upon application restart.

## Palette File Format (TOML)
Stored in `resources/palettes/*.toml` and parsed at compile-time by `build.rs`:
```toml
[colors.primary]
background = '#282a36'
foreground = '#f8f8f2'

[colors.normal]
black = '#21222c'
# ...
```

## Build Process (`build.rs`)
`build.rs` parses all 889 TOML files in `resources/palettes/` at compile time and generates `OUT_DIR/generated_themes.rs` containing only compact `PaletteVariantStatic` hex color constants (deduplicating identical `light` and `dark` variants into a single `const`) and the static `THEMES` slice — keeping `.rodata` compact instead of baking 1,778 expanded CSS/XML string literals into the binary.

## Design Notes
- No per-theme CSS/XML files shipped with the binary — color tables are baked into compact static structs, while `generate_gtk_css` and `generate_sourceview_xml` format HSL-adjusted strings strictly for the 1 active palette on theme switch.
- `thread_local! { CURRENT_PROVIDER, LAST_PALETTE_KEY }` tracks the active `gtk::CssProvider` for $O(1)$ no-op skips and clean provider replacement.

