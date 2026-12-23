use std::sync::Arc;
use std::{cmp, mem};

use base64::Engine;
use base64::engine::general_purpose::STANDARD as Base64;
use log::{debug, trace};
use unicode_width::UnicodeWidthChar;

use crate::engine::ansi::{
    self, Attr, CharsetIndex, Color, CursorShape, CursorStyle, Handler, Hyperlink, KeyboardModes,
    KeyboardModesApplyBehavior, ModifyOtherKeys, NamedColor, PrivateMode, PromptMark, Rgb,
    StandardCharset,
};
use crate::engine::event::{Event, EventListener};
use crate::engine::grid::Dimensions;
use crate::engine::index::{self, Boundary, Column, Line};
use crate::engine::term::cell::{Cell, Flags};
use crate::engine::term::modes::{ClipboardType, TabStops};
use crate::engine::term::{Osc52, TITLE_STACK_MAX_DEPTH, Term, TermMode};

/// Terminal version for escape sequence reports.
///
/// This returns the current terminal version as a unique number based on boxxy_vte's
/// semver version. The different versions are padded to ensure that a higher semver version will
/// always report a higher version number.
pub(super) fn version_number(mut version: &str) -> usize {
    if let Some(separator) = version.rfind('-') {
        version = &version[..separator];
    }

    let mut version_number = 0;

    let semver_versions = version.split('.');
    for (i, semver_version) in semver_versions.rev().enumerate() {
        let semver_number = semver_version.parse::<usize>().unwrap_or(0);
        version_number += usize::pow(100, i as u32) * semver_number;
    }

    version_number
}

/// Returns `true` if `color` has a perceived luminance below 50% (dark background).
#[inline]
pub fn is_dark_rgb(color: Rgb) -> bool {
    let luma = 0.2126 * (color.r as f32) + 0.7152 * (color.g as f32) + 0.0722 * (color.b as f32);
    luma < 128.0
}

/// Formats the `CSI ? 997 ; Ps n` color scheme report (`1` = dark, `2` = light).
#[inline]
pub fn color_scheme_report(color: Rgb) -> &'static str {
    if is_dark_rgb(color) {
        "\x1b[?997;1n"
    } else {
        "\x1b[?997;2n"
    }
}

/// Formats the `CSI ? 999 ; Ps n` visibility status report (`1` = visible, `2` = not visible).
#[inline]
pub fn visibility_report(visible: bool) -> &'static str {
    if visible {
        "\x1b[?999;1n"
    } else {
        "\x1b[?999;2n"
    }
}

#[inline]
fn is_regional_indicator(c: char) -> bool {
    matches!(c, '\u{1F1E6}'..='\u{1F1FF}')
}

#[inline]
fn is_emoji_modifier(c: char) -> bool {
    matches!(c, '\u{1F3FB}'..='\u{1F3FF}')
}

#[inline]
fn can_widen_with_vs16(c: char) -> bool {
    // Use `unicode-width 0.2.3`'s zero-allocation `char_iter_width` to check
    // exact UAX #11 / UTS #51 emoji-presentation variation sequence width.
    unicode_width::char_iter_width([c, '\u{FE0F}'].into_iter()) == 2
}

impl<T> Term<T> {
    /// Returns the column of the most recently written character cluster on the
    /// current cursor line, stepping back over any `WIDE_CHAR_SPACER`.
    #[inline]
    fn prev_cluster_col(&self) -> Option<Column> {
        let line = self.grid.cursor.point.line;
        let mut col = if self.grid.cursor.input_needs_wrap {
            self.grid.cursor.point.column
        } else if self.grid.cursor.point.column.0 > 0 {
            Column(self.grid.cursor.point.column.0 - 1)
        } else {
            return None;
        };

        if self.grid[line][col].flags.contains(Flags::WIDE_CHAR_SPACER) {
            col.0 = col.0.saturating_sub(1);
        }
        Some(col)
    }

    /// Promotes a 1-column cell at `(line, base_col)` to a 2-column `WIDE_CHAR` +
    /// `WIDE_CHAR_SPACER` pair when a grapheme continuation (such as `VS16`, a second
    /// Regional Indicator, or an emoji modifier) widens the cluster.
    fn widen_cell_at(&mut self, line: Line, base_col: Column)
    where
        T: EventListener,
    {
        let columns = self.columns();
        if self.grid[line][base_col].flags.contains(Flags::WIDE_CHAR)
            || self.grid.cursor.input_needs_wrap
            || base_col.0 + 1 >= columns
            || self.grid.cursor.point.column != base_col + 1
        {
            return;
        }

        if self.mode.contains(TermMode::INSERT) && base_col.0 + 2 < columns {
            let row = &mut self.grid[line][..];
            for col in ((base_col.0 + 1)..(columns - 1)).rev() {
                row.swap(col + 1, col);
            }
        }

        self.grid[line][base_col].flags.insert(Flags::WIDE_CHAR);

        self.grid
            .cursor
            .template
            .flags
            .insert(Flags::WIDE_CHAR_SPACER);
        self.write_at_cursor(' ');
        self.grid
            .cursor
            .template
            .flags
            .remove(Flags::WIDE_CHAR_SPACER);

        if self.grid.cursor.point.column + 1 < columns {
            self.grid.cursor.point.column += 1;
        } else {
            self.grid.cursor.input_needs_wrap = true;
        }

        self.damage
            .damage_line(line.0 as usize, base_col.0, base_col.0 + 1);
    }

    #[inline]
    fn input_str_impl(&mut self, s: &str, mut unreset_row: bool)
    where
        T: EventListener,
    {
        if s.is_empty() {
            if unreset_row {
                let line = self.grid.cursor.point.line;
                let template = self.grid.cursor.template.clone();
                self.grid[line].reset(&template);
            }
            return;
        }

        let columns = self.columns();
        if columns == 0
            || self.mode.contains(TermMode::INSERT)
            || self.grid.cursor.charsets[self.active_charset] != StandardCharset::Ascii
            || self.grid.cursor.template.extra.is_some()
        {
            if unreset_row {
                let line = self.grid.cursor.point.line;
                let template = self.grid.cursor.template.clone();
                self.grid[line].reset(&template);
            }
            for c in s.chars() {
                self.input(c);
            }
            return;
        }

        let line_wrap = self.mode.contains(TermMode::LINE_WRAP);
        let grapheme_clustering = self.mode.contains(TermMode::GRAPHEME_CLUSTERING);
        let fg = self.grid.cursor.template.fg;
        let bg = self.grid.cursor.template.bg;
        let flags = self.grid.cursor.template.flags;

        let mut chars = s.chars();
        while let Some(mut c) = chars.next() {
            if !self.grid.cursor.input_needs_wrap {
                let line = self.grid.cursor.point.line;
                let mut col = self.grid.cursor.point.column.0;
                let (row_cells, row_occ) = self.grid[line].slice_mut_with_occ();

                if unreset_row || col >= *row_occ {
                    let mut prev_has_zwj = false;
                    if grapheme_clustering && col > 0 {
                        let mut prev_c = col - 1;
                        if row_cells[prev_c].flags.contains(Flags::WIDE_CHAR_SPACER) {
                            prev_c = prev_c.saturating_sub(1);
                        }
                        if let Some(extra) = row_cells[prev_c].extra.as_ref() {
                            prev_has_zwj = extra.zerowidth.last() == Some(&'\u{200D}');
                        }
                    }

                    if !prev_has_zwj {
                        let mut pending_char = true;
                        loop {
                            let u = c as u32;
                            if u < 0x80 {
                                let cell = &mut row_cells[col];
                                cell.c = c;
                                cell.fg = fg;
                                cell.bg = bg;
                                cell.flags = flags;
                                if cell.extra.is_some() {
                                    core::hint::cold_path();
                                    cell.extra = None;
                                }
                                col += 1;
                            } else {
                                if grapheme_clustering
                                    && (u == 0xFE0F || (0x1F1E6..=0x1F3FF).contains(&u))
                                    && col > 0
                                {
                                    let prev_is_ri = is_regional_indicator(row_cells[col - 1].c)
                                        || (col >= 2
                                            && row_cells[col - 1]
                                                .flags
                                                .contains(Flags::WIDE_CHAR_SPACER)
                                            && is_regional_indicator(row_cells[col - 2].c));
                                    if u == 0xFE0F || (0x1F3FB..=0x1F3FF).contains(&u) || prev_is_ri
                                    {
                                        break;
                                    }
                                }

                                let width = match fast_char_width(c) {
                                    Some(w) => w,
                                    None => {
                                        if let Some(next_c) = chars.next() {
                                            c = next_c;
                                            continue;
                                        } else {
                                            pending_char = false;
                                            break;
                                        }
                                    }
                                };

                                if width == 1 {
                                    let cell = &mut row_cells[col];
                                    cell.c = c;
                                    cell.fg = fg;
                                    cell.bg = bg;
                                    cell.flags = flags;
                                    if cell.extra.is_some() {
                                        core::hint::cold_path();
                                        cell.extra = None;
                                    }
                                    col += 1;
                                } else if width == 2 {
                                    if col + 1 >= columns {
                                        break;
                                    }
                                    let cell0 = &mut row_cells[col];
                                    cell0.c = c;
                                    cell0.fg = fg;
                                    cell0.bg = bg;
                                    cell0.flags = flags | Flags::WIDE_CHAR;
                                    if cell0.extra.is_some() {
                                        core::hint::cold_path();
                                        cell0.extra = None;
                                    }

                                    let cell1 = &mut row_cells[col + 1];
                                    cell1.c = ' ';
                                    cell1.fg = fg;
                                    cell1.bg = bg;
                                    cell1.flags = flags | Flags::WIDE_CHAR_SPACER;
                                    if cell1.extra.is_some() {
                                        core::hint::cold_path();
                                        cell1.extra = None;
                                    }
                                    col += 2;
                                } else if u != 0x200D && col > 0 {
                                    self.has_any_extra = true;
                                    let mut target_col = col - 1;
                                    if row_cells[target_col]
                                        .flags
                                        .contains(Flags::WIDE_CHAR_SPACER)
                                    {
                                        target_col = target_col.saturating_sub(1);
                                    }
                                    row_cells[target_col].push_zerowidth(c);
                                    if let Some(next_c) = chars.next() {
                                        c = next_c;
                                        continue;
                                    } else {
                                        pending_char = false;
                                        break;
                                    }
                                } else {
                                    break;
                                }
                            }

                            if col >= columns {
                                pending_char = false;
                                break;
                            }
                            if let Some(next_c) = chars.next() {
                                c = next_c;
                            } else {
                                pending_char = false;
                                break;
                            }
                        }

                        if unreset_row {
                            unreset_row = false;
                            let prev_occ = *row_occ;
                            if col < prev_occ {
                                for item in &mut row_cells[col..prev_occ] {
                                    item.c = ' ';
                                    item.fg = Color::Named(NamedColor::Foreground);
                                    item.bg = bg;
                                    item.flags = Flags::empty();
                                    if item.extra.is_some() {
                                        core::hint::cold_path();
                                        item.extra = None;
                                    }
                                }
                            }
                            *row_occ = col.min(columns);
                        } else {
                            *row_occ = (*row_occ).max(col.min(columns));
                        }

                        if col < columns {
                            self.grid.cursor.point.column = Column(col);
                        } else {
                            self.grid.cursor.point.column = Column(columns - 1);
                            self.grid.cursor.input_needs_wrap = line_wrap;
                        }

                        if !pending_char {
                            continue;
                        }
                    }
                }
            }

            if unreset_row {
                unreset_row = false;
                let line = self.grid.cursor.point.line;
                let col = self.grid.cursor.point.column.0;
                let template = self.grid.cursor.template.clone();
                self.grid[line].reset_after(col, &template);
            }
            self.input(c);
        }
    }
}

#[inline(always)]
fn fast_char_width(c: char) -> Option<usize> {
    let u = c as u32;
    if u < 0x80 {
        return Some(1);
    }
    // Fast-path common width-1 Unicode blocks:
    // - Latin-1 Supplement & Latin Extended (U+00A1..=U+02FF, excluding U+00AD soft hyphen)
    // - Greek & Coptic (U+0370..=U+03FF)
    // - Mathematical Operators (U+2200..=U+22FF)
    // - Box Drawing & Block Elements (U+2500..=U+259F)
    if ((0x00A1..=0x02FF).contains(&u) && u != 0x00AD)
        || (0x0370..=0x03FF).contains(&u)
        || (0x2200..=0x22FF).contains(&u)
        || (0x2500..=0x259F).contains(&u)
    {
        return Some(1);
    }
    // Fast-path common width-2 CJK Unified Ideographs & Hangul Syllables
    if (0x4E00..=0x9FFF).contains(&u) || (0xAC00..=0xD7A3).contains(&u) {
        return Some(2);
    }
    c.width()
}

impl<T: EventListener> Handler for Term<T> {
    /// A character to be displayed.
    #[inline]
    fn input(&mut self, c: char) {
        let columns = self.columns();
        if columns == 0 {
            return;
        }

        // Fast path for single ASCII character in standard mode.
        if c.is_ascii() {
            if !self.mode.contains(TermMode::INSERT)
                && self.grid.cursor.charsets[self.active_charset] == StandardCharset::Ascii
                && self.grid.cursor.template.extra.is_none()
            {
                let line_wrap = self.mode.contains(TermMode::LINE_WRAP);
                let mut freshly_scrolled = false;
                if self.grid.cursor.input_needs_wrap {
                    if !line_wrap {
                        self.grid.cursor.input_needs_wrap = false;
                        self.write_at_cursor(c);
                        return;
                    }
                    freshly_scrolled = self.wrapline_keep(1);
                }
                let line = self.grid.cursor.point.line;
                let col = self.grid.cursor.point.column.0;
                let fg = self.grid.cursor.template.fg;
                let bg = self.grid.cursor.template.bg;
                let flags = self.grid.cursor.template.flags;
                let row = &mut self.grid[line];
                if freshly_scrolled || col >= row.occ {
                    let cell = &mut row[Column(col)];
                    cell.c = c;
                    cell.fg = fg;
                    cell.bg = bg;
                    cell.flags = flags;
                    if cell.extra.is_some() {
                        core::hint::cold_path();
                        cell.extra = None;
                    }
                    if col + 1 < columns {
                        self.grid.cursor.point.column.0 = col + 1;
                    } else {
                        self.grid.cursor.input_needs_wrap = line_wrap;
                    }
                    return;
                }
            }
            if self.grid.cursor.input_needs_wrap {
                self.wrapline();
            }
            if self.mode.contains(TermMode::INSERT) && self.grid.cursor.point.column + 1 < columns {
                let line = self.grid.cursor.point.line;
                let col = self.grid.cursor.point.column;
                let row = &mut self.grid[line][..];
                for col in (col.0..(columns - 1)).rev() {
                    row.swap(col + 1, col);
                }
            }
            self.write_at_cursor(c);
            if self.grid.cursor.point.column + 1 < columns {
                self.grid.cursor.point.column += 1;
            } else {
                self.grid.cursor.input_needs_wrap = self.mode.contains(TermMode::LINE_WRAP);
            }
            return;
        }

        // Unicode Grapheme Clustering (DECSET 2027) for non-ASCII sequences:
        // handles ZWJ sequences, VS16 emoji presentation widening, Fitzpatrick
        // skin-tone modifiers, and Regional Indicator flag pairs.
        if self.mode.contains(TermMode::GRAPHEME_CLUSTERING)
            && let Some(prev_col) = self.prev_cluster_col()
        {
            let line = self.grid.cursor.point.line;
            let prev_has_extra = self.grid[line][prev_col].extra.is_some();

            // 1. Continuation after Zero-Width Joiner (U+200D)
            if prev_has_extra
                && self.grid[line][prev_col]
                    .zerowidth()
                    .and_then(|zw| zw.last())
                    == Some(&'\u{200D}')
            {
                self.has_any_extra = true;
                self.grid[line][prev_col].push_zerowidth(c);
                if fast_char_width(c) == Some(2) {
                    self.widen_cell_at(line, prev_col);
                }
                return;
            }

            // 2. Variation Selector-16 (U+FE0F) upgrading text symbol to 2-cell emoji
            if c == '\u{FE0F}' {
                let base_c = self.grid[line][prev_col].c;
                self.has_any_extra = true;
                self.grid[line][prev_col].push_zerowidth(c);
                if can_widen_with_vs16(base_c) {
                    self.widen_cell_at(line, prev_col);
                }
                return;
            }

            // 3. Emoji Fitzpatrick skin-tone modifiers (U+1F3FB..=U+1F3FF)
            if is_emoji_modifier(c) && !self.grid[line][prev_col].c.is_ascii() {
                self.has_any_extra = true;
                self.grid[line][prev_col].push_zerowidth(c);
                self.widen_cell_at(line, prev_col);
                return;
            }

            // 4. Regional Indicator pair forming a 2-column flag (U+1F1E6..=U+1F1FF)
            if is_regional_indicator(c)
                && is_regional_indicator(self.grid[line][prev_col].c)
                && (!prev_has_extra
                    || !self.grid[line][prev_col]
                        .zerowidth()
                        .is_some_and(|zw| zw.iter().copied().any(is_regional_indicator)))
            {
                self.has_any_extra = true;
                self.grid[line][prev_col].push_zerowidth(c);
                self.widen_cell_at(line, prev_col);
                return;
            }
        }

        // Number of cells the char will occupy.
        let width = match fast_char_width(c) {
            Some(width) => width,
            None => return,
        };

        // Handle zero-width characters.
        if width == 0 {
            // Get previous column.
            let mut column = self.grid.cursor.point.column;
            if !self.grid.cursor.input_needs_wrap {
                column.0 = column.saturating_sub(1);
            }

            // Put zerowidth characters over first fullwidth character cell.
            let line = self.grid.cursor.point.line;
            if self.grid[line][column]
                .flags
                .contains(Flags::WIDE_CHAR_SPACER)
            {
                column.0 = column.saturating_sub(1);
            }

            self.has_any_extra = true;
            self.grid[line][column].push_zerowidth(c);
            return;
        }

        // Move cursor to next line.
        let mut freshly_scrolled = false;
        if self.grid.cursor.input_needs_wrap {
            freshly_scrolled = self.wrapline_keep(width);
        }

        // If in insert mode, first shift cells to the right.
        if self.mode.contains(TermMode::INSERT) && self.grid.cursor.point.column + width < columns {
            let line = self.grid.cursor.point.line;
            let col = self.grid.cursor.point.column;
            let row = &mut self.grid[line][..];

            for col in (col.0..(columns - width)).rev() {
                row.swap(col + width, col);
            }
        }

        let line = self.grid.cursor.point.line;
        let col = self.grid.cursor.point.column.0;
        let fast_append = !self.mode.contains(TermMode::INSERT)
            && self.grid.cursor.template.extra.is_none()
            && (freshly_scrolled || col >= self.grid[line].occ);

        if width == 1 {
            if fast_append {
                let fg = self.grid.cursor.template.fg;
                let bg = self.grid.cursor.template.bg;
                let flags = self.grid.cursor.template.flags;
                let cell = &mut self.grid[line][Column(col)];
                cell.c = c;
                cell.fg = fg;
                cell.bg = bg;
                cell.flags = flags;
                if cell.extra.is_some() {
                    core::hint::cold_path();
                    cell.extra = None;
                }
            } else {
                self.write_at_cursor(c);
            }
        } else {
            if col + 1 >= columns {
                if self.mode.contains(TermMode::LINE_WRAP) {
                    // Insert placeholder before wide char if glyph does not fit in this row.
                    self.grid
                        .cursor
                        .template
                        .flags
                        .insert(Flags::LEADING_WIDE_CHAR_SPACER);
                    self.write_at_cursor(' ');
                    self.grid
                        .cursor
                        .template
                        .flags
                        .remove(Flags::LEADING_WIDE_CHAR_SPACER);
                    freshly_scrolled = self.wrapline_keep(2);
                } else {
                    // Prevent out of bounds crash when linewrapping is disabled.
                    self.grid.cursor.input_needs_wrap = false;
                    return;
                }
            }

            let line = self.grid.cursor.point.line;
            let col = self.grid.cursor.point.column.0;
            if !self.mode.contains(TermMode::INSERT)
                && self.grid.cursor.template.extra.is_none()
                && (freshly_scrolled || col >= self.grid[line].occ)
                && col + 1 < columns
            {
                let fg = self.grid.cursor.template.fg;
                let bg = self.grid.cursor.template.bg;
                let flags = self.grid.cursor.template.flags;
                let pair = &mut self.grid[line][Column(col)..Column(col + 2)];
                pair[0].c = c;
                pair[0].fg = fg;
                pair[0].bg = bg;
                pair[0].flags = flags | Flags::WIDE_CHAR;
                if pair[0].extra.is_some() {
                    core::hint::cold_path();
                    pair[0].extra = None;
                }
                pair[1].c = ' ';
                pair[1].fg = fg;
                pair[1].bg = bg;
                pair[1].flags = flags | Flags::WIDE_CHAR_SPACER;
                if pair[1].extra.is_some() {
                    core::hint::cold_path();
                    pair[1].extra = None;
                }
                self.grid.cursor.point.column.0 = col + 1;
            } else {
                // Write full width glyph to current cursor cell.
                self.grid.cursor.template.flags.insert(Flags::WIDE_CHAR);
                self.write_at_cursor(c);
                self.grid.cursor.template.flags.remove(Flags::WIDE_CHAR);

                // Write spacer to cell following the wide glyph.
                self.grid.cursor.point.column += 1;
                self.grid
                    .cursor
                    .template
                    .flags
                    .insert(Flags::WIDE_CHAR_SPACER);
                self.write_at_cursor(' ');
                self.grid
                    .cursor
                    .template
                    .flags
                    .remove(Flags::WIDE_CHAR_SPACER);
            }
        }

        if self.grid.cursor.point.column + 1 < columns {
            self.grid.cursor.point.column += 1;
        } else {
            self.grid.cursor.input_needs_wrap = self.mode.contains(TermMode::LINE_WRAP);
        }
    }

    #[inline]
    fn input_ascii_slice(&mut self, bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }

        // Fall back to character-by-character processing when INSERT mode or a
        // non-ASCII charset (such as DEC Special Character and Line Drawing) is active.
        if self.mode.contains(TermMode::INSERT)
            || self.grid.cursor.charsets[self.active_charset] != StandardCharset::Ascii
        {
            for &b in bytes {
                self.input(b as char);
            }
            return;
        }

        let columns = self.columns();
        if columns == 0 {
            return;
        }

        let line_wrap = self.mode.contains(TermMode::LINE_WRAP);
        let mut remaining = bytes;
        let mut freshly_scrolled = false;
        while !remaining.is_empty() {
            if self.grid.cursor.input_needs_wrap {
                if !line_wrap {
                    self.grid.cursor.input_needs_wrap = false;
                    let last_b = *remaining.last().unwrap();
                    self.write_at_cursor(last_b as char);
                    return;
                }
                let keep_cols = remaining.len().min(columns);
                freshly_scrolled = self.wrapline_keep(keep_cols);
            }

            let line = self.grid.cursor.point.line;
            let start_col = self.grid.cursor.point.column.0;
            let avail = columns.saturating_sub(start_col);
            if avail == 0 {
                break;
            }

            let chunk_len = remaining.len().min(avail);
            let chunk = &remaining[..chunk_len];
            remaining = &remaining[chunk_len..];

            let end_col = start_col + chunk_len;
            let fg = self.grid.cursor.template.fg;
            let bg = self.grid.cursor.template.bg;
            let flags = self.grid.cursor.template.flags;
            let has_template_extra = self.grid.cursor.template.extra.is_some();

            let row = &mut self.grid[line];
            let old_occ = row.occ;
            let check_end = end_col.min(old_occ);
            let has_wide_collision = !freshly_scrolled
                && start_col < check_end
                && row[Column(start_col)..Column(check_end)].iter().any(|c| {
                    c.flags
                        .intersects(Flags::WIDE_CHAR | Flags::WIDE_CHAR_SPACER)
                });
            freshly_scrolled = false;

            if has_wide_collision {
                for &b in chunk {
                    self.write_at_cursor(b as char);
                    if self.grid.cursor.point.column.0 + 1 < columns {
                        self.grid.cursor.point.column.0 += 1;
                    } else {
                        self.grid.cursor.input_needs_wrap = line_wrap;
                    }
                }
            } else {
                if has_template_extra {
                    let extra = self.grid.cursor.template.extra.clone();
                    let row_mut = &mut self.grid[line][Column(start_col)..Column(end_col)];
                    for (cell, &b) in row_mut.iter_mut().zip(chunk.iter()) {
                        cell.c = b as char;
                        cell.fg = fg;
                        cell.bg = bg;
                        cell.flags = flags;
                        cell.extra.clone_from(&extra);
                    }
                } else {
                    let has_any_extra = self.has_any_extra;
                    let row_mut = &mut row[Column(start_col)..Column(end_col)];
                    if has_any_extra {
                        for (cell, &b) in row_mut.iter_mut().zip(chunk.iter()) {
                            cell.c = b as char;
                            cell.fg = fg;
                            cell.bg = bg;
                            cell.flags = flags;
                            if cell.extra.is_some() {
                                core::hint::cold_path();
                                cell.extra = None;
                            }
                        }
                    } else {
                        for (cell, &b) in row_mut.iter_mut().zip(chunk.iter()) {
                            cell.c = b as char;
                            cell.fg = fg;
                            cell.bg = bg;
                            cell.flags = flags;
                        }
                    }
                }

                if end_col < columns {
                    self.grid.cursor.point.column = Column(end_col);
                } else {
                    self.grid.cursor.point.column = Column(columns - 1);
                    self.grid.cursor.input_needs_wrap = line_wrap;
                }
            }
        }
    }

    #[inline]
    fn crlf_and_input_ascii_slice(&mut self, bytes: &[u8]) {
        let columns = self.columns();
        if columns == 0
            || self.mode.contains(TermMode::INSERT)
            || self.grid.cursor.charsets[self.active_charset] != StandardCharset::Ascii
        {
            self.carriage_return();
            self.linefeed();
            self.input_ascii_slice(bytes);
            return;
        }

        let line = self.grid.cursor.point.line.0 as usize;
        self.damage
            .damage_line(line, 0, self.grid.cursor.point.column.0);
        self.grid.cursor.point.column = Column(0);
        self.grid.cursor.input_needs_wrap = false;

        let next = self.grid.cursor.point.line + 1;
        if next == self.scroll_region.end {
            let keep_cols = bytes.len().min(columns);
            let origin = self.scroll_region.start;
            self.scroll_up_relative_keep(origin, 1, keep_cols);

            let fg = self.grid.cursor.template.fg;
            let bg = self.grid.cursor.template.bg;
            let flags = self.grid.cursor.template.flags;
            let cur_line = self.grid.cursor.point.line;
            let chunk = &bytes[..keep_cols];

            if self.grid.cursor.template.extra.is_none() {
                let has_any_extra = self.has_any_extra;
                let row_mut = &mut self.grid[cur_line][Column(0)..Column(keep_cols)];
                if has_any_extra {
                    for (cell, &b) in row_mut.iter_mut().zip(chunk.iter()) {
                        cell.c = b as char;
                        cell.fg = fg;
                        cell.bg = bg;
                        cell.flags = flags;
                        if cell.extra.is_some() {
                            core::hint::cold_path();
                            cell.extra = None;
                        }
                    }
                } else {
                    for (cell, &b) in row_mut.iter_mut().zip(chunk.iter()) {
                        cell.c = b as char;
                        cell.fg = fg;
                        cell.bg = bg;
                        cell.flags = flags;
                    }
                }
            } else {
                let extra = self.grid.cursor.template.extra.clone();
                let row_mut = &mut self.grid[cur_line][Column(0)..Column(keep_cols)];
                for (cell, &b) in row_mut.iter_mut().zip(chunk.iter()) {
                    cell.c = b as char;
                    cell.fg = fg;
                    cell.bg = bg;
                    cell.flags = flags;
                    cell.extra.clone_from(&extra);
                }
            }

            if keep_cols < columns {
                self.grid.cursor.point.column = Column(keep_cols);
            } else {
                self.grid.cursor.point.column = Column(columns - 1);
                self.grid.cursor.input_needs_wrap = self.mode.contains(TermMode::LINE_WRAP);
            }

            if bytes.len() > keep_cols {
                self.input_ascii_slice(&bytes[keep_cols..]);
            }
        } else {
            if next < self.screen_lines() {
                self.damage_cursor();
                self.grid.cursor.point.line += 1;
                self.damage_cursor();
            }
            self.input_ascii_slice(bytes);
        }
    }

    #[inline]
    fn input_str(&mut self, s: &str) {
        self.input_str_impl(s, false);
    }

    #[inline]
    fn crlf_and_input_str(&mut self, s: &str) {
        let columns = self.columns();
        if columns == 0
            || self.mode.contains(TermMode::INSERT)
            || self.grid.cursor.charsets[self.active_charset] != StandardCharset::Ascii
            || self.grid.cursor.template.extra.is_some()
        {
            self.carriage_return();
            self.linefeed();
            self.input_str(s);
            return;
        }

        let line = self.grid.cursor.point.line.0 as usize;
        self.damage
            .damage_line(line, 0, self.grid.cursor.point.column.0);
        self.grid.cursor.point.column = Column(0);
        self.grid.cursor.input_needs_wrap = false;

        let next = self.grid.cursor.point.line + 1;
        if next == self.scroll_region.end {
            let origin = self.scroll_region.start;
            self.scroll_up_relative_keep(origin, 1, columns);
            self.input_str_impl(s, true);
        } else {
            if next < self.screen_lines() {
                self.damage_cursor();
                self.grid.cursor.point.line += 1;
                self.damage_cursor();
            }
            self.input_str_impl(s, false);
        }
    }

    #[inline]
    fn decaln(&mut self) {
        trace!("Decalnning");

        for line in (0..self.screen_lines()).map(Line::from) {
            for column in 0..self.columns() {
                let cell = &mut self.grid[line][Column(column)];
                *cell = Cell::default();
                cell.c = 'E';
            }
        }

        self.mark_fully_damaged();
    }

    #[inline]
    fn goto(&mut self, line: i32, col: usize) {
        let line = Line(line);
        let col = Column(col);

        trace!("Going to: line={line}, col={col}");
        let (y_offset, max_y) = if self.mode.contains(TermMode::ORIGIN) {
            (self.scroll_region.start, self.scroll_region.end - 1)
        } else {
            (Line(0), self.bottommost_line())
        };

        self.damage_cursor();
        self.grid.cursor.point.line = cmp::max(cmp::min(line + y_offset, max_y), Line(0));
        self.grid.cursor.point.column = cmp::min(col, self.last_column());
        self.damage_cursor();
        self.grid.cursor.input_needs_wrap = false;
    }

    #[inline]
    fn goto_line(&mut self, line: i32) {
        trace!("Going to line: {line}");
        self.goto(line, self.grid.cursor.point.column.0)
    }

    #[inline]
    fn goto_col(&mut self, col: usize) {
        trace!("Going to column: {col}");
        self.goto(self.grid.cursor.point.line.0, col)
    }

    #[inline]
    fn insert_blank(&mut self, count: usize) {
        let cursor = &self.grid.cursor;
        let bg = cursor.template.bg;

        // Ensure inserting within terminal bounds
        let count = cmp::min(count, self.columns() - cursor.point.column.0);

        let source = cursor.point.column;
        let destination = cursor.point.column.0 + count;
        let num_cells = self.columns() - destination;

        let line = cursor.point.line;
        self.damage
            .damage_line(line.0 as usize, 0, self.columns() - 1);

        let row = &mut self.grid[line][..];

        for offset in (0..num_cells).rev() {
            row.swap(destination + offset, source.0 + offset);
        }

        // Cells were just moved out toward the end of the line;
        // fill in between source and dest with blanks.
        for cell in &mut row[source.0..destination] {
            *cell = bg.into();
        }
    }

    #[inline]
    fn move_up(&mut self, lines: usize) {
        trace!("Moving up: {lines}");

        let line = self.grid.cursor.point.line - lines;
        let column = self.grid.cursor.point.column;
        self.goto(line.0, column.0)
    }

    #[inline]
    fn move_down(&mut self, lines: usize) {
        trace!("Moving down: {lines}");

        let line = self.grid.cursor.point.line + lines;
        let column = self.grid.cursor.point.column;
        self.goto(line.0, column.0)
    }

    #[inline]
    fn move_forward(&mut self, cols: usize) {
        trace!("Moving forward: {cols}");
        let last_column = cmp::min(self.grid.cursor.point.column + cols, self.last_column());

        let cursor_line = self.grid.cursor.point.line.0 as usize;
        self.damage
            .damage_line(cursor_line, self.grid.cursor.point.column.0, last_column.0);

        self.grid.cursor.point.column = last_column;
        self.grid.cursor.input_needs_wrap = false;
    }

    #[inline]
    fn move_backward(&mut self, cols: usize) {
        trace!("Moving backward: {cols}");
        let column = self.grid.cursor.point.column.saturating_sub(cols);

        let cursor_line = self.grid.cursor.point.line.0 as usize;
        self.damage
            .damage_line(cursor_line, column, self.grid.cursor.point.column.0);

        self.grid.cursor.point.column = Column(column);
        self.grid.cursor.input_needs_wrap = false;
    }

    #[inline]
    fn identify_terminal(&mut self, intermediate: Option<char>, action: char) {
        match (action, intermediate) {
            ('c', None) | ('Z', None) => {
                trace!("Reporting primary device attributes");
                // kitten icat expects the payload to be > 3 bytes, so `?6c` fails.
                // We return VT220 response: `\x1b[?62;c` or similar.
                let text = String::from("\x1b[?62;c");
                self.event_proxy.send_event(Event::PtyWrite(text));
            }
            ('c', Some('>')) => {
                trace!("Reporting secondary device attributes");
                let version = version_number(env!("CARGO_PKG_VERSION"));
                let text = format!("\x1b[>0;{version};1c");
                self.event_proxy.send_event(Event::PtyWrite(text));
            }
            ('q', Some('>')) => {
                trace!("Reporting XTVVERSION for CSI > q");
                let text = format!("\x1bP>|boxxy-vte({})\x1b\\", env!("CARGO_PKG_VERSION"));
                self.event_proxy.send_event(Event::PtyWrite(text));
            }
            _ => debug!(
                "Unsupported device attributes intermediate: {:?} action: {}",
                intermediate, action
            ),
        }
    }

    #[inline]
    fn report_keyboard_mode(&mut self) {
        self.handle_report_keyboard_mode();
    }

    #[inline]
    fn push_keyboard_mode(&mut self, mode: KeyboardModes) {
        self.handle_push_keyboard_mode(mode);
    }

    #[inline]
    fn pop_keyboard_modes(&mut self, to_pop: u16) {
        self.handle_pop_keyboard_modes(to_pop);
    }

    #[inline]
    fn set_keyboard_mode(&mut self, mode: KeyboardModes, apply: KeyboardModesApplyBehavior) {
        if !self.config.kitty_keyboard {
            return;
        }

        self.set_keyboard_mode(mode.into(), apply);
    }

    #[inline]
    fn set_modify_other_keys(&mut self, mode: ModifyOtherKeys) {
        trace!("Setting modifyOtherKeys to {mode:?}");
        self.mode
            .remove(TermMode::MODIFY_OTHER_KEYS_1 | TermMode::MODIFY_OTHER_KEYS_2);
        match mode {
            ModifyOtherKeys::Reset => {}
            ModifyOtherKeys::EnableExceptWellDefined => {
                self.mode.insert(TermMode::MODIFY_OTHER_KEYS_1);
            }
            ModifyOtherKeys::EnableAll => {
                self.mode.insert(TermMode::MODIFY_OTHER_KEYS_2);
            }
        }
    }

    #[inline]
    fn report_modify_other_keys(&mut self) {
        trace!("Reporting modifyOtherKeys state");
        let level: u8 = if self.mode.contains(TermMode::MODIFY_OTHER_KEYS_2) {
            2
        } else if self.mode.contains(TermMode::MODIFY_OTHER_KEYS_1) {
            1
        } else {
            0
        };
        self.event_proxy
            .send_event(Event::PtyWrite(format!("\x1b[>4;{level}m")));
    }

    #[inline]
    fn device_status(&mut self, arg: usize) {
        trace!("Reporting device status: {arg}");
        match arg {
            5 => {
                let text = String::from("\x1b[0n");
                self.event_proxy.send_event(Event::PtyWrite(text));
            }
            6 => {
                let pos = self.grid.cursor.point;
                let text = format!("\x1b[{};{}R", pos.line + 1, pos.column + 1);
                self.event_proxy.send_event(Event::PtyWrite(text));
            }
            _ => debug!("unknown device status query: {arg}"),
        };
    }

    #[inline]
    fn private_device_status(&mut self, arg: usize) {
        trace!("Reporting private device status: {arg}");
        match arg {
            // Extended Cursor Position Report (DECXCPR, CSI ? 6 n):
            // Responds with `CSI ? row ; col ; 1 R` (respecting ORIGIN mode).
            6 => {
                let pos = self.grid.cursor.point;
                let line = if self.mode.contains(TermMode::ORIGIN) {
                    (pos.line - self.scroll_region.start).0.max(0) as usize + 1
                } else {
                    pos.line.0.max(0) as usize + 1
                };
                let col = pos.column.0 + 1;
                self.event_proxy
                    .send_event(Event::PtyWrite(format!("\x1b[?{line};{col};1R")));
            }
            // Color scheme query (DECSET 2031 / DSR ? 996 n):
            // Responds with `CSI ? 997 ; 1 n` (dark) or `CSI ? 997 ; 2 n` (light).
            996 => {
                if let Some(bg) = self.colors[NamedColor::Background] {
                    self.event_proxy
                        .send_event(Event::PtyWrite(color_scheme_report(bg).to_string()));
                } else {
                    self.event_proxy.send_event(Event::ColorRequest(
                        NamedColor::Background as usize,
                        Arc::new(|color| color_scheme_report(color).to_string()),
                    ));
                }
            }
            // Visibility status query (DECSET 2033 / DSR ? 998 n):
            // Responds with `CSI ? 999 ; 1 n` (visible) or `CSI ? 999 ; 2 n` (hidden).
            998 => {
                self.event_proxy.send_event(Event::PtyWrite(
                    visibility_report(self.is_visible).to_string(),
                ));
            }
            _ => debug!("unknown private device status query: {arg}"),
        }
    }

    #[inline]
    fn move_down_and_cr(&mut self, lines: usize) {
        trace!("Moving down and cr: {lines}");

        let line = self.grid.cursor.point.line + lines;
        self.goto(line.0, 0)
    }

    #[inline]
    fn move_up_and_cr(&mut self, lines: usize) {
        trace!("Moving up and cr: {lines}");

        let line = self.grid.cursor.point.line - lines;
        self.goto(line.0, 0)
    }

    /// Insert tab at cursor position.
    #[inline]
    fn put_tab(&mut self, mut count: u16) {
        // A tab after the last column is the same as a linebreak.
        if self.grid.cursor.input_needs_wrap {
            self.wrapline();
            return;
        }

        while self.grid.cursor.point.column < self.columns() && count != 0 {
            count -= 1;

            let c = self.grid.cursor.charsets[self.active_charset].map('\t');
            let cell = self.grid.cursor_cell();
            if cell.c == ' ' {
                cell.c = c;
            }

            loop {
                if (self.grid.cursor.point.column + 1) == self.columns() {
                    break;
                }

                self.grid.cursor.point.column += 1;

                if self.tabs[self.grid.cursor.point.column] {
                    break;
                }
            }
        }
    }

    /// Backspace.
    #[inline]
    fn backspace(&mut self) {
        trace!("Backspace");

        if self.grid.cursor.point.column > Column(0) {
            let line = self.grid.cursor.point.line.0 as usize;
            let column = self.grid.cursor.point.column.0;
            self.grid.cursor.point.column -= 1;
            self.grid.cursor.input_needs_wrap = false;
            self.damage.damage_line(line, column - 1, column);
        }
    }

    /// Carriage return.
    #[inline]
    fn carriage_return(&mut self) {
        trace!("Carriage return");
        let new_col = 0;
        let line = self.grid.cursor.point.line.0 as usize;
        self.damage
            .damage_line(line, new_col, self.grid.cursor.point.column.0);
        self.grid.cursor.point.column = Column(new_col);
        self.grid.cursor.input_needs_wrap = false;
    }

    /// Linefeed.
    #[inline]
    fn linefeed(&mut self) {
        trace!("Linefeed");
        let next = self.grid.cursor.point.line + 1;
        if next == self.scroll_region.end {
            self.scroll_up(1);
        } else if next < self.screen_lines() {
            self.damage_cursor();
            self.grid.cursor.point.line += 1;
            self.damage_cursor();
        }
    }

    /// Set current position as a tabstop.
    #[inline]
    fn bell(&mut self) {
        trace!("Bell");
        self.event_proxy.send_event(Event::Bell);
    }

    #[inline]
    fn substitute(&mut self) {
        trace!("[unimplemented] Substitute");
    }

    /// Run LF/NL.
    #[inline]
    fn newline(&mut self) {
        self.linefeed();

        if self.mode.contains(TermMode::LINE_FEED_NEW_LINE) {
            self.carriage_return();
        }
    }

    #[inline]
    fn set_horizontal_tabstop(&mut self) {
        trace!("Setting horizontal tabstop");
        self.tabs[self.grid.cursor.point.column] = true;
    }

    #[inline]
    fn scroll_up(&mut self, lines: usize) {
        let origin = self.scroll_region.start;
        self.scroll_up_relative(origin, lines);
    }

    #[inline]
    fn scroll_down(&mut self, lines: usize) {
        let origin = self.scroll_region.start;
        self.scroll_down_relative(origin, lines);
    }

    #[inline]
    fn insert_blank_lines(&mut self, lines: usize) {
        trace!("Inserting blank {lines} lines");

        let origin = self.grid.cursor.point.line;
        if self.scroll_region.contains(&origin) {
            self.scroll_down_relative(origin, lines);
        }
    }

    #[inline]
    fn delete_lines(&mut self, lines: usize) {
        let origin = self.grid.cursor.point.line;
        let lines = cmp::min(self.screen_lines() - origin.0 as usize, lines);

        trace!("Deleting {lines} lines");

        if lines > 0 && self.scroll_region.contains(&origin) {
            self.scroll_up_relative(origin, lines);
        }
    }

    #[inline]
    fn erase_chars(&mut self, count: usize) {
        let cursor = &self.grid.cursor;

        trace!(
            "Erasing chars: count={}, col={}",
            count, cursor.point.column
        );

        let start = cursor.point.column;
        let end = cmp::min(start + count, Column(self.columns()));

        // Cleared cells have current background color set.
        let bg = self.grid.cursor.template.bg;
        let line = cursor.point.line;
        self.damage.damage_line(line.0 as usize, start.0, end.0);
        let row = &mut self.grid[line];
        for cell in &mut row[start..end] {
            *cell = bg.into();
        }
    }

    #[inline]
    fn delete_chars(&mut self, count: usize) {
        let columns = self.columns();
        let cursor = &self.grid.cursor;
        let bg = cursor.template.bg;

        // Ensure deleting within terminal bounds.
        let count = cmp::min(count, columns);

        let start = cursor.point.column.0;
        let end = cmp::min(start + count, columns - 1);
        let num_cells = columns - end;

        let line = cursor.point.line;
        self.damage
            .damage_line(line.0 as usize, 0, self.columns() - 1);
        let row = &mut self.grid[line][..];

        for offset in 0..num_cells {
            row.swap(start + offset, end + offset);
        }

        // Clear last `count` cells in the row. If deleting 1 char, need to delete
        // 1 cell.
        let end = columns - count;
        for cell in &mut row[end..] {
            *cell = bg.into();
        }
    }

    #[inline]
    fn move_backward_tabs(&mut self, count: u16) {
        trace!("Moving backward {count} tabs");

        let old_col = self.grid.cursor.point.column.0;
        for _ in 0..count {
            let mut col = self.grid.cursor.point.column;

            if col == 0 {
                break;
            }

            for i in (0..(col.0)).rev() {
                if self.tabs[index::Column(i)] {
                    col = index::Column(i);
                    break;
                }
            }
            self.grid.cursor.point.column = col;
        }

        let line = self.grid.cursor.point.line.0 as usize;
        self.damage
            .damage_line(line, self.grid.cursor.point.column.0, old_col);
    }

    #[inline]
    fn move_forward_tabs(&mut self, count: u16) {
        trace!("Moving forward {count} tabs");

        let num_cols = self.columns();
        let old_col = self.grid.cursor.point.column.0;
        for _ in 0..count {
            let mut col = self.grid.cursor.point.column;

            if col == num_cols - 1 {
                break;
            }

            for i in col.0 + 1..num_cols {
                col = index::Column(i);
                if self.tabs[col] {
                    break;
                }
            }

            self.grid.cursor.point.column = col;
        }

        let line = self.grid.cursor.point.line.0 as usize;
        self.damage
            .damage_line(line, old_col, self.grid.cursor.point.column.0);
    }

    #[inline]
    fn save_cursor_position(&mut self) {
        trace!("Saving cursor position");

        self.grid.saved_cursor = self.grid.cursor.clone();
    }

    #[inline]
    fn restore_cursor_position(&mut self) {
        trace!("Restoring cursor position");

        self.damage_cursor();
        self.grid.cursor = self.grid.saved_cursor.clone();
        self.damage_cursor();
    }

    #[inline]
    fn clear_line(&mut self, mode: ansi::LineClearMode) {
        trace!("Clearing line: {mode:?}");

        let cursor = &self.grid.cursor;
        let bg = cursor.template.bg;
        let point = cursor.point;

        let (left, right) = match mode {
            ansi::LineClearMode::Right if cursor.input_needs_wrap => {
                let last_col = self.last_column();
                let line = point.line;
                self.grid[line][last_col] = bg.into();
                self.damage
                    .damage_line(line.0 as usize, last_col.0, last_col.0);
                return;
            }
            ansi::LineClearMode::Right => (point.column, Column(self.columns())),
            ansi::LineClearMode::Left => (Column(0), point.column + 1),
            ansi::LineClearMode::All => (Column(0), Column(self.columns())),
        };

        self.damage
            .damage_line(point.line.0 as usize, left.0, right.0 - 1);

        let row = &mut self.grid[point.line];
        for cell in &mut row[left..right] {
            *cell = bg.into();
        }

        let range = self.grid.cursor.point.line..=self.grid.cursor.point.line;
        self.selection = self.selection.take().filter(|s| !s.intersects_range(range));
    }

    /// Set the indexed color value.
    #[inline]
    fn set_color(&mut self, index: usize, color: Rgb) {
        trace!("Setting color[{index}] = {color:?}");

        if self.colors[index] != Some(color) {
            // Damage terminal if the color changed and it's not the cursor.
            if index != NamedColor::Cursor as usize {
                self.mark_fully_damaged();
            }
            self.colors[index] = Some(color);
            self.has_custom_colors = true;
            self.colors_generation = self.colors_generation.wrapping_add(1);
        }
    }

    /// Respond to a color query escape sequence.
    #[inline]
    fn dynamic_color_sequence(&mut self, prefix: String, index: usize, terminator: &str) {
        trace!("Requested write of escape sequence for color code {prefix}: color[{index}]");

        if let Some(color) = self.colors.get(index) {
            self.event_proxy.send_event(Event::PtyWrite(format!(
                "\x1b]{};rgb:{1:02x}{1:02x}/{2:02x}{2:02x}/{3:02x}{3:02x}{4}",
                prefix, color.r, color.g, color.b, terminator
            )));
            return;
        }

        let terminator = terminator.to_owned();
        self.event_proxy.send_event(Event::ColorRequest(
            index,
            Arc::new(move |color| {
                format!(
                    "\x1b]{};rgb:{1:02x}{1:02x}/{2:02x}{2:02x}/{3:02x}{3:02x}{4}",
                    prefix, color.r, color.g, color.b, terminator
                )
            }),
        ));
    }

    /// Reset the indexed color to original value.
    #[inline]
    fn reset_color(&mut self, index: usize) {
        trace!("Resetting color[{index}]");

        if self.colors[index].is_some() {
            // Damage terminal if the color changed and it's not the cursor.
            if index != NamedColor::Cursor as usize {
                self.mark_fully_damaged();
            }
            self.colors[index] = None;
            self.has_custom_colors = !self.colors.is_empty();
            self.colors_generation = self.colors_generation.wrapping_add(1);
        }
    }

    /// Store data into clipboard.
    #[inline]
    fn clipboard_store(&mut self, clipboard: u8, base64: &[u8]) {
        if !matches!(self.config.osc52, Osc52::OnlyCopy | Osc52::CopyPaste) {
            debug!("Denied osc52 store");
            return;
        }

        let clipboard_type = match clipboard {
            b'c' => ClipboardType::Clipboard,
            b'p' | b's' => ClipboardType::Selection,
            _ => return,
        };

        if let Ok(bytes) = crate::engine::kitty::decode_kitty_base64(base64)
            && let Ok(text) = String::from_utf8(bytes)
        {
            self.event_proxy
                .send_event(Event::ClipboardStore(clipboard_type, text));
        }
    }

    /// Load data from clipboard.
    #[inline]
    fn clipboard_load(&mut self, clipboard: u8, terminator: &str) {
        if !matches!(self.config.osc52, Osc52::OnlyPaste | Osc52::CopyPaste) {
            debug!("Denied osc52 load");
            return;
        }

        let clipboard_type = match clipboard {
            b'c' => ClipboardType::Clipboard,
            b'p' | b's' => ClipboardType::Selection,
            _ => return,
        };

        let terminator = terminator.to_owned();

        self.event_proxy.send_event(Event::ClipboardLoad(
            clipboard_type,
            Arc::new(move |text| {
                let base64 = Base64.encode(text);
                format!("\x1b]52;{};{}{}", clipboard as char, base64, terminator)
            }),
        ));
    }

    #[inline]
    fn clear_screen(&mut self, mode: ansi::ClearMode) {
        trace!("Clearing screen: {mode:?}");
        let bg = self.grid.cursor.template.bg;

        let screen_lines = self.screen_lines();

        match mode {
            ansi::ClearMode::Above => {
                let cursor = self.grid.cursor.point;

                // If clearing more than one line.
                if cursor.line > 1 {
                    // Fully clear all lines before the current line.
                    self.grid.reset_region(..cursor.line);
                }

                // Clear up to the current column in the current line.
                let end = cmp::min(cursor.column + 1, Column(self.columns()));
                for cell in &mut self.grid[cursor.line][..end] {
                    *cell = bg.into();
                }

                let range = Line(0)..=cursor.line;
                self.selection = self.selection.take().filter(|s| !s.intersects_range(range));
            }
            ansi::ClearMode::Below => {
                let cursor = self.grid.cursor.point;
                for cell in &mut self.grid[cursor.line][cursor.column..] {
                    *cell = bg.into();
                }

                if (cursor.line.0 as usize) < screen_lines - 1 {
                    self.grid.reset_region((cursor.line + 1)..);
                }

                let range = cursor.line..Line(screen_lines as i32);
                self.selection = self.selection.take().filter(|s| !s.intersects_range(range));
            }
            ansi::ClearMode::All => {
                if self.mode.contains(TermMode::ALT_SCREEN) {
                    self.grid.reset_region(..);
                } else {
                    let old_offset = self.grid.display_offset();

                    self.grid.clear_viewport();

                    // Compute number of lines scrolled by clearing the viewport.
                    let lines = self.grid.display_offset().saturating_sub(old_offset);

                    self.vi_mode_cursor.point.line =
                        (self.vi_mode_cursor.point.line - lines).grid_clamp(self, Boundary::Grid);
                }

                self.selection = None;
                self.kitty_graphics.clear_placements();
            }
            ansi::ClearMode::Saved if self.history_size() > 0 => {
                self.grid.clear_history();

                self.vi_mode_cursor.point.line = self
                    .vi_mode_cursor
                    .point
                    .line
                    .grid_clamp(self, Boundary::Cursor);

                self.selection = self
                    .selection
                    .take()
                    .filter(|s| !s.intersects_range(..Line(0)));
            }
            // We have no history to clear.
            ansi::ClearMode::Saved => (),
        }

        self.mark_fully_damaged();
    }

    #[inline]
    fn clear_tabs(&mut self, mode: ansi::TabulationClearMode) {
        trace!("Clearing tabs: {mode:?}");
        match mode {
            ansi::TabulationClearMode::Current => {
                self.tabs[self.grid.cursor.point.column] = false;
            }
            ansi::TabulationClearMode::All => {
                self.tabs.clear_all();
            }
        }
    }

    /// Reset all important fields in the term struct.
    #[inline]
    fn reset_state(&mut self) {
        if self.mode.contains(TermMode::ALT_SCREEN) {
            mem::swap(&mut self.grid, &mut self.inactive_grid);
            self.event_proxy.send_event(Event::AltScreenChanged(false));
        }
        self.active_charset = Default::default();
        self.cursor_style = None;
        if self.has_custom_colors {
            self.colors = crate::engine::term::color::Colors::default();
            self.has_custom_colors = false;
            self.colors_generation = self.colors_generation.wrapping_add(1);
        }
        self.selection_text_cache = None;
        self.grid.reset();
        self.inactive_grid.reset();
        self.scroll_region = Line(0)..Line(self.screen_lines() as i32);
        self.tabs = TabStops::new(self.columns());
        self.title_stack = Vec::new();
        self.title = None;
        self.selection = None;
        self.vi_mode_cursor = Default::default();
        self.keyboard_mode_stack = Default::default();
        self.inactive_keyboard_mode_stack = Default::default();
        let had_pointer_shape = !self.pointer_shape_stack.is_empty();
        self.pointer_shape_stack.clear();
        self.inactive_pointer_shape_stack.clear();
        if had_pointer_shape {
            self.event_proxy.send_event(Event::MouseCursorDirty);
        }
        self.kitty_graphics.clear_all_placements();
        self.cl_mode = None;
        self.live_prompt = false;

        // Preserve vi mode across resets.
        self.mode &= TermMode::VI;
        self.mode.insert(TermMode::default());

        self.event_proxy.send_event(Event::CursorBlinkingChange);
        self.mark_fully_damaged();
    }

    /// Soft terminal reset (`DECSTR`, `CSI ! p`): resets modes, scrolling margins,
    /// saved cursor, charsets, and SGR attributes without clearing the screen.
    #[inline]
    fn soft_reset(&mut self) {
        trace!("Soft terminal reset (DECSTR)");
        self.active_charset = Default::default();
        self.grid.cursor.charsets = Default::default();
        self.grid.cursor.template = Cell::default();
        self.grid.cursor.input_needs_wrap = false;
        self.grid.saved_cursor = crate::engine::grid::Cursor::default();
        self.scroll_region = Line(0)..Line(self.screen_lines() as i32);
        self.keyboard_mode_stack = Default::default();
        self.inactive_keyboard_mode_stack = Default::default();
        self.mode.remove(
            TermMode::INSERT
                | TermMode::ORIGIN
                | TermMode::APP_CURSOR
                | TermMode::APP_KEYPAD
                | TermMode::KITTY_KEYBOARD_PROTOCOL
                | TermMode::MODIFY_OTHER_KEYS_1
                | TermMode::MODIFY_OTHER_KEYS_2,
        );
        self.mode
            .insert(TermMode::SHOW_CURSOR | TermMode::LINE_WRAP);
        self.mark_fully_damaged();
    }

    #[inline]
    fn reverse_index(&mut self) {
        trace!("Reversing index");
        // If cursor is at the top.
        if self.grid.cursor.point.line == self.scroll_region.start {
            self.scroll_down(1);
        } else {
            self.damage_cursor();
            self.grid.cursor.point.line = cmp::max(self.grid.cursor.point.line - 1, Line(0));
            self.damage_cursor();
        }
    }

    #[inline]
    fn set_hyperlink(&mut self, hyperlink: Option<Hyperlink>) {
        trace!("Setting hyperlink: {hyperlink:?}");
        if hyperlink.is_some() {
            self.has_any_extra = true;
        }
        self.grid
            .cursor
            .template
            .set_hyperlink(hyperlink.map(|e| e.into()));
    }

    /// Set a terminal attribute.
    #[inline]
    fn terminal_attribute(&mut self, attr: Attr) {
        trace!("Setting attribute: {attr:?}");
        let cursor = &mut self.grid.cursor;
        match attr {
            Attr::Foreground(color) => cursor.template.fg = color,
            Attr::Background(color) => cursor.template.bg = color,
            Attr::UnderlineColor(color) => {
                if color.is_some() {
                    self.has_any_extra = true;
                }
                cursor.template.set_underline_color(color);
            }
            Attr::Reset => {
                cursor.template.fg = Color::Named(NamedColor::Foreground);
                cursor.template.bg = Color::Named(NamedColor::Background);
                cursor.template.flags = Flags::empty();
                cursor.template.set_underline_color(None);
            }
            Attr::Reverse => cursor.template.flags.insert(Flags::INVERSE),
            Attr::CancelReverse => cursor.template.flags.remove(Flags::INVERSE),
            Attr::Bold => cursor.template.flags.insert(Flags::BOLD),
            Attr::CancelBold => cursor.template.flags.remove(Flags::BOLD),
            Attr::Dim => cursor.template.flags.insert(Flags::DIM),
            Attr::CancelBoldDim => cursor.template.flags.remove(Flags::BOLD | Flags::DIM),
            Attr::Italic => cursor.template.flags.insert(Flags::ITALIC),
            Attr::CancelItalic => cursor.template.flags.remove(Flags::ITALIC),
            Attr::Underline => {
                cursor.template.flags.remove(Flags::ALL_UNDERLINES);
                cursor.template.flags.insert(Flags::UNDERLINE);
            }
            Attr::DoubleUnderline => {
                cursor.template.flags.remove(Flags::ALL_UNDERLINES);
                cursor.template.flags.insert(Flags::DOUBLE_UNDERLINE);
            }
            Attr::Undercurl => {
                cursor.template.flags.remove(Flags::ALL_UNDERLINES);
                cursor.template.flags.insert(Flags::UNDERCURL);
            }
            Attr::DottedUnderline => {
                cursor.template.flags.remove(Flags::ALL_UNDERLINES);
                cursor.template.flags.insert(Flags::DOTTED_UNDERLINE);
            }
            Attr::DashedUnderline => {
                cursor.template.flags.remove(Flags::ALL_UNDERLINES);
                cursor.template.flags.insert(Flags::DASHED_UNDERLINE);
            }
            Attr::CancelUnderline => cursor.template.flags.remove(Flags::ALL_UNDERLINES),
            Attr::Hidden => cursor.template.flags.insert(Flags::HIDDEN),
            Attr::CancelHidden => cursor.template.flags.remove(Flags::HIDDEN),
            Attr::Strike => cursor.template.flags.insert(Flags::STRIKEOUT),
            Attr::CancelStrike => cursor.template.flags.remove(Flags::STRIKEOUT),
            _ => {
                debug!("Term got unhandled attr: {attr:?}");
            }
        }
    }

    #[inline]
    fn set_private_mode(&mut self, mode: PrivateMode) {
        self.handle_set_private_mode(mode);
    }

    #[inline]
    fn unset_private_mode(&mut self, mode: PrivateMode) {
        self.handle_unset_private_mode(mode);
    }

    #[inline]
    fn report_private_mode(&mut self, mode: PrivateMode) {
        self.handle_report_private_mode(mode);
    }

    #[inline]
    fn set_mode(&mut self, mode: ansi::Mode) {
        self.handle_set_mode(mode);
    }

    #[inline]
    fn unset_mode(&mut self, mode: ansi::Mode) {
        self.handle_unset_mode(mode);
    }

    #[inline]
    fn report_mode(&mut self, mode: ansi::Mode) {
        self.handle_report_mode(mode);
    }

    #[inline]
    fn set_scrolling_region(&mut self, top: usize, bottom: Option<usize>) {
        // Fallback to the last line as default.
        let bottom = bottom.unwrap_or_else(|| self.screen_lines());

        if top >= bottom {
            debug!("Invalid scrolling region: ({top};{bottom})");
            return;
        }

        // Bottom should be included in the range, but range end is not
        // usually included. One option would be to use an inclusive
        // range, but instead we just let the open range end be 1
        // higher.
        let start = Line(top as i32 - 1);
        let end = Line(bottom as i32);

        trace!("Setting scrolling region: ({start};{end})");

        let screen_lines = Line(self.screen_lines() as i32);
        self.scroll_region.start = cmp::min(start, screen_lines);
        self.scroll_region.end = cmp::min(end, screen_lines);
        self.goto(0, 0);
    }

    #[inline]
    fn set_keypad_application_mode(&mut self) {
        trace!("Setting keypad application mode");
        self.mode.insert(TermMode::APP_KEYPAD);
    }

    #[inline]
    fn unset_keypad_application_mode(&mut self) {
        trace!("Unsetting keypad application mode");
        self.mode.remove(TermMode::APP_KEYPAD);
    }

    #[inline]
    fn configure_charset(&mut self, index: CharsetIndex, charset: StandardCharset) {
        trace!("Configuring charset {index:?} as {charset:?}");
        self.grid.cursor.charsets[index] = charset;
    }

    #[inline]
    fn set_active_charset(&mut self, index: CharsetIndex) {
        trace!("Setting active charset {index:?}");
        self.active_charset = index;
    }

    #[inline]
    fn set_cursor_style(&mut self, style: Option<CursorStyle>) {
        trace!("Setting cursor style {style:?}");
        self.cursor_style = style;

        // Notify UI about blinking changes.
        self.event_proxy.send_event(Event::CursorBlinkingChange);
    }

    #[inline]
    fn set_cursor_shape(&mut self, shape: CursorShape) {
        trace!("Setting cursor shape {shape:?}");

        let style = self
            .cursor_style
            .get_or_insert(self.config.default_cursor_style);
        style.shape = shape;
    }

    #[inline]
    fn osc_22(&mut self, payload: &[u8], terminator: &str) {
        self.handle_osc_22(payload, terminator);
    }

    #[inline]
    fn set_progress(&mut self, state: u8, progress: u8) {
        trace!("Setting progress state {state} progress {progress}");
        self.event_proxy
            .send_event(Event::ProgressChanged { state, progress });
    }

    #[inline]
    fn osc_3008(&mut self, context: crate::engine::event::Osc3008Context) {
        trace!("Received OSC 3008 context: {context:?}");
        self.event_proxy
            .send_event(Event::Osc3008(Box::new(context)));
    }

    #[inline]
    fn xtgettcap(&mut self, query: &[u8]) {
        use std::fmt::Write;

        fn decode_hex(hex: &[u8]) -> Option<Vec<u8>> {
            if hex.is_empty() || !hex.len().is_multiple_of(2) {
                return None;
            }
            let mut out = Vec::with_capacity(hex.len() / 2);
            for &[hi_b, lo_b] in hex.as_chunks::<2>().0 {
                let hi = (hi_b as char).to_digit(16)?;
                let lo = (lo_b as char).to_digit(16)?;
                out.push(((hi << 4) | lo) as u8);
            }
            Some(out)
        }

        fn encode_hex(bytes: &[u8]) -> String {
            let mut s = String::with_capacity(bytes.len() * 2);
            for &b in bytes {
                let _ = write!(s, "{b:02X}");
            }
            s
        }

        for hex_name in query.split(|&b| b == b';') {
            if hex_name.is_empty() {
                continue;
            }
            let Some(name_bytes) = decode_hex(hex_name) else {
                self.event_proxy
                    .send_event(Event::PtyWrite(String::from("\x1bP0+r\x1b\\")));
                continue;
            };
            let hex_key = encode_hex(&name_bytes);
            let value: Option<&[u8]> = match name_bytes.as_slice() {
                b"TN" | b"name" => Some(b"xterm-256color"),
                b"RGB" => Some(b"8/8/8"),
                b"Tc" | b"Su" | b"fullkbd" => Some(b""),
                b"colors" => Some(b"256"),
                b"Smulx" => Some(b"\x1b[4:%p1%dm"),
                b"Setulc" => {
                    Some(b"\x1b[58:2::%p1%{65536}%/%d:%p1%{256}%/%{255}%&%d:%p1%{255}%&%dm")
                }
                b"Ss" => Some(b"\x1b[%p1%d q"),
                b"Se" => Some(b"\x1b[0 q"),
                b"Ms" => Some(b"\x1b]52;%p1%s;%p2%s\x07"),
                b"Sync" => Some(b"\x1b[?2026%?%p1%{1}%-%tl%eh%;"),
                _ => None,
            };

            let response = match value {
                Some(b"") => format!("\x1bP1+r{hex_key}\x1b\\"),
                Some(val) => {
                    let hex_val = encode_hex(val);
                    format!("\x1bP1+r{hex_key}={hex_val}\x1b\\")
                }
                None => format!("\x1bP0+r{hex_key}\x1b\\"),
            };
            self.event_proxy.send_event(Event::PtyWrite(response));
        }
    }

    #[inline]
    fn set_cwd(&mut self, cwd: String) {
        trace!("Setting CWD to '{cwd}'");
        self.event_proxy.send_event(Event::CwdChanged(cwd));
    }

    #[inline]
    fn osc_133_a(&mut self, cl: Option<String>, mark: PromptMark) {
        if mark.starts_prompt && !self.mode.contains(TermMode::ALT_SCREEN) {
            self.live_prompt = mark.redraws;
            self.grid.mark_prompt_start();
        }
        if let Some(mode) = cl {
            self.cl_mode = Some(mode);
        }
        self.grid
            .cursor
            .template
            .flags
            .remove(Flags::SEMANTIC_CMD | Flags::SEMANTIC_OUTPUT);
        self.grid
            .cursor
            .template
            .flags
            .insert(Flags::SEMANTIC_PROMPT);
        self.event_proxy.send_event(Event::Osc133A);
    }

    #[inline]
    fn osc_133_secondary_prompt(&mut self) {
        if self.live_prompt && !self.mode.contains(TermMode::ALT_SCREEN) {
            self.grid.mark_prompt_start();
        }
    }

    #[inline]
    fn osc_133_b(&mut self) {
        self.grid
            .cursor
            .template
            .flags
            .remove(Flags::SEMANTIC_PROMPT | Flags::SEMANTIC_OUTPUT);
        self.grid.cursor.template.flags.insert(Flags::SEMANTIC_CMD);
        self.event_proxy.send_event(Event::Osc133B);
    }

    #[inline]
    fn osc_133_c(&mut self) {
        // Command is now executing; disable prompt click-to-move-cursor navigation
        // until the next prompt start (`OSC 133;A`).
        self.cl_mode = None;
        self.live_prompt = false;
        self.grid
            .cursor
            .template
            .flags
            .remove(Flags::SEMANTIC_PROMPT | Flags::SEMANTIC_CMD);
        self.grid
            .cursor
            .template
            .flags
            .insert(Flags::SEMANTIC_OUTPUT);
        self.event_proxy.send_event(Event::Osc133C);
    }

    #[inline]
    fn osc_133_d(&mut self, exit_code: Option<i32>) {
        self.live_prompt = false;
        self.grid
            .cursor
            .template
            .flags
            .remove(Flags::SEMANTIC_PROMPT | Flags::SEMANTIC_CMD | Flags::SEMANTIC_OUTPUT);
        self.event_proxy.send_event(Event::Osc133D(exit_code));
    }

    #[inline]
    fn set_title(&mut self, title: Option<String>) {
        trace!("Setting title to '{title:?}'");

        self.title.clone_from(&title);

        let title_event = match title {
            Some(title) => Event::Title(title),
            None => Event::ResetTitle,
        };

        self.event_proxy.send_event(title_event);
    }

    #[inline]
    fn push_title(&mut self) {
        trace!("Pushing '{:?}' onto title stack", self.title);

        if self.title_stack.len() >= TITLE_STACK_MAX_DEPTH {
            let removed = self.title_stack.remove(0);
            trace!(
                "Removing '{removed:?}' from bottom of title stack that exceeds its maximum depth"
            );
        }

        self.title_stack.push(self.title.clone());
    }

    #[inline]
    fn pop_title(&mut self) {
        trace!("Attempting to pop title from stack...");

        if let Some(popped) = self.title_stack.pop() {
            trace!("Title '{popped:?}' popped from stack");
            self.set_title(popped);
        }
    }

    #[inline]
    fn text_area_size_pixels(&mut self) {
        self.event_proxy
            .send_event(Event::TextAreaSizeRequest(Arc::new(move |window_size| {
                let height = window_size.pixel_height;
                let width = window_size.pixel_width;
                format!("\x1b[4;{height};{width}t")
            })));
    }

    #[inline]
    fn cell_size_pixels(&mut self) {
        self.event_proxy
            .send_event(Event::TextAreaSizeRequest(Arc::new(move |window_size| {
                let height = window_size.cell_height;
                let width = window_size.cell_width;
                format!("\x1b[6;{height};{width}t")
            })));
    }

    #[inline]
    fn text_area_size_chars(&mut self) {
        let text = format!("\x1b[8;{};{}t", self.screen_lines(), self.columns());
        self.event_proxy.send_event(Event::PtyWrite(text));
    }

    #[inline]
    fn screen_size_chars(&mut self) {
        let text = format!("\x1b[9;{};{}t", self.screen_lines(), self.columns());
        self.event_proxy.send_event(Event::PtyWrite(text));
    }

    #[inline]
    fn apc_dispatch(&mut self, data: &[u8]) {
        let (response, cursor_offset) = self
            .kitty_graphics
            .handle_command(data, self.grid.cursor.point);
        if let Some(response) = response {
            self.event_proxy.send_event(Event::PtyWrite(response));
        }

        if let Some((cols, rows, width, height)) = cursor_offset {
            log::debug!(
                "Term::apc_dispatch: Advancing cursor by cols={:?}, rows={:?}, width={}, height={}",
                cols,
                rows,
                width,
                height
            );

            // If columns or rows are not specified, we should move the cursor by at least 1 column
            // or by the number of cells the image covers if we know the cell size.
            let cols = cols.unwrap_or_else(|| {
                if self.cell_width > 0 {
                    (width as f32 / self.cell_width as f32).ceil() as u32
                } else {
                    1
                }
            });
            let rows = rows.unwrap_or_else(|| {
                if self.cell_height > 0 {
                    (height as f32 / self.cell_height as f32).ceil() as u32
                } else {
                    0
                }
            });

            let current_col = self.grid.cursor.point.column.0;
            let current_line = self.grid.cursor.point.line;

            // Advance columns
            let new_col = (current_col + cols as usize).min(self.columns() - 1);

            // Mark the starting line
            for c in current_col..=new_col {
                self.grid[current_line][Column(c)]
                    .flags
                    .insert(Flags::GRAPHICS_ATTACHMENT);
            }

            self.goto_col(new_col);

            // Advance rows
            for _ in 0..rows {
                self.linefeed();
                let line = self.grid.cursor.point.line;
                for c in current_col..=new_col {
                    self.grid[line][Column(c)]
                        .flags
                        .insert(Flags::GRAPHICS_ATTACHMENT);
                }
            }
            log::debug!(
                "Term::apc_dispatch: Cursor advanced to {:?}",
                self.grid.cursor.point
            );
        }

        self.mark_fully_damaged();
    }
}
