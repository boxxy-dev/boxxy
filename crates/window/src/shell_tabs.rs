//! What the tab bar and the menu of a tab do to the window, and tabs that come and go.

#![forbid(unsafe_code)]

use boxxy_terminal::TabTerminalState;
use rune::{El, PayloadDragOutcome, PayloadHover, Tx};

use crate::close_protection::CloseScope;
use crate::shell::{AppWindowState, HEADERBAR_HEIGHT, TornOffTab, WindowAction, WindowTab};
use crate::tab_bar::{TEAR_OFF_DISTANCE, TabBarAction, TabDragPayload, TabDragState};
use crate::tab_menu::TabColor;

impl AppWindowState {
    pub(crate) fn apply_tab_bar_action(&mut self, action: TabBarAction) {
        match action {
            TabBarAction::SelectTab(idx) => {
                self.select_tab(idx);
                self.tab_bar.context_menu.close();
            }
            TabBarAction::HoverPaneDrop { tab_id, switch_at } => {
                self.hover_pane_over_tab(tab_id, switch_at);
            }
            TabBarAction::DropPane { tab_id, pane_id } => {
                self.drop_pane_on_tab(&pane_id, &tab_id);
            }
            TabBarAction::NewTab => {
                self.add_blank_tab();
            }
            TabBarAction::CloseTab(tab_id) => {
                self.tab_bar.context_menu.close();
                self.request_close(CloseScope::Tab { tab_id });
            }
            TabBarAction::CloseOtherTabs(keep_id) => {
                self.tab_bar.context_menu.close();
                self.request_close(CloseScope::OtherTabs { keep_id });
            }
            TabBarAction::SetTabColor(tab_id, color) => {
                self.set_tab_color(&tab_id, color);
                self.tab_bar.context_menu.close();
            }
            TabBarAction::ToggleColorPicker => {
                let menu = &mut self.tab_bar.context_menu;
                let tab = self
                    .tabs
                    .iter()
                    .find(|t| Some(&t.meta.id) == menu.open_tab_id.as_ref());
                menu.toggle_picker(tab.and_then(|t| t.meta.color));
            }
            TabBarAction::PickTabColor(tab_id, hsv) => {
                self.set_tab_color(&tab_id, Some(TabColor::Custom(hsv.to_srgb8())));
                self.tab_bar.context_menu.picking = Some(hsv);
            }
            TabBarAction::RenameTab(tab_id, title) => {
                if let Some(tab) = self.tabs.iter_mut().find(|t| t.meta.id == tab_id) {
                    tab.meta.custom_title = title;
                }
            }
            TabBarAction::MoveTabToNewWindow(tab_id) => {
                self.tab_bar.context_menu.close();
                self.move_to_new_window(&tab_id, None);
            }
            TabBarAction::OpenContextMenu { tab_id, place } => {
                self.tab_bar.context_menu.open(tab_id, place);
            }
            TabBarAction::DismissContextMenu => self.tab_bar.context_menu.close(),
            TabBarAction::StartTabDrag(tab_id) => {
                if let Some(origin_index) = self.tab_index(&tab_id) {
                    self.select_tab(origin_index);
                    self.tab_bar.drag = Some(TabDragState {
                        tab_id,
                        origin_index,
                        outside: false,
                    });
                }
            }
            TabBarAction::HoverTab { payload, slot } => {
                if payload.window_id != self.window_id {
                    self.tab_bar.incoming = Some(slot.min(self.tabs.len()));
                } else if let Some(from) = self.tab_index(&payload.tab_id) {
                    self.reorder_tab(from, slot);
                    if let Some(drag) = &mut self.tab_bar.drag {
                        drag.outside = false;
                    }
                }
            }
            TabBarAction::LeaveTab => self.tab_bar.incoming = None,
            TabBarAction::HoverOutside(outside) => {
                let last_tab = self.tabs.len() <= 1;
                if let Some(drag) = &mut self.tab_bar.drag {
                    drag.outside = outside && !last_tab;
                }
            }
            // A tab of this window already has its place, unless it is outside. One from another
            // window is up to the host, which knows that window.
            TabBarAction::DropTab { .. } => self.tab_bar.incoming = None,
            TabBarAction::EndTabDrag(outcome) => self.end_tab_drag(outcome),
        }
    }

    fn end_tab_drag(&mut self, outcome: PayloadDragOutcome) {
        let Some(drag) = self.tab_bar.drag.take() else {
            return;
        };
        match outcome {
            PayloadDragOutcome::Dropped if drag.outside => {
                self.move_to_new_window(&drag.tab_id, None);
            }
            PayloadDragOutcome::ReleasedOutside { screen } => {
                self.move_to_new_window(&drag.tab_id, screen);
            }
            PayloadDragOutcome::Escaped | PayloadDragOutcome::Cancelled => {
                if let Some(from) = self.tab_index(&drag.tab_id) {
                    self.reorder_tab(from, drag.origin_index);
                }
            }
            _ => {}
        }
    }

    fn set_tab_color(&mut self, tab_id: &str, color: Option<TabColor>) {
        if let Some(tab) = self.tabs.iter_mut().find(|t| t.meta.id == tab_id) {
            tab.meta.color = color;
        }
    }

    fn tab_index(&self, tab_id: &str) -> Option<usize> {
        self.tabs.iter().position(|t| t.meta.id == tab_id)
    }

    pub fn reorder_tab(&mut self, from_idx: usize, to_idx: usize) -> bool {
        if from_idx >= self.tabs.len() || to_idx >= self.tabs.len() || from_idx == to_idx {
            return false;
        }
        let active_id = self.tabs[self.active_tab_idx].meta.id.clone();
        let tab = self.tabs.remove(from_idx);
        self.tabs.insert(to_idx, tab);
        if let Some(new_active) = self.tab_index(&active_id) {
            self.active_tab_idx = new_active;
        }
        true
    }

    /// Queues a tab for a window of its own. The only tab of a window stays.
    fn move_to_new_window(&mut self, tab_id: &str, screen: Option<(i32, i32)>) {
        if self.tabs.len() > 1
            && let Some(tab) = self.take_tab(tab_id)
        {
            self.pending_tear_offs.push(TornOffTab {
                source_window_id: self.window_id.clone(),
                tab,
                screen,
            });
        }
    }

    /// Takes a tab out with everything that runs in it. Without a tab left, the host has to close
    /// the window.
    pub fn take_tab(&mut self, tab_id: &str) -> Option<WindowTab> {
        let idx = self.tab_index(tab_id)?;
        let mut tab = self.tabs.remove(idx);
        if self.active_tab_idx > idx || self.active_tab_idx >= self.tabs.len() {
            self.active_tab_idx = self.active_tab_idx.saturating_sub(1);
        }
        self.tab_overview.thumbnails.remove(tab_id);
        if self.tab_bar.is_dragging(tab_id) {
            self.tab_bar.drag = None;
        }
        leave_window(&mut tab.terminal);
        self.sync_pane_lifecycle();
        Some(tab)
    }

    /// Puts in a tab from another window and shows it.
    pub fn insert_tab(&mut self, slot: usize, tab: WindowTab) {
        let slot = slot.min(self.tabs.len());
        self.tab_bar.incoming = None;
        self.tabs.insert(slot, tab);
        self.select_tab(slot);
    }

    pub fn adopt_torn_off_tab(&mut self, torn: TornOffTab) -> String {
        self.add_tab(torn.tab)
    }
}

/// The panes lose the focus of the window they leave.
fn leave_window(terminal: &mut TabTerminalState) {
    terminal.active_drag = None;
    for pane in terminal.panes.values_mut() {
        pane.set_effective_focus(false);
        pane.set_visible(false);
    }
}

/// Lets the rest of the window take tabs: one from another window goes to the end, and one of its
/// own gets a window for itself.
pub(crate) fn tab_drop_target<S, F>(root: El, win: &AppWindowState, on_action: F) -> El
where
    S: 'static,
    F: Fn(&mut S, WindowAction) + Clone + 'static,
{
    let window_id = win.window_id.clone();
    let was_outside = win.tab_bar.is_dragged_outside();
    let on_hover = on_action.clone();
    root.on_payload_hover(move |s: &mut S, hover: &PayloadHover, tx: &mut Tx| {
        let own = hover
            .downcast_ref::<TabDragPayload>()
            .is_some_and(|p| p.window_id == window_id);
        let outside = hover
            .point()
            .is_some_and(|p| p.y > HEADERBAR_HEIGHT + TEAR_OFF_DISTANCE);
        if own && hover.over() && outside != was_outside {
            on_hover(s, WindowAction::TabBar(TabBarAction::HoverOutside(outside)));
        } else {
            tx.live_only();
        }
    })
    .on_payload_drop_as(move |s: &mut S, payload: &TabDragPayload, _, _| {
        let (payload, slot) = (payload.clone(), None);
        on_action(
            s,
            WindowAction::TabBar(TabBarAction::DropTab { payload, slot }),
        );
    })
}
