# Boxxy Theme Engine, `rune-kit` Bridge & Community Theme API (`BOXXY_THEME_API.md`)

This document is the authoritative specification for the **Boxxy App Theme Engine** (`crates/themes/`). It documents the separation between Terminal ANSI Palettes and App Chrome Themes, the official `Boxxy Dark` and `Boxxy Light` token palettes, the complete `BoxxyTokens` + `rune_kit::Kit` (`Kit::c`, `Kit::elevation`, `Kit::radius`, `Kit::motion`, `Kit::metrics`) mapping, the Shadow vs. Non-Shadow visual hierarchy, unified Rune tactile geometry rules, and the **Themes v2 Package API** (`manifest.toml` + `THEME.toml` + `custom.toml`).

---

## 1. Architecture: Separation of Terminal Palettes & App Chrome

Boxxy decouples **Terminal ANSI Palettes** from **Application Chrome Themes** with **zero GTK / Libadwaita / CSS dependencies**:

- **Terminal ANSI Palettes (`crates/themes/src/palettes.rs`, `resources/palettes/*.toml`):**
  - 889 pre-compiled static `ParsedPaletteStatic` entries (`build.rs` → `$OUT_DIR/generated_themes.rs`).
  - Control the GPU VTE canvas (`boxxy-vte`) background, foreground, cursor, and 16 ANSI colors (`light` and `dark` variants).
  - Zero disk I/O at runtime: `list_palettes()`, `load_palette()`, and `filter_palettes(query)` operate directly on static slices without per-item string allocations.
- **Boxxy App Chrome Themes (`crates/themes/src/app_theme/`, `crates/themes/src/kit_bridge.rs`):**
  - Style the surrounding native Rune application chrome (HeaderBars, Sidebars, `BoxxyTabBar`, Popovers, Menus, `Combobox` / `Select` dropdowns, Preferences, Boxxy Store, Command Palette, Claw Overlay Drawer, `TurnTrace`, and tactile buttons).
  - Legacy GTK / Libadwaita chrome modes are permanently removed (`settings.json` legacy values migrate transparently to `boxxy-dark` / `boxxy-light` + `follow_system_scheme`).

### The `AppThemeDefinition` → `BoxxyTokens` → `rune_kit::Kit` Pipeline

| Stage | Type / Function | Lifecycle & Complexity | Responsibility |
| :--- | :--- | :--- | :--- |
| **1. Effective Theme Resolution** | `resolve_effective_app_theme(app_theme_id, follow_system_scheme, system_dark)` | `(mtime, size)` stamped directory cache + atomic `community_theme_revision()` | Selects `Boxxy Dark` / `Boxxy Light` or a community theme and its partner (honoring `follow_system_scheme`) or loads a Community **Themes v2** `<slug>/` package / legacy v1 `<slug>.toml` file. |
| **2. Global Accent Override** | `AppThemeColors::with_accent_override(hex)` | Pure in-memory WCAG derivation | Overrides `accent` and auto-contrasted `accent_fg` (`#ffffff` or `#111418`) on top of *any* Official or Community theme while leaving `secondary` and `highlight` untouched. |
| **3. Semantic Token Derivation** | `BoxxyTokens::from_theme(def, &colors)` | Pure in-memory OKLCH & sRGB math | Produces all 18 core `Color` tokens, OKLCH-clamped `secondary_readable` / `highlight_readable`, `surface_hover`, `search_match_bg`, hybrid-theme status colors (`card_is_dark`), hard-edge `Shadow` presets, and squared `5 pt`-inset `ScrollBarStyle`. |
| **4. `rune_kit::Kit` Bridge** | `build_boxxy_kit(...)` / `build_boxxy_kit_for_definition(...)` | O(1) `KIT_CACHE` keyed by `(app_theme_id, system_dark while following it, accent, revision)` — zero disk I/O in `view` | Attaches `BoxxyTokens` via `Kit::with_ext` (`boxxy_tokens(&kit)`), maps `Kit::c`, `Kit::elevation`, `Kit::radius`, `Kit::motion`, and `Kit::metrics` (`PopoverMetrics`, `DialogMetrics`, `PopupRowMetrics`, `FieldMetrics`, `CheckboxColors`, `SwitchLook`, `MenuMetrics`, `PopupBackdrop`), and clears `Kit::ring` so zero-blur hard shadows preserve distinct `shadow` colors. |

---

## 2. Official Built-in Palettes (`Boxxy Dark` & `Boxxy Light`)

Boxxy ships with two official built-in themes in `builtin_app_themes()` (`crates/themes/src/app_theme/colors.rs`), featuring a 3-color identity triad (`accent`, `secondary`, `highlight`):

| Token (`AppThemeColors` / `BoxxyTokens`) | `Boxxy Dark` (`id = "boxxy-dark"`) | `Boxxy Light` (`id = "boxxy-light"`) | Surface / Identity Role |
| :--- | :--- | :--- | :--- |
| `window_bg` | `#1d1d20` (Carbon Dark) | `#ecfafb` (Warm Mint Paper) | Primary window, Preferences content pane, recessed input/segmented wells, and Claw overlay drawer canvas background. |
| `window_fg` | `#f2f4f2` | `#111418` | Primary text and icon foreground on `window_bg`. |
| `sidebar_bg` | `#2e2e32` (Elevated Slate) | `#ffffff` (Crisp White) | Left sidebar (`Claw`, `Bookmarks`, `Colors`), Store master pane, and Preferences navigation sidebar background. |
| `sidebar_fg` | `#f2f4f2` | `#111418` | Text and icon foreground on `sidebar_bg`. |
| `card_bg` | `#26262a` (Card Surface) | `#ffffff` (Crisp White) | `TactileButton` rest fill, unselected tabs, `BoxedList` cards, search/text entries, viewer code/diff blocks, and `LinkedStrip` segments inside menus. |
| `card_fg` | `#f2f4f2` | `#111418` | Text and icon foreground on `card_bg`. |
| `headerbar_bg` | `#1d1d20` | `#ffffff` | Main window headerbar, split-pane headers, and modal dialog headerbars. |
| `headerbar_fg` | `#f2f4f2` | `#111418` | Text and icon foreground on `headerbar_bg`. |
| `popover_bg` | `#2e2e32` *(matches `sidebar_bg`)* | `#ffffff` *(matches `sidebar_bg`)* | Context menus, `AppMenu`, `CommandPalette`, `AutocompletePopover`, `rune_kit::Popover` / `Combobox` / `Select` / `Menu` surfaces, and modal dialog sheets. |
| `popover_fg` | `#f2f4f2` | `#111418` | Text and icon foreground on `popover_bg` and modal dialogs. |
| `accent` | `#7ec868` (Peanut Green) | `#00acc1` (Boxxy Cyan) | **Primary interaction:** Selected tabs, active sidebar rows, active mode switcher buttons, `TactileTone::Suggested` buttons, open dropdown triggers, checked switches/checkboxes, focus rings, and `surface_hover`. |
| `accent_fg` | `#0d140a` | `#0d1117` | High-contrast ink text/icons rendered on top of `accent` and `surface_hover` surfaces. |
| `secondary` | `#7dc4e4` (Sky Slate Cyan) | `#a594f9` (Iris Lavender) | **Supporting identity:** Theme `#tag` & `vX.Y.Z` pills, bookmark variable chips, Claw task kind & `● LAP X/N` badges, `TactileTone::Secondary` (Claw `Okay`), and `@file` input pills. |
| `secondary_fg` | `#0b1620` | `#111418` | High-contrast ink text/icons rendered on top of solid `secondary` badges and buttons. |
| `highlight` | `#f5b971` (Warm Solar Amber) | `#ff9f43` (Tangerine Gold) | **Attention & discovery:** `Boxxy Store` / `What's New` / `Update` badges, Vibe Mode avatar badge, active stopwatch lap pips, search matches, and `:character` mention pills. |
| `highlight_fg` | `#201407` | `#111418` | High-contrast ink text/icons rendered on top of solid `highlight` badges and buttons. |
| `ink_border` | `#050505` | `#111418` | Crisp `2.0 pt` (`BOXXY_BORDER_WIDTH`) neo-brutalist outlines and structural pane dividers. |
| `shadow` | `#050505` | `#111418` | Solid zero-blur offset drop-shadows (`hard_shadow(x, y, shadow)`). |

### Curated Accent Override Presets (`ACCENT_PRESETS`)
`Preferences → Themes` exposes 6 canonical presets alongside an interactive custom HSV/Hex `ColorSwatchPicker` and `Default` reset button:
- **Peanut Green:** `#7ec868` (`Boxxy Dark` default)
- **Boxxy Cyan:** `#00acc1` (`Boxxy Light` default)
- **Ember Coral:** `#e87a64`
- **Aurora Violet:** `#a78bfa`
- **Bubblegum Pink:** `#ff7eb6`
- **Solar Amber:** `#f59e0b`

### Surface Contrast Rule: Why `popover_bg` Matches `sidebar_bg`
In `Boxxy Dark` (and by default in community themes), `popover_bg` (`#2e2e32`) matches `sidebar_bg` (`#2e2e32`) rather than `card_bg` (`#26262a`). This serves two purposes:
1. **Visual Continuity:** Floating popovers and menus visually match the elevated sidebar surface next to the terminal.
2. **Inner Control Separation:** Grouped horizontal `LinkedStrip` bars and search inputs inside popovers use `card_bg` (`#26262a`), giving them crisp contrast against the `#2e2e32` popover surface.

---

## 3. Complete `BoxxyTokens` & `rune_kit::Kit` Mapping

**Rule:** UI widgets must **never** hardcode hex or sRGB colors for chrome surfaces, borders, or semantic states. Read `let tok = boxxy_tokens(&kit);` for Boxxy-specific widgets and pass `&kit` into `rune-kit` components.

### 3.1 Derived Triad, Hover, Search & Hybrid-Aware Status Tokens (`BoxxyTokens`)

| `BoxxyTokens` Field | Formula / Derivation | Consumers |
| :--- | :--- | :--- |
| `card_is_dark` | `is_hex_dark(&colors.card_bg)` (`Y < 0.22`) | Governs standalone text legibility on `card_bg` even on hybrid light-card / dark-chrome community themes. |
| `secondary_readable` | `readable_color_on_surface(secondary, card_is_dark)` (OKLCH `L >= 0.74` on dark cards, `L <= 0.52` on light cards) | Standalone `@file` / attachment pill text, `Kit::c.info.fg`, and subtle chip borders on `card_bg`. |
| `secondary_subtle` | `secondary.alpha(0.16)` | Translucent `secondary` wash for metadata chips and `Kit::c.info.bg`. |
| `highlight_readable` | `readable_color_on_surface(highlight, card_is_dark)` | Standalone `:character` mention text and discovery callout text on `card_bg`. |
| `highlight_subtle` | `highlight.alpha(0.22)` | Translucent `highlight` wash for subtle feature callouts. |
| `search_match_bg` / `search_match_fg` | `highlight.alpha(0.32)` / `card_fg` | Filter and search match highlights in lists, Preferences search, and Command Palette. |
| `surface_hover` | `mix_srgb(card_bg, accent, 0.82)` | Vibrant tactile hover surface (`82%` accent + `18%` card, paired with `accent_fg` ink) across unselected tabs, sidebar rows, and tactile buttons. |
| `destructive_bg` / `destructive_fg` / `destructive_text` | Bg: `#c01c28` (dark) / `#e01b24` (light) · Fg: `#ffffff` · Text (`card_is_dark`): `#ff7b63` / `#c01c28` | `TactileTone::Destructive`, hold-to-confirm progress, error banners, and diff `-R` deletion counters. |
| `warning_bg` / `warning_fg` / `warning_text` | Bg: `#e5a50a` · Fg: `#111418` · Text (`card_is_dark`): `#f8e45c` / `#ae7b03` | Warning pills, sleeping agent badges, and model status warnings. |
| `success_bg` / `success_fg` / `success_text` | Bg: `#26a269` (dark) / `#2ec27e` (light) · Fg: `#ffffff` · Text (`card_is_dark`): `#8ff0a4` / `#1b8553` | Terminal progress bars, active/installed badges, and diff `+A` addition counters. |

### 3.2 `rune_kit::Kit` Palette, Elevation, Radius, Motion & `Kit::metrics` Bridge

`build_boxxy_kit_for_definition()` configures `rune_kit::Kit` so first-party `rune-kit` primitives (`Popover`, `Combobox`, `Select`, `Menu`, `Dialog`, `TextInput`, `Checkbox`, `Switch`) render natively in Boxxy's neo-brutalist grammar:

| `Kit` Section | Configured Fields | Boxxy Value |
| :--- | :--- | :--- |
| **Surfaces (`kit.c`)** | `page`, `bg_base`, `bg_deep`, `surface_base` | `tok.window_bg` |
| | `layer_01`, `surface_raised`, `surface_raised_base`, `bg_button_neutral` | `tok.card_bg` |
| | `layer_02`, `surface_float` | `tok.popover_bg` |
| | `layer_03` | `tok.sidebar_bg` |
| | `hover`, `surface_hover`, `surface_raised_hover` | `tok.surface_hover` |
| | `bg_accent`, `bg_contrast`, `bg_icon_button_contrast`, `pressed`, `border_focus` | `tok.accent` (paired with `tok.accent_fg` on `text_contrast`, `icon_contrast`, `submit_fg`, `submit_icon`) |
| | `border_base`, `border_strong`, `border_hover`, `border_active`, `std_border` | `tok.ink_border` |
| **Elevation (`kit.elevation`)** | `raised` | `vec![tok.shadow_card]` (`(3.0, 4.0)`) |
| | `floating`, `overlay`, `md` | `vec![tok.shadow_popover]` (`(4.0, 5.0)`) |
| | `button_neutral`, `button_contrast`, `elements` | `vec![tok.shadow_control]` (`(2.0, 3.0)`) |
| | `with_input(...)` | `vec![tok.shadow_entry]` (`(2.0, 2.0)`) |
| | `kit.ring` | `None` (prevents recoloring zero-blur `tok.shadow` layers to `tok.ink_border`) |
| **Radii (`kit.radius`)** | `xs` / `sm` / `md` / `lg` / `xl` | `2.0` / `4.0` / `8.0` / `10.0` / `12.0 pt` |
| **Motion (`kit.motion`)** | `hover` | `Some((Anim::INSTANT, Anim::INSTANT))` (zero-lag instant hover snap) |
| **Metrics (`kit.metrics`)** | `popover` (`PopoverMetrics`) | `border_width: 2.0`, `border_color: Some(tok.ink_border)` |
| | `popup_backdrop` (`PopupBackdrop`) | `sigma: 0.0`, `fill_alpha: 1.0`, `fill: Some(tok.popover_bg)` |
| | `dialog` (`DialogMetrics`) | `radius: 12.0`, `fill: Some(tok.popover_bg)`, `border_width: 2.0`, `border_color: Some(tok.ink_border)` |
| | `popup_row` (`PopupRowMetrics`) | `height: 30.0`, `radius: 4.0`, `selected_fill: Some(tok.accent.alpha(0.22))` |
| | `menu` (`MenuMetrics`) | `border_width: 2.0`, `standard_inner_border: 2.0`, `border_color: Some(tok.ink_border)`, `fill: Some(tok.popover_bg)` |
| | `field` (`FieldMetrics`) | `height: 32.0`, `large_height: 36.0`, `radius: 8.0`, `focus_width: 2.0`, `focus_offset: -2.0` |
| | `checkbox` (`CheckboxColors`) | `fill: tok.accent`, `border: tok.ink_border`, `mark: tok.accent_fg`, `unchecked_fill: Some(tok.window_bg)`, `unchecked_border: Some(tok.ink_border)`, `border_width: 2.0` |
| | `switch_look` (`SwitchLook`) | `sheen: false`, `knob_depth: false`, `track_border: 2.0`, `track_border_off: tok.ink_border`, `track_border_on: tok.ink_border` |

---

### Styles: Tactile, Soft and Glass

`ThemeStyle` decides shapes, never colors. A theme asks for one with `style`, and **Preferences → Themes → Style** (`Settings::interface_style`) replaces it for every theme. The tables in this document give the tactile values. `crates/themes/src/style_tokens.rs` holds them all. This table has Tactile and Soft; Glass is described below it:

| Token | Tactile | Soft |
| :--- | :--- | :--- |
| `ink_border` | The theme's `ink_border` | Opaque hairline, `window_bg` with 18% `window_fg` |
| `border_width` / `thin_border` | `2.0` / `1.5` | `1.0` / `1.0` |
| `chrome_border` (lines below header bars and beside sidebars) | `2.0` | `0.0` |
| `tab_gap` (between the tabs of a window) | `4.0` | `8.0`, since no outlines add to it |
| `control_border` (buttons, tabs, switches, pills) | `ink_border` | None |
| `panel_border` (lists, cards) | `ink_border` | None |
| `panel(fill, below)` (fill of lists and cards) | `fill` | `fill`, `window_bg`, `card_bg` or a tint of `below`: the first that shows on `below` |
| `field(fill, below)` (fill of text fields) | `fill` | `below` with 12% white, 8% black in light themes |
| `field_border(focused)` | `ink_border`, `accent` with focus | None, `accent` with focus |
| Main window's header bar | `headerbar_bg` | Background of the active terminal pane, or `window_bg` while its Claw drawer is open (`with_header_like`) |
| `control_bg` (buttons, tabs) | `card_bg` | `card_bg` with 14% `card_fg`, 11% in light themes; more if that would not show on one of the theme's surfaces |
| `TactileButton::in_header(fg)` | Like any button | Icon only, filled on hover |
| `trough` (switches, segmented controls) | `window_bg` | `control_bg` |
| `shadow_*`, `lift(x, y)` | Hard offset shadows | Blurred, faint shadows; none on entries and menu rows |
| `press_shift` | `1.0` | `0.0` |
| `surface_hover` / `surface_press` | Accent mix / `accent` | `card_bg` with 10% (7% in light themes) / 18% `card_fg` |
| `menu_hover` | `accent` | `surface_hover` |
| `hover_fg` | `accent_fg` | `card_fg` |
| `hover_on(fill, fg)` / `press_on(fill, fg)` | `surface_hover` / `accent` | `fill` with 10% / 18% `fg` |
| `Kit::radius` | `2 / 4 / 8 / 10 / 12` | `4 / 6 / 9 / 12 / 15` |

**Glass** starts from Soft and changes this:

It follows Apple's guidelines for Liquid Glass as macOS 27 has it: glass is for navigation and controls above the content, never for the content itself, and glass doesn't lie on glass.

- **See-through fills:** `control_bg`, `trough`, `panel()` and `field()` are Soft's colors with some transparency. `see_through()` picks it: a fixed value for dark and for light colors, or more where the text could fall below a contrast of 4.5 over white or black. The theme's own colors stay opaque.
- **Edges:** only raised parts have one, with light at the top and shade at the bottom: `.edge(width, tok.control_edge())`. Lists, cards and text fields have none, as in Soft.
- **Popups, toasts, floating buttons and dialogs** blur what is behind them. A dialog with a sidebar is a `Surface::DialogFrame`, which only blurs, with a `DialogSidebar` and a `DialogContent` in it.
- **Fading:** nothing can blur past a parent that fades. So a glass dialog and its scrim appear on their own, which `.surface()` and `.dialog_scrim()` see to. Any other element between the layer and the dialog needs `.around_dialog(&tok)`, because it would fade in by default. Every dialog has to be a `Surface::Dialog` or `DialogFrame`, and a popup must not be put into a layer that fades.
- **The desktop:** `kit_over_desktop(kit, true)` makes the main window's sidebar see-through. The window is transparent then, so each region paints its own background. The terminal stays solid unless Frosted Glass is on, as in the other styles. Only the compositor's blur makes the sidebar readable, so without it the sidebar is solid too.
- **Without blur** (software rendering, or the system asks for less transparency), `kit_with_blur(kit, cx.blur_allowed())` makes everything solid.
- **Header bar:** continues the terminal and has buttons that are only icons, as in Soft. `Kit::radius` is `5 / 8 / 12 / 15 / 18`.

Snapshots can't show the desktop. The scenes `glass-window-dark`, `glass-window-light`, `glass-dialog-dark` and `glass-dialog-light` paint one.

Widgets must use these tokens instead of fixed numbers. Popups, dialogs, and the code and media cards of the viewer keep `ink_border` (glass popups have a lit edge instead); text fields use `field()` with `field_border()` (`field_border_or` where the tactile outline ignores focus); lists and other cards use `panel_border` with `panel()`, naming the background they are on (`BoxedList::below`); anything filled that can be pressed uses `control_border`, together with `control_bg` unless it has a color of its own. `control_border` can be transparent, so never call `.alpha()` on it. Text on `surface_hover` or `menu_hover` uses `hover_fg`, not `accent_fg`; `accent_fg` is only for text on a solid `accent`.

Sidebars, header bars, popups, dialogs, toasts and floating buttons are drawn with `.surface(&tok, Surface::Popup)` and so on, which sets fill, outline and shadow together (`crates/themes/src/surface.rs`). Widgets never check `tok.style`; what differs between styles has a named token or method.

`BOXXY_STYLE=soft` (or `glass`, `tactile`) and `BOXXY_THEME=<id>` replace the chosen style and theme in the app and in every `--scene`. `crates/scenario_runner/tests/style_rules.rs` finds fixed borders, hard shadows, accent hovers, style checks and directly filled surfaces in UI code.

---

## 4. Visual Hierarchy: Shadow vs. Non-Shadow Decision Matrix

Boxxy distinguishes between **floating tactile controls** (which cast a crisp zero-blur `hard_shadow(x, y, tok.shadow)` and physically depress via `.press_offset(1.0, 1.0)` with `tok.shadow_control_pressed` when clicked) and **flush strip/inline controls** (which use crisp `2.0 pt` `tok.ink_border` outlines with no drop shadow).

| Component / Widget | Has `tok.shadow`? | Shadow Token & Offset | Rationale |
| :--- | :--- | :--- | :--- |
| **Sidebar & Dialog Mode Switcher Buttons** | **Yes** | `shadow_control` `(2.0, 3.0)` | Top-level mode switchers (`Claw`, `Bookmarks`, `Colors` in the sidebar; `Characters` / `Skills` / `Themes` in Store) sit in spacious headers with inter-button gaps and act as physical toggles. |
| **Hero / Dialog CTA Buttons (`PillCtaButton`)** | **Yes** | `shadow_card` `(3.0, 4.0)` → `shadow_pill_hover` `(4.0, 5.0)` on hover | Primary dialog footer actions (`Done`, `Save`, `Apply`, `Install and Apply`) use `10 pt` corners, `32 pt` min-height, and slight hover lift. |
| **Selected / Hovered Sidebar & Command Palette Rows** | **Yes** | `shadow_control` `(2.0, 3.0)` (`(1.0, 1.0)` pressed) | Lifts the active or hovered conversation, command palette item, bookmark, or preferences category above the flat list. |
| **Terminal Tabs (`BoxxyTabBar`)** | **No** | None | Tabs live inside a compact flush `28–32 pt` strip. Keeping shadows off prevents bottom clipping while retaining `2.0 pt` `ink_border` outlines and `accent` active fill. |
| **Standalone Tactile Buttons (`TactileButton`)** | **Yes** | `shadow_control` `(2.0, 3.0)` (`shadow_control_pressed` `(1.0, 1.0)` + `press_offset(1.0, 1.0)`) | Primary interactive buttons across headerbars, dialogs, Preferences, Store, and Claw drawer. |
| **Linked Button Strip (`LinkedStrip`)** | **Container Only** | Outer `shadow_control` `(2.0, 3.0)`; segments none | The outer segmented bar (`Copy \| Copy Link`, split/close bar, filter bar) casts one unified shadow while inner segments separate via `2.0 pt` `ink_border` dividers. |
| **Dropdown & Menu List Rows** | **On Hover** | `shadow_menu_hover` `(2.0, 2.0)` | Hovered menu/dropdown items snap instantly (`Anim::INSTANT`) into `accent` / `surface_hover` without grey interpolation trails. |
| **Flat / Embedded Sub-Buttons (`TactileTone::Flat`)** | **No** | None | Embedded close/edit/eye/trash icons inside a parent row, pill, or tab that already owns an outer frame. |
| **Search & Text Entries (`TextInput`)** | **Yes** | `shadow_entry` `(2.0, 2.0)` | Gives boxed search and form fields a tactile card presence; `.plain()` inputs embedded inside `BoxedEntryRow` / `BoxedPasswordRow` omit the shadow because the parent `BoxedList` owns it. |
| **Boxed Preference Lists (`BoxedList`)** | **Yes** | `shadow_control` `(2.0, 3.0)` | `8 pt`-radius groups with a `2.0 pt` `ink_border` frame and recessed `1.5 pt` `ink_border.alpha(0.55)` row grooves. |
| **Standalone Content Cards** | **Yes** | `shadow_card` `(3.0, 4.0)` | Large elevated content containers (`Viewer` code/diff blocks, Store pairing cards, Bookmark cards). |
| **Sliders & Squared Inset Scrollbars** | **Thumb / Inset** | Slider thumb `(1.5, 2.0)` / Scrollbar `BOXXY_SCROLLBAR_END_INSET` (`5.0 pt`) | Vertical scrollbar tracks (`6 pt` rest / `12 pt` hover, `accent` hover thumb) sit `5.0 pt` inset from the right edge so `4.0 pt` sidebar resize handles never overlap scrollbar thumbs. |
| **Popovers & Modal Dialogs** | **Yes** | `shadow_popover` `(4.0, 5.0)` | Highest elevation layer floating above the window canvas (`popover_bg` + `2.0 pt` `ink_border`). |

---

## 5. Unified Rune Tactile Geometry & Flexbox Rules

1. **Zero-Lag Hover & State Transitions (`Anim::INSTANT`):**
   - `kit.motion.hover` is set globally to `(Anim::INSTANT, Anim::INSTANT)`. Interactive rows, menus, tabs, and tactile buttons snap immediately between rest, `surface_hover`, and `accent` without muddy mid-grey alpha trails, returning immediately to 0 Hz idle when settled.
2. **Standard Tactile Button & HeaderBar Icon Sizing (`boxxy-core-widgets`):**
   - **Standard `TactileButton` (default for every text button):** `min_h(34.0)` (`px(12.0)`, `py(5.0)`), `8.0 pt` radius, `2.0 pt` `ink_border`, `(2.0, 3.0)` `shadow_control`.
   - **Compact `TactileButton::compact_btn()`:** `min_h(24.0)` (`px(8.0)`, `py(2.0)`), `6.0 pt` radius reserved for controls embedded in another frame (glyph buttons, filter chips, status toggles, `Flat` links). Never use it for dialog, toolbar, or footer actions.
   - **Mode Switcher `TactileButton::switcher()`:** `min_h(48.0)` with a `16 pt` icon stacked above a bold `12 pt` label, laid out as equal-width columns (`Claw` / `Bookmarks` / `Colors`).
   - **HeaderBar Icon `TactileButton::header_icon()`:** `40×32 pt` (`HEADER_ICON_WIDTH` × `HEADER_ICON_HEIGHT`) (`16×16 pt` centered SVG/GPA icon), matching across the main window headerbar and all modal dialog close buttons.
   - **Footer / Hero `PillCtaButton`:** `min_h(32.0)` (`px(22.0)`, `py(6.0)`), `10.0 pt` radius, `(3.0, 4.0)` rest shadow lifting to `(4.0, 5.0)` on hover.
3. **Modal Dialog & `BoxedList` Sizing:**
   - **VTE-Scoped Modal Inset:** Modal dialogs rendered over the terminal leave the `46 pt` main HeaderBar unobstructed (`pt(68.0)`, `pb(44.0)`, `px(24.0)`), framed in `12.0 pt` radius `popover_bg` with `2.0 pt` `ink_border` and `shadow_popover`.
   - **`BoxedList` & `BoxedRow`:** `min_h(52.0)`, `px(14.0).py(10.0)`, `13 pt` medium title + `11.5 pt` muted subtitle, separated by `1.5 pt` `ink_border.alpha(0.55)` grooves inside an `8.0 pt`-radius card.
4. **Rune Flexbox & Scroll Discipline:**
   - Rune defaults to `flex-shrink: 0`; every dynamic label, subtitle, badge, or path inside a row or button must carry `.shrink()` / `.truncate*()` so text never bursts `2.0 pt` `ink_border` frames.
   - Every flex column ancestor above a `.grow(..).scroll(..)` viewport must carry `.min_h(0.0)` and bounded height (`.h_full()`).

---

## 6. Themes v2 Package API & Legacy v1 `.toml` Compatibility

Users and community authors can install curated **Themes v2** packages directly from **Boxxy Store** (`Preferences → Themes → Browse Store…`), or drop `<slug>/` package folders into `<config_dir>/themes/` (`~/.config/boxxy-terminal/themes/` or `$BOXXY_CONFIG_DIR/themes/`). Legacy v1 flat `<slug>.toml` files remain 100% supported (`schema_version = 1`), with Themes v2 `<slug>/` folders taking precedence on slug collision.

### 6.1 Directory Layout & Discovery (`<config_dir>/themes/`)

```text
<config_dir>/themes/
├── README.md                  # Auto-synced Themes v2 quickstart reference
├── legacy-theme.toml          # Legacy v1 flat file (loads as schema_version = 1; flagged by +doctor)
└── <slug>/                    # Themes v2 package folder (lowercase kebab-case, <= 48 chars)
    ├── manifest.toml          # Package metadata, SemVer version, authors, tags & optional palette pairing
    ├── THEME.toml             # Stable UUIDv4 id, display name, mode ("dark" | "light") & [colors]
    ├── custom.toml            # Optional user-local override (preserved across Store updates)
    └── .store-receipt.json    # Written by boxxy-store for provenance & SHA-256 update detection
```

- **Reserved IDs (`RESERVED_THEME_SLUGS`):** `boxxy-dark` and `boxxy-light` are ignored by the community loader and rejected by `boxxy-store` and `remove_community_theme()` so built-in presets can never be shadowed or deleted.
- **Zero-I/O Caching & Live Hot-Reload:** `discover_community_themes()` caches parsed themes keyed by `(path, mtime, size)` tuples and bumps `community_theme_revision()`, while `invalidate_community_theme_cache()` forces immediate reload and `KIT_CACHE` invalidation after Boxxy Store install/update/remove.
- **Symlink-Safe Removal:** `remove_community_theme[_in]()` unlinks symlinked theme directories via `fs::remove_file` rather than `fs::remove_dir_all` so external symlink targets are never deleted.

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
tags = ["pastel", "pink", "light", "cute"]    # 1..=6 lowercase kebab-case tags
min_boxxy_version = "0.1.0"                   # Optional SemVer floor

[pairing]                                     # Optional
recommended_palette = "Bauhaus Light"         # Optional built-in terminal ANSI palette hint
partner_theme = "cotton-night"                # Optional slug of the same theme in the other mode
```

```toml
# <slug>/THEME.toml
id = "a1b4c720-8e3f-4d19-9c2a-5f6e7d8c9b05"   # Stable UUIDv4 (required in Boxxy Store)
name = "Cotton Candy"
mode = "light"                                # "light" or "dark"
style = "tactile"                             # Optional: "tactile" (default), "soft" or "glass"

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

[status]                   # Optional, each color on its own; Boxxy's own colors stand in
danger  = "#e01b24"
warning = "#e5a50a"
success = "#2ec27e"
```

```toml
# <slug>/custom.toml (Optional user-local overrides — preserved across Store updates & excluded from package_sha256)
name = "My Cotton Candy"
mode = "light"
style = "soft"

[colors]
# Merged onto THEME.toml [colors] BEFORE running the 18-token derivation chain
accent = "#e95420"

[status]                   # Merged the same way
danger = "#c01c28"
```

- **`partner_theme`:** While `follow_system_scheme` is on, `system_theme_pair()` lets the chosen theme and its partner follow the system when both are installed and have opposite modes. Otherwise Boxxy Dark and Boxxy Light do.
- **`[status]`:** Sets `destructive_*`, `warning_*` and `success_*` in `BoxxyTokens`. Text on the color comes from `contrast_fg_for_hex`, text in the color from `readable_color_on_surface`.
- **`style`:** How controls are drawn, see [Styles](#styles-tactile-soft-and-glass). An unknown value means `tactile`, and `+doctor` warns about it.
- All three came with Boxxy 2.0. The GTK app (1.x) ignores them, so `schema_version` stays 2.

### 6.3 Automatic 5 → 18 Surface & Foreground Derivation Chain

A valid community theme requires only **5 core colors** (`window_bg`, `window_fg`, `accent`, `secondary`, `highlight`). All 13 remaining surface, border, shadow, and WCAG foreground tokens derive automatically in `RawThemeColorsToml::resolve_colors()` (`crates/themes/src/app_theme/schema.rs` & `oklch.rs`):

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

- **4 Signature Preview Dots (`AppThemeColors::preview_dots()`):** `[window_bg, accent, secondary, highlight]`, displayed on every Official, Community, and Store theme row.
- **14 Inspectable Store Swatches (`AppThemeColors::inspectable_tokens()`):** `window_bg`, `window_fg`, `headerbar_bg`, `sidebar_bg`, `card_bg`, `popover_bg`, `accent`, `accent_fg`, `secondary`, `secondary_fg`, `highlight`, `highlight_fg`, `ink_border`, `shadow`.

### 6.4 Security, Validation (`sanitize_hex_color`) & `+doctor` Diagnostics
- Every `[colors]` value (and user `custom_accent_color`) passes `sanitize_hex_color(raw: &str) -> Option<String>`.
- Only exact 6-digit (`#RRGGBB`) or opaque 8-digit (`#RRGGBBFF`, normalized to `#rrggbb`) ASCII hexadecimal strings are accepted; translucent/transparent `#RRGGBBAA` strings are rejected so solid chrome surfaces can never turn invisible.
- `diagnose_themes_dir()` (`crates/themes/src/app_theme/diagnostics.rs`, invoked by `boxxy-terminal +doctor`) validates directory slugs (`<= 48` chars lowercase kebab-case), rejects symlinks and path traversal, checks SemVer versions, enforces `https://` homepages, detects duplicate `UUIDv4` package IDs, warns on unknown `[colors]` keys or mode/luminance mismatches, and flags shadowed or standalone legacy v1 `.toml` files.
