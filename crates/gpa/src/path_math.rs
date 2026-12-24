//! SVG path geometry utilities for Grappa `.gpa` animations:
//! - Flattens SVG path data (`M/L/H/V/C/S/Q/T/A/Z`, absolute & relative) into polyline segments.
//! - Computes total arc length (used for exact `stroke-dasharray` / `stroke-dashoffset` segment
//!   animations such as `boxxy-celestial-loader.gpa`, `boxxy-terminal-working.gpa`, and
//!   `boxxy-spinner.gpa`).
//! - Evaluates parametric positions `point_at_fraction(t)` along a path (used for `gpa:attach-to`
//!   anchor motion such as `boxxy-bell.gpa`).

#![forbid(unsafe_code)]

use std::f32::consts::TAU;

/// Flattened geometric summary of an SVG path.
#[derive(Clone, Debug)]
pub(crate) struct PathMetrics {
    segments: Vec<([f32; 2], [f32; 2], f32)>,
    pub(crate) total_length: f32,
}

impl PathMetrics {
    /// Parses an SVG `d` attribute string and computes flattened segments and total arc length.
    #[must_use]
    pub(crate) fn from_svg_path(d: &str) -> Self {
        let mut segments = Vec::new();
        let mut cursor = PathTokenizer::new(d);
        let mut cur = [0.0_f32, 0.0_f32];
        let mut sub_start = [0.0_f32, 0.0_f32];
        let mut last_ctrl: Option<[f32; 2]> = None;
        let mut last_cmd = b' ';

        while let Some(cmd) = cursor.next_cmd(last_cmd) {
            match cmd {
                b'M' | b'm' => {
                    let Some(x) = cursor.next_number() else { break };
                    let Some(y) = cursor.next_number() else { break };
                    cur = if cmd == b'm' {
                        [cur[0] + x, cur[1] + y]
                    } else {
                        [x, y]
                    };
                    sub_start = cur;
                    last_ctrl = None;
                    last_cmd = if cmd == b'm' { b'l' } else { b'L' };
                }
                b'L' | b'l' => {
                    let Some(x) = cursor.next_number() else { break };
                    let Some(y) = cursor.next_number() else { break };
                    let next = if cmd == b'l' {
                        [cur[0] + x, cur[1] + y]
                    } else {
                        [x, y]
                    };
                    push_segment(&mut segments, cur, next);
                    cur = next;
                    last_ctrl = None;
                    last_cmd = cmd;
                }
                b'H' | b'h' => {
                    let Some(x) = cursor.next_number() else { break };
                    let next = if cmd == b'h' {
                        [cur[0] + x, cur[1]]
                    } else {
                        [x, cur[1]]
                    };
                    push_segment(&mut segments, cur, next);
                    cur = next;
                    last_ctrl = None;
                    last_cmd = cmd;
                }
                b'V' | b'v' => {
                    let Some(y) = cursor.next_number() else { break };
                    let next = if cmd == b'v' {
                        [cur[0], cur[1] + y]
                    } else {
                        [cur[0], y]
                    };
                    push_segment(&mut segments, cur, next);
                    cur = next;
                    last_ctrl = None;
                    last_cmd = cmd;
                }
                b'C' | b'c' => {
                    let (Some(x1), Some(y1), Some(x2), Some(y2), Some(x), Some(y)) = (
                        cursor.next_number(),
                        cursor.next_number(),
                        cursor.next_number(),
                        cursor.next_number(),
                        cursor.next_number(),
                        cursor.next_number(),
                    ) else {
                        break;
                    };
                    let (p1, p2, p3) = if cmd == b'c' {
                        (
                            [cur[0] + x1, cur[1] + y1],
                            [cur[0] + x2, cur[1] + y2],
                            [cur[0] + x, cur[1] + y],
                        )
                    } else {
                        ([x1, y1], [x2, y2], [x, y])
                    };
                    flatten_cubic(&mut segments, cur, p1, p2, p3);
                    cur = p3;
                    last_ctrl = Some(p2);
                    last_cmd = cmd;
                }
                b'S' | b's' => {
                    let (Some(x2), Some(y2), Some(x), Some(y)) = (
                        cursor.next_number(),
                        cursor.next_number(),
                        cursor.next_number(),
                        cursor.next_number(),
                    ) else {
                        break;
                    };
                    let p1 = if matches!(last_cmd, b'C' | b'c' | b'S' | b's') {
                        last_ctrl.map_or(cur, |c| [2.0 * cur[0] - c[0], 2.0 * cur[1] - c[1]])
                    } else {
                        cur
                    };
                    let (p2, p3) = if cmd == b's' {
                        ([cur[0] + x2, cur[1] + y2], [cur[0] + x, cur[1] + y])
                    } else {
                        ([x2, y2], [x, y])
                    };
                    flatten_cubic(&mut segments, cur, p1, p2, p3);
                    cur = p3;
                    last_ctrl = Some(p2);
                    last_cmd = cmd;
                }
                b'Q' | b'q' => {
                    let (Some(x1), Some(y1), Some(x), Some(y)) = (
                        cursor.next_number(),
                        cursor.next_number(),
                        cursor.next_number(),
                        cursor.next_number(),
                    ) else {
                        break;
                    };
                    let (p1, p2) = if cmd == b'q' {
                        ([cur[0] + x1, cur[1] + y1], [cur[0] + x, cur[1] + y])
                    } else {
                        ([x1, y1], [x, y])
                    };
                    flatten_quad(&mut segments, cur, p1, p2);
                    cur = p2;
                    last_ctrl = Some(p1);
                    last_cmd = cmd;
                }
                b'T' | b't' => {
                    let (Some(x), Some(y)) = (cursor.next_number(), cursor.next_number()) else {
                        break;
                    };
                    let p1 = if matches!(last_cmd, b'Q' | b'q' | b'T' | b't') {
                        last_ctrl.map_or(cur, |c| [2.0 * cur[0] - c[0], 2.0 * cur[1] - c[1]])
                    } else {
                        cur
                    };
                    let p2 = if cmd == b't' {
                        [cur[0] + x, cur[1] + y]
                    } else {
                        [x, y]
                    };
                    flatten_quad(&mut segments, cur, p1, p2);
                    cur = p2;
                    last_ctrl = Some(p1);
                    last_cmd = cmd;
                }
                b'A' | b'a' => {
                    let (
                        Some(rx),
                        Some(ry),
                        Some(x_rot_deg),
                        Some(large_arc),
                        Some(sweep),
                        Some(x),
                        Some(y),
                    ) = (
                        cursor.next_number(),
                        cursor.next_number(),
                        cursor.next_number(),
                        cursor.next_flag(),
                        cursor.next_flag(),
                        cursor.next_number(),
                        cursor.next_number(),
                    )
                    else {
                        break;
                    };
                    let next = if cmd == b'a' {
                        [cur[0] + x, cur[1] + y]
                    } else {
                        [x, y]
                    };
                    flatten_arc(
                        &mut segments,
                        cur,
                        rx,
                        ry,
                        x_rot_deg,
                        large_arc,
                        sweep,
                        next,
                    );
                    cur = next;
                    last_ctrl = None;
                    last_cmd = cmd;
                }
                b'Z' | b'z' => {
                    push_segment(&mut segments, cur, sub_start);
                    cur = sub_start;
                    last_ctrl = None;
                    last_cmd = cmd;
                }
                _ => break,
            }
        }

        let total_length = segments.iter().map(|(_, _, l)| *l).sum();
        Self {
            segments,
            total_length,
        }
    }

    /// Evaluates the point along the path at normalized arc-length fraction `t` in `[0.0, 1.0]`.
    #[must_use]
    pub(crate) fn point_at_fraction(&self, t: f32) -> [f32; 2] {
        if self.segments.is_empty() {
            return [0.0, 0.0];
        }
        let target = t.clamp(0.0, 1.0) * self.total_length;
        let mut acc = 0.0_f32;
        for &(a, b, len) in &self.segments {
            if acc + len >= target && len > 1e-6 {
                let local = ((target - acc) / len).clamp(0.0, 1.0);
                return [a[0] + (b[0] - a[0]) * local, a[1] + (b[1] - a[1]) * local];
            }
            acc += len;
        }
        self.segments.last().map_or([0.0, 0.0], |&(_, b, _)| b)
    }
}

fn push_segment(out: &mut Vec<([f32; 2], [f32; 2], f32)>, a: [f32; 2], b: [f32; 2]) {
    let len = (b[0] - a[0]).hypot(b[1] - a[1]);
    if len > 1e-5 {
        out.push((a, b, len));
    }
}

fn flatten_quad(
    out: &mut Vec<([f32; 2], [f32; 2], f32)>,
    p0: [f32; 2],
    p1: [f32; 2],
    p2: [f32; 2],
) {
    const STEPS: usize = 12;
    let mut prev = p0;
    for i in 1..=STEPS {
        let t = i as f32 / STEPS as f32;
        let mt = 1.0 - t;
        let pt = [
            mt * mt * p0[0] + 2.0 * mt * t * p1[0] + t * t * p2[0],
            mt * mt * p0[1] + 2.0 * mt * t * p1[1] + t * t * p2[1],
        ];
        push_segment(out, prev, pt);
        prev = pt;
    }
}

fn flatten_cubic(
    out: &mut Vec<([f32; 2], [f32; 2], f32)>,
    p0: [f32; 2],
    p1: [f32; 2],
    p2: [f32; 2],
    p3: [f32; 2],
) {
    const STEPS: usize = 16;
    let mut prev = p0;
    for i in 1..=STEPS {
        let t = i as f32 / STEPS as f32;
        let mt = 1.0 - t;
        let mt2 = mt * mt;
        let t2 = t * t;
        let pt = [
            mt2 * mt * p0[0] + 3.0 * mt2 * t * p1[0] + 3.0 * mt * t2 * p2[0] + t2 * t * p3[0],
            mt2 * mt * p0[1] + 3.0 * mt2 * t * p1[1] + 3.0 * mt * t2 * p2[1] + t2 * t * p3[1],
        ];
        push_segment(out, prev, pt);
        prev = pt;
    }
}

#[allow(clippy::too_many_arguments)]
fn flatten_arc(
    out: &mut Vec<([f32; 2], [f32; 2], f32)>,
    p0: [f32; 2],
    rx_in: f32,
    ry_in: f32,
    x_rot_deg: f32,
    large_arc: bool,
    sweep: bool,
    p1: [f32; 2],
) {
    let mut rx = rx_in.abs();
    let mut ry = ry_in.abs();
    if rx < 1e-5 || ry < 1e-5 {
        push_segment(out, p0, p1);
        return;
    }

    let phi = x_rot_deg.to_radians();
    let (sin_phi, cos_phi) = phi.sin_cos();
    let dx2 = (p0[0] - p1[0]) * 0.5;
    let dy2 = (p0[1] - p1[1]) * 0.5;
    let x1p = cos_phi * dx2 + sin_phi * dy2;
    let y1p = -sin_phi * dx2 + cos_phi * dy2;

    let lambda = (x1p * x1p) / (rx * rx) + (y1p * y1p) / (ry * ry);
    if lambda > 1.0 {
        let s = lambda.sqrt();
        rx *= s;
        ry *= s;
    }

    let rx2 = rx * rx;
    let ry2 = ry * ry;
    let x1p2 = x1p * x1p;
    let y1p2 = y1p * y1p;
    let num = (rx2 * ry2 - rx2 * y1p2 - ry2 * x1p2).max(0.0);
    let den = (rx2 * y1p2 + ry2 * x1p2).max(1e-9);
    let sign = if large_arc == sweep { -1.0 } else { 1.0 };
    let coef = sign * (num / den).sqrt();
    let cxp = coef * (rx * y1p / ry);
    let cyp = coef * -(ry * x1p / rx);

    let cx = cos_phi * cxp - sin_phi * cyp + f32::midpoint(p0[0], p1[0]);
    let cy = sin_phi * cxp + cos_phi * cyp + f32::midpoint(p0[1], p1[1]);

    let ux = (x1p - cxp) / rx;
    let uy = (y1p - cyp) / ry;
    let vx = (-x1p - cxp) / rx;
    let vy = (-y1p - cyp) / ry;

    let theta1 = vec_angle(1.0, 0.0, ux, uy);
    let mut dtheta = vec_angle(ux, uy, vx, vy);
    if !sweep && dtheta > 0.0 {
        dtheta -= TAU;
    } else if sweep && dtheta < 0.0 {
        dtheta += TAU;
    }

    let steps = ((dtheta.abs() / (TAU / 36.0)).ceil() as usize).clamp(8, 72);
    let mut prev = p0;
    for i in 1..=steps {
        let a = theta1 + dtheta * (i as f32 / steps as f32);
        let (sa, ca) = a.sin_cos();
        let ex = rx * ca;
        let ey = ry * sa;
        let pt = [
            cos_phi * ex - sin_phi * ey + cx,
            sin_phi * ex + cos_phi * ey + cy,
        ];
        push_segment(out, prev, pt);
        prev = pt;
    }
}

fn vec_angle(ux: f32, uy: f32, vx: f32, vy: f32) -> f32 {
    let dot = ux * vx + uy * vy;
    let det = ux * vy - uy * vx;
    det.atan2(dot)
}

struct PathTokenizer<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> PathTokenizer<'a> {
    const fn new(s: &'a str) -> Self {
        Self {
            bytes: s.as_bytes(),
            pos: 0,
        }
    }

    fn skip_sep(&mut self) {
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            if b.is_ascii_whitespace() || b == b',' {
                self.pos += 1;
            } else {
                break;
            }
        }
    }

    fn next_cmd(&mut self, prev: u8) -> Option<u8> {
        self.skip_sep();
        let b = *self.bytes.get(self.pos)?;
        if b.is_ascii_alphabetic() {
            self.pos += 1;
            Some(b)
        } else if prev != b' ' {
            Some(prev)
        } else {
            None
        }
    }

    fn next_flag(&mut self) -> Option<bool> {
        self.skip_sep();
        let b = *self.bytes.get(self.pos)?;
        if b == b'0' {
            self.pos += 1;
            Some(false)
        } else if b == b'1' {
            self.pos += 1;
            Some(true)
        } else {
            None
        }
    }

    fn next_number(&mut self) -> Option<f32> {
        self.skip_sep();
        let start = self.pos;
        if self.pos < self.bytes.len() && matches!(self.bytes[self.pos], b'+' | b'-') {
            self.pos += 1;
        }
        let mut seen_digit = false;
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
            seen_digit = true;
            self.pos += 1;
        }
        if self.pos < self.bytes.len() && self.bytes[self.pos] == b'.' {
            self.pos += 1;
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                seen_digit = true;
                self.pos += 1;
            }
        }
        if !seen_digit {
            self.pos = start;
            return None;
        }
        if self.pos < self.bytes.len() && matches!(self.bytes[self.pos], b'e' | b'E') {
            let exp_start = self.pos;
            self.pos += 1;
            if self.pos < self.bytes.len() && matches!(self.bytes[self.pos], b'+' | b'-') {
                self.pos += 1;
            }
            let mut exp_digits = false;
            while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
                exp_digits = true;
                self.pos += 1;
            }
            if !exp_digits {
                self.pos = exp_start;
            }
        }
        let slice = std::str::from_utf8(&self.bytes[start..self.pos]).ok()?;
        slice.parse::<f32>().ok()
    }
}
