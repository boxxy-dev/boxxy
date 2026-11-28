use base64::Engine;
use log::error;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

#[inline]
pub(crate) fn decode_kitty_base64(input: &[u8]) -> Result<Vec<u8>, base64::DecodeError> {
    #[cfg(any(
        target_arch = "x86_64",
        all(target_arch = "aarch64", target_feature = "neon")
    ))]
    {
        static ENGINE: OnceLock<base64::engine::Simd> = OnceLock::new();
        ENGINE
            .get_or_init(|| {
                base64::engine::Simd::standard(base64::engine::general_purpose::PAD_INDIFFERENT)
            })
            .decode(input)
    }
    #[cfg(not(any(
        target_arch = "x86_64",
        all(target_arch = "aarch64", target_feature = "neon")
    )))]
    {
        base64::engine::general_purpose::STANDARD_PAD_INDIFFERENT.decode(input)
    }
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    #[default]
    TransmitAndDisplay,
    DisplayExisting,
    TransmitOnly,
    Query,
    ControlPlacement,
    Delete,
    Ignore,
}

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Rgb = 24,
    #[default]
    Rgba = 32,
    Png = 100,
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
    pub transmission: Transmission,
    pub compression: Compression,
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
    pub delete_mode: Option<u8>,
    pub cursor_movement: CursorMovement,
    pub unicode_placeholder: bool,
    pub quiet: u8,
    pub more: bool,
}

use crate::engine::index::Point;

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
    pub fn width(&self) -> u32 {
        match self {
            Self::Dynamic(img) => img.width(),
            Self::RawRgb { width, .. } => *width,
            Self::RawRgba { width, .. } => *width,
        }
    }

    pub fn height(&self) -> u32 {
        match self {
            Self::Dynamic(img) => img.height(),
            Self::RawRgb { height, .. } => *height,
            Self::RawRgba { height, .. } => *height,
        }
    }
}

use std::sync::atomic::{AtomicU64, Ordering};

pub struct KittyImage {
    pub id: u32,
    pub image_number: Option<u32>,
    pub unique_id: u64,
    pub data: KittyImageData,
    pub texture: Option<gtk4::gdk::Texture>,
    pub is_anonymous: bool,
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
        self.images
            .values()
            .map(|img| match &img.data {
                KittyImageData::Dynamic(d) => (d.width() * d.height() * 4) as usize,
                KittyImageData::RawRgb { data, .. } => data.len(),
                KittyImageData::RawRgba { data, .. } => data.len(),
            })
            .sum()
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
        let has_anon = self.images.values().any(|img| img.is_anonymous);
        if has_anon {
            let used_ids: std::collections::HashSet<u32> = self
                .placements
                .iter()
                .chain(self.inactive_placements.iter())
                .map(|p| p.image_id)
                .collect();

            self.images
                .retain(|id, img| !img.is_anonymous || used_ids.contains(id));
        }

        let mut current_bytes = self.current_image_bytes();
        if self.images.len() > self.max_images || current_bytes > self.max_image_bytes {
            let mut candidates: Vec<(u32, u64)> = self
                .images
                .iter()
                .map(|(id, img)| (*id, img.last_used.load(Ordering::Relaxed)))
                .collect();

            candidates.sort_by_key(|(_, last_used)| *last_used);

            for (id, _) in candidates {
                if self.images.len() <= self.max_images && current_bytes <= self.max_image_bytes {
                    break;
                }

                if let Some(removed) = self.images.remove(&id) {
                    let bytes = match &removed.data {
                        KittyImageData::Dynamic(d) => (d.width() * d.height() * 4) as usize,
                        KittyImageData::RawRgb { data, .. } => data.len(),
                        KittyImageData::RawRgba { data, .. } => data.len(),
                    };
                    current_bytes = current_bytes.saturating_sub(bytes);
                    self.placements.retain(|p| p.image_id != id);
                    self.inactive_placements.retain(|p| p.image_id != id);
                }
            }
        }
    }

    pub fn handle_command(&mut self, data: &[u8], cursor_point: Point) -> KittyResponse {
        // Remove 'G' prefix
        let data = if data.starts_with(b"G") {
            &data[1..]
        } else {
            data
        };

        let mut parts = data.splitn(2, |&b| b == b';');
        let control = parts.next().unwrap_or(&[]);
        let payload = parts.next().unwrap_or(&[]);

        log::trace!(
            "KittyGraphics: handle_command raw control len={}, payload len={}",
            control.len(),
            payload.len()
        );
        if !control.is_empty() {
            log::trace!(
                "KittyGraphics: control sequence: {}",
                String::from_utf8_lossy(control)
            );
        }

        let mut cmd = Command::default();
        let mut data_only = false;

        let mut has_explicit_action = false;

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
                        b"c" => Action::ControlPlacement,
                        b"d" => Action::Delete,
                        _ => Action::Ignore,
                    }
                }
                b"f" => {
                    cmd.format = match value {
                        b"24" => Format::Rgb,
                        b"32" => Format::Rgba,
                        b"100" => Format::Png,
                        _ => Format::Rgba,
                    }
                }
                b"t" => {
                    cmd.transmission = match value {
                        b"f" => Transmission::File,
                        b"t" => Transmission::TempFile,
                        b"s" => Transmission::SharedMemory,
                        _ => Transmission::Direct,
                    }
                }
                b"o" => {
                    cmd.compression = match value {
                        b"z" => Compression::Zlib,
                        _ => Compression::None,
                    }
                }
                b"i" => cmd.image_id = std::str::from_utf8(value).ok().and_then(|s| s.parse().ok()),
                b"I" => {
                    cmd.image_number = std::str::from_utf8(value).ok().and_then(|s| s.parse().ok())
                }
                b"p" => {
                    cmd.placement_id = std::str::from_utf8(value).ok().and_then(|s| s.parse().ok())
                }
                b"s" => cmd.width = std::str::from_utf8(value).ok().and_then(|s| s.parse().ok()),
                b"v" => cmd.height = std::str::from_utf8(value).ok().and_then(|s| s.parse().ok()),
                b"c" => cmd.columns = std::str::from_utf8(value).ok().and_then(|s| s.parse().ok()),
                b"r" => cmd.rows = std::str::from_utf8(value).ok().and_then(|s| s.parse().ok()),
                b"x" => cmd.src_x = std::str::from_utf8(value).ok().and_then(|s| s.parse().ok()),
                b"y" => cmd.src_y = std::str::from_utf8(value).ok().and_then(|s| s.parse().ok()),
                b"w" => {
                    cmd.src_width = std::str::from_utf8(value).ok().and_then(|s| s.parse().ok())
                }
                b"h" => {
                    cmd.src_height = std::str::from_utf8(value).ok().and_then(|s| s.parse().ok())
                }
                b"X" => {
                    cmd.cell_x_offset = std::str::from_utf8(value).ok().and_then(|s| s.parse().ok())
                }
                b"Y" => {
                    cmd.cell_y_offset = std::str::from_utf8(value).ok().and_then(|s| s.parse().ok())
                }
                b"z" => cmd.z = std::str::from_utf8(value).ok().and_then(|s| s.parse().ok()),
                b"O" => cmd.offset = std::str::from_utf8(value).ok().and_then(|s| s.parse().ok()),
                b"S" => cmd.size = std::str::from_utf8(value).ok().and_then(|s| s.parse().ok()),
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
                    cmd.quiet = std::str::from_utf8(value)
                        .ok()
                        .and_then(|s| s.parse().ok())
                        .unwrap_or(0)
                }
                b"m" => cmd.more = value == b"1",
                _ => {}
            }
        }

        // If it's a continuation chunk for an in-progress multi-chunk command (`m=1`)
        if let Some(ref pending) = self.pending_command
            && pending.more
            && (!has_explicit_action || cmd.action == pending.action)
            && (cmd.image_id.is_none() || cmd.image_id == pending.image_id)
            && (cmd.image_number.is_none() || cmd.image_number == pending.image_number)
        {
            data_only = true;
        }

        if data_only {
            if let Some(ref mut pending) = self.pending_command {
                // We MUST update the `more` flag, otherwise we'll never know when the last chunk arrives!
                pending.more = cmd.more;
            }
        } else {
            self.pending_data.clear();
            self.pending_command = Some(cmd.clone());
        }

        if !payload.is_empty() {
            self.pending_data.extend_from_slice(payload);
        }

        log::trace!(
            "KittyGraphics: chunk parsed, action={:?}, id={:?}, more={}, quiet={}, pending_len={}",
            cmd.action,
            cmd.image_id,
            cmd.more,
            cmd.quiet,
            self.pending_data.len()
        );

        if self.pending_command.as_ref().is_some_and(|c| !c.more) {
            log::trace!("KittyGraphics: more=0, processing pending command...");
            let (response, cursor_movement) = self.process_pending(cursor_point);
            log::trace!("KittyGraphics: returning response: {:?}", response);
            return (response, cursor_movement);
        }
        (None, None)
    }

    fn process_pending(&mut self, cursor_point: Point) -> KittyResponse {
        let cmd = match self.pending_command.take() {
            Some(c) => c,
            None => return (None, None),
        };

        if matches!(cmd.action, Action::Ignore | Action::ControlPlacement) {
            self.pending_data.clear();
            return (None, None);
        }

        let mut raw_data = Vec::new();
        if !self.pending_data.is_empty() {
            // Kitty protocol may send base64 data with whitespace (like newlines) or missing padding.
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

                    if cmd.quiet != 2 {
                        let err_msg = "ERROR:base64 decode error";
                        if let Some(id) = cmd.image_id {
                            return (Some(format!("\x1b_Gi={};{}\x1b\\", id, err_msg)), None);
                        } else if let Some(num) = cmd.image_number {
                            return (Some(format!("\x1b_GI={};{}\x1b\\", num, err_msg)), None);
                        }
                    }
                    return (None, None);
                }
            };
        }
        self.pending_data.clear();

        log::trace!(
            "KittyGraphics: Processing image: action={:?}, id={:?}, num={:?}, len={}",
            cmd.action,
            cmd.image_id,
            cmd.image_number,
            raw_data.len()
        );

        let mut image_id = cmd.image_id.unwrap_or(0);
        let mut is_anonymous = false;
        if image_id == 0 {
            if cmd.action == Action::DisplayExisting
                && let Some(num) = cmd.image_number
                && let Some(found_id) = self.newest_image_id_by_number(num)
            {
                image_id = found_id;
            } else if cmd.action != Action::Delete {
                static NEXT_ANON_ID: std::sync::atomic::AtomicU32 =
                    std::sync::atomic::AtomicU32::new(2_000_000_000);
                image_id = NEXT_ANON_ID.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                is_anonymous = cmd.image_number.is_none();
            }
        }

        let mut error_msg = None;

        let raw_data = match cmd.transmission {
            Transmission::Direct => raw_data,
            Transmission::File | Transmission::TempFile => {
                let path = String::from_utf8_lossy(&raw_data).to_string();
                let data = match std::fs::read(&path) {
                    Ok(d) => d,
                    Err(e) => {
                        if cmd.action == Action::Query {
                            log::debug!("KittyGraphics: Query file probe failed {}: {}", path, e);
                        } else {
                            error!("KittyGraphics: Failed to read file {}: {}", path, e);
                        }
                        error_msg = Some(format!("ERROR:failed to read file: {}", e));
                        Vec::new()
                    }
                };
                if cmd.transmission == Transmission::TempFile {
                    let _ = std::fs::remove_file(&path);
                }
                data
            }
            Transmission::SharedMemory => {
                let name = String::from_utf8_lossy(&raw_data).to_string();
                let path = if name.starts_with('/') {
                    format!("/dev/shm{}", name)
                } else {
                    format!("/dev/shm/{}", name)
                };

                let data = match std::fs::read(&path) {
                    Ok(mut d) => {
                        if let Some(offset) = cmd.offset {
                            let offset = offset as usize;
                            if offset < d.len() {
                                d.drain(0..offset);
                            } else {
                                d.clear();
                            }
                        }
                        if let Some(size) = cmd.size {
                            let size = size as usize;
                            if size < d.len() {
                                d.truncate(size);
                            }
                        }
                        d
                    }
                    Err(e) => {
                        if cmd.action == Action::Query {
                            log::debug!("KittyGraphics: Query shm probe failed {}: {}", path, e);
                        } else {
                            error!("KittyGraphics: Failed to read shm {}: {}", path, e);
                        }
                        error_msg = Some(format!("ERROR:failed to read shm: {}", e));
                        Vec::new()
                    }
                };

                // Unlink shared memory
                let _ = std::fs::remove_file(&path);
                data
            }
        };

        let raw_data = if cmd.compression == Compression::Zlib && error_msg.is_none() {
            match miniz_oxide::inflate::decompress_to_vec_zlib(&raw_data) {
                Ok(data) => data,
                Err(e) => {
                    error!("KittyGraphics: Failed to decompress zlib data: {:?}", e);
                    error_msg = Some("ERROR:zlib decompression failed".to_string());
                    Vec::new() // Will be handled by the next check
                }
            }
        } else {
            raw_data
        };

        let data_len = raw_data.len();

        if cmd.action == Action::Delete {
            let delete_mode = cmd.delete_mode.unwrap_or(b'a');
            let free_data = delete_mode.is_ascii_uppercase();
            let mut candidate_free_ids: Vec<u32> = Vec::new();
            log::trace!(
                "KittyGraphics: Deleting images, mode={}",
                delete_mode as char
            );

            match delete_mode {
                b'a' => {
                    self.placements.retain(|p| p.unicode_placeholder);
                }
                b'A' => {
                    self.placements.clear();
                    self.images.clear();
                }
                b'i' | b'I' => {
                    if let Some(id) = cmd.image_id {
                        if let Some(pid) = cmd.placement_id.filter(|&p| p != 0) {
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
                        if let Some(pid) = cmd.placement_id.filter(|&p| p != 0) {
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
                    } else if let Some(pid) = cmd.placement_id {
                        self.placements.retain(|p| {
                            if p.placement_id == pid {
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
                    self.placements.clear();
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

            let response = if cmd.quiet != 1 && cmd.quiet != 2 {
                Some("\x1b_G;OK\x1b\\".to_string())
            } else {
                None
            };
            return (response, None);
        }

        if matches!(
            cmd.action,
            Action::TransmitAndDisplay | Action::TransmitOnly | Action::Query
        ) && error_msg.is_none()
        {
            let img_data = if cmd.format == Format::Png {
                match image::load_from_memory(&raw_data) {
                    Ok(img) => Some(KittyImageData::Dynamic(img)),
                    Err(e) => {
                        error!("KittyGraphics: Failed to load PNG image: {}", e);
                        error_msg = Some(format!("ERROR:{}", e));
                        None
                    }
                }
            } else {
                // RGB or RGBA
                let width = cmd.width.unwrap_or(0);
                let height = cmd.height.unwrap_or(0);
                if width == 0 || height == 0 {
                    error_msg = Some("ERROR:width or height is zero for raw pixels".to_string());
                    None
                } else {
                    let expected_len =
                        (width * height * (if cmd.format == Format::Rgb { 3 } else { 4 })) as usize;
                    if data_len < expected_len {
                        error_msg = Some(format!(
                            "ERROR:data too short, expected {}, got {}",
                            expected_len, data_len
                        ));
                        None
                    } else {
                        let arc_data: Arc<[u8]> = Arc::from(raw_data.into_boxed_slice());
                        match cmd.format {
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
                            _ => unreachable!(),
                        }
                    }
                }
            };

            if let Some(img_data) = img_data {
                if cmd.action == Action::Query {
                    log::trace!(
                        "KittyGraphics: Query successful for image data (len={})",
                        data_len
                    );
                } else {
                    let seq = NEXT_LRU_SEQ.fetch_add(1, Ordering::Relaxed);
                    let kitty_img = Arc::new(KittyImage {
                        id: image_id,
                        image_number: cmd.image_number,
                        unique_id: seq,
                        data: img_data,
                        texture: None,
                        is_anonymous,
                        last_used: AtomicU64::new(seq),
                    });
                    self.images.insert(image_id, kitty_img);
                    log::trace!("KittyGraphics: Loaded image {}", image_id);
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
                let pid = cmd.placement_id.unwrap_or(0);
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
                log::trace!(
                    "KittyGraphics: Created placement for image {} (p={}) at {:?}",
                    image_id,
                    pid,
                    cursor_point
                );

                if cmd.cursor_movement == CursorMovement::Move {
                    cursor_offset = Some((cmd.columns, cmd.rows, src_width, src_height));
                }
            } else {
                error_msg = Some("ERROR:image not found".to_string());
            }
        }

        self.reap_unused_images();
        self.generation = self.generation.wrapping_add(1);

        // Return a response if required: quiet=1 suppresses OK, quiet=2 suppresses OK and ERROR
        let response = if let Some(err) = error_msg {
            if cmd.quiet == 2 {
                None
            } else if let Some(id) = cmd.image_id {
                Some(format!("\x1b_Gi={};{}\x1b\\", id, err))
            } else {
                cmd.image_number
                    .map(|num| format!("\x1b_GI={};{}\x1b\\", num, err))
            }
        } else if cmd.quiet == 1 || cmd.quiet == 2 {
            None
        } else if let Some(id) = cmd.image_id {
            if let Some(pid) = cmd.placement_id {
                Some(format!("\x1b_Gi={},p={};OK\x1b\\", id, pid))
            } else {
                Some(format!("\x1b_Gi={};OK\x1b\\", id))
            }
        } else {
            cmd.image_number
                .map(|num| format!("\x1b_Gi={},I={};OK\x1b\\", image_id, num))
        };

        (response, cursor_offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::index::{Column, Line};

    #[test]
    fn test_image_reaping() {
        let mut kg = KittyGraphics::new();
        kg.max_images = 2;
        kg.max_image_bytes = 10000;

        for id in 1..=2 {
            let data = KittyImageData::RawRgb {
                width: 1,
                height: 1,
                data: Arc::from([0, 0, 0]),
            };
            let img = Arc::new(KittyImage {
                id,
                image_number: None,
                unique_id: id as u64,
                data,
                texture: None,
                is_anonymous: true,
                last_used: AtomicU64::new(NEXT_LRU_SEQ.fetch_add(1, Ordering::Relaxed)),
            });
            kg.images.insert(id, img);
            kg.placements.push(Placement {
                image_id: id,
                placement_id: 0,
                point: Point::new(Line(id as i32), Column(0)),
                width: None,
                height: None,
                x_offset: 0,
                y_offset: 0,
                src_x: 0,
                src_y: 0,
                src_width: 1,
                src_height: 1,
                z_index: 0,
                visible_width: 1,
                visible_height: 1,
                unicode_placeholder: false,
            });
        }

        assert_eq!(kg.images.len(), 2);

        let id = 3;
        let data = KittyImageData::RawRgb {
            width: 1,
            height: 1,
            data: Arc::from([0, 0, 0]),
        };
        kg.images.insert(
            id,
            Arc::new(KittyImage {
                id,
                image_number: None,
                unique_id: id as u64,
                data,
                texture: None,
                is_anonymous: true,
                last_used: AtomicU64::new(NEXT_LRU_SEQ.fetch_add(1, Ordering::Relaxed)),
            }),
        );
        kg.placements.push(Placement {
            image_id: id,
            placement_id: 0,
            point: Point::new(Line(id as i32), Column(0)),
            width: None,
            height: None,
            x_offset: 0,
            y_offset: 0,
            src_x: 0,
            src_y: 0,
            src_width: 1,
            src_height: 1,
            z_index: 0,
            visible_width: 1,
            visible_height: 1,
            unicode_placeholder: false,
        });

        kg.reap_unused_images();
        assert_eq!(kg.images.len(), 2);
        assert!(!kg.images.contains_key(&1));
        assert!(kg.images.contains_key(&2));
        assert!(kg.images.contains_key(&3));

        assert_eq!(kg.placements.len(), 2);
        assert!(kg.placements.iter().all(|p| p.image_id != 1));
    }

    #[test]
    fn test_lru_eviction() {
        let mut kg = KittyGraphics::new();
        kg.max_images = 2;
        kg.max_image_bytes = 10000;

        for id in 1..=3 {
            let data = KittyImageData::RawRgb {
                width: 1,
                height: 1,
                data: Arc::from([0, 0, 0]),
            };
            kg.images.insert(
                id,
                Arc::new(KittyImage {
                    id,
                    image_number: None,
                    unique_id: id as u64,
                    data,
                    texture: None,
                    is_anonymous: false,
                    last_used: AtomicU64::new(NEXT_LRU_SEQ.fetch_add(1, Ordering::Relaxed)),
                }),
            );
            kg.reap_unused_images();
        }

        assert_eq!(kg.images.len(), 2);
        assert!(!kg.images.contains_key(&1));
        assert!(kg.images.contains_key(&2));
        assert!(kg.images.contains_key(&3));

        kg.images.get(&2).unwrap().last_used.store(
            NEXT_LRU_SEQ.fetch_add(1, Ordering::Relaxed),
            Ordering::Relaxed,
        );

        let id = 4;
        let data = KittyImageData::RawRgb {
            width: 1,
            height: 1,
            data: Arc::from([0, 0, 0]),
        };
        kg.images.insert(
            id,
            Arc::new(KittyImage {
                id,
                image_number: None,
                unique_id: id as u64,
                data,
                texture: None,
                is_anonymous: false,
                last_used: AtomicU64::new(NEXT_LRU_SEQ.fetch_add(1, Ordering::Relaxed)),
            }),
        );
        kg.reap_unused_images();

        assert_eq!(kg.images.len(), 2);
        assert!(!kg.images.contains_key(&3));
        assert!(kg.images.contains_key(&2));
        assert!(kg.images.contains_key(&4));
    }

    #[test]
    fn test_image_bytes_eviction() {
        let mut kg = KittyGraphics::new();
        kg.max_images = 100;
        kg.max_image_bytes = 10;

        let data1 = KittyImageData::RawRgb {
            width: 2,
            height: 1,
            data: Arc::from([0; 6]),
        };
        kg.images.insert(
            1,
            Arc::new(KittyImage {
                id: 1,
                image_number: None,
                unique_id: 1,
                data: data1,
                texture: None,
                is_anonymous: false,
                last_used: AtomicU64::new(NEXT_LRU_SEQ.fetch_add(1, Ordering::Relaxed)),
            }),
        );

        let data2 = KittyImageData::RawRgb {
            width: 2,
            height: 1,
            data: Arc::from([0; 6]),
        };
        kg.images.insert(
            2,
            Arc::new(KittyImage {
                id: 2,
                image_number: None,
                unique_id: 2,
                data: data2,
                texture: None,
                is_anonymous: false,
                last_used: AtomicU64::new(NEXT_LRU_SEQ.fetch_add(1, Ordering::Relaxed)),
            }),
        );

        kg.reap_unused_images();

        assert_eq!(kg.images.len(), 1);
        assert!(!kg.images.contains_key(&1));
        assert!(kg.images.contains_key(&2));
    }

    #[test]
    fn test_decode_kitty_base64_padded_unpadded_and_simd_bulk() {
        // Short padded and unpadded payloads
        assert_eq!(decode_kitty_base64(b"aGVsbG8=").unwrap(), b"hello");
        assert_eq!(decode_kitty_base64(b"aGVsbG8").unwrap(), b"hello");

        // Large payload (> 64 bytes) exercising the runtime SIMD bulk decode path
        let expected: Vec<u8> = (0u8..=255).collect();
        let encoded_no_pad = base64::engine::general_purpose::STANDARD_NO_PAD.encode(&expected);
        assert_eq!(
            decode_kitty_base64(encoded_no_pad.as_bytes()).unwrap(),
            expected
        );
    }

    #[test]
    fn test_source_crop_subcell_offset_and_selective_placement_delete() {
        let mut kg = KittyGraphics::new();

        // Transmit a 20x40 synthetic RGB image (i=500, a=t)
        let raw_rgb = vec![128u8; 20 * 40 * 3];
        let payload = base64::engine::general_purpose::STANDARD.encode(&raw_rgb);
        let transmit = format!("Gq=2,a=t,i=500,f=24,s=20,v=40;{payload}");
        let (resp, cur) = kg.handle_command(transmit.as_bytes(), Point::new(Line(0), Column(0)));
        assert!(resp.is_none());
        assert!(cur.is_none());
        assert!(kg.images.contains_key(&500));
        assert!(kg.placements.is_empty());

        // Place four 1x1 cell slices (p=1..=4) with source crop `x,y,w,h` and `z=-1,C=1`
        let slices = [
            (0, 0, 1u32, 0u32, 0u32, 10u32, 20u32),
            (0, 1, 2u32, 10u32, 0u32, 10u32, 20u32),
            (1, 0, 3u32, 0u32, 20u32, 10u32, 20u32),
            (1, 1, 4u32, 10u32, 20u32, 0u32, 0u32), // w=0,h=0 -> remaining 10x20
        ];
        for (line, col, pid, sx, sy, sw, sh) in slices {
            let cmd = format!(
                "Gq=2,a=p,i=500,p={pid},x={sx},y={sy},w={sw},h={sh},X=1,Y=2,c=1,r=1,z=-1,C=1;"
            );
            kg.handle_command(cmd.as_bytes(), Point::new(Line(line), Column(col)));
        }

        assert_eq!(kg.placements.len(), 4);
        assert_eq!(kg.placements[1].src_x, 10);
        assert_eq!(kg.placements[1].src_y, 0);
        assert_eq!(kg.placements[1].src_width, 10);
        assert_eq!(kg.placements[1].src_height, 20);
        assert_eq!(kg.placements[1].x_offset, 1);
        assert_eq!(kg.placements[1].y_offset, 2);
        // `w=0,h=0` resolves to remaining width/height from `(10, 20)` -> `(10, 20)`
        assert_eq!(kg.placements[3].src_width, 10);
        assert_eq!(kg.placements[3].src_height, 20);

        // Selective delete `d=i,i=500,p=3` removes ONLY placement `p=3` while keeping `p=1,2,4`
        kg.handle_command(b"Gq=2,a=d,d=i,i=500,p=3;", Point::new(Line(0), Column(0)));
        let remaining_pids: Vec<u32> = kg.placements.iter().map(|p| p.placement_id).collect();
        assert_eq!(remaining_pids, vec![1, 2, 4]);
        assert!(kg.images.contains_key(&500));

        // Selective `d=I,i=500,p=4` removes `p=4` but retains image `500` while `p=1,2` still exist
        kg.handle_command(b"Gq=2,a=d,d=I,i=500,p=4;", Point::new(Line(0), Column(0)));
        assert_eq!(kg.placements.len(), 2);
        assert!(kg.images.contains_key(&500));

        // Unscoped `d=I,i=500` removes all remaining placements and frees image `500`
        kg.handle_command(b"Gq=2,a=d,d=I,i=500;", Point::new(Line(0), Column(0)));
        assert!(kg.placements.is_empty());
        assert!(!kg.images.contains_key(&500));
    }

    #[test]
    fn test_quiet_levels_and_default_rgba_format() {
        let mut kg = KittyGraphics::new();

        // Default format when `f=` is omitted is 32-bit RGBA (`4` bytes for `1x1`)
        let rgba_b64 = base64::engine::general_purpose::STANDARD.encode([255u8, 0, 128, 255]);
        let cmd = format!("Ga=t,i=77,s=1,v=1,q=1;{rgba_b64}");
        let (resp, _) = kg.handle_command(cmd.as_bytes(), Point::new(Line(0), Column(0)));
        // `q=1` suppresses `OK`
        assert!(resp.is_none());
        assert!(matches!(
            kg.images.get(&77).unwrap().data,
            KittyImageData::RawRgba {
                width: 1,
                height: 1,
                ..
            }
        ));

        // `q=1` still reports errors, whereas `q=2` suppresses errors too
        let (err_q1, _) = kg.handle_command(b"Ga=p,i=999999,q=1;", Point::new(Line(0), Column(0)));
        assert_eq!(
            err_q1.as_deref(),
            Some("\x1b_Gi=999999;ERROR:image not found\x1b\\")
        );
        let (err_q2, _) = kg.handle_command(b"Ga=p,i=999999,q=2;", Point::new(Line(0), Column(0)));
        assert!(err_q2.is_none());
    }
}
