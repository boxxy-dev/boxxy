//! Native Rune MVU `AppWindow` shell, `BoxxyTabBar`, Smart Tab Naming,
//! Close Protection, Background Shells dialog, and multi-window tear-off.

#![forbid(unsafe_code)]

pub mod application_detector;
pub mod boxxy_news;
pub mod close_protection;
pub(crate) mod context_menu;
pub mod detached_sessions;
mod dialog_parts;
pub mod media;
pub mod notifications;
pub mod self_updater;
pub mod shell;
mod shell_overview;
mod shell_tabs;
mod shell_terminal;
pub mod shell_view;
pub mod store_bridge;
pub mod tab_bar;
pub mod tab_bell;
pub mod tab_menu;
pub mod tab_title;
pub mod toast_view;
pub mod update_dialog;
mod welcome_style;
pub mod whats_new;
pub mod whats_new_dialog;
pub mod whats_new_view;
pub mod widgets;
pub mod window_controls;

#[cfg(test)]
mod news_tests;
#[cfg(test)]
mod pane_drag_tests;
#[cfg(test)]
mod store_question_tests;
#[cfg(test)]
mod tab_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod toast_tests;

pub use application_detector::{
    ApplicationCategory, BELL_GPA_ICON, TabIndicatorKind, TerminalAppState, classify_executable,
    detect_application_state, is_prompt_helper_executable, is_shell_executable, is_ssh_executable,
    normalize_executable_name,
};
pub use boxxy_news::{
    BoxxyNewsAction, BoxxyNewsDialogState, BoxxyNewsEffect, boxxy_news_dialog_view,
    demo_boxxy_news_state,
};
pub use close_protection::{
    CloseDecision, CloseDialogState, CloseFlowGuard, CloseItem, CloseScope, CloseWork,
    close_dialog_view, decide_close, demo_close_work,
};
pub use detached_sessions::{
    BackgroundShellsAction, BackgroundShellsDialogState, background_shell_text,
    background_shells_dialog_view, background_shells_pill,
};
pub use dialog_parts::load_dialog_art;
pub use media::{
    SoundCue, SoundCuePlayer, WELCOME_DIALOG_HEIGHT, WELCOME_DIALOG_WIDTH, WelcomeAction,
    WelcomeDialogState, welcome_dialog_view,
};
pub use notifications::{
    CharacterAlert, ToastAction, ToastExitReason, ToastItem, ToastKind, ToastRegionState,
    demo_toast_region,
};
pub use self_updater::{SelfUpdateError, UpdateInfo, Updater, relaunch_args};
pub use shell::{
    AppWindowState, CONTENT_MIN_WIDTH, HEADERBAR_HEIGHT, SIDEBAR_DEFAULT_WIDTH, SIDEBAR_MAX_WIDTH,
    SIDEBAR_MIN_WIDTH, SIDEBAR_RESIZE_HANDLE_WIDTH, SIDEBAR_RESIZE_STEP, TornOffTab, WindowAction,
    WindowTab, app_window_view, app_window_view_with_tx, demo_window_state,
};
pub use store_bridge::{
    PendingAssetUpdateToast, WindowStoreSkillHost, WindowStoreThemeHost,
    auto_asset_updates_enabled, build_default_asset_update_registry, init_global_asset_updates,
    store_modal_overlay_view,
};
pub use tab_bar::{
    TAB_ADD_BTN_SIZE, TAB_HEIGHT, TAB_MAX_WIDTH, TAB_MIN_WIDTH, TAB_SCROLL_KEY, TEAR_OFF_DISTANCE,
    TabBarAction, TabBarState, TabDragPayload, TabDragState, TabMeta, tab_bar_view,
};
pub use tab_bell::{TabBell, deserves_bell};
pub use tab_menu::{TabColor, TabContextMenuState, TabMenuPlace, tab_context_menu_view};
pub use tab_title::{
    ParsedOscTitle, ResolvedTabTitle, TabTitleInput, parse_osc_title, resolve_tab_titles,
    resolve_tab_titles_for_host,
};
pub use toast_view::{asset_updates_toast_view, toast_region_view};
pub use update_dialog::{UpdateAction, UpdateOffer, update_dialog_view};
pub use whats_new::{
    ChangelogSummary, CommitEntry, CompareError, ContributorInfo, WHATS_NEW_PENDING_FILENAME,
    WhatsNewRange, fetch_changelog_summary, fetch_contributor_avatars, has_run_before,
    load_cached_summary, load_last_range, parse_simulate_update_range, save_last_summary,
    take_pending_range,
};
pub use whats_new_dialog::{
    ClawReader, WhatsNewAction, WhatsNewDialogState, WhatsNewEffect, demo_whats_new_state,
};
pub use whats_new_view::{RangeFields, whats_new_dialog_view};
pub use widgets::{
    COLORS_PANE_KEY, ColorsSidebarState, OVERVIEW_SCROLL_KEY, OverviewCard, PaletteAction,
    SidebarTab, TabOverviewAction, TabOverviewState, overview_card_key, tab_overview_view,
    window_sidebar_body_view, window_sidebar_header_view,
};
pub use window_controls::{WindowButtonLayout, WindowControlButton, window_controls_row};
