//! The Boxxy equalizer (`boxxy-spinner.gpa`) as Rune loops, which run without redrawing the view.

use rune::{Color, Cycle, DotCycle, DotCycleDot, El, el};

const LIT: f32 = 1.0;
const DIM: f32 = 0.12;
const VIEW: f32 = 96.0;

/// A block that lights when a level rising and falling once per `period` passes it.
const fn block(x: f32, row: usize, period: f32, stops: &'static [(f32, f32)]) -> DotCycleDot {
    DotCycleDot {
        x,
        y: 64.0 - 20.0 * row as f32,
        size: 16.0,
        radius: 0.0,
        still: 0.7,
        cycle: Some(Cycle {
            period,
            phase: 0.0,
            stops,
            still: 0.7,
            fps: 12.0,
        }),
    }
}

const BASE: &[(f32, f32)] = &[(0.0, 0.6), (0.1, LIT), (0.9, LIT), (1.0, 0.6)];
const LOW: &[(f32, f32)] = &[
    (0.0, DIM),
    (0.12, DIM),
    (0.22, LIT),
    (0.78, LIT),
    (0.88, DIM),
    (1.0, DIM),
];
const MID: &[(f32, f32)] = &[
    (0.0, DIM),
    (0.24, DIM),
    (0.34, LIT),
    (0.66, LIT),
    (0.76, DIM),
    (1.0, DIM),
];
const TOP: &[(f32, f32)] = &[
    (0.0, DIM),
    (0.36, DIM),
    (0.45, LIT),
    (0.55, LIT),
    (0.64, DIM),
    (1.0, DIM),
];

const COL_1: &[DotCycleDot] = &[block(10.0, 0, 2.2, BASE), block(10.0, 1, 2.2, MID)];
const COL_2: &[DotCycleDot] = &[
    block(30.0, 0, 3.4, BASE),
    block(30.0, 1, 3.4, LOW),
    block(30.0, 2, 3.4, MID),
    block(30.0, 3, 3.4, TOP),
];
const COL_3: &[DotCycleDot] = &[
    block(50.0, 0, 2.8, BASE),
    block(50.0, 1, 2.8, LOW),
    block(50.0, 2, 2.8, TOP),
];
const COL_4: &[DotCycleDot] = &[block(70.0, 0, 1.9, BASE), block(70.0, 1, 1.9, MID)];

/// The working indicator. It holds still under Reduce Motion.
#[must_use]
pub fn boxxy_spinner(size: f32) -> El {
    let mut root = el().size(size, size);
    for (dots, rgb) in [
        (COL_1, 0xff_006e),
        (COL_2, 0x3a_86ff),
        (COL_3, 0xff_be0b),
        (COL_4, 0x06_d6a0),
    ] {
        root = root.child(
            el().absolute(0.0, 0.0)
                .size(size, size)
                .dot_cycle(DotCycle {
                    view: VIEW,
                    color: Color::srgb(rgb),
                    fps: 12.0,
                    dots,
                    essential: false,
                }),
        );
    }
    root
}
