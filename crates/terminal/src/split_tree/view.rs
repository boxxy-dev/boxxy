//! Tab-level terminal container (`TabTerminalState`) and Rune `tab_terminal_view`
//! rendering the seamless tab-wide background image underlay, recursive `SplitTree`
//! panes, interactive dividers, maximized pane mode, and 4-way drop-zone preview.

#![forbid(unsafe_code)]

use std::collections::HashMap;

use boxxy_claw_widget::ClawInputBinding;
use boxxy_settings::PaneMoveHandleMode;
use boxxy_themes::boxxy_tokens;
use rune::{Color, Cursor, Drag, El, Phase, Pixels, SurfaceFit, Transition, Tx, el};
use rune_kit::Kit;

use crate::pane::view::{PaneRenderContext, terminal_pane_view_with_tx};
use crate::pane::{PaneAction, PaneDragPayload, PaneState, new_pane_id};
use crate::split_tree::{
    ActivePaneDrag, Direction, ExtractedPane, SPLIT_DIVIDER_REACH, SPLIT_DIVIDER_THICKNESS,
    SplitOrientation, SplitTree,
};

/// How much of the text color the line between two panes has.
pub(super) const DIVIDER_ALPHA: f32 = 0.15;

/// Actions emitted by [`tab_terminal_view`] back to the owning window.
#[derive(Clone, Debug, PartialEq)]
pub enum TabAction {
    Pane(PaneAction),
    DividerDrag { split_id: u64, ratio: f32 },
    DividerReset(u64),
}

/// Complete state for a single terminal tab managing one or more split panes.
pub struct TabTerminalState {
    pub id: String,
    /// Names this tab in the layout tags of its shells. Unlike `id`, never used by another tab.
    layout_key: String,
    pub tree: SplitTree,
    pub panes: HashMap<String, PaneState>,
    pub active_pane_id: String,
    pub is_maximized: bool,
    pub pane_move_handle: PaneMoveHandleMode,
    pub dim_inactive_panes: bool,
    /// Optional seamless tab-wide background image rendered beneath all panes.
    pub background_image: Option<Pixels>,
    /// The window behind the panes shows through.
    pub see_through: bool,
    pub active_drag: Option<ActivePaneDrag>,
    /// Something over the panes has the keyboard. The window keeps this up to date.
    pub keyboard_elsewhere: bool,
}

impl TabTerminalState {
    #[must_use]
    pub fn new(tab_id: impl Into<String>, initial_pane: PaneState) -> Self {
        let active_pane_id = initial_pane.id.clone();
        let tree = SplitTree::single(active_pane_id.clone());
        let mut panes = HashMap::new();
        panes.insert(active_pane_id.clone(), initial_pane);
        Self {
            id: tab_id.into(),
            layout_key: new_pane_id(),
            tree,
            panes,
            active_pane_id,
            is_maximized: false,
            pane_move_handle: PaneMoveHandleMode::SplitPanesOnly,
            dim_inactive_panes: true,
            background_image: None,
            see_through: false,
            active_drag: None,
            keyboard_elsewhere: false,
        }
    }

    #[must_use]
    pub fn has_splits(&self) -> bool {
        self.tree.has_splits()
    }

    #[must_use]
    pub fn pane_count(&self) -> usize {
        self.panes.len()
    }

    #[must_use]
    pub fn active_pane(&self) -> Option<&PaneState> {
        self.panes.get(&self.active_pane_id)
    }

    pub fn active_pane_mut(&mut self) -> Option<&mut PaneState> {
        self.panes.get_mut(&self.active_pane_id)
    }

    /// Splits the currently active pane on `direction` side with `new_pane` and focuses it.
    pub fn split_active(&mut self, direction: Direction, new_pane: PaneState) -> bool {
        let target = self.active_pane_id.clone();
        self.split_pane(&target, direction, new_pane)
    }

    /// Splits `target_id` on `direction` side with `new_pane` and focuses `new_pane`, which starts
    /// in the same folder unless it has one.
    pub fn split_pane(
        &mut self,
        target_id: &str,
        direction: Direction,
        mut new_pane: PaneState,
    ) -> bool {
        if self.is_maximized {
            self.is_maximized = false;
        }
        let new_id = new_pane.id.clone();
        if !self.tree.split_pane(target_id, new_id.clone(), direction) {
            return false;
        }
        if new_pane.working_dir.is_none() {
            let target = self.panes.get(target_id);
            new_pane.working_dir = target.and_then(|p| p.working_dir.clone());
        }
        self.panes.insert(new_id.clone(), new_pane);
        self.active_pane_id = new_id;
        true
    }

    /// Focuses `pane_id` if present in this tab.
    pub fn focus_pane(&mut self, pane_id: &str) -> bool {
        if self.panes.contains_key(pane_id) {
            self.active_pane_id = pane_id.to_string();
            true
        } else {
            false
        }
    }

    /// Moves focus to the nearest directional neighbor pane.
    pub fn focus_direction(&mut self, dir: Direction, width: f32, height: f32) -> bool {
        if self.is_maximized {
            return false;
        }
        if let Some(next_id) = self
            .tree
            .find_neighbor(&self.active_pane_id, dir, width, height)
        {
            self.active_pane_id = next_id;
            true
        } else {
            false
        }
    }

    /// Swaps the active pane with its nearest directional neighbor.
    pub fn swap_direction(&mut self, dir: Direction, width: f32, height: f32) -> bool {
        if self.is_maximized {
            return false;
        }
        let Some(neighbor) = self
            .tree
            .find_neighbor(&self.active_pane_id, dir, width, height)
        else {
            return false;
        };
        let active = self.active_pane_id.clone();
        self.tree.swap_panes(&active, &neighbor)
    }

    /// Toggles maximize/unmaximize for the active pane when multiple splits exist.
    pub fn toggle_maximize(&mut self) -> bool {
        if !self.has_splits() && !self.is_maximized {
            return false;
        }
        self.is_maximized = !self.is_maximized;
        true
    }

    /// Extracts `pane_id` from this tab (returns `None` if it is the last pane or unknown).
    pub fn extract_pane(&mut self, pane_id: &str) -> Option<ExtractedPane> {
        if self.panes.len() <= 1 || !self.panes.contains_key(pane_id) {
            return None;
        }
        if !self.tree.remove_pane(pane_id) {
            return None;
        }
        let pane = self.panes.remove(pane_id)?;
        let was_active = self.active_pane_id == pane_id;
        if was_active && let Some(first_remaining) = self.tree.pane_ids().into_iter().next() {
            self.active_pane_id = first_remaining;
        }
        if !self.has_splits() {
            self.is_maximized = false;
        }
        Some(ExtractedPane { pane, was_active })
    }

    /// Closes `pane_id` inside this tab. Returns `true` if removed, `false` if last pane.
    pub fn close_pane(&mut self, pane_id: &str) -> bool {
        self.extract_pane(pane_id).is_some()
    }

    /// Tag that lets the shells of a tab come back as one tab: `<tab>::<position>::<v|h|root>`.
    #[must_use]
    pub fn layout_tag(&self, pane_id: &str) -> String {
        let direction = match self.tree.parent_orientation(pane_id) {
            None => "root",
            Some(SplitOrientation::Vertical) => "v",
            Some(SplitOrientation::Horizontal) => "h",
        };
        let position = self.panes.len().saturating_sub(1);
        format!("{}::{position}::{direction}", self.layout_key)
    }

    /// Starts a split-pane drag operation.
    pub fn start_pane_drag(&mut self, payload: PaneDragPayload) {
        self.active_drag = Some(ActivePaneDrag {
            payload,
            hover_target: None,
        });
    }

    /// Updates the hovered drop-zone target during an active pane drag. Returns whether it changed.
    pub fn update_pane_drag_hover(&mut self, target_pane_id: String, direction: Direction) -> bool {
        let Some(drag) = &mut self.active_drag else {
            return false;
        };
        let target =
            (drag.payload.pane_id != target_pane_id).then_some((target_pane_id, direction));
        let changed = drag.hover_target != target;
        drag.hover_target = target;
        changed
    }

    /// Completes an intra-tab pane drag-and-drop move, returning `true` if the layout changed.
    pub fn complete_pane_drag(&mut self) -> bool {
        let Some(drag) = self.active_drag.take() else {
            return false;
        };
        let Some((target_id, dir)) = drag.hover_target else {
            return false;
        };
        if self.tree.move_pane(&drag.payload.pane_id, &target_id, dir) {
            self.active_pane_id = drag.payload.pane_id;
            true
        } else {
            false
        }
    }

    /// The dragged pane left `target_pane_id`. Returns whether that was the drop target.
    pub fn leave_pane_drag_hover(&mut self, target_pane_id: &str) -> bool {
        if let Some(drag) = &mut self.active_drag
            && drag
                .hover_target
                .as_ref()
                .is_some_and(|(id, _)| id == target_pane_id)
        {
            drag.hover_target = None;
            return true;
        }
        false
    }

    /// Ends a drag and hides the handle it started from.
    pub fn cancel_pane_drag(&mut self) {
        if let Some(drag) = self.active_drag.take()
            && let Some(pane) = self.panes.get_mut(&drag.payload.pane_id)
        {
            pane.drag_lane_hovered = false;
        }
    }

    /// Equalizes all split ratios in this tab to `0.5`.
    pub fn equalize_splits(&mut self) -> bool {
        self.tree.equalize()
    }

    /// Resizes a split divider directly by ratio (`0.12..=0.88`).
    pub fn resize_divider(&mut self, split_id: u64, ratio: f32) -> bool {
        self.tree.set_ratio(split_id, ratio)
    }
}

/// Reads a [`TabTerminalState::layout_tag`] into its tab, position and split direction.
#[must_use]
pub fn parse_layout_tag(tag: &str) -> (&str, usize, Direction) {
    let mut parts = tag.split("::");
    let tab = parts.next().unwrap_or(tag);
    let position = parts.next().and_then(|p| p.parse().ok()).unwrap_or(0);
    let direction = match parts.next() {
        Some("h") => Direction::Down,
        _ => Direction::Right,
    };
    (tab, position, direction)
}

/// Renders the entire tab terminal workspace: optional tab-wide background image underlay,
/// recursive `SplitTree` panes (or single maximized pane), and interactive dividers.
pub fn tab_terminal_view<S, F>(
    tab: &mut TabTerminalState,
    width: f32,
    height: f32,
    scale: f32,
    kit: &Kit,
    on_action: F,
) -> El
where
    S: 'static,
    F: Fn(&mut S, TabAction) + Clone + 'static,
{
    tab_terminal_view_with_tx(
        tab,
        width,
        height,
        scale,
        kit,
        None,
        move |s: &mut S, act, _tx| {
            on_action(s, act);
        },
    )
}

/// Renders the entire tab terminal workspace with [`Tx`]-aware pointer, selection, autoscroll,
/// and clipboard event routing.
pub fn tab_terminal_view_with_tx<S, F>(
    tab: &mut TabTerminalState,
    width: f32,
    height: f32,
    scale: f32,
    kit: &Kit,
    claw_inputs: Option<&ClawInputBinding<'_, S>>,
    on_action: F,
) -> El
where
    S: 'static,
    F: Fn(&mut S, TabAction, &mut Tx) + Clone + 'static,
{
    let tok = boxxy_tokens(kit);
    let w = width.max(80.0);
    let h = height.max(80.0);
    let has_splits = tab.has_splits();

    let mut root = el()
        .key(format!("tab-term-{}", tab.id))
        // Two half-faded terminals let the window show through: a flash on every tab switch.
        .transition(Transition::none())
        .mount_whole()
        .size(w, h)
        .clip_rounded(0.0)
        .fill(if tab.see_through {
            Color::TRANSPARENT
        } else {
            tok.window_bg
        })
        .label(format!("Terminal Tab {}", tab.id));

    // Seamless tab-wide background image underlay spanning all splits.
    if let Some(ref bg_px) = tab.background_image {
        root = root.child(
            el().key(format!("tab-bg-{}", tab.id))
                .absolute(0.0, 0.0)
                .size(w, h)
                .pixels_fit(bg_px, SurfaceFit::Fill)
                .clip_rounded(0.0),
        );
    }

    let hover_drop = tab
        .active_drag
        .as_ref()
        .and_then(|d| d.hover_target.clone());

    if tab.is_maximized {
        let active_id = tab.active_pane_id.clone();
        if let Some(pane) = tab.panes.get_mut(&active_id) {
            let ctx = PaneRenderContext {
                tab_id: tab.id.clone(),
                is_active: true,
                keyboard_elsewhere: tab.keyboard_elsewhere,
                has_splits: false,
                pane_move_handle: tab.pane_move_handle,
                active_drop_zone: hover_drop
                    .filter(|(target, _)| *target == active_id)
                    .map(|(_, dir)| dir),
                dim_inactive: false,
                scale,
                width: w,
                height: h,
            };
            let cb = on_action;
            let pane_el = terminal_pane_view_with_tx(
                pane,
                &ctx,
                kit,
                claw_inputs,
                move |s: &mut S, act, tx| {
                    cb(s, TabAction::Pane(act), tx);
                },
            );
            root = root.child(
                el().key(format!("tab-max-slot-{active_id}"))
                    .absolute(0.0, 0.0)
                    .size(w, h)
                    .child(pane_el),
            );
        }
        return root;
    }

    let (pane_rects, dividers) = tab.tree.layout(w, h, SPLIT_DIVIDER_THICKNESS);

    for (pane_id, rect) in pane_rects {
        let is_active = pane_id == tab.active_pane_id;
        let active_drop_zone = hover_drop
            .as_ref()
            .filter(|(tid, _)| *tid == pane_id)
            .map(|(_, dir)| *dir);

        if let Some(pane) = tab.panes.get_mut(&pane_id) {
            let ctx = PaneRenderContext {
                tab_id: tab.id.clone(),
                is_active,
                keyboard_elsewhere: tab.keyboard_elsewhere,
                has_splits,
                pane_move_handle: tab.pane_move_handle,
                active_drop_zone,
                dim_inactive: tab.dim_inactive_panes,
                scale,
                width: rect.width,
                height: rect.height,
            };
            let cb = on_action.clone();
            let pane_el = terminal_pane_view_with_tx(
                pane,
                &ctx,
                kit,
                claw_inputs,
                move |s: &mut S, act, tx| {
                    cb(s, TabAction::Pane(act), tx);
                },
            );
            root = root.child(
                el().key(format!("split-slot-{pane_id}"))
                    .absolute(rect.x, rect.y)
                    .size(rect.width, rect.height)
                    .child(pane_el),
            );
        }
    }

    // Faint lines between the panes, each inside a wider strip that takes hold of it.
    let line_color = tok.window_fg.alpha(DIVIDER_ALPHA);
    for div in dividers {
        let (cursor, reach_x, reach_y) = match div.orientation {
            SplitOrientation::Vertical => (Cursor::ResizeEw, SPLIT_DIVIDER_REACH, 0.0),
            SplitOrientation::Horizontal => (Cursor::ResizeNs, 0.0, SPLIT_DIVIDER_REACH),
        };
        let split_id = div.split_id;
        let cb = on_action.clone();
        root = root.child(
            el().key(format!("split-divider-{split_id}"))
                .absolute(div.x - reach_x, div.y - reach_y)
                .size(div.width + reach_x * 2.0, div.height + reach_y * 2.0)
                .cursor(cursor)
                .role("separator")
                .label(format!("Split Divider {split_id}"))
                .on_drag(move |s: &mut S, d: &mut Drag, tx: &mut Tx| {
                    if d.phase == Phase::Down {
                        d.data = div.ratio;
                        if d.clicks == 2 {
                            d.data = 0.5;
                            cb(s, TabAction::DividerReset(split_id), tx);
                        }
                        return;
                    }
                    let travel = match div.orientation {
                        _ if d.cancelled() => 0.0,
                        SplitOrientation::Vertical => d.dx,
                        SplitOrientation::Horizontal => d.dy,
                    };
                    let ratio = d.data + travel / div.parent_extent;
                    if ratio == div.ratio {
                        tx.live_only();
                        return;
                    }
                    cb(s, TabAction::DividerDrag { split_id, ratio }, tx);
                })
                .child(
                    el().key(format!("split-line-{split_id}"))
                        .absolute(reach_x, reach_y)
                        .size(div.width, div.height)
                        .fill(line_color),
                ),
        );
    }

    root
}
