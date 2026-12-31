//! Step 18 window chrome widgets: Ptyxis-style `BoxxyTabOverview`, Rune `FrostedGlass`
//! backdrop, and `SidebarTab` / 889-palette `Colors` sidebar browser.

#![forbid(unsafe_code)]

pub mod sidebar_colors;
pub mod sidebar_resize;
pub mod tab_overview;

pub use sidebar_colors::{
    COLORS_PANE_KEY, ColorsSidebarState, PaletteAction, SIDEBAR_HEADER_ICONS_WIDTH, SIDEBAR_SLIDE,
    SidebarTab, window_sidebar_body_view, window_sidebar_header_view,
};
pub use sidebar_resize::{fit_sidebar_width, sidebar_resize_handle};
pub use tab_overview::{
    OVERVIEW_SCROLL_KEY, OverviewCard, TabOverviewAction, TabOverviewState, TabPlace,
    header_flight, overview_card_key, tab_flight, tab_overview_view,
};
