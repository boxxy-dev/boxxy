//! `boxxy-claw-ui`: Virtualized `TurnTrace` conversation timeline (`El::virtual_rows`),
//! trailing FIFO follow-up prompt queue rows, and 3-row `ClawSidebar` with multi-round
//! interval stopwatch cards.

#![forbid(unsafe_code)]

pub mod character_style;
pub mod live_turn;
pub mod sidebar;
pub mod timeline;
pub mod trace;

#[cfg(test)]
mod tests;

pub use character_style::{prettify_character_name, resolve_character_display_name};
pub use sidebar::{
    ClawSidebarState, McpServerRow, SidebarAction, SidebarAgent, SidebarModels, claw_sidebar_view,
    commands::{CommandAction, demo_commands, has_running_command},
    demo_sidebar_state,
    history::{HistoryFilter, HistoryState},
    past_session_card_view, past_session_menu_view,
    past_sessions::{
        OtherCharacter, PastSessionAction, PastSessionItem, SessionGroup, SessionMenu,
        SessionStatus, SessionUse, session_menu_button, session_menu_view,
    },
    tasks::{TaskAction, has_running_task},
};
pub use timeline::{
    ConversationTimelineState, Disclosure, LiveTurnState, QueuedPromptRow, QueuedRowStatus, RowId,
    TimelineAction, TimelineEffect, TimelineRow, ViewerPart, timeline_scroll_key,
    virtual_conversation_view,
};
