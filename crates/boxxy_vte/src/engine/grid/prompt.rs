//! Keeps the live shell prompt out of reflow.
//!
//! On `SIGWINCH` a shell moves up by the rows it drew its prompt on and draws it again. If the
//! terminal rewraps those rows as well, the shell ends up on the wrong one, and the prompt
//! drifts or leaves copies of itself behind with every resize.

use std::cmp::{max, min};

use crate::engine::grid::row::Row;
use crate::engine::grid::{Dimensions, Grid, GridCell};
use crate::engine::index::{Column, Line, Point};
use crate::engine::term::cell::{Flags, ResetDiscriminant};

/// Prompt rows taken out of the grid while the rest of it reflows.
pub(super) struct DetachedPrompt<T> {
    rows: Vec<Row<T>>,
    /// Cursor position, with the line counted from the first prompt row.
    cursor_row: usize,
    cursor_column: Column,
}

impl<T: GridCell + Default + PartialEq> Grid<T> {
    /// Remember the cursor's row as the first one of a prompt.
    pub fn mark_prompt_start(&mut self) {
        let line = self.cursor.point.line;
        self.raw[line].prompt_start = true;
    }

    /// First row of the prompt the cursor is in, unless it has scrolled out of the viewport.
    fn live_prompt_start(&self) -> Option<Line> {
        (0..=self.cursor.point.line.0)
            .rev()
            .map(Line)
            .find(|&line| self.raw[line].prompt_start)
    }

    /// Take the live prompt out, leaving blank rows with the cursor on the first of them.
    pub(super) fn detach_prompt(&mut self) -> Option<DetachedPrompt<T>> {
        let start = self.live_prompt_start()?;
        let cursor = self.cursor.point;

        // Output without a trailing newline may have wrapped onto the prompt's row.
        if start > self.topmost_line() {
            let above = &mut self.raw[start - 1i32];
            if above
                .last()
                .is_some_and(|cell| cell.flags().contains(Flags::WRAPLINE))
                && let Some(cell) = above.last_mut()
            {
                cell.flags_mut().remove(Flags::WRAPLINE);
            }
        }

        let last = (cursor.line.0..self.lines as i32)
            .rev()
            .find(|&line| !self.raw[Line(line)].is_clear())
            .unwrap_or(cursor.line.0);
        let columns = self.columns;
        let rows = (start.0..=last)
            .map(|line| std::mem::replace(&mut self.raw[Line(line)], Row::new(columns)))
            .collect();

        let past_edge = usize::from(self.cursor.input_needs_wrap);
        self.cursor.input_needs_wrap = false;
        self.cursor.point = Point::new(start, Column(0));

        Some(DetachedPrompt {
            rows,
            cursor_row: (cursor.line.0 - start.0) as usize,
            cursor_column: cursor.column + past_edge,
        })
    }

    /// Put the prompt back at the cursor, each row cut or padded to the new width.
    pub(super) fn attach_prompt<D>(&mut self, prompt: DetachedPrompt<T>)
    where
        T: ResetDiscriminant<D>,
        D: PartialEq,
    {
        let mut start = self.cursor.point.line;

        // Output that reflowed onto more rows can leave too little room below it.
        let overflow = (start.0 as usize + prompt.rows.len()).saturating_sub(self.lines);
        if overflow > 0 {
            self.scroll_up(&(Line(0)..Line(self.lines as i32)), overflow);
            start -= overflow;
            self.saved_cursor.point.line = max(self.saved_cursor.point.line - overflow, Line(0));
        }

        for (i, mut row) in prompt.rows.into_iter().enumerate() {
            row.fit(self.columns);
            self.raw[start + i] = row;
        }

        self.cursor.point = Point::new(
            start + prompt.cursor_row,
            min(prompt.cursor_column, Column(self.columns - 1)),
        );
    }
}

impl<T: GridCell + Default> Row<T> {
    /// Cut or pad the row to `columns` without wrapping it.
    fn fit(&mut self, columns: usize) {
        if self
            .last()
            .is_some_and(|cell| cell.flags().contains(Flags::WRAPLINE))
            && let Some(cell) = self.last_mut()
        {
            cell.flags_mut().remove(Flags::WRAPLINE);
        }

        self.shrink(columns);
        self.grow(columns);

        // A wide character needs the column after it, which may have been cut off.
        if self
            .last()
            .is_some_and(|cell| cell.flags().contains(Flags::WIDE_CHAR))
            && let Some(cell) = self.last_mut()
        {
            *cell = T::default();
        }
    }
}
