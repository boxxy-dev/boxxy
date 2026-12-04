use boxxy_claw_protocol::{AgentStatus, SessionUsage};
use boxxy_terminal::TerminalComponent;
use libadwaita;
use std::cell::RefCell;
use std::collections::HashMap;

use crate::state::TabColor;

thread_local! {
    pub static ORPHAN_TABS: RefCell<HashMap<usize, TerminalController>> = RefCell::new(HashMap::new());
}

#[derive(Clone)]
pub struct TerminalController {
    pub controller: TerminalComponent,
    pub id: String,
    pub cwd: Option<String>,
    pub raw_title: Option<String>,
    pub foreground_process: Option<String>,
    pub has_running_app: bool,
    pub unread_bell: bool,
    pub bell_ringing: std::rc::Rc<std::cell::Cell<bool>>,
    pub bell_svg: std::rc::Rc<std::cell::RefCell<Option<gtk4::Svg>>>,
    pub bell_timer_source: std::rc::Rc<std::cell::RefCell<Option<gtk4::glib::SourceId>>>,
    pub command_started_at: Option<std::time::Instant>,
    pub command_used_alt_screen: bool,
    pub app_state: crate::application_detector::TerminalAppState,
    pub category_svg: std::rc::Rc<
        std::cell::RefCell<Option<(crate::application_detector::ApplicationCategory, gtk4::Svg)>>,
    >,
    pub indicator_svg: std::rc::Rc<
        std::cell::RefCell<Option<(crate::application_detector::TabIndicatorKind, gtk4::Svg)>>,
    >,
    pub working_anim_source: std::rc::Rc<std::cell::RefCell<Option<gtk4::glib::SourceId>>>,
    pub live_paintable: gtk4::WidgetPaintable,
    pub cached_thumbnail: std::rc::Rc<std::cell::RefCell<Option<gtk4::gdk::Paintable>>>,
    pub thumbnail_seq: std::rc::Rc<std::cell::Cell<u64>>,
    pub tab_color: TabColor,
    pub custom_title: Option<String>,
}

impl TerminalController {
    pub fn clear_bell(&mut self) {
        self.unread_bell = false;
        self.bell_ringing.set(false);
        if let Some(source) = self.bell_timer_source.borrow_mut().take() {
            source.remove();
        }
        if let Some(svg) = self.bell_svg.borrow_mut().take() {
            svg.pause();
        }
    }

    pub fn stop_working_anim(&self) {
        if let Some(source) = self.working_anim_source.borrow_mut().take() {
            source.remove();
        }
        if let Some(source) = self.bell_timer_source.borrow_mut().take() {
            source.remove();
        }
        self.bell_ringing.set(false);
        if let Some((_, svg)) = self.category_svg.borrow_mut().take() {
            svg.pause();
        }
        if let Some((_, svg)) = self.indicator_svg.borrow_mut().take() {
            svg.pause();
        }
        if let Some(svg) = self.bell_svg.borrow_mut().take() {
            svg.pause();
        }
        self.live_paintable.set_widget(None::<&gtk4::Widget>);
        *self.cached_thumbnail.borrow_mut() = None;
        self.thumbnail_seq.set(0);
    }

    pub fn cancel_task_by_id(&self, pane_id: &str, task_id: uuid::Uuid) -> bool {
        self.controller.cancel_task_by_id(pane_id, task_id)
    }

    pub fn active_pane_id(&self) -> String {
        self.controller.active_pane_id()
    }

    pub fn widget(&self) -> &gtk4::Widget {
        use gtk4::prelude::Cast;
        self.controller.widget().upcast_ref()
    }

    pub fn grab_focus(&self) {
        self.controller.grab_focus();
    }

    pub fn set_claw_active(&self, active: bool) {
        self.controller.set_claw_active(active);
    }

    pub fn set_session_status_for_pane(&self, pane_id: &str, status: AgentStatus) -> bool {
        self.controller.set_session_status_for_pane(pane_id, status)
    }

    pub fn is_claw_active(&self) -> bool {
        self.controller.is_claw_active()
    }

    pub fn is_pinned(&self) -> bool {
        self.controller.is_pinned()
    }

    pub fn is_web_search(&self) -> bool {
        self.controller.is_web_search()
    }

    pub fn agent_name(&self) -> String {
        self.controller.agent_name()
    }

    pub fn get_session_usage(&self) -> SessionUsage {
        self.controller.get_session_usage()
    }

    pub fn get_pending_tasks(&self) -> Vec<boxxy_claw_protocol::ScheduledTask> {
        self.controller.get_pending_tasks()
    }

    pub fn has_pending_tasks(&self) -> bool {
        self.controller.has_pending_tasks()
    }

    pub fn get_total_tokens(&self) -> u64 {
        self.controller.get_total_tokens()
    }

    pub fn split_vertical(&self, intent: Option<String>) {
        self.controller.split_vertical(intent);
    }

    pub fn split_horizontal(&self, intent: Option<String>) {
        self.controller.split_horizontal(intent);
    }

    pub fn close_pane_by_id(&self, pane_id: &str) -> bool {
        self.controller.close_pane_by_id(pane_id)
    }

    pub fn inject_keystrokes_by_id(&self, pane_id: &str, keys: &str) -> bool {
        self.controller.inject_keystrokes_by_id(pane_id, keys)
    }

    pub fn start_claw_query_with_default_character(&self, query: String) -> bool {
        self.controller
            .start_claw_query_with_default_character(query)
    }
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct TabLaunchSpec {
    pub working_dir: Option<String>,
    pub command: Option<Vec<String>>,
    pub hold: bool,
    pub title: Option<String>,
}

pub struct AppInit {
    pub incoming_tab_view: Option<libadwaita::TabView>,
    pub working_dir: Option<String>,
    pub initial_command: Option<Vec<String>>,
    pub hold: bool,
    pub initial_title: Option<String>,
}

impl AppInit {
    pub fn new() -> Self {
        Self {
            incoming_tab_view: None,
            working_dir: None,
            initial_command: None,
            hold: false,
            initial_title: None,
        }
    }

    pub fn from_tab_launch(spec: TabLaunchSpec) -> Self {
        Self {
            incoming_tab_view: None,
            working_dir: spec.working_dir,
            initial_command: spec.command,
            hold: spec.hold,
            initial_title: spec.title,
        }
    }
}

impl Default for AppInit {
    fn default() -> Self {
        Self::new()
    }
}
