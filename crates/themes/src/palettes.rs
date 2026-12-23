//! Pre-compiled 889 terminal ANSI palettes (`resources/palettes/*.toml`) with zero-I/O
//! discovery, lookup, and zero-per-item-allocation search filtering.

/// Foreground, background, cursor, and 16-color ANSI table for one scheme variant (light or dark).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PaletteVariantStatic {
    pub background: &'static str,
    pub foreground: &'static str,
    pub cursor: &'static str,
    pub colors: [&'static str; 16],
}

/// A compiled terminal ANSI palette entry from `resources/palettes/*.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParsedPaletteStatic {
    pub name: &'static str,
    pub id: &'static str,
    pub light: PaletteVariantStatic,
    pub dark: PaletteVariantStatic,
}

pub type Palette = PaletteVariantStatic;
pub type ParsedPalette = ParsedPaletteStatic;

// Include the pre-compiled 889 terminal palettes array (`THEMES`).
include!(concat!(env!("OUT_DIR"), "/generated_themes.rs"));

/// Zero-allocation case-insensitive ASCII substring check.
#[inline]
fn contains_ignore_ascii_case(haystack: &str, needle: &str) -> bool {
    let h = haystack.as_bytes();
    let n = needle.as_bytes();
    if n.is_empty() {
        return true;
    }
    if n.len() > h.len() {
        return false;
    }
    h.windows(n.len()).any(|w| w.eq_ignore_ascii_case(n))
}

/// Returns all pre-compiled terminal ANSI palettes (alphabetically by display name).
#[must_use]
pub fn list_palettes() -> Vec<ParsedPaletteStatic> {
    THEMES.to_vec()
}

/// Filters all 889 compiled terminal ANSI palettes by case-insensitive query without allocating
/// per-palette strings.
///
/// Whitespace- or hyphen-separated query tokens are matched conjunctive (`AND`) against each
/// palette's display `name` and slug `id`, so `"catppuccin mocha"`, `"adventure-time"`, and
/// `"Adventure Time"` all resolve cleanly in a single pass.
#[must_use]
pub fn filter_palettes(query: &str) -> Vec<ParsedPaletteStatic> {
    let trimmed = query.trim();
    if trimmed.is_empty() {
        return THEMES.to_vec();
    }

    // Fast single-pass scan without per-item heap allocation.
    THEMES
        .iter()
        .copied()
        .filter(|p| {
            contains_ignore_ascii_case(p.name, trimmed)
                || contains_ignore_ascii_case(p.id, trimmed)
                || trimmed
                    .split(|c: char| c.is_whitespace() || c == '-')
                    .filter(|tok| !tok.is_empty())
                    .all(|tok| {
                        contains_ignore_ascii_case(p.name, tok)
                            || contains_ignore_ascii_case(p.id, tok)
                    })
        })
        .collect()
}

/// Loads a palette by exact or normalized display name stored in settings (e.g. `"Dracula"`,
/// `"Adventure Time"`). Returns `None` for `""` / `"System"` / `"none"`.
#[must_use]
pub fn load_palette(name: &str) -> Option<ParsedPaletteStatic> {
    let trimmed = name.trim();
    match trimmed {
        "" | "System" | "system" | "none" => return None,
        _ => {}
    }

    // 1. Direct match by exact id or name (zero allocation).
    if let Some(p) = THEMES.iter().find(|p| p.id == trimmed || p.name == trimmed) {
        return Some(*p);
    }

    // 2. Case-insensitive exact match by id or name (zero allocation).
    if let Some(p) = THEMES
        .iter()
        .find(|p| p.id.eq_ignore_ascii_case(trimmed) || p.name.eq_ignore_ascii_case(trimmed))
    {
        return Some(*p);
    }

    // 3. Normalized fallback for legacy hyphen/space differences (e.g. "adventure-time" <-> "Adventure Time").
    let target = trimmed.to_lowercase().replace('-', " ");
    THEMES
        .iter()
        .find(|p| {
            p.id.to_lowercase().replace('-', " ") == target
                || p.name.to_lowercase().replace('-', " ") == target
        })
        .copied()
}
