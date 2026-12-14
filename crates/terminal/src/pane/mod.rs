use boxxy_preferences::Settings;
use boxxy_themes::Palette;
use gtk4 as gtk;
use gtk4::prelude::*;
use gtk4::{gdk, gio, glib, pango};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

use crate::search_bar::SearchBarComponent;
use boxxy_claw_widget::MsgBarComponent;
use boxxy_vte::terminal::TerminalWidget;

use crate::is_flatpak;
use crate::{PaneInit, PaneOutput};

use boxxy_claw_protocol::*;
use boxxy_claw_widget::ClawIndicator;
use boxxy_claw_widget::{OverlayMode, TerminalOverlay};

pub mod app_menu;
mod claw;
mod claw_host;
mod events;
pub mod gestures;
pub(crate) mod preview;
mod session;
pub(crate) mod shaders;
mod spawn;
mod ui;

pub(crate) use claw_host::PaneClawHost;

pub type PendingDiagnosis = Rc<RefCell<Option<(String, crate::TerminalProposal)>>>;
type PaneCallback = std::sync::Arc<dyn Fn(PaneOutput) + Send + Sync + 'static>;

#[derive(Clone)]
pub(super) struct MountedClawUi {
    pub popover: TerminalOverlay,
    pub msg_bar: Rc<MsgBarComponent>,
}

const fn is_actionable_claw_msg(msg: &ClawMessage) -> bool {
    matches!(
        msg,
        ClawMessage::ClawQuery { .. }
            | ClawMessage::UserMessage { .. }
            | ClawMessage::BtwQuery { .. }
            | ClawMessage::ResumeSession { .. }
            | ClawMessage::Initialize
            | ClawMessage::RequestLazyDiagnosis
    )
}

#[derive(Clone)]
pub struct TerminalPaneComponent {
    widget: gtk::Overlay,
    pub(super) inner: Rc<RefCell<PaneInner>>,
    search_bar: Rc<RefCell<Option<Rc<SearchBarComponent>>>>,
    app_menu: Rc<RefCell<Option<app_menu::AppMenuComponent>>>,
    pub(super) claw_ui: Rc<RefCell<Option<MountedClawUi>>>,
    mounted_event_tx: Rc<RefCell<Option<async_channel::Sender<ClawEngineEvent>>>>,
    pending_character: Rc<RefCell<String>>,
    pub(super) claw_indicator: ClawIndicator,

    pending_sleep_diagnosis: PendingDiagnosis,
    pub(super) claw_sender: async_channel::Sender<ClawMessage>,

    pub is_claw_active: Rc<Cell<bool>>,
    pub session_status: Rc<RefCell<AgentStatus>>,
    pub is_pinned: Rc<Cell<bool>>,
    pub(super) is_web_search: Rc<Cell<bool>>,
    pub(super) is_vibe: Rc<Cell<bool>>,
    pub(super) agent_name: Rc<RefCell<String>>,
    pub session_usage: Rc<Cell<SessionUsage>>,
    pending_tasks: Rc<RefCell<Vec<ScheduledTask>>>,
}

impl Drop for PaneInner {
    fn drop(&mut self) {
        crate::unregister_live_pane(&self.id);
        // Close per-pane channels immediately so `spawn_dispatch` and the
        // UI-to-agent forwarder task exit right away.
        self.claw_event_tx.close();
        if let Some(ref tx) = *self.mounted_event_tx.borrow() {
            tx.close();
        }
        self.claw_msg_tx.close();
        self.process_subscriptions.clear();
        *self.claw_subscription.lock() = None;

        if self.already_handled_close {
            self.terminal.detach_pty();
            return;
        }

        // Read the live setting here rather than snapshotting at spawn time so
        // toggling persistence in Preferences takes effect on the very next close.
        let persist = Settings::load().pty_persistence && !self.force_terminate_on_close;

        let session_arc = self.session_id.clone();
        let pane_id = self.id.clone();
        glib::spawn_future_local(async move {
            let sid = session_arc.lock().await.take();
            let agent = crate::get_agent().await;
            if sid.is_some() {
                if persist {
                    let _ = agent.detach_holder(pane_id).await;
                } else {
                    let _ = agent.release_holder(pane_id).await;
                }
            } else if !persist {
                let _ = agent.unregister_workspace_pane(pane_id).await;
            }
        });

        let Some(pid) = self.pid else {
            self.terminal.detach_pty();
            return;
        };

        if persist {
            log::info!(
                "PaneInner dropping (pid={pid}): pty_persistence on → detaching into daemon"
            );
            let snapshot = self.export_snapshot_with_title();
            self.terminal.detach_pty();
            glib::spawn_future_local(async move {
                let agent = crate::get_agent().await;
                let _ = agent.set_persistence(pid, true).await;
                match agent.detach_with_snapshot(pid, snapshot).await {
                    Ok(1) => log::info!("pid={pid} detached into background"),
                    Ok(0) => log::info!(
                        "pid={pid} terminated (unexpectedly — persistence may be off on daemon)"
                    ),
                    Ok(3) => {
                        log::warn!("pid={pid} detached without buffer (daemon has no stored FD)")
                    }
                    Ok(code) => log::debug!("pid={pid} detach returned code {code}"),
                    Err(e) => log::warn!("pid={pid} detach failed: {e}"),
                }
            });
        } else {
            log::info!("PaneInner dropping (pid={pid}): killing process group");
            self.terminal.detach_pty();
            glib::spawn_future_local(async move {
                let agent = crate::get_agent().await;
                let _ = agent.set_persistence(pid, false).await;
                let _ = agent.signal_process_group(pid, 15).await;
            });
        }
    }
}

pub(crate) struct PaneInner {
    pub terminal: TerminalWidget,
    pub(super) scrolled_window: gtk::ScrolledWindow,
    pub(crate) shader_compositor: boxxy_shaders::gpu::ShaderCompositor,
    pub(super) shader_agent_name: Rc<RefCell<String>>,
    pub(super) shader_session_status: Rc<RefCell<AgentStatus>>,
    pub(super) working_dir: Option<String>,
    pub(super) last_title: Option<String>,
    pub(super) foreground_process: Option<String>,
    pub id: String,
    pub(super) layout_tag: String,
    pub(super) current_settings: Option<Settings>,
    pub(super) hide_scrollbars: bool,
    pub(super) is_dimmed: bool,
    pub(super) is_in_split: bool,
    pub(super) drag_handle_allowed: Rc<Cell<bool>>,
    pub(super) hide_drag_lane: Option<Box<dyn Fn()>>,
    pub(super) size_dismiss_source: Option<gtk::glib::SourceId>,
    pub(super) n_columns: i64,
    pub(super) n_rows: i64,
    pub(super) pid: Option<u32>,
    pub(super) reattach_pid: Option<u32>,
    pub(super) command_override: Option<Vec<String>>,
    pub(super) hold_on_exit: bool,
    pub(super) force_terminate_on_close: bool,
    pub(super) already_handled_close: bool,
    pub session_id: std::sync::Arc<tokio::sync::Mutex<Option<String>>>,
    pub(super) claw_event_tx: async_channel::Sender<boxxy_claw_protocol::ClawEngineEvent>,
    pub(super) mounted_event_tx:
        Rc<RefCell<Option<async_channel::Sender<boxxy_claw_protocol::ClawEngineEvent>>>>,
    pub(super) claw_msg_tx: async_channel::Sender<boxxy_claw_protocol::ClawMessage>,
    pub(super) process_subscriptions: Vec<crate::agent_manager::SubscriptionGuard>,
    pub(super) claw_subscription:
        std::sync::Arc<parking_lot::Mutex<Option<crate::agent_manager::SubscriptionGuard>>>,
    pub(super) claw_indicator: Option<ClawIndicator>,
    pub(super) claw_popover: Option<TerminalOverlay>,
    pub(super) msg_bar: Option<Rc<MsgBarComponent>>,
    pub(super) callback: PaneCallback,
    pub(super) callback_slot: std::sync::Arc<parking_lot::RwLock<PaneCallback>>,
}

impl PaneInner {
    fn export_snapshot_with_title(&self) -> Vec<u8> {
        let mut snap = Vec::new();
        if let Some(ref title) = self.last_title
            && !title.is_empty()
        {
            snap.extend_from_slice(format!("\x1b]0;{title}\x07").as_bytes());
        }
        snap.extend_from_slice(&self.terminal.export_ansi_snapshot());
        snap
    }

    pub(super) fn close_event_streams(&self) {
        self.claw_event_tx.close();
        if let Some(ref tx) = *self.mounted_event_tx.borrow() {
            tx.close();
        }
        self.claw_msg_tx.close();
    }

    pub(super) fn mark_pty_exited(
        &mut self,
    ) -> Option<std::sync::Arc<tokio::sync::Mutex<Option<String>>>> {
        if self.already_handled_close {
            return None;
        }
        self.already_handled_close = true;
        self.pid = None;
        self.foreground_process = None;
        self.close_event_streams();
        self.process_subscriptions.clear();
        *self.claw_subscription.lock() = None;
        // When `--hold` is active, let VTE's `EventLoop` finish draining the PTY up to
        // `EIO` and publish its final `Immediate` render snapshot instead of aborting early.
        if !self.hold_on_exit {
            self.terminal.detach_pty();
        }
        Some(self.session_id.clone())
    }

    pub(super) fn sync_drag_handle_allowed(&self) {
        let mode = self
            .current_settings
            .as_ref()
            .map_or_else(|| Settings::load().pane_move_handle, |s| s.pane_move_handle);
        let allowed = mode.should_show(self.is_in_split);
        self.drag_handle_allowed.set(allowed);
        if !allowed && let Some(ref hide) = self.hide_drag_lane {
            hide();
        }
    }
}

impl std::fmt::Debug for TerminalPaneComponent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TerminalPaneComponent").finish()
    }
}

impl TerminalPaneComponent {
    pub fn set_force_terminate_on_close(&self, force: bool) {
        self.inner.borrow_mut().force_terminate_on_close = force;
    }

    pub fn mark_closed_offline(&self) {
        let mut inner = self.inner.borrow_mut();
        inner.already_handled_close = true;
        inner.close_event_streams();
        inner.process_subscriptions.clear();
        *inner.claw_subscription.lock() = None;
        inner.terminal.detach_pty();
    }

    pub async fn detach_on_close_sync(&self) {
        let (pid, snapshot) = {
            let mut inner = self.inner.borrow_mut();
            inner.already_handled_close = true;
            inner.close_event_streams();
            inner.process_subscriptions.clear();
            *inner.claw_subscription.lock() = None;
            let snap = inner.export_snapshot_with_title();
            inner.terminal.detach_pty();
            (inner.pid, snap)
        };
        self.detach_session_sync().await;
        if let Some(pid) = pid {
            let agent = crate::get_agent().await;
            let _ = agent.set_persistence(pid, true).await;
            let _ = agent.detach_with_snapshot(pid, snapshot).await;
        }
    }

    pub async fn detach_session_sync(&self) {
        let (session_arc, pane_id) = {
            let inner = self.inner.borrow();
            (inner.session_id.clone(), inner.id.clone())
        };
        let sid = session_arc.lock().await.take();
        if sid.is_some() {
            let agent = crate::get_agent().await;
            let _ = agent.detach_holder(pane_id).await;
        }
    }

    pub async fn terminate_on_close_sync(&self) {
        let pid = {
            let mut inner = self.inner.borrow_mut();
            inner.already_handled_close = true;
            inner.force_terminate_on_close = true;
            inner.close_event_streams();
            inner.process_subscriptions.clear();
            *inner.claw_subscription.lock() = None;
            inner.terminal.detach_pty();
            inner.pid
        };
        self.end_session_sync().await;
        if let Some(pid) = pid {
            let agent = crate::get_agent().await;
            let _ = agent.set_persistence(pid, false).await;
            let _ = agent.signal_process_group(pid, 15).await;
        }
    }

    pub fn end_session(&self) {
        let (session_arc, pane_id) = {
            let inner = self.inner.borrow();
            (inner.session_id.clone(), inner.id.clone())
        };
        glib::spawn_future_local(async move {
            let sid = session_arc.lock().await.take();
            let agent = crate::get_agent().await;
            if sid.is_some() {
                let _ = agent.release_holder(pane_id).await;
            } else {
                let _ = agent.unregister_workspace_pane(pane_id).await;
            }
        });
    }

    pub async fn end_session_sync(&self) {
        let (session_arc, pane_id) = {
            let inner = self.inner.borrow();
            (inner.session_id.clone(), inner.id.clone())
        };
        let sid = session_arc.lock().await.take();
        let agent = crate::get_agent().await;
        if sid.is_some() {
            let _ = agent.release_holder(pane_id).await;
        } else {
            let _ = agent.unregister_workspace_pane(pane_id).await;
        }
    }

    pub fn new<F: Fn(PaneOutput) + Send + Sync + 'static>(init: PaneInit, callback: F) -> Self {
        let settings = boxxy_preferences::Settings::load();
        let initial_cb: PaneCallback = std::sync::Arc::new(callback);
        let callback_slot = std::sync::Arc::new(parking_lot::RwLock::new(initial_cb));
        let slot_for_proxy = callback_slot.clone();
        let callback: PaneCallback = std::sync::Arc::new(move |output: PaneOutput| {
            let cb = slot_for_proxy.read().clone();
            cb(output);
        });
        let id = init.id;

        let ui::PaneUiWidgets {
            widget,
            terminal,
            scrolled_window,
            shader_compositor,
            size_revealer,
            size_label,
            vi_mode_revealer,
            vi_mode_label,
            progress_bar,
            drop_overlay,
            drag_lane,
            drag_handle,
        } = ui::build_ui();

        let (claw_event_tx, claw_rx) = async_channel::unbounded();
        let (claw_sender, rx_from_ui) =
            async_channel::unbounded::<boxxy_claw_protocol::ClawMessage>();
        let session_id_arc: std::sync::Arc<tokio::sync::Mutex<Option<String>>> =
            std::sync::Arc::new(tokio::sync::Mutex::new(None));
        let session_id_for_init = session_id_arc.clone();
        let session_id_for_inner = session_id_arc;

        let claw_event_tx_for_inner = claw_event_tx.clone();
        let pending_character: Rc<RefCell<String>> = Rc::new(RefCell::new(String::new()));

        // Forward messages from the UI to the daemon's Claw session. If an
        // actionable message arrives while `create_claw_session_with_sender` is
        // still in flight over D-Bus, wait briefly for `session_id` to populate
        // instead of dropping the user's request.
        gtk::glib::spawn_future_local(async move {
            let agent = crate::get_agent().await;
            let session_id_ref = session_id_for_init;

            tokio::spawn(async move {
                while let Ok(msg) = rx_from_ui.recv().await {
                    let mut sid = session_id_ref.lock().await.clone();
                    if sid.is_none() && is_actionable_claw_msg(&msg) {
                        for _ in 0..40 {
                            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
                            sid = session_id_ref.lock().await.clone();
                            if sid.is_some() {
                                break;
                            }
                        }
                    }
                    if let Some(session_id) = sid {
                        let _ = agent.post_claw_message(session_id, msg).await;
                    }
                }
            });
        });

        let is_claw_active = Rc::new(Cell::new(false));
        let session_status = Rc::new(RefCell::new(AgentStatus::Off));
        let is_pinned = Rc::new(Cell::new(false));
        let is_web_search = Rc::new(Cell::new(settings.web_search_on_by_default));
        let is_vibe = Rc::new(Cell::new(false));
        let agent_name = Rc::new(RefCell::new(String::new()));
        let claw_indicator = ClawIndicator::new();
        let session_usage = Rc::new(Cell::new(SessionUsage::default()));
        let pending_tasks: Rc<RefCell<Vec<ScheduledTask>>> = Rc::new(RefCell::new(Vec::new()));

        let search_bar_slot: Rc<RefCell<Option<Rc<SearchBarComponent>>>> =
            Rc::new(RefCell::new(None));
        let app_menu_slot: Rc<RefCell<Option<app_menu::AppMenuComponent>>> =
            Rc::new(RefCell::new(None));
        let claw_ui_slot: Rc<RefCell<Option<MountedClawUi>>> = Rc::new(RefCell::new(None));
        let mounted_event_tx: Rc<RefCell<Option<async_channel::Sender<ClawEngineEvent>>>> =
            Rc::new(RefCell::new(None));
        let pending_sleep_diagnosis: PendingDiagnosis = Rc::new(RefCell::new(None));

        let drag_handle_allowed = Rc::new(Cell::new(settings.pane_move_handle.should_show(false)));

        let inner = Rc::new(RefCell::new(PaneInner {
            terminal: terminal.clone(),
            scrolled_window,
            shader_compositor: shader_compositor.clone(),
            shader_agent_name: agent_name.clone(),
            shader_session_status: session_status.clone(),
            working_dir: init.working_dir,
            last_title: None,
            foreground_process: None,
            id: id.clone(),
            layout_tag: init.layout_tag.unwrap_or_else(|| id.clone()),
            current_settings: None,
            hide_scrollbars: false,
            is_dimmed: false,
            is_in_split: false,
            drag_handle_allowed: drag_handle_allowed.clone(),
            hide_drag_lane: None,
            size_dismiss_source: None,
            n_columns: 0,
            n_rows: 0,
            pid: None,
            reattach_pid: init.reattach_pid,
            command_override: init.command,
            hold_on_exit: init.hold,
            force_terminate_on_close: false,
            already_handled_close: false,
            session_id: session_id_for_inner,
            claw_event_tx: claw_event_tx_for_inner,
            mounted_event_tx: mounted_event_tx.clone(),
            claw_msg_tx: claw_sender.clone(),
            process_subscriptions: Vec::new(),
            claw_subscription: std::sync::Arc::new(parking_lot::Mutex::new(None)),
            claw_indicator: Some(claw_indicator.clone()),
            claw_popover: None,
            msg_bar: None,
            callback: callback.clone(),
            callback_slot,
        }));

        crate::register_live_pane(id.clone(), Rc::downgrade(&inner));

        shaders::wire_pane_shaders(
            &terminal,
            &shader_compositor,
            &inner,
            &settings,
            &agent_name,
            &session_status,
        );

        gestures::setup_gestures(
            &widget,
            &terminal,
            &inner,
            &search_bar_slot,
            &app_menu_slot,
            callback.clone(),
            id.clone(),
        );
        preview::setup_preview(&terminal, &inner);

        events::wire_terminal_events(
            &terminal,
            &inner,
            &progress_bar,
            &is_claw_active,
            &claw_sender,
            callback.clone(),
            id.clone(),
        );

        widget.add_overlay(claw_indicator.badge());
        claw_indicator.update_settings(settings.hide_character_badge);

        // Weak-backed lazy mounter shared across indicator callbacks, Vi `a` handoff,
        // and the pre-mount `claw_rx` event router without retaining `PaneInner`.
        let lazy_mounter: Rc<dyn Fn() -> Option<MountedClawUi>> = {
            let widget_weak = widget.downgrade();
            let inner_weak = Rc::downgrade(&inner);
            let claw_ui_slot = claw_ui_slot.clone();
            let mounted_event_tx = mounted_event_tx.clone();
            let app_menu_slot = app_menu_slot.clone();
            let pending_character = pending_character.clone();
            let claw_indicator = claw_indicator.clone();
            let claw_sender = claw_sender.clone();
            let is_claw_active = is_claw_active.clone();
            let session_status = session_status.clone();
            let is_pinned = is_pinned.clone();
            let is_web_search = is_web_search.clone();
            let is_vibe = is_vibe.clone();
            let agent_name = agent_name.clone();
            let session_usage = session_usage.clone();
            let pending_tasks = pending_tasks.clone();

            Rc::new(move || {
                let widget = widget_weak.upgrade()?;
                let inner_rc = inner_weak.upgrade()?;
                Some(mount_claw_ui_into_slots(
                    &widget,
                    &inner_rc,
                    &claw_ui_slot,
                    &mounted_event_tx,
                    &app_menu_slot,
                    &pending_character,
                    &claw_indicator,
                    &claw_sender,
                    &is_claw_active,
                    &session_status,
                    &is_pinned,
                    &is_web_search,
                    &is_vibe,
                    &agent_name,
                    &session_usage,
                    &pending_tasks,
                ))
            })
        };

        // Wire indicator callbacks once; `Diagnose` and `View` lazily mount the drawer on click.
        {
            let claw_ui_for_cancel = claw_ui_slot.clone();
            let tx_cancel = claw_sender.clone();
            let mounter_lazy = lazy_mounter.clone();
            let tx_lazy = claw_sender.clone();
            let mounter_proactive = lazy_mounter.clone();
            let pending_diag = pending_sleep_diagnosis.clone();
            claw_indicator.set_callbacks(
                move || {
                    if let Some(ref ui) = *claw_ui_for_cancel.borrow() {
                        ui.popover.set_state(boxxy_claw_widget::OverlayState::Idle);
                    }
                    let tx = tx_cancel.clone();
                    glib::spawn_future_local(async move {
                        let _ = tx.send(ClawMessage::Abort).await;
                    });
                },
                move || {
                    let _ = mounter_lazy();
                    let tx = tx_lazy.clone();
                    glib::spawn_future_local(async move {
                        let _ = tx.send(ClawMessage::RequestLazyDiagnosis).await;
                    });
                },
                move || {
                    if let Some((diag, proposal)) = pending_diag.borrow_mut().take()
                        && let Some(ui) = mounter_proactive()
                    {
                        ui.popover.show(
                            OverlayMode::Claw,
                            "Boxxy-Claw",
                            None,
                            &diag,
                            proposal.into(),
                        );
                    }
                },
            );
        }

        // Lightweight pre-mount event router: handles passive `LazyErrorIndicator` events on
        // the corner pill without constructing the Claw drawer, and lazily mounts + forwards
        // in strict FIFO order the moment any drawer-requiring `ClawEngineEvent` arrives.
        {
            let mounted_tx_slot = mounted_event_tx.clone();
            let mounter_rx = lazy_mounter.clone();
            let ind_rx = claw_indicator.clone();
            let inner_rx = Rc::downgrade(&inner);
            glib::spawn_future_local(async move {
                while let Ok(event) = claw_rx.recv().await {
                    let existing_tx = mounted_tx_slot.borrow().clone();
                    if let Some(tx) = existing_tx {
                        let _ = tx.send(event).await;
                        continue;
                    }
                    if matches!(event, ClawEngineEvent::LazyErrorIndicator { .. }) {
                        ind_rx.show_lazy_error();
                        if let Some(rc) = inner_rx.upgrade() {
                            let (cb, pid) = {
                                let b = rc.borrow();
                                (b.callback.clone(), b.id.clone())
                            };
                            cb(PaneOutput::ClawEvent(pid, event));
                        }
                        continue;
                    }
                    if mounter_rx().is_some() {
                        let tx_opt = mounted_tx_slot.borrow().clone();
                        if let Some(tx) = tx_opt {
                            let _ = tx.send(event).await;
                        }
                    }
                }
                if let Some(ref tx) = *mounted_tx_slot.borrow() {
                    tx.close();
                }
            });
        }

        // Wire Vi/Copy Mode OSD pill, `/` & `?` search handoff, and `a` Ask-Claw bridge.
        {
            let rev = vi_mode_revealer.downgrade();
            let lbl = vi_mode_label.downgrade();
            let sb_for_exit = search_bar_slot.clone();
            let term_for_exit = terminal.downgrade();
            terminal.on_vi_mode_changed(move |status| {
                let (Some(rev), Some(lbl)) = (rev.upgrade(), lbl.upgrade()) else {
                    return;
                };
                if status.active {
                    lbl.set_label(&status.display_label());
                    if status.visual.is_some() {
                        lbl.add_css_class("vi-visual");
                    } else {
                        lbl.remove_css_class("vi-visual");
                    }
                    rev.set_reveal_child(true);
                } else {
                    rev.set_reveal_child(false);
                    if sb_for_exit.borrow().as_ref().is_none_or(|sb| !sb.is_visible())
                        && let Some(t) = term_for_exit.upgrade()
                    {
                        t.clear_search_highlight();
                    }
                }
            });

            let widget_for_search = widget.downgrade();
            let term_for_search = terminal.downgrade();
            let sb_for_search = search_bar_slot.clone();
            let ind_for_search = claw_indicator.clone();
            terminal.on_vi_search(move |forward| {
                if let (Some(w), Some(t)) = (widget_for_search.upgrade(), term_for_search.upgrade())
                {
                    let sb = ensure_search_bar_into_slot(&w, &t, &sb_for_search, &ind_for_search);
                    sb.reveal_for_vi(forward);
                }
            });

            let term_weak_claw = terminal.downgrade();
            let mounter_vi = lazy_mounter;
            let status_claw = session_status.clone();
            let pinned_claw = is_pinned.clone();
            let web_claw = is_web_search.clone();
            let vibe_claw = is_vibe.clone();
            let agent_name_claw = agent_name.clone();
            terminal.on_vi_ask_claw(move |text| {
                let Some(ui) = mounter_vi() else {
                    return;
                };
                if let Some(t) = term_weak_claw.upgrade() {
                    t.set_focusable(false);
                }
                ui.msg_bar.update_ui(
                    status_claw.borrow().clone(),
                    pinned_claw.get(),
                    web_claw.get(),
                    vibe_claw.get(),
                );
                let aname = agent_name_claw.borrow().clone();
                ui.popover.show_input_only(&aname);
                let trimmed = text.trim_end();
                if !trimmed.is_empty() {
                    ui.msg_bar.insert_pasted_text(trimmed);
                }
            });
        }

        let hide_drag_lane = gestures::setup_split_drag_and_drop(
            &widget,
            &terminal,
            &drop_overlay,
            &drag_lane,
            &drag_handle,
            &search_bar_slot,
            &claw_ui_slot,
            callback.clone(),
            id.clone(),
            drag_handle_allowed,
        );
        inner.borrow_mut().hide_drag_lane = Some(hide_drag_lane);

        // Single pass-through resize observer driving both the `cols × rows` OSD
        // and the Claw drawer's live max-height cap.
        let inner_clone_resize = Rc::downgrade(&inner);
        let size_revealer_weak = size_revealer.downgrade();
        let size_label_weak = size_label.downgrade();
        let terminal_weak = terminal.downgrade();
        let resize_detector = gtk::DrawingArea::new();
        resize_detector.set_can_target(false);
        resize_detector.connect_resize(move |_, _w, h| {
            let Some(inner_rc) = inner_clone_resize.upgrade() else {
                return;
            };
            let popover_opt = inner_rc.borrow().claw_popover.clone();
            if let Some(pop) = popover_opt {
                pop.update_pane_height(h);
            }

            let Some(term) = terminal_weak.upgrade() else {
                return;
            };
            let cols = term.column_count() as i64;
            let rows = term.row_count() as i64;

            let mut inner = inner_rc.borrow_mut();
            if cols != inner.n_columns || rows != inner.n_rows {
                inner.n_columns = cols;
                inner.n_rows = rows;

                if cols > 0
                    && rows > 0
                    && let (Some(lbl), Some(rev)) =
                        (size_label_weak.upgrade(), size_revealer_weak.upgrade())
                {
                    lbl.set_label(&format!("{cols} × {rows}"));
                    rev.set_reveal_child(true);

                    if let Some(source) = inner.size_dismiss_source.take() {
                        source.remove();
                    }

                    let revealer_weak = rev.downgrade();
                    let inner_weak = Rc::downgrade(&inner_rc);
                    let source = glib::timeout_add_local(
                        std::time::Duration::from_millis(1000),
                        move || {
                            if let Some(r) = revealer_weak.upgrade() {
                                r.set_reveal_child(false);
                            }
                            if let Some(i) = inner_weak.upgrade() {
                                i.borrow_mut().size_dismiss_source = None;
                            }
                            glib::ControlFlow::Break
                        },
                    );

                    inner.size_dismiss_source = Some(source);
                }
            }
        });
        widget.add_overlay(&resize_detector);

        let pane_component = Self {
            widget,
            inner: inner.clone(),
            search_bar: search_bar_slot,
            app_menu: app_menu_slot,
            claw_ui: claw_ui_slot,
            mounted_event_tx,
            pending_character,
            claw_indicator: claw_indicator.clone(),
            pending_sleep_diagnosis,
            claw_sender: claw_sender.clone(),
            is_claw_active: is_claw_active.clone(),
            session_status: session_status.clone(),
            is_pinned: is_pinned.clone(),
            is_web_search: is_web_search.clone(),
            is_vibe: is_vibe.clone(),
            agent_name,
            session_usage,
            pending_tasks,
        };

        // If spawned with an initial peer agent intent, mount the Claw drawer immediately
        // and kick off character claiming once the PTY PID arrives.
        if let Some(intent) = init.spawn_intent.filter(|s| !s.trim().is_empty()) {
            let (_, msg_bar) = pane_component.ensure_claw_ui_mounted();
            claw::spawn_intent_bootstrap(
                &inner,
                id,
                claw_sender,
                claw_event_tx,
                msg_bar,
                callback,
                intent,
                is_claw_active,
                is_pinned,
                is_web_search,
                is_vibe,
                session_status,
                claw_indicator,
            );
        }

        pane_component
    }

    pub(super) fn ensure_claw_ui_mounted(&self) -> (TerminalOverlay, Rc<MsgBarComponent>) {
        let mounted = mount_claw_ui_into_slots(
            &self.widget,
            &self.inner,
            &self.claw_ui,
            &self.mounted_event_tx,
            &self.app_menu,
            &self.pending_character,
            &self.claw_indicator,
            &self.claw_sender,
            &self.is_claw_active,
            &self.session_status,
            &self.is_pinned,
            &self.is_web_search,
            &self.is_vibe,
            &self.agent_name,
            &self.session_usage,
            &self.pending_tasks,
        );
        (mounted.popover, mounted.msg_bar)
    }

    fn ensure_search_bar(&self) -> Rc<SearchBarComponent> {
        let term = self.inner.borrow().terminal.clone();
        ensure_search_bar_into_slot(&self.widget, &term, &self.search_bar, &self.claw_indicator)
    }

    #[must_use]
    pub fn is_claw_ui_mounted(&self) -> bool {
        self.claw_ui.borrow().is_some()
    }

    #[must_use]
    pub fn is_search_bar_mounted(&self) -> bool {
        self.search_bar.borrow().is_some()
    }

    #[must_use]
    pub fn is_app_menu_mounted(&self) -> bool {
        self.app_menu.borrow().is_some()
    }

    pub fn widget(&self) -> &gtk::Overlay {
        &self.widget
    }

    pub fn set_callback<F: Fn(PaneOutput) + Send + Sync + 'static>(&self, callback: F) {
        let slot = self.inner.borrow().callback_slot.clone();
        *slot.write() = std::sync::Arc::new(callback);
    }

    pub fn set_layout_tag(&self, layout_tag: String) {
        let pid = {
            let mut inner = self.inner.borrow_mut();
            inner.layout_tag = layout_tag.clone();
            inner.pid
        };
        if let Some(pid) = pid {
            glib::spawn_future_local(async move {
                let agent = crate::get_agent().await;
                let _ = agent.set_pane_id(pid, layout_tag).await;
            });
        }
    }

    pub fn last_title(&self) -> Option<String> {
        self.inner.borrow().last_title.clone()
    }

    pub fn foreground_process(&self) -> Option<String> {
        self.inner.borrow().foreground_process.clone()
    }

    pub fn is_alt_screen(&self) -> bool {
        self.inner.borrow().terminal.is_alt_screen()
    }

    pub fn get_session_usage(&self) -> SessionUsage {
        self.session_usage.get()
    }

    pub fn get_pending_tasks(&self) -> Vec<ScheduledTask> {
        self.pending_tasks.borrow().clone()
    }

    pub fn has_pending_tasks(&self) -> bool {
        self.pending_tasks
            .borrow()
            .iter()
            .any(|t| t.status == TaskStatus::Pending)
    }

    pub fn reveal_claw_chat(&self) {
        let aname = self.agent_name.borrow().clone();
        if !aname.is_empty() {
            let (popover, _) = self.ensure_claw_ui_mounted();
            if !popover.is_visible() {
                popover.show_chat_only(&aname);
            }
        }
    }

    pub fn is_claw_drawer_visible(&self) -> bool {
        self.claw_ui
            .borrow()
            .as_ref()
            .is_some_and(|ui| ui.popover.is_visible())
    }

    pub fn send_claw_message(&self, msg: ClawMessage) {
        let tx = self.claw_sender.clone();
        glib::spawn_future_local(async move {
            let _ = tx.send(msg).await;
        });
    }

    pub fn get_total_tokens(&self) -> u64 {
        self.session_usage.get().total_tokens
    }

    pub fn is_pinned(&self) -> bool {
        self.is_pinned.get()
    }

    pub fn is_web_search(&self) -> bool {
        self.is_web_search.get()
    }

    pub fn is_vibe(&self) -> bool {
        self.is_vibe.get()
    }

    pub fn agent_name(&self) -> String {
        self.agent_name.borrow().clone()
    }

    pub fn send_text(&self, text: &str) {
        self.inner
            .borrow()
            .terminal
            .write_all(text.as_bytes().to_vec());
    }

    pub fn has_selection(&self) -> bool {
        self.inner.borrow().terminal.has_selection()
    }

    pub fn has_clipboard_text(&self) -> bool {
        self.inner.borrow().terminal.has_clipboard_text()
    }

    pub fn show_claw_popover(&self, title: &str, message: &str, proposal: crate::TerminalProposal) {
        let (popover, _) = self.ensure_claw_ui_mounted();
        self.claw_indicator.hide();
        popover.show(OverlayMode::Claw, title, None, message, proposal.into());
    }

    pub fn show_bookmark_proposal(
        &self,
        title: &str,
        message: &str,
        proposal: crate::TerminalProposal,
    ) {
        let (popover, _) = self.ensure_claw_ui_mounted();
        popover.show(OverlayMode::Bookmark, title, None, message, proposal.into());
    }

    pub fn hide_claw_popover(&self) {
        let pop_opt = self.claw_ui.borrow().as_ref().map(|ui| ui.popover.clone());
        if let Some(popover) = pop_opt {
            popover.hide();
        }
    }

    pub fn show_lazy_error(&self) {
        self.claw_indicator.show_lazy_error();
    }

    pub fn show_diagnosis_ready(&self, diagnosis: String, proposal: crate::TerminalProposal) {
        *self.pending_sleep_diagnosis.borrow_mut() = Some((diagnosis, proposal));
        self.claw_indicator.show_diagnosis_ready();
    }

    pub fn terminal(&self) -> TerminalWidget {
        self.inner.borrow().terminal.clone()
    }

    pub fn working_dir(&self) -> Option<String> {
        self.inner.borrow().working_dir.clone()
    }

    pub fn id(&self) -> String {
        self.inner.borrow().id.clone()
    }

    pub fn get_pid(&self) -> Option<u32> {
        self.inner.borrow().pid
    }

    pub async fn get_text_snapshot(&self, max_lines: usize, offset_lines: usize) -> Option<String> {
        let terminal = self.terminal();
        terminal.get_text_snapshot(max_lines, offset_lines).await
    }

    /// Snapshots this pane's `TerminalWidget` directly into `snapshot` in `tab_root` coordinates.
    pub fn snapshot_terminal_into(
        &self,
        tab_root: &impl gtk::prelude::IsA<gtk::Widget>,
        snapshot: &gtk::Snapshot,
    ) {
        let terminal = self.terminal();
        if !terminal.is_visible() {
            return;
        }
        if let Some(bounds) = terminal.compute_bounds(tab_root)
            && bounds.width() > 1.0
            && bounds.height() > 1.0
        {
            snapshot.save();
            snapshot.push_clip(&bounds);
            snapshot.translate(&bounds.top_left());
            terminal.snapshot_terminal_content(snapshot);
            snapshot.pop();
            snapshot.restore();
        }
    }

    pub fn inject_text(&self, text: &str) {
        self.inner
            .borrow()
            .terminal
            .write_all(text.as_bytes().to_vec());
    }

    pub fn cancel_task(&self, task_id: uuid::Uuid) {
        self.pending_tasks.borrow_mut().retain(|t| t.id != task_id);
        let has_remaining = self.has_pending_tasks();
        if let Some(ind) = &self.inner.borrow().claw_indicator {
            ind.set_has_tasks(has_remaining);
        }
        let _ = self
            .claw_sender
            .send_blocking(ClawMessage::CancelTask { task_id });
    }

    pub fn toggle_pause_task(&self, task_id: uuid::Uuid) {
        if let Some(task) = self
            .pending_tasks
            .borrow_mut()
            .iter_mut()
            .find(|t| t.id == task_id)
        {
            task.toggle_pause_now();
        }
        let _ = self
            .claw_sender
            .send_blocking(ClawMessage::TogglePauseTask { task_id });
    }

    pub fn cancel_all_tasks(&self) {
        self.pending_tasks.borrow_mut().clear();
        if let Some(ind) = &self.inner.borrow().claw_indicator {
            ind.set_has_tasks(false);
        }
        let _ = self.claw_sender.send_blocking(ClawMessage::CancelAllTasks);
    }

    pub fn write_all(&self, data: Vec<u8>) {
        self.inner.borrow().terminal.write_all(data);
    }

    pub fn copy(&self) {
        self.inner.borrow().terminal.copy_clipboard();
    }

    pub fn select_all(&self) {
        self.inner.borrow().terminal.select_all();
    }

    pub fn toggle_search(&self) {
        let sb = self.ensure_search_bar();
        if !sb.is_visible() {
            sb.reveal();
        } else {
            sb.hide();
        }
    }

    pub fn copy_last_command_output(&self) {
        self.inner.borrow().terminal.copy_last_command_output();
    }

    pub fn open_scrollback_in_editor(&self) {
        let term = self.inner.borrow().terminal.clone();
        gestures::export_and_open_scrollback(&term);
    }

    pub fn clear_scrollback(&self) {
        self.inner.borrow().terminal.clear_scrollback();
    }

    pub fn reset_terminal(&self) {
        self.inner.borrow().terminal.reset_terminal();
    }

    pub fn scroll_to_prev_prompt(&self) {
        self.inner.borrow().terminal.scroll_to_prev_prompt();
    }

    pub fn scroll_to_next_prompt(&self) {
        self.inner.borrow().terminal.scroll_to_next_prompt();
    }

    pub fn toggle_vi_mode(&self) {
        self.inner.borrow().terminal.toggle_vi_mode();
    }

    pub fn is_vi_mode(&self) -> bool {
        self.inner.borrow().terminal.is_vi_mode()
    }

    pub fn is_vi_visual(&self) -> bool {
        self.inner.borrow().terminal.is_vi_visual()
    }

    /// Reveals the Claw drawer (never hides it) and focuses the merged message input bar.
    pub fn open_claw_msgbar(&self) {
        let (popover, msg_bar) = self.ensure_claw_ui_mounted();
        let term = self.inner.borrow().terminal.clone();
        term.set_focusable(false);
        msg_bar.update_ui(
            self.session_status.borrow().clone(),
            self.is_pinned.get(),
            self.is_web_search.get(),
            self.is_vibe.get(),
        );
        let aname = self.agent_name.borrow().clone();
        popover.show_input_only(&aname);
    }

    /// Opens the ephemeral `/btw` side-question dialog for this pane.
    pub fn open_claw_btw(&self) {
        let (popover, msg_bar) = self.ensure_claw_ui_mounted();
        let term = self.inner.borrow().terminal.clone();
        term.set_focusable(false);
        msg_bar.update_ui(
            self.session_status.borrow().clone(),
            self.is_pinned.get(),
            self.is_web_search.get(),
            self.is_vibe.get(),
        );
        popover.open_btw_dialog();
    }

    pub fn inject_keystrokes(&self, keys: &str) {
        log::debug!(
            "Injecting keystrokes into pane {}: {:?}",
            self.inner.borrow().id,
            keys
        );
        let unescaped = keys
            .replace("\\u001b", "\x1b")
            .replace("\\e", "\x1b")
            .replace("\\r", "\r")
            .replace("\\n", "\n")
            .replace("\\t", "\t")
            .replace("\\x03", "\x03")
            .replace("\\x04", "\x04");

        self.inner
            .borrow()
            .terminal
            .write_all(unescaped.into_bytes());
    }

    pub fn paste(&self) {
        self.inner.borrow().terminal.paste_clipboard();
    }

    pub fn grab_focus(&self) {
        let pop_opt = self
            .claw_ui
            .borrow()
            .as_ref()
            .filter(|ui| ui.popover.is_visible())
            .map(|ui| ui.popover.clone());
        if let Some(pop) = pop_opt {
            pop.grab_input_focus();
        } else {
            self.inner.borrow().terminal.grab_focus();
        }
    }

    pub fn is_claw_active(&self) -> bool {
        self.is_claw_active.get()
    }

    pub fn is_sleep(&self) -> bool {
        matches!(*self.session_status.borrow(), AgentStatus::Sleep)
    }

    pub fn set_session_status(&self, status: AgentStatus) {
        *self.session_status.borrow_mut() = status.clone();
        if let Some(ui) = self.claw_ui.borrow().as_ref() {
            ui.msg_bar.set_status(status.clone());
        }
        self.claw_indicator.set_mode(status.clone());
        let (comp, settings_opt) = {
            let inner = self.inner.borrow();
            (
                inner.shader_compositor.clone(),
                inner.current_settings.clone(),
            )
        };
        if let Some(ref s) = settings_opt {
            shaders::apply_settings_to_pane_shaders(&comp, s, &self.agent_name.borrow(), &status);
        }
    }

    pub fn reload_claw(&self) {
        let tx = self.claw_sender.clone();
        glib::spawn_future_local(async move {
            let _ = tx.send(ClawMessage::Reload).await;
        });
    }

    pub fn soft_clear_claw_history(&self) {
        if let Some(ui) = self.claw_ui.borrow().as_ref() {
            ui.popover.clear_visible_history();
        }
    }

    pub fn notify_settings_invalidated(&self) {
        let _ = self.claw_sender.try_send(ClawMessage::SettingsInvalidated);
    }

    pub fn clear_claw_history(&self) {
        // Handled strictly in the sidebar UI to preserve persisted database history.
    }

    pub fn open_in_files(&self) {
        let wd = self
            .working_dir()
            .unwrap_or_else(|| std::env::var("HOME").unwrap_or_default());
        let uri = if wd.starts_with("file://") {
            wd.clone()
        } else {
            format!("file://{wd}")
        };
        let path = wd.strip_prefix("file://").unwrap_or(&wd).to_string();

        gtk4::glib::spawn_future_local(async move {
            if is_flatpak() {
                let open_res = boxxy_sys_utils::runtime()
                    .spawn_blocking({
                        let p = path.clone();
                        move || std::fs::File::open(p)
                    })
                    .await;
                match open_res {
                    Ok(Ok(dir)) => {
                        use std::os::fd::AsFd;
                        if let Err(e) = ashpd::desktop::open_uri::OpenDirectoryRequest::default()
                            .send(&dir.as_fd())
                            .await
                        {
                            log::warn!("Failed to open directory via ashpd: {e}");
                        }
                    }
                    _ => log::warn!("Failed to open directory for ashpd: {path}"),
                }
            } else {
                let _ = gio::AppInfo::launch_default_for_uri(&uri, None::<&gio::AppLaunchContext>);
            }
        });
    }

    pub fn update_settings(&self, settings: Settings, palette_opt: Option<Palette>) {
        let mut inner = self.inner.borrow_mut();

        let mut needs_font = true;
        let mut needs_padding = true;
        let mut needs_cell = true;
        let mut needs_cursor_shape = true;
        let mut needs_palette = true;
        let mut needs_cursor_color = true;
        let mut needs_show_grid = true;
        let mut needs_invert_scroll = true;
        let mut needs_frosted_glass = true;
        let mut needs_cursor_blink = true;
        let mut needs_mouse_autohide = true;
        let mounted_claw_ui = self.claw_ui.borrow().clone();
        if let Some(ref p) = inner.current_settings {
            if p.enable_web_search != settings.enable_web_search {
                if let Some(ref ui) = mounted_claw_ui {
                    ui.msg_bar
                        .set_web_search_visible(settings.enable_web_search);
                }

                if !settings.enable_web_search {
                    self.is_web_search.set(false);
                    if self.is_claw_active.get() {
                        let _ = self
                            .claw_sender
                            .try_send(ClawMessage::ToggleWebSearch(false));
                    }
                    if let Some(ref ui) = mounted_claw_ui {
                        ui.msg_bar.update_ui(
                            self.session_status.borrow().clone(),
                            self.is_pinned.get(),
                            false,
                            self.is_vibe.get(),
                        );
                    }
                } else if self.is_claw_active.get() {
                    let _ = self
                        .claw_sender
                        .try_send(ClawMessage::ToggleWebSearch(self.is_web_search.get()));
                }
            }

            needs_font = p.font_name != settings.font_name || p.font_size != settings.font_size;
            needs_padding = p.padding != settings.padding;
            needs_cell = (p.cell_height_scale - settings.cell_height_scale).abs() > 1e-6
                || (p.cell_width_scale - settings.cell_width_scale).abs() > 1e-6;
            needs_cursor_shape = p.cursor_shape != settings.cursor_shape;
            needs_cursor_blink = p.cursor_blinking != settings.cursor_blinking;
            needs_mouse_autohide = p.mouse_autohide != settings.mouse_autohide;
            needs_palette =
                p.theme != settings.theme || (p.opacity - settings.opacity).abs() > 1e-4;
            needs_cursor_color = p.cursor_color_override != settings.cursor_color_override
                || p.cursor_color != settings.cursor_color;
            needs_show_grid = p.show_vte_grid != settings.show_vte_grid;
            needs_invert_scroll = p.invert_scroll != settings.invert_scroll;
            let prev_effective_frosted = p.frosted_glass && p.opacity < 1.0;
            let next_effective_frosted = settings.frosted_glass && settings.opacity < 1.0;
            needs_frosted_glass = prev_effective_frosted != next_effective_frosted;
        }

        if let Some(ref ui) = mounted_claw_ui {
            ui.popover.set_bottom_gap(settings.overlay_bottom_gap);
        }

        inner.hide_scrollbars = settings.hide_scrollbars;
        inner
            .scrolled_window
            .set_vscrollbar_policy(if settings.hide_scrollbars {
                gtk::PolicyType::Never
            } else {
                gtk::PolicyType::Always
            });

        if needs_show_grid {
            inner.terminal.set_show_grid(settings.show_vte_grid);
        }

        if needs_invert_scroll {
            inner.terminal.set_invert_scroll(settings.invert_scroll);
        }

        if needs_frosted_glass {
            inner
                .terminal
                .set_frosted_glass(settings.frosted_glass && settings.opacity < 1.0);
        }

        if needs_font {
            let font_desc = pango::FontDescription::from_string(&format!(
                "{} {}",
                settings.font_name, settings.font_size
            ));
            inner.terminal.set_font(Some(&font_desc));
            if let Some(ref ui) = mounted_claw_ui {
                ui.msg_bar.apply_font(&font_desc);
            }
        }

        if needs_padding {
            inner.terminal.set_padding(settings.padding as f32);
        }

        if needs_cell {
            inner
                .terminal
                .set_cell_height_scale(settings.cell_height_scale);
            inner
                .terminal
                .set_cell_width_scale(settings.cell_width_scale);
        }

        if needs_cursor_shape {
            inner
                .terminal
                .set_cursor_shape(match settings.cursor_shape {
                    boxxy_preferences::CursorShape::Block => {
                        boxxy_vte::terminal::CursorShape::Block
                    }
                    boxxy_preferences::CursorShape::IBeam => boxxy_vte::terminal::CursorShape::Beam,
                    boxxy_preferences::CursorShape::Underline => {
                        boxxy_vte::terminal::CursorShape::Underline
                    }
                });
        }

        if needs_cursor_blink {
            inner
                .terminal
                .set_cursor_blink_mode(settings.cursor_blinking);
        }

        if needs_mouse_autohide {
            inner.terminal.set_mouse_autohide(settings.mouse_autohide);
        }

        if needs_palette && let Some(palette) = palette_opt {
            let (fg, mut bg, colors) = palette.to_vte_colors();
            bg.set_alpha(settings.opacity as f32);
            let palette_refs: Vec<&gtk::gdk::RGBA> = colors.iter().collect();
            inner
                .terminal
                .set_colors(Some(&fg), Some(&bg), &palette_refs);
            needs_cursor_color = true;
        }

        if needs_cursor_color {
            if settings.cursor_color_override {
                if let Ok(rgba) = gdk::RGBA::parse(&settings.cursor_color) {
                    inner.terminal.set_color_cursor(Some(&rgba));
                }
            } else {
                let theme_cursor = palette_opt.and_then(|p| gdk::RGBA::parse(p.cursor).ok());
                inner.terminal.set_color_cursor(theme_cursor.as_ref());
            }
        }

        let hide_badge = settings.hide_character_badge;
        let shader_comp = inner.shader_compositor.clone();
        let aname = self.agent_name.borrow().clone();
        let cur_status = self.session_status.borrow().clone();
        inner.current_settings = Some(settings.clone());
        inner.sync_drag_handle_allowed();
        if let Some(ind) = &inner.claw_indicator {
            ind.update_settings(hide_badge);
        }
        drop(inner);
        shaders::apply_settings_to_pane_shaders(&shader_comp, &settings, &aname, &cur_status);
    }

    pub fn set_dimmed(&self, dimmed: bool) {
        let mut inner = self.inner.borrow_mut();
        inner.is_dimmed = dimmed;
        inner.terminal.set_dimmed(dimmed);
    }

    pub fn set_in_split(&self, in_split: bool) {
        let mut inner = self.inner.borrow_mut();
        if inner.is_in_split != in_split {
            inner.is_in_split = in_split;
            inner.sync_drag_handle_allowed();
        }
    }
}

fn ensure_search_bar_into_slot(
    widget: &gtk::Overlay,
    terminal: &TerminalWidget,
    slot: &Rc<RefCell<Option<Rc<SearchBarComponent>>>>,
    claw_indicator: &ClawIndicator,
) -> Rc<SearchBarComponent> {
    if let Some(existing) = slot.borrow().clone() {
        return existing;
    }

    let search_bar = Rc::new(SearchBarComponent::new());
    search_bar.set_terminal(terminal);

    // Keep the top-right Claw badge stacked above the search bar overlay.
    let badge = claw_indicator.badge();
    if gtk::prelude::WidgetExt::parent(badge).is_some() {
        widget.remove_overlay(badge);
    }
    widget.add_overlay(search_bar.widget());
    widget.add_overlay(badge);

    *slot.borrow_mut() = Some(search_bar.clone());
    search_bar
}

#[allow(clippy::too_many_arguments)]
fn mount_claw_ui_into_slots(
    widget: &gtk::Overlay,
    inner_rc: &Rc<RefCell<PaneInner>>,
    claw_ui_slot: &Rc<RefCell<Option<MountedClawUi>>>,
    mounted_event_tx_slot: &Rc<RefCell<Option<async_channel::Sender<ClawEngineEvent>>>>,
    app_menu_slot: &Rc<RefCell<Option<app_menu::AppMenuComponent>>>,
    pending_character: &Rc<RefCell<String>>,
    claw_indicator: &ClawIndicator,
    claw_sender: &async_channel::Sender<ClawMessage>,
    is_claw_active: &Rc<Cell<bool>>,
    session_status: &Rc<RefCell<AgentStatus>>,
    is_pinned: &Rc<Cell<bool>>,
    is_web_search: &Rc<Cell<bool>>,
    is_vibe: &Rc<Cell<bool>>,
    agent_name: &Rc<RefCell<String>>,
    session_usage: &Rc<Cell<SessionUsage>>,
    pending_tasks: &Rc<RefCell<Vec<ScheduledTask>>>,
) -> MountedClawUi {
    if let Some(existing) = claw_ui_slot.borrow().clone() {
        return existing;
    }

    let (id, event_tx, cb, working_dir, settings_opt, terminal) = {
        let b = inner_rc.borrow();
        (
            b.id.clone(),
            b.claw_event_tx.clone(),
            b.callback.clone(),
            b.working_dir.clone(),
            b.current_settings.clone(),
            b.terminal.clone(),
        )
    };

    let eff_settings = settings_opt.unwrap_or_else(|| (*Settings::load()).clone());
    let inner_weak_ref: session::DeferredInnerWeak =
        Rc::new(RefCell::new(Some(Rc::downgrade(inner_rc))));

    let msg_bar = session::build_msg_bar(
        &id,
        claw_sender,
        event_tx.clone(),
        &cb,
        &inner_weak_ref,
        pending_character.clone(),
        is_claw_active,
        session_status,
        is_pinned,
        is_web_search,
        is_vibe,
        agent_name,
        session_usage,
        pending_tasks,
    );

    msg_bar.set_web_search_visible(eff_settings.enable_web_search);
    msg_bar.set_working_dir(working_dir);
    let font_desc = pango::FontDescription::from_string(&format!(
        "{} {}",
        eff_settings.font_name, eff_settings.font_size
    ));
    msg_bar.apply_font(&font_desc);
    msg_bar.update_ui(
        session_status.borrow().clone(),
        is_pinned.get(),
        is_web_search.get(),
        is_vibe.get(),
    );

    let (mounted_tx, mounted_rx) = async_channel::unbounded();
    let host: Rc<dyn crate::ClawHost> = Rc::new(PaneClawHost {
        id: id.clone(),
        inner_weak: Rc::downgrade(inner_rc),
        claw_sender: claw_sender.clone(),
        event_sender: event_tx,
        callback: cb,
    });

    let popover = claw::mount_claw_drawer(
        widget,
        host,
        id,
        mounted_rx,
        msg_bar.clone(),
        session_usage.clone(),
        is_pinned.clone(),
        is_web_search.clone(),
        is_vibe.clone(),
        session_status.clone(),
        agent_name.clone(),
        claw_indicator,
        pending_character.clone(),
        pending_tasks.clone(),
    );
    popover.set_bottom_gap(eff_settings.overlay_bottom_gap);
    if widget.height() > 0 {
        popover.update_pane_height(widget.height());
    }

    let term_for_menu = terminal.downgrade();
    let menu_slot = app_menu_slot.clone();
    let inner_for_focus = Rc::downgrade(inner_rc);
    app_menu::AppMenuComponent::bind_lazy_app_only_surface(
        popover.widget(),
        true,
        move || {
            let term = term_for_menu.upgrade()?;
            Some(gestures::ensure_pane_app_menu(&term, &menu_slot))
        },
        move || {
            if let Some(rc) = inner_for_focus.upgrade() {
                let (cb_now, pid) = {
                    let b = rc.borrow();
                    (b.callback.clone(), b.id.clone())
                };
                cb_now(PaneOutput::Focused(pid));
            }
        },
    );

    {
        let mut b = inner_rc.borrow_mut();
        b.claw_popover = Some(popover.clone());
        b.msg_bar = Some(msg_bar.clone());
    }
    *mounted_event_tx_slot.borrow_mut() = Some(mounted_tx);

    let mounted = MountedClawUi { popover, msg_bar };
    *claw_ui_slot.borrow_mut() = Some(mounted.clone());
    mounted
}

#[cfg(test)]
mod tests {
    use super::*;

    #[gtk4::test]
    fn empty_pane_defers_claw_drawer_search_bar_and_context_menu_until_needed() {
        let pane = TerminalPaneComponent::new(
            PaneInit {
                id: "synthetic-pane-1".to_string(),
                working_dir: None,
                spawn_intent: None,
                reattach_pid: None,
                layout_tag: None,
                command: None,
                hold: false,
            },
            |_| {},
        );

        assert!(
            !pane.is_claw_ui_mounted(),
            "empty shell pane must not mount TerminalOverlay or MsgBarComponent"
        );
        assert!(
            !pane.claw_indicator.is_drawer_pill_mounted(),
            "empty shell pane must not parse boxxy-spinner.gpa"
        );
        assert!(
            !pane.is_search_bar_mounted(),
            "empty shell pane must not mount SearchBarComponent"
        );
        assert!(
            !pane.is_app_menu_mounted(),
            "empty shell pane must not mount AppMenuComponent"
        );

        // Showing the passive user-command lazy-error pill must NOT mount the Claw drawer.
        pane.show_lazy_error();
        assert!(!pane.is_claw_ui_mounted());
        assert!(!pane.claw_indicator.is_drawer_pill_mounted());

        // Toggling search mounts SearchBarComponent while keeping Claw UI unmounted.
        pane.toggle_search();
        assert!(pane.is_search_bar_mounted());
        assert!(!pane.is_claw_ui_mounted());

        pane.mark_closed_offline();
    }
}
