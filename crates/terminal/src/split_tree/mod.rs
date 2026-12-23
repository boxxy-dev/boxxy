//! Pure-Rust recursive binary `SplitTree` for 4-way terminal pane layouts,
//! divider resizing, directional neighbor focus/swap, and drag-and-drop reparenting.

#![forbid(unsafe_code)]

pub mod preview;
pub mod view;

use crate::pane::{PaneDragPayload, PaneState};

pub use preview::tab_preview_view;
pub use view::{
    TabAction, TabTerminalState, parse_layout_tag, tab_terminal_view, tab_terminal_view_with_tx,
};

/// Minimum and maximum split ratio bounds so no pane ever collapses to 0 px.
pub const MIN_SPLIT_RATIO: f32 = 0.12;
pub const MAX_SPLIT_RATIO: f32 = 0.88;
/// Thickness of the line between two panes in logical points.
pub const SPLIT_DIVIDER_THICKNESS: f32 = 1.0;
/// How far the area that takes hold of a divider reaches over the panes on each side.
pub const SPLIT_DIVIDER_REACH: f32 = 3.0;

/// Directional split / navigation / drop-zone target.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Direction {
    Left,
    Right,
    Up,
    Down,
}

/// Split axis matching Boxxy's terminology:
/// - `Vertical`: vertical divider separating left & right panes.
/// - `Horizontal`: horizontal divider separating top & bottom panes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SplitOrientation {
    Vertical,
    Horizontal,
}

/// Logical layout rectangle for a leaf pane within a tab viewport.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PaneRect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl PaneRect {
    #[must_use]
    pub fn center(self) -> (f32, f32) {
        (self.x + self.width * 0.5, self.y + self.height * 0.5)
    }

    #[must_use]
    pub fn contains(self, px: f32, py: f32) -> bool {
        px >= self.x && px <= self.x + self.width && py >= self.y && py <= self.y + self.height
    }
}

/// Logical layout rectangle for an interactive split divider bar.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DividerRect {
    pub split_id: u64,
    pub orientation: SplitOrientation,
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    /// Extent of the parent container along the split's resize axis.
    pub parent_extent: f32,
    /// Share of `parent_extent` the first side takes.
    pub ratio: f32,
}

/// Extracted pane transferred across tabs or windows.
pub struct ExtractedPane {
    pub pane: PaneState,
    pub was_active: bool,
}

/// Active split-pane drag-and-drop state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ActivePaneDrag {
    pub payload: PaneDragPayload,
    pub hover_target: Option<(String, Direction)>,
}

/// Recursive binary tree node representing either a leaf pane or a split container.
#[derive(Clone, Debug, PartialEq)]
pub enum SplitNode {
    Leaf {
        pane_id: String,
    },
    Split {
        id: u64,
        orientation: SplitOrientation,
        ratio: f32,
        first: Box<SplitNode>,
        second: Box<SplitNode>,
    },
}

/// Pure-Rust recursive binary split tree.
#[derive(Clone, Debug, PartialEq)]
pub struct SplitTree {
    pub root: SplitNode,
    next_split_id: u64,
}

impl SplitTree {
    #[must_use]
    pub fn single(pane_id: impl Into<String>) -> Self {
        Self {
            root: SplitNode::Leaf {
                pane_id: pane_id.into(),
            },
            next_split_id: 1,
        }
    }

    #[must_use]
    pub fn pane_count(&self) -> usize {
        count_leaves(&self.root)
    }

    #[must_use]
    pub fn has_splits(&self) -> bool {
        matches!(self.root, SplitNode::Split { .. })
    }

    #[must_use]
    pub fn pane_ids(&self) -> Vec<String> {
        let mut out = Vec::new();
        collect_leaves(&self.root, &mut out);
        out
    }

    /// How the split that directly holds `pane_id` divides, or none for a lone pane.
    #[must_use]
    pub fn parent_orientation(&self, pane_id: &str) -> Option<SplitOrientation> {
        let mut nodes = vec![&self.root];
        while let Some(node) = nodes.pop() {
            if let SplitNode::Split {
                orientation,
                first,
                second,
                ..
            } = node
            {
                for child in [first, second] {
                    if matches!(&**child, SplitNode::Leaf { pane_id: id } if id == pane_id) {
                        return Some(*orientation);
                    }
                    nodes.push(child);
                }
            }
        }
        None
    }

    /// Splits `target_id` by inserting `new_id` on the requested `direction` side.
    pub fn split_pane(
        &mut self,
        target_id: &str,
        new_id: impl Into<String>,
        direction: Direction,
    ) -> bool {
        let split_id = self.next_split_id;
        let new_id = new_id.into();
        if split_node(&mut self.root, target_id, &new_id, direction, split_id) {
            self.next_split_id += 1;
            true
        } else {
            false
        }
    }

    /// Removes `pane_id` from the tree, collapsing its parent split into the sibling.
    /// Returns `false` if `pane_id` is not found or is the only remaining pane.
    pub fn remove_pane(&mut self, pane_id: &str) -> bool {
        if matches!(&self.root, SplitNode::Leaf { pane_id: id } if id == pane_id) {
            return false;
        }
        let Some((next_root, removed)) = remove_node(self.root.clone(), pane_id) else {
            return false;
        };
        if removed {
            self.root = next_root;
        }
        removed
    }

    /// Sets the split ratio for `split_id`, clamped to `[MIN_SPLIT_RATIO, MAX_SPLIT_RATIO]`.
    pub fn set_ratio(&mut self, split_id: u64, ratio: f32) -> bool {
        set_node_ratio(
            &mut self.root,
            split_id,
            ratio.clamp(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO),
        )
    }

    /// Resets every split divider ratio in the tree to `0.5` (`ShortcutId::EqualizeSplits`).
    pub fn equalize(&mut self) -> bool {
        if !self.has_splits() {
            return false;
        }
        equalize_node(&mut self.root);
        true
    }

    /// Adjusts `split_id`'s ratio by `delta_px / parent_extent`.
    pub fn adjust_ratio(&mut self, split_id: u64, delta_px: f32, parent_extent: f32) -> bool {
        if parent_extent <= 1.0 {
            return false;
        }
        adjust_node_ratio(&mut self.root, split_id, delta_px / parent_extent)
    }

    /// Swaps the leaf positions of two panes in place without altering split ratios.
    pub fn swap_panes(&mut self, a: &str, b: &str) -> bool {
        if a == b {
            return false;
        }
        let ids = self.pane_ids();
        if !ids.iter().any(|id| id == a) || !ids.iter().any(|id| id == b) {
            return false;
        }
        swap_node_ids(&mut self.root, a, b);
        true
    }

    /// Moves `source_id` out of its current slot and re-splits `target_id` on `direction`.
    pub fn move_pane(&mut self, source_id: &str, target_id: &str, direction: Direction) -> bool {
        if source_id == target_id {
            return false;
        }
        let ids = self.pane_ids();
        if !ids.iter().any(|id| id == source_id) || !ids.iter().any(|id| id == target_id) {
            return false;
        }
        let backup = self.root.clone();
        if !self.remove_pane(source_id) {
            return false;
        }
        if !self.split_pane(target_id, source_id.to_string(), direction) {
            self.root = backup;
            return false;
        }
        true
    }

    /// Computes exact pixel rectangles for every leaf pane and every divider bar.
    #[must_use]
    pub fn layout(
        &self,
        width: f32,
        height: f32,
        divider_thickness: f32,
    ) -> (Vec<(String, PaneRect)>, Vec<DividerRect>) {
        let mut panes = Vec::new();
        let mut dividers = Vec::new();
        layout_node(
            &self.root,
            PaneRect {
                x: 0.0,
                y: 0.0,
                width: width.max(1.0),
                height: height.max(1.0),
            },
            divider_thickness.max(1.0),
            &mut panes,
            &mut dividers,
        );
        (panes, dividers)
    }

    /// Finds the nearest directional neighbor to `active_id` using center-point scoring
    /// (`dx + dy * 2.0` for Left/Right; `dy + dx * 2.0` for Up/Down).
    #[must_use]
    pub fn find_neighbor(
        &self,
        active_id: &str,
        dir: Direction,
        width: f32,
        height: f32,
    ) -> Option<String> {
        let (rects, _) = self.layout(width, height, SPLIT_DIVIDER_THICKNESS);
        if rects.len() <= 1 {
            return None;
        }
        let (_, active_rect) = rects.iter().find(|(id, _)| id == active_id)?;
        let (acx, acy) = active_rect.center();

        let mut best_id: Option<String> = None;
        let mut min_score = f32::MAX;

        for (id, rect) in &rects {
            if id == active_id {
                continue;
            }
            let (ccx, ccy) = rect.center();
            let valid = match dir {
                Direction::Left => ccx < acx - 1.0,
                Direction::Right => ccx > acx + 1.0,
                Direction::Up => ccy < acy - 1.0,
                Direction::Down => ccy > acy + 1.0,
            };
            if valid {
                let dx = (ccx - acx).abs();
                let dy = (ccy - acy).abs();
                let score = match dir {
                    Direction::Left | Direction::Right => dx + dy * 2.0,
                    Direction::Up | Direction::Down => dy + dx * 2.0,
                };
                if score < min_score {
                    min_score = score;
                    best_id = Some(id.clone());
                }
            }
        }
        best_id
    }

    /// Maps a local pointer coordinate `(local_x, local_y)` inside `rect` to one of the
    /// 4 directional split drop zones (`Left` / `Right` / `Up` / `Down`).
    #[must_use]
    pub fn hit_test_drop_zone(rect: PaneRect, local_x: f32, local_y: f32) -> Direction {
        let nx = (local_x / rect.width.max(1.0)).clamp(0.0, 1.0) - 0.5;
        let ny = (local_y / rect.height.max(1.0)).clamp(0.0, 1.0) - 0.5;
        if nx.abs() >= ny.abs() {
            if nx < 0.0 {
                Direction::Left
            } else {
                Direction::Right
            }
        } else if ny < 0.0 {
            Direction::Up
        } else {
            Direction::Down
        }
    }
}

fn equalize_node(node: &mut SplitNode) {
    if let SplitNode::Split {
        ratio,
        first,
        second,
        ..
    } = node
    {
        *ratio = 0.5;
        equalize_node(first);
        equalize_node(second);
    }
}

fn count_leaves(node: &SplitNode) -> usize {
    match node {
        SplitNode::Leaf { .. } => 1,
        SplitNode::Split { first, second, .. } => count_leaves(first) + count_leaves(second),
    }
}

fn collect_leaves(node: &SplitNode, out: &mut Vec<String>) {
    match node {
        SplitNode::Leaf { pane_id } => out.push(pane_id.clone()),
        SplitNode::Split { first, second, .. } => {
            collect_leaves(first, out);
            collect_leaves(second, out);
        }
    }
}

fn split_node(
    node: &mut SplitNode,
    target_id: &str,
    new_id: &str,
    direction: Direction,
    split_id: u64,
) -> bool {
    match node {
        SplitNode::Leaf { pane_id } if pane_id == target_id => {
            let existing = Box::new(SplitNode::Leaf {
                pane_id: pane_id.clone(),
            });
            let added = Box::new(SplitNode::Leaf {
                pane_id: new_id.to_string(),
            });
            let (orientation, first, second) = match direction {
                Direction::Left => (SplitOrientation::Vertical, added, existing),
                Direction::Right => (SplitOrientation::Vertical, existing, added),
                Direction::Up => (SplitOrientation::Horizontal, added, existing),
                Direction::Down => (SplitOrientation::Horizontal, existing, added),
            };
            *node = SplitNode::Split {
                id: split_id,
                orientation,
                ratio: 0.5,
                first,
                second,
            };
            true
        }
        SplitNode::Leaf { .. } => false,
        SplitNode::Split { first, second, .. } => {
            split_node(first, target_id, new_id, direction, split_id)
                || split_node(second, target_id, new_id, direction, split_id)
        }
    }
}

fn remove_node(node: SplitNode, target_id: &str) -> Option<(SplitNode, bool)> {
    match node {
        SplitNode::Leaf { pane_id } => {
            if pane_id == target_id {
                None
            } else {
                Some((SplitNode::Leaf { pane_id }, false))
            }
        }
        SplitNode::Split {
            id,
            orientation,
            ratio,
            first,
            second,
        } => match remove_node(*first, target_id) {
            None => Some((*second, true)),
            Some((new_first, true)) => Some((
                SplitNode::Split {
                    id,
                    orientation,
                    ratio,
                    first: Box::new(new_first),
                    second,
                },
                true,
            )),
            Some((orig_first, false)) => match remove_node(*second, target_id) {
                None => Some((orig_first, true)),
                Some((new_second, removed)) => Some((
                    SplitNode::Split {
                        id,
                        orientation,
                        ratio,
                        first: Box::new(orig_first),
                        second: Box::new(new_second),
                    },
                    removed,
                )),
            },
        },
    }
}

fn set_node_ratio(node: &mut SplitNode, split_id: u64, ratio: f32) -> bool {
    match node {
        SplitNode::Leaf { .. } => false,
        SplitNode::Split {
            id,
            ratio: r,
            first,
            second,
            ..
        } => {
            if *id == split_id {
                *r = ratio;
                return true;
            }
            set_node_ratio(first, split_id, ratio) || set_node_ratio(second, split_id, ratio)
        }
    }
}

fn adjust_node_ratio(node: &mut SplitNode, split_id: u64, delta_ratio: f32) -> bool {
    match node {
        SplitNode::Leaf { .. } => false,
        SplitNode::Split {
            id,
            ratio: r,
            first,
            second,
            ..
        } => {
            if *id == split_id {
                *r = (*r + delta_ratio).clamp(MIN_SPLIT_RATIO, MAX_SPLIT_RATIO);
                return true;
            }
            adjust_node_ratio(first, split_id, delta_ratio)
                || adjust_node_ratio(second, split_id, delta_ratio)
        }
    }
}

fn swap_node_ids(node: &mut SplitNode, a: &str, b: &str) {
    match node {
        SplitNode::Leaf { pane_id } => {
            if pane_id == a {
                *pane_id = b.to_string();
            } else if pane_id == b {
                *pane_id = a.to_string();
            }
        }
        SplitNode::Split { first, second, .. } => {
            swap_node_ids(first, a, b);
            swap_node_ids(second, a, b);
        }
    }
}

fn layout_node(
    node: &SplitNode,
    bounds: PaneRect,
    div_t: f32,
    panes: &mut Vec<(String, PaneRect)>,
    dividers: &mut Vec<DividerRect>,
) {
    match node {
        SplitNode::Leaf { pane_id } => {
            panes.push((pane_id.clone(), bounds));
        }
        SplitNode::Split {
            id,
            orientation,
            ratio,
            first,
            second,
        } => match orientation {
            SplitOrientation::Vertical => {
                let avail = (bounds.width - div_t).max(2.0);
                let first_w = (avail * *ratio).round().clamp(1.0, avail - 1.0);
                let second_w = (avail - first_w).max(1.0);
                let div_x = bounds.x + first_w;
                dividers.push(DividerRect {
                    split_id: *id,
                    orientation: *orientation,
                    x: div_x,
                    y: bounds.y,
                    width: div_t,
                    height: bounds.height,
                    parent_extent: avail,
                    ratio: *ratio,
                });
                layout_node(
                    first,
                    PaneRect {
                        x: bounds.x,
                        y: bounds.y,
                        width: first_w,
                        height: bounds.height,
                    },
                    div_t,
                    panes,
                    dividers,
                );
                layout_node(
                    second,
                    PaneRect {
                        x: div_x + div_t,
                        y: bounds.y,
                        width: second_w,
                        height: bounds.height,
                    },
                    div_t,
                    panes,
                    dividers,
                );
            }
            SplitOrientation::Horizontal => {
                let avail = (bounds.height - div_t).max(2.0);
                let first_h = (avail * *ratio).round().clamp(1.0, avail - 1.0);
                let second_h = (avail - first_h).max(1.0);
                let div_y = bounds.y + first_h;
                dividers.push(DividerRect {
                    split_id: *id,
                    orientation: *orientation,
                    x: bounds.x,
                    y: div_y,
                    width: bounds.width,
                    height: div_t,
                    parent_extent: avail,
                    ratio: *ratio,
                });
                layout_node(
                    first,
                    PaneRect {
                        x: bounds.x,
                        y: bounds.y,
                        width: bounds.width,
                        height: first_h,
                    },
                    div_t,
                    panes,
                    dividers,
                );
                layout_node(
                    second,
                    PaneRect {
                        x: bounds.x,
                        y: div_y + div_t,
                        width: bounds.width,
                        height: second_h,
                    },
                    div_t,
                    panes,
                    dividers,
                );
            }
        },
    }
}
