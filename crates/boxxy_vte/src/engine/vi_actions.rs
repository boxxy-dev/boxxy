//! High-level Vi/Copy Mode actions executed against `Term<T>` on the event loop thread.
//!
//! Builds on the grid-level `ViModeCursor` / `ViMotion` primitives in `vi_mode.rs` to
//! provide complete Alacritty-parity + Boxxy-enhanced Vi navigation, visual selection,
//! inline character find (`f`/`F`/`t`/`T`), viewport alignment (`zz`/`zt`/`zb`),
//! OSC 133 prompt jumps (`[[`/`]]`), word-under-cursor search (`*`/`#`), and
//! command-block extraction for Ask Boxxy-Claw.

use crate::engine::event::EventListener;
use crate::engine::grid::{Dimensions, Scroll};
use crate::engine::index::{Boundary, Column, Direction, Line, Point, Side};
use crate::engine::selection::{Selection, SelectionType};
use crate::engine::term::cell::Flags;
use crate::engine::term::{Term, TermMode};
use crate::engine::vi_mode::ViMotion;

/// Viewport alignment modes for `zz` / `zt` / `zb`.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum ViViewportAlign {
    Center,
    Top,
    Bottom,
}

/// Actions dispatched from the UI's `ViController` to the `EventLoop`'s `Term<T>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ViAction {
    /// Toggle Vi mode on or off.
    Toggle,
    /// Explicitly exit Vi mode, clearing any active selection and returning to bottom.
    Exit,
    /// Apply a `ViMotion` `count` times (minimum 1).
    Motion(ViMotion, usize),
    /// Scroll the viewport and Vi cursor together by `lines` (positive = up, negative = down).
    Scroll(i32),
    /// Scroll the viewport by a fraction of screen height (`numerator / denominator`,
    /// positive = up, negative = down) and move the Vi cursor accordingly.
    ScrollPage { numerator: i32, denominator: i32 },
    /// Jump to the topmost line in scrollback (`gg`).
    GotoTop,
    /// Jump to the bottommost line (`G`).
    GotoBottom,
    /// Jump to a 1-based line number counted from the topmost scrollback line (`{N}G`).
    GotoLine(usize),
    /// Move the Vi cursor directly to `point` (clamped to grid) and clear any selection.
    GotoPoint(Point),
    /// Align the viewport around the current Vi cursor (`zz`, `zt`, `zb`).
    AlignViewport(ViViewportAlign),
    /// Inline character find on the current line (`f`/`F`/`t`/`T` and `;`/`,`).
    FindChar {
        ch: char,
        forward: bool,
        till: bool,
        count: usize,
    },
    /// Start, switch, or clear a visual selection (`v`, `V`, `Ctrl+v`).
    ToggleSelection(SelectionType),
    /// Swap the visual selection anchor and active cursor endpoint (`o`).
    SwapSelectionAnchor,
    /// Clear the active visual selection while staying in Vi Normal mode (`Esc`).
    ClearSelection,
    /// Copy the active visual selection to the clipboard; optionally exit Vi mode (`y`).
    Yank { exit_after: bool },
    /// Copy the entire line under the Vi cursor to the clipboard and exit Vi mode (`yy`/`Y`).
    YankLine,
    /// Jump the Vi cursor to the previous (`Direction::Left`) or next (`Direction::Right`)
    /// OSC 133 semantic prompt boundary `count` times (`[[` / `]]`).
    JumpPrompt(Direction, usize),
}

/// Outcome returned by `Term::vi_apply_action`.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ViActionOutcome {
    /// Whether the terminal state changed and requires a `RenderState` publish.
    pub needs_render: bool,
    /// Optional text to store in the system clipboard (`y`, `yy`, `Y`).
    pub clipboard_text: Option<String>,
}

impl<T: EventListener> Term<T> {
    /// Execute a high-level `ViAction` on the terminal grid.
    pub fn vi_apply_action(&mut self, action: ViAction) -> ViActionOutcome {
        match action {
            ViAction::Toggle => {
                let was_vi = self.mode().contains(TermMode::VI);
                self.toggle_vi_mode();
                if was_vi {
                    // Exiting Vi mode clears selection and snaps back to live bottom.
                    self.selection = None;
                    if self.grid().display_offset() > 0 {
                        self.scroll_display(Scroll::Bottom);
                    }
                }
                ViActionOutcome {
                    needs_render: true,
                    clipboard_text: None,
                }
            }
            ViAction::Exit => {
                if !self.mode().contains(TermMode::VI) {
                    return ViActionOutcome::default();
                }
                self.toggle_vi_mode();
                self.selection = None;
                if self.grid().display_offset() > 0 {
                    self.scroll_display(Scroll::Bottom);
                }
                ViActionOutcome {
                    needs_render: true,
                    clipboard_text: None,
                }
            }
            ViAction::Motion(motion, count) => {
                if !self.mode().contains(TermMode::VI) {
                    return ViActionOutcome::default();
                }
                let steps = count.clamp(1, 10_000);
                for _ in 0..steps {
                    let prev = self.vi_mode_cursor.point;
                    self.vi_motion(motion);
                    if self.vi_mode_cursor.point == prev {
                        break;
                    }
                }
                ViActionOutcome {
                    needs_render: true,
                    clipboard_text: None,
                }
            }
            ViAction::Scroll(lines) => {
                if !self.mode().contains(TermMode::VI) || lines == 0 {
                    return ViActionOutcome::default();
                }
                self.vi_scroll_lines(lines);
                ViActionOutcome {
                    needs_render: true,
                    clipboard_text: None,
                }
            }
            ViAction::ScrollPage {
                numerator,
                denominator,
            } => {
                if !self.mode().contains(TermMode::VI) || denominator == 0 {
                    return ViActionOutcome::default();
                }
                let screen = self.screen_lines() as i32;
                let lines = ((screen * numerator) / denominator).max(if numerator > 0 {
                    1
                } else {
                    i32::MIN
                });
                let lines = if numerator < 0 {
                    ((screen * numerator) / denominator).min(-1)
                } else {
                    lines
                };
                self.vi_scroll_lines(lines);
                ViActionOutcome {
                    needs_render: true,
                    clipboard_text: None,
                }
            }
            ViAction::GotoTop => {
                if !self.mode().contains(TermMode::VI) {
                    return ViActionOutcome::default();
                }
                let top = self.topmost_line();
                self.vi_goto_point(Point::new(top, Column(0)));
                ViActionOutcome {
                    needs_render: true,
                    clipboard_text: None,
                }
            }
            ViAction::GotoBottom => {
                if !self.mode().contains(TermMode::VI) {
                    return ViActionOutcome::default();
                }
                let bottom = self.bottommost_line();
                self.vi_goto_point(Point::new(bottom, Column(0)));
                ViActionOutcome {
                    needs_render: true,
                    clipboard_text: None,
                }
            }
            ViAction::GotoLine(one_based) => {
                if !self.mode().contains(TermMode::VI) {
                    return ViActionOutcome::default();
                }
                let offset = one_based.saturating_sub(1) as i32;
                let target_line = (self.topmost_line() + offset)
                    .clamp(self.topmost_line(), self.bottommost_line());
                self.vi_goto_point(Point::new(target_line, Column(0)));
                ViActionOutcome {
                    needs_render: true,
                    clipboard_text: None,
                }
            }
            ViAction::GotoPoint(point) => {
                if !self.mode().contains(TermMode::VI) {
                    return ViActionOutcome::default();
                }
                self.selection = None;
                let clamped = point.grid_clamp(self, Boundary::Grid);
                self.vi_goto_point(clamped);
                ViActionOutcome {
                    needs_render: true,
                    clipboard_text: None,
                }
            }
            ViAction::AlignViewport(align) => {
                if !self.mode().contains(TermMode::VI) {
                    return ViActionOutcome::default();
                }
                self.vi_align_viewport(align);
                ViActionOutcome {
                    needs_render: true,
                    clipboard_text: None,
                }
            }
            ViAction::FindChar {
                ch,
                forward,
                till,
                count,
            } => {
                if !self.mode().contains(TermMode::VI) {
                    return ViActionOutcome::default();
                }
                let moved = self.vi_find_char(ch, forward, till, count.clamp(1, 1000));
                ViActionOutcome {
                    needs_render: moved,
                    clipboard_text: None,
                }
            }
            ViAction::ToggleSelection(ty) => {
                if !self.mode().contains(TermMode::VI) {
                    return ViActionOutcome::default();
                }
                let point = self.vi_mode_cursor.point;
                if let Some(ref mut sel) = self.selection {
                    if sel.ty == ty {
                        self.selection = None;
                    } else {
                        sel.ty = ty;
                        sel.include_all();
                    }
                } else {
                    let mut sel = Selection::new(ty, point, Side::Left);
                    sel.include_all();
                    self.selection = Some(sel);
                }
                ViActionOutcome {
                    needs_render: true,
                    clipboard_text: None,
                }
            }
            ViAction::SwapSelectionAnchor => {
                if !self.mode().contains(TermMode::VI) {
                    return ViActionOutcome::default();
                }
                if let Some(ref mut sel) = self.selection {
                    let new_point = sel.swap_anchor();
                    self.scroll_to_point(new_point);
                    self.vi_mode_cursor.point = new_point;
                    return ViActionOutcome {
                        needs_render: true,
                        clipboard_text: None,
                    };
                }
                ViActionOutcome::default()
            }
            ViAction::ClearSelection => {
                if self.selection.take().is_some() {
                    ViActionOutcome {
                        needs_render: true,
                        clipboard_text: None,
                    }
                } else {
                    ViActionOutcome::default()
                }
            }
            ViAction::Yank { exit_after } => {
                if !self.mode().contains(TermMode::VI) {
                    return ViActionOutcome::default();
                }
                let text = self
                    .selection_to_string()
                    .filter(|s| !s.trim_matches(['\n', '\r']).is_empty());
                self.selection = None;
                if exit_after {
                    self.toggle_vi_mode();
                    if self.grid().display_offset() > 0 {
                        self.scroll_display(Scroll::Bottom);
                    }
                }
                ViActionOutcome {
                    needs_render: true,
                    clipboard_text: text,
                }
            }
            ViAction::YankLine => {
                if !self.mode().contains(TermMode::VI) {
                    return ViActionOutcome::default();
                }
                let point = self.vi_mode_cursor.point;
                let start = self.line_search_left(point);
                let end = self.line_search_right(point);
                let text = self.bounds_to_string(start, end);
                let clipboard_text = if text.trim_matches(['\n', '\r']).is_empty() {
                    None
                } else {
                    Some(text)
                };
                self.selection = None;
                self.toggle_vi_mode();
                if self.grid().display_offset() > 0 {
                    self.scroll_display(Scroll::Bottom);
                }
                ViActionOutcome {
                    needs_render: true,
                    clipboard_text,
                }
            }
            ViAction::JumpPrompt(direction, count) => {
                if !self.mode().contains(TermMode::VI) {
                    return ViActionOutcome::default();
                }
                let steps = count.clamp(1, 1000);
                let mut moved = false;
                for _ in 0..steps {
                    if self.vi_jump_prompt(direction) {
                        moved = true;
                    } else {
                        break;
                    }
                }
                ViActionOutcome {
                    needs_render: moved,
                    clipboard_text: None,
                }
            }
        }
    }

    /// Scroll the viewport and Vi cursor together by `lines` (positive = up, negative = down).
    fn vi_scroll_lines(&mut self, lines: i32) {
        self.scroll_display(Scroll::Delta(lines));
        self.vi_mode_cursor = self.vi_mode_cursor.scroll(self, lines);
        self.scroll_to_point(self.vi_mode_cursor.point);
        self.vi_mode_recompute_selection();
    }

    /// Align viewport around the current Vi cursor (`zz`, `zt`, `zb`).
    fn vi_align_viewport(&mut self, align: ViViewportAlign) {
        let cursor_line = self.vi_mode_cursor.point.line.0;
        let screen_lines = self.screen_lines() as i32;
        let desired_row = match align {
            ViViewportAlign::Top => 0,
            ViViewportAlign::Center => screen_lines / 2,
            ViViewportAlign::Bottom => screen_lines.saturating_sub(1),
        };
        // Visible row is `line + display_offset`, so `display_offset = desired_row - cursor_line`.
        let desired_offset = (desired_row - cursor_line).clamp(0, self.history_size() as i32);
        let current_offset = self.grid().display_offset() as i32;
        let delta = desired_offset - current_offset;
        if delta != 0 {
            self.scroll_display(Scroll::Delta(delta));
        }
    }

    /// Inline character search (`f`/`F`/`t`/`T`) along the current row.
    fn vi_find_char(&mut self, target: char, forward: bool, till: bool, count: usize) -> bool {
        let line = self.vi_mode_cursor.point.line;
        let cols = self.columns();
        if cols == 0 {
            return false;
        }
        let start_col = self.vi_mode_cursor.point.column.0;
        let mut remaining = count;
        let mut found_col = None;

        if forward {
            for col in (start_col + 1)..cols {
                let cell = &self.grid()[line][Column(col)];
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    continue;
                }
                if cell.c == target {
                    remaining -= 1;
                    if remaining == 0 {
                        found_col = Some(col);
                        break;
                    }
                }
            }
        } else {
            for col in (0..start_col).rev() {
                let cell = &self.grid()[line][Column(col)];
                if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                    continue;
                }
                if cell.c == target {
                    remaining -= 1;
                    if remaining == 0 {
                        found_col = Some(col);
                        break;
                    }
                }
            }
        }

        let Some(mut dest_col) = found_col else {
            return false;
        };

        if till {
            if forward {
                dest_col = dest_col.saturating_sub(1);
                if dest_col > 0
                    && self.grid()[line][Column(dest_col)]
                        .flags
                        .contains(Flags::WIDE_CHAR_SPACER)
                {
                    dest_col -= 1;
                }
            } else {
                dest_col = (dest_col + 1).min(cols - 1);
                if dest_col + 1 < cols
                    && self.grid()[line][Column(dest_col)]
                        .flags
                        .contains(Flags::WIDE_CHAR_SPACER)
                {
                    dest_col += 1;
                }
            }
        }

        if dest_col == start_col {
            return false;
        }

        self.vi_goto_point(Point::new(line, Column(dest_col)));
        true
    }

    /// Jump Vi cursor to the previous (`Direction::Left`) or next (`Direction::Right`)
    /// OSC 133 semantic prompt start line.
    fn vi_jump_prompt(&mut self, direction: Direction) -> bool {
        if self.mode().contains(TermMode::ALT_SCREEN) {
            return false;
        }
        let topmost = self.topmost_line();
        let bottommost = self.bottommost_line();
        let cur_line = self.vi_mode_cursor.point.line;

        let row_has_prompt = |line: Line| -> bool {
            self.grid()[line][..]
                .iter()
                .any(|c| c.flags.contains(Flags::SEMANTIC_PROMPT))
        };
        let is_prompt_start = |line: Line| -> bool {
            row_has_prompt(line) && (line <= topmost || !row_has_prompt(line - 1))
        };

        let target = match direction {
            Direction::Left => {
                let mut line = cur_line - 1;
                let mut found = None;
                while line >= topmost {
                    if is_prompt_start(line) {
                        found = Some(line);
                        break;
                    }
                    line -= 1;
                }
                found
            }
            Direction::Right => {
                let mut line = cur_line + 1;
                let mut found = None;
                while line <= bottommost {
                    if is_prompt_start(line) {
                        found = Some(line);
                        break;
                    }
                    line += 1;
                }
                found
            }
        };

        if let Some(target_line) = target {
            self.vi_goto_point(Point::new(target_line, Column(0)));
            true
        } else {
            false
        }
    }

    /// Extract the semantic word and its inclusive `(start, end)` grid span under the Vi cursor.
    pub fn vi_word_span_at_cursor(&self) -> Option<(String, Point, Point)> {
        let point = self.vi_mode_cursor.point;
        let cell = &self.grid()[point];
        if cell.c.is_whitespace() || cell.c == '\0' {
            return None;
        }
        let start = self.semantic_search_left(point);
        let end = self.semantic_search_right(point);
        let text = self.bounds_to_string(start, end);
        let trimmed = text.trim();
        if trimmed.is_empty() {
            None
        } else {
            Some((trimmed.to_string(), start, end))
        }
    }

    /// Extract the semantic word under the Vi cursor (used by `*` and `#` search).
    pub fn vi_word_at_cursor(&self) -> Option<String> {
        self.vi_word_span_at_cursor().map(|(w, _, _)| w)
    }

    /// Extract the OSC 8 hyperlink URI directly under the Vi cursor, if any.
    pub fn vi_hyperlink_at_cursor(&self) -> Option<String> {
        let point = self.vi_mode_cursor.point;
        if let Some(link) = self.grid()[point].hyperlink() {
            return Some(link.uri().to_string());
        }
        // Fallback: extract a whitespace-delimited URL token under the cursor.
        let line = point.line;
        let cols = self.columns();
        if cols == 0 {
            return None;
        }
        let mut start = point.column.0;
        let mut end = point.column.0;
        let is_url_char = |c: char| {
            !c.is_whitespace() && c != '\0' && !matches!(c, '<' | '>' | '"' | '\'' | '(' | ')')
        };
        if !is_url_char(self.grid()[line][Column(start)].c) {
            return None;
        }
        while start > 0 && is_url_char(self.grid()[line][Column(start - 1)].c) {
            start -= 1;
        }
        while end + 1 < cols && is_url_char(self.grid()[line][Column(end + 1)].c) {
            end += 1;
        }
        let token = self.bounds_to_string(
            Point::new(line, Column(start)),
            Point::new(line, Column(end)),
        );
        let trimmed = token.trim_end_matches(['.', ',', ';', ':', ')', ']', '}']);
        if trimmed.starts_with("https://")
            || trimmed.starts_with("http://")
            || trimmed.starts_with("file://")
            || trimmed.starts_with("mailto:")
        {
            Some(trimmed.to_string())
        } else {
            None
        }
    }

    /// Extract text to send to Ask Boxxy-Claw (`a` key in Vi mode):
    /// 1. If a visual selection is active, returns the selected text.
    /// 2. Otherwise, if the Vi cursor is inside an OSC 133 command/output block,
    ///    returns that entire prompt + command + output block.
    /// 3. Otherwise, returns the logical wrapped line under the Vi cursor.
    pub fn vi_extract_for_claw(&self) -> Option<String> {
        if let Some(sel) = self
            .selection_to_string()
            .filter(|s| !s.trim_matches(['\n', '\r']).is_empty())
        {
            return Some(sel);
        }

        let point = self.vi_mode_cursor.point;
        let topmost = self.topmost_line();
        let bottommost = self.bottommost_line();

        let row_flags = |line: Line| -> Flags {
            self.grid()[line][..]
                .iter()
                .fold(Flags::empty(), |acc, c| acc | c.flags)
        };
        let semantic_mask = Flags::SEMANTIC_PROMPT | Flags::SEMANTIC_CMD | Flags::SEMANTIC_OUTPUT;

        if row_flags(point.line).intersects(semantic_mask) {
            // Walk up to the start of this command's prompt block.
            let mut start_line = point.line;
            while start_line > topmost {
                let prev = start_line - 1;
                let prev_f = row_flags(prev);
                if !prev_f.intersects(semantic_mask) {
                    break;
                }
                // Stop if we cross from prompt/input/output back into a previous output block.
                if prev_f.contains(Flags::SEMANTIC_OUTPUT)
                    && !row_flags(start_line).contains(Flags::SEMANTIC_OUTPUT)
                {
                    break;
                }
                start_line = prev;
            }
            // Walk down to the end of this command's output block.
            let mut end_line = point.line;
            while end_line < bottommost {
                let next = end_line + 1;
                let next_f = row_flags(next);
                if !next_f.intersects(semantic_mask) {
                    break;
                }
                if next_f.contains(Flags::SEMANTIC_PROMPT)
                    && !row_flags(end_line).contains(Flags::SEMANTIC_PROMPT)
                {
                    break;
                }
                end_line = next;
            }
            let text = self.bounds_to_string(
                Point::new(start_line, Column(0)),
                Point::new(end_line, self.last_column()),
            );
            if !text.trim().is_empty() {
                return Some(text);
            }
        }

        // Fallback: current logical line.
        let start = self.line_search_left(point);
        let end = self.line_search_right(point);
        let line_text = self.bounds_to_string(start, end);
        if line_text.trim().is_empty() {
            None
        } else {
            Some(line_text)
        }
    }

    /// Move the Vi cursor to `point` while preserving/extending any active visual selection,
    /// without creating a new selection if none was active (used for search matches in Vi mode).
    pub fn vi_jump_to_match(&mut self, point: Point) {
        let clamped = point.grid_clamp(self, Boundary::Grid);
        self.vi_goto_point(clamped);
    }
}

/// Build a regex pattern for Vi `*`/`#` word search, anchoring with `\b` only on sides
/// that begin or end with a regex word character (`[0-9A-Za-z_]`) so semantic tokens
/// like `--release`, `/etc/hosts`, or `$PATH` still match cleanly.
#[must_use]
pub fn build_word_search_regex(word: &str) -> String {
    let is_word_char = |c: char| c.is_alphanumeric() || c == '_';
    let mut escaped = String::with_capacity(word.len() * 2 + 4);
    if word.chars().next().is_some_and(is_word_char) {
        escaped.push_str("\\b");
    }
    for c in word.chars() {
        if "\\.*+?()|[]{}^$".contains(c) {
            escaped.push('\\');
        }
        escaped.push(c);
    }
    if word.chars().next_back().is_some_and(is_word_char) {
        escaped.push_str("\\b");
    }
    escaped
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::event::VoidListener;
    use crate::engine::term::test::TermSize;
    use crate::engine::term::{Config, Term};

    fn make_term(cols: usize, lines: usize) -> Term<VoidListener> {
        let size = TermSize::new(cols, lines);
        Term::new(Config::default(), &size, VoidListener)
    }

    fn write_row(term: &mut Term<VoidListener>, line: i32, text: &str) {
        for (i, ch) in text.chars().enumerate() {
            if i < term.columns() {
                term.grid_mut()[Line(line)][Column(i)].c = ch;
            }
        }
    }

    #[test]
    fn toggle_and_motion_with_count() {
        let mut term = make_term(20, 10);
        term.vi_apply_action(ViAction::Toggle);
        assert!(term.mode().contains(TermMode::VI));
        assert_eq!(term.vi_mode_cursor.point, Point::new(Line(0), Column(0)));

        term.vi_apply_action(ViAction::Motion(ViMotion::Down, 4));
        assert_eq!(term.vi_mode_cursor.point, Point::new(Line(4), Column(0)));

        term.vi_apply_action(ViAction::Motion(ViMotion::Right, 7));
        assert_eq!(term.vi_mode_cursor.point, Point::new(Line(4), Column(7)));

        term.vi_apply_action(ViAction::Exit);
        assert!(!term.mode().contains(TermMode::VI));
    }

    #[test]
    fn find_char_forward_backward_and_till() {
        let mut term = make_term(20, 5);
        write_row(&mut term, 0, "alpha beta gamma");
        term.vi_apply_action(ViAction::Toggle);

        // `fa` moves to second 'a' at col 4
        let out = term.vi_apply_action(ViAction::FindChar {
            ch: 'a',
            forward: true,
            till: false,
            count: 1,
        });
        assert!(out.needs_render);
        assert_eq!(term.vi_mode_cursor.point.column, Column(4));

        // `2ta` moves till the 2nd 'a' after col 4 (col 9 -> col 12, till -> col 11)
        term.vi_apply_action(ViAction::FindChar {
            ch: 'a',
            forward: true,
            till: true,
            count: 2,
        });
        assert_eq!(term.vi_mode_cursor.point.column, Column(11));

        // `Fb` moves back to 'b' at col 6
        term.vi_apply_action(ViAction::FindChar {
            ch: 'b',
            forward: false,
            till: false,
            count: 1,
        });
        assert_eq!(term.vi_mode_cursor.point.column, Column(6));
    }

    #[test]
    fn visual_selection_swap_and_yank() {
        let mut term = make_term(20, 5);
        write_row(&mut term, 0, "hello world");
        term.vi_apply_action(ViAction::Toggle);

        term.vi_apply_action(ViAction::ToggleSelection(SelectionType::Simple));
        term.vi_apply_action(ViAction::Motion(ViMotion::Right, 4));
        assert_eq!(term.vi_mode_cursor.point, Point::new(Line(0), Column(4)));

        // Swap anchor moves cursor back to col 0
        term.vi_apply_action(ViAction::SwapSelectionAnchor);
        assert_eq!(term.vi_mode_cursor.point, Point::new(Line(0), Column(0)));

        // Yank copies "hello" and exits Vi mode
        let out = term.vi_apply_action(ViAction::Yank { exit_after: true });
        assert_eq!(out.clipboard_text.as_deref(), Some("hello"));
        assert!(!term.mode().contains(TermMode::VI));
        assert!(term.selection.is_none());
    }

    #[test]
    fn yank_line_copies_full_row_and_exits() {
        let mut term = make_term(20, 5);
        write_row(&mut term, 1, "cargo test --all");
        term.vi_apply_action(ViAction::Toggle);
        term.vi_apply_action(ViAction::Motion(ViMotion::Down, 1));

        let out = term.vi_apply_action(ViAction::YankLine);
        assert_eq!(out.clipboard_text.as_deref(), Some("cargo test --all"));
        assert!(!term.mode().contains(TermMode::VI));
    }

    #[test]
    fn jump_prompt_navigates_osc133_markers_with_count() {
        let mut term = make_term(20, 10);
        write_row(&mut term, 1, "$ first");
        term.grid_mut()[Line(1)][Column(0)]
            .flags
            .insert(Flags::SEMANTIC_PROMPT);
        write_row(&mut term, 5, "$ second");
        term.grid_mut()[Line(5)][Column(0)]
            .flags
            .insert(Flags::SEMANTIC_PROMPT);
        write_row(&mut term, 8, "$ third");
        term.grid_mut()[Line(8)][Column(0)]
            .flags
            .insert(Flags::SEMANTIC_PROMPT);

        term.vi_apply_action(ViAction::Toggle);
        term.vi_apply_action(ViAction::JumpPrompt(Direction::Right, 2));
        assert_eq!(term.vi_mode_cursor.point.line, Line(5));

        term.vi_apply_action(ViAction::JumpPrompt(Direction::Right, 1));
        assert_eq!(term.vi_mode_cursor.point.line, Line(8));

        term.vi_apply_action(ViAction::JumpPrompt(Direction::Left, 2));
        assert_eq!(term.vi_mode_cursor.point.line, Line(1));
    }

    #[test]
    fn extract_for_claw_prefers_selection_then_osc133_block() {
        let mut term = make_term(30, 6);
        write_row(&mut term, 1, "$ ls");
        term.grid_mut()[Line(1)][Column(0)]
            .flags
            .insert(Flags::SEMANTIC_PROMPT);
        write_row(&mut term, 2, "file_a.rs");
        term.grid_mut()[Line(2)][Column(0)]
            .flags
            .insert(Flags::SEMANTIC_OUTPUT);
        write_row(&mut term, 3, "file_b.rs");
        term.grid_mut()[Line(3)][Column(0)]
            .flags
            .insert(Flags::SEMANTIC_OUTPUT);

        term.vi_apply_action(ViAction::Toggle);
        term.vi_apply_action(ViAction::Motion(ViMotion::Down, 2));

        let block = term.vi_extract_for_claw().unwrap();
        assert!(block.contains("$ ls"));
        assert!(block.contains("file_a.rs"));
        assert!(block.contains("file_b.rs"));

        // With visual selection, selection wins over the full block.
        term.vi_apply_action(ViAction::ToggleSelection(SelectionType::Simple));
        term.vi_apply_action(ViAction::Motion(ViMotion::Right, 5));
        assert_eq!(term.vi_extract_for_claw().as_deref(), Some("file_a"));
    }

    #[test]
    fn word_and_url_at_cursor() {
        let mut term = make_term(40, 3);
        write_row(&mut term, 0, "see https://example.com/docs here");
        term.vi_apply_action(ViAction::Toggle);
        assert_eq!(term.vi_word_at_cursor().as_deref(), Some("see"));

        term.vi_goto_point(Point::new(Line(0), Column(10)));
        assert_eq!(
            term.vi_hyperlink_at_cursor().as_deref(),
            Some("https://example.com/docs")
        );
    }

    #[test]
    fn word_search_regex_handles_flags_paths_and_identifiers() {
        let mut term = make_term(40, 4);
        write_row(&mut term, 0, "cmd --flag /etc/conf alpha_1");
        write_row(&mut term, 2, "run --flag /etc/conf alpha_12 alpha_1");

        let re_flag = build_word_search_regex("--flag");
        assert_eq!(re_flag, r"--flag\b");
        let mut s_flag = crate::engine::term::search::RegexSearch::new(&re_flag, false).unwrap();
        let m = term
            .search_next(
                &mut s_flag,
                Point::new(Line(0), Column(10)),
                Direction::Right,
                Side::Left,
                None,
            )
            .unwrap();
        assert_eq!(*m.start(), Point::new(Line(2), Column(4)));

        let re_id = build_word_search_regex("alpha_1");
        assert_eq!(re_id, r"\balpha_1\b");
        let mut s_id = crate::engine::term::search::RegexSearch::new(&re_id, false).unwrap();
        // Skips `alpha_12` and lands on exact whole-word `alpha_1` at col 30.
        let m2 = term
            .search_next(
                &mut s_id,
                Point::new(Line(1), Column(0)),
                Direction::Right,
                Side::Left,
                None,
            )
            .unwrap();
        assert_eq!(*m2.start(), Point::new(Line(2), Column(30)));
    }

    #[test]
    fn swap_alt_clamps_scrollback_vi_cursor_into_alt_grid() {
        use crate::engine::ansi::Handler;

        let mut term = make_term(20, 4);
        for _ in 0..10 {
            term.linefeed();
        }
        assert!(term.history_size() > 0);

        term.vi_apply_action(ViAction::Toggle);
        term.vi_apply_action(ViAction::GotoTop);
        assert!(term.vi_mode_cursor.point.line < Line(0));

        // Entering alt screen swaps to a 0-history grid; cursor must clamp safely.
        term.swap_alt();
        assert!(term.vi_mode_cursor.point.line >= Line(0));
        assert!(term.vi_word_at_cursor().is_none());
        term.vi_apply_action(ViAction::Motion(ViMotion::Down, 1));
        assert_eq!(term.vi_mode_cursor.point.line, Line(1));
    }
}
