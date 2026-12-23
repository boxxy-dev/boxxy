//! A small picture of a tab: what its panes show, without anything to press.

#![forbid(unsafe_code)]

use boxxy_themes::boxxy_tokens;
use boxxy_vte::view::terminal_view_sized;
use rune::{Anim, Cursor, El, SurfaceFit, el};
use rune_kit::Kit;

use super::view::DIVIDER_ALPHA;
use super::{PaneRect, SPLIT_DIVIDER_THICKNESS, TabTerminalState};

/// Draws the tab as it looks at `size`, scaled down to `width`. The panes keep their own size.
pub fn tab_preview_view(
    tab: &mut TabTerminalState,
    size: (f32, f32),
    width: f32,
    scale: f32,
    kit: &Kit,
) -> El {
    let tok = boxxy_tokens(kit);
    let (w, h) = size;
    let shrink = width / w;
    let key = format!("tab-preview-{}", tab.id);

    let (rects, dividers) = if tab.is_maximized {
        let whole = PaneRect {
            x: 0.0,
            y: 0.0,
            width: w,
            height: h,
        };
        (vec![(tab.active_pane_id.clone(), whole)], Vec::new())
    } else {
        tab.tree.layout(w, h, SPLIT_DIVIDER_THICKNESS)
    };

    let mut content = el()
        .key(format!("{key}-content"))
        .absolute(0.0, 0.0)
        .size(w, h)
        .origin(0.0, 0.0)
        .scale(shrink)
        .scale_motion(Anim::INSTANT);
    if let Some(image) = &tab.background_image {
        content = content.child(
            el().key(format!("{key}-image"))
                .absolute(0.0, 0.0)
                .size(w, h)
                .pixels_fit(image, SurfaceFit::Fill),
        );
    }
    for (pane_id, rect) in rects {
        if let Some(pane) = tab.panes.get_mut(&pane_id) {
            pane.view.focused = false;
            let size = Some((rect.width, rect.height));
            let grid =
                terminal_view_sized(&mut pane.view, &format!("{key}-{pane_id}"), scale, size);
            content = content.child(grid.absolute(rect.x, rect.y).cursor(Cursor::Default));
        }
    }
    for line in dividers {
        content = content.child(
            el().key(format!("{key}-line-{}", line.split_id))
                .absolute(line.x, line.y)
                .size(line.width, line.height)
                .fill(tok.window_fg.alpha(DIVIDER_ALPHA)),
        );
    }

    // See-through panes draw no background of their own.
    let background = tab.active_pane().map(|p| p.view.palette.background);
    el().key(key)
        .size(width, h * shrink)
        .clip_rounded(0.0)
        .fill(background.unwrap_or(tok.window_bg))
        .a11y_hidden()
        .child(content)
}
