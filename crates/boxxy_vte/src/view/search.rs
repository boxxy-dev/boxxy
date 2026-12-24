//! Dual-path viewport search scanner and cache (`SearchViewportCache`) for `TerminalView`.
//!
//! Combines:
//! 1. A zero-regex SIMD `memchr::memmem` fast path for plain literal queries (case-sensitive
//!    UTF-8 or case-insensitive ASCII) so 120 Hz TUI updates incur minimal overhead.
//! 2. A cached compiled `regex::Regex` path for regular expressions, `whole_words` (`\b...\b`),
//!    Vi `*`/`#` word boundaries, and Unicode case-folding.
//! 3. Soft-wrap awareness (`Flags::WRAPLINE`), scanning across wrapped multi-row spans up to
//!    `MAX_VIEWPORT_SEARCH_SPANS` (256) visible matches, with a 2-character passive guard on
//!    `ALT_SCREEN` unless explicitly forced (`FindNext` / `FindPrevious`).
//! 4. Active match (`search_active_bg` Solar Amber `#FF7800`) vs. passive match
//!    (`search_match_bg` Yellow `#F5C211`) distinction.

use regex::{Regex, RegexBuilder};
use rune::{Color, Shape};

use crate::engine::index::{Column, Line, Point};
use crate::engine::selection::SelectionRange;
use crate::engine::term::cell::Flags;
use crate::engine::term::{RenderState, TermMode};

use super::metrics::snap_box_edges;
use super::painter::MAX_VIEWPORT_SEARCH_SPANS;

/// Cached visible search matches keyed on `(generation, display_offset, pattern, literal, case_insensitive, force_alt)`.
#[derive(Default)]
pub struct SearchViewportCache {
    generation: u64,
    display_offset: i32,
    pattern: String,
    literal: Option<String>,
    case_insensitive: bool,
    force_alt_screen: bool,
    matches: Vec<SelectionRange>,
    compiled_regex: Option<(String, bool, Regex)>,
}

impl std::fmt::Debug for SearchViewportCache {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SearchViewportCache")
            .field("generation", &self.generation)
            .field("display_offset", &self.display_offset)
            .field("pattern", &self.pattern)
            .field("literal", &self.literal)
            .field("case_insensitive", &self.case_insensitive)
            .field("match_count", &self.matches.len())
            .finish_non_exhaustive()
    }
}

impl SearchViewportCache {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    pub fn clear(&mut self) {
        self.pattern.clear();
        self.literal = None;
        self.matches.clear();
    }

    #[must_use]
    pub fn cached_matches(&self) -> &[SelectionRange] {
        &self.matches
    }

    /// Resolves up to `MAX_VIEWPORT_SEARCH_SPANS` visible [`SelectionRange`] spans for the
    /// current `state`, reusing cached results in $O(1)$ whenever `(generation, display_offset,
    /// pattern, literal, case_insensitive, force_alt_screen)` are unchanged.
    pub fn resolve<'a>(
        &'a mut self,
        state: &RenderState,
        pattern: &str,
        literal: Option<&str>,
        case_insensitive: bool,
        force_alt_screen: bool,
    ) -> &'a [SelectionRange] {
        if pattern.is_empty() || state.columns == 0 || state.screen_lines == 0 {
            self.clear();
            return &self.matches;
        }

        // Suppress 1-character passive highlight noise on alternate screens (e.g. `btop`/`vim`)
        // unless forced by an explicit `FindNext` / `FindPrevious` jump.
        if state.is_alt_screen && !force_alt_screen {
            let probe = literal.unwrap_or(pattern);
            if probe.chars().nth(1).is_none() {
                self.clear();
                return &self.matches;
            }
        }

        let cache_hit = self.generation == state.generation
            && self.display_offset == state.display_offset
            && self.pattern == pattern
            && self.literal.as_deref() == literal
            && self.case_insensitive == case_insensitive
            && self.force_alt_screen == force_alt_screen;

        if cache_hit {
            return &self.matches;
        }

        self.matches.clear();
        let display_offset = state.display_offset;

        let push_byte_span = |out: &mut Vec<SelectionRange>,
                              byte_to_point: &[Point],
                              start_b: usize,
                              end_b: usize| {
            if end_b <= start_b {
                return;
            }
            if let (Some(&start_pt), Some(&(mut end_pt))) =
                (byte_to_point.get(start_b), byte_to_point.get(end_b - 1))
            {
                let end_row = end_pt.line.0 + display_offset;
                if end_row >= 0
                    && (end_row as usize) < state.screen_lines
                    && end_pt.column.0 + 1 < state.columns
                {
                    let idx = (end_row as usize) * state.columns + end_pt.column.0;
                    if state
                        .cells
                        .get(idx)
                        .is_some_and(|c| c.flags.contains(Flags::WIDE_CHAR))
                    {
                        end_pt.column.0 += 1;
                    }
                }
                out.push(SelectionRange {
                    start: start_pt,
                    end: end_pt,
                    is_block: false,
                });
            }
        };

        let case_sensitive = !case_insensitive;
        let used_simd_literal = if let Some(lit) = literal.filter(|l| !l.is_empty())
            && (case_sensitive || lit.is_ascii())
        {
            let (visible_text, byte_to_point) = build_wrapped_viewport_text(state);
            let needle_len = lit.len();
            if case_sensitive {
                let finder = memchr::memmem::Finder::new(lit.as_bytes());
                for start_b in finder
                    .find_iter(visible_text.as_bytes())
                    .take(MAX_VIEWPORT_SEARCH_MATCHES)
                {
                    push_byte_span(
                        &mut self.matches,
                        &byte_to_point,
                        start_b,
                        start_b + needle_len,
                    );
                }
            } else {
                let needle_lower: Vec<u8> = lit.bytes().map(|b| b.to_ascii_lowercase()).collect();
                let hay_lower: Vec<u8> = visible_text
                    .bytes()
                    .map(|b| b.to_ascii_lowercase())
                    .collect();
                let finder = memchr::memmem::Finder::new(&needle_lower);
                for start_b in finder
                    .find_iter(&hay_lower)
                    .take(MAX_VIEWPORT_SEARCH_MATCHES)
                {
                    push_byte_span(
                        &mut self.matches,
                        &byte_to_point,
                        start_b,
                        start_b + needle_len,
                    );
                }
            }
            true
        } else {
            false
        };

        if !used_simd_literal {
            let re_opt = if let Some((ref prev_pat, prev_ci, ref re)) = self.compiled_regex
                && prev_pat == pattern
                && prev_ci == case_insensitive
            {
                Some(re.clone())
            } else {
                match RegexBuilder::new(pattern)
                    .case_insensitive(case_insensitive)
                    .build()
                {
                    Ok(re) => {
                        self.compiled_regex =
                            Some((pattern.to_string(), case_insensitive, re.clone()));
                        Some(re)
                    }
                    Err(_) => None,
                }
            };

            if let Some(re) = re_opt {
                let (visible_text, byte_to_point) = build_wrapped_viewport_text(state);
                for m in re.find_iter(&visible_text) {
                    if m.end() <= m.start() {
                        continue;
                    }
                    push_byte_span(&mut self.matches, &byte_to_point, m.start(), m.end());
                    if self.matches.len() >= MAX_VIEWPORT_SEARCH_MATCHES {
                        break;
                    }
                }
            }
        }

        self.generation = state.generation;
        self.display_offset = display_offset;
        self.pattern.clear();
        self.pattern.push_str(pattern);
        self.literal = literal.map(std::string::ToString::to_string);
        self.case_insensitive = case_insensitive;
        self.force_alt_screen = force_alt_screen;
        &self.matches
    }
}

const MAX_VIEWPORT_SEARCH_MATCHES: usize = MAX_VIEWPORT_SEARCH_SPANS;

/// Builds a soft-wrap-aware UTF-8 string across the visible viewport together with a 1:1
/// byte-offset-to-grid-[`Point`] map so matches spanning `Flags::WRAPLINE` soft wraps
/// highlight seamlessly across row boundaries.
fn build_wrapped_viewport_text(state: &RenderState) -> (String, Vec<Point>) {
    let cap = state.screen_lines * (state.columns + 1);
    let mut visible_text = String::with_capacity(cap);
    let mut byte_to_point = Vec::with_capacity(cap);
    let display_offset = state.display_offset;

    for row in 0..state.screen_lines {
        let start_idx = row * state.columns;
        let end_idx = start_idx + state.columns;
        let Some(row_cells) = state.cells.get(start_idx..end_idx) else {
            break;
        };
        let grid_line = Line(row as i32 - display_offset);

        for (col, cell) in row_cells.iter().enumerate() {
            if cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                continue;
            }
            let pt = Point::new(grid_line, Column(col));
            let ch = if cell.c == '\0' { ' ' } else { cell.c };
            let start_b = visible_text.len();
            visible_text.push(ch);
            if let Some(zw) = cell.zerowidth() {
                for &zw_c in zw {
                    visible_text.push(zw_c);
                }
            }
            let end_b = visible_text.len();
            byte_to_point.resize(byte_to_point.len() + (end_b - start_b), pt);
        }

        if let Some(last_cell) = row_cells.last()
            && !last_cell.flags.contains(Flags::WRAPLINE)
        {
            visible_text.push('\n');
            byte_to_point.push(Point::new(
                grid_line,
                Column(state.columns.saturating_sub(1)),
            ));
        }
    }

    (visible_text, byte_to_point)
}

/// Returns `true` when `match_range` is the currently active/focused search match
/// (either matching `state.selection_range` from `FindNext`/`FindPrevious`, or containing
/// `state.vi_cursor_point` in Vi mode).
#[inline]
#[must_use]
pub fn is_active_search_match(state: &RenderState, match_range: &SelectionRange) -> bool {
    if state
        .selection_range
        .is_some_and(|sel| sel.start == match_range.start && sel.end == match_range.end)
    {
        return true;
    }
    state.mode.contains(TermMode::VI)
        && state.vi_cursor_point >= match_range.start
        && state.vi_cursor_point <= match_range.end
}

/// Appends snapped search highlight rectangles (including multiline soft-wrapped spans) onto
/// `shape`, painting the active match in `active_bg` (Solar Amber) and passive matches in
/// `passive_bg` (Yellow).
#[allow(clippy::too_many_arguments)]
pub fn append_search_match_rects(
    mut shape: Shape,
    state: &RenderState,
    matches: &[SelectionRange],
    passive_bg: Color,
    active_bg: Color,
    pad: f32,
    char_width: f32,
    char_height: f32,
    scale: f32,
) -> Shape {
    if matches.is_empty() || state.columns == 0 || state.screen_lines == 0 {
        return shape;
    }
    let display_offset = state.display_offset;
    let max_row = state.screen_lines as i32 - 1;

    for m in matches {
        let color = if is_active_search_match(state, m) {
            active_bg
        } else {
            passive_bg
        };
        let start_vis_row = (m.start.line.0 + display_offset).max(0);
        let end_vis_row = (m.end.line.0 + display_offset).min(max_row);
        if start_vis_row > end_vis_row {
            continue;
        }
        for vis_row in start_vis_row..=end_vis_row {
            let grid_line = Line(vis_row - display_offset);
            let s_col = if grid_line == m.start.line {
                m.start.column.0.min(state.columns)
            } else {
                0
            };
            let e_col = if grid_line == m.end.line {
                (m.end.column.0 + 1).min(state.columns)
            } else {
                state.columns
            };
            if e_col <= s_col {
                continue;
            }
            let rect = snap_box_edges(
                pad + s_col as f32 * char_width,
                pad + vis_row as f32 * char_height,
                pad + e_col as f32 * char_width,
                pad + (vis_row + 1) as f32 * char_height,
                scale,
            );
            shape = shape.rect(rect, color);
        }
    }
    shape
}
