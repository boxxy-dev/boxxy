//! Exports the `Term` type which is a high-level API for the Grid.

use std::ops::Range;
use std::sync::Arc;
use std::{cmp, mem, slice};

#[cfg(feature = "serde")]
use serde::{Deserialize, Serialize};
use unicode_width::UnicodeWidthChar;

use crate::engine::ansi::{CharsetIndex, CursorStyle, KeyboardModes};
use crate::engine::event::{Event, EventListener};
use crate::engine::grid::{Dimensions, Grid};
use crate::engine::index::{Column, Line, Point};
use crate::engine::selection::Selection;
use crate::engine::term::cell::{Cell, Flags};
use crate::engine::term::color::Colors;
use crate::engine::term::modes::TabStops;
use crate::engine::vi_mode::ViModeCursor;

mod buffer;
pub mod cell;
pub mod color;
mod cursor;
mod handler;
mod modes;
pub(crate) mod pointer_shape;
mod render_state;
pub mod search;
#[cfg(test)]
mod tests;

pub use self::handler::{color_scheme_report, is_dark_rgb, visibility_report};
pub use self::modes::{ClipboardType, TermMode};
pub use self::render_state::{RenderState, RenderableContent, RenderableCursor};

/// Minimum number of columns.
///
/// A minimum of 2 is necessary to hold fullwidth unicode characters.
pub const MIN_COLUMNS: usize = 2;

/// Minimum number of visible lines.
pub const MIN_SCREEN_LINES: usize = 1;

/// Max size of the window title stack.
pub(super) const TITLE_STACK_MAX_DEPTH: usize = 4096;

/// Default semantic escape characters.
pub const SEMANTIC_ESCAPE_CHARS: &str = ",│`|:\"' ()[]{}<>\t";

/// Max size of the keyboard modes.
pub(super) const KEYBOARD_MODE_STACK_MAX_DEPTH: usize = TITLE_STACK_MAX_DEPTH;

/// Default tab interval, corresponding to terminfo `it` value.
pub(super) const INITIAL_TABSTOPS: usize = 8;

/// Convert a terminal point to a viewport relative point.
#[inline]
pub fn point_to_viewport(display_offset: usize, point: Point) -> Option<Point<usize>> {
    let viewport_line = point.line.0 + display_offset as i32;
    usize::try_from(viewport_line)
        .ok()
        .map(|line| Point::new(line, point.column))
}

/// Convert a viewport relative point to a terminal point.
#[inline]
pub fn viewport_to_point(display_offset: usize, point: Point<usize>) -> Point {
    let line = Line(point.line as i32) - display_offset;
    Point::new(line, point.column)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LineDamageBounds {
    /// Damaged line number.
    pub line: usize,

    /// Leftmost damaged column.
    pub left: usize,

    /// Rightmost damaged column.
    pub right: usize,
}

impl LineDamageBounds {
    #[inline]
    pub fn new(line: usize, left: usize, right: usize) -> Self {
        Self { line, left, right }
    }

    #[inline]
    pub fn undamaged(line: usize, num_cols: usize) -> Self {
        Self {
            line,
            left: num_cols,
            right: 0,
        }
    }

    #[inline]
    pub fn reset(&mut self, num_cols: usize) {
        *self = Self::undamaged(self.line, num_cols);
    }

    #[inline]
    pub fn expand(&mut self, left: usize, right: usize) {
        self.left = cmp::min(self.left, left);
        self.right = cmp::max(self.right, right);
    }

    #[inline]
    pub fn is_damaged(&self) -> bool {
        self.left <= self.right
    }
}

/// Terminal damage information collected since the last [`Term::reset_damage`] call.
#[derive(Debug)]
pub enum TermDamage<'a> {
    /// The entire terminal is damaged.
    Full,

    /// Iterator over damaged lines in the terminal.
    Partial(TermDamageIterator<'a>),
}

/// Iterator over the terminal's viewport damaged lines.
#[derive(Clone, Debug)]
pub struct TermDamageIterator<'a> {
    line_damage: slice::Iter<'a, LineDamageBounds>,
    display_offset: usize,
}

impl<'a> TermDamageIterator<'a> {
    pub fn new(line_damage: &'a [LineDamageBounds], display_offset: usize) -> Self {
        let num_lines = line_damage.len();
        // Filter out invisible damage.
        let line_damage = &line_damage[..num_lines.saturating_sub(display_offset)];
        Self {
            display_offset,
            line_damage: line_damage.iter(),
        }
    }
}

impl Iterator for TermDamageIterator<'_> {
    type Item = LineDamageBounds;

    fn next(&mut self) -> Option<Self::Item> {
        self.line_damage.find_map(|line| {
            line.is_damaged().then_some(LineDamageBounds::new(
                line.line + self.display_offset,
                line.left,
                line.right,
            ))
        })
    }
}

/// State of the terminal damage.
pub(super) struct TermDamageState {
    /// Hint whether terminal should be damaged entirely regardless of the actual damage changes.
    pub(super) full: bool,

    /// Information about damage on terminal lines.
    pub(super) lines: Vec<LineDamageBounds>,

    /// Old terminal cursor point.
    pub(super) last_cursor: Point,

    /// Monotonic counter incremented on every viewport cell/region mutation.
    pub(crate) epoch: u64,
}

impl TermDamageState {
    pub(super) fn new(num_cols: usize, num_lines: usize) -> Self {
        let lines = (0..num_lines)
            .map(|line| LineDamageBounds::undamaged(line, num_cols))
            .collect();

        Self {
            full: true,
            lines,
            last_cursor: Default::default(),
            epoch: 0,
        }
    }

    #[inline]
    pub(super) fn resize(&mut self, num_cols: usize, num_lines: usize) {
        // Reset point, so old cursor won't end up outside of the viewport.
        self.last_cursor = Default::default();
        self.full = true;
        self.epoch = self.epoch.wrapping_add(1);

        self.lines.clear();
        self.lines.reserve(num_lines);
        for line in 0..num_lines {
            self.lines.push(LineDamageBounds::undamaged(line, num_cols));
        }
    }

    /// Damage point inside of the viewport.
    #[inline]
    pub(super) fn damage_point(&mut self, point: Point<usize>) {
        self.damage_line(point.line, point.column.0, point.column.0);
    }

    /// Expand `line`'s damage to span at least `left` to `right` column.
    #[inline]
    pub(super) fn damage_line(&mut self, line: usize, left: usize, right: usize) {
        self.epoch = self.epoch.wrapping_add(1);
        if !self.full {
            self.lines[line].expand(left, right);
        }
    }

    /// Reset information about terminal damage.
    pub(super) fn reset(&mut self, num_cols: usize) {
        self.full = false;
        self.lines.iter_mut().for_each(|line| line.reset(num_cols));
    }
}

pub struct Term<T> {
    /// Terminal focus controlling the cursor shape.
    pub is_focused: bool,

    /// Whether the terminal surface is currently mapped/visible (`DECSET 2033` / `CSI ? 998 n`).
    pub is_visible: bool,

    /// Cursor for keyboard selection.
    pub vi_mode_cursor: ViModeCursor,

    pub selection: Option<Selection>,

    /// Currently active grid.
    ///
    /// Tracks the screen buffer currently in use. While the alternate screen buffer is active,
    /// this will be the alternate grid. Otherwise it is the primary screen buffer.
    grid: Grid<Cell>,

    /// Currently inactive grid.
    ///
    /// Opposite of the active grid. While the alternate screen buffer is active, this will be the
    /// primary grid. Otherwise it is the alternate screen buffer.
    inactive_grid: Grid<Cell>,

    /// Index into `charsets`, pointing to what ASCII is currently being mapped to.
    active_charset: CharsetIndex,

    /// Tabstops.
    tabs: TabStops,

    /// Mode flags.
    mode: TermMode,

    /// Scroll region.
    ///
    /// Range going from top to bottom of the terminal, indexed from the top of the viewport.
    scroll_region: Range<Line>,

    /// Modified terminal colors.
    colors: Colors,

    /// Monotonic generation incremented whenever `OSC 4/10/11/12` or `OSC 104/110/111/112`
    /// modifies `self.colors`.
    pub(crate) colors_generation: u64,

    /// True if at least one entry in `self.colors` is `Some(...)`.
    pub(crate) has_custom_colors: bool,

    /// Cached extracted selection string keyed by `(SelectionRange, epoch)` so 120 Hz
    /// render snapshots do not re-walk 10,000 scrollback lines when the selected content
    /// has not changed.
    pub(crate) selection_text_cache: Option<(
        crate::engine::selection::SelectionRange,
        u64,
        Option<Arc<str>>,
    )>,

    /// Current style of the cursor.
    cursor_style: Option<CursorStyle>,

    /// Proxy for sending events to the event loop.
    event_proxy: T,

    /// Current title of the window.
    title: Option<String>,

    /// Stack of saved window titles. When a title is popped from this stack, the `title` for the
    /// term is set.
    title_stack: Vec<Option<String>>,

    /// The stack for the keyboard modes.
    keyboard_mode_stack: Vec<KeyboardModes>,

    /// Currently inactive keyboard mode stack.
    inactive_keyboard_mode_stack: Vec<KeyboardModes>,

    /// Active screen `OSC 22` mouse pointer shape stack.
    pub(crate) pointer_shape_stack: Vec<&'static str>,

    /// Inactive screen `OSC 22` mouse pointer shape stack (isolated across `?1049h`/`?1049l`).
    pub(crate) inactive_pointer_shape_stack: Vec<&'static str>,

    /// Information about damaged cells.
    damage: TermDamageState,

    /// Kitty graphics state.
    pub kitty_graphics: crate::engine::kitty::KittyGraphics,

    /// Cell dimensions in pixels.
    pub cell_width: u16,
    pub cell_height: u16,

    /// Config directly for the terminal.
    config: Config,

    pub cl_mode: Option<String>,

    /// Whether the shell is at a prompt that it redraws itself after a resize.
    pub(super) live_prompt: bool,

    /// Whether any cell in the terminal has ever allocated `CellExtra` (`zerowidth`,
    /// `underline_color`, or `hyperlink`) since the last reset. When `false`, bulk ASCII
    /// and reset loops can skip per-cell `Option<Arc<CellExtra>>` drop checks.
    pub(super) has_any_extra: bool,
}

/// Configuration options for the [`Term`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// The maximum amount of scrolling history.
    pub scrolling_history: usize,

    /// Default cursor style to reset the cursor to.
    pub default_cursor_style: CursorStyle,

    /// Cursor style for Vi mode.
    pub vi_mode_cursor_style: Option<CursorStyle>,

    /// The characters which terminate semantic selection.
    ///
    /// The default value is [`SEMANTIC_ESCAPE_CHARS`].
    pub semantic_escape_chars: String,

    /// Whether to enable kitty keyboard protocol.
    pub kitty_keyboard: bool,

    /// OSC52 support mode.
    pub osc52: Osc52,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            scrolling_history: 10000,
            semantic_escape_chars: SEMANTIC_ESCAPE_CHARS.to_owned(),
            default_cursor_style: Default::default(),
            vi_mode_cursor_style: Default::default(),
            kitty_keyboard: true,
            osc52: Default::default(),
        }
    }
}

/// OSC 52 behavior.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
#[cfg_attr(
    feature = "serde",
    derive(Serialize, Deserialize),
    serde(rename_all = "lowercase")
)]
pub enum Osc52 {
    /// The handling of the escape sequence is disabled.
    Disabled,
    /// Only copy sequence is accepted.
    #[default]
    OnlyCopy,
    /// Only paste sequence is accepted.
    OnlyPaste,
    /// Both are accepted.
    CopyPaste,
}

impl<T> Term<T> {
    pub fn event_proxy(&self) -> &T {
        &self.event_proxy
    }

    pub fn set_osc52(&mut self, policy: Osc52) {
        self.config.osc52 = policy;
    }

    pub fn new<D: Dimensions>(config: Config, dimensions: &D, event_proxy: T) -> Self {
        let num_cols = dimensions.columns();
        let num_lines = dimensions.screen_lines();

        let history_size = config.scrolling_history;
        let grid = Grid::new(num_lines, num_cols, history_size);
        let inactive_grid = Grid::new(num_lines, num_cols, 0);

        let tabs = TabStops::new(grid.columns());

        let scroll_region = Line(0)..Line(grid.screen_lines() as i32);

        // Initialize terminal damage, covering the entire terminal upon launch.
        let damage = TermDamageState::new(num_cols, num_lines);

        Self {
            inactive_grid,
            scroll_region,
            event_proxy,
            damage,
            config,
            grid,
            tabs,
            inactive_keyboard_mode_stack: Default::default(),
            keyboard_mode_stack: Default::default(),
            pointer_shape_stack: Default::default(),
            inactive_pointer_shape_stack: Default::default(),
            active_charset: Default::default(),
            vi_mode_cursor: Default::default(),
            cursor_style: Default::default(),
            colors: color::Colors::default(),
            colors_generation: 0,
            has_custom_colors: false,
            selection_text_cache: None,
            title_stack: Default::default(),
            is_focused: Default::default(),
            is_visible: true,
            selection: Default::default(),
            title: Default::default(),
            mode: Default::default(),
            kitty_graphics: crate::engine::kitty::KittyGraphics::new(),
            cell_width: dimensions.cell_width(),
            cell_height: dimensions.cell_height(),
            cl_mode: None,
            live_prompt: false,
            has_any_extra: false,
        }
    }

    /// Collect the information about the changes in the lines, which
    /// could be used to minimize the amount of drawing operations.
    #[must_use]
    pub fn damage(&mut self) -> TermDamage<'_> {
        if self.mode.contains(TermMode::INSERT) {
            self.mark_fully_damaged();
        }

        let previous_cursor = mem::replace(&mut self.damage.last_cursor, self.grid.cursor.point);

        if self.damage.full {
            return TermDamage::Full;
        }

        if self.damage.last_cursor != previous_cursor {
            let point = Point::new(previous_cursor.line.0 as usize, previous_cursor.column);
            self.damage.damage_point(point);
        }

        self.damage_cursor();

        let display_offset = self.grid().display_offset();
        TermDamage::Partial(TermDamageIterator::new(&self.damage.lines, display_offset))
    }

    /// Resets the terminal damage information.
    pub fn reset_damage(&mut self) {
        self.damage.reset(self.columns());
    }

    #[inline]
    pub(super) fn mark_fully_damaged(&mut self) {
        self.damage.full = true;
        self.damage.epoch = self.damage.epoch.wrapping_add(1);
    }

    /// Return the extracted selection text as a shared `Arc<str>`, reusing the cached
    /// allocation when neither the selection range nor the underlying grid rows changed.
    pub(crate) fn cached_selection_arc(
        &mut self,
        range: crate::engine::selection::SelectionRange,
    ) -> Option<Arc<str>> {
        // Scrollback rows (`line < 0`) only change when `grid.history_epoch` advances.
        // Selections touching the viewport (`end.line >= 0`) also depend on `damage.epoch`.
        let epoch = if range.end.line.0 < 0 {
            self.grid.history_epoch
        } else {
            self.damage.epoch ^ self.grid.history_epoch.rotate_left(32)
        };

        if let Some((cached_range, cached_epoch, ref cached_text)) = self.selection_text_cache
            && cached_range == range
            && cached_epoch == epoch
        {
            return cached_text.clone();
        }

        let computed = self
            .selection_to_string()
            .filter(|s| !s.trim_matches(['\n', '\r']).is_empty())
            .map(Arc::<str>::from);
        self.selection_text_cache = Some((range, epoch, computed.clone()));
        computed
    }

    /// Set new options for the [`Term`].
    pub fn set_options(&mut self, options: Config)
    where
        T: EventListener,
    {
        let old_config = mem::replace(&mut self.config, options);

        let title_event = match &self.title {
            Some(title) => Event::Title(title.clone()),
            None => Event::ResetTitle,
        };

        self.event_proxy.send_event(title_event);

        if self.mode.contains(TermMode::ALT_SCREEN) {
            self.inactive_grid
                .update_history(self.config.scrolling_history);
        } else {
            self.grid.update_history(self.config.scrolling_history);
        }

        if self.config.kitty_keyboard != old_config.kitty_keyboard {
            self.keyboard_mode_stack = Vec::new();
            self.inactive_keyboard_mode_stack = Vec::new();
            self.mode.remove(TermMode::KITTY_KEYBOARD_PROTOCOL);
        }

        self.mark_fully_damaged();
    }

    /// Access to the raw grid data structure.
    pub fn grid(&self) -> &Grid<Cell> {
        &self.grid
    }

    /// Mutable access to the raw grid data structure.
    pub fn grid_mut(&mut self) -> &mut Grid<Cell> {
        &mut self.grid
    }

    #[inline]
    pub fn exit(&mut self)
    where
        T: EventListener,
    {
        self.event_proxy.send_event(Event::Exit);
    }

    pub fn colors(&self) -> &Colors {
        &self.colors
    }
}

impl<T> Dimensions for Term<T> {
    #[inline]
    fn columns(&self) -> usize {
        self.grid.columns()
    }

    #[inline]
    fn screen_lines(&self) -> usize {
        self.grid.screen_lines()
    }

    #[inline]
    fn total_lines(&self) -> usize {
        self.grid.total_lines()
    }
}

/// Terminal test helpers.
pub mod test {
    use super::{Column, Config, Dimensions, Flags, Line, Term, UnicodeWidthChar};

    #[cfg(feature = "serde")]
    use serde::{Deserialize, Serialize};

    use crate::engine::event::VoidListener;

    #[cfg_attr(feature = "serde", derive(Serialize, Deserialize))]
    pub struct TermSize {
        pub columns: usize,
        pub screen_lines: usize,
    }

    impl TermSize {
        pub fn new(columns: usize, screen_lines: usize) -> Self {
            Self {
                columns,
                screen_lines,
            }
        }
    }

    impl Dimensions for TermSize {
        fn total_lines(&self) -> usize {
            self.screen_lines()
        }

        fn screen_lines(&self) -> usize {
            self.screen_lines
        }

        fn columns(&self) -> usize {
            self.columns
        }
    }

    pub fn mock_term(content: &str) -> Term<VoidListener> {
        let lines: Vec<&str> = content.split('\n').collect();
        let num_cols = lines
            .iter()
            .map(|line| {
                line.chars()
                    .filter(|c| *c != '\r')
                    .map(|c| c.width().unwrap())
                    .sum()
            })
            .max()
            .unwrap_or(0);

        let size = TermSize::new(num_cols, lines.len());
        let mut term = Term::new(Config::default(), &size, VoidListener);

        for (line, text) in lines.iter().enumerate() {
            let line = Line(line as i32);
            if !text.ends_with('\r') && line + 1 != lines.len() {
                term.grid[line][Column(num_cols - 1)]
                    .flags
                    .insert(Flags::WRAPLINE);
            }

            let mut index = 0;
            for c in text.chars().take_while(|c| *c != '\r') {
                term.grid[line][Column(index)].c = c;

                let width = c.width().unwrap();
                if width == 2 {
                    term.grid[line][Column(index)]
                        .flags
                        .insert(Flags::WIDE_CHAR);
                    term.grid[line][Column(index + 1)]
                        .flags
                        .insert(Flags::WIDE_CHAR_SPACER);
                }

                index += width;
            }
        }

        term
    }
}
