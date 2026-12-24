//! Terminal `TabAction` / `PaneAction` reducer helper for [`AppWindowState`].

#![forbid(unsafe_code)]

use boxxy_terminal::{
    AppMenuAction, AppMenuContext, AppMenuSurface, Direction, PaneAction, PaneState, TabAction,
    new_pane_id,
};
use rune::Tx;

use crate::close_protection::CloseScope;
use crate::shell::AppWindowState;

impl AppWindowState {
    #[allow(clippy::match_wildcard_for_single_variants)]
    pub(super) fn apply_terminal_tab_action<S: 'static>(&mut self, ta: TabAction, tx: &mut Tx) {
        let chromeless = self.hide_headerbar;
        let mut toggle_sidebar = false;
        let mut open_tab_overview = false;
        let mut close_split = None;
        let mut dropped = None;

        let ended_drag = matches!(
            ta,
            TabAction::Pane(PaneAction::EndPaneDrag | PaneAction::CompleteDrop { .. })
        );

        if let Some(tab) = self.active_tab_mut() {
            match ta {
                TabAction::Pane(PaneAction::Focus(pid)) => {
                    tab.terminal.focus_pane(&pid);
                }
                TabAction::Pane(PaneAction::DismissLazyError(pane_id)) => {
                    if let Some(p) = tab.terminal.panes.get_mut(&pane_id) {
                        p.passive_badge.lazy_error = false;
                    }
                }
                TabAction::Pane(PaneAction::PointerDrag { pane_id, input }) => {
                    if let Some(p) = tab.terminal.panes.get_mut(&pane_id) {
                        let _ = p.apply_pointer_drag::<S>(input, tx);
                    }
                }
                TabAction::Pane(PaneAction::PointerHover {
                    pane_id,
                    x,
                    y,
                    mods,
                }) => {
                    if let Some(p) = tab.terminal.panes.get_mut(&pane_id) {
                        p.apply_pointer_hover(x, y, mods, tx);
                    }
                }
                TabAction::Pane(PaneAction::PointerLeave(pane_id)) => {
                    if let Some(p) = tab.terminal.panes.get_mut(&pane_id) {
                        p.apply_pointer_leave(tx);
                    }
                }
                TabAction::Pane(PaneAction::Wheel { pane_id, event }) => {
                    if let Some(p) = tab.terminal.panes.get_mut(&pane_id) {
                        p.apply_wheel(&event, tx);
                    }
                }
                TabAction::Pane(PaneAction::Magnify { pane_id, event }) => {
                    if let Some(p) = tab.terminal.panes.get_mut(&pane_id) {
                        p.apply_magnify(&event, tx);
                    }
                }
                TabAction::Pane(PaneAction::ScrollbarHover { pane_id, hovered }) => {
                    if let Some(p) = tab.terminal.panes.get_mut(&pane_id) {
                        p.apply_scrollbar_hover(hovered, tx);
                    }
                }
                TabAction::Pane(PaneAction::ScrollbarDrag {
                    pane_id,
                    phase,
                    dy,
                    pane_height,
                    cancelled,
                }) => {
                    if let Some(p) = tab.terminal.panes.get_mut(&pane_id) {
                        p.apply_scrollbar_drag(phase, dy, pane_height, cancelled);
                    }
                }
                TabAction::Pane(PaneAction::SecondaryPress {
                    pane_id,
                    x,
                    y,
                    window,
                    mods,
                }) => {
                    tab.terminal.focus_pane(&pane_id);
                    let has_splits = tab.terminal.panes.len() > 1;
                    let is_maximized = tab.terminal.is_maximized;
                    if let Some(p) = tab.terminal.panes.get_mut(&pane_id) {
                        p.apply_secondary_press(
                            x,
                            y,
                            window,
                            mods,
                            has_splits,
                            is_maximized,
                            chromeless,
                        );
                    }
                }
                TabAction::Pane(PaneAction::OpenDrawerMenu { pane_id, x, y }) => {
                    tab.terminal.focus_pane(&pane_id);
                    if let Some(p) = tab.terminal.panes.get_mut(&pane_id) {
                        let ctx = AppMenuContext {
                            surface: AppMenuSurface::ClawDrawer,
                            chromeless,
                            ..AppMenuContext::default()
                        };
                        p.open_context_menu(x, y, ctx);
                    }
                }
                TabAction::Pane(PaneAction::DropFiles { pane_id, paths }) => {
                    tab.terminal.focus_pane(&pane_id);
                    if let Some(p) = tab.terminal.panes.get_mut(&pane_id) {
                        let _ = p.apply_drop_files(&paths);
                    }
                }
                TabAction::Pane(PaneAction::DropText { pane_id, text }) => {
                    tab.terminal.focus_pane(&pane_id);
                    if let Some(p) = tab.terminal.panes.get_mut(&pane_id) {
                        let _ = p.apply_drop_text(&text);
                    }
                }
                TabAction::Pane(PaneAction::Menu(pid, menu_act)) => {
                    let tab_cwd = tab.cwd().map(str::to_string);
                    if let Some(p) = tab.terminal.panes.get_mut(&pid) {
                        p.dismiss_popovers();
                    }
                    match menu_act {
                        AppMenuAction::Copy => {
                            if let Some(p) = tab.terminal.panes.get_mut(&pid) {
                                let _ = p.copy_selection_with_tx::<S>(tx);
                            }
                        }
                        AppMenuAction::CopyPath(path) => {
                            if let Some(p) = tab.terminal.panes.get_mut(&pid) {
                                p.copy_literal_with_tx::<S>(path, tx);
                            }
                        }
                        AppMenuAction::Paste => {
                            if let Some(p) = tab.terminal.panes.get(&pid) {
                                p.paste_clipboard_with_tx(tx);
                            }
                        }
                        AppMenuAction::SelectAll => {
                            if let Some(p) = tab.terminal.panes.get(&pid) {
                                p.select_all_with_tx::<S>(tx);
                            }
                        }
                        AppMenuAction::ResetTerminal => {
                            if let Some(p) = tab.terminal.panes.get_mut(&pid) {
                                p.reset_terminal();
                            }
                        }
                        AppMenuAction::OpenInFiles => {
                            if let Some(p) = tab.terminal.panes.get(&pid) {
                                let _ = p.open_working_dir_in_files(tab_cwd.as_deref(), tx);
                            }
                        }
                        AppMenuAction::SplitVertical => {
                            tab.terminal.split_active(
                                Direction::Right,
                                PaneState::new_blank(new_pane_id()),
                            );
                        }
                        AppMenuAction::SplitHorizontal => {
                            tab.terminal
                                .split_active(Direction::Down, PaneState::new_blank(new_pane_id()));
                        }
                        AppMenuAction::ToggleMaximize => {
                            tab.terminal.toggle_maximize();
                        }
                        AppMenuAction::CloseSplit => {
                            if tab.terminal.panes.len() > 1 {
                                close_split = Some(CloseScope::Pane {
                                    tab_id: tab.meta.id.clone(),
                                    pane_id: pid,
                                });
                            }
                        }
                        AppMenuAction::ToggleSidebar => {
                            toggle_sidebar = true;
                        }
                        AppMenuAction::TabsOverview => {
                            open_tab_overview = true;
                        }
                        AppMenuAction::CommandPalette
                        | AppMenuAction::Preferences
                        | AppMenuAction::Dismiss => {}
                    }
                }
                TabAction::Pane(PaneAction::Search(pid, sa)) => {
                    if let Some(p) = tab.terminal.panes.get_mut(&pid) {
                        p.apply_search_action(sa);
                    }
                }
                TabAction::Pane(PaneAction::ClawOverlay(pid, oa)) => {
                    if let Some(p) = tab.terminal.panes.get_mut(&pid) {
                        p.aux_mut().claw_overlay.apply_action(oa);
                    }
                }
                TabAction::Pane(PaneAction::ClawTimeline(pid, act)) => {
                    if let Some(p) = tab.terminal.panes.get_mut(&pid) {
                        let _ = p.apply_claw_timeline_action(act);
                    }
                }
                TabAction::Pane(PaneAction::StartPaneDrag(payload)) => {
                    tab.terminal.start_pane_drag(payload);
                }
                TabAction::Pane(PaneAction::HoverDragLane {
                    pane_id,
                    y,
                    pressing,
                }) => {
                    let pressed = tab
                        .terminal
                        .panes
                        .values()
                        .any(|p| p.view.pointer.mouse_pressed);
                    // The handle has to stay while it is held, also before the pointer has moved
                    // far enough for a drag, and until the drag ends.
                    let held = tab.terminal.active_drag.is_some() || (pressing && !pressed);
                    let changed = !held
                        && tab
                            .terminal
                            .panes
                            .get_mut(&pane_id)
                            .is_some_and(|p| p.hover_drag_lane(y, pressed));
                    if !changed {
                        tx.live_only();
                    }
                }
                TabAction::Pane(PaneAction::HoverDropZone(pane_id, direction)) => {
                    let changed = match direction {
                        Some(direction) => tab.terminal.update_pane_drag_hover(pane_id, direction),
                        None => tab.terminal.leave_pane_drag_hover(&pane_id),
                    };
                    if !changed {
                        tx.live_only();
                    }
                }
                TabAction::Pane(PaneAction::CompleteDrop {
                    source,
                    target,
                    direction,
                }) => dropped = Some((source, target, direction)),
                TabAction::DividerDrag { split_id, ratio } => {
                    tab.terminal.resize_divider(split_id, ratio);
                }
                TabAction::DividerReset(split_id) => {
                    tab.terminal.resize_divider(split_id, 0.5);
                }
                _ => {}
            }
        }
        if ended_drag {
            self.end_pane_drag();
        }
        if let Some((source, target, direction)) = dropped {
            self.move_pane(&source, &target, direction);
        }
        if let Some(scope) = close_split {
            self.request_close(scope);
        }
        if toggle_sidebar {
            self.sidebar_open = !self.sidebar_open;
        }
        if open_tab_overview {
            self.open_tab_overview();
        }
    }

    /// Moves a pane next to `target`, also out of another tab, which closes with its last pane.
    pub fn move_pane(&mut self, source: &str, target: &str, direction: Direction) -> bool {
        let tab_of = |id: &str| {
            self.tabs
                .iter()
                .position(|t| t.terminal.panes.contains_key(id))
        };
        let (Some(from), Some(to)) = (tab_of(source), tab_of(target)) else {
            return false;
        };
        if source == target {
            return false;
        }
        let target_id = self.tabs[to].meta.id.clone();
        if from == to {
            let terminal = &mut self.tabs[to].terminal;
            if !terminal.tree.move_pane(source, target, direction) {
                return false;
            }
            terminal.is_maximized = false;
            terminal.focus_pane(source);
        } else {
            let extracted = self.tabs[from].terminal.extract_pane(source);
            let pane = match extracted {
                Some(extracted) => Some(extracted.pane),
                None => self.tabs.remove(from).terminal.panes.remove(source),
            };
            let Some(pane) = pane else {
                return false;
            };
            if let Some(tab) = self.tabs.iter_mut().find(|t| t.meta.id == target_id) {
                tab.terminal.split_pane(target, direction, pane);
            }
        }
        if let Some(idx) = self.tabs.iter().position(|t| t.meta.id == target_id) {
            self.select_tab(idx);
        }
        true
    }

    pub(super) fn hover_pane_over_tab(&mut self, tab_id: String, switch_at: Option<f64>) {
        let bar = &mut self.tab_bar;
        if switch_at.is_some() {
            bar.pane_drag_hover_tab = Some(tab_id);
            bar.pane_drag_switch_at = switch_at;
        } else if bar.pane_drag_hover_tab.as_ref() == Some(&tab_id) {
            bar.pane_drag_hover_tab = None;
            bar.pane_drag_switch_at = None;
        }
    }

    /// Shows the tab that a dragged pane has stayed over, so that the pane can be dropped next to
    /// any pane in there. Returns whether that changed anything.
    pub fn tick_pane_drag(&mut self, now: f64) -> bool {
        if self.tab_bar.pane_drag_switch_at.is_none_or(|due| now < due) {
            return false;
        }
        self.tab_bar.pane_drag_switch_at = None;
        let hovered = self.tab_bar.pane_drag_hover_tab.as_ref();
        let Some(idx) = self.tabs.iter().position(|t| Some(&t.meta.id) == hovered) else {
            return false;
        };
        let drag = self
            .tabs
            .iter()
            .find_map(|t| t.terminal.active_drag.as_ref());
        let Some(payload) = drag.map(|d| d.payload.clone()) else {
            return false;
        };
        if idx == self.active_tab_idx {
            return false;
        }
        self.tabs[idx].terminal.start_pane_drag(payload);
        self.select_tab(idx)
    }

    fn end_pane_drag(&mut self) {
        self.tab_bar.pane_drag_hover_tab = None;
        self.tab_bar.pane_drag_switch_at = None;
        for tab in &mut self.tabs {
            tab.terminal.cancel_pane_drag();
        }
    }

    /// A pane dropped on a tab goes to the right of that tab's active pane.
    pub(super) fn drop_pane_on_tab(&mut self, source: &str, tab_id: &str) {
        self.end_pane_drag();
        let target = self
            .tabs
            .iter()
            .find(|t| t.meta.id == tab_id && !t.terminal.panes.contains_key(source))
            .map(|t| t.terminal.active_pane_id.clone());
        if let Some(target) = target {
            self.move_pane(source, &target, Direction::Right);
        }
    }
}
