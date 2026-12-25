//! The `Terminal Colors` section of Preferences > Terminal: the palette in use, which opens the
//! sidebar with all palettes, and a few popular ones to pick right away.

use crate::ui::controls::{pref_group_with_desc, pref_nav_row_with, pref_row_container};
use crate::ui::page::{PrefGroup, PrefRow};
use crate::ui::{PreferencesAction, PreferencesHostSignal};
use boxxy_core_widgets::{TactileButton, TactileTone};
use boxxy_themes::{BoxxyTokens, boxxy_tokens, load_palette, parse_rune_color};
use rune::{El, el, row};
use rune_kit::Kit;

const QUICK_PALETTES: &[&str] = &[
    "Catppuccin Mocha",
    "Catppuccin Latte",
    "Tokyo Night",
    "Gruvbox Dark",
    "Dracula",
    "Nord",
];

fn palette_dots(palette_name: &str, tok: &BoxxyTokens) -> Option<El> {
    let palette = load_palette(palette_name)?;
    let variant = if tok.is_dark {
        palette.dark
    } else {
        palette.light
    };
    let mut dots = row().items_center().gap(4.0).a11y_hidden();
    for hex in [
        variant.background,
        variant.colors[1],
        variant.colors[2],
        variant.colors[4],
    ] {
        dots = dots.child(
            el().size(14.0, 14.0)
                .radius(7.0)
                .fill(parse_rune_color(hex, tok.card_bg))
                .border(tok.thin_border, tok.ink_border),
        );
    }
    Some(dots)
}

#[must_use]
pub(super) fn terminal_colors_group<S: 'static>(
    current: &str,
    kit: &Kit,
    on_action: impl Fn(&mut S, PreferencesAction) + Clone + 'static,
) -> PrefGroup {
    let tok = boxxy_tokens(kit);
    let current = if current.trim().is_empty() {
        "Catppuccin Mocha"
    } else {
        current
    };

    let on_open = on_action.clone();
    let scheme_row = pref_nav_row_with(
        "pref-terminal-colors-row",
        "Color Scheme",
        Some(current),
        palette_dots(current, &tok),
        kit,
        move |st: &mut S| {
            on_open(
                st,
                PreferencesAction::HostSignal(PreferencesHostSignal::OpenTerminalColors),
            );
        },
    )
    .keywords("ansi palette theme terminal colors");

    let mut chips = row().w_full().flex_wrap().gap(8.0).items_center();
    for &name in QUICK_PALETTES {
        let on_pick = on_action.clone();
        let tone = if current.eq_ignore_ascii_case(name) {
            TactileTone::Suggested
        } else {
            TactileTone::Default
        };
        chips = chips.child(
            TactileButton::new(format!("pref-pal-{name}"), name)
                .tone(tone)
                .build(kit)
                .on_press(move |st: &mut S| {
                    on_pick(
                        st,
                        PreferencesAction::SelectTerminalPalette(name.to_string()),
                    );
                }),
        );
    }

    pref_group_with_desc(
        "Terminal Colors",
        Some("Applies to terminal panes, independently of your Boxxy theme."),
        vec![
            scheme_row,
            PrefRow::new(
                pref_row_container(chips),
                format!("theme palette {}", QUICK_PALETTES.join(" ")),
            ),
        ],
    )
}
