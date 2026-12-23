//! Native Rune `terminal_pane_view` composing `TerminalView`, passive Claw/Error badge,
//! pass-through OSD pills, lazy `SearchBar` / OSC 8 preview, Ghostty-style
//! top drag handle, and 4-way split drop-zone highlights.

#![forbid(unsafe_code)]

use boxxy_claw_widget::ClawInputBinding;
use boxxy_settings::PaneMoveHandleMode;
use boxxy_themes::{BoxxyTokens, boxxy_tokens, parse_rune_color, type_scale};
use boxxy_vte::view::{PointerDragInput, terminal_view_sized};
use rune::{
    Color, Cursor, Drag, El, MagnifyEvent, Phase, PointerButton, Spring, Tx, WheelEvent, col,
    effect, el, row, text,
};
use rune_kit::Kit;

use crate::pane::drag::{accept_dragged_pane, build_drag_lane, build_drop_zone};
use crate::pane::{Osc94Progress, PaneAction, PaneState};
use crate::preview::media_preview_card;
use crate::search_bar::search_bar_view;
use crate::split_tree::Direction;

/// How dark the shade over inactive panes is, out of 255.
const INACTIVE_DIM: u8 = 56;

/// Render options passed from the enclosing [`crate::split_tree::TabTerminalState`] to each pane.
#[derive(Clone, Debug)]
pub struct PaneRenderContext {
    pub tab_id: String,
    pub is_active: bool,
    /// Something over the panes has the keyboard, so no cursor blinks.
    pub keyboard_elsewhere: bool,
    pub has_splits: bool,
    pub pane_move_handle: PaneMoveHandleMode,
    /// When another pane is currently being dragged over this pane, highlights the target
    /// directional drop zone (`Left` / `Right` / `Up` / `Down`).
    pub active_drop_zone: Option<Direction>,
    /// Dim inactive split panes slightly for instant visual focus clarity.
    pub dim_inactive: bool,
    pub scale: f32,
    pub width: f32,
    pub height: f32,
}

/// Renders a single terminal pane with all overlays and interaction layers.
pub fn terminal_pane_view<S, F>(
    pane: &mut PaneState,
    ctx: &PaneRenderContext,
    kit: &Kit,
    on_action: F,
) -> El
where
    S: 'static,
    F: Fn(&mut S, PaneAction) + Clone + 'static,
{
    terminal_pane_view_with_tx(pane, ctx, kit, None, move |s: &mut S, act, _tx: &mut Tx| {
        on_action(s, act);
    })
}

/// Renders a single terminal pane with full [`Tx`]-aware pointer, selection, autoscroll,
/// context-menu, and hover event wiring.
pub fn terminal_pane_view_with_tx<S, F>(
    pane: &mut PaneState,
    ctx: &PaneRenderContext,
    kit: &Kit,
    claw_inputs: Option<&ClawInputBinding<'_, S>>,
    on_action: F,
) -> El
where
    S: 'static,
    F: Fn(&mut S, PaneAction, &mut Tx) + Clone + 'static,
{
    let tok = boxxy_tokens(kit);
    let key = format!("pane-{}", pane.id);
    let pane_w = ctx.width.max(40.0);
    let pane_h = ctx.height.max(40.0);
    pane.view.focused = ctx.is_active && !ctx.keyboard_elsewhere && pane.window_focused.get();
    pane.sync_viewport_size(pane_w, pane_h, ctx.scale);
    pane.update_shader_cursor_telemetry(pane_w, pane_h, ctx.scale);

    let (stage1_bg_mark, stage2_full_mark, stage1_cursor_mark) = pane.active_shader_marks();
    let term_el = terminal_view_sized(
        &mut pane.view,
        &format!("{key}-vte"),
        ctx.scale,
        Some((pane_w, pane_h)),
    );
    let shaded_term =
        if stage1_bg_mark.is_some() || stage2_full_mark.is_some() || stage1_cursor_mark.is_some() {
            let mut stage = el().key(format!("{key}-shader-stage")).size(pane_w, pane_h);
            if let Some(bg_mark) = stage1_bg_mark {
                let snap = pane.view.render_state.load();
                let base_bg = pane
                    .view
                    .palette
                    .resolved_background(snap.custom_colors.as_deref());
                stage = stage.fill(base_bg).child(
                    effect(bg_mark)
                        .key(format!("{key}-fx-bg"))
                        .absolute(0.0, 0.0)
                        .size(pane_w, pane_h),
                );
            }
            stage = stage.child(term_el);
            if let Some(full_mark) = stage2_full_mark {
                stage = stage.child(
                    effect(full_mark)
                        .key(format!("{key}-fx"))
                        .absolute(0.0, 0.0)
                        .size(pane_w, pane_h)
                        .effect_backdrop(true)
                        .effect_backdrop_bounded(true),
                );
            }
            if let Some(cur_mark) = stage1_cursor_mark {
                stage = stage.child(
                    effect(cur_mark)
                        .key(format!("{key}-fx-cursor"))
                        .absolute(0.0, 0.0)
                        .size(pane_w, pane_h),
                );
            }
            stage
        } else {
            term_el
        };

    let pid_drag = pane.id.clone();
    let pid_hover = pane.id.clone();
    let pid_leave = pane.id.clone();
    let pid_wheel = pane.id.clone();
    let pid_magnify = pane.id.clone();
    let pid_drop_files = pane.id.clone();
    let pid_drop_text = pane.id.clone();
    let on_drag_cb = on_action.clone();
    let on_hover_cb = on_action.clone();
    let on_leave_cb = on_action.clone();
    let on_wheel_cb = on_action.clone();
    let on_magnify_cb = on_action.clone();
    let on_drop_files_cb = on_action.clone();
    let on_drop_text_cb = on_action.clone();

    // Interactive terminal surface sits beneath interactive chrome (`SearchBar`, `AppMenu`,
    // `lazy-error-pill`, `drag-handle`, `vscroll-thumb`) so overlay controls keep their own
    // clicks while decorative pass-through OSDs (`dim`, `osc94`, `resize-osd`,
    // `vi-osd`, `claw-badge`) pass pointer gestures straight to this surface.
    let surface = el()
        .key(format!("{key}-surface"))
        .size(pane_w, pane_h)
        .pointer_buttons([PointerButton::Middle, PointerButton::Secondary])
        .on_drag(move |s: &mut S, d: &mut Drag, tx: &mut Tx| {
            if d.phase == Phase::Down {
                on_drag_cb(s, PaneAction::Focus(pid_drag.clone()), tx);
            }
            let input = PointerDragInput::from_rune(d, tx, pane_w, pane_h);
            on_drag_cb(
                s,
                PaneAction::PointerDrag {
                    pane_id: pid_drag.clone(),
                    input,
                },
                tx,
            );
            // The menu opens on the press: Rune's own secondary press waits for the release, and
            // never comes if the pointer moves or the window loses the focus before that.
            if d.phase == Phase::Down && tx.button() == PointerButton::Secondary {
                on_drag_cb(
                    s,
                    PaneAction::SecondaryPress {
                        pane_id: pid_drag.clone(),
                        x: d.x,
                        y: d.y,
                        window: (d.window[0], d.window[1]),
                        mods: tx.mods(),
                    },
                    tx,
                );
            }
        })
        .on_pointer_move_local(move |s: &mut S, p, tx: &mut Tx| {
            on_hover_cb(
                s,
                PaneAction::PointerHover {
                    pane_id: pid_hover.clone(),
                    x: p.x,
                    y: p.y,
                    mods: tx.mods(),
                },
                tx,
            );
        })
        .on_hover_change(move |s: &mut S, hovered: bool, tx: &mut Tx| {
            if !hovered {
                on_leave_cb(s, PaneAction::PointerLeave(pid_leave.clone()), tx);
            } else {
                tx.live_only();
            }
        })
        .on_wheel(move |s: &mut S, ev: WheelEvent, tx: &mut Tx| {
            on_wheel_cb(
                s,
                PaneAction::Wheel {
                    pane_id: pid_wheel.clone(),
                    event: ev,
                },
                tx,
            );
            true
        })
        .on_magnify(move |s: &mut S, ev: MagnifyEvent, tx: &mut Tx| {
            on_magnify_cb(
                s,
                PaneAction::Magnify {
                    pane_id: pid_magnify.clone(),
                    event: ev,
                },
                tx,
            );
            true
        })
        .drop_feedback(|_: &S, _| rune::DropFeedback::copy())
        .on_drop_files(move |s: &mut S, files, tx: &mut Tx| {
            on_drop_files_cb(
                s,
                PaneAction::DropFiles {
                    pane_id: pid_drop_files.clone(),
                    paths: files.to_vec(),
                },
                tx,
            );
        })
        .on_drop_text(move |s: &mut S, text, tx: &mut Tx| {
            on_drop_text_cb(
                s,
                PaneAction::DropText {
                    pane_id: pid_drop_text.clone(),
                    text: text.to_string(),
                },
                tx,
            );
        })
        .child(shaded_term);

    let mut root = el()
        .key(&key)
        .size(pane_w, pane_h)
        .clip_rounded(0.0)
        .label(format!("Terminal Pane {}", pane.id))
        .child(surface);

    // 0. Optional inset Boxxy squared vertical overlay scrollbar (`6pt` rest -> `12pt` hover).
    if !pane.hide_scrollbars
        && let Some(sb_el) =
            build_overlay_scrollbar(pane, &key, pane_w, pane_h, &tok, on_action.clone())
    {
        root = root.child(sb_el);
    }

    // 1. Top-edge `OSC 9;4` progress bar (decorative pass-through).
    if pane.show_progress
        && let Some(prog_el) = build_progress_bar(pane.osd.progress, &key, ctx.width, &tok)
    {
        root = root.child(prog_el);
    }

    // 2. Ghostty-style top hover drag lane + centered 3-dots handle. The whole pane watches the
    // pointer, so that moving onto the handle does not count as leaving.
    if pane.drag_handle_enabled(ctx.pane_move_handle, ctx.has_splits) {
        let (pid_lane, on_lane) = (pane.id.clone(), on_action.clone());
        let (pid_out, on_out) = (pane.id.clone(), on_action.clone());
        root = root
            .on_pointer_move_local(move |s: &mut S, p, tx: &mut Tx| {
                let action = PaneAction::HoverDragLane {
                    pane_id: pid_lane.clone(),
                    y: Some(p.y),
                    pressing: p.pressing,
                };
                on_lane(s, action, tx);
            })
            .on_hover_change(move |s: &mut S, hovered: bool, tx: &mut Tx| {
                if hovered {
                    tx.live_only();
                } else {
                    let action = PaneAction::HoverDragLane {
                        pane_id: pid_out.clone(),
                        y: None,
                        pressing: false,
                    };
                    on_out(s, action, tx);
                }
            });
        if pane.drag_lane_hovered {
            root = root.child(build_drag_lane(pane, ctx, &key, on_action.clone()));
        }
    }
    root = accept_dragged_pane(root, &pane.id, (pane_w, pane_h), on_action.clone());

    // 3. Passive top-right Claw corner badge + interactive lazy error pill.
    let on_badge = on_action.clone();
    if let Some(badge_el) = build_corner_badges(
        pane,
        &key,
        ctx.width,
        &tok,
        move |s: &mut S, act, tx: &mut Tx| on_badge(s, act, tx),
    ) {
        root = root.child(badge_el);
    }

    // 4. Pass-through centered `Cols × Rows` resize OSD pill (`.terminal-size-osd`).
    if let Some((cols, rows)) = pane.osd.resize_dims {
        let pill_w = 112.0_f32;
        let pill_h = 32.0_f32;
        let px = ((pane_w - pill_w) * 0.5).max(8.0);
        let py = ((pane_h - pill_h) * 0.5).max(8.0);
        root = root.child(
            el().key(format!("{key}-resize-osd"))
                .absolute(px, py)
                .size(pill_w, pill_h)
                .radius(12.0)
                .fill(tok.popover_bg.alpha(0.95))
                .border(tok.border_width, tok.ink_border)
                .box_shadow(tok.shadow_control)
                .items_center()
                .justify_center()
                .child(
                    text(format!("{cols} × {rows}"))
                        .font(type_scale::em(1.1, 700.0).mono())
                        .color(tok.popover_fg),
                ),
        );
    }

    // 5. Pass-through bottom-right Vi / Copy Mode OSD pill (`.vi-mode-osd`).
    if let Some(ref vi_label) = pane.osd.vi_badge {
        let is_visual = pane.osd.vi_is_visual
            || vi_label.contains("VISUAL")
            || vi_label.contains("LINE")
            || vi_label.contains("BLOCK");
        let badge_fg = if is_visual {
            tok.warning_bg
        } else {
            tok.accent
        };
        let pill_w = (vi_label.len() as f32 * 8.0 + 24.0).clamp(96.0, 196.0);
        let px = (pane_w - pill_w - 14.0).max(8.0);
        let py = (pane_h - 36.0).max(8.0);
        root = root.child(
            el().key(format!("{key}-vi-osd"))
                .absolute(px, py)
                .size(pill_w, 26.0)
                .radius(8.0)
                .fill(tok.popover_bg.alpha(0.92))
                .border(1.0, badge_fg.alpha(0.5))
                .box_shadow(tok.shadow_control)
                .items_center()
                .justify_center()
                .child(
                    text(vi_label.clone())
                        .font(type_scale::em(0.82, 700.0).mono())
                        .color(badge_fg),
                ),
        );
    }

    // 6. Lazily allocated auxiliary overlays (`TerminalOverlay` Claw drawer, `SearchBar`, OSC 8 `MediaPreview`).
    if let Some(ref aux) = pane.aux {
        if aux.claw_drawer_open && aux.claw_overlay.revealed {
            let pid = pane.id.clone();
            let cb = on_action.clone();
            let conversation = pane.claw_timeline().map(|timeline| {
                let (pid, cb) = (pid.clone(), cb.clone());
                // Text in the conversation keeps its own Copy menu.
                boxxy_claw_ui::virtual_conversation_view(
                    &pane.id,
                    timeline,
                    pane_w,
                    aux.claw_overlay.overlay_font_scale,
                    kit,
                    move |s: &mut S, act, tx: &mut Tx| {
                        cb(s, PaneAction::ClawTimeline(pid.clone(), act), tx);
                    },
                )
                .selection_menu(|_: &S, _, menu| menu, |_: &mut S, _, _, _| {})
            });
            let drawer_el = boxxy_claw_widget::terminal_overlay_view(
                &aux.claw_overlay,
                pane_w,
                kit,
                conversation,
                claw_inputs.and_then(|b| b.for_pane(&pane.id)).as_ref(),
                move |s: &mut S, act, tx: &mut Tx| {
                    cb(s, PaneAction::ClawOverlay(pid.clone(), act), tx);
                },
            );
            let (pid, cb) = (pane.id.clone(), on_action.clone());
            let (menu_pid, on_menu) = (pane.id.clone(), on_action.clone());
            root = root.child(
                el().key(format!("{key}-claw-pos"))
                    .absolute(0.0, 0.0)
                    .size(pane_w, pane_h)
                    .on_magnify(move |s: &mut S, event: MagnifyEvent, tx: &mut Tx| {
                        let pane_id = pid.clone();
                        cb(s, PaneAction::Magnify { pane_id, event }, tx);
                        true
                    })
                    .on_secondary_press(move |s: &mut S, p, tx: &mut Tx| {
                        let pane_id = menu_pid.clone();
                        on_menu(
                            s,
                            PaneAction::OpenDrawerMenu {
                                pane_id,
                                x: p.x,
                                y: p.y,
                            },
                            tx,
                        );
                    })
                    .child(drawer_el),
            );
        }

        if aux.search_bar.open {
            let pid = pane.id.clone();
            let cb = on_action.clone();
            if let Some(sb_el) = search_bar_view(
                &aux.search_bar,
                &format!("{key}-search"),
                kit,
                move |s: &mut S, act, tx: &mut Tx| {
                    cb(s, PaneAction::Search(pid.clone(), act), tx);
                },
            ) {
                let sb_w = 390.0_f32.min((ctx.width - 24.0).max(200.0));
                let sx = ((ctx.width - sb_w) * 0.5).max(8.0);
                let sy = (ctx.height - 54.0).max(8.0);
                root = root.child(
                    el().key(format!("{key}-search-pos"))
                        .absolute(sx, sy)
                        .child(sb_el),
                );
            }
        }

        if let Some(preview_el) = media_preview_card(
            &aux.media_preview,
            pane.preview_max,
            (pane_w, pane_h),
            &format!("{key}-preview"),
            kit,
        ) {
            root = root.child(preview_el);
        }
    }

    // 8. Inactive dimming, above the drawer (decorative pass-through).
    if ctx.has_splits && !ctx.is_active && ctx.dim_inactive {
        root = root.child(
            el().key(format!("{key}-dim"))
                .absolute(0.0, 0.0)
                .size(ctx.width.max(40.0), ctx.height.max(40.0))
                .fill(Color::srgba_u8(0, 0, 0, INACTIVE_DIM)),
        );
    }

    // 9. 4-way directional drop-zone highlight overlay during pane drag-and-drop.
    if let Some(dir) = ctx.active_drop_zone {
        let tint = pane.view.palette.foreground;
        root = root.child(build_drop_zone(dir, &key, (pane_w, pane_h), tint));
    }

    root
}

fn build_overlay_scrollbar<S, F>(
    pane: &PaneState,
    key: &str,
    width: f32,
    height: f32,
    tok: &BoxxyTokens,
    on_action: F,
) -> Option<El>
where
    S: 'static,
    F: Fn(&mut S, PaneAction, &mut Tx) + Clone + 'static,
{
    let state = pane.view.render_state.load();
    let history_size = state.total_lines.saturating_sub(state.screen_lines);
    if history_size == 0 || state.screen_lines == 0 || state.is_alt_screen {
        return None;
    }
    let visible = state.display_offset > 0
        || pane.scrollbar_pulse_until.is_some()
        || pane.scrollbar_edge_revealed
        || pane.scrollbar_hovered
        || pane.scrollbar_dragging;
    if !visible {
        return None;
    }

    let total_lines = state.total_lines as f32;
    let track_h = (height - 6.0).max(24.0);
    let thumb_h = ((state.screen_lines as f32 / total_lines) * track_h).clamp(24.0, track_h);
    let max_offset = history_size as f32;
    let scroll_frac = 1.0 - (state.display_offset as f32 / max_offset).clamp(0.0, 1.0);
    let thumb_rel_y = scroll_frac * (track_h - thumb_h);
    let expanded = pane.scrollbar_hovered || pane.scrollbar_dragging;
    let strip_w = if expanded { 12.0_f32 } else { 6.0_f32 };
    let strip_x = (width - strip_w - 5.0).max(0.0);
    let thumb_fill = if expanded {
        tok.accent
    } else {
        tok.scrollbar_thumb_rest
    };
    let (thumb_border_w, thumb_border_c) = if expanded {
        (1.5, tok.ink_border)
    } else {
        (1.0, tok.ink_border.alpha(0.55))
    };

    let pid_hover = pane.id.clone();
    let pid_drag = pane.id.clone();
    let on_hover = on_action.clone();
    let on_drag = on_action;

    let thumb = el()
        .key(format!("{key}-vscroll-thumb"))
        .absolute(0.0, thumb_rel_y)
        .size(strip_w, thumb_h)
        .motion(Spring::NONE)
        .radius(2.0)
        .fill(thumb_fill)
        .border(thumb_border_w, thumb_border_c)
        .cursor(Cursor::Default)
        .wheel_passes_below()
        .on_drag(move |s: &mut S, d: &mut Drag, tx: &mut Tx| {
            on_drag(
                s,
                PaneAction::ScrollbarDrag {
                    pane_id: pid_drag.clone(),
                    phase: d.phase,
                    dy: d.dy,
                    pane_height: height,
                    cancelled: d.cancelled(),
                },
                tx,
            );
        });

    let mut track = el()
        .key(format!("{key}-vscroll-track"))
        .absolute(strip_x, 3.0)
        .size(strip_w, track_h)
        .motion(Spring::NONE)
        .radius(2.0)
        .cursor(Cursor::Default)
        .wheel_passes_below()
        .on_hover_change(move |s: &mut S, hovered: bool, tx: &mut Tx| {
            on_hover(
                s,
                PaneAction::ScrollbarHover {
                    pane_id: pid_hover.clone(),
                    hovered,
                },
                tx,
            );
        });

    if expanded {
        track = track
            .fill(tok.window_bg.alpha(0.78))
            .border(1.0, tok.ink_border.alpha(0.45));
    }

    Some(track.child(thumb))
}

fn build_progress_bar(
    progress: Osc94Progress,
    key: &str,
    width: f32,
    tok: &BoxxyTokens,
) -> Option<El> {
    let (frac, color) = match progress {
        Osc94Progress::Hidden => return None,
        Osc94Progress::Normal(f) => (f, tok.accent),
        Osc94Progress::Error(f) => (f.max(0.15), tok.destructive_bg),
        Osc94Progress::Indeterminate => (0.35, tok.secondary),
        Osc94Progress::Paused(f) => (f.max(0.1), tok.warning_bg),
    };
    let bar_w = (width * frac.clamp(0.0, 1.0)).max(6.0);
    Some(
        el().key(format!("{key}-osc94-track"))
            .absolute(0.0, 0.0)
            .size(width, 2.0)
            .child(
                el().key(format!("{key}-osc94-fill"))
                    .absolute(0.0, 0.0)
                    .size(bar_w, 2.0)
                    .fill(color),
            ),
    )
}

fn build_corner_badges<S, F>(
    pane: &PaneState,
    key: &str,
    width: f32,
    tok: &BoxxyTokens,
    on_action: F,
) -> Option<El>
where
    S: 'static,
    F: Fn(&mut S, PaneAction, &mut Tx) + Clone + 'static,
{
    let badge = &pane.passive_badge;
    if !badge.visible || pane.is_full_screen() {
        return None;
    }

    let mut stack = col()
        .key(format!("{key}-corner-stack"))
        .w_full()
        .gap(6.0)
        .items_end();

    if badge.lazy_error {
        stack = stack.child(lazy_error_pill(pane, key, tok, on_action));
    } else if pane.hide_character_badge {
        return None;
    } else {
        let dot_color = if badge.is_evicted {
            tok.card_fg.alpha(0.45)
        } else {
            badge
                .character_hex
                .as_deref()
                .map_or(tok.accent, |hex| parse_rune_color(hex, tok.accent))
        };
        let label = match (&badge.character_name, &badge.active_tool) {
            (Some(name), Some(tool)) => format!("{name} · {tool}"),
            (Some(name), None) => name.clone(),
            (None, Some(tool)) => tool.clone(),
            (None, None) => "Claw".to_string(),
        };

        stack = stack.child(
            row()
                .key(format!("{key}-claw-badge"))
                .px(8.0)
                .py(4.0)
                .gap(6.0)
                .items_center()
                .radius(8.0)
                .fill(tok.popover_bg.alpha(0.92))
                .border(1.5, tok.ink_border)
                .child(el().size(8.0, 8.0).radius(4.0).fill(dot_color))
                .child(
                    text(label)
                        .shrink()
                        .font(type_scale::em(0.68, 700.0))
                        .color(tok.popover_fg),
                ),
        );
    }

    let right_x = (width - 260.0).max(8.0);
    Some(
        el().key(format!("{key}-corner-anchor"))
            .absolute(right_x, 10.0)
            .w(248.0)
            .child(stack),
    )
}

/// The notice about a failed command: one button asks the agent, the other dismisses it.
fn lazy_error_pill<S, F>(pane: &PaneState, key: &str, tok: &BoxxyTokens, on_action: F) -> El
where
    S: 'static,
    F: Fn(&mut S, PaneAction, &mut Tx) + Clone + 'static,
{
    let fg = tok.destructive_fg;
    let button = |name: &str, label: &'static str, action: PaneAction| {
        let on_action = on_action.clone();
        el().key(format!("{key}-lazy-error-{name}"))
            .role("button")
            .label(label)
            .help(label)
            .focusable(true)
            .press_on_return()
            .radius(999.0)
            .center()
            .hover_fill(fg.alpha(0.18))
            .on_press(move |s: &mut S, tx: &mut Tx| on_action(s, action.clone(), tx))
    };
    let label_font = type_scale::em(0.82, 700.0);
    row()
        .key(format!("{key}-lazy-error-pill"))
        .role("status")
        .label("Error Detected")
        .pl(10.0)
        .pr(4.0)
        .py(3.0)
        .gap(6.0)
        .items_center()
        .radius(999.0)
        .fill(tok.destructive_bg)
        .border(tok.border_width, tok.ink_border)
        .box_shadow(tok.shadow_control)
        .child(boxxy_gpa::icon_el(
            "boxxy-dialog-warning-symbolic",
            13.0,
            fg,
        ))
        .child(text("Error Detected").font(label_font).color(fg))
        .child(
            button(
                "diagnose",
                "Diagnose",
                PaneAction::ClickLazyError(pane.id.clone()),
            )
            .px(8.0)
            .h(22.0)
            .fill(fg.alpha(0.12))
            .child(text("Diagnose").font(label_font).color(fg)),
        )
        .child(
            button(
                "dismiss",
                "Dismiss",
                PaneAction::DismissLazyError(pane.id.clone()),
            )
            .size(22.0, 22.0)
            .child(boxxy_gpa::icon_el("boxxy-window-close-symbolic", 13.0, fg)),
        )
}
