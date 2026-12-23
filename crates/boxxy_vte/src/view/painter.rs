//! Terminal grid color resolution, `Rc<GridRow>` builder, search highlights,
//! selection/hover overlays, and cursor geometry for `TerminalView`.

use std::ops::Range;
use std::rc::Rc;

use rune::text::{Link, TextDecoration};
use rune::{Color, GridRow, Shape, Span, TextStyle};

use crate::engine::ansi::{Color as AnsiColor, CursorShape, NamedColor, Rgb};
use crate::engine::index::{Column, Line, Point};
use crate::engine::term::cell::{Cell, Flags};
use crate::engine::term::color::Colors;
use crate::engine::term::{RenderState, TermMode};
use crate::terminal::kitty_layout::KITTY_UNICODE_PLACEHOLDER;

use super::box_drawing::{is_procedural_cell_char, try_append_cell_shape};
use super::cache::CachedRow;
use super::metrics::snap_box_edges;

/// Maximum viewport search highlight spans per frame.
pub const MAX_VIEWPORT_SEARCH_SPANS: usize = 256;

/// Terminal color palette + semantic overlay colors for `TerminalView`.
#[derive(Clone, Debug, PartialEq)]
pub struct TerminalPalette {
    /// 16 ANSI colors (0..8 normal, 8..16 bright).
    pub ansi: [Color; 16],
    /// Default foreground color.
    pub foreground: Color,
    /// Default background color.
    pub background: Color,
    /// Default cursor color (overridden by `OSC 12` when set).
    pub cursor: Color,
    /// Selection highlight fill color (translucent).
    pub selection_bg: Color,
    /// Passive search match highlight fill color.
    pub search_match_bg: Color,
    /// Active/selected search match highlight fill color.
    pub search_active_bg: Color,
    /// Monotonic revision stamp for `RowCacheEpochKey`.
    pub revision: u64,
}

impl Default for TerminalPalette {
    fn default() -> Self {
        Self::boxxy_dark()
    }
}

impl TerminalPalette {
    /// Boxxy Dark default ANSI palette (Carbon `#1d1d20` + Peanut Green `#7ec868` accent).
    #[must_use]
    pub fn boxxy_dark() -> Self {
        Self {
            ansi: [
                rgb_color(0x1d, 0x1d, 0x20), // Black
                rgb_color(0xe0, 0x6c, 0x75), // Red
                rgb_color(0x7e, 0xc8, 0x68), // Green
                rgb_color(0xf5, 0xb9, 0x71), // Yellow
                rgb_color(0x7d, 0xc4, 0xe4), // Blue
                rgb_color(0xc6, 0x78, 0xdd), // Magenta
                rgb_color(0x56, 0xb6, 0xc2), // Cyan
                rgb_color(0xd8, 0xdc, 0xe4), // White
                rgb_color(0x5c, 0x63, 0x70), // Bright Black
                rgb_color(0xf2, 0x8b, 0x94), // Bright Red
                rgb_color(0x9d, 0xdf, 0x89), // Bright Green
                rgb_color(0xf9, 0xd0, 0x94), // Bright Yellow
                rgb_color(0x9b, 0xd8, 0xf2), // Bright Blue
                rgb_color(0xd9, 0x9a, 0xeb), // Bright Magenta
                rgb_color(0x7a, 0xd0, 0xdc), // Bright Cyan
                rgb_color(0xf8, 0xf9, 0xfc), // Bright White
            ],
            foreground: rgb_color(0xeb, 0xed, 0xf0),
            background: rgb_color(0x1d, 0x1d, 0x20),
            cursor: rgb_color(0x7e, 0xc8, 0x68),
            selection_bg: Color::srgba_u8(0x7e, 0xc8, 0x68, 96),
            search_match_bg: Color::srgba_u8(0xf5, 0xc2, 0x11, 132),
            search_active_bg: Color::srgba_u8(0xff, 0x78, 0x00, 196),
            revision: 1,
        }
    }

    /// Boxxy Light default ANSI palette (`#ffffff` / `#ecfafb` paper + `#111418` ink + `#00acc1` cyan accent).
    #[must_use]
    pub fn boxxy_light() -> Self {
        Self {
            ansi: [
                rgb_color(0x11, 0x14, 0x18), // Black (Ink)
                rgb_color(0xc6, 0x28, 0x28), // Red
                rgb_color(0x2e, 0x7d, 0x32), // Green
                rgb_color(0xb2, 0x6a, 0x00), // Yellow
                rgb_color(0x15, 0x65, 0xc0), // Blue
                rgb_color(0x7b, 0x1f, 0xa2), // Magenta
                rgb_color(0x00, 0x83, 0x8f), // Cyan
                rgb_color(0xd8, 0xde, 0xe4), // White
                rgb_color(0x54, 0x6e, 0x7a), // Bright Black
                rgb_color(0xe5, 0x39, 0x35), // Bright Red
                rgb_color(0x43, 0xa0, 0x47), // Bright Green
                rgb_color(0xef, 0x6c, 0x00), // Bright Yellow
                rgb_color(0x1e, 0x88, 0xe5), // Bright Blue
                rgb_color(0x8e, 0x24, 0xaa), // Bright Magenta
                rgb_color(0x00, 0xac, 0xc1), // Bright Cyan
                rgb_color(0xff, 0xff, 0xff), // Bright White
            ],
            foreground: rgb_color(0x11, 0x14, 0x18),
            background: rgb_color(0xff, 0xff, 0xff),
            cursor: rgb_color(0x00, 0xac, 0xc1),
            selection_bg: Color::srgba_u8(0x00, 0xac, 0xc1, 78),
            search_match_bg: Color::srgba_u8(0xf5, 0xc2, 0x11, 140),
            search_active_bg: Color::srgba_u8(0xff, 0x78, 0x00, 204),
            revision: 1,
        }
    }

    /// Construct from raw `(r, g, b)` tuples (e.g. from `boxxy_themes::ParsedPaletteStatic`).
    #[must_use]
    pub fn from_rgb(
        ansi: [(u8, u8, u8); 16],
        fg: (u8, u8, u8),
        bg: (u8, u8, u8),
        cursor: (u8, u8, u8),
        selection_bg: Color,
        search_match_bg: Color,
        revision: u64,
    ) -> Self {
        Self {
            ansi: ansi.map(|(r, g, b)| rgb_color(r, g, b)),
            foreground: rgb_color(fg.0, fg.1, fg.2),
            background: rgb_color(bg.0, bg.1, bg.2),
            cursor: rgb_color(cursor.0, cursor.1, cursor.2),
            selection_bg,
            search_match_bg,
            search_active_bg: Color::srgba_u8(0xff, 0x78, 0x00, 196),
            revision,
        }
    }

    /// Resolves effective default background color, honoring `OSC 11` overrides.
    #[must_use]
    pub fn resolved_background(&self, osc_colors: Option<&Colors>) -> Color {
        osc_colors
            .and_then(|c| c.get(NamedColor::Background as usize))
            .map(ansi_rgb_to_color)
            .unwrap_or(self.background)
    }

    /// Resolves effective default foreground color, honoring `OSC 10` overrides.
    #[must_use]
    pub fn resolved_foreground(&self, osc_colors: Option<&Colors>) -> Color {
        osc_colors
            .and_then(|c| c.get(NamedColor::Foreground as usize))
            .map(ansi_rgb_to_color)
            .unwrap_or(self.foreground)
    }

    /// Resolves effective cursor color, honoring `OSC 12` overrides.
    #[must_use]
    pub fn resolved_cursor(&self, osc_colors: Option<&Colors>) -> Color {
        osc_colors
            .and_then(|c| c.get(NamedColor::Cursor as usize))
            .map(ansi_rgb_to_color)
            .unwrap_or(self.cursor)
    }

    /// Resolves a single ANSI [`AnsiColor`] into a Rune [`Color`].
    #[must_use]
    pub fn resolve_ansi(
        &self,
        color: AnsiColor,
        osc_colors: Option<&Colors>,
        is_fg: bool,
    ) -> Color {
        match color {
            AnsiColor::Spec(rgb) => ansi_rgb_to_color(rgb),
            AnsiColor::Indexed(idx) => self.resolve_indexed(idx, osc_colors),
            AnsiColor::Named(named) => match named {
                NamedColor::Foreground | NamedColor::BrightForeground => {
                    self.resolved_foreground(osc_colors)
                }
                NamedColor::DimForeground => dim_color(self.resolved_foreground(osc_colors), 0.66),
                NamedColor::Background => self.resolved_background(osc_colors),
                NamedColor::Cursor => self.resolved_cursor(osc_colors),
                NamedColor::DimBlack => dim_color(self.resolve_indexed(0, osc_colors), 0.66),
                NamedColor::DimRed => dim_color(self.resolve_indexed(1, osc_colors), 0.66),
                NamedColor::DimGreen => dim_color(self.resolve_indexed(2, osc_colors), 0.66),
                NamedColor::DimYellow => dim_color(self.resolve_indexed(3, osc_colors), 0.66),
                NamedColor::DimBlue => dim_color(self.resolve_indexed(4, osc_colors), 0.66),
                NamedColor::DimMagenta => dim_color(self.resolve_indexed(5, osc_colors), 0.66),
                NamedColor::DimCyan => dim_color(self.resolve_indexed(6, osc_colors), 0.66),
                NamedColor::DimWhite => dim_color(self.resolve_indexed(7, osc_colors), 0.66),
                other => {
                    let idx = other as usize;
                    if idx < 16 {
                        self.resolve_indexed(idx as u8, osc_colors)
                    } else if is_fg {
                        self.resolved_foreground(osc_colors)
                    } else {
                        self.resolved_background(osc_colors)
                    }
                }
            },
        }
    }

    /// Resolves an `Event::ColorRequest(index, ..)` color index into an 8-bit sRGB [`Rgb`]
    /// triple (`0..256` palette, `256` foreground, `257` background, `258` cursor).
    #[must_use]
    pub fn rgb_for_color_request(&self, index: usize, osc_colors: Option<&Colors>) -> Rgb {
        let color = if index == NamedColor::Foreground as usize {
            self.resolved_foreground(osc_colors)
        } else if index == NamedColor::Background as usize {
            self.resolved_background(osc_colors)
        } else if index == NamedColor::Cursor as usize {
            self.resolved_cursor(osc_colors)
        } else if index < 256 {
            self.resolve_indexed(index as u8, osc_colors)
        } else {
            self.resolved_foreground(osc_colors)
        };
        color_to_srgb_u8(color)
    }

    /// Writes the active 256-color ANSI palette (merging `OSC 4` dynamic color overrides)
    /// into `out` as sRGB `[r, g, b, 1.0]` floats for `GlobalsUbo::i_palette`.
    pub fn write_resolved_palette(&self, osc_colors: Option<&Colors>, out: &mut [[f32; 4]; 256]) {
        for (idx, slot) in out.iter_mut().enumerate() {
            let [r, g, b, _] = color_to_srgba(self.resolve_indexed(idx as u8, osc_colors));
            *slot = [r, g, b, 1.0];
        }
    }

    #[inline]
    fn resolve_indexed(&self, idx: u8, osc_colors: Option<&Colors>) -> Color {
        if let Some(rgb) = osc_colors.and_then(|c| c.get(idx as usize)) {
            return ansi_rgb_to_color(rgb);
        }
        if (idx as usize) < 16 {
            return self.ansi[idx as usize];
        }
        if idx < 232 {
            let n = idx - 16;
            let r = n / 36;
            let g = (n / 6) % 6;
            let b = n % 6;
            let to_u8 = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            rgb_color(to_u8(r), to_u8(g), to_u8(b))
        } else {
            let level = 8 + (idx - 232) * 10;
            rgb_color(level, level, level)
        }
    }
}

#[inline]
pub(crate) fn rgb_color(r: u8, g: u8, b: u8) -> Color {
    Color::srgb_u8(r, g, b)
}

#[inline]
fn linear_channel_to_srgb(x: f32) -> f32 {
    if !x.is_finite() || x <= 0.0 {
        0.0
    } else if x >= 1.0 {
        1.0
    } else if x <= 0.003_130_8 {
        12.92 * x
    } else {
        1.055 * x.powf(1.0 / 2.4) - 0.055
    }
}

/// Converts a linear Rune [`Color`] back to straight sRGB `[r, g, b, a]` in `0.0..=1.0`.
#[inline]
#[must_use]
pub fn color_to_srgba(c: Color) -> [f32; 4] {
    [
        linear_channel_to_srgb(c.r),
        linear_channel_to_srgb(c.g),
        linear_channel_to_srgb(c.b),
        c.a.clamp(0.0, 1.0),
    ]
}

/// Converts a linear Rune [`Color`] back to 8-bit sRGB [`Rgb`] (`0..=255`).
#[inline]
#[must_use]
pub fn color_to_srgb_u8(c: Color) -> Rgb {
    let [r, g, b, _] = color_to_srgba(c);
    Rgb {
        r: (r * 255.0).round() as u8,
        g: (g * 255.0).round() as u8,
        b: (b * 255.0).round() as u8,
    }
}

#[inline]
pub(crate) fn ansi_rgb_to_color(rgb: Rgb) -> Color {
    Color::srgb_u8(rgb.r, rgb.g, rgb.b)
}

#[inline]
fn dim_color(c: Color, factor: f32) -> Color {
    let f = factor.clamp(0.1, 1.0);
    Color {
        r: c.r * f,
        g: c.g * f,
        b: c.b * f,
        a: c.a,
    }
}

/// Resolves `(fg, bg, is_default_bg)` for a single terminal [`Cell`].
#[inline]
pub(crate) fn resolve_cell_colors(
    cell: &Cell,
    palette: &TerminalPalette,
    osc_colors: Option<&Colors>,
    dim_factor: f32,
    bold_is_bright: bool,
) -> (Color, Color, bool) {
    let fg_ansi = if bold_is_bright && cell.flags.contains(Flags::BOLD) {
        match cell.fg {
            AnsiColor::Named(NamedColor::Black) => AnsiColor::Named(NamedColor::BrightBlack),
            AnsiColor::Named(NamedColor::Red) => AnsiColor::Named(NamedColor::BrightRed),
            AnsiColor::Named(NamedColor::Green) => AnsiColor::Named(NamedColor::BrightGreen),
            AnsiColor::Named(NamedColor::Yellow) => AnsiColor::Named(NamedColor::BrightYellow),
            AnsiColor::Named(NamedColor::Blue) => AnsiColor::Named(NamedColor::BrightBlue),
            AnsiColor::Named(NamedColor::Magenta) => AnsiColor::Named(NamedColor::BrightMagenta),
            AnsiColor::Named(NamedColor::Cyan) => AnsiColor::Named(NamedColor::BrightCyan),
            AnsiColor::Named(NamedColor::White) => AnsiColor::Named(NamedColor::BrightWhite),
            AnsiColor::Indexed(i) if i < 8 => AnsiColor::Indexed(i + 8),
            other => other,
        }
    } else {
        cell.fg
    };

    let mut fg = palette.resolve_ansi(fg_ansi, osc_colors, true);
    let mut bg = palette.resolve_ansi(cell.bg, osc_colors, false);
    let mut is_default_bg = matches!(cell.bg, AnsiColor::Named(NamedColor::Background));

    if cell.flags.contains(Flags::DIM) {
        fg = dim_color(fg, dim_factor);
    }
    if cell.flags.contains(Flags::INVERSE) {
        std::mem::swap(&mut fg, &mut bg);
        is_default_bg = false;
    }
    if cell.flags.contains(Flags::HIDDEN) {
        fg = bg;
    }

    (fg, bg, is_default_bg)
}

/// Builds a native Rune [`CachedRow`] (`Rc<GridRow>`) in row-local coordinates.
///
/// Narrow printable ASCII cells populate `GridRow`'s primary 1-byte-per-column `line`
/// string (`byte_order(true)`) so styled `Span`s, analytic SDF `TextDecoration`s
/// (solid/double/dotted/dashed/wavy underlines & strikethrough), and OSC 8 `Link`s
/// map $1:1$ to column ranges. Wide CJK, Emoji ZWJ, Nerd Font PUA, and combining-mark
/// clusters attach via pinned `GridRow::cell`, while Box Drawing, Block Elements, and
/// Powerline symbols attach via procedural `GridRow::shape` + `GridRow::reading_line`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_cached_row(
    row_cells: &[Cell],
    palette: &TerminalPalette,
    osc_colors: Option<&Colors>,
    text_style: TextStyle,
    char_width: f32,
    char_height: f32,
    dim_factor: f32,
    bold_is_bright: bool,
    embed_fills_in_grid: bool,
) -> CachedRow {
    let cols = row_cells.len().min(u16::MAX as usize);
    let default_fg = palette.resolved_foreground(osc_colors);
    let pinned_base_style = text_style.tracking(0.0);

    let mut bg_spans: Vec<(u16, u16, Color)> = Vec::new();
    let mut decorations: Vec<TextDecoration> = Vec::new();
    let mut links: Vec<(Range<usize>, String)> = Vec::new();
    let mut spans: Vec<Span> = Vec::new();
    let mut pinned_cells: Vec<(u16, u16, String, TextStyle, Color)> = Vec::new();
    let mut row_shape = Shape::new();

    let mut line = String::with_capacity(cols);
    let mut reading = String::new();
    let mut has_procedural = false;
    let mut min_line_len = 0usize;

    // Coalescing accumulators.
    let mut bg_run: Option<(usize, usize, Color)> = None;
    let mut ul_run: Option<(usize, usize, Flags, Color)> = None;
    let mut strike_run: Option<(usize, usize, Color)> = None;
    let mut link_run: Option<(usize, usize, String)> = None;
    // `(start_col, last_non_space_end_col, fg, bold, italic)`
    let mut active_span: Option<(usize, usize, Color, bool, bool)> = None;

    for (col, cell) in row_cells.iter().take(cols).enumerate() {
        let (fg, bg, is_default_bg) =
            resolve_cell_colors(cell, palette, osc_colors, dim_factor, bold_is_bright);
        let is_kitty_placeholder = cell.c == KITTY_UNICODE_PLACEHOLDER;
        let is_hidden = cell.flags.contains(Flags::HIDDEN);

        // 1. Coalesce non-default cell backgrounds.
        if !is_default_bg {
            match bg_run {
                Some((start, end, prev_bg)) if end == col && prev_bg == bg => {
                    bg_run = Some((start, col + 1, prev_bg));
                }
                Some((start, end, prev_bg)) => {
                    bg_spans.push((start as u16, end as u16, prev_bg));
                    bg_run = Some((col, col + 1, bg));
                }
                None => {
                    bg_run = Some((col, col + 1, bg));
                }
            }
        } else if let Some((start, end, prev_bg)) = bg_run.take() {
            bg_spans.push((start as u16, end as u16, prev_bg));
        }

        // 2. Coalesce SGR underlines (ignoring Kitty U=1 virtual placeholder metadata).
        let ul_flags = if is_kitty_placeholder || is_hidden {
            Flags::empty()
        } else {
            cell.flags & Flags::ALL_UNDERLINES
        };
        if !ul_flags.is_empty() {
            let ul_color = cell
                .underline_color()
                .map(|uc| {
                    let resolved = palette.resolve_ansi(uc, osc_colors, true);
                    if cell.flags.contains(Flags::DIM) {
                        dim_color(resolved, dim_factor)
                    } else {
                        resolved
                    }
                })
                .unwrap_or(fg);
            match ul_run {
                Some((start, end, prev_flags, prev_col))
                    if end == col && prev_flags == ul_flags && prev_col == ul_color =>
                {
                    ul_run = Some((start, col + 1, prev_flags, prev_col));
                }
                Some((start, end, prev_flags, prev_col)) => {
                    min_line_len = min_line_len.max(end);
                    decorations.push(make_underline_decoration(start..end, prev_flags, prev_col));
                    ul_run = Some((col, col + 1, ul_flags, ul_color));
                }
                None => {
                    ul_run = Some((col, col + 1, ul_flags, ul_color));
                }
            }
        } else if let Some((start, end, prev_flags, prev_col)) = ul_run.take() {
            min_line_len = min_line_len.max(end);
            decorations.push(make_underline_decoration(start..end, prev_flags, prev_col));
        }

        // 3. Coalesce SGR 9 strikethrough spans.
        if cell.flags.contains(Flags::STRIKEOUT) && !is_kitty_placeholder && !is_hidden {
            match strike_run {
                Some((start, end, prev_col)) if end == col && prev_col == fg => {
                    strike_run = Some((start, col + 1, prev_col));
                }
                Some((start, end, prev_col)) => {
                    min_line_len = min_line_len.max(end);
                    decorations.push(TextDecoration::strikethrough(start..end).color(prev_col));
                    strike_run = Some((col, col + 1, fg));
                }
                None => {
                    strike_run = Some((col, col + 1, fg));
                }
            }
        } else if let Some((start, end, prev_col)) = strike_run.take() {
            min_line_len = min_line_len.max(end);
            decorations.push(TextDecoration::strikethrough(start..end).color(prev_col));
        }

        // 4. Coalesce OSC 8 hyperlinks.
        let link_uri = if is_kitty_placeholder {
            None
        } else {
            cell.hyperlink().map(|h| h.uri().to_string())
        };
        if let Some(uri) = link_uri {
            match link_run {
                Some((start, end, ref prev_uri)) if end == col && *prev_uri == uri => {
                    link_run = Some((start, col + 1, uri));
                }
                Some((start, end, prev_uri)) => {
                    min_line_len = min_line_len.max(end);
                    links.push((start..end, prev_uri));
                    link_run = Some((col, col + 1, uri));
                }
                None => {
                    link_run = Some((col, col + 1, uri));
                }
            }
        } else if let Some((start, end, prev_uri)) = link_run.take() {
            min_line_len = min_line_len.max(end);
            links.push((start..end, prev_uri));
        }

        // 5. Emit cell content (maintaining strict 1 ASCII byte per column in `line`).
        if cell
            .flags
            .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
        {
            line.push(' ');
            if has_procedural {
                reading.push(' ');
            }
            continue;
        }

        let raw_ch = if cell.c == '\0' || is_kitty_placeholder {
            ' '
        } else {
            cell.c
        };
        let ch = if raw_ch < ' ' || raw_ch == '\x7f' {
            ' '
        } else {
            raw_ch
        };

        if is_procedural_cell_char(ch) {
            line.push(' ');
            if !has_procedural {
                reading.push_str(&line[..col]);
                has_procedural = true;
            }
            reading.push(if is_hidden { ' ' } else { ch });
            if !is_hidden {
                let (next_shape, _) = try_append_cell_shape(
                    row_shape,
                    ch,
                    col as f32 * char_width,
                    0.0,
                    char_width,
                    char_height,
                    fg,
                );
                row_shape = next_shape;
            }
            continue;
        }

        let is_wide = cell.flags.contains(Flags::WIDE_CHAR);
        let zw_slice = if is_kitty_placeholder {
            None
        } else {
            cell.zerowidth().filter(|zw| !zw.is_empty())
        };
        let bold = cell.flags.contains(Flags::BOLD);
        let italic = cell.flags.contains(Flags::ITALIC);

        if is_wide || !ch.is_ascii() || zw_slice.is_some() {
            line.push(' ');
            if has_procedural {
                reading.push(' ');
            }
            if !is_hidden && !(ch == ' ' && zw_slice.is_none()) {
                let mut cluster = String::with_capacity(8);
                cluster.push(ch);
                if let Some(zw) = zw_slice {
                    for &z in zw {
                        cluster.push(z);
                    }
                }
                let mut cstyle = pinned_base_style;
                if bold {
                    cstyle.weight = 700.0;
                }
                if italic {
                    cstyle.italic = true;
                }
                let cell_span = if is_wide { 2 } else { 1 };
                pinned_cells.push((col as u16, cell_span, cluster, cstyle, fg));
            }
            continue;
        }

        // Narrow single-byte ASCII cell.
        if is_hidden || ch == ' ' {
            line.push(' ');
            if has_procedural {
                reading.push(' ');
            }
            continue;
        }

        line.push(ch);
        if has_procedural {
            reading.push(ch);
        }
        min_line_len = min_line_len.max(col + 1);

        if fg != default_fg || bold || italic {
            match active_span {
                Some((s_start, _s_end, s_fg, s_bold, s_italic))
                    if s_fg == fg && s_bold == bold && s_italic == italic =>
                {
                    active_span = Some((s_start, col + 1, s_fg, s_bold, s_italic));
                }
                Some((s_start, s_end, s_fg, s_bold, s_italic)) => {
                    spans.push(make_span(s_start, s_end, s_fg, s_bold, s_italic));
                    active_span = Some((col, col + 1, fg, bold, italic));
                }
                None => {
                    active_span = Some((col, col + 1, fg, bold, italic));
                }
            }
        } else if let Some((s_start, s_end, s_fg, s_bold, s_italic)) = active_span.take() {
            spans.push(make_span(s_start, s_end, s_fg, s_bold, s_italic));
        }
    }

    // Flush trailing runs.
    if let Some((start, end, prev_bg)) = bg_run {
        bg_spans.push((start as u16, end as u16, prev_bg));
    }
    if let Some((start, end, prev_flags, prev_col)) = ul_run {
        min_line_len = min_line_len.max(end);
        decorations.push(make_underline_decoration(start..end, prev_flags, prev_col));
    }
    if let Some((start, end, prev_col)) = strike_run {
        min_line_len = min_line_len.max(end);
        decorations.push(TextDecoration::strikethrough(start..end).color(prev_col));
    }
    if let Some((start, end, prev_uri)) = link_run {
        min_line_len = min_line_len.max(end);
        links.push((start..end, prev_uri));
    }
    if let Some((s_start, s_end, s_fg, s_bold, s_italic)) = active_span {
        spans.push(make_span(s_start, s_end, s_fg, s_bold, s_italic));
    }

    line.truncate(min_line_len.min(line.len()));

    let mut grid_row = GridRow::new(line, spans, text_style)
        .color(default_fg)
        .byte_order(true);

    if embed_fills_in_grid {
        for &(s_col, e_col, bg_col) in &bg_spans {
            grid_row = grid_row.fill(s_col, e_col, bg_col);
        }
    }
    if !decorations.is_empty() {
        grid_row = grid_row.text_decorations(decorations);
    }
    for (range, uri) in links {
        grid_row = grid_row.link(Link::new(range, uri.clone()).href(uri));
    }
    for (p_col, p_width, p_text, p_style, p_fg) in pinned_cells {
        grid_row = grid_row.cell(p_col, p_width, p_text, p_style, p_fg);
    }
    if !row_shape.is_empty() {
        grid_row = grid_row.shape(row_shape);
    }
    if has_procedural {
        let trimmed = reading.trim_end_matches(' ');
        if !trimmed.is_empty() {
            grid_row = grid_row.reading_line(trimmed.to_string());
        }
    }

    let is_wrapline = row_cells
        .last()
        .is_some_and(|c| c.flags.contains(Flags::WRAPLINE));
    let has_leading_spacer = row_cells
        .last()
        .is_some_and(|c| c.flags.contains(Flags::LEADING_WIDE_CHAR_SPACER));
    if is_wrapline {
        grid_row = grid_row.wraps(true);
    }
    if has_leading_spacer {
        grid_row = grid_row.wrap_spacer();
    }

    CachedRow {
        grid_row: Rc::new(grid_row),
        bg_spans: if embed_fills_in_grid {
            Vec::new()
        } else {
            bg_spans
        },
    }
}

#[inline]
fn make_span(start: usize, end: usize, fg: Color, bold: bool, italic: bool) -> Span {
    let mut sp = Span::new(start, end).color(fg);
    if bold {
        sp = sp.weight(700.0);
    }
    if italic {
        sp = sp.italic();
    }
    sp
}

#[inline]
fn make_underline_decoration(range: Range<usize>, flags: Flags, color: Color) -> TextDecoration {
    let base = TextDecoration::underline(range).color(color);
    if flags.contains(Flags::UNDERCURL) {
        base.wavy()
    } else if flags.contains(Flags::DOUBLE_UNDERLINE) {
        base.double()
    } else if flags.contains(Flags::DOTTED_UNDERLINE) {
        base.dotted()
    } else if flags.contains(Flags::DASHED_UNDERLINE) {
        base.dashed()
    } else {
        base.solid()
    }
}

/// Appends 5% white 1-device-pixel cell-grid debug lines (`Settings::show_vte_grid`).
#[allow(clippy::too_many_arguments)]
pub(crate) fn append_vte_debug_grid(
    mut shape: Shape,
    columns: usize,
    screen_lines: usize,
    pad: f32,
    char_width: f32,
    char_height: f32,
    scale: f32,
) -> Shape {
    if columns == 0 || screen_lines == 0 || char_width <= 0.0 || char_height <= 0.0 {
        return shape;
    }
    let line_col = Color::WHITE.alpha(0.05);
    let px = (1.0 / scale.max(0.5)).max(0.5);
    let grid_w = columns as f32 * char_width;
    let grid_h = screen_lines as f32 * char_height;

    for c in 0..=columns {
        let x = super::metrics::snap_grid(pad + c as f32 * char_width, scale);
        shape = shape.rect([x, pad, px, grid_h], line_col);
    }
    for r in 0..=screen_lines {
        let y = super::metrics::snap_grid(pad + r as f32 * char_height, scale);
        shape = shape.rect([pad, y, grid_w, px], line_col);
    }
    shape
}

/// Appends hover-only OSC 8 / regex match underline in snapped grid coordinates.
#[allow(clippy::too_many_arguments)]
pub(crate) fn append_hover_underline(
    shape: Shape,
    row: usize,
    start_col: usize,
    end_col: usize,
    color: Color,
    pad: f32,
    char_width: f32,
    char_height: f32,
    baseline: f32,
    scale: f32,
) -> Shape {
    if end_col <= start_col {
        return shape;
    }
    let thickness = (char_height * 0.075).clamp(1.0, 2.0);
    let ul_y =
        pad + row as f32 * char_height + (baseline + thickness * 1.4).min(char_height - thickness);
    let rect = snap_box_edges(
        pad + start_col as f32 * char_width,
        ul_y,
        pad + end_col as f32 * char_width,
        ul_y + thickness,
        scale,
    );
    shape.rect(rect, color)
}

/// Collects SIMD literal search matches `(row, start_col, end_col)` in the visible viewport.
#[must_use]
pub fn collect_viewport_search_matches(
    state: &RenderState,
    query: &str,
    case_insensitive: bool,
) -> Vec<(usize, usize, usize)> {
    if query.is_empty() || state.columns == 0 || state.screen_lines == 0 {
        return Vec::new();
    }
    // Avoid 1-char passive noise on alternate screens (e.g. top/btop).
    if state.is_alt_screen && query.chars().count() < 2 {
        return Vec::new();
    }

    let needle_owned = if case_insensitive {
        query.to_lowercase()
    } else {
        query.to_string()
    };
    let finder = memchr::memmem::Finder::new(needle_owned.as_bytes());

    let mut matches = Vec::new();
    let mut line_buf = String::with_capacity(state.columns);
    let mut byte_to_col = Vec::with_capacity(state.columns + 1);

    for row in 0..state.screen_lines {
        if matches.len() >= MAX_VIEWPORT_SEARCH_SPANS {
            break;
        }
        let start_idx = row * state.columns;
        let end_idx = start_idx + state.columns;
        if end_idx > state.cells.len() {
            break;
        }
        let row_cells = &state.cells[start_idx..end_idx];

        line_buf.clear();
        byte_to_col.clear();
        for (col, cell) in row_cells.iter().enumerate() {
            if cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                continue;
            }
            let ch = if cell.c == '\0' { ' ' } else { cell.c };
            if case_insensitive {
                for lc in ch.to_lowercase() {
                    let s = line_buf.len();
                    line_buf.push(lc);
                    byte_to_col.resize(line_buf.len(), col);
                    if line_buf.len() == s {
                        byte_to_col.push(col);
                    }
                }
            } else {
                line_buf.push(ch);
                byte_to_col.resize(line_buf.len(), col);
            }
        }
        byte_to_col.push(state.columns);

        let haystack = line_buf.as_bytes();
        let mut offset = 0usize;
        while offset < haystack.len() && matches.len() < MAX_VIEWPORT_SEARCH_SPANS {
            let Some(rel) = finder.find(&haystack[offset..]) else {
                break;
            };
            let m_start = offset + rel;
            let m_end = m_start + needle_owned.len();
            let start_col = byte_to_col.get(m_start).copied().unwrap_or(0);
            let last_col = byte_to_col
                .get(m_end.saturating_sub(1))
                .copied()
                .unwrap_or(start_col);
            let end_col = if row_cells
                .get(last_col)
                .is_some_and(|c| c.flags.contains(Flags::WIDE_CHAR))
            {
                (last_col + 2).min(state.columns)
            } else {
                (last_col + 1).min(state.columns)
            };
            matches.push((row, start_col, end_col));
            offset = m_end.max(m_start + 1);
        }
    }

    matches
}

/// Resolves the logical visible caret `(col, row)` for `El::grid_caret` (AT-SPI2 / Orca & IME),
/// independent of blink phase so screen-reader and IME candidate anchors never flicker.
#[must_use]
pub(crate) fn resolve_visible_caret_cell(
    state: &RenderState,
    default_shape: CursorShape,
) -> Option<(u16, u16)> {
    if state.columns == 0 || state.screen_lines == 0 {
        return None;
    }
    let vi_active = state.mode.contains(TermMode::VI);
    if !vi_active && (!state.mode.contains(TermMode::SHOW_CURSOR) || state.display_offset > 0) {
        return None;
    }
    let shape_kind = if vi_active {
        CursorShape::Block
    } else if let Some(cs) = state.cursor_style {
        cs.shape
    } else {
        default_shape
    };
    if matches!(shape_kind, CursorShape::Hidden) {
        return None;
    }
    let (row, col) = if vi_active {
        (
            state.vi_cursor_point.line.0 + state.display_offset,
            state.vi_cursor_point.column.0,
        )
    } else {
        (state.cursor_point.line.0, state.cursor_point.column.0)
    };
    if row < 0 || row >= state.screen_lines as i32 || col >= state.columns {
        return None;
    }
    Some((
        col.min(u16::MAX as usize) as u16,
        (row as usize).min(u16::MAX as usize) as u16,
    ))
}

/// Optional reverse-video glyph painted on top of a solid block cursor for legibility.
#[derive(Clone, Debug)]
pub(crate) struct BlockCursorGlyph {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub text: String,
    pub fg: Color,
    pub bold: bool,
    pub italic: bool,
}

/// Builds the cursor vector `Shape` and optional reverse-video glyph under a solid block cursor.
#[allow(clippy::too_many_arguments)]
pub(crate) fn build_cursor_overlay(
    state: &RenderState,
    palette: &TerminalPalette,
    default_shape: CursorShape,
    default_blinking: bool,
    focused: bool,
    blink_visible: bool,
    pad: f32,
    char_width: f32,
    char_height: f32,
    scale: f32,
) -> (Shape, Option<BlockCursorGlyph>) {
    if state.columns == 0 || state.screen_lines == 0 {
        return (Shape::new(), None);
    }

    let vi_active = state.mode.contains(TermMode::VI);
    if !vi_active && (!state.mode.contains(TermMode::SHOW_CURSOR) || state.display_offset > 0) {
        return (Shape::new(), None);
    }

    // Determine effective cursor shape & blink state.
    let (shape_kind, should_blink) = if vi_active {
        (CursorShape::Block, false)
    } else if let Some(cs) = state.cursor_style {
        (cs.shape, cs.blinking)
    } else {
        (default_shape, default_blinking)
    };

    if matches!(shape_kind, CursorShape::Hidden) {
        return (Shape::new(), None);
    }
    if focused && should_blink && !blink_visible {
        return (Shape::new(), None);
    }

    let cursor_pt = if vi_active {
        let row = state.vi_cursor_point.line.0 + state.display_offset;
        if row < 0 || row >= state.screen_lines as i32 {
            return (Shape::new(), None);
        }
        Point::new(Line(row), state.vi_cursor_point.column)
    } else {
        state.cursor_point
    };

    let row = cursor_pt.line.0;
    let col = cursor_pt.column.0;
    if row < 0 || row >= state.screen_lines as i32 || col >= state.columns {
        return (Shape::new(), None);
    }

    let cell_idx = (row as usize) * state.columns + col;
    let cell = state.cells.get(cell_idx);
    let cell_cols = if cell.is_some_and(|c| c.flags.contains(Flags::WIDE_CHAR)) {
        2usize
    } else {
        1usize
    };

    let [x, y, w, h] = snap_box_edges(
        pad + col as f32 * char_width,
        pad + row as f32 * char_height,
        pad + (col + cell_cols) as f32 * char_width,
        pad + (row as usize + 1) as f32 * char_height,
        scale,
    );

    let osc_colors = state.custom_colors.as_deref();
    let cursor_color = palette.resolved_cursor(osc_colors);
    let bg_color = palette.resolved_background(osc_colors);

    let effective_shape = if !focused && matches!(shape_kind, CursorShape::Block) {
        CursorShape::HollowBlock
    } else {
        shape_kind
    };

    let mut shape = Shape::new();
    let mut glyph_overlay = None;

    match effective_shape {
        CursorShape::Block => {
            shape = shape.rect([x, y, w, h], cursor_color);
            if let Some(c) = cell
                && c.c != '\0'
                && c.c != ' '
                && c.c != KITTY_UNICODE_PLACEHOLDER
                && !c
                    .flags
                    .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                if is_procedural_cell_char(c.c) {
                    let (next_shape, _) = try_append_cell_shape(shape, c.c, x, y, w, h, bg_color);
                    shape = next_shape;
                } else {
                    let mut s = String::new();
                    s.push(c.c);
                    if let Some(zw) = c.zerowidth() {
                        for &z in zw {
                            s.push(z);
                        }
                    }
                    glyph_overlay = Some(BlockCursorGlyph {
                        x,
                        y,
                        width: w,
                        height: h,
                        text: s,
                        fg: bg_color,
                        bold: c.flags.contains(Flags::BOLD),
                        italic: c.flags.contains(Flags::ITALIC),
                    });
                }
            }
        }
        CursorShape::HollowBlock => {
            let stroke = 1.5_f32;
            shape = shape
                .rect([x, y, w, stroke], cursor_color)
                .rect([x, y + h - stroke, w, stroke], cursor_color)
                .rect([x, y, stroke, h], cursor_color)
                .rect([x + w - stroke, y, stroke, h], cursor_color);
        }
        CursorShape::Beam => {
            let beam_w = (char_width * 0.18).clamp(1.5, 3.0);
            shape = shape.rect([x, y, beam_w, h], cursor_color);
        }
        CursorShape::Underline => {
            let ul_h = (char_height * 0.12).clamp(1.5, 3.0);
            shape = shape.rect([x, y + h - ul_h, w, ul_h], cursor_color);
        }
        CursorShape::Hidden => {}
    }

    (shape, glyph_overlay)
}

/// Appends selection range highlight rectangles onto `shape` using `snap_box_edges`.
#[allow(clippy::too_many_arguments)]
pub(crate) fn append_selection_rects(
    mut shape: Shape,
    state: &RenderState,
    selection_bg: Color,
    pad: f32,
    char_width: f32,
    char_height: f32,
    scale: f32,
) -> Shape {
    let Some(range) = state.selection_range else {
        return shape;
    };
    if state.columns == 0 || state.screen_lines == 0 {
        return shape;
    }

    let offset = state.display_offset;
    for row in 0..state.screen_lines {
        let grid_line = Line(row as i32 - offset);
        let row_start = row * state.columns;
        if row_start + state.columns > state.cells.len() {
            break;
        }
        let mut run_start: Option<usize> = None;

        for col in 0..state.columns {
            let indexed = crate::engine::grid::Indexed {
                point: Point::new(grid_line, Column(col)),
                cell: &state.cells[row_start + col],
            };
            let selected = range.contains_cell(
                &indexed,
                Point::new(Line(0), Column(0)),
                crate::engine::ansi::CursorShape::Block,
            );
            if selected {
                if run_start.is_none() {
                    run_start = Some(col);
                }
            } else if let Some(s) = run_start.take() {
                let rect = snap_box_edges(
                    pad + s as f32 * char_width,
                    pad + row as f32 * char_height,
                    pad + col as f32 * char_width,
                    pad + (row + 1) as f32 * char_height,
                    scale,
                );
                shape = shape.rect(rect, selection_bg);
            }
        }
        if let Some(s) = run_start {
            let rect = snap_box_edges(
                pad + s as f32 * char_width,
                pad + row as f32 * char_height,
                pad + state.columns as f32 * char_width,
                pad + (row + 1) as f32 * char_height,
                scale,
            );
            shape = shape.rect(rect, selection_bg);
        }
    }

    shape
}
