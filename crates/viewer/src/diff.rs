//! Structured `file_diff` JSON payload schema, `DIFF_CACHE` (128 entries), `rune-highlights`
//! per-line syntax coloring, word-level emphasis metadata, and responsive Split/Compact threshold.

use crate::cache::SimpleLru;
use crate::highlight::{SyntaxSpan, compute_highlighted_code};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::fmt::Write as _;
use std::hash::{Hash, Hasher};
use std::path::Path;
use std::sync::{Arc, LazyLock};

const DIFF_CACHE_CAPACITY: usize = 128;

/// Container width threshold (in logical points) at which `DiffCard` switches between
/// Two-Column Split (`>= 460.0`) and Compact + Slide-Over Original Drawer (`< 460.0`).
pub const SPLIT_WIDTH_THRESHOLD: f32 = 460.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiffPayloadKind {
    Modified,
    Created,
    Binary,
    Unchanged,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffPayloadStats {
    pub added_lines: usize,
    pub removed_lines: usize,
    pub hunk_count: usize,
    pub old_total_lines: usize,
    pub new_total_lines: usize,
    #[serde(default)]
    pub truncated: bool,
    #[serde(default)]
    pub omitted_lines: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffPayloadSpan {
    pub emphasized: bool,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DiffRowTone {
    Context,
    Delete,
    Insert,
    Empty,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffPayloadCell {
    pub line_no: Option<u32>,
    pub kind: DiffRowTone,
    pub spans: Vec<DiffPayloadSpan>,
}

impl DiffPayloadCell {
    #[must_use]
    pub fn plain_text(&self) -> String {
        let cap: usize = self.spans.iter().map(|s| s.text.len()).sum();
        let mut out = String::with_capacity(cap);
        for span in &self.spans {
            out.push_str(&span.text);
        }
        out
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffPayloadPairRow {
    pub left: DiffPayloadCell,
    pub right: DiffPayloadCell,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffPayloadHunk {
    pub header: String,
    pub old_start: u32,
    pub old_count: u32,
    pub new_start: u32,
    pub new_count: u32,
    pub rows: Vec<DiffPayloadPairRow>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiffPayload {
    pub path: String,
    pub language: String,
    pub kind: DiffPayloadKind,
    pub stats: DiffPayloadStats,
    pub hunks: Vec<DiffPayloadHunk>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub preview_images: Vec<(String, String)>,
}

/// A single prepared diff line carrying plain text, syntax color spans, and word-level emphasis ranges.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedDiffLine {
    pub line_no: Option<u32>,
    pub tone: DiffRowTone,
    pub text: String,
    pub syntax_spans: Vec<SyntaxSpan>,
    pub emphasis_ranges: Vec<(u32, u32)>,
}

/// Pre-computed hunk ready for Split or Compact + Slide-Over Original Drawer rendering.
#[derive(Debug, Clone)]
pub struct PreparedHunk {
    pub header: String,
    pub left_lines: Vec<PreparedDiffLine>,
    pub right_lines: Vec<PreparedDiffLine>,
    pub unified_lines: Vec<PreparedDiffLine>,
}

/// Cached, ready-to-render representation of a `DiffPayload`.
#[derive(Debug, Clone)]
pub struct PreparedDiff {
    pub payload: Arc<DiffPayload>,
    pub path: String,
    pub dir_prefix: String,
    pub filename: String,
    pub language: String,
    pub kind: DiffPayloadKind,
    pub stats: DiffPayloadStats,
    pub total_rows: usize,
    pub unified_patch: String,
    pub hunks: Vec<PreparedHunk>,
}

#[derive(PartialEq, Eq)]
struct DiffCacheKey {
    hash: u64,
    is_dark: bool,
    raw: Box<str>,
}

static DIFF_CACHE: LazyLock<Mutex<SimpleLru<DiffCacheKey, Arc<PreparedDiff>>>> =
    LazyLock::new(|| Mutex::new(SimpleLru::new(DIFF_CACHE_CAPACITY)));

fn hash_payload(s: &str, is_dark: bool) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut hasher);
    is_dark.hash(&mut hasher);
    hasher.finish()
}

/// Parses and prepares a `FileDiff` JSON payload, returning a cached `Arc<PreparedDiff>` on hit.
#[must_use]
pub fn get_or_prepare_diff(raw_json: &str, is_dark: bool) -> Option<Arc<PreparedDiff>> {
    let h = hash_payload(raw_json, is_dark);
    if let Some(cached) = DIFF_CACHE
        .lock()
        .get_by(|k| k.hash == h && k.is_dark == is_dark && &*k.raw == raw_json)
    {
        return Some(cached);
    }

    let payload: DiffPayload = serde_json::from_str(raw_json).ok()?;
    let prepared = Arc::new(prepare_from_payload(payload, is_dark));
    DIFF_CACHE.lock().insert(
        DiffCacheKey {
            hash: h,
            is_dark,
            raw: raw_json.into(),
        },
        prepared.clone(),
    );
    Some(prepared)
}

#[must_use]
pub fn prepare_from_payload(payload: DiffPayload, is_dark: bool) -> PreparedDiff {
    let payload_arc = Arc::new(payload);
    let (dir_prefix, filename) = split_path_display(&payload_arc.path);
    let unified_patch = build_unified_patch(&payload_arc);
    let total_rows = payload_arc.hunks.iter().map(|h| h.rows.len()).sum();

    let mut hunks = Vec::with_capacity(payload_arc.hunks.len());
    for hunk in &payload_arc.hunks {
        hunks.push(prepare_hunk(hunk, &payload_arc.language, is_dark));
    }

    PreparedDiff {
        path: payload_arc.path.clone(),
        dir_prefix,
        filename,
        language: payload_arc.language.clone(),
        kind: payload_arc.kind,
        stats: payload_arc.stats.clone(),
        total_rows,
        unified_patch,
        hunks,
        payload: payload_arc,
    }
}

fn prepare_cell_line(cell: &DiffPayloadCell) -> PreparedDiffLine {
    let mut text = String::new();
    let mut emphasis_ranges = Vec::new();
    for span in &cell.spans {
        #[allow(clippy::cast_possible_truncation)]
        let start = text.len() as u32;
        text.push_str(&span.text);
        #[allow(clippy::cast_possible_truncation)]
        let end = text.len() as u32;
        if span.emphasized && end > start {
            emphasis_ranges.push((start, end));
        }
    }
    PreparedDiffLine {
        line_no: cell.line_no,
        tone: cell.kind,
        text,
        syntax_spans: Vec::new(),
        emphasis_ranges,
    }
}

/// Colors one side of a hunk in one go, so that comments and strings may span lines.
fn highlight_side(lines: &mut [PreparedDiffLine], lang: &str, is_dark: bool) {
    let mut code = String::new();
    for line in lines.iter() {
        code.push_str(&line.text);
        code.push('\n');
    }
    let highlighted = compute_highlighted_code(lang, &code, is_dark);
    let mut spans = highlighted.spans.iter().peekable();
    let mut start = 0_u32;
    for line in lines {
        #[allow(clippy::cast_possible_truncation)]
        let end = start + line.text.len() as u32;
        while let Some(span) = spans.peek() {
            if span.start_byte < end && span.end_byte > start {
                let mut part = **span;
                part.start_byte = span.start_byte.max(start) - start;
                part.end_byte = span.end_byte.min(end) - start;
                line.syntax_spans.push(part);
            }
            if span.end_byte > end {
                break;
            }
            spans.next();
        }
        start = end + 1;
    }
}

fn prepare_hunk(hunk: &DiffPayloadHunk, lang: &str, is_dark: bool) -> PreparedHunk {
    let mut left_lines: Vec<_> = hunk
        .rows
        .iter()
        .map(|r| prepare_cell_line(&r.left))
        .collect();
    let mut right_lines: Vec<_> = hunk
        .rows
        .iter()
        .map(|r| prepare_cell_line(&r.right))
        .collect();
    highlight_side(&mut left_lines, lang, is_dark);
    highlight_side(&mut right_lines, lang, is_dark);

    let mut unified_lines = Vec::with_capacity(hunk.rows.len());
    for (left, right) in left_lines.iter().zip(&right_lines) {
        if left.tone == DiffRowTone::Context || right.tone == DiffRowTone::Context {
            unified_lines.push(right.clone());
            continue;
        }
        if left.tone != DiffRowTone::Empty {
            unified_lines.push(left.clone());
        }
        if right.tone != DiffRowTone::Empty {
            unified_lines.push(right.clone());
        }
    }

    PreparedHunk {
        header: hunk.header.clone(),
        left_lines,
        right_lines,
        unified_lines,
    }
}

fn split_path_display(path: &str) -> (String, String) {
    let p = Path::new(path);
    let filename = p
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(path)
        .to_string();
    let dir = p
        .parent()
        .and_then(|d| d.to_str())
        .filter(|d| !d.is_empty())
        .map(|d| format!("{d}/"))
        .unwrap_or_default();
    (dir, filename)
}

fn build_unified_patch(payload: &DiffPayload) -> String {
    let mut out = String::new();
    let _ = writeln!(out, "--- a/{}", payload.path);
    let _ = writeln!(out, "+++ b/{}", payload.path);
    for hunk in &payload.hunks {
        let _ = writeln!(out, "{}", hunk.header);
        for row in &hunk.rows {
            match (row.left.kind, row.right.kind) {
                (DiffRowTone::Context, _) => {
                    let _ = writeln!(out, " {}", row.right.plain_text());
                }
                (DiffRowTone::Delete, DiffRowTone::Empty) => {
                    let _ = writeln!(out, "-{}", row.left.plain_text());
                }
                (DiffRowTone::Empty, DiffRowTone::Insert) => {
                    let _ = writeln!(out, "+{}", row.right.plain_text());
                }
                (DiffRowTone::Delete, DiffRowTone::Insert) => {
                    let _ = writeln!(out, "-{}", row.left.plain_text());
                    let _ = writeln!(out, "+{}", row.right.plain_text());
                }
                _ => {}
            }
        }
    }
    out
}
