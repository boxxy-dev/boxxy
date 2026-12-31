//! Native Rune Command Palette (`Ctrl+Shift+P`) with tiered lexical + `frizbee` SIMD fuzzy
//! scoring, live `boxxy-keybindings` shortcut badges, and virtualized row rendering.

#![forbid(unsafe_code)]

pub mod catalog;
pub mod palette;
pub mod search;

pub use catalog::{
    CommandItem, CommandKind, EXECUTE_BOOKMARK_ACTION, OPEN_CONVERSATION_ACTION,
    OPEN_PREFERENCES_PAGE_ACTION, PREFERENCES_CATEGORIES, PreferencesCategorySpec,
    builtin_commands,
};
pub use palette::{
    CommandActivation, CommandPaletteAction, CommandPaletteState, command_palette_view,
};
pub use search::{IndexedEntry, normalize_for_search, ranked_visible_indices, score_entries};

#[cfg(test)]
mod tests;
