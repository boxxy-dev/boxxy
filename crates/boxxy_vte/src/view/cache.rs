//! Two-generation bounded per-row `Rc<GridRow>` paint cache for `TerminalView`.
//!
//! Mirrors Boxxy's proven 2-generation (`current` + `prev`, 256 rows each) cache
//! design while pairing directly with Rune's native GPU `rune::grid` (`GridRow`):
//! handing back the same `Rc<GridRow>` retains Rune's shaped `LaidRow` and
//! scroll-invariant `DrawnRow` GPU instance slice across cursor blinks, selection
//! drags, link hovers, and vertical scrollback (`dy` translation).

use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::rc::Rc;

use rune::{Color, GridRow};

use crate::engine::term::cell::Cell;

/// Maximum cached rows per generation (`256 × 2` generations total).
pub const MAX_ROW_CACHE_ENTRIES: usize = 256;

/// Fast, non-cryptographic 64-bit hasher tailored for `Cell` row hashing.
pub(crate) struct FxHasher(u64);

impl FxHasher {
    const SEED: u64 = 0x517c_c1b7_2722_0a95;

    #[inline(always)]
    pub(crate) const fn new() -> Self {
        Self(0)
    }

    #[inline(always)]
    fn mix(&mut self, word: u64) {
        self.0 = (self.0.rotate_left(5) ^ word).wrapping_mul(Self::SEED);
    }
}

impl Hasher for FxHasher {
    #[inline(always)]
    fn finish(&self) -> u64 {
        self.0
    }

    #[inline(always)]
    fn write_u64(&mut self, i: u64) {
        self.mix(i);
    }

    #[inline(always)]
    fn write_usize(&mut self, i: usize) {
        self.mix(i as u64);
    }

    #[inline(always)]
    fn write_i32(&mut self, i: i32) {
        self.mix(u64::from(i as u32));
    }

    #[inline(always)]
    fn write_u8(&mut self, i: u8) {
        self.mix(u64::from(i));
    }

    #[inline]
    fn write(&mut self, mut bytes: &[u8]) {
        while bytes.len() >= 8 {
            let (chunk, rest) = bytes.split_at(8);
            self.mix(u64::from_ne_bytes(chunk.try_into().unwrap()));
            bytes = rest;
        }
        if !bytes.is_empty() {
            let mut tail = 0u64;
            for (idx, &b) in bytes.iter().enumerate() {
                tail |= u64::from(b) << (idx * 8);
            }
            self.mix(tail);
        }
    }
}

/// Computes a fast 64-bit hash for a row's `Cell` slice plus column count.
#[inline]
pub(crate) fn hash_row_cells(cells: &[Cell], row_cols: usize) -> u64 {
    let mut h = FxHasher::new();
    row_cols.hash(&mut h);
    cells.hash(&mut h);
    h.finish()
}

/// Global rendering epoch key; any change invalidates both row cache generations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RowCacheEpochKey {
    pub metrics_revision: u64,
    pub palette_revision: u64,
    pub osc_colors_hash: u64,
    pub dim_factor_bits: u32,
    pub draw_background: bool,
    pub bold_is_bright: bool,
    pub embed_fills_in_grid: bool,
}

/// Pre-built terminal row stored in `RowPaintCache`.
///
/// Reusing the same `Rc<GridRow>` across frames preserves Rune's shaped `LaidRow`
/// and scroll-invariant `DrawnRow` GPU instance slice atany viewport vertical offset.
#[derive(Clone, Debug)]
pub struct CachedRow {
    /// Native Rune GPU `GridRow` holding narrow text, styled `Span`s, `TextDecoration`s,
    /// OSC 8 `Link`s, pinned wide/fallback `GridCell`s, and procedural vector `Shape`s.
    pub grid_row: Rc<GridRow>,
    /// Contiguous non-default cell background spans `(start_col, end_col, color)` used
    /// only when `BelowText` Kitty placements are active on the viewport so cell
    /// backgrounds render beneath `kitty_below_text` and above `kitty_below_bg`.
    pub bg_spans: Vec<(u16, u16, Color)>,
}

/// Two-generation bounded per-row `Rc<GridRow>` cache.
#[derive(Default)]
pub struct RowPaintCache {
    epoch: Option<RowCacheEpochKey>,
    current: HashMap<u64, CachedRow>,
    prev: HashMap<u64, CachedRow>,
    hits: u64,
    misses: u64,
}

impl RowPaintCache {
    /// Ensures the cache matches `epoch`, clearing both generations on mismatch.
    pub fn sync_epoch(&mut self, epoch: RowCacheEpochKey) {
        if self.epoch != Some(epoch) {
            self.current.clear();
            self.prev.clear();
            self.epoch = Some(epoch);
        }
    }

    /// Looks up a cached row by its 64-bit hash, promoting hits from `prev` to `current`.
    pub fn get(&mut self, hash: u64) -> Option<CachedRow> {
        if let Some(row) = self.current.get(&hash) {
            self.hits = self.hits.wrapping_add(1);
            return Some(row.clone());
        }
        if let Some(row) = self.prev.remove(&hash) {
            self.hits = self.hits.wrapping_add(1);
            self.insert(hash, row.clone());
            return Some(row);
        }
        self.misses = self.misses.wrapping_add(1);
        None
    }

    /// Inserts a newly built row, rotating generations when `current` reaches 256 entries.
    pub fn insert(&mut self, hash: u64, row: CachedRow) {
        if self.current.len() >= MAX_ROW_CACHE_ENTRIES {
            self.prev = std::mem::take(&mut self.current);
            if self.prev.len() > MAX_ROW_CACHE_ENTRIES {
                self.prev.clear();
            }
        }
        self.current.insert(hash, row);
    }

    /// Releases all cached rows (e.g., on hidden tab unmap).
    pub fn clear(&mut self) {
        self.current.clear();
        self.prev.clear();
    }

    /// Total cached `Rc<GridRow>` entries across both active and previous generations.
    #[must_use]
    pub fn len(&self) -> usize {
        self.current.len() + self.prev.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.current.is_empty() && self.prev.is_empty()
    }

    /// Returns `(hits, misses)` counters for diagnostics and unit tests.
    #[must_use]
    pub const fn stats(&self) -> (u64, u64) {
        (self.hits, self.misses)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::TextStyle;

    fn dummy_row() -> CachedRow {
        CachedRow {
            grid_row: Rc::new(GridRow::new(
                "hello",
                Vec::new(),
                TextStyle::new(13.0, 400.0),
            )),
            bg_spans: Vec::new(),
        }
    }

    #[test]
    fn two_generation_cache_promotes_and_bounds_entries() {
        let mut cache = RowPaintCache::default();
        let epoch = RowCacheEpochKey {
            metrics_revision: 1,
            palette_revision: 1,
            osc_colors_hash: 0,
            dim_factor_bits: 0.66_f32.to_bits(),
            draw_background: true,
            bold_is_bright: true,
            embed_fills_in_grid: true,
        };
        cache.sync_epoch(epoch);

        for i in 0..300u64 {
            cache.insert(i, dummy_row());
        }
        // Entry 200 rotated into `prev` and should still hit & promote into `current`.
        assert!(cache.get(200).is_some());
        assert!(cache.current.len() <= MAX_ROW_CACHE_ENTRIES);
        assert!(cache.prev.len() <= MAX_ROW_CACHE_ENTRIES);

        // Epoch change invalidates both generations.
        let mut next_epoch = epoch;
        next_epoch.palette_revision = 2;
        cache.sync_epoch(next_epoch);
        assert!(cache.get(200).is_none());
    }
}
