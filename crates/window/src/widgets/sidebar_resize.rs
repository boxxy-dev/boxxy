//! Invisible drag strip over the sidebar's right border.

#![forbid(unsafe_code)]

use rune::{Color, Cursor, Drag, El, Phase, Tx, el};

use crate::shell::{
    SIDEBAR_MAX_WIDTH, SIDEBAR_MIN_WIDTH, SIDEBAR_RESIZE_HANDLE_WIDTH, SIDEBAR_RESIZE_STEP,
    WindowAction,
};

/// Clamps `width` to the sidebar limits and to `max_width`, the space the window can spare.
#[must_use]
pub fn fit_sidebar_width(width: f32, max_width: f32) -> f32 {
    width
        .min(max_width)
        .clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH)
}

/// Drag strip covering the last `4pt` of the sidebar (inside the `5pt` scrollbar inset) plus the
/// `overhang` separator beyond it. A cancelled drag restores the starting width.
pub fn sidebar_resize_handle<S, F>(
    height: f32,
    width: f32,
    max_width: f32,
    overhang: f32,
    on_action: F,
) -> El
where
    S: 'static,
    F: Fn(&mut S, WindowAction) + 'static,
{
    el().key("sidebar-resize-handle")
        .absolute(width - SIDEBAR_RESIZE_HANDLE_WIDTH, 0.0)
        .size(SIDEBAR_RESIZE_HANDLE_WIDTH + overhang, height)
        .fill(Color::TRANSPARENT)
        .cursor(Cursor::ResizeColumn)
        .role("separator")
        .label("Resize Sidebar")
        .on_drag(move |s: &mut S, d: &mut Drag, _tx: &mut Tx| {
            if d.phase == Phase::Down {
                d.data = width;
                return;
            }
            let steps = (d.dx / SIDEBAR_RESIZE_STEP).trunc();
            let target = fit_sidebar_width(d.data + steps * SIDEBAR_RESIZE_STEP, max_width);
            let act = match d.phase {
                // An unmoved press keeps the saved width, even when a narrow window clips it.
                Phase::Up if width == d.data && (d.cancelled() || steps == 0.0) => return,
                Phase::Up if d.cancelled() => WindowAction::ResizeSidebar(d.data),
                Phase::Up => WindowAction::CommitSidebarWidth(target),
                _ if target == width => return,
                _ => WindowAction::ResizeSidebar(target),
            };
            on_action(s, act);
        })
}
