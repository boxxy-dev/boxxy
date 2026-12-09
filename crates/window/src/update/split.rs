use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;

use super::close_dialog::{CloseFlowGuard, CloseScope, ResolvedCloseAction, resolve_close_action};
use crate::state::{AppInput, AppWindowInner};

pub fn split_vertical(inner: &mut AppWindowInner) {
    if let Some(tab) = inner.active_tab() {
        tab.controller.split_vertical(None);
    }
}

pub fn split_horizontal(inner: &mut AppWindowInner) {
    if let Some(tab) = inner.active_tab() {
        tab.controller.split_horizontal(None);
    }
}

pub fn close_split(inner_ref: &Rc<RefCell<AppWindowInner>>, inner: &mut AppWindowInner) {
    if inner.close_in_flight.get() {
        return;
    }

    let Some(tab) = inner.active_tab() else {
        return;
    };

    // Closing the sole pane in a tab delegates to `AdwTabView::close_page` so it
    // follows the exact same close-protection and last-tab window-close pipeline.
    if tab.controller.pane_count() <= 1 {
        let page = inner.tab_view.page(tab.controller.widget());
        inner.tab_view.close_page(&page);
        return;
    }

    let Some(guard) = CloseFlowGuard::try_acquire(&inner.close_in_flight) else {
        return;
    };

    let tab_id = tab.id.clone();
    let controller = tab.controller.clone();
    let pane_id = controller.active_pane_id();
    let pids: Vec<u32> = controller.get_pane_pid(&pane_id).into_iter().collect();
    let pane_ids = HashSet::from([pane_id.clone()]);
    let active_claw_panes: Vec<_> = controller
        .get_active_claw_for_pane(&pane_id)
        .into_iter()
        .collect();
    let window = inner.window.clone();
    let tx = inner.tx.clone();
    let inner_clone = inner_ref.clone();

    gtk4::glib::spawn_future_local(async move {
        let _guard = guard;
        let action = resolve_close_action(
            &window,
            CloseScope::Pane,
            &pids,
            &pane_ids,
            active_claw_panes,
        )
        .await;

        if action == ResolvedCloseAction::Cancel || !controller.has_pane(&pane_id) {
            let _ = tx.send_blocking(AppInput::FocusActiveTerminal);
            return;
        }

        let (detach, daemon_alive) = match action {
            ResolvedCloseAction::DetachToBackground => (true, true),
            ResolvedCloseAction::Terminate { daemon_alive } => (false, daemon_alive),
            ResolvedCloseAction::Cancel => unreachable!(),
        };

        // If sibling split panes exited while the confirmation dialog was open,
        // closing this remaining pane finishes closing the enclosing tab.
        if controller.pane_count() <= 1 {
            if detach {
                controller.detach_on_close_sync().await;
            } else if daemon_alive {
                controller.terminate_on_close_sync().await;
            } else {
                controller.mark_closed_offline();
            }
            super::tabs::close_tab(&mut inner_clone.borrow_mut(), tab_id);
            if detach {
                let _ = tx.send(AppInput::RefreshDetachedSessions).await;
            }
            return;
        }

        if controller
            .close_pane_sync(&pane_id, detach, daemon_alive)
            .await
        {
            boxxy_sys_utils::schedule_idle_memory_trim(boxxy_sys_utils::DEFAULT_IDLE_TRIM_DELAY);
            if detach {
                let _ = tx.send(AppInput::RefreshDetachedSessions).await;
            }
        }
    });
}

pub fn toggle_maximize(inner: &mut AppWindowInner) {
    if let Some(tab) = inner.active_tab() {
        tab.controller.toggle_maximize();
    }
}

pub fn focus(inner: &mut AppWindowInner, direction: boxxy_terminal::Direction) {
    if let Some(tab) = inner.active_tab() {
        tab.controller.focus(direction);
    }
}

pub fn swap(inner: &mut AppWindowInner, direction: boxxy_terminal::Direction) {
    if let Some(tab) = inner.active_tab() {
        tab.controller.swap(direction);
    }
}

pub fn move_pane_to_split(
    inner: &mut AppWindowInner,
    source_pane_id: String,
    target_pane_id: String,
    direction: boxxy_terminal::Direction,
) {
    if source_pane_id == target_pane_id {
        return;
    }

    let Some(target_tab_idx) = inner
        .tabs
        .iter()
        .position(|t| t.controller.has_pane(&target_pane_id))
    else {
        return;
    };

    let Some(source_tab_idx) = inner
        .tabs
        .iter()
        .position(|t| t.controller.has_pane(&source_pane_id))
    else {
        return;
    };

    if source_tab_idx == target_tab_idx {
        inner.tabs[target_tab_idx].controller.move_pane_to_split(
            &source_pane_id,
            &target_pane_id,
            direction,
        );
        super::tabs::focus_active_terminal(inner);
        return;
    }

    let Some(extracted) = inner.tabs[source_tab_idx]
        .controller
        .take_pane(&source_pane_id)
    else {
        return;
    };

    inner.tabs[target_tab_idx]
        .controller
        .insert_pane_split(extracted, &target_pane_id, direction);

    let target_widget = inner.tabs[target_tab_idx].controller.widget().clone();
    let target_page = inner.tab_view.page(&target_widget);
    inner.tab_view.set_selected_page(&target_page);

    if inner.tabs[source_tab_idx].controller.pane_count() == 0 {
        let removed_tc = inner.tabs.remove(source_tab_idx);
        removed_tc.stop_working_anim();
        let src_page = inner.tab_view.page(removed_tc.controller.widget());
        inner.tab_view.close_page(&src_page);
    }

    super::tab_bar_sync::sync_tab_titles(inner);
    super::tabs::focus_active_terminal(inner);
}

pub fn drop_pane_on_tab(
    inner: &mut AppWindowInner,
    source_pane_id: String,
    target_page_key: usize,
) {
    let Some(target_tab_idx) = inner.tab_pos_by_widget_key(target_page_key) else {
        return;
    };

    if inner.tabs[target_tab_idx]
        .controller
        .has_pane(&source_pane_id)
    {
        return;
    }

    let target_pane_id = inner.tabs[target_tab_idx].controller.active_pane_id();
    move_pane_to_split(
        inner,
        source_pane_id,
        target_pane_id,
        boxxy_terminal::Direction::Right,
    );
}
