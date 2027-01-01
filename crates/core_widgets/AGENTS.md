# boxxy-core-widgets Agents & Architecture

## Responsibilities
Boxxy's foundational neo-brutalist Rune UI widget library built on top of `rune`, `rune-kit` (`BoxxyTokens`), `boxxy-gpa`, and `boxxy-assets`. Enforces the exact Shadow vs. Non-Shadow visual hierarchy and unified HeaderBar / tactile control geometry from `crates/themes/BOXXY_THEME_API.md`.

## Module Layout
- **`src/tactile.rs`**: Tactile vs. flush primitives:
  - `TactileButton` (`Default`, `Suggested`, `Secondary`, `Highlight`, `Destructive`, `Flat`; roomy `34pt` standard for every text button, `.compact_btn()` only for controls embedded in another frame, `.header_icon()` `40×32pt`, `.icon_only()` `28×28pt` (`ICON_BUTTON_SIZE`), the standard for `−`, `+`, remove and other icon buttons at the end of a row, `2pt` `ink_border`, `(2,3)` hard offset shadow, instant hover snap, `(1,1)` active press depression).
  - `PillCtaButton` (`10pt` radius, `(3,4)` shadow lifting to `(4,5)` on hover).
  - `LinkedStrip` (outer `.border_layout()` + inner `(radius - border_width)` rounded clip, unified `(2,3)` shadow, `2pt` inner `ink_border` dividers, zero per-segment shadows).
  - `BoxedList` & `BoxedRow` (`8pt` radius, `2pt` `ink_border` with `.border_layout()`, inner `6pt` rounded clip, `(2,3)` shadow, transparent resting row fills, recessed `1.5pt` row grooves).
  - `BoxxySwitch` (`46×26pt` neo-brutalist pill toggle track, `2pt` `ink_border` with `.border_layout()`, `18×18pt` circular knob that slides while the track color fades, then rests).
  - `ColorDot` (GPU-painted circular swatch with `2pt` `ink_border` and active ring).
- **`src/labeled_row.rs`**: `labeled_row(row_labels(..), control)`, the line behind `BoxedRow` and every Preferences row. Labels wrap, the control keeps its size, and in a narrow window the control moves below the labels. Build every "text + control" list row with it instead of a hand-written `row()`.
- **`src/dropdown.rs`**: First-party `rune-kit` dropdown wrappers with neo-brutalist triggers (`card_bg` at rest, `accent` when open, `2pt` `ink_border`, `(2,3)` hard shadow, `▾`/`▴` chevron), GTK-parity overlay scrollbars, and root-mounted `Popover` overlay layers (`kit_root`):
  - `BoxxySelect` (`SelectState`, `SelectOption` — non-searchable modal listbox with `Escape` & click-outside close and closed arrow-key stepping; `flat()` drops the trigger's frame, as `AdwComboRow` does).
  - `BoxxyFilterDropdown` (`ComboboxState`, `ComboboxOption` — searchable `El::virtual_rows` combobox handling 889+ items at 0 Hz idle).
- **`src/option_row.rs`**: The option row both dropdowns share (solid accent with `accent_fg` text on the highlight, accent tint and check on the chosen row). A popup has one highlight, moved by whichever of the mouse and the arrow keys was used last; rows never add their own `hover_fill`. Also `option_check`, the `18pt` check mark. Use `option_check` for every checkable popup row instead of a `✓` character or Rune's stock check.
- **`src/dialog_toast.rs`**: `DialogToast`, a short message at the bottom of a dialog (Store and Preferences). The host calls `tick` and wakes at `due`.
- **`src/spinner.rs`**: `boxxy_spinner`, the working indicator of the Claw drawer and the bookmark editor.
- **`src/item_menu.rs`**: The menu behind a sidebar row's `⋮` (`item_menu`, `menu_item`, `rename_item`, `rename_row`), `row_menu_button` for the `⋮` itself, `row_reveal` for what the row shows on hover and while its menu is open, and `EditField`, a text field whose `TextEdit` the app owns.
- **`src/search_field.rs`**: `search_field`, the search above a sidebar list (Bookmarks and conversations).
- **`src/entry_row.rs`**: Libadwaita `AdwEntryRow` & `AdwPasswordEntryRow` parity rows for `BoxedList`:
  - `BoxedEntryRow` & `BoxedPasswordRow` (`PasswordFieldState` — single vertically centered `type_scale::BODY` title when empty & unfocused, transitioning cleanly on click/focus/content to `14pt`-aligned stacked `type_scale::SUBTITLE` caption label above a borderless `.plain()` `rune_kit::TextInput`, trailing Edit `✎` focus button, Reveal `👁` toggle, optional destructive Trash `🗑` button, `Enter` commit, and `Escape` blur/cancel).
- **`src/color_picker.rs`**: `ColorSwatchPicker` & `ColorSwatchPickerState` (`28×28pt` tactile swatch trigger opening an anchored `Popover` wrapping `rune_kit::ColorPicker` + `Hsv` 2D saturation/brightness square, hue slider, `#rrggbb` hex field, and curated preset swatches. `.filled()` shows the color on a whole `40×28pt` trigger, and `.on_reset()` adds a "Use Default" button to the popover).
- **`src/theme_preview.rs`**: Shared zero-image vector `ThemeMiniPreview` (`theme_mini_preview`) rendering miniature Boxxy HeaderBar, Sidebar, 3-color Identity Triad card, and floating bottom-right Popover card (`popover_bg` vs `card_bg`) directly from `AppThemeColors`, in any `ThemeStyle`.
- **`src/portrait.rs`**: `PortraitBanner` (`256×144` `16:9` character card stage), `SidebarPortraitFrame` (`240×135` `16:9` hero banner), and `PortraitImageCache` (2s stat-TTL off-thread `boxxy-assets` WebP/PNG decoder populating mipmapped `rune::Pixels` via `ImageCache::try_rgba_into`, since raw `Pixels::from_rgba` has no mips and pixelates when drawn small, with zero disk I/O inside `view`).
- **`src/autocomplete.rs`**: `AutocompletePopover` (`El::anchored_fit` popup, keyboard `Up`/`Down`/`PageUp`/`PageDown`/`Tab`/`Shift+Tab`/`Enter`/`Escape` navigation that skips disabled rows, a list that scrolls beyond 300 px, cursor splicing, luminance-contrasted badges, and optional icons or avatars. The host scrolls the highlighted row into view with `autocomplete_scroll_key` / `autocomplete_row_key`).
- **`src/avatar.rs`**: `EditableAvatar` (the user's `52pt` picture as a button to change it, with a pen badge, an `×` on hover to remove it, and a spinner while `loading`).
- **`src/avatar_crop.rs`**: `AvatarCropDialog` & `AvatarCropState`: the whole picture with a square to move and resize by its sides, corners, the wheel, the keyboard or a slider, and a round preview. The host passes each `CropAction` to `AvatarCropState::apply`. Create the state on a worker thread, since it scales the picture; saving to `<config_dir>/user/AVATAR.png` also runs on one.
- **`src/slider.rs`**: `tactile_slider`, the slider of Preferences and the cropper.
- **`src/stories.rs`**: Distributed `rune-register` story registry (`CORE_STORIES`, 14 stories) for `--playground` / `--list-stories` plus `widget_gallery_view()` for dark & light `--snap` scenes.
- **`src/tests.rs`**: Unit and headless Rune `Runtime` interaction tests covering every core widget.

## Mandatory Rune Invariants
1. **Zero Disk I/O Inside `view` or `poll`:** `PortraitImageCache::get_cached()` reads only in-memory `Pixels`; file stats and `boxxy-assets` decodes run strictly on background worker threads via `boxxy_sys_utils::runtime().spawn_blocking` (never ambient `tokio::task::spawn_blocking`, which panics on the Rune UI thread).
2. **Flexbox Shrink Discipline:** Every label inside buttons, dropdown triggers, rows, and autocomplete items carries `.shrink()` so long text never overflows neo-brutalist frames.
3. **Zero-Lag Hover Transitions & 0 Hz Idle:** All tactile controls and dropdowns use instant state snaps (`Anim::INSTANT`) and remain 0 Hz idle at rest.
