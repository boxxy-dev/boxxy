//! [`tactile_slider`], the slider of Preferences and the avatar cropper.

#![forbid(unsafe_code)]

use boxxy_themes::{boxxy_tokens, hard_shadow};
use rune::{Color, El, el, row};
use rune_kit::Kit;
use rune_kit::headless::Slider;

/// Neo-brutalist slider matching `boxxy/inputs.css` (`scale > trough`). `on_change` gets the value
/// and whether the drag is done.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn tactile_slider<S: 'static>(
    key: &str,
    label: &str,
    value: f32,
    range: std::ops::RangeInclusive<f32>,
    keyboard_step: f32,
    value_text: String,
    kit: &Kit,
    on_change: impl Fn(&mut S, f32, bool) + 'static,
) -> El {
    const TRACK_W: f32 = 200.0;
    const THUMB: (f32, f32) = (22.0, 20.0);

    let tok = boxxy_tokens(kit);
    let part = (value - range.start()) / (range.end() - range.start());
    let left_w = (TRACK_W - THUMB.0) * part.clamp(0.0, 1.0);
    let right_w = TRACK_W - THUMB.0 - left_w;
    let bar = |side: &str, width: f32, fill: Color| {
        el().key(format!("{key}-{side}"))
            .w(width)
            .h(8.0)
            .radius(4.0)
            .fill(fill)
            .border(1.5, tok.ink_border.alpha(0.75))
    };

    let mut visual = row().w(TRACK_W).h(THUMB.1).items_center();
    if left_w >= 2.0 {
        visual = visual.child(bar("left", left_w, tok.accent));
    }
    visual = visual.child(
        el().key(format!("{key}-thumb"))
            .size(THUMB.0, THUMB.1)
            .radius(6.0)
            .fill(tok.card_fg)
            .border(tok.border_width, tok.ink_border)
            .box_shadow(hard_shadow(1.5, 2.0, tok.shadow)),
    );
    if right_w >= 2.0 {
        visual = visual.child(bar("right", right_w, tok.window_bg));
    }

    Slider::new(key, value)
        .range(range)
        .step(1.0)
        .keyboard_step(keyboard_step)
        .knob_size(THUMB.0)
        .label(label)
        .value_text(value_text)
        .on_change(on_change)
        .content(visual)
        .build()
}
