---
name: Boxxy Theme Creator
description: Create or migrate custom Boxxy Themes v2 packages (manifest.toml + THEME.toml) inside the Boxxy themes folder so the user can pick them in Preferences -> Themes.
triggers:
  - theme
  - themes
  - boxxy theme
  - custom theme
  - ghibli
  - color scheme
pinned: false
---
# Boxxy Theme Creator Instructions (Themes v2)

When the user asks you to create, design, customize, or migrate a **Boxxy Theme** (for example: *"create a Boxxy theme that resembles Studio Ghibli coloring"* or *"migrate my old `.toml` theme to Themes v2"*):

## 1. Where to Save the Theme (Themes v2 Folder Layout)
Write a **Themes v2** package folder containing **two** files using `file_write` into:
- `~/.config/boxxy-terminal/themes/<slug>/manifest.toml`
- `~/.config/boxxy-terminal/themes/<slug>/THEME.toml`

*(If `$BOXXY_CONFIG_DIR` is set in the environment, use `$BOXXY_CONFIG_DIR/themes/<slug>/` instead; inside Flatpak without `$BOXXY_CONFIG_DIR`, use `~/.var/app/dev.boxxy.BoxxyTerminal/config/boxxy-terminal/themes/<slug>/`).*

- `<slug>` MUST be lowercase kebab-case (`<= 48` chars, e.g. `ghibli-meadow`, `spirited-away`, `nordic-frost`).
- **Reserved slugs:** Never use `boxxy-dark` or `boxxy-light` (reserved for built-in official themes and skipped by the community loader).
- **Migrating Legacy v1 `<slug>.toml` Themes:** If the user asks to upgrade an existing flat `<slug>.toml` file, read `<slug>.toml`, create `<slug>/manifest.toml` and `<slug>/THEME.toml` with a fresh UUIDv4 `id`, verify with `boxxy-terminal +doctor`, and offer to remove the old shadowed `<slug>.toml` file once confirmed.

## 2. Exact `manifest.toml` & `THEME.toml` Schemas

Boxxy uses a playful **Neo-Brutalist / Tactile Comic UI** skeleton (`2px` crisp ink outlines and hard offset drop-shadows) with a **3-color identity triad** (`accent`, `secondary`, `highlight`). Community themes strictly define validated `#RRGGBB` color tokens:

### File 1: `<slug>/manifest.toml`
```toml
schema_version = 2

[package]
version = "1.0.0"
authors = ["Boxxy Claw"]
description = "Sunlit parchment, meadow greens, summer sky blue, and Calcifer gold."
license = "MIT"
tags = ["ghibli", "warm", "botanical", "light"] # 1..=6 lowercase kebab-case tags

[pairing]
# Optional: suggest an existing built-in terminal ANSI palette name when one pairs naturally
# recommended_palette = "Gruvbox Light"
# Optional: slug of the same theme in the other mode. When both are installed and name each other, Follow System switches between them
# partner_theme = "ghibli-night"
```

### File 2: `<slug>/THEME.toml`
Generate a fresh random UUIDv4 for `id` (e.g. via `uuidgen` or Python `uuid.uuid4()`, or construct a valid version-4 RFC 4122 UUID `xxxxxxxx-xxxx-4xxx-[89ab]xxx-xxxxxxxxxxxx`):
```toml
id = "9b2f7e4a-6c1d-4e38-9a5b-2c3d4e5f6a7b"
name = "Ghibli Meadow"
mode = "light" # MUST be "light" or "dark"
style = "tactile" # Optional: "tactile" (default: ink outlines, hard shadows, accent hovers), "soft" (thin outlines, blurred shadows, quiet hovers; `ink_border` is then derived) or "glass" (like soft, with see-through controls and popups that blur what is behind)

[colors]
# --- Surfaces & Typography ---
window_bg = "#f4f1de"      # Main window, dialogs & Claw drawer canvas (REQUIRED)
window_fg = "#1d261f"      # Primary text color — high contrast against window_bg (REQUIRED)
sidebar_bg = "#eae4c9"     # Left navigation sidebar surface
sidebar_fg = "#1d261f"     # Sidebar text color
card_bg = "#fdf6e2"        # Cards, buttons, inputs, boxed lists, and linked menu strips (must contrast with window_bg and popover_bg!)
card_fg = "#1d261f"        # Text inside cards and buttons
headerbar_bg = "#eae4c9"   # Top headerbar surface (defaults to sidebar_bg if omitted)
headerbar_fg = "#1d261f"   # Headerbar text & icons
popover_bg = "#eae4c9"     # Menus, popovers, dialogs & command palette (matches sidebar_bg so inner card_bg linked buttons pop!)
popover_fg = "#1d261f"     # Popover text (defaults to sidebar_fg if omitted)

# --- 3-Color Identity Triad ---
accent = "#529471"         # Primary interaction: selected tabs/rows, hovered controls, switches, suggested buttons (REQUIRED)
accent_fg = "#111418"      # Text/icons on top of accent & hover surfaces (#111418 for bright/mid fills, #ffffff for deep dark fills)

secondary = "#6baed6"      # Supporting identity: category tag pills, bookmark variable chips, task kind badges, @file tags (REQUIRED)
secondary_fg = "#111418"   # High-contrast text on top of secondary pills (#111418 or #ffffff)

highlight = "#f4a261"      # Attention & discovery: NEW/UPDATED badges, Vibe Mode badge, search matches, :character mentions (REQUIRED)
highlight_fg = "#111418"   # High-contrast text on top of highlight badges (#111418 or #ffffff)

# --- Neo-Brutalist Ink & Shadows ---
ink_border = "#1d261f"     # 2px neo-brutalist outline color (always a deep, crisp dark ink!)
shadow = "#1d261f"         # Hard offset drop-shadow color (usually matches ink_border)

# --- Status Colors (OPTIONAL, leave out to keep Boxxy's own) ---
[status]
danger = "#c0392b"         # Errors and Remove buttons
warning = "#d9a21b"        # Warnings
success = "#3f8f5b"        # Success badges and added lines
```

*(Note: Users can also create an optional `<slug>/custom.toml` later to override individual `[colors]` locally without losing changes across Boxxy Store updates.)*

## 3. Design & Validation Rules (CRITICAL)
1. **Strict Hex Colors Only:** Every value under `[colors]` MUST be a 6-digit hex string starting with `#` (`#RRGGBB`). Never use named colors (`red`), `rgb()`, translucent 8-digit hex, or CSS syntax—invalid strings fail validation.
2. **Coordinate `accent`, `secondary`, and `highlight` Intentionally:**
   - **`accent`:** The hero primary color for active selections and tactile hover surfaces.
   - **`secondary`:** A harmonious companion hue (e.g. cool blue/lavender/teal alongside green or pink) used on tag pills and metadata chips so they don't compete with selected items.
   - **`highlight`:** An energetic discovery/spotlight hue (e.g. warm amber, gold, coral, or neon magenta) for feature badges, Vibe Mode, and search highlights.
   - *(Only intentionally monochromatic themes should reuse gray/neutral values across all three).*
3. **Surface Hierarchy (`window_bg` vs `card_bg` vs `sidebar_bg`/`popover_bg`):**
   - Never make `window_bg`, `card_bg`, and `sidebar_bg` all identical.
   - **CRITICAL:** `popover_bg` MUST match `sidebar_bg` (or be omitted so it defaults to `sidebar_bg`) so context menus and popovers share the sidebar surface while inner segmented buttons (`card_bg`) stand out cleanly inside menus. Never set `popover_bg` to the same color as `card_bg`.
4. **High-Contrast Foregrounds (`accent_fg`, `secondary_fg`, `highlight_fg`) & Mode Consistency:**
   - Pick `#111418` (crisp dark ink) for bright/pastel/mid-tone fills and `#ffffff` (crisp white) for deep, dark saturated fills (such as crimson or navy).
   - Ensure `mode = "dark"` matches dark `window_bg` luminance (`Y < 0.22`) and `mode = "light"` matches light `window_bg` luminance (`Y >= 0.22`).
5. **Crisp Ink Borders (`ink_border` & `shadow`):**
   - Boxxy's neo-brutalist aesthetic relies on dark, high-contrast outlines (`ink_border`) and offset shadows (`shadow`). Even in light or pastel themes, `ink_border` and `shadow` should be a rich dark ink (`#1a1d1a`, `#231917`, `#111418`), never a washed-out light gray.
6. **Verify & Explain How to Test or Share:**
   - If shell tools are available, you can validate the package cleanly with `boxxy-terminal +doctor`.
   - Tell the user the theme is immediately available under **Preferences → Themes → Community Themes** (Boxxy hot-reloads `<config_dir>/themes/` automatically without restarting).
   - Mention that because it is already a valid **Themes v2** package (`manifest.toml` + `THEME.toml`), they can share it with the community by opening a pull request adding `themes/<slug>/` to `https://github.com/boxxy-dev/boxxy-store`.
