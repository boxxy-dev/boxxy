mod media;
#[cfg(test)]
mod tests;

pub(crate) use media::decode_kitty_base64;

use crate::engine::index::Point;
use log::error;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    #[default]
    TransmitOnly,
    TransmitAndDisplay,
    DisplayExisting,
    Query,
    Delete,
    Ignore,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Indexed8 = 8,
    Indexed16 = 16,
    Rgb = 24,
    #[default]
    Rgba = 32,
    Png = 100,
}

impl Format {
    #[inline]
    pub const fn bytes_per_pixel(self) -> Option<usize> {
        match self {
            Self::Indexed8 => Some(1),
            Self::Indexed16 => Some(2),
            Self::Rgb => Some(3),
            Self::Rgba => Some(4),
            Self::Png => None,
        }
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Transmission {
    #[default]
    Direct,
    File,
    TempFile,
    SharedMemory,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Compression {
    #[default]
    None,
    Zlib,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum CursorMovement {
    #[default]
    Move,
    DoNotMove,
}

#[derive(Debug, Default, Clone)]
pub struct Command {
    pub action: Action,
    pub format: Format,
    pub invalid_format: bool,
    pub transmission: Transmission,
    pub invalid_transmission: bool,
    pub compression: Compression,
    pub invalid_compression: bool,
    pub image_id: Option<u32>,
    pub image_number: Option<u32>,
    pub placement_id: Option<u32>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub columns: Option<u32>,
    pub rows: Option<u32>,
    pub src_x: Option<u32>,
    pub src_y: Option<u32>,
    pub src_width: Option<u32>,
    pub src_height: Option<u32>,
    pub cell_x_offset: Option<u32>,
    pub cell_y_offset: Option<u32>,
    pub z: Option<i32>,
    pub offset: Option<u32>,
    pub size: Option<u32>,
    pub usage_hints: u32,
    pub delete_mode: Option<u8>,
    pub cursor_movement: CursorMovement,
    pub unicode_placeholder: bool,
    pub quiet: u8,
    pub more: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placement {
    pub image_id: u32,
    pub placement_id: u32,
    pub point: Point,
    pub width: Option<u32>,  // in cells (`c=`)
    pub height: Option<u32>, // in cells (`r=`)
    pub x_offset: u32,       // sub-cell X offset in pixels (`X=`)
    pub y_offset: u32,       // sub-cell Y offset in pixels (`Y=`)
    pub src_x: u32,          // source crop X in pixels (`x=`)
    pub src_y: u32,          // source crop Y in pixels (`y=`)
    pub src_width: u32,      // source crop width in pixels (`w=`)
    pub src_height: u32,     // source crop height in pixels (`h=`)
    pub z_index: i32,
    pub visible_width: u32,  // in pixels
    pub visible_height: u32, // in pixels
    pub unicode_placeholder: bool,
}

impl Placement {
    #[inline]
    fn spans_column(&self, col: usize) -> bool {
        let cols = self.width.unwrap_or(1).max(1) as usize;
        col >= self.point.column.0 && col < self.point.column.0.saturating_add(cols)
    }

    #[inline]
    fn spans_line(&self, line: i32) -> bool {
        let rows = self.height.unwrap_or(1).max(1) as i32;
        line >= self.point.line.0 && line < self.point.line.0.saturating_add(rows)
    }

    #[inline]
    fn intersects_point(&self, point: Point) -> bool {
        !self.unicode_placeholder
            && self.spans_line(point.line.0)
            && self.spans_column(point.column.0)
    }
}

#[derive(Clone)]
pub enum KittyImageData {
    Dynamic(image::DynamicImage),
    Indexed {
        width: u32,
        height: u32,
        has_alpha: bool,
        data: Arc<[u8]>,
    },
    RawRgb {
        width: u32,
        height: u32,
        data: Arc<[u8]>,
    },
    RawRgba {
        width: u32,
        height: u32,
        data: Arc<[u8]>,
    },
}

impl KittyImageData {
    #[inline]
    pub fn width(&self) -> u32 {
        match self {
            Self::Dynamic(img) => img.width(),
            Self::Indexed { width, .. }
            | Self::RawRgb { width, .. }
            | Self::RawRgba { width, .. } => *width,
        }
    }

    #[inline]
    pub fn height(&self) -> u32 {
        match self {
            Self::Dynamic(img) => img.height(),
            Self::Indexed { height, .. }
            | Self::RawRgb { height, .. }
            | Self::RawRgba { height, .. } => *height,
        }
    }

    #[inline]
    pub fn byte_len(&self) -> usize {
        match self {
            Self::Dynamic(d) => (d.width() as usize)
                .saturating_mul(d.height() as usize)
                .saturating_mul(4),
            Self::Indexed { data, .. } | Self::RawRgb { data, .. } | Self::RawRgba { data, .. } => {
                data.len()
            }
        }
    }

    #[inline]
    pub const fn is_indexed(&self) -> bool {
        matches!(self, Self::Indexed { .. })
    }
}

pub struct KittyImage {
    pub id: u32,
    pub image_number: Option<u32>,
    pub unique_id: u64,
    pub data: KittyImageData,
    pub is_anonymous: bool,
    pub transient: bool,
    pub last_used: AtomicU64,
}

static NEXT_LRU_SEQ: AtomicU64 = AtomicU64::new(0);

pub struct KittyGraphics {
    pub images: HashMap<u32, Arc<KittyImage>>,
    pub placements: Vec<Placement>,
    pub inactive_placements: Vec<Placement>,
    pub pending_data: Vec<u8>,
    pub pending_command: Option<Command>,
    pub max_image_bytes: usize,
    pub max_images: usize,
    pub generation: u64,
}

pub type KittyResponse = (Option<String>, Option<(Option<u32>, Option<u32>, u32, u32)>);

impl Default for KittyGraphics {
    fn default() -> Self {
        Self::new()
    }
}

#[inline]
fn parse_u32(val: &[u8]) -> Option<u32> {
    std::str::from_utf8(val).ok().and_then(|s| s.parse().ok())
}

#[inline]
fn parse_nonzero_u32(val: &[u8]) -> Option<u32> {
    parse_u32(val).filter(|&n| n != 0)
}

#[inline]
fn format_error_reply(cmd: &Command, err: &str) -> Option<String> {
    if cmd.quiet == 2 {
        return None;
    }
    if let Some(id) = cmd.image_id {
        Some(format!("\x1b_Gi={id};{err}\x1b\\"))
    } else {
        cmd.image_number
            .map(|num| format!("\x1b_GI={num};{err}\x1b\\"))
    }
}

impl KittyGraphics {
    pub fn rotate_placements(
        &mut self,
        range: &std::ops::Range<crate::engine::index::Line>,
        delta: i32,
    ) {
        let mut rotated = false;
        for placement in &mut self.placements {
            let old_line = placement.point.line.0;
            let range_top = range.start.0;
            let range_bottom = range.end.0;

            if (old_line >= range_top || range_top == 0) && old_line < range_bottom {
                placement.point.line -= delta;
            }
            if old_line != placement.point.line.0 {
                rotated = true;
                log::trace!(
                    "KittyGraphics: Rotated placement {} from line {} to {}",
                    placement.image_id,
                    old_line,
                    placement.point.line.0
                );
            }
        }
        // Remove placements that have scrolled far beyond a reasonable scrollback limit.
        // We use -50000 as a safe boundary to prevent infinite growth while
        // preserving images in the typical 10k line scrollback buffer.
        let old_len = self.placements.len();
        self.placements.retain(|p| p.point.line.0 > -50000);

        if self.placements.len() != old_len {
            self.reap_unused_images();
            rotated = true;
        }
        if rotated {
            self.generation = self.generation.wrapping_add(1);
        }
    }

    pub fn rotate_inactive_placements(
        &mut self,
        range: &std::ops::Range<crate::engine::index::Line>,
        delta: i32,
    ) {
        if delta == 0 || self.inactive_placements.is_empty() {
            return;
        }
        for placement in &mut self.inactive_placements {
            let old_line = placement.point.line.0;
            let range_top = range.start.0;
            let range_bottom = range.end.0;
            if (old_line >= range_top || range_top == 0) && old_line < range_bottom {
                placement.point.line -= delta;
            }
        }
        self.inactive_placements.retain(|p| p.point.line.0 > -50000);
    }

    #[inline]
    pub fn clear_placements(&mut self) {
        let before = self.placements.len();
        // Retain virtual (`U=1` Unicode placeholder) placements across screen clears (`CSI 2 J`),
        // since their visibility is governed by `\u{10EEEE}` cells in the grid.
        self.placements.retain(|p| p.unicode_placeholder);
        if self.placements.len() != before {
            self.reap_unused_images();
            self.generation = self.generation.wrapping_add(1);
        }
    }

    #[inline]
    pub fn clear_all_placements(&mut self) {
        if !self.placements.is_empty() || !self.inactive_placements.is_empty() {
            self.placements.clear();
            self.inactive_placements.clear();
            self.reap_unused_images();
            self.generation = self.generation.wrapping_add(1);
        }
    }

    /// Swap active and inactive screen placements when entering or leaving `ALT_SCREEN` (`?1049h`/`?1049l`).
    #[inline]
    pub fn swap_alt(&mut self, entering_alt: bool) {
        if entering_alt {
            self.inactive_placements.clear();
            std::mem::swap(&mut self.placements, &mut self.inactive_placements);
        } else {
            std::mem::swap(&mut self.placements, &mut self.inactive_placements);
            self.inactive_placements.clear();
            self.reap_unused_images();
        }
        self.generation = self.generation.wrapping_add(1);
    }

    pub fn new() -> Self {
        Self {
            images: HashMap::new(),
            placements: Vec::new(),
            inactive_placements: Vec::new(),
            pending_data: Vec::new(),
            pending_command: None,
            max_image_bytes: 256 * 1024 * 1024,
            max_images: 1024,
            generation: 0,
        }
    }

    pub fn current_image_bytes(&self) -> usize {
        self.images.values().map(|img| img.data.byte_len()).sum()
    }

    #[inline]
    fn has_placement_for_image(&self, id: u32) -> bool {
        self.placements
            .iter()
            .chain(self.inactive_placements.iter())
            .any(|p| p.image_id == id)
    }

    #[inline]
    fn newest_image_id_by_number(&self, number: u32) -> Option<u32> {
        self.images
            .values()
            .filter(|img| img.image_number == Some(number))
            .max_by_key(|img| img.unique_id)
            .map(|img| img.id)
    }

    pub fn reap_unused_images(&mut self) {
        let needs_quota_eviction = self.images.len() > self.max_images
            || self.current_image_bytes() > self.max_image_bytes;
        let has_anon = self.images.values().any(|img| img.is_anonymous);

        if !has_anon && !needs_quota_eviction {
            return;
        }

        let used_ids: HashSet<u32> = self
            .placements
            .iter()
            .chain(self.inactive_placements.iter())
            .map(|p| p.image_id)
            .collect();

        if has_anon {
            self.images
                .retain(|id, img| !img.is_anonymous || used_ids.contains(id));
        }

        let mut current_bytes = self.current_image_bytes();
        if self.images.len() > self.max_images || current_bytes > self.max_image_bytes {
            // Prefer evicting unplaced `N=1` transient images first, then other unplaced
            // images, and finally oldest LRU placed images.
            let mut candidates: Vec<(u32, bool, bool, u64)> = self
                .images
                .iter()
                .map(|(id, img)| {
                    (
                        *id,
                        used_ids.contains(id),
                        !img.transient,
                        img.last_used.load(Ordering::Relaxed),
                    )
                })
                .collect();

            candidates.sort_by_key(|&(_, is_placed, non_transient, last_used)| {
                (is_placed, non_transient, last_used)
            });

            for (id, _, _, _) in candidates {
                if self.images.len() <= self.max_images && current_bytes <= self.max_image_bytes {
                    break;
                }

                if let Some(removed) = self.images.remove(&id) {
                    current_bytes = current_bytes.saturating_sub(removed.data.byte_len());
                    self.placements.retain(|p| p.image_id != id);
                    self.inactive_placements.retain(|p| p.image_id != id);
                }
            }
        }
    }

    pub fn handle_command(&mut self, data: &[u8], cursor_point: Point) -> KittyResponse {
        let data = data.strip_prefix(b"G").unwrap_or(data);

        let mut parts = data.splitn(2, |&b| b == b';');
        let control = parts.next().unwrap_or(&[]);
        let payload = parts.next().unwrap_or(&[]);

        let mut cmd = Command::default();
        let mut has_explicit_action = false;
        let mut feature_query_action: Option<&[u8]> = None;

        for param in control.split(|&b| b == b',') {
            if param.is_empty() {
                continue;
            }
            let mut kv = param.splitn(2, |&b| b == b'=');
            let key = kv.next().unwrap_or(&[]);
            let value = kv.next().unwrap_or(&[]);

            match key {
                b"a" => {
                    has_explicit_action = true;
                    cmd.action = match value {
                        b"T" => Action::TransmitAndDisplay,
                        b"p" => Action::DisplayExisting,
                        b"t" => Action::TransmitOnly,
                        b"q" => Action::Query,
                        b"d" => Action::Delete,
                        _ => Action::Ignore,
                    }
                }
                b"e" => {
                    feature_query_action = Some(value);
                }
                b"f" => match value {
                    b"8" => cmd.format = Format::Indexed8,
                    b"16" => cmd.format = Format::Indexed16,
                    b"24" => cmd.format = Format::Rgb,
                    b"32" => cmd.format = Format::Rgba,
                    b"100" => cmd.format = Format::Png,
                    _ => cmd.invalid_format = true,
                },
                b"t" => match value {
                    b"d" => cmd.transmission = Transmission::Direct,
                    b"f" => cmd.transmission = Transmission::File,
                    b"t" => cmd.transmission = Transmission::TempFile,
                    b"s" => cmd.transmission = Transmission::SharedMemory,
                    _ => cmd.invalid_transmission = true,
                },
                b"o" => match value {
                    b"z" => cmd.compression = Compression::Zlib,
                    b"" => cmd.compression = Compression::None,
                    _ => cmd.invalid_compression = true,
                },
                b"i" => cmd.image_id = parse_nonzero_u32(value),
                b"I" => cmd.image_number = parse_nonzero_u32(value),
                b"p" => cmd.placement_id = parse_nonzero_u32(value),
                b"s" => cmd.width = parse_u32(value),
                b"v" => cmd.height = parse_u32(value),
                b"c" => cmd.columns = parse_u32(value),
                b"r" => cmd.rows = parse_u32(value),
                b"x" => cmd.src_x = parse_u32(value),
                b"y" => cmd.src_y = parse_u32(value),
                b"w" => cmd.src_width = parse_u32(value),
                b"h" => cmd.src_height = parse_u32(value),
                b"X" => cmd.cell_x_offset = parse_u32(value),
                b"Y" => cmd.cell_y_offset = parse_u32(value),
                b"z" => cmd.z = std::str::from_utf8(value).ok().and_then(|s| s.parse().ok()),
                b"O" => cmd.offset = parse_u32(value),
                b"S" => cmd.size = parse_u32(value),
                b"N" => cmd.usage_hints = parse_u32(value).unwrap_or(0),
                b"d" => cmd.delete_mode = value.first().copied(),
                b"C" => {
                    cmd.cursor_movement = if value == b"1" {
                        CursorMovement::DoNotMove
                    } else {
                        CursorMovement::Move
                    };
                }
                b"U" => {
                    if value == b"1" {
                        cmd.unicode_placeholder = true;
                        cmd.cursor_movement = CursorMovement::DoNotMove;
                    }
                }
                b"q" => {
                    cmd.quiet = parse_u32(value)
                        .and_then(|n| u8::try_from(n).ok())
                        .unwrap_or(0)
                }
                b"m" => cmd.more = value == b"1",
                _ => {}
            }
        }

        // Kitty 0.50 protocol feature queries (`e=`) never mutate stored images or disturb
        // any in-flight multi-chunk upload (`m=1`).
        if let Some(e_val) = feature_query_action {
            let reply = media::evaluate_feature_query(
                control,
                cmd.action,
                e_val,
                cmd.image_id,
                cmd.image_number,
                cmd.quiet,
            );
            return (reply, None);
        }

        // If it's a continuation chunk for an in-progress multi-chunk command (`m=1`)
        let data_only = if let Some(ref pending) = self.pending_command
            && pending.more
            && (!has_explicit_action || cmd.action == pending.action)
            && (cmd.image_id.is_none() || cmd.image_id == pending.image_id)
            && (cmd.image_number.is_none() || cmd.image_number == pending.image_number)
        {
            true
        } else {
            false
        };

        if data_only {
            if let Some(ref mut pending) = self.pending_command {
                pending.more = cmd.more;
                if cmd.quiet != 0 {
                    pending.quiet = cmd.quiet;
                }
            }
        } else {
            self.pending_data.clear();
            self.pending_command = Some(cmd.clone());
        }

        if !payload.is_empty() {
            self.pending_data.extend_from_slice(payload);
        }

        if self.pending_command.as_ref().is_some_and(|c| !c.more) {
            return self.process_pending(cursor_point);
        }
        (None, None)
    }

    fn execute_delete(&mut self, cmd: &Command, cursor_point: Point) {
        let delete_mode = cmd.delete_mode.unwrap_or(b'a');
        let free_data = delete_mode.is_ascii_uppercase();
        let mut candidate_free_ids: Vec<u32> = Vec::new();

        match delete_mode {
            b'a' | b'A' => {
                // Virtual placements (`U=1`) do not have physical screen coordinates and
                // are unaffected by `d=a`/`d=A` per the Kitty Graphics Protocol spec.
                self.placements.retain(|p| {
                    if p.unicode_placeholder {
                        true
                    } else {
                        if free_data {
                            candidate_free_ids.push(p.image_id);
                        }
                        false
                    }
                });
                if free_data {
                    // `d=A` also reclaims unplaced images not referenced in scrollback/alt screen.
                    candidate_free_ids.extend(self.images.keys().copied());
                }
            }
            b'i' | b'I' => {
                if let Some(id) = cmd.image_id {
                    if let Some(pid) = cmd.placement_id {
                        self.placements
                            .retain(|p| !(p.image_id == id && p.placement_id == pid));
                    } else {
                        self.placements.retain(|p| p.image_id != id);
                    }
                    if free_data {
                        candidate_free_ids.push(id);
                    }
                }
            }
            b'n' | b'N' => {
                if let Some(num) = cmd.image_number
                    && let Some(id) = self.newest_image_id_by_number(num)
                {
                    if let Some(pid) = cmd.placement_id {
                        self.placements
                            .retain(|p| !(p.image_id == id && p.placement_id == pid));
                    } else {
                        self.placements.retain(|p| p.image_id != id);
                    }
                    if free_data {
                        candidate_free_ids.push(id);
                    }
                }
            }
            b'r' | b'R' => {
                if let (Some(min_id), Some(max_id)) = (cmd.src_x, cmd.src_y)
                    && min_id <= max_id
                {
                    let id_range = min_id..=max_id;
                    self.placements.retain(|p| {
                        if id_range.contains(&p.image_id) {
                            if free_data {
                                candidate_free_ids.push(p.image_id);
                            }
                            false
                        } else {
                            true
                        }
                    });
                    if free_data {
                        candidate_free_ids.extend(
                            self.images
                                .keys()
                                .copied()
                                .filter(|id| id_range.contains(id)),
                        );
                    }
                }
            }
            b'p' | b'P' => {
                if let (Some(x), Some(y)) = (cmd.src_x, cmd.src_y) {
                    let target = Point::new(
                        crate::engine::index::Line(y.saturating_sub(1) as i32),
                        crate::engine::index::Column(x.saturating_sub(1) as usize),
                    );
                    self.placements.retain(|p| {
                        if p.intersects_point(target) {
                            if free_data {
                                candidate_free_ids.push(p.image_id);
                            }
                            false
                        } else {
                            true
                        }
                    });
                }
            }
            b'q' | b'Q' => {
                if let (Some(x), Some(y)) = (cmd.src_x, cmd.src_y) {
                    let z = cmd.z.unwrap_or(0);
                    let target = Point::new(
                        crate::engine::index::Line(y.saturating_sub(1) as i32),
                        crate::engine::index::Column(x.saturating_sub(1) as usize),
                    );
                    self.placements.retain(|p| {
                        if p.z_index == z && p.intersects_point(target) {
                            if free_data {
                                candidate_free_ids.push(p.image_id);
                            }
                            false
                        } else {
                            true
                        }
                    });
                }
            }
            b'c' | b'C' => {
                self.placements.retain(|p| {
                    if p.intersects_point(cursor_point) {
                        if free_data {
                            candidate_free_ids.push(p.image_id);
                        }
                        false
                    } else {
                        true
                    }
                });
            }
            b'x' | b'X' => {
                if let Some(x) = cmd.src_x {
                    let col = x.saturating_sub(1) as usize;
                    self.placements.retain(|p| {
                        if !p.unicode_placeholder && p.spans_column(col) {
                            if free_data {
                                candidate_free_ids.push(p.image_id);
                            }
                            false
                        } else {
                            true
                        }
                    });
                }
            }
            b'y' | b'Y' => {
                if let Some(y) = cmd.src_y {
                    let line = y.saturating_sub(1) as i32;
                    self.placements.retain(|p| {
                        if !p.unicode_placeholder && p.spans_line(line) {
                            if free_data {
                                candidate_free_ids.push(p.image_id);
                            }
                            false
                        } else {
                            true
                        }
                    });
                }
            }
            b'z' | b'Z' => {
                let z = cmd.z.unwrap_or(0);
                self.placements.retain(|p| {
                    if !p.unicode_placeholder && p.z_index == z {
                        if free_data {
                            candidate_free_ids.push(p.image_id);
                        }
                        false
                    } else {
                        true
                    }
                });
            }
            _ => {
                log::debug!(
                    "KittyGraphics: Ignoring unsupported delete mode '{}'",
                    delete_mode as char
                );
            }
        }

        if free_data {
            for id in candidate_free_ids {
                if !self.has_placement_for_image(id) {
                    self.images.remove(&id);
                }
            }
        }

        self.reap_unused_images();
        self.generation = self.generation.wrapping_add(1);
    }

    fn process_pending(&mut self, cursor_point: Point) -> KittyResponse {
        let Some(cmd) = self.pending_command.take() else {
            return (None, None);
        };

        if cmd.action == Action::Ignore {
            self.pending_data.clear();
            return (None, None);
        }

        // Spec: specifying both `i` and `I` in any command is an EINVAL error.
        if cmd.image_id.is_some() && cmd.image_number.is_some() {
            self.pending_data.clear();
            return (
                format_error_reply(&cmd, "EINVAL:cannot specify both i and I"),
                None,
            );
        }

        if cmd.action == Action::Delete {
            self.pending_data.clear();
            self.execute_delete(&cmd, cursor_point);
            return (None, None);
        }

        if cmd.invalid_format {
            self.pending_data.clear();
            return (
                format_error_reply(&cmd, "EINVAL:unsupported pixel format"),
                None,
            );
        }
        if cmd.invalid_transmission {
            self.pending_data.clear();
            return (
                format_error_reply(&cmd, "EINVAL:unsupported transmission medium"),
                None,
            );
        }
        if cmd.invalid_compression {
            self.pending_data.clear();
            return (
                format_error_reply(&cmd, "EINVAL:unsupported compression"),
                None,
            );
        }

        let mut raw_data = Vec::new();
        if !self.pending_data.is_empty() {
            // Strip ASCII whitespace in-place and decode with PAD_INDIFFERENT + runtime SIMD.
            self.pending_data.retain(|b| !b.is_ascii_whitespace());

            match decode_kitty_base64(&self.pending_data) {
                Ok(d) => raw_data = d,
                Err(e) => {
                    log::debug!(
                        "KittyGraphics: Failed to decode base64: {} (sanitized len: {})",
                        e,
                        self.pending_data.len()
                    );
                    self.pending_data.clear();
                    return (format_error_reply(&cmd, "EINVAL:base64 decode error"), None);
                }
            }
        }
        self.pending_data.clear();

        let mut image_id = cmd.image_id.unwrap_or(0);
        let mut is_anonymous = false;
        if image_id == 0 {
            if cmd.action == Action::DisplayExisting {
                if let Some(num) = cmd.image_number
                    && let Some(found_id) = self.newest_image_id_by_number(num)
                {
                    image_id = found_id;
                }
            } else {
                static NEXT_ANON_ID: std::sync::atomic::AtomicU32 =
                    std::sync::atomic::AtomicU32::new(2_000_000_000);
                image_id = NEXT_ANON_ID.fetch_add(1, Ordering::Relaxed);
                is_anonymous = cmd.image_number.is_none();
            }
        }

        let mut error_msg: Option<String> = None;

        if matches!(
            cmd.action,
            Action::TransmitAndDisplay | Action::TransmitOnly | Action::Query
        ) {
            let loaded_bytes = if cmd.transmission == Transmission::Direct {
                raw_data
            } else {
                match media::load_local_transmission(
                    cmd.transmission,
                    cmd.action,
                    &raw_data,
                    cmd.offset,
                    cmd.size,
                    self.max_image_bytes,
                ) {
                    Ok(bytes) => bytes,
                    Err(err) => {
                        error_msg = Some(err);
                        Vec::new()
                    }
                }
            };

            let raw_pixels = if cmd.compression == Compression::Zlib && error_msg.is_none() {
                match miniz_oxide::inflate::decompress_to_vec_zlib_with_limit(
                    &loaded_bytes,
                    self.max_image_bytes,
                ) {
                    Ok(data) => data,
                    Err(e) => {
                        error!("KittyGraphics: Failed to decompress zlib data: {:?}", e);
                        error_msg = Some("EINVAL:zlib decompression failed".to_string());
                        Vec::new()
                    }
                }
            } else {
                loaded_bytes
            };

            if error_msg.is_none() {
                let data_len = raw_pixels.len();
                let img_data = if cmd.format == Format::Png {
                    match image::load_from_memory(&raw_pixels) {
                        Ok(img) => Some(KittyImageData::Dynamic(img)),
                        Err(e) => {
                            error!("KittyGraphics: Failed to load PNG image: {}", e);
                            error_msg = Some(format!("EINVAL:{e}"));
                            None
                        }
                    }
                } else {
                    let width = cmd.width.unwrap_or(0);
                    let height = cmd.height.unwrap_or(0);
                    let bpp = cmd.format.bytes_per_pixel().unwrap_or(4);
                    let expected_opt = (width as usize)
                        .checked_mul(height as usize)
                        .and_then(|px| px.checked_mul(bpp));

                    if width == 0 || height == 0 {
                        error_msg =
                            Some("EINVAL:width or height is zero for raw pixels".to_string());
                        None
                    } else if let Some(expected_len) = expected_opt
                        && expected_len <= self.max_image_bytes
                    {
                        if data_len < expected_len {
                            error_msg = Some(format!(
                                "EINVAL:data too short, expected {expected_len}, got {data_len}"
                            ));
                            None
                        } else {
                            let mut trimmed = raw_pixels;
                            trimmed.truncate(expected_len);
                            let arc_data: Arc<[u8]> = Arc::from(trimmed.into_boxed_slice());
                            match cmd.format {
                                Format::Indexed8 => Some(KittyImageData::Indexed {
                                    width,
                                    height,
                                    has_alpha: false,
                                    data: arc_data,
                                }),
                                Format::Indexed16 => Some(KittyImageData::Indexed {
                                    width,
                                    height,
                                    has_alpha: true,
                                    data: arc_data,
                                }),
                                Format::Rgb => Some(KittyImageData::RawRgb {
                                    width,
                                    height,
                                    data: arc_data,
                                }),
                                Format::Rgba => Some(KittyImageData::RawRgba {
                                    width,
                                    height,
                                    data: arc_data,
                                }),
                                Format::Png => unreachable!(),
                            }
                        }
                    } else {
                        error_msg = Some("ENOSPC:image dimensions exceed quota".to_string());
                        None
                    }
                };

                if let Some(img_data) = img_data
                    && cmd.action != Action::Query
                {
                    // Spec: re-transmitting image data for an existing `id` deletes the
                    // previous image and all of its placements before storing the new data.
                    if cmd.image_id.is_some() {
                        self.placements.retain(|p| p.image_id != image_id);
                        self.inactive_placements.retain(|p| p.image_id != image_id);
                    }

                    let seq = NEXT_LRU_SEQ.fetch_add(1, Ordering::Relaxed);
                    let kitty_img = Arc::new(KittyImage {
                        id: image_id,
                        image_number: cmd.image_number,
                        unique_id: seq,
                        data: img_data,
                        is_anonymous,
                        transient: (cmd.usage_hints & 1) != 0,
                        last_used: AtomicU64::new(seq),
                    });
                    self.images.insert(image_id, kitty_img);
                }
            }
        }

        let mut cursor_offset = None;

        if matches!(
            cmd.action,
            Action::TransmitAndDisplay | Action::DisplayExisting
        ) && error_msg.is_none()
        {
            if let Some(img) = self.images.get(&image_id) {
                img.last_used.store(
                    NEXT_LRU_SEQ.fetch_add(1, Ordering::Relaxed),
                    Ordering::Relaxed,
                );

                let img_w = img.data.width();
                let img_h = img.data.height();
                let src_x = cmd.src_x.unwrap_or(0).min(img_w);
                let src_y = cmd.src_y.unwrap_or(0).min(img_h);
                let max_src_w = img_w.saturating_sub(src_x);
                let max_src_h = img_h.saturating_sub(src_y);
                let src_width = match cmd.src_width {
                    Some(w) if w > 0 => w.min(max_src_w),
                    _ => max_src_w,
                };
                let src_height = match cmd.src_height {
                    Some(h) if h > 0 => h.min(max_src_h),
                    _ => max_src_h,
                };
                let x_offset = cmd.cell_x_offset.unwrap_or(0);
                let y_offset = cmd.cell_y_offset.unwrap_or(0);

                let z_idx = cmd.z.unwrap_or(0);
                // Spec: placement IDs on anonymous (`i=0` / no `i` or `I`) images are ignored.
                let pid = if is_anonymous {
                    0
                } else {
                    cmd.placement_id.unwrap_or(0)
                };
                self.placements.retain(|p| {
                    !(p.image_id == image_id
                        && p.placement_id == pid
                        && (pid != 0 || cmd.unicode_placeholder))
                        && !(pid == 0
                            && p.placement_id == 0
                            && !cmd.unicode_placeholder
                            && !p.unicode_placeholder
                            && p.point == cursor_point
                            && p.z_index == z_idx
                            && p.x_offset == x_offset
                            && p.y_offset == y_offset)
                });

                let placement = Placement {
                    image_id,
                    placement_id: pid,
                    point: cursor_point,
                    width: cmd.columns,
                    height: cmd.rows,
                    x_offset,
                    y_offset,
                    src_x,
                    src_y,
                    src_width,
                    src_height,
                    z_index: z_idx,
                    visible_width: src_width,
                    visible_height: src_height,
                    unicode_placeholder: cmd.unicode_placeholder,
                };
                self.placements.push(placement);

                if cmd.cursor_movement == CursorMovement::Move {
                    cursor_offset = Some((cmd.columns, cmd.rows, src_width, src_height));
                }
            } else {
                error_msg = Some("ENOENT:image not found".to_string());
            }
        }

        self.reap_unused_images();
        self.generation = self.generation.wrapping_add(1);

        let response = if let Some(err) = error_msg {
            format_error_reply(&cmd, &err)
        } else if cmd.quiet == 1 || cmd.quiet == 2 {
            None
        } else if let Some(id) = cmd.image_id {
            if let Some(pid) = cmd.placement_id {
                Some(format!("\x1b_Gi={id},p={pid};OK\x1b\\"))
            } else {
                Some(format!("\x1b_Gi={id};OK\x1b\\"))
            }
        } else {
            cmd.image_number.map(|num| {
                if let Some(pid) = cmd.placement_id {
                    format!("\x1b_Gi={image_id},I={num},p={pid};OK\x1b\\")
                } else {
                    format!("\x1b_Gi={image_id},I={num};OK\x1b\\")
                }
            })
        };

        (response, cursor_offset)
    }
}
