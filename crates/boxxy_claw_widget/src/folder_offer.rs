//! Offers to go to the folder a resumed conversation was in.

use boxxy_core_widgets::{TactileButton, TactileTone};
use boxxy_themes::{boxxy_tokens, type_scale};
use rune::{El, Tx, row, text};
use rune_kit::Kit;

/// The line above the composer. `on_answer` gets `true` for "Switch".
#[must_use]
pub(crate) fn folder_offer_view<S: 'static>(
    dir: &str,
    kit: &Kit,
    on_answer: impl Fn(&mut S, bool, &mut Tx) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let button = |key, label, tone, answer| {
        let on_answer = on_answer.clone();
        TactileButton::new(key, label)
            .tone(tone)
            .build(kit)
            .press_on_return()
            .on_press(move |s: &mut S, tx: &mut Tx| on_answer(s, answer, tx))
    };
    row()
        .key("folder-offer")
        .role("status")
        .w_full()
        .gap(8.0)
        .items_center()
        .child(boxxy_gpa::icon_el(
            "boxxy-folder-open-symbolic",
            16.0,
            tok.window_fg.alpha(0.7),
        ))
        .child(
            text(format!("This conversation was in {dir}"))
                .grow(1.0)
                .min_w(0.0)
                .shrink()
                .truncate()
                .font(type_scale::BODY)
                .color(tok.window_fg.alpha(0.85))
                .help(dir.to_string()),
        )
        .child(button(
            "folder-offer-stay",
            "Stay Here",
            TactileTone::Default,
            false,
        ))
        .child(button(
            "folder-offer-switch",
            "Switch Folder",
            TactileTone::Suggested,
            true,
        ))
}
