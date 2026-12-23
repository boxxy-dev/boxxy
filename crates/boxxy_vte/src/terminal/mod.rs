pub mod backend;
pub mod headless;
pub mod kitty_layout;
pub mod matcher;
pub mod vi_controller;

#[cfg(test)]
mod prompt_resize_tests;

pub use backend::{ProxyAgentPty, RuneEventProxy, RuneWaker, TerminalBackend, encode_paste_bytes};
pub use headless::{HeadlessEventLog, HeadlessTerminal};
pub use kitty_layout::{
    KITTY_UNICODE_PLACEHOLDER, KITTY_Z_BELOW_BG_THRESHOLD, KittyLayer, KittyRect,
    ResolvedKittyQuad, coalesce_kitty_quads, compute_kitty_draw_rects, resolve_layer_quads,
};
pub use matcher::{MatchRule, builtin_match_regexes, match_row_cells};
pub use vi_controller::{ViCommand, ViController, ViModeStatus, ViVisualKind};
