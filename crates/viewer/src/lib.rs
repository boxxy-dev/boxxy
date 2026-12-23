//! `boxxy-viewer`: Native Rune structured Markdown, 190-language code highlighting,
//! Mermaid diagrams, GFM tables, responsive Split/Compact diffs, and media galleries.

#![forbid(unsafe_code)]

pub mod cache;
pub mod diff;
pub mod highlight;
pub mod media;
pub mod parser;
mod stream;
pub mod view;

#[cfg(test)]
mod tests;

pub use cache::{
    CachedThumbnail, MediaKind, ThumbnailCacheKey, compute_disk_cache_key, decode_disk_cache_blob,
    detect_media_kind, encode_disk_cache_blob, extract_ffmpeg_cover, get_cached_highlight,
    get_cached_thumbnail, get_or_load_thumbnail_dedup, get_or_parse_markdown,
    insert_cached_highlight, insert_cached_thumbnail, is_allowed_link, is_allowed_media_url,
    is_remote_url, load_disk_cached_thumbnail, local_media_path, metadata_signature,
    save_disk_cached_thumbnail,
};
pub use diff::{
    DiffPayload, DiffPayloadCell, DiffPayloadHunk, DiffPayloadKind, DiffPayloadPairRow,
    DiffPayloadSpan, DiffPayloadStats, DiffRowTone, PreparedDiff, PreparedDiffLine, PreparedHunk,
    SPLIT_WIDTH_THRESHOLD, get_or_prepare_diff, prepare_from_payload,
};
pub use highlight::{
    AUTO_COLLAPSE_CODE_LINES, CODE_CHUNK_LINES, HighlightedCode, StreamCodeLexer, SyntaxSpan,
    VIRTUALIZE_LINE_THRESHOLD, always_expand_code_blocks, code_blocks_policy_generation,
    compute_highlighted_code, get_or_highlight_code, is_shell_language, resolve_lang,
    set_always_expand_code_blocks, strip_trailing_fence_newline,
};
pub use parser::blocks::{
    ContentBlock, GalleryItem, LinkSafetyPolicy, ListItem, TableAlignment, TableCell,
};
pub use parser::inline::{DecodedRichText, decode_inline_markup};
pub use parser::markdown::{
    escape_pango, escape_pango_attr, normalize_fence_language, parse_markdown, strip_pango_markup,
    write_escaped_pango, write_escaped_pango_attr,
};
pub use view::{
    BlockId, MediaCommand, MediaHost, StructuredViewerState, ViewerAction, ViewerEffect, ViewerUi,
    demo_viewer_state, media_host_view, process_table, structured_viewer_view,
};
