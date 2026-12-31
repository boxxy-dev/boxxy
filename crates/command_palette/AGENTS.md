# boxxy-command-palette Agents & Architecture

## Responsibilities
Searchable `Ctrl+Shift+P` Command Palette overlay on Rune. Provides the 66 built-in commands: 44 of the 55 `ShortcutId` actions with their live chords (all but the palette itself and the ten tab-number actions, as in GTK), commands without a shortcut such as `Open in Files` and the shader switches, all 13 Preferences category deep-links (`pref.*`), script bookmarks (`bookmark.*`), up to 100 past conversations, `Welcome Screen`, `What's New`, `Boxxy News`, and `Check for Asset Updates`, backed by a tiered lexical + `frizbee` SIMD fuzzy scorer and virtualized `El::virtual_rows` rendering.

## Module Layout
- **`src/catalog.rs`**: Pure-Rust `CommandItem`, `CommandKind`, `PreferencesCategorySpec`, `PREFERENCES_CATEGORIES` (all 13 categories), and `builtin_commands()`.
- **`src/search.rs`**: `IndexedEntry`, `normalize_for_search`, `score_entries` (6-tier lexical scorer + `frizbee` 0-typo / 1-typo fuzzy rescue), and `ranked_visible_indices`.
- **`src/palette.rs`**: `CommandPaletteState`, `CommandPaletteAction`, `CommandActivation`, and `command_palette_view`: a modal whose search field (`TextInput` bound to `query_edit`) keeps the focus, moves the selection with `Up`/`Down`/`PageUp`/`PageDown` and runs it with `Enter`. The host runs the returned `CommandActivation`.
- **`src/tests.rs`**: Unit and headless Rune `Runtime` tests verifying catalog integrity, tiered/fuzzy search ranking, dynamic bookmarks, and scripted `Ctrl+Shift+P` filtering + activation.

## Rune Invariants
- Zero GTK/Libadwaita/GVariant dependencies; action parameters are plain `Option<String>`.
- Virtualized rows (`El::virtual_rows` + `.virtual_rows_version(...)`) sit inside a bounded `.min_h(0.0)` flex column so long bookmark catalogs never stall Frame 1 or scroll.
- Rows are keyed by `CommandItem::row_key`, never by index, so a press cannot run a command that moved into its slot.
- Sizes follow the measured GTK popover: a 478 px card 68 px from the top, 56 px rows and a 260–460 px list that shrinks with the window. Shortcuts are stored as `Chord`s and drawn as one keycap per `Chord::key_labels` entry; never split a label on `+`.
- `set_dynamic_commands` keeps the selected command selected while the palette is open.
- Zero disk/network I/O inside `view`.
- Text uses `boxxy_themes::type_scale` styles matched to the GTK label's CSS class, not hardcoded sizes.
