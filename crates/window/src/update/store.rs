use crate::state::{AppInput, AppWindowInner};

/// Opens the in-app **Boxxy Store** dialog (`Characters` and `Themes`), reusing any
/// already-open instance on this window instead of stacking duplicate modal sheets.
pub fn open_store_dialog(
    inner: &mut AppWindowInner,
    initial_tab: Option<&str>,
    focus_slug: Option<&str>,
) {
    if let Some(ref existing) = inner.open_store_dialog {
        if let Some(tab) = initial_tab {
            existing.set_visible_tab(tab);
        }
        if let Some(slug) = focus_slug {
            existing.focus_character(slug);
        }
        return;
    }

    let dialog = boxxy_store::BoxxyStoreDialog::new();
    if let Some(tab) = initial_tab {
        dialog.set_visible_tab(tab);
    }
    if let Some(slug) = focus_slug {
        dialog.focus_character(slug);
    }

    let tx_close = inner.tx.clone();
    dialog.connect_closed(move || {
        let _ = tx_close.send_blocking(AppInput::StoreClosed);
    });

    dialog.present(Some(&inner.window));
    inner.open_store_dialog = Some(dialog);
}

pub fn handle_store_closed(inner: &mut AppWindowInner) {
    inner.open_store_dialog = None;
    boxxy_sys_utils::schedule_idle_memory_trim(boxxy_sys_utils::DEFAULT_IDLE_TRIM_DELAY);
    notifications::flush_if_no_modal(inner);
    if !AppWindowInner::is_dialog_or_popover_open(&inner.window)
        && let Some(tc) = inner.active_tab()
    {
        tc.grab_focus();
    }
}

mod notifications {
    use crate::state::AppWindowInner;

    pub(super) fn flush_if_no_modal(inner: &mut AppWindowInner) {
        if !inner.has_modal_or_popover_open() {
            super::super::notifications::flush_deferred_daemon_notifications(inner);
        }
    }
}
