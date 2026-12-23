# boxxy-bookmarks Agents & Architecture

## Responsibilities
Manages reusable Bash/Python script bookmarks with `{{{variable}}}` templating (`bookmarks.json` + in-memory script cache + `BOOKMARKS_EVENT_BUS`), and provides native Rune UI components:
- **`BookmarksSidebar`**: The sidebar page: search, rows that run on click, drag to reorder, and the `⋮` menu (Run in New Tab, Edit, Rename, Copy Script, Delete).
- **`BookmarkEditor`**: The dialog for a new or saved bookmark: name, language badge, script (`rune_kit::CodeEditor`) with line numbers, the variables it asks for, and a question before unsaved changes are dropped. "Generate with AI" writes the script from a description.
- **`BookmarkPromptForm`**: Runtime `{{{variable}}}` prompt form wired to `TerminalOverlay` (`OverlayMode::Bookmark`). Produces the rendered script; nothing runs it in a pane yet.

## Module Layout
- **`src/lib.rs`**: `ScriptLanguage`, `Bookmark`, and public re-exports.
- **`src/parser.rs`**: `BookmarkTemplate` (`{{{var}}}` regex parser, comma-separated `render`, and map-based `render_map`).
- **`src/manager.rs`**: `BookmarksManager`, `BookmarkEvent`, `BOOKMARKS_EVENT_BUS`, and unique filename generation. Changes return write errors, swap files in whole, and take `CHANGING`, so they block: call them off the UI thread. `reload` reads everything again after the config folder was reset.
- **`src/sidebar.rs`**: `BookmarkEntry` (its `script` is `None` when the file is missing), `BookmarksSidebarState`, `BookmarksSidebarAction`, `bookmarks_sidebar_view`, and `bookmark_menu_view` / `bookmark_delete_view`, which belong at the root of the window. Keys use the bookmark id, never the index.
- **`src/editor.rs`**: `BookmarkEditorState`, `BookmarkEditorAction`, and `bookmark_editor_view`. The app carries out each `BookmarkEditorRequest` and answers a save with `saved`. Never replace the `TextEdit`s while typing: the caret and undo would be lost. The dialog's bars have fixed heights, because `CodeEditor` needs its height as a number. The whole layer is the modal, so that the discard question is inside it (workaround for [rune#11879](https://github.com/anomalyco/rune/issues/11879)).
- **`src/editor/colors.rs`**: `ScriptColors`, from the terminal palette with the same roles as GTK, or from the app theme when no palette is set.
- **`src/editor/generate.rs`**: The "Generate with AI" popover. The app asks the model and answers with `generated`, which ignores answers to requests this editor did not make. The new script goes in as one edit, so undo brings the old one back.
- **`src/prompt_form.rs`**: `BookmarkPromptState`, `BookmarkPromptAction`, and `bookmark_prompt_view`.
- **`src/tests.rs`**: Unit and headless Rune `Runtime` tests.

## Rune Invariants
- Zero GTK/Libadwaita/GtkSourceView dependencies; syntax highlighting uses `rune-highlights`.
- Zero disk I/O inside `view` or `poll` (scripts read from in-memory `BookmarksManager` cache).
- Text uses `boxxy_themes::type_scale` styles matched to the GTK label's CSS class, not hardcoded sizes. The script uses the terminal's font, size in points and palette: pass them through `BookmarkEditorState::with_font` and `with_palette`.
