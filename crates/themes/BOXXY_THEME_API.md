# Boxxy Theme Engine & Community Theme API (`BOXXY_THEME_API.md`)

This document is the authoritative specification for the **Boxxy App Theme Engine** (`crates/themes/src/app_theme/` and `resources/themes/boxxy_skeleton.css`). It documents the 4-layer GTK CSS cascade, the official Dark and Light color palettes, the complete `@define-color` variable catalog and every UI component that consumes it, the Shadow vs. Non-Shadow visual hierarchy, the unified HeaderBar button geometry rules, and the `.toml` Community Theme API.

---

## 1. Architecture: Separation of Terminal Palettes & App Chrome

Boxxy decouples **Terminal Palettes** from **Application Chrome Themes**:

- **Terminal Palettes (`crates/themes/src/lib.rs`, `resources/palettes/*.toml`):** Control the terminal canvas foreground/background, cursor, 16 ANSI colors, and `GtkSourceView` XML schemes.
- **Boxxy App Themes (`crates/themes/src/app_theme/`, `resources/themes/boxxy_skeleton.css`):** Style the surrounding application chrome (HeaderBars, Sidebars, Tabs, Popovers, Menus, Preferences, Dialogs, Claw Overlay Drawer, and Buttons) using a 4-layer GTK 4 `CssProvider` cascade.

### The 4-Layer GTK `CssProvider` Cascade

| Layer | GTK Priority | Source | Lifecycle | Responsibility |
| :--- | :--- | :--- | :--- | :--- |
| **Layer 1 (Base)** | `600` (`PRIORITY_APPLICATION`) | `resources/style.css` | Always loaded | Base widget geometry, spacing, layout rules, and fallback `@define-color` tokens for Legacy Adwaita (`AppThemeMode::DefaultGtk`). |
| **Layer 1b (Palette)** | `610` (`PRIORITY_APPLICATION + 10`) | `build.rs` (`generate_gtk_css`) | Loaded when a terminal palette is selected | Terminal-coupled `.terminal-header` and `.claw-drawer` colors when running in Legacy Adwaita mode. |
| **Layer 2 (Skeleton)** | `800` (`PRIORITY_USER`) | `resources/themes/boxxy_skeleton.css` + `resources/themes/boxxy/*.css` | Loaded **only** when `AppThemeMode::Boxxy` is active | Modular neo-brutalist component stylesheets imported via native GTK `@import` (`tokens.css`, `reset.css`, `chrome.css`, `tabs.css`, `sidebar.css`, `buttons.css`, `inputs.css`, `lists-cards.css`, `menus-popovers.css`, `scrollbars.css`, `claw.css`, `dialogs-widgets.css`). Completely unloaded in Legacy Adwaita mode. |
| **Layer 3 (Theme Tokens)** | `810` (`PRIORITY_USER + 10`) | `AppThemeColors::to_gtk_css()` / `generate_adwaita_tokens_css()` | Always loaded (`apply_app_theme`) | In `AppThemeMode::Boxxy`, defines all semantic `@define-color` variables from the active built-in or community `.toml` theme. In `AppThemeMode::DefaultGtk` (Legacy Adwaita), defines only `@boxxy_secondary_*`, `@boxxy_highlight_*`, and `@boxxy_search_match_*` (Iris Lavender `#a594f9` + Solar Amber `#f5b971` in dark / Tangerine `#ff9f43` in light, tracking OS dark/light transitions via `AdwStyleManager`), while leaving surfaces and `@accent_*` bound to native Libadwaita and the OS system accent color. |
| **Layer 4 (Accent Override)** | `820` (`PRIORITY_USER + 20`) | `generate_accent_override_css()` | Loaded when `custom_accent_color` is set in `AppThemeMode::Boxxy` | Overrides `@accent_color`, `@accent_bg_color`, and auto-contrasted `@accent_fg_color` on top of any active Boxxy or Community theme (unloaded in Legacy Adwaita so OS accent colors apply). |

> **Why `PRIORITY_USER` (`800+`)?**
> Libadwaita registers its internal stylesheet and `AdwStyleManager` color definitions above `PRIORITY_APPLICATION` (`600`). Placing Layers 2–4 at `800 / 810 / 820` ensures Boxxy's `@define-color` tokens and neo-brutalist rules cleanly override Libadwaita without ever needing `!important` (which GTK 4's CSS parser does not support).

---

## 2. Official Built-in Palettes (`Boxxy Dark` & `Boxxy Light`)

Boxxy ships with two official built-in themes in `builtin_app_themes()` (`crates/themes/src/app_theme/colors.rs`), featuring a 3-color identity triad (`accent`, `secondary`, `highlight`):

| Token (`AppThemeColors`) | `Boxxy Dark` (`id = "boxxy-dark"`) | `Boxxy Light` (`id = "boxxy-light"`) | Surface / Identity Role |
| :--- | :--- | :--- | :--- |
| `window_bg` | `#1d1d20` (Carbon Dark) | `#ecfafb` (Warm Mint Paper) | Primary window, Preferences content pane, and Claw overlay drawer canvas background. |
| `window_fg` | `#f2f4f2` | `#111418` | Primary text and icon foreground on `window_bg`. |
| `sidebar_bg` | `#2e2e32` (Elevated Slate) | `#ffffff` (Crisp White) | Left sidebar (`Claw`, `Bookmarks`, `Colors`) and Preferences navigation sidebar background. |
| `sidebar_fg` | `#f2f4f2` | `#111418` | Text and icon foreground on `sidebar_bg`. |
| `card_bg` | `#26262a` (Card Surface) | `#ffffff` (Crisp White) | Tactile buttons, unselected tabs, preference `boxed-list` cards, search/text entries, and linked button strips inside menus. |
| `card_fg` | `#f2f4f2` | `#111418` | Text and icon foreground on `card_bg`. |
| `headerbar_bg` | `#1d1d20` | `#ffffff` | Main `.content-header`, `.terminal-header`, and dialog headerbars. |
| `headerbar_fg` | `#f2f4f2` | `#111418` | Text and icon foreground on `headerbar_bg`. |
| `popover_bg` | `#2e2e32` *(matches `sidebar_bg`)* | `#ffffff` *(matches `sidebar_bg`)* | Right-click terminal menu (`popover.terminal-menu`), hamburger menu (`popover.menu`), command palette, search popover, autocomplete popover, and standalone modal dialogs (`@dialog_bg_color`). |
| `popover_fg` | `#f2f4f2` | `#111418` | Text and icon foreground on `popover_bg` and `@dialog_fg_color`. |
| `accent` | `#7ec868` (Peanut Green) | `#00acc1` (Boxxy Cyan) | **Primary interaction:** Selected tabs, active sidebar rows, active `AdwViewSwitcher` buttons, `.suggested-action` buttons, checked switches/checkboxes, focus rings, and `@boxxy_surface_hover`. |
| `accent_fg` | `#0d140a` | `#0d1117` | High-contrast ink text/icons rendered on top of `accent` surfaces. |
| `secondary` | `#7dc4e4` (Sky Slate Cyan) | `#a594f9` (Iris Lavender) | **Supporting identity:** Theme tag pills (`.boxxy-theme-tag-pill`), bookmark variable chips (`.bookmark-var-chip`), task kind badges (`.claw-task-kind-badge`), `.boxxy-badge-secondary`, and `@file` input tags. |
| `secondary_fg` | `#0b1620` | `#111418` | High-contrast ink text/icons rendered on top of solid `secondary` badges. |
| `highlight` | `#f5b971` (Warm Solar Amber) | `#ff9f43` (Tangerine Gold) | **Attention & discovery:** `NEW`/`UPDATED` badges (`.whats-new-badge`, `.boxxy-badge-highlight`), Vibe Mode avatar badge (`.avatar-vibe-badge`), search matches (`.boxxy-search-match`), and `:character` mention tags. |
| `highlight_fg` | `#201407` | `#111418` | High-contrast ink text/icons rendered on top of solid `highlight` badges. |
| `ink_border` | `#050505` | `#111418` | Crisp `2px` neo-brutalist outlines and structural pane dividers (`@boxxy_ink`). |
| `shadow` | `#050505` | `#111418` | Solid offset drop-shadows (`@boxxy_shadow`). |

### Surface Contrast Rule: Why `popover_bg` Matches `sidebar_bg`
In `Boxxy Dark` (and by default in community themes), `popover_bg` (`#2e2e32`) matches `sidebar_bg` (`#2e2e32`) rather than `card_bg` (`#26262a`). This serves two purposes:
1. **Visual Continuity:** Context menus (`popover.terminal-menu`, `popover.menu`) visually match the elevated sidebar surface next to the terminal.
2. **Inner Control Separation:** Grouped horizontal button strips inside menus (`Copy | Copy Link` and the 4 pane split/close buttons in `popover.menu box.linked`) use `@card_bg_color` (`#26262a`), giving them crisp contrast against the `#2e2e32` menu background.

---

## 3. Complete `@define-color` Variable Catalog & Component Mapping

**Rule:** Components must **never** hardcode hex or RGB colors for surfaces, borders, or semantic states. All component stylesheets (`resources/style.css`, `resources/themes/boxxy_skeleton.css`, and inline Rust `CssProvider` rules) must reference the semantic `@define-color` variables below.

### 3.1 Core Surface & Chrome Variables

| CSS `@define-color` Variable | Source Field / Formula | Components Using This Variable |
| :--- | :--- | :--- |
| `@window_bg_color` | `colors.window_bg` | Main window background, Preferences `navigation-split-view > .content-pane`, `.claw-drawer` overlay background, `.osd` / `.terminal-size-osd`, `.bookmark-preview-frame`, `.bookmarks-ai-input`, `.editable-avatar-badge`, `.avatar-sleep-badge`, `.avatar-vibe-badge`, `.terminal-split-container paned > separator`. |
| `@window_fg_color` | `colors.window_fg` | Primary text inside windows, Preferences `.content-pane`, `.claw-drawer`, `.claw-drawer .claw-row`, `.osd`, `.editable-avatar-badge`. |
| `@sidebar_bg_color` | `colors.sidebar_bg` | `.sidebar-toolbar`, `navigation-split-view > .sidebar-pane`, `overlay-split-view > .sidebar-pane`, `.sidebar-pane` (Main sidebar & Preferences category sidebar). |
| `@sidebar_fg_color` | `colors.sidebar_fg` | All text, icons, and `.sidebar-header` inside `.sidebar-pane` and `.sidebar-toolbar`. |
| `@headerbar_bg_color` | `colors.headerbar_bg` | `.terminal-header`, `.content-header`, `adw-dialog headerbar`, `dialog headerbar`, `navigation-split-view > .content-pane headerbar`. |
| `@headerbar_fg_color` | `colors.headerbar_fg` | Titles, buttons, and icons inside `.terminal-header`, `.content-header`, and dialog headerbars. |
| `@card_bg_color` | `colors.card_bg` | Unselected `tabbar tab`, all standard tactile buttons (`headerbar button`, `windowcontrols > button`, `preferencespage button`, `dialog button`, `.claw-drawer button`), `preferencesgroup listbox.boxed-list`, `.card`, `.bookmark-card`, `searchentry`, `entry:not(.flat)`, `.claw-drawer .boxxy-msgbar`, `.claw-drawer frame.view`, `.claw-drawer .viewer-block`, `.claw-drawer .character-btn`, `.claw-status-pill`, `popover.menu box.linked` segmented button strips, `.whats-new-commit-pill`, `.whats-new-stat-tile`, `.diff-slide-drawer`. |
| `@card_fg_color` | `colors.card_fg` | Text, labels, and icons inside all `@card_bg_color` widgets above. |
| `@view_bg_color` / `@view_fg_color` | Aliases to `card_bg` / `card_fg` | Libadwaita scrolled views, text views, and `.claw-drawer .boxxy-msgbar` fallback hover/fill in Layer 1. |
| `@popover_bg_color` / `@dialog_bg_color` | `colors.popover_bg` | `popover > contents`, `popover.menu > contents`, `popover.terminal-menu > contents`, `popover.command-palette > contents`, `popover.search-popover > contents`, `.autocomplete-popover contents`, and standalone `adw::Dialog` / `adw::AlertDialog` sheets (`floating-sheet > sheet`, `bottom-sheet > sheet`, `dialog-host > dialog sheet`). |
| `@popover_fg_color` / `@dialog_fg_color` | `colors.popover_fg` | Menu items (`popover.menu modelbutton`, `popover.terminal-menu modelbutton`), standalone dialog text, and labels inside all popovers. |

### 3.2 Identity Color Triad Variables (`accent`, `secondary`, `highlight`)

| CSS `@define-color` Variable | Source Field / Formula | Components Using This Variable |
| :--- | :--- | :--- |
| `@accent_bg_color` | `colors.accent` (or Layer 4 override) | Selected terminal tab (`tabbar tab:selected`), selected sidebar row (`.navigation-sidebar > row:selected`), active sidebar switcher button (`viewswitcher > button:checked`), active/pressed tactile buttons (`:active`, `:checked`), `button.suggested-action`, hovered popover menu items (`modelbutton:hover`, `box.linked > button.model:hover`), `switch:checked`, `checkbutton check:checked`, `.character-btn.selected-character`, `.editable-avatar-badge:hover`, `.terminal-pane .split-drop-overlay`, `.whats-new-hero` gradient start, `.diff-badge-modified`, `.diff-slide-drawer` border. |
| `@accent_fg_color` | `colors.accent_fg` (or auto-contrasted Layer 4) | High-contrast text and icons inside all `@accent_bg_color` and `@boxxy_surface_hover` surfaces. |
| `@accent_color` | `colors.accent` (or Layer 4 override) | Focus outlines on `searchentry:focus-within` and `entry:focus-within`; `.bookmark-hero-icon`, `.claw-spinner` fallback, `.diff-badge-modified` text. |
| `@boxxy_secondary_bg_color` | `colors.secondary` (Adwaita: `#a594f9` Iris Lavender) | Solid comic fill for `button.secondary-action` (Claw drawer `Okay` button), `.claw-round-phase-work` (`● LAP X/N` counter pill), `.detached-shells-pill` (HeaderBar background shells status pill), `.boxxy-theme-tag-pill`, `.bookmark-var-chip`, `.claw-task-kind-badge`, `.boxxy-badge-secondary`, and `.whats-new-hero` mid gradient stop. |
| `@boxxy_secondary_fg_color` | `colors.secondary_fg` (Adwaita: `#111418`) | High-contrast text/icons on top of `@boxxy_secondary_bg_color` buttons, pills, and chips. |
| `@boxxy_secondary_color` | OKLCH `readable_color_on_surface(secondary, is_card_dark)` | Contrast-clamped standalone text/icon/border color on `@card_bg_color` (used in subtle washes and `GtkTextTag` `@file` / attachment highlighting across both Boxxy and Adwaita). |
| `@boxxy_secondary_subtle` | `alpha(@boxxy_secondary_bg_color, 0.16)` | Translucent secondary wash for Default GTK fallback chips and subtle metadata pills. |
| `@boxxy_highlight_bg_color` | `colors.highlight` (Adwaita Dark: `#f5b971` · Light: `#ff9f43`) | Solid discovery/attention fill for `.claw-round-pip-active` (live active lap capsule), `.whats-new-badge`, `.avatar-vibe-badge`, `.detached-shells-pill.warning`, `.boxxy-badge-highlight`, and `.whats-new-hero` end gradient stop. |
| `@boxxy_highlight_fg_color` | `colors.highlight_fg` (Adwaita Dark: `#201407` · Light: `#111418`) | High-contrast text/icons on top of `@boxxy_highlight_bg_color` badges. |
| `@boxxy_highlight_color` | OKLCH `readable_color_on_surface(highlight, is_card_dark)` | Contrast-clamped standalone discovery text/border color on `@card_bg_color` (used in Default GTK subtle callouts and `GtkTextTag` `:character` mention highlighting across both Boxxy and Adwaita). |
| `@boxxy_highlight_subtle` | `alpha(@boxxy_highlight_bg_color, 0.22)` | Translucent highlight wash for subtle feature callouts. |
| `@boxxy_search_match_bg` / `@boxxy_search_match_fg` | `alpha(@boxxy_highlight_bg_color, 0.32)` / `@card_fg_color` | `.boxxy-search-match` text/list filter match highlight without overpowering surrounding badges. |

### 3.3 Neo-Brutalist Structural & Semantic Status Variables

| CSS `@define-color` Variable | Source Field / Formula | Components Using This Variable |
| :--- | :--- | :--- |
| `@boxxy_ink` | `colors.ink_border` (Layer 1 fallback: `alpha(currentColor, 0.28)`) | `2px solid` outlines on tabs, sidebar rows, tactile buttons, `windowcontrols > button`, `searchentry`, `entry`, `listbox.boxed-list`, `.card`, `popover > contents`, `dialog sheet`, `switch`, `checkbutton check`, `.claw-drawer`, `.claw-status-pill`, `.boxxy-theme-tag-pill`, `.theme-preview-dot`, and `border-right` / `border-bottom` dividers on `.sidebar-pane` and `headerbar`. |
| `@boxxy_shadow` | `colors.shadow` (Layer 1 fallback: `rgba(0, 0, 0, 0.35)`) | Hard-edge offset drop-shadows (`2px 3px 0px`, `3px 4px 0px`, `4px 5px 0px`) on tactile buttons, selected sidebar pills, boxed lists, cards, popovers, and dialogs. |
| `@boxxy_surface_hover` | `mix(@card_bg_color, @accent_bg_color, 0.82)` | Vibrant hover background (82% accent + 18% card, paired with `@accent_fg_color` ink text) for unselected tabs (`tabbar tab:hover:not(:selected)`), unselected sidebar rows (`.navigation-sidebar > row:hover:not(:selected)`), tactile buttons (`:hover`), `.character-btn:hover`, and `.whats-new-stat-tile-btn:hover`. |
| `@destructive_bg_color` / `@error_bg_color` | Dark: `#c01c28` · Light: `#e01b24` | `button.destructive-action`, `.hold-to-confirm-progress`, `progressbar.terminal-progress-bar.error`, `.editable-avatar-remove-badge:hover`, `.diff-ratio-del`. |
| `@destructive_fg_color` / `@error_fg_color` | `#ffffff` | Foreground text/icons inside `button.destructive-action` and `.editable-avatar-remove-badge:hover`. |
| `@destructive_color` / `@error_color` | `card_bg` Dark: `#ff7b63` · Light: `#c01c28` | Inline error text and `.diff-stat-del` (`-R` line deletion counter). Selected from `is_hex_dark(card_bg)` so counters on hybrid-theme cards stay readable. |
| `@warning_bg_color` / `@warning_color` | Bg: `#e5a50a` · Text (`card_bg` Dark / Light): `#f8e45c` / `#ae7b03` | `progressbar.terminal-progress-bar.warning`, `.model-status-warning`, `.boxxy-msgbar .msgbar-status-icon`, `.avatar-sleep-badge`. |
| `@success_bg_color` / `@success_color` | Bg: `#26a269` (Dark) / `#2ec27e` (Light) · Text (`card_bg` Dark / Light): `#8ff0a4` / `#1b8553` | `progressbar.terminal-progress-bar`, `.model-status-success`, `.whats-new-badge`, `.whats-new-hero`, `.diff-badge-created`, `.diff-stat-add` (`+A` line addition counter), `.diff-ratio-add`. |

---

## 4. Visual Hierarchy: Shadow vs. Non-Shadow Decision Matrix

Boxxy intentionally distinguishes between **floating tactile controls** (which cast an offset `@boxxy_shadow` and physically depress by `translate(1px, 1px)` when clicked) and **flush strip/inline controls** (which use crisp `@boxxy_ink` outlines with `box-shadow: none`).

| Component / Selector | Has `@boxxy_shadow`? | Shadow Offset | Rationale |
| :--- | :--- | :--- | :--- |
| **Sidebar & Dialog Switcher Buttons** (`viewswitcher > button`, `stackswitcher > button`, `:checked`) | **Yes** | `2px 3px 0px @boxxy_shadow` | Top-level mode switchers (`Claw`, `Bookmarks`, `Colors` in the sidebar and `Characters` / `Dreams` in Models Selection) sit in spacious headers with inter-button gaps (`2px` / `6px`) and act as tactile physical toggles. |
| **Hero / Advertising CTA Buttons** (`button.pill:not(.flat)`) | **Yes** | `3px 4px 0px @boxxy_shadow` (`4px 5px 0px` on `:hover`) | Primary dialog footer actions (`Done`, `Save`, `Apply`, `Read What's New`, `Cancel`/`Close`) use boxy-rounded `10px` corners, `32px` min-height, and `7px 22px` padding with a slight hover lift (`translate(-1px, -1px)`). |
| **Sidebar & Command Palette Rows** (`.navigation-sidebar > row:selected`, `:hover`, `.menu-open`) | **Yes** | `2px 3px 0px @boxxy_shadow` | Lifts the active or hovered conversation, command palette item, bookmark, or preferences category above the flat list. Depresses to `1px 1px 0px` on `:active`. |
| **Terminal Tabs** (`tabbar tab`, `tabbar tab:selected`) | **No** (`box-shadow: none`) | `none` | Tabs live inside `AdwTabBar`'s compact `28px` strip. Keeping `box-shadow: none` (while retaining the `2px solid @boxxy_ink` outline and `@accent_bg_color` active fill) prevents bottom shadow clipping inside `AdwTabBox` and keeps the tab bar flush. |
| **Standalone Tactile Buttons** (`headerbar button:not(.flat)`, `windowcontrols > button`, `dialog button`, `preferencespage button`, `.claw-drawer button`) | **Yes** | `2px 3px 0px @boxxy_shadow` | Primary interactive buttons. Depress by `translate(1px, 1px)` with `1px 1px 0px @boxxy_shadow` when clicked. |
| **Popover Linked Button Container** (`popover.menu box.linked`) | **Yes (Container only)** | `2px 3px 0px @boxxy_shadow` | The outer segmented bar (`Copy \| Copy Link`, split/close bar) casts a single unified shadow. |
| **Individual Linked Buttons** (`popover.menu box.linked > button.model`) | **No** (`box-shadow: none`) | `none` | Inner segments are separated by `border-right: 2px solid @boxxy_ink` inside the shared container; per-segment shadows would overlap adjacent buttons. |
| **Dropdown & Menu List Rows** (`dropdown > popover.menu > contents listview > row`, `popover.menu modelbutton`) | **On Hover (`2px 2px 0px @boxxy_shadow`)** | `2px 2px 0px @boxxy_shadow` | Hovered menu and dropdown items snap instantly (`transition: none`) into `@accent_bg_color` with a `2px solid @boxxy_ink` border and `2px 2px 0px` offset shadow. |
| **Flat / Embedded Sub-Buttons** (`button.flat`, `tab button.image-button`, `.claw-status-pill button.circular`) | **No** (`box-shadow: none`) | `none` | Embedded close/action icons inside a parent pill or tab that already has its own border. |
| **Search & Text Entries** (`searchentry`, `entry:not(.flat)`) | **Yes** | `2px 2px 0px @boxxy_shadow` (`2px 3px 0px` on focus) | Gives input fields a recessed/tactile card feel. |
| **Preference Boxed Lists** (`.boxed-list`, `.boxed-list-separate`, `preferencesgroup listbox`) | **Yes** | `2px 3px 0px @boxxy_shadow` | Structured `8px`-radius preference groups with a `2px solid @boxxy_ink` frame, recessed `1.5px solid alpha(@boxxy_ink, 0.55)` row grooves, and recessed `@window_bg_color` `row.activatable:hover` states. |
| **Standalone Content Cards** (`.card`, `.bookmark-card`) | **Yes** | `3px 4px 0px @boxxy_shadow` | Large elevated content containers (`border-radius: 8px`). |
| **Scale Sliders & Squared Scrollbars** (`scale > trough > slider`, `scrollbar.overlay-indicator`) | **Yes (Slider) / Inset (Scrollbar)** | `1.5px 2px 0px @boxxy_shadow` | `scale` uses a `24×20px` `@card_fg_color` block grabber (`border-radius: 6px`). Overlay scrollbars reset Libadwaita's negative `-8px` slider margin (`margin: 0; outline-offset: 0;`) and inset the trough (`margin: 3px 5px`) with a `2px`-radius thumb (`6px` rest / `12px` hover) and `inset 0 0 0 1.5px @boxxy_ink` borders so thumbs never overflow or clip at window, dialog, or sidebar edges. |
| **Popovers & Dialog Sheets** (`popover > contents`, `dialog sheet`) | **Yes** | `4px 5px 0px @boxxy_shadow` | Highest elevation layer floating above the window canvas. |

---

## 5. Unified Button, Hover & HeaderBar Geometry Rules

To maintain full compatibility with both **Boxxy Custom Themes** (`AppThemeMode::Boxxy`) and **Legacy Adwaita Themes** (`AppThemeMode::DefaultGtk`) without scattering per-widget stylesheet hacks:

1. **Zero-Lag Hover & State Transitions (`transition: none` Single Source of Truth):**
   - GTK 4 interpolates `background-color` from an opaque accent color back to `transparent` (`rgba(0,0,0,0)`) through dark grey, which causes a noisy Adwaita-like grey trail when sweeping the cursor across rows, menus, or buttons.
   - A single top-level rule in `resources/themes/boxxy_skeleton.css` sets `transition: none` across all interactive chrome (`tabbar tab`, `.navigation-sidebar > row`, `listbox > row`, `listview > row`, `modelbutton`, `button`, `switch`, `scale`, `scrollbar`), ensuring instant, crisp tactile state changes everywhere.
2. **Keep `.ui` XML Files Purely Structural:**
   - `.ui` files in `resources/ui/` declare widget hierarchy, container `spacing`, and semantic classes (`suggested-action`, `destructive-action`, `flat`, `circular`, `boxed-list`, `pill`).
   - Visual styling, padding overrides, and colors belong exclusively in CSS (`resources/style.css` for shared geometry; `resources/themes/boxxy_skeleton.css` for Boxxy tactile chrome).
3. **Single Source of Truth for Standard Button & Menu Item Padding (`min-height: 24px; padding: 5px 12px;`):**
   - Standard tactile buttons (`headerbar button`, `dialog button`, `preferencespage button`, `.claw-drawer button`), action buttons (`.suggested-action`, `.destructive-action`), popover menu text rows (`popover.menu modelbutton`, `popover.terminal-menu modelbutton`), and popover segmented buttons (`popover.menu box.linked > button.model`, `button.image-button.model`) all share **one single CSS rule** in `resources/themes/boxxy_skeleton.css`:
     ```css
     min-height: 24px;
     padding: 5px 12px;
     ```
   - `modelbutton` uses `border: 2px solid transparent` at rest and `border: 2px solid @boxxy_ink` on `:hover` (instead of an inward `outline-offset: -2px`) so its `34px` inner fill height matches `box.linked > button.model` and standard buttons pixel-for-pixel.
   - To make a button explicitly smaller/narrower, apply the `.compact-btn` modifier class (`min-height: 20px; padding: 2px 8px;`) rather than writing one-off per-widget padding rules.
   - For prominent dialog footer CTA buttons (`Done`, `Save`, `Apply`, `Read What's New`, `Cancel`, `Close`), apply the standard Libadwaita `.pill` class: in Default GTK mode it renders as a native Adwaita pill, while in `boxxy_skeleton.css` it renders as a boxy-rounded "advertising CTA" button (`min-height: 26px; min-width: 72px; padding: 6px 22px; border-radius: 10px; box-shadow: 3px 4px 0px @boxxy_shadow;` with `button.pill > label` horizontal margins zeroed so text-only and icon+text `.pill` buttons have identical horizontal padding).
4. **Single Unified Rule for HeaderBar & Preferences Group Icon Buttons:**
   - HeaderBars (both `.content-header` in the main window and `dialog headerbar` in Preferences / dialogs) host two types of square icon buttons: standard `GtkButton.image-button` controls (Sidebar Toggle on the left, Hamburger Menu on the right) and `GtkWindowControls > button` (Minimize, Maximize, Close on the right).
   - By default, Libadwaita adds extra internal padding and a circular badge to `windowcontrols > button > image`.
   - In `resources/themes/boxxy_skeleton.css`, we first strip that inner image padding (`padding: 0; margin: 0; background: transparent;` on `windowcontrols > button > image`), which normalizes both `GtkButton.image-button` and `windowcontrols > button` to the exact same `16×16` inner icon box.
   - Both button types across main and dialog headerbars share **one single CSS sizing rule** (`min-width: 24px; min-height: 24px; padding: 4px 8px;`) with higher specificity than the baseline `headerbar button` and `dialog button` rules (`(0, 6, 2)`), producing an identical `32×32px` square button in both `.content-header` and dialog headerbars.
   - Icon-only buttons inside Preferences groups (`preferencespage preferencesgroup button.image-button`, such as `-` / `+` spin buttons) use `min-width: 24px; min-height: 24px; padding: 4px 6px;` so they render as compact tactile buttons without affecting headerbar close buttons.
5. **Single Source of Truth for Scrollbars & Sidebar Resize Clearance:**
   - Libadwaita's built-in stylesheet sets `margin: -8px; border: 8px solid transparent; outline-offset: -8px;` on `scrollbar > range > trough > slider` (paired with `margin: 8px` on `trough`). If `border: none` and `trough { margin: 0 }` are applied without resetting `slider { margin: 0; outline-offset: 0; }`, `trough` measures `0px` wide while `slider` overflows `8px` past the right edge of `GtkScrolledWindow` — clipping the right half of the scrollbar against window/dialog/sidebar borders while rendering double-width (`16px`) inside padded containers like the What's New dialog.
   - `resources/themes/boxxy_skeleton.css` explicitly resets `margin: 0; padding: 0; border: none; outline: none; outline-offset: 0;` on `scrollbar > range > trough > slider` (including `range.fine-tune`) and sets `margin: 3px 5px;` on vertical troughs (`5px 3px` on horizontal troughs) with a `2px` corner radius and a `6px` rest / `12px` hover/drag thumb.
   - Because vertical scrollbar thumbs sit `5px` inset from the right edge (`[width - 17, width - 5]`), the `4px` `.sidebar-resize-handle` (`[width - 4, width]` in `crates/window/src/ui.rs`) never overlaps the scrollbar thumb, keeping 100% of the thumb grabbable from left to right.

---

## 6. Themes v2 Package API & Legacy v1 `.toml` Compatibility

Users and community authors can install curated **Themes v2** packages directly from **Boxxy Store** (`Preferences → Themes → Browse Store…` / `win.boxxy-store-themes`), or drop `<slug>/` package folders into `~/.config/boxxy-terminal/themes/` (or `$BOXXY_CONFIG_DIR/themes/`). Legacy v1 flat `<slug>.toml` files remain 100% supported (`schema_version = 1`), with Themes v2 `<slug>/` folders taking precedence on slug collision.

### 6.1 Directory Layout & Discovery (`<config_dir>/themes/`)

```text
<config_dir>/themes/
├── README.md                  # Auto-synced Themes v2 quickstart reference
├── legacy-theme.toml          # Legacy v1 flat file (loads as schema_version = 1; flagged by +doctor)
└── <slug>/                    # Themes v2 package folder (lowercase kebab-case, <= 48 chars)
    ├── manifest.toml          # Package metadata, SemVer version, authors, tags & optional palette pairing
    ├── THEME.toml             # Stable UUIDv4 id, display name, mode ("dark" | "light") & [colors]
    ├── custom.toml            # Optional user-local override (preserved across Store updates)
    └── .store-receipt.json    # Written by boxxy-store for provenance & update detection
```

- **Reserved IDs:** `boxxy-dark` and `boxxy-light` are ignored by the community loader and rejected by `boxxy-store` so built-in presets can never be shadowed.
- **Zero-I/O Caching & Live Hot-Reload:** `discover_community_themes()` caches parsed themes keyed by top-level `.toml` and `<slug>/{manifest.toml,THEME.toml,custom.toml}` `(path, mtime, size)` tuples, while `invalidate_community_theme_cache()` forces immediate reload after Boxxy Store install/update/remove.

### 6.2 Themes v2 `manifest.toml`, `THEME.toml` & `custom.toml` Schemas

```toml
# <slug>/manifest.toml
schema_version = 2

[package]
version = "1.0.0"
authors = ["nukeop"]
description = "Soft pastels in baby pink, sky blue, and lemon candy."
license = "MIT"
homepage = "https://example.com/theme"        # Optional (must start with https://)
tags = ["pastel", "pink", "light", "cute"]    # 1..=6 lowercase kebab-case tags (first 3 shown in Preferences)
min_boxxy_version = "0.1.0"                   # Optional SemVer floor

[pairing]                                     # Optional
recommended_palette = "Bauhaus Light"         # Optional built-in terminal ANSI palette hint
```

```toml
# <slug>/THEME.toml
id = "a1b4c720-8e3f-4d19-9c2a-5f6e7d8c9b05"   # Stable UUIDv4 (required in Boxxy Store)
name = "Cotton Candy"
mode = "light"                                # "light" or "dark"

[colors]
# --- REQUIRED (5 fields) ---
window_bg = "#fff5f8"
window_fg = "#1e1b24"
accent    = "#ff7eb6"
secondary = "#7cc6fe"
highlight = "#ffe066"

# --- OPTIONAL (13 fields — automatically derived if omitted) ---
sidebar_bg   = "#fce8ef"   # Defaults to `window_bg`
sidebar_fg   = "#1e1b24"   # Defaults to `window_fg`
card_bg      = "#ffffff"   # Defaults to `window_bg`
card_fg      = "#1e1b24"   # Defaults to `window_fg`
headerbar_bg = "#fce8ef"   # Defaults to `sidebar_bg`
headerbar_fg = "#1e1b24"   # Defaults to `sidebar_fg`
popover_bg   = "#fce8ef"   # Defaults to `sidebar_bg` (matches sidebar surface!)
popover_fg   = "#1e1b24"   # Defaults to `sidebar_fg`
accent_fg    = "#1e1b24"   # Defaults to `contrast_fg_for_hex(accent)` (#ffffff or #111418)
secondary_fg = "#1e1b24"   # Defaults to `contrast_fg_for_hex(secondary)`
highlight_fg = "#1e1b24"   # Defaults to `contrast_fg_for_hex(highlight)`
ink_border   = "#1e1b24"   # Defaults to "#07080c" (dark mode) or "#111418" (light mode)
shadow       = "#1e1b24"   # Defaults to `ink_border`
```

```toml
# <slug>/custom.toml (Optional user-local overrides — preserved across Store updates & excluded from package_sha256)
name = "My Cotton Candy"
mode = "light"

[colors]
# Merged onto THEME.toml [colors] BEFORE running the 18-token derivation chain
accent = "#e95420"
```

*(Legacy v1 single-file `<slug>.toml` themes using `[meta]` + `[colors]` continue to parse via `parse_community_theme_toml()` while `boxxy-terminal +doctor` emits an informational migration warning.)*

### 6.3 Automatic Surface & Foreground Fallback Chain

A valid community theme requires **5 core colors** (`window_bg`, `window_fg`, `accent`, `secondary`, `highlight`). All secondary surfaces, ink borders, and readable foreground tokens derive automatically in `RawThemeColorsToml::resolve_colors()` (`crates/themes/src/app_theme/manifest.rs` & `oklch.rs`):

```text
window_bg ──┬──► sidebar_bg ──┬──► headerbar_bg
            │                 └──► popover_bg
            └──► card_bg

window_fg ──┬──► sidebar_fg ──┬──► headerbar_fg
            │                 └──► popover_fg
            └──► card_fg

accent    ─────► accent_fg    (WCAG linearized relative luminance: Y < 0.22 → #ffffff, >= 0.22 → #111418)
secondary ─────► secondary_fg (WCAG linearized relative luminance)
highlight ─────► highlight_fg (WCAG linearized relative luminance)

mode (is_dark) ► ink_border (#07080c if dark, #111418 if light) ──► shadow
```

### 6.4 Security & Validation (`sanitize_hex_color`)
- Every color string in `[colors]` (and any user `custom_accent_color`) is validated through `sanitize_hex_color(raw: &str) -> Option<String>`.
- Only exact 6-digit (`#RRGGBB`) or opaque 8-digit (`#RRGGBBFF`, normalized to `#rrggbb`) ASCII hexadecimal strings are accepted; translucent/transparent `#RRGGBBAA` strings are rejected so solid surface tokens can never become invisible.
- Any invalid hex or CSS injection attempt (e.g., `#ffffff; @import ...` or arbitrary CSS properties) causes `sanitize_hex_color` to return `None`. If a required field fails validation, the `.toml` file is rejected; if an optional field fails validation, it safely falls back to its derived default.
