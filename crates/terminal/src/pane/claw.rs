use super::PaneInner;
use crate::PaneOutput;
use boxxy_claw_protocol::{AgentStatus, ClawEngineEvent, ClawMessage, SessionUsage};
use boxxy_claw_widget::{ClawIndicator, MsgBarComponent, TerminalOverlay, spawn_dispatch};
use gtk4 as gtk;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

#[allow(clippy::too_many_arguments)]
pub(super) fn spawn_intent_bootstrap(
    inner: &Rc<RefCell<PaneInner>>,
    id: String,
    claw_sender: async_channel::Sender<ClawMessage>,
    event_tx: async_channel::Sender<ClawEngineEvent>,
    msg_bar: Rc<MsgBarComponent>,
    callback: std::sync::Arc<dyn Fn(PaneOutput) + Send + Sync + 'static>,
    intent: String,
    is_claw_active: Rc<Cell<bool>>,
    is_pinned: Rc<Cell<bool>>,
    is_web_search: Rc<Cell<bool>>,
    is_vibe: Rc<Cell<bool>>,
    session_status: Rc<RefCell<AgentStatus>>,
    claw_indicator: ClawIndicator,
) {
    let inner_weak = Rc::downgrade(inner);

    // Wait for PID to ensure PTY is ready, then claim an available character.
    gtk::glib::spawn_future_local(async move {
        let mut check_count = 0;
        loop {
            let Some(inner_rc) = inner_weak.upgrade() else {
                return;
            };
            let has_pid = inner_rc.borrow().pid.is_some();
            drop(inner_rc);
            if has_pid {
                break;
            }
            check_count += 1;
            if check_count > 50 {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }

        let Some(inner_rc) = inner_weak.upgrade() else {
            return;
        };
        let (pane, cwd, session_id_ref, claw_sub_ref) = {
            let inner_borrow = inner_rc.borrow();
            (
                inner_borrow.terminal.clone(),
                inner_borrow.working_dir.clone().unwrap_or_default(),
                inner_borrow.session_id.clone(),
                inner_borrow.claw_subscription.clone(),
            )
        };

        let snapshot = pane.get_text_snapshot(100, 0).await.unwrap_or_default();

        if session_id_ref.lock().await.is_none()
            && let Some(chosen) =
                boxxy_claw_protocol::characters::find_first_available_character(Some(&id))
        {
            let agent = crate::get_agent().await;
            if let Ok((sid, sub_guard)) = agent
                .create_claw_session_with_sender(id.clone(), chosen.config.id, event_tx)
                .await
                && !sid.is_empty()
            {
                *claw_sub_ref.lock() = Some(sub_guard);
                *session_id_ref.lock().await = Some(sid.clone());
                is_claw_active.set(true);
                *session_status.borrow_mut() = AgentStatus::Waiting;
                claw_indicator.set_visible(true);
                msg_bar.update_ui(
                    AgentStatus::Waiting,
                    is_pinned.get(),
                    is_web_search.get(),
                    is_vibe.get(),
                );
                callback(PaneOutput::ClawStateChanged(id, true, false));
                let _ = agent
                    .post_claw_message(sid.clone(), ClawMessage::Initialize)
                    .await;
                let _ = agent
                    .post_claw_message(
                        sid,
                        ClawMessage::UserMessage {
                            message: intent,
                            snapshot,
                            cwd,
                            image_attachments: vec![],
                            image_attachment_meta: vec![],
                        },
                    )
                    .await;
                return;
            }
        }

        let _ = claw_sender
            .send(ClawMessage::UserMessage {
                message: intent,
                snapshot,
                cwd,
                image_attachments: vec![],
                image_attachment_meta: vec![],
            })
            .await;
    });
}

#[allow(clippy::too_many_arguments)]
pub(super) fn mount_claw_drawer(
    widget: &gtk::Overlay,
    host: Rc<dyn crate::ClawHost>,
    id: String,
    claw_rx: async_channel::Receiver<ClawEngineEvent>,
    msg_bar: Rc<MsgBarComponent>,
    session_usage: Rc<Cell<SessionUsage>>,
    is_pinned: Rc<Cell<bool>>,
    is_web_search: Rc<Cell<bool>>,
    is_vibe: Rc<Cell<bool>>,
    session_status: Rc<RefCell<AgentStatus>>,
    agent_name: Rc<RefCell<String>>,
    claw_indicator: &ClawIndicator,
    pending_character: Rc<RefCell<String>>,
    pending_tasks: Rc<RefCell<Vec<boxxy_claw_protocol::ScheduledTask>>>,
) -> TerminalOverlay {
    let claw_popover = TerminalOverlay::new(
        claw_indicator.clone(),
        msg_bar.clone(),
        host.clone(),
        pending_character,
    );

    // Keep the top-right badge stacked above the drawer overlay inside `GtkOverlay`.
    let badge = claw_indicator.badge();
    if gtk::prelude::WidgetExt::parent(badge).is_some() {
        widget.remove_overlay(badge);
    }
    widget.add_overlay(claw_popover.widget());
    widget.add_overlay(badge);

    // Hide the small top-right badge while the drawer is open — the indicator
    // pill inside the drawer already shows the same info.
    let indicator_for_notify = claw_indicator.clone();
    claw_popover
        .widget()
        .connect_reveal_child_notify(move |rev| {
            indicator_for_notify.set_drawer_open(rev.reveals_child());
        });

    spawn_dispatch(
        claw_rx,
        host,
        claw_popover.clone(),
        claw_indicator.clone(),
        msg_bar,
        id,
        session_status,
        is_pinned,
        is_web_search,
        is_vibe,
        agent_name,
        session_usage,
        pending_tasks,
    );

    claw_popover
}
