//! Dragging a pane by its handle: the drag lane, the thumbnail under the pointer, and the half
//! of a pane that lights up where the dragged one would go.

#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::sync::Arc;

use arc_swap::ArcSwap;
use boxxy_vte::engine::term::RenderState;
use boxxy_vte::view::{
    TerminalPalette, TerminalViewConfig, TerminalViewState, terminal_view_sized,
};
use rune::{Color, Cursor, El, Tx, el, row};

use crate::pane::view::PaneRenderContext;
use crate::pane::{PaneAction, PaneDragPayload, PaneState};
use crate::split_tree::{Direction, PaneRect, SplitTree};

const HANDLE: (f32, f32) = (44.0, 20.0);
/// Size of the thumbnail relative to its pane.
const PREVIEW_SCALE: f32 = 0.22;
const PREVIEW_RADIUS: f32 = 6.0;
/// How much of the text color the half of a pane under a dragged one gets.
const DROP_ZONE_ALPHA: f32 = 0.12;

/// The terminal of a dragged pane, drawn small. It has its own view state, because the drag goes
/// on when the pane itself is no longer shown.
struct PanePreview {
    render_state: Arc<ArcSwap<RenderState>>,
    config: TerminalViewConfig,
    palette: TerminalPalette,
    pane_size: (f32, f32),
    scale: f32,
    view: RefCell<Option<TerminalViewState>>,
}

impl PanePreview {
    fn new(pane: &PaneState, ctx: &PaneRenderContext) -> Self {
        Self {
            render_state: pane.view.render_state.clone(),
            config: TerminalViewConfig {
                draw_background: true,
                ..pane.view.config.clone()
            },
            palette: pane.view.palette.clone(),
            pane_size: (ctx.width.max(40.0), ctx.height.max(40.0)),
            scale: ctx.scale,
            view: RefCell::new(None),
        }
    }

    fn size(&self) -> [f32; 2] {
        [self.pane_size.0, self.pane_size.1].map(|side| side * PREVIEW_SCALE)
    }

    fn view(&self) -> El {
        let mut slot = self.view.borrow_mut();
        let view = slot.get_or_insert_with(|| {
            let mut view = TerminalViewState::new(self.render_state.clone());
            view.config = self.config.clone();
            view.palette = self.palette.clone();
            view.focused = false;
            view
        });
        let [w, h] = self.size();
        let terminal =
            terminal_view_sized(view, "pane-drag-preview", self.scale, Some(self.pane_size));
        el().size(w, h)
            .radius(PREVIEW_RADIUS)
            .clip_rounded(PREVIEW_RADIUS)
            .shadow(4.0, 14.0, Color::BLACK.alpha(0.4))
            .child(
                terminal
                    .absolute(0.0, 0.0)
                    .origin(0.0, 0.0)
                    .scale(PREVIEW_SCALE),
            )
    }
}

pub(super) fn build_drag_lane<S, F>(
    pane: &PaneState,
    ctx: &PaneRenderContext,
    key: &str,
    on_action: F,
) -> El
where
    S: 'static,
    F: Fn(&mut S, PaneAction, &mut Tx) + Clone + 'static,
{
    let hx = ((ctx.width - HANDLE.0) * 0.5).max(8.0);
    let fg = pane.view.palette.foreground;
    let payload = PaneDragPayload {
        pane_id: pane.id.clone(),
        tab_id: ctx.tab_id.clone(),
    };
    let started = payload.clone();
    let preview = PanePreview::new(pane, ctx);
    let [preview_w, preview_h] = preview.size();
    let on_start = on_action.clone();
    let on_end = on_action;

    let mut handle = row()
        .key(format!("{key}-drag-handle"))
        .absolute(hx, 0.0)
        .size(HANDLE.0, HANDLE.1)
        .gap(4.0)
        .items_center()
        .justify_center()
        .label("Move Split Pane")
        .cursor(Cursor::Grab)
        .drag_payload(payload)
        .drag_preview(move |_: &S| preview.view())
        // Rune keeps the grabbed point of the handle under the pointer, so this centers the
        // thumbnail there.
        .drag_ghost_offset((HANDLE.0 - preview_w) * 0.5, (HANDLE.1 - preview_h) * 0.5)
        .on_payload_drag_start(move |s: &mut S, _, tx: &mut Tx| {
            on_start(s, PaneAction::StartPaneDrag(started.clone()), tx);
        })
        .on_payload_drag_end(move |s: &mut S, _, tx: &mut Tx| {
            on_end(s, PaneAction::EndPaneDrag, tx);
        });
    for _ in 0..3 {
        handle = handle.child(el().size(4.0, 4.0).radius(2.0).fill(fg.alpha(0.85)));
    }

    // Only the handle takes presses. The rest of the lane leaves them to the terminal.
    el().key(format!("{key}-drag-lane"))
        .absolute(0.0, 0.0)
        .size(ctx.width, HANDLE.1)
        .fill(fg.alpha(0.10))
        .child(handle)
}

/// Lets another pane be dropped on the side of this one that is nearest to the pointer.
pub(super) fn accept_dragged_pane<S, F>(
    root: El,
    pane_id: &str,
    size: (f32, f32),
    on_action: F,
) -> El
where
    S: 'static,
    F: Fn(&mut S, PaneAction, &mut Tx) + Clone + 'static,
{
    let side = move |x: f32, y: f32| {
        let rect = PaneRect {
            x: 0.0,
            y: 0.0,
            width: size.0,
            height: size.1,
        };
        SplitTree::hit_test_drop_zone(rect, x, y)
    };
    let own_id = pane_id.to_string();
    let hover_id = pane_id.to_string();
    let target = pane_id.to_string();
    let on_hover = on_action.clone();
    root.accepts_payload(move |_: &S, payload| {
        payload
            .downcast_ref::<PaneDragPayload>()
            .is_some_and(|dragged| dragged.pane_id != own_id)
    })
    .on_payload_hover(move |s: &mut S, hover, tx: &mut Tx| {
        let direction = hover.point().map(|p| side(p.x, p.y));
        on_hover(
            s,
            PaneAction::HoverDropZone(hover_id.clone(), direction),
            tx,
        );
    })
    .on_payload_drop_as(
        move |s: &mut S, dragged: &PaneDragPayload, p, tx: &mut Tx| {
            let action = PaneAction::CompleteDrop {
                source: dragged.pane_id.clone(),
                target: target.clone(),
                direction: side(p.x, p.y),
            };
            on_action(s, action, tx);
        },
    )
}

/// Lights up the half of a pane that the dragged one would take.
pub(super) fn build_drop_zone(
    dir: Direction,
    key: &str,
    (width, height): (f32, f32),
    tint: Color,
) -> El {
    let (half_w, half_h) = (width * 0.5, height * 0.5);
    let (x, y, w, h, label) = match dir {
        Direction::Left => (0.0, 0.0, half_w, height, "Split Left"),
        Direction::Right => (half_w, 0.0, half_w, height, "Split Right"),
        Direction::Up => (0.0, 0.0, width, half_h, "Split Above"),
        Direction::Down => (0.0, half_h, width, half_h, "Split Below"),
    };
    el().key(format!("{key}-drop-zone-{dir:?}"))
        .absolute(x, y)
        .size(w, h)
        .fill(tint.alpha(DROP_ZONE_ALPHA))
        .label(label)
}
