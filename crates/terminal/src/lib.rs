//! Multi-pane terminal lifecycle, `AgentManager` D-Bus router, lazy pane overlays,
//! and recursive binary `SplitTree` on Rune.

#![forbid(unsafe_code)]

use std::env;
use std::future::Future;
use std::pin::Pin;
use std::sync::{LazyLock, OnceLock};

use tokio::sync::broadcast;

pub mod agent_manager;
pub mod app_menu;
pub mod events;
pub mod pane;
pub mod preview;
pub mod search_bar;
pub mod split_tree;

#[cfg(test)]
mod tests;

pub use agent_manager::{
    AgentConnection, AgentManager, DbusClawEnvironment, PendingCaptureGuard, SignalRouter,
    SubscriptionGuard,
};
pub use app_menu::{
    APP_MENU_WIDTH, AppMenuAction, AppMenuContext, AppMenuState, AppMenuSurface, app_menu_view,
};
pub use boxxy_agent::ipc::pty::DetachedSessionInfo;
pub use events::{
    PaneInit, PaneOutput, TerminalEvent, TerminalEventKind, TerminalInit, TerminalProposal,
};
pub use pane::claw::{
    ClawEffect, ClawPaneState, ClawPrompt, ClawSession, Companion, OpenGoal, OpenOutcome,
    OpenRequest, Outgoing, PickerSources, announce_settings_changed, open_session, reduce,
    run_outbox,
};
pub use pane::close::{CloseFate, ClosedPane};
pub use pane::view::{PaneRenderContext, terminal_pane_view, terminal_pane_view_with_tx};
pub use pane::{
    Osc94Progress, OsdState, PaneAction, PaneAuxUi, PaneDragPayload, PaneShaderState, PaneState,
    PaneViAsyncOp, PassiveClawBadge, RunningCommand, TERMINAL_SCROLLBAR_HOLD_SECS,
    WAKE_TERMINAL_SCROLLBAR, new_pane_id, open_uri_or_path_with_tx, set_shader_on_battery_cached,
};
pub use preview::{
    MediaKind, MediaPreviewState, classify_media_uri, media_preview_card, normalize_file_uri,
    resolve_local_path,
};
pub use search_bar::{SearchBarAction, SearchBarKeyEffect, SearchBarState, search_bar_view};
pub use split_tree::{
    ActivePaneDrag, Direction, DividerRect, ExtractedPane, MAX_SPLIT_RATIO, MIN_SPLIT_RATIO,
    PaneRect, SPLIT_DIVIDER_THICKNESS, SplitNode, SplitOrientation, SplitTree, TabAction,
    TabTerminalState, parse_layout_tag, tab_preview_view, tab_terminal_view,
    tab_terminal_view_with_tx,
};

/// Global broadcast channel — every terminal tab writes here;
/// every window subscribes and filters by the IDs it owns.
pub static TERMINAL_EVENT_BUS: LazyLock<broadcast::Sender<TerminalEvent>> = LazyLock::new(|| {
    let (tx, _) = broadcast::channel(100);
    tx
});

/// Process-wide singleton `AgentManager` connected to the session D-Bus daemon.
pub static AGENT_MANAGER: tokio::sync::OnceCell<AgentManager> = tokio::sync::OnceCell::const_new();

type AgentEnsureHook =
    Box<dyn Fn() -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>> + Send + Sync>;

static AGENT_ENSURE_HOOK: OnceLock<AgentEnsureHook> = OnceLock::new();

/// Registers the startup hook (e.g. `ensure_agent_running`) that must complete
/// before [`get_agent`] initializes the D-Bus [`AgentManager`]. If it fails, the next call for the
/// agent runs it again.
pub fn register_agent_ensure_hook<F, Fut>(hook: F)
where
    F: Fn() -> Fut + Send + Sync + 'static,
    Fut: Future<Output = anyhow::Result<()>> + Send + 'static,
{
    let _ = AGENT_ENSURE_HOOK.set(Box::new(move || Box::pin(hook())));
}

/// Returns the process-wide [`AgentManager`], invoking any registered ensure hook first.
pub async fn get_agent() -> &'static AgentManager {
    try_get_agent()
        .await
        .expect("Failed to initialize AgentManager")
}

/// [`get_agent`] for callers that can report a missing daemon. A later call tries again.
pub async fn try_get_agent() -> anyhow::Result<&'static AgentManager> {
    AGENT_MANAGER
        .get_or_try_init(|| async {
            if let Some(hook) = AGENT_ENSURE_HOOK.get() {
                hook().await?;
            }
            AgentManager::new().await
        })
        .await
}

/// Resolves the host user's preferred login shell (Flatpak-host-aware).
#[must_use]
pub fn get_host_shell() -> String {
    let username = env::var("USER")
        .or_else(|_| env::var("LOGNAME"))
        .unwrap_or_default();

    if !username.is_empty()
        && let Ok(out) = std::process::Command::new("flatpak-spawn")
            .args(["--host", "getent", "passwd", &username])
            .output()
        && let Ok(line) = String::from_utf8(out.stdout)
    {
        let fields: Vec<&str> = line.trim().split(':').collect();
        if fields.len() >= 7 {
            return fields[6].to_string();
        }
    }

    env::var("SHELL").unwrap_or_else(|_| "/bin/bash".into())
}

/// Builds a deterministic 4-pane demo [`TabTerminalState`] for headless visual verification
/// (`--scene split-tree` / `--snap`).
#[must_use]
pub fn demo_split_tree_tab(
    with_search_bar: bool,
    with_drop_preview: Option<Direction>,
) -> TabTerminalState {
    let mut p1 =
        PaneState::new_with_render_state("pane-1", boxxy_vte::view::demo_terminal_fixture(58, 12));
    p1.passive_badge.visible = true;
    p1.passive_badge.character_name = Some("Niko".to_string());
    p1.passive_badge.character_hex = Some("#7ec868".to_string());
    p1.osd.progress = Osc94Progress::Normal(0.68);
    if with_search_bar {
        p1.open_search_bar();
        p1.apply_search_action(SearchBarAction::QueryChanged("boxxy".to_string()));
        if let Some(ref mut aux) = p1.aux {
            aux.search_bar.match_summary = Some((1, 3));
        }
    }

    let mut p2 =
        PaneState::new_with_render_state("pane-2", boxxy_vte::view::demo_terminal_fixture(58, 12));
    p2.passive_badge.visible = true;
    p2.passive_badge.lazy_error = true;
    p2.osd.vi_badge = Some("VI NORMAL".to_string());

    let p3 =
        PaneState::new_with_render_state("pane-3", boxxy_vte::view::demo_terminal_fixture(58, 12));
    let mut p4 =
        PaneState::new_with_render_state("pane-4", boxxy_vte::view::demo_terminal_fixture(58, 12));
    p4.set_resize_osd(58, 12);

    let mut tab = TabTerminalState::new("demo-tab", p1);
    tab.split_pane("pane-1", Direction::Right, p2);
    tab.split_pane("pane-1", Direction::Down, p3);
    tab.split_pane("pane-2", Direction::Down, p4);
    tab.focus_pane("pane-1");

    if let Some(dir) = with_drop_preview {
        tab.start_pane_drag(PaneDragPayload {
            pane_id: "pane-3".to_string(),
            tab_id: "demo-tab".to_string(),
        });
        tab.update_pane_drag_hover("pane-2".to_string(), dir);
    }

    tab
}
