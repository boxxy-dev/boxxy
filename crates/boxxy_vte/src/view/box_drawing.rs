//! Procedural pixel-snapped vector geometry (`rune::Shape`) for Box Drawing
//! (`U+2500..=U+257F`), Block Elements (`U+2580..=U+259F`), and Powerline caps &
//! separators (`U+E0B0..=U+E0BF`).
//!
//! Renders cell-filling borders, fractional blocks, quadrants, and Powerline rounded
//! pills/triangles directly into the row's vector `Shape` spanning exact `[x0, y0, cw, ch]`
//! cell boundaries so TUI borders and prompt pills never suffer font-advance gaps or
//! fractional Wayland DPI (`1.0×`–`2.0×`) hairline seams.

use rune::{Color, LineCap, Shape};

/// Returns `true` when `c` is rendered procedurally as vector cell geometry rather
/// than shaped through a font glyph.
#[inline]
#[must_use]
pub const fn is_procedural_cell_char(c: char) -> bool {
    matches!(
        c,
        '\u{2500}'..='\u{257F}' | '\u{2580}'..='\u{259F}' | '\u{E0B0}'..='\u{E0BF}'
    )
}

/// Appends procedural cell-filling vector geometry for `c` inside `[x0, y0, cw, ch]`
/// when `c` is a supported Box Drawing, Block Element, or Powerline symbol.
///
/// Returns `(updated_shape, true)` when handled procedurally, or `(shape, false)`
/// when `c` should be shaped normally as a font glyph.
#[must_use]
pub fn try_append_cell_shape(
    shape: Shape,
    c: char,
    x0: f32,
    y0: f32,
    cw: f32,
    ch: f32,
    color: Color,
) -> (Shape, bool) {
    if cw <= 0.0 || ch <= 0.0 {
        return (shape, is_procedural_cell_char(c));
    }
    match c {
        '\u{2500}'..='\u{257F}' => (append_box_drawing(shape, c, x0, y0, cw, ch, color), true),
        '\u{2580}'..='\u{259F}' => (append_block_element(shape, c, x0, y0, cw, ch, color), true),
        '\u{E0B0}'..='\u{E0BF}' => (append_powerline(shape, c, x0, y0, cw, ch, color), true),
        _ => (shape, false),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
enum Arm {
    None = 0,
    Light = 1,
    Heavy = 2,
    Double = 3,
}

const N: Arm = Arm::None;
const L: Arm = Arm::Light;
const H: Arm = Arm::Heavy;
const D: Arm = Arm::Double;

/// 4-arm descriptors `[left, up, right, down]` for `U+2500..=U+257F`.
/// Dashed (`04..=0B`, `4C..=4F`), rounded arcs (`6D..=70`), and diagonals (`71..=73`)
/// are dispatched before consulting this table.
const BOX_ARMS: [[Arm; 4]; 128] = [
    // 2500..=250F
    [L, N, L, N], // 2500 ─
    [H, N, H, N], // 2501 ━
    [N, L, N, L], // 2502 │
    [N, H, N, H], // 2503 ┃
    [N, N, N, N], // 2504 ┄ (dashed)
    [N, N, N, N], // 2505 ┅ (dashed)
    [N, N, N, N], // 2506 ┆ (dashed)
    [N, N, N, N], // 2507 ┇ (dashed)
    [N, N, N, N], // 2508 ┈ (dashed)
    [N, N, N, N], // 2509 ┉ (dashed)
    [N, N, N, N], // 250A ┊ (dashed)
    [N, N, N, N], // 250B ┋ (dashed)
    [N, N, L, L], // 250C ┌
    [N, N, H, L], // 250D ┍
    [N, N, L, H], // 250E ┎
    [N, N, H, H], // 250F ┏
    // 2510..=251F
    [L, N, N, L], // 2510 ┐
    [H, N, N, L], // 2511 ┑
    [L, N, N, H], // 2512 ┒
    [H, N, N, H], // 2513 ┓
    [N, L, L, N], // 2514 └
    [N, L, H, N], // 2515 ┕
    [N, H, L, N], // 2516 ┖
    [N, H, H, N], // 2517 ┗
    [L, L, N, N], // 2518 ┘
    [H, L, N, N], // 2519 ┙
    [L, H, N, N], // 251A ┚
    [H, H, N, N], // 251B ┛
    [N, L, L, L], // 251C ├
    [N, L, H, L], // 251D ┝
    [N, H, L, L], // 251E ┞
    [N, L, L, H], // 251F ┟
    // 2520..=252F
    [N, H, L, H], // 2520 ┠
    [N, H, H, L], // 2521 ┡
    [N, L, H, H], // 2522 ┢
    [N, H, H, H], // 2523 ┣
    [L, L, N, L], // 2524 ┤
    [H, L, N, L], // 2525 ┥
    [L, H, N, L], // 2526 ┦
    [L, L, N, H], // 2527 ┧
    [L, H, N, H], // 2528 ┨
    [H, H, N, L], // 2529 ┩
    [H, L, N, H], // 252A ┪
    [H, H, N, H], // 252B ┫
    [L, N, L, L], // 252C ┬
    [H, N, L, L], // 252D ┭
    [L, N, H, L], // 252E ┮
    [H, N, H, L], // 252F ┯
    // 2530..=253F
    [L, N, L, H], // 2530 ┰
    [H, N, L, H], // 2531 ┱
    [L, N, H, H], // 2532 ┲
    [H, N, H, H], // 2533 ┳
    [L, L, L, N], // 2534 ┴
    [H, L, L, N], // 2535 ┵
    [L, L, H, N], // 2536 ┶
    [H, L, H, N], // 2537 ┷
    [L, H, L, N], // 2538 ┸
    [H, H, L, N], // 2539 ┹
    [L, H, H, N], // 253A ┺
    [H, H, H, N], // 253B ┻
    [L, L, L, L], // 253C ┼
    [H, L, L, L], // 253D ┽
    [L, L, H, L], // 253E ┾
    [H, L, H, L], // 253F ┿
    // 2540..=254F
    [L, H, L, L], // 2540 ╀
    [L, L, L, H], // 2541 ╁
    [L, H, L, H], // 2542 ╂
    [H, H, L, L], // 2543 ╃
    [L, H, H, L], // 2544 ╄
    [H, L, L, H], // 2545 ╅
    [L, L, H, H], // 2546 ╆
    [H, H, H, L], // 2547 ╇
    [H, L, H, H], // 2548 ╈
    [H, H, L, H], // 2549 ╉
    [L, H, H, H], // 254A ╊
    [H, H, H, H], // 254B ╋
    [N, N, N, N], // 254C ╌ (dashed)
    [N, N, N, N], // 254D ╍ (dashed)
    [N, N, N, N], // 254E ╎ (dashed)
    [N, N, N, N], // 254F ╏ (dashed)
    // 2550..=255F
    [D, N, D, N], // 2550 ═
    [N, D, N, D], // 2551 ║
    [N, N, D, L], // 2552 ╒
    [N, N, L, D], // 2553 ╓
    [N, N, D, D], // 2554 ╔
    [D, N, N, L], // 2555 ╕
    [L, N, N, D], // 2556 ╖
    [D, N, N, D], // 2557 ╗
    [N, L, D, N], // 2558 ╘
    [N, D, L, N], // 2559 ╙
    [N, D, D, N], // 255A ╚
    [D, L, N, N], // 255B ╛
    [L, D, N, N], // 255C ╜
    [D, D, N, N], // 255D ╝
    [N, L, D, L], // 255E ╞
    [N, D, L, D], // 255F ╟
    // 2560..=256F
    [N, D, D, D], // 2560 ╠
    [D, L, N, L], // 2561 ╡
    [L, D, N, D], // 2562 ╢
    [D, D, N, D], // 2563 ╣
    [D, N, D, L], // 2564 ╤
    [L, N, L, D], // 2565 ╥
    [D, N, D, D], // 2566 ╦
    [D, L, D, N], // 2567 ╧
    [L, D, L, N], // 2568 ╨
    [D, D, D, N], // 2569 ╩
    [D, L, D, L], // 256A ╪
    [L, D, L, D], // 256B ╫
    [D, D, D, D], // 256C ╬
    [N, N, N, N], // 256D ╭ (arc)
    [N, N, N, N], // 256E ╮ (arc)
    [N, N, N, N], // 256F ╯ (arc)
    // 2570..=257F
    [N, N, N, N], // 2570 ╰ (arc)
    [N, N, N, N], // 2571 ╱ (diagonal)
    [N, N, N, N], // 2572 ╲ (diagonal)
    [N, N, N, N], // 2573 ╳ (diagonal)
    [L, N, N, N], // 2574 ╴
    [N, L, N, N], // 2575 ╵
    [N, N, L, N], // 2576 ╶
    [N, N, N, L], // 2577 ╷
    [H, N, N, N], // 2578 ╸
    [N, H, N, N], // 2579 ╹
    [N, N, H, N], // 257A ╺
    [N, N, N, H], // 257B ╻
    [L, N, H, N], // 257C ╼
    [N, L, N, H], // 257D ╽
    [H, N, L, N], // 257E ╾
    [N, H, N, L], // 257F ╿
];

#[inline]
fn stroke_thicknesses(cw: f32, ch: f32) -> (f32, f32) {
    let light = (cw.min(ch) * 0.125).clamp(1.0, 2.5);
    let heavy = (light * 2.0).min(cw * 0.45).min(ch * 0.45).max(light);
    (light, heavy)
}

fn append_box_drawing(
    shape: Shape,
    c: char,
    x0: f32,
    y0: f32,
    cw: f32,
    ch: f32,
    color: Color,
) -> Shape {
    let (light_t, heavy_t) = stroke_thicknesses(cw, ch);
    let idx = (c as u32 - 0x2500) as usize;

    match c {
        // Dashed horizontal & vertical lines
        '\u{2504}' => append_dashed_box_line(shape, true, 3, light_t, x0, y0, cw, ch, color),
        '\u{2505}' => append_dashed_box_line(shape, true, 3, heavy_t, x0, y0, cw, ch, color),
        '\u{2506}' => append_dashed_box_line(shape, false, 3, light_t, x0, y0, cw, ch, color),
        '\u{2507}' => append_dashed_box_line(shape, false, 3, heavy_t, x0, y0, cw, ch, color),
        '\u{2508}' => append_dashed_box_line(shape, true, 4, light_t, x0, y0, cw, ch, color),
        '\u{2509}' => append_dashed_box_line(shape, true, 4, heavy_t, x0, y0, cw, ch, color),
        '\u{250A}' => append_dashed_box_line(shape, false, 4, light_t, x0, y0, cw, ch, color),
        '\u{250B}' => append_dashed_box_line(shape, false, 4, heavy_t, x0, y0, cw, ch, color),
        '\u{254C}' => append_dashed_box_line(shape, true, 2, light_t, x0, y0, cw, ch, color),
        '\u{254D}' => append_dashed_box_line(shape, true, 2, heavy_t, x0, y0, cw, ch, color),
        '\u{254E}' => append_dashed_box_line(shape, false, 2, light_t, x0, y0, cw, ch, color),
        '\u{254F}' => append_dashed_box_line(shape, false, 2, heavy_t, x0, y0, cw, ch, color),

        // Rounded corners: ╭ ╮ ╯ ╰
        '\u{256D}' => append_rounded_corner(shape, true, true, light_t, x0, y0, cw, ch, color),
        '\u{256E}' => append_rounded_corner(shape, false, true, light_t, x0, y0, cw, ch, color),
        '\u{256F}' => append_rounded_corner(shape, false, false, light_t, x0, y0, cw, ch, color),
        '\u{2570}' => append_rounded_corner(shape, true, false, light_t, x0, y0, cw, ch, color),

        // Diagonals: ╱ ╲ ╳
        '\u{2571}' => shape.segment([x0, y0 + ch], [x0 + cw, y0], light_t, LineCap::Butt, color),
        '\u{2572}' => shape.segment([x0, y0], [x0 + cw, y0 + ch], light_t, LineCap::Butt, color),
        '\u{2573}' => shape
            .segment([x0, y0 + ch], [x0 + cw, y0], light_t, LineCap::Butt, color)
            .segment([x0, y0], [x0 + cw, y0 + ch], light_t, LineCap::Butt, color),

        _ => append_box_arms(
            shape,
            BOX_ARMS[idx],
            light_t,
            heavy_t,
            x0,
            y0,
            cw,
            ch,
            color,
        ),
    }
}

#[allow(clippy::too_many_arguments)]
fn append_dashed_box_line(
    mut shape: Shape,
    horizontal: bool,
    dashes: usize,
    thickness: f32,
    x0: f32,
    y0: f32,
    cw: f32,
    ch: f32,
    color: Color,
) -> Shape {
    let span = if horizontal { cw } else { ch };
    let step = span / (dashes as f32);
    let dash_len = (step * 0.62).max(1.0);
    let offset_in_step = (step - dash_len) * 0.5;
    let cx = x0 + cw * 0.5;
    let cy = y0 + ch * 0.5;

    for i in 0..dashes {
        let start = i as f32 * step + offset_in_step;
        if horizontal {
            shape = shape.rect(
                [x0 + start, cy - thickness * 0.5, dash_len, thickness],
                color,
            );
        } else {
            shape = shape.rect(
                [cx - thickness * 0.5, y0 + start, thickness, dash_len],
                color,
            );
        }
    }
    shape
}

#[allow(clippy::too_many_arguments)]
fn append_rounded_corner(
    shape: Shape,
    goes_right: bool,
    goes_down: bool,
    thickness: f32,
    x0: f32,
    y0: f32,
    cw: f32,
    ch: f32,
    color: Color,
) -> Shape {
    let cx = x0 + cw * 0.5;
    let cy = y0 + ch * 0.5;
    let x_edge = if goes_right { x0 + cw } else { x0 };
    let y_edge = if goes_down { y0 + ch } else { y0 };
    let r = (cw.min(ch) * 0.5).max(1.0);

    let sx = if goes_right { 1.0_f32 } else { -1.0_f32 };
    let sy = if goes_down { 1.0_f32 } else { -1.0_f32 };

    // Arc center sits inside the quadrant `(cx + sx * r, cy + sy * r)` so the arc tangentially
    // joins the vertical stem `x = cx` at `(cx, cy + sy * r)` and horizontal arm `y = cy` at
    // `(cx + sx * r, cy)`.
    let arc_cx = cx + sx * r;
    let arc_cy = cy + sy * r;

    const ARC_STEPS: usize = 6;
    let mut pts = Vec::with_capacity(ARC_STEPS + 3);
    if (y_edge - (cy + sy * r)).abs() > 0.05 {
        pts.push([cx, y_edge]);
    } else {
        pts.push([cx, y_edge]);
    }
    for i in 0..=ARC_STEPS {
        let theta = (i as f32 / ARC_STEPS as f32) * std::f32::consts::FRAC_PI_2;
        let px = arc_cx - sx * r * theta.cos();
        let py = arc_cy - sy * r * theta.sin();
        if pts
            .last()
            .is_none_or(|p| (p[0] - px).abs() > 0.02 || (p[1] - py).abs() > 0.02)
        {
            pts.push([px, py]);
        }
    }
    if pts
        .last()
        .is_none_or(|p| (p[0] - x_edge).abs() > 0.02 || (p[1] - cy).abs() > 0.02)
    {
        pts.push([x_edge, cy]);
    } else if let Some(last) = pts.last_mut() {
        *last = [x_edge, cy];
    }

    shape.stroke_with(pts, false, thickness, LineCap::Butt, color)
}

#[allow(clippy::too_many_arguments)]
fn append_box_arms(
    mut shape: Shape,
    arms: [Arm; 4],
    light_t: f32,
    heavy_t: f32,
    x0: f32,
    y0: f32,
    cw: f32,
    ch: f32,
    color: Color,
) -> Shape {
    let [left, up, right, down] = arms;
    if left == N && up == N && right == N && down == N {
        return shape;
    }

    let x1 = x0 + cw;
    let y1 = y0 + ch;
    let cx = x0 + cw * 0.5;
    let cy = y0 + ch * 0.5;
    let d_in = light_t * 0.5;
    let d_out = light_t * 1.5;

    let arm_half_extent = |a: Arm| match a {
        Arm::None => 0.0,
        Arm::Light => light_t * 0.5,
        Arm::Heavy => heavy_t * 0.5,
        Arm::Double => d_out,
    };
    let single_thickness = |a: Arm| match a {
        Arm::Heavy => heavy_t,
        _ => light_t,
    };

    let vert_half = arm_half_extent(up).max(arm_half_extent(down));
    let horiz_half = arm_half_extent(left).max(arm_half_extent(right));
    let vert_double_channel = up == D && down == D;
    let horiz_double_channel = left == D && right == D;

    // 1. Horizontal arms (`left`, `right`)
    if matches!(left, L | H) && left == right {
        let t = single_thickness(left);
        shape = shape.rect([x0, cy - t * 0.5, cw, t], color);
    } else {
        if matches!(left, L | H) {
            let t = single_thickness(left);
            let end_x = if right == N && vert_double_channel {
                cx - d_in
            } else {
                cx + vert_half
            };
            shape = shape.rect([x0, cy - t * 0.5, (end_x - x0).max(0.0), t], color);
        }
        if matches!(right, L | H) {
            let t = single_thickness(right);
            let start_x = if left == N && vert_double_channel {
                cx + d_in
            } else {
                cx - vert_half
            };
            shape = shape.rect([start_x, cy - t * 0.5, (x1 - start_x).max(0.0), t], color);
        }
    }

    // Horizontal double rails (`left == D` and/or `right == D`)
    if left == D || right == D {
        for (rail_y, side_arm, opp_side_arm) in [(cy - d_out, up, down), (cy + d_in, down, up)] {
            if left == D && right == D && side_arm != D {
                shape = shape.rect([x0, rail_y, cw, light_t], color);
            } else {
                if left == D {
                    let end_x = if side_arm == D {
                        cx - d_in
                    } else if opp_side_arm == D {
                        cx + d_out
                    } else {
                        cx + arm_half_extent(opp_side_arm).max(arm_half_extent(side_arm))
                    };
                    shape = shape.rect([x0, rail_y, (end_x - x0).max(0.0), light_t], color);
                }
                if right == D {
                    let start_x = if side_arm == D {
                        cx + d_in
                    } else if opp_side_arm == D {
                        cx - d_out
                    } else {
                        cx - arm_half_extent(opp_side_arm).max(arm_half_extent(side_arm))
                    };
                    shape = shape.rect([start_x, rail_y, (x1 - start_x).max(0.0), light_t], color);
                }
            }
        }
    }

    // 2. Vertical arms (`up`, `down`)
    if matches!(up, L | H) && up == down {
        let t = single_thickness(up);
        shape = shape.rect([cx - t * 0.5, y0, t, ch], color);
    } else {
        if matches!(up, L | H) {
            let t = single_thickness(up);
            let end_y = if down == N && horiz_double_channel {
                cy - d_in
            } else {
                cy + horiz_half
            };
            shape = shape.rect([cx - t * 0.5, y0, t, (end_y - y0).max(0.0)], color);
        }
        if matches!(down, L | H) {
            let t = single_thickness(down);
            let start_y = if up == N && horiz_double_channel {
                cy + d_in
            } else {
                cy - horiz_half
            };
            shape = shape.rect([cx - t * 0.5, start_y, t, (y1 - start_y).max(0.0)], color);
        }
    }

    // Vertical double rails (`up == D` and/or `down == D`)
    if up == D || down == D {
        for (rail_x, side_arm, opp_side_arm) in
            [(cx - d_out, left, right), (cx + d_in, right, left)]
        {
            if up == D && down == D && side_arm != D {
                shape = shape.rect([rail_x, y0, light_t, ch], color);
            } else {
                if up == D {
                    let end_y = if side_arm == D {
                        cy - d_in
                    } else if opp_side_arm == D {
                        cy + d_out
                    } else {
                        cy + arm_half_extent(opp_side_arm).max(arm_half_extent(side_arm))
                    };
                    shape = shape.rect([rail_x, y0, light_t, (end_y - y0).max(0.0)], color);
                }
                if down == D {
                    let start_y = if side_arm == D {
                        cy + d_in
                    } else if opp_side_arm == D {
                        cy - d_out
                    } else {
                        cy - arm_half_extent(opp_side_arm).max(arm_half_extent(side_arm))
                    };
                    shape = shape.rect([rail_x, start_y, light_t, (y1 - start_y).max(0.0)], color);
                }
            }
        }
    }

    shape
}

fn append_block_element(
    mut shape: Shape,
    c: char,
    x0: f32,
    y0: f32,
    cw: f32,
    ch: f32,
    color: Color,
) -> Shape {
    let hw = cw * 0.5;
    let hh = ch * 0.5;

    match c {
        // Upper half block ▀
        '\u{2580}' => shape.rect([x0, y0, cw, hh], color),
        // Lower 1/8..7/8 blocks ▁▂▃▄▅▆▇ and full block █
        '\u{2581}'..='\u{2588}' => {
            let eighths = (c as u32 - 0x2580) as f32;
            let h = ch * (eighths / 8.0);
            shape.rect([x0, y0 + ch - h, cw, h], color)
        }
        // Left 7/8..1/8 blocks ▉▊▋▌▍▎▏
        '\u{2589}'..='\u{258F}' => {
            let eighths = (0x2590 - c as u32) as f32;
            let w = cw * (eighths / 8.0);
            shape.rect([x0, y0, w, ch], color)
        }
        // Right half block ▐
        '\u{2590}' => shape.rect([x0 + hw, y0, hw, ch], color),
        // Light, medium, dark shades ░▒▓
        '\u{2591}' => shape.rect([x0, y0, cw, ch], color.alpha(color.a * 0.25)),
        '\u{2592}' => shape.rect([x0, y0, cw, ch], color.alpha(color.a * 0.50)),
        '\u{2593}' => shape.rect([x0, y0, cw, ch], color.alpha(color.a * 0.75)),
        // Upper 1/8 block ▔
        '\u{2594}' => shape.rect([x0, y0, cw, ch * 0.125], color),
        // Right 1/8 block ▕
        '\u{2595}' => shape.rect([x0 + cw * 0.875, y0, cw * 0.125, ch], color),
        // Quadrant blocks ▖▗▘▙▚▛▜▝▞▟ (bitmask: UL=1, UR=2, LL=4, LR=8)
        '\u{2596}'..='\u{259F}' => {
            const QUAD_MASKS: [u8; 10] = [
                0b0100, // 2596 ▖ LL
                0b1000, // 2597 ▗ LR
                0b0001, // 2598 ▘ UL
                0b1101, // 2599 ▙ UL | LL | LR
                0b1001, // 259A ▚ UL | LR
                0b0111, // 259B ▛ UL | UR | LL
                0b1011, // 259C ▜ UL | UR | LR
                0b0010, // 259D ▝ UR
                0b0110, // 259E ▞ UR | LL
                0b1110, // 259F ▟ UR | LL | LR
            ];
            let mask = QUAD_MASKS[(c as u32 - 0x2596) as usize];
            let ul = (mask & 0b0001) != 0;
            let ur = (mask & 0b0010) != 0;
            let ll = (mask & 0b0100) != 0;
            let lr = (mask & 0b1000) != 0;

            // Coalesce adjacent quadrants horizontally to prevent interior subpixel seams.
            if ul && ur {
                shape = shape.rect([x0, y0, cw, hh], color);
            } else {
                if ul {
                    shape = shape.rect([x0, y0, hw, hh], color);
                }
                if ur {
                    shape = shape.rect([x0 + hw, y0, hw, hh], color);
                }
            }
            if ll && lr {
                shape = shape.rect([x0, y0 + hh, cw, hh], color);
            } else {
                if ll {
                    shape = shape.rect([x0, y0 + hh, hw, hh], color);
                }
                if lr {
                    shape = shape.rect([x0 + hw, y0 + hh, hw, hh], color);
                }
            }
            shape
        }
        _ => shape,
    }
}

fn append_powerline(
    shape: Shape,
    c: char,
    x0: f32,
    y0: f32,
    cw: f32,
    ch: f32,
    color: Color,
) -> Shape {
    let x1 = x0 + cw;
    let y1 = y0 + ch;
    let cy = y0 + ch * 0.5;
    let (light_t, _) = stroke_thicknesses(cw, ch);
    let cap_radius = cw.min(ch * 0.5);

    match c {
        // U+E0B0  Rightward solid triangle
        '\u{E0B0}' => shape.fill(vec![[x0, y0], [x1, cy], [x0, y1]], color),
        // U+E0B1  Rightward thin chevron
        '\u{E0B1}' => shape.stroke_with(
            vec![
                [x0 + light_t * 0.5, y0],
                [x1 - light_t * 0.5, cy],
                [x0 + light_t * 0.5, y1],
            ],
            false,
            light_t,
            LineCap::Round,
            color,
        ),
        // U+E0B2  Leftward solid triangle
        '\u{E0B2}' => shape.fill(vec![[x1, y0], [x0, cy], [x1, y1]], color),
        // U+E0B3  Leftward thin chevron
        '\u{E0B3}' => shape.stroke_with(
            vec![
                [x1 - light_t * 0.5, y0],
                [x0 + light_t * 0.5, cy],
                [x1 - light_t * 0.5, y1],
            ],
            false,
            light_t,
            LineCap::Round,
            color,
        ),
        // U+E0B4  Rightward solid rounded half-pill cap (flat left edge snapped to cell x0)
        '\u{E0B4}' => {
            shape.rounded_rect_corners([x0, y0, cw, ch], [0.0, cap_radius, cap_radius, 0.0], color)
        }
        // U+E0B5  Rightward thin rounded arc separator
        '\u{E0B5}' => append_powerline_arc(shape, true, light_t, x0, y0, cw, ch, color),
        // U+E0B6  Leftward solid rounded half-pill cap (flat right edge snapped to cell x1)
        '\u{E0B6}' => {
            shape.rounded_rect_corners([x0, y0, cw, ch], [cap_radius, 0.0, 0.0, cap_radius], color)
        }
        // U+E0B7  Leftward thin rounded arc separator
        '\u{E0B7}' => append_powerline_arc(shape, false, light_t, x0, y0, cw, ch, color),
        // U+E0B8  Lower-left solid triangle
        '\u{E0B8}' => shape.fill(vec![[x0, y0], [x1, y1], [x0, y1]], color),
        // U+E0B9  Backslash thin diagonal separator
        '\u{E0B9}' | '\u{E0BF}' => shape.segment([x0, y0], [x1, y1], light_t, LineCap::Butt, color),
        // U+E0BA  Lower-right solid triangle
        '\u{E0BA}' => shape.fill(vec![[x1, y0], [x1, y1], [x0, y1]], color),
        // U+E0BB  / U+E0BD  Forward-slash thin diagonal separator
        '\u{E0BB}' | '\u{E0BD}' => shape.segment([x1, y0], [x0, y1], light_t, LineCap::Butt, color),
        // U+E0BC  Upper-left solid triangle
        '\u{E0BC}' => shape.fill(vec![[x0, y0], [x1, y0], [x0, y1]], color),
        // U+E0BE  Upper-right solid triangle
        '\u{E0BE}' => shape.fill(vec![[x0, y0], [x1, y0], [x1, y1]], color),
        _ => shape,
    }
}

#[allow(clippy::too_many_arguments)]
fn append_powerline_arc(
    shape: Shape,
    bulges_right: bool,
    thickness: f32,
    x0: f32,
    y0: f32,
    cw: f32,
    ch: f32,
    color: Color,
) -> Shape {
    const STEPS: usize = 12;
    let half_h = ch * 0.5;
    let cy = y0 + half_h;
    let rx = (cw - thickness).max(1.0);
    let base_x = if bulges_right {
        x0 + thickness * 0.5
    } else {
        x0 + cw - thickness * 0.5
    };
    let dir = if bulges_right { 1.0_f32 } else { -1.0_f32 };

    let mut pts = Vec::with_capacity(STEPS + 1);
    for i in 0..=STEPS {
        let angle = -std::f32::consts::FRAC_PI_2 + (i as f32 / STEPS as f32) * std::f32::consts::PI;
        let px = base_x + dir * rx * angle.cos();
        let py = cy + half_h * angle.sin();
        pts.push([px, py]);
    }
    shape.stroke_with(pts, false, thickness, LineCap::Butt, color)
}
