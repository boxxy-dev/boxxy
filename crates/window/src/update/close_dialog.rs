use boxxy_claw_protocol::{PendingTaskInfo, TaskType};
use gtk4::prelude::*;
use libadwaita as adw;
use libadwaita::prelude::*;
use std::cell::Cell;
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseDecision {
    Cancel,
    Terminate,
    RunInBackground,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseScope {
    Pane,
    Tab,
    Window,
}

impl CloseScope {
    #[must_use]
    pub const fn dialog_copy(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Pane => (
                "Close Pane?",
                "Put this session in the background to continue it later without needing to resume, or terminate it.",
                "Terminate",
            ),
            Self::Tab => (
                "Close Tab?",
                "Put this session in the background to continue it later without needing to resume, or terminate it.",
                "Terminate",
            ),
            Self::Window => (
                "Close Window?",
                "Put active sessions in the background to continue them later without needing to resume, or terminate them.",
                "Terminate All",
            ),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResolvedCloseAction {
    Cancel,
    Terminate { daemon_alive: bool },
    DetachToBackground,
}

/// RAII guard preventing overlapping close-inspection queries or stacked confirmation
/// dialogs on the same window.
pub struct CloseFlowGuard(Rc<Cell<bool>>);

impl CloseFlowGuard {
    #[must_use]
    pub fn try_acquire(flag: &Rc<Cell<bool>>) -> Option<Self> {
        if flag.replace(true) {
            None
        } else {
            Some(Self(flag.clone()))
        }
    }
}

impl Drop for CloseFlowGuard {
    fn drop(&mut self) {
        self.0.set(false);
    }
}

/// Pure policy resolver returning `Some(action)` when the close request can complete
/// without prompting, or `None` when the confirmation dialog must be presented.
#[must_use]
pub const fn decide_close_outcome(
    daemon_alive: bool,
    has_active_work: bool,
    pty_persistence: bool,
) -> Option<ResolvedCloseAction> {
    if !daemon_alive {
        return Some(ResolvedCloseAction::Terminate {
            daemon_alive: false,
        });
    }
    if !has_active_work {
        return Some(ResolvedCloseAction::Terminate { daemon_alive: true });
    }
    if pty_persistence {
        return Some(ResolvedCloseAction::DetachToBackground);
    }
    None
}

/// Unified close-protection orchestrator shared across pane close, tab close, and window close.
/// Queries `boxxy-agent` for running child processes and non-detached scheduled tasks, combines
/// them with active Claw agent claims, honors `pty_persistence`, and prompts when needed.
pub async fn resolve_close_action(
    window: &adw::ApplicationWindow,
    scope: CloseScope,
    pids: &[u32],
    pane_ids: &HashSet<String>,
    active_claw_panes: Vec<(String, String)>,
) -> ResolvedCloseAction {
    if pids.is_empty() && pane_ids.is_empty() && active_claw_panes.is_empty() {
        return ResolvedCloseAction::Terminate {
            daemon_alive: false,
        };
    }

    let agent = boxxy_terminal::get_agent().await;
    let daemon_alive = agent.is_daemon_alive().await;
    if !daemon_alive {
        return ResolvedCloseAction::Terminate {
            daemon_alive: false,
        };
    }

    let mut running_apps = Vec::new();
    for pid in pids {
        if let Ok(Ok(mut procs)) = tokio::time::timeout(
            Duration::from_millis(500),
            agent.get_running_processes(*pid),
        )
        .await
        {
            running_apps.append(&mut procs);
        } else {
            log::warn!("resolve_close_action: Timeout or error querying processes for PID {pid}");
        }
    }

    let pending_tasks: Vec<_> = if pane_ids.is_empty() {
        Vec::new()
    } else {
        agent
            .get_pending_tasks()
            .await
            .unwrap_or_default()
            .into_iter()
            .filter(|t| !t.is_detached && pane_ids.contains(&t.pane_id))
            .collect()
    };

    let has_active_work =
        !running_apps.is_empty() || !pending_tasks.is_empty() || !active_claw_panes.is_empty();
    let pty_persistence = boxxy_preferences::Settings::load().pty_persistence;
    if let Some(immediate) = decide_close_outcome(daemon_alive, has_active_work, pty_persistence) {
        return immediate;
    }

    let (heading, body, terminate_label) = scope.dialog_copy();
    match prompt_close_active_work(
        window,
        heading,
        body,
        terminate_label,
        running_apps,
        pending_tasks,
        active_claw_panes,
    )
    .await
    {
        CloseDecision::Cancel => ResolvedCloseAction::Cancel,
        CloseDecision::Terminate => ResolvedCloseAction::Terminate { daemon_alive: true },
        CloseDecision::RunInBackground => ResolvedCloseAction::DetachToBackground,
    }
}

/// Presents the unified 3-button close protection dialog (`Cancel`, `Terminate` / `Terminate All`,
/// `Run in Background`) listing active OS child processes, scheduled AI tasks, and active AI sessions.
pub async fn prompt_close_active_work(
    window: &adw::ApplicationWindow,
    heading: &str,
    body: &str,
    terminate_label: &str,
    running_apps: Vec<(u32, String)>,
    pending_tasks: Vec<PendingTaskInfo>,
    active_claw_panes: Vec<(String, String)>,
) -> CloseDecision {
    let dialog = adw::AlertDialog::builder()
        .heading(heading)
        .body(body)
        .build();

    let group = adw::PreferencesGroup::new();
    for (pid, comm) in running_apps {
        let row = adw::ActionRow::builder()
            .title(&comm)
            .subtitle(format!("Process {pid}"))
            .use_markup(false)
            .focusable(false)
            .build();
        group.add(&row);
    }

    let mut panes_with_tasks = HashSet::new();
    for task in pending_tasks {
        panes_with_tasks.insert(task.pane_id.clone());
        let type_str = match task.task_type {
            TaskType::Notification => "Reminder",
            TaskType::Command => "Scheduled Command",
            TaskType::Query => "Scheduled Query",
        };
        let agent_name = if task.character_name.is_empty() {
            "AI Agent"
        } else {
            &task.character_name
        };
        let row = adw::ActionRow::builder()
            .title(&task.payload)
            .subtitle(format!("{type_str} by {agent_name}"))
            .use_markup(false)
            .focusable(false)
            .build();
        group.add(&row);
    }

    for (pane_id, agent_name) in active_claw_panes {
        if !panes_with_tasks.contains(&pane_id) {
            let row = adw::ActionRow::builder()
                .title(&agent_name)
                .subtitle("Active AI Agent Session")
                .use_markup(false)
                .focusable(false)
                .build();
            group.add(&row);
        }
    }

    let scrolled = gtk4::ScrolledWindow::builder()
        .hscrollbar_policy(gtk4::PolicyType::Never)
        .vscrollbar_policy(gtk4::PolicyType::Automatic)
        .max_content_height(250)
        .propagate_natural_height(true)
        .child(&group)
        .build();

    let extra_vbox = gtk4::Box::new(gtk4::Orientation::Vertical, 16);
    extra_vbox.set_width_request(440);
    extra_vbox.append(&scrolled);

    let actions_row = gtk4::Box::new(gtk4::Orientation::Horizontal, 10);
    actions_row.set_homogeneous(true);

    let cancel_btn = gtk4::Button::builder()
        .label("Cancel")
        .height_request(38)
        .build();
    let terminate_btn = gtk4::Button::builder()
        .label(terminate_label)
        .css_classes(["destructive-action"])
        .height_request(38)
        .build();
    let bg_btn = gtk4::Button::builder()
        .label("Run in Background")
        .css_classes(["suggested-action"])
        .height_request(38)
        .build();

    let chosen = Rc::new(Cell::new(CloseDecision::Cancel));
    {
        let c = chosen.clone();
        let d = dialog.downgrade();
        cancel_btn.connect_clicked(move |_| {
            c.set(CloseDecision::Cancel);
            if let Some(dlg) = d.upgrade() {
                dlg.close();
            }
        });
    }
    {
        let c = chosen.clone();
        let d = dialog.downgrade();
        terminate_btn.connect_clicked(move |_| {
            c.set(CloseDecision::Terminate);
            if let Some(dlg) = d.upgrade() {
                dlg.close();
            }
        });
    }
    {
        let c = chosen.clone();
        let d = dialog.downgrade();
        bg_btn.connect_clicked(move |_| {
            c.set(CloseDecision::RunInBackground);
            if let Some(dlg) = d.upgrade() {
                dlg.close();
            }
        });
    }

    actions_row.append(&cancel_btn);
    actions_row.append(&terminate_btn);
    actions_row.append(&bg_btn);
    extra_vbox.append(&actions_row);

    dialog.set_extra_child(Some(&extra_vbox));

    let _ = dialog.choose_future(Some(window)).await;
    chosen.get()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decide_close_outcome_covers_daemon_idle_persistence_and_prompt_matrix() {
        // Offline daemon never prompts, even if local state recorded active work or persistence.
        assert_eq!(
            decide_close_outcome(false, true, false),
            Some(ResolvedCloseAction::Terminate {
                daemon_alive: false
            })
        );
        assert_eq!(
            decide_close_outcome(false, true, true),
            Some(ResolvedCloseAction::Terminate {
                daemon_alive: false
            })
        );

        // Idle pane/tab/window terminates cleanly even when `pty_persistence` is enabled.
        assert_eq!(
            decide_close_outcome(true, false, false),
            Some(ResolvedCloseAction::Terminate { daemon_alive: true })
        );
        assert_eq!(
            decide_close_outcome(true, false, true),
            Some(ResolvedCloseAction::Terminate { daemon_alive: true })
        );

        // Active work detaches automatically when `pty_persistence` is enabled.
        assert_eq!(
            decide_close_outcome(true, true, true),
            Some(ResolvedCloseAction::DetachToBackground)
        );

        // Active work without `pty_persistence` requires user confirmation (`None`).
        assert_eq!(decide_close_outcome(true, true, false), None);
    }

    #[test]
    fn close_flow_guard_prevents_reentrant_acquisition_and_resets_on_drop() {
        let flag = Rc::new(Cell::new(false));
        let guard = CloseFlowGuard::try_acquire(&flag).expect("first acquire should succeed");
        assert!(flag.get());
        assert!(
            CloseFlowGuard::try_acquire(&flag).is_none(),
            "overlapping close flow must be rejected while guard is alive"
        );
        drop(guard);
        assert!(!flag.get());
        assert!(
            CloseFlowGuard::try_acquire(&flag).is_some(),
            "subsequent close flow must succeed after guard drops"
        );
    }

    #[test]
    fn close_scope_dialog_copy_matches_pane_tab_and_window_labels() {
        assert_eq!(CloseScope::Pane.dialog_copy().0, "Close Pane?");
        assert_eq!(CloseScope::Pane.dialog_copy().2, "Terminate");
        assert_eq!(CloseScope::Tab.dialog_copy().0, "Close Tab?");
        assert_eq!(CloseScope::Tab.dialog_copy().2, "Terminate");
        assert_eq!(CloseScope::Window.dialog_copy().0, "Close Window?");
        assert_eq!(CloseScope::Window.dialog_copy().2, "Terminate All");
    }
}
