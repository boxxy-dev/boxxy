//! Shared terminal and pane event types routed between panes, tabs, and windows.

#![forbid(unsafe_code)]

use crate::split_tree::Direction;

#[derive(Debug, Clone)]
pub struct TerminalInit {
    pub id: String,
    pub working_dir: Option<String>,
    pub spawn_intent: Option<String>,
    pub reattach_pid: Option<u32>,
    pub command: Option<Vec<String>>,
    pub hold: bool,
}

#[derive(Debug, Clone)]
pub struct TerminalEvent {
    pub id: String,
    pub kind: TerminalEventKind,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TerminalProposal {
    None,
    Command(String),
    Bookmark(String, String, Vec<String>),
    FileWrite(String, String),
    FileDelete(String),
    KillProcess(u32, String),
    GetClipboard,
    SetClipboard(String),
}

#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
pub enum TerminalEventKind {
    TitleChanged(String),
    DirectoryChanged(String),
    Exited(i32),
    BellRung,
    Osc133A,
    Osc133B,
    Osc133C,
    Osc133D(String, Option<i32>),
    ClawEvent(String, boxxy_claw_protocol::ClawEngineEvent),
    FocusClawSidebar,
    OpenModelSelection(Option<String>),
    PaneFocused(String),
    ForegroundProcessChanged(String),
    AltScreenChanged(bool),
    Notification(String),
    DaemonNotification(Box<boxxy_claw_protocol::DaemonNotification>),
    RestoreDetached(u32, String),
    DetachedSessionsChanged(Vec<boxxy_agent::ipc::pty::DetachedSessionInfo>),
    SpawnCharacter(String, String),
    ContinueCharacterSession {
        holder_id: String,
        session_id: String,
        character_id: String,
        cwd: String,
    },
    ClawStateChanged(bool, bool),
    MovePaneToSplit {
        source_pane_id: String,
        target_pane_id: String,
        direction: Direction,
    },
    ZoomIn,
    ZoomOut,
    ResetZoom,
}

#[derive(Debug, Clone)]
pub struct PaneInit {
    pub id: String,
    pub working_dir: Option<String>,
    pub spawn_intent: Option<String>,
    pub reattach_pid: Option<u32>,
    pub layout_tag: Option<String>,
    pub command: Option<Vec<String>>,
    pub hold: bool,
}

#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
pub enum PaneOutput {
    Focused(String),
    Exited(String, i32),
    TitleChanged(String, String),
    DirectoryChanged(String, String),
    BellRung(String),
    Osc133A(String),
    Osc133B(String),
    Osc133C(String),
    Osc133D(String, Option<i32>),
    ClawEvent(String, boxxy_claw_protocol::ClawEngineEvent),
    FocusClawSidebar(String),
    OpenModelSelection(String, Option<String>),
    RequestFocus(String),
    ForegroundProcessChanged(String, String),
    AltScreenChanged(String, bool),
    Notification(String, String),
    ClawStateChanged(String, bool, bool),
    MovePaneToSplit {
        source_pane_id: String,
        target_pane_id: String,
        direction: Direction,
    },
    ZoomIn,
    ZoomOut,
    ResetZoom,
}
