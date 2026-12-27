# boxxy-viewer Agents & Architecture

## Responsibilities
Native Rune structured content rendering library for Boxxy Terminal. Transforms Markdown, fenced code blocks, Mermaid diagrams, GFM tables, structured `file_diff` JSON payloads, and media galleries into GPU-rendered Rune `El` trees with zero GTK/Pango dependencies.

## Module Layout
- **`src/parser/`**:
  - `blocks.rs`: `ContentBlock`, `GalleryItem`, `ListItem`, `TableAlignment`, `TableCell`, and `LinkSafetyPolicy`.
  - `markdown.rs`: Streaming-resilient CommonMark/GFM parser (`pulldown-cmark`) with balanced inline tag stacks across image splits and partial streaming EOF boundaries.
  - `gallery.rs`: Zero-allocation fast-path gallery coalescing (`may_have_gallery_candidates` + `coalesce_image_galleries`).
  - `inline.rs`: Single-pass inline markup decoder producing native Rune `(String, Vec<Span>, Vec<Link>)` gated by `LinkSafetyPolicy`.
- **`src/cache.rs`**: Collision-safe `SimpleLru`, `AST_CACHE` (512), `HIGHLIGHT_CACHE` (512), Tier-1 in-memory RGBA thumbnail LRU (96), Tier-2 persistent `<config_dir>/cache/thumbnails/<sha256>.bxt` disk cache, in-flight deduplication (`IN_FLIGHT_THUMBS`), URL/media safety validators, and 5s-bounded `ffmpeg` cover extraction.
- **`src/media.rs`**: Pictures for views. `lookup` only reads memory and notes what is missing; a worker loads it, and `set_media_notifier` tells the app to redraw. Until a notifier is set nothing loads, so headless runs stay deterministic. Failures are kept, not retried on every frame. `insert_media` puts in test pictures.
- **`src/stream.rs`**: Where streamed Markdown can be split, so only the tail is parsed again. Unsafe text (link definitions, HTML, galleries) gets a full parse.
- **`src/highlight.rs`**: `rune-highlights` (190 languages) syntax highlighter + incremental `StreamCodeLexer`, monochrome shell mode, `AUTO_COLLAPSE_CODE_LINES` (`12`), `VIRTUALIZE_LINE_THRESHOLD` (`200`), and global `always_expand_code_blocks` policy.
- **`src/diff.rs`**: `DiffPayload` schema, `PreparedDiff`, `DIFF_CACHE` (128), `rune-highlights` per-side token coloring + word-level emphasis spans, and `SPLIT_WIDTH_THRESHOLD` (`460.0 pt`).
- **`src/view/`**: Rune UI builders.
  - `mod.rs`: `StructuredViewerState`, `structured_viewer_view` and prose. `block_id.rs`: `BlockId`, the path of a block (`[3, 0, 2]`), which keys what the reader opened.
  - `actions.rs`: `ViewerAction` (what was pressed) and `ViewerEffect` (what the app must do: copy, open a link, show pictures or their menu). `chrome.rs`: cards and copy buttons with their tick.
  - `code.rs`, `mermaid.rs` (once the text is complete, a note under the diagram names the lines Rune could not read), `table.rs`, `gallery.rs`, `processes.rs` (`list_processes` results), and `diff/` (`header.rs`, `split.rs`, `compact.rs`).
  - `media_host.rs`: `MediaHost`, the lightbox and the media menu. The app owns one per window and stacks `media_host_view` above everything.
  - `demo.rs`: Sample content.
- **`src/tests.rs`**: Unit and headless Rune `Runtime` tests.

## Rune Invariants
- Never perform disk, network, or subprocess I/O inside `view` functions; disk thumbnail reads/writes and `ffmpeg` cover extraction are async helpers outside the render pass.
- All text labels inside flex rows use `.shrink()` / `.wrap()` explicitly so Rune's default `flex-shrink: 0` never overflows cards.
- Copy ticks end through `tick` / `next_due`; a viewer at rest asks for no frames.
- `LinkSafetyPolicy::RemoteHttpsOnly` strictly restricts links to `https://` and images to `boxxy.dev` / `*.boxxy.dev` / `qfwhesnmixgmczkdnvsu.supabase.co`, disabling `ffmpeg` and local file paths.
- Text uses `boxxy_themes::type_scale` styles matched to the GTK label's CSS class, not hardcoded sizes. Headings multiply the CSS class size by the Pango size, as GTK does, and `diff_em` includes the diff card's own `1.05em`.
