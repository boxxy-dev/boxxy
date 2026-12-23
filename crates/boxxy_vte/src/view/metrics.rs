//! Exact monospace font metrics for `TerminalView` powered by `rune::text`.
//!
//! Invalidates automatically on font family, point size, zoom, cell-scale,
//! fractional display DPI scale, `rune::text::font_epoch()`, or async system-font
//! `rune::text::metrics_stamp()` transitions so multi-cell runs stay aligned
//! with cell backgrounds, underlines, Powerline caps, and cursor overlays across
//! `1.0×`–`2.0×` Wayland fractional scales.

use rune::{Family, TextStyle};

/// Returns `true` when `name` refers to the platform's default monospace font
/// rather than a specific named typeface.
#[inline]
#[must_use]
pub fn is_generic_monospace_family(name: &str) -> bool {
    let t = name.trim().trim_matches(['"', '\'']).trim();
    t.is_empty()
        || t.eq_ignore_ascii_case("monospace")
        || t.eq_ignore_ascii_case("ui-monospace")
        || t.eq_ignore_ascii_case("system-ui-monospace")
        || t.eq_ignore_ascii_case("system monospace")
}

/// Strips legacy GTK / Pango trailing point-size tokens from a font family string
/// (e.g. `"FantasqueSansM Nerd Font Mono 14"` → `"FantasqueSansM Nerd Font Mono"`,
/// `"Monospace 12"` → `"Monospace"`, `"Hack 11.5pt"` → `"Hack"`) while preserving
/// legitimate family version suffixes such as `"Noto Sans Symbols 2"` or `"Exo 2"`
/// and leading numeric names like `"3270 Nerd Font"`.
#[must_use]
pub fn sanitize_font_family_name(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    if trimmed.contains(',') {
        let parts: Vec<String> = trimmed
            .split(',')
            .map(sanitize_single_family_token)
            .filter(|s| !s.is_empty())
            .collect();
        return parts.join(", ");
    }
    sanitize_single_family_token(trimmed)
}

fn sanitize_single_family_token(token: &str) -> String {
    let unquoted = token.trim().trim_matches(['"', '\'']).trim();
    if unquoted.is_empty() {
        return String::new();
    }

    if let Some((prefix, last)) = unquoted.rsplit_once(char::is_whitespace) {
        let prefix = prefix.trim_end();
        if !prefix.is_empty()
            && prefix.chars().any(char::is_alphabetic)
            && is_legacy_pango_size_token(last)
        {
            return prefix.to_string();
        }
    }

    unquoted.to_string()
}

fn is_legacy_pango_size_token(tok: &str) -> bool {
    let lower = tok.to_ascii_lowercase();
    if let Some(num_str) = lower
        .strip_suffix("pt")
        .or_else(|| lower.strip_suffix("px"))
    {
        return parse_positive_size_number(num_str).is_some_and(|v| (1.0..=200.0).contains(&v));
    }
    // Bare trailing numbers in Pango FontDescription strings are point sizes (e.g. 6..=144).
    // Small numbers (< 5.0) like "2" or "3" in "Noto Sans Symbols 2" or "Source Sans 3" are
    // family version numbers and must be preserved.
    parse_positive_size_number(&lower).is_some_and(|v| (5.0..=144.0).contains(&v))
}

fn parse_positive_size_number(s: &str) -> Option<f32> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit() || b == b'.') {
        return None;
    }
    let val: f32 = s.parse().ok()?;
    val.is_finite().then_some(val)
}

/// Logical pixels per typographic point: 96 DPI as in GTK, except on macOS, where a point is a
/// logical pixel.
pub const PX_PER_PT: f32 = if cfg!(target_os = "macos") {
    1.0
} else {
    96.0 / 72.0
};

/// Font configuration for a terminal pane.
#[derive(Clone, Debug, PartialEq)]
pub struct TerminalFontConfig {
    /// CSS/system font family name (empty or `"monospace"` uses Rune's `Family::SystemMono`).
    pub family: String,
    /// Base point size (e.g. `13.0`).
    pub size_pt: f32,
    /// Interactive zoom factor (`1.0` = 100%, clamped to `0.5..=4.0`).
    pub zoom: f32,
    /// Part of the window's zoom terminal text must not follow (`1.0` when there is none).
    pub interface_zoom: f32,
    /// Horizontal cell advance multiplier (`1.0` default).
    pub cell_width_scale: f32,
    /// Vertical line-height multiplier (`1.0` default).
    pub cell_height_scale: f32,
}

impl Default for TerminalFontConfig {
    fn default() -> Self {
        Self {
            family: String::new(),
            size_pt: 13.0,
            zoom: 1.0,
            interface_zoom: 1.0,
            cell_width_scale: 1.0,
            cell_height_scale: 1.0,
        }
    }
}

impl TerminalFontConfig {
    /// Effective font size in logical pixels (`size_pt * zoom * PX_PER_PT / interface_zoom`,
    /// with `size_pt * zoom` clamped to `6.0..=96.0` points).
    #[must_use]
    pub fn effective_size(&self) -> f32 {
        let size_pt = (self.size_pt * self.zoom.clamp(0.5, 4.0)).clamp(6.0, 96.0);
        size_pt * PX_PER_PT / self.interface_zoom.max(0.1)
    }

    /// Resolves the Rune [`Family`] for this terminal font.
    ///
    /// Empty, `"monospace"`, `"Monospace"`, `"Monospace 12"`, and `"ui-monospace"`
    /// resolve to [`Family::SystemMono`]. Named user typefaces strip legacy Pango
    /// trailing size tokens and append `, ui-monospace` so missing or unloaded custom
    /// fonts fall back to system monospace rather than proportional `Inter`.
    #[must_use]
    pub fn resolved_family(&self) -> Family {
        let sanitized = sanitize_font_family_name(&self.family);
        if is_generic_monospace_family(&sanitized) {
            return Family::SystemMono;
        }

        if sanitized.contains(',') {
            let mut has_ui_mono = false;
            let mut formatted: Vec<String> = Vec::new();
            for item in sanitized.split(',') {
                let part = item.trim();
                if part.is_empty() {
                    continue;
                }
                if is_generic_monospace_family(part) {
                    if !has_ui_mono {
                        formatted.push("ui-monospace".to_string());
                        has_ui_mono = true;
                    }
                } else {
                    formatted.push(quote_css_family(part));
                }
            }
            if formatted.is_empty() || (formatted.len() == 1 && has_ui_mono) {
                return Family::SystemMono;
            }
            if !has_ui_mono {
                formatted.push("ui-monospace".to_string());
            }
            Family::intern(&formatted.join(", "))
        } else {
            let css_list = format!("{}, ui-monospace", quote_css_family(&sanitized));
            Family::intern(&css_list)
        }
    }

    /// Base regular [`TextStyle`] (before cell line height and `cell_width_scale` tracking).
    #[must_use]
    pub fn base_text_style(&self) -> TextStyle {
        TextStyle::new(self.effective_size(), 400.0).family(self.resolved_family())
    }
}

fn quote_css_family(name: &str) -> String {
    let clean = name
        .trim()
        .trim_matches(['"', '\''])
        .replace('\\', "\\\\")
        .replace('"', "\\\"");
    format!("\"{clean}\"")
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct MetricsCacheKey {
    family: String,
    size_bits: u32,
    zoom_bits: u32,
    interface_zoom_bits: u32,
    cell_w_scale_bits: u32,
    cell_h_scale_bits: u32,
    scale_bits: u32,
    font_epoch: u64,
    metrics_stamp: (u64, u64),
}

impl MetricsCacheKey {
    fn from_config(
        cfg: &TerminalFontConfig,
        scale: f32,
        font_epoch: u64,
        metrics_stamp: (u64, u64),
    ) -> Self {
        Self {
            family: cfg.family.clone(),
            size_bits: cfg.size_pt.to_bits(),
            zoom_bits: cfg.zoom.to_bits(),
            interface_zoom_bits: cfg.interface_zoom.to_bits(),
            cell_w_scale_bits: cfg.cell_width_scale.to_bits(),
            cell_h_scale_bits: cfg.cell_height_scale.to_bits(),
            scale_bits: scale.to_bits(),
            font_epoch,
            metrics_stamp,
        }
    }
}

/// Cached logical cell metrics derived from `rune::text` shaping.
#[derive(Clone, Debug)]
pub struct TerminalFontMetrics {
    cache_key: Option<MetricsCacheKey>,
    /// Unscaled natural glyph advance width in points (`cell_width_scale == 1.0`).
    pub raw_char_width: f32,
    /// Logical width of one terminal cell in points (`raw_char_width * cell_width_scale`).
    pub char_width: f32,
    /// Logical height of one terminal cell (line stride) in points.
    pub char_height: f32,
    /// Alphabetic baseline offset from the top of the cell in points.
    pub baseline: f32,
    /// Extra letter-spacing (`char_width - raw_char_width`) applied on `text_style` when
    /// `cell_width_scale != 1.0` so multi-character runs never drift from cell columns.
    pub tracking: f32,
    /// Vertical half-leading offset centering natural glyph height inside `char_height`.
    pub glyph_offset_y: f32,
    /// Font size in logical pixels ([`TerminalFontConfig::effective_size`]).
    pub font_size: f32,
    /// Display scale factor used when computing these metrics.
    pub display_scale: f32,
    /// Resolved `TextStyle` with `line_height == char_height` and `tracking`.
    pub text_style: TextStyle,
    /// Monotonic revision bumped whenever computed metrics change.
    pub revision: u64,
}

impl Default for TerminalFontMetrics {
    fn default() -> Self {
        let cfg = TerminalFontConfig::default();
        let mut m = Self {
            cache_key: None,
            raw_char_width: 8.0,
            char_width: 8.0,
            char_height: 17.0,
            baseline: 13.0,
            tracking: 0.0,
            glyph_offset_y: 0.0,
            font_size: cfg.effective_size(),
            display_scale: 1.0,
            text_style: cfg.base_text_style().lh(17.0),
            revision: 0,
        };
        m.ensure_updated(&cfg, 1.0);
        m
    }
}

impl TerminalFontMetrics {
    /// Recomputes metrics when `cfg`, fractional `scale`, `rune::text::font_epoch()`, or
    /// settled `rune::text::metrics_stamp()` changed (or while an async system font load is
    /// still pending). Returns `true` when computed cell metrics changed.
    pub fn ensure_updated(&mut self, cfg: &TerminalFontConfig, scale: f32) -> bool {
        let scale = if scale.is_finite() && scale > 0.0 {
            scale
        } else {
            1.0
        };

        // Evaluate `metrics_stamp()` before `font_epoch()` so cold global font initialization
        // (`0 -> 1`) pairs the stamp with its post-init epoch. When `metrics_stamp()` is `None`,
        // an async system font load is in flight and we must not lock in fallback metrics.
        let pre_stamp = rune::text::metrics_stamp();
        let pre_epoch = rune::text::font_epoch();
        if let Some(stamp) = pre_stamp {
            let probe = MetricsCacheKey::from_config(cfg, scale, pre_epoch, stamp);
            if self.cache_key.as_ref() == Some(&probe) {
                return false;
            }
        }

        let base_style = cfg.base_text_style();
        let font_size = cfg.effective_size();

        // Measure a 16-column sample so sub-pixel monospace advances average cleanly
        // without accumulating drift across 80–200 column rows.
        const SAMPLE: &str = "MMMMMMMMMMMMMMMM";
        let (measured_w, measured_h) = rune::text::measure(SAMPLE, &[], base_style, None);
        let raw_char_w = if measured_w.is_finite() && measured_w > 0.0 {
            measured_w / (SAMPLE.len() as f32)
        } else {
            font_size * 0.6
        };

        let line_metrics = rune::text::measure_line_metrics("Mg", base_style, None);
        let (raw_line_h, raw_baseline) = if let Some(first) = line_metrics.first() {
            let lh = if first.line_height.is_finite() && first.line_height > 0.0 {
                first.line_height
            } else {
                measured_h.max(font_size * 1.25)
            };
            let bl = if first.baseline.is_finite() && first.baseline > 0.0 {
                first.baseline
            } else {
                lh * 0.78
            };
            (lh, bl)
        } else {
            let lh = if measured_h.is_finite() && measured_h > 0.0 {
                measured_h
            } else {
                font_size * 1.25
            };
            (lh, lh * 0.78)
        };

        let w_scale = cfg.cell_width_scale.clamp(0.5, 3.0);
        let h_scale = cfg.cell_height_scale.clamp(0.8, 3.0);

        // Snap line height to integer device pixels at the active fractional scale so
        // consecutive rows never drift by ±1 device pixel across 1.0x–2.0x scales.
        let char_height = snap_ceil_device_px(raw_line_h * h_scale, scale).max(4.0);
        // Scale cell advance width and apply matching `TextStyle::tracking` so multi-character
        // shaped runs advance by exact `char_width` per column without drifting from backgrounds.
        let char_width = (raw_char_w * w_scale).max(2.0);
        let tracking = if (w_scale - 1.0).abs() > 1e-4 {
            char_width - raw_char_w
        } else {
            0.0
        };
        let glyph_offset_y = ((char_height - raw_line_h) * 0.5).max(0.0);
        let text_style = base_style.tracking(tracking).lh(char_height);

        // Query Rune's exact shaped baseline under `text_style` (with `lh(char_height)` half-leading
        // applied) so vector underlines sit at the true glyph baseline for any `cell_height_scale`.
        let styled_line_metrics = rune::text::measure_line_metrics("Mg", text_style, None);
        let baseline = styled_line_metrics
            .first()
            .map(|m| m.baseline)
            .filter(|b| b.is_finite() && *b > 0.0)
            .unwrap_or(raw_baseline + glyph_offset_y)
            .clamp(1.0, char_height);

        // Only seal `cache_key` when the active text system has no pending async font fallback.
        // If `measure()` just enqueued an async `InstalledFamily` / `SystemMono` job on Frame 1,
        // `metrics_stamp()` returns `None`, keeping `cache_key = None` so Frame 2 re-measures
        // immediately once the real monospace font lands!
        let settled_key = rune::text::metrics_stamp().and_then(|post_stamp| {
            let post_epoch = rune::text::font_epoch();
            (post_epoch == pre_epoch || (pre_epoch == 0 && post_epoch == 1))
                .then(|| MetricsCacheKey::from_config(cfg, scale, post_epoch, post_stamp))
        });

        let values_changed = self.revision == 0
            || self.raw_char_width.to_bits() != raw_char_w.to_bits()
            || self.char_width.to_bits() != char_width.to_bits()
            || self.char_height.to_bits() != char_height.to_bits()
            || self.baseline.to_bits() != baseline.to_bits()
            || self.tracking.to_bits() != tracking.to_bits()
            || self.glyph_offset_y.to_bits() != glyph_offset_y.to_bits()
            || self.font_size.to_bits() != font_size.to_bits()
            || self.display_scale.to_bits() != scale.to_bits()
            || self.text_style != text_style;

        self.raw_char_width = raw_char_w;
        self.char_width = char_width;
        self.char_height = char_height;
        self.baseline = baseline;
        self.tracking = tracking;
        self.glyph_offset_y = glyph_offset_y;
        self.font_size = font_size;
        self.display_scale = scale;
        self.text_style = text_style;
        self.cache_key = settled_key;

        if values_changed {
            self.revision = self.revision.wrapping_add(1);
            true
        } else {
            false
        }
    }

    /// Computes `(columns, rows)` fitting inside a logical viewport `(width, height)` with `padding`.
    #[must_use]
    pub fn grid_dimensions(&self, width: f32, height: f32, padding: f32) -> (usize, usize) {
        let usable_w = (width - padding * 2.0).max(self.char_width);
        let usable_h = (height - padding * 2.0).max(self.char_height);
        let cols = (usable_w / self.char_width).floor().max(1.0) as usize;
        let rows = (usable_h / self.char_height).floor().max(1.0) as usize;
        (cols, rows)
    }

    /// Converts logical pixel coordinates `(x, y)` (widget-local) to clamped `(col, row)`.
    #[must_use]
    pub fn pixel_to_cell(
        &self,
        x: f32,
        y: f32,
        padding: f32,
        columns: usize,
        screen_lines: usize,
    ) -> (usize, usize) {
        let col = if columns == 0 {
            0
        } else {
            (((x - padding) / self.char_width).floor() as isize).clamp(0, columns as isize - 1)
                as usize
        };
        let row = if screen_lines == 0 {
            0
        } else {
            (((y - padding) / self.char_height).floor() as isize)
                .clamp(0, screen_lines as isize - 1) as usize
        };
        (col, row)
    }
}

#[inline]
fn snap_ceil_device_px(logical: f32, scale: f32) -> f32 {
    (logical * scale).ceil() / scale
}

/// Rounds `v` logical points to Rune's 1/64 device-pixel grid at `scale`
/// (IEEE-754 bit-identical to `rune_motion::snap::grid`).
#[inline]
#[must_use]
pub fn snap_grid(v: f32, scale: f32) -> f32 {
    if !v.is_finite() {
        return 0.0;
    }
    if !scale.is_finite() || scale <= 0.0 {
        return v;
    }
    let q = 64.0 * scale;
    let scaled = v * q;
    if !q.is_finite() || !scaled.is_finite() {
        return v;
    }
    let snapped = scaled.round() / q;
    if snapped.is_finite() { snapped } else { v }
}

/// Snaps `[left, top, right, bottom]` logical point edges independently to Rune's
/// 1/64 device-pixel grid and derives `[x, y, width, height]`, preventing ±1 px
/// cracks or stationary edge drift across `1.0×`–`2.0×` fractional scales.
#[inline]
#[must_use]
pub fn snap_box_edges(left: f32, top: f32, right: f32, bottom: f32, scale: f32) -> [f32; 4] {
    let x0 = snap_grid(left, scale);
    let y0 = snap_grid(top, scale);
    let x1 = snap_grid(right, scale);
    let y1 = snap_grid(bottom, scale);
    [x0, y0, (x1 - x0).max(0.0), (y1 - y0).max(0.0)]
}
