//! The second page of the Welcome dialog: a picture of Boxxy in each style. Picking one changes
//! the whole app at once, so the window behind the dialog shows it too.

#![forbid(unsafe_code)]

use boxxy_core_widgets::{PillCtaButton, TactileTone, ThemeMiniPreview};
use boxxy_themes::app_theme::builtin_app_themes;
use boxxy_themes::{BoxxyTokens, ThemeStyle, boxxy_tokens, type_scale};
use rune::{Anim, El, col, el, row, text};
use rune_kit::Kit;

use crate::dialog_parts::dialog_scroll;
use crate::media::WelcomeAction;

/// Below this dialog width the styles are listed under each other.
const SIDE_BY_SIDE_WIDTH: f32 = 620.0;
const PREVIEW_HEIGHT: f32 = 140.0;
const TALL_PREVIEW_HEIGHT: f32 = 220.0;
/// From this dialog height on there is room for the tall previews.
const TALL_DIALOG_HEIGHT: f32 = 560.0;

struct StyleChoice {
    style: ThemeStyle,
    title: &'static str,
    description: &'static str,
    is_default: bool,
}

const CHOICES: [StyleChoice; 3] = [
    StyleChoice {
        style: ThemeStyle::Tactile,
        title: "Tactile",
        description: "Bold outlines and hard shadows. The original Boxxy.",
        is_default: true,
    },
    StyleChoice {
        style: ThemeStyle::Soft,
        title: "Soft",
        description: "Thin outlines and gentle shadows. Calm and smooth.",
        is_default: false,
    },
    StyleChoice {
        style: ThemeStyle::Glass,
        title: "Glass",
        description: "Lets what is behind shine through, softly blurred.",
        is_default: false,
    },
];

pub(crate) fn style_page<S: 'static>(
    (width, height): (f32, f32),
    kit: &Kit,
    on_action: impl Fn(&mut S, WelcomeAction) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let side_by_side = width >= SIDE_BY_SIDE_WIDTH;
    let preview_height = if side_by_side && height >= TALL_DIALOG_HEIGHT {
        TALL_PREVIEW_HEIGHT
    } else {
        PREVIEW_HEIGHT
    };
    let cards = CHOICES.iter().map(|choice| {
        let on_pick = on_action.clone();
        let style = choice.style;
        let card = style_card(choice, tok.style == style, preview_height, &tok)
            .on_press(move |s: &mut S| on_pick(s, WelcomeAction::PickStyle(style)));
        if side_by_side {
            card.grow(1.0).flex_basis(0.0).min_w(0.0)
        } else {
            card.w_full()
        }
    });
    let choices = if side_by_side { row() } else { col() }
        .key("welcome-styles")
        .role("radiogroup")
        .label("Style")
        .w_full()
        .gap(14.0)
        .children(cards);

    let heading = col()
        .w_full()
        .items_center()
        .gap(4.0)
        .child(
            text("Pick Your Style")
                .font(type_scale::TITLE_1)
                .color(tok.window_fg),
        )
        .child(
            text("Click one to try it. You can change it anytime in Preferences → Themes.")
                .shrink()
                .wrap()
                .font(type_scale::BODY)
                .color(tok.window_fg.alpha(0.7)),
        );
    // The padding leaves room for the shadows inside the scroll area.
    let scrolled = col()
        .w_full()
        .px(24.0)
        .pt(22.0)
        .pb(10.0)
        .gap(18.0)
        .child(heading)
        .child(choices);
    let footer = row()
        .w_full()
        .px(24.0)
        .pt(8.0)
        .pb(20.0)
        .justify_end()
        .child(
            PillCtaButton::new("welcome-start-btn", "Start Using Boxxy")
                .tone(TactileTone::Suggested)
                .build(kit)
                .on_press(move |s: &mut S| on_action(s, WelcomeAction::Dismiss)),
        );
    col()
        .child(el().grow(1.0))
        .child(dialog_scroll(
            "welcome-style-scroll".into(),
            f32::MAX,
            scrolled,
            &tok,
        ))
        .child(el().grow(1.0))
        .child(footer)
}

fn style_card(choice: &StyleChoice, selected: bool, preview_height: f32, tok: &BoxxyTokens) -> El {
    let key = format!("welcome-style-{}", choice.style.name());
    let themes = builtin_app_themes();
    let theme = themes
        .iter()
        .find(|theme| theme.is_dark == tok.is_dark)
        .unwrap_or(&themes[0]);
    let mut title = row().w_full().items_center().gap(8.0).child(
        text(choice.title)
            .font(type_scale::HEADING)
            .color(tok.card_fg)
            .shrink()
            .truncate(),
    );
    if choice.is_default {
        title = title.child(
            el().px(7.0).py(1.5).radius(5.0).fill(tok.secondary).child(
                text("Default")
                    .font(type_scale::em(0.78, 700.0))
                    .color(tok.secondary_fg),
            ),
        );
    }
    let check = boxxy_gpa::icon_el("boxxy-object-select-symbolic", 15.0, tok.accent)
        .opacity(if selected { 1.0 } else { 0.0 });
    title = title.child(el().grow(1.0)).child(check);

    let outline = if selected {
        tok.accent
    } else {
        tok.control_border
    };
    col()
        .role("radio")
        .label(choice.title)
        .checked(selected)
        .focusable(true)
        .px(12.0)
        .py(12.0)
        .gap(8.0)
        .radius(12.0)
        .fill(tok.control_bg)
        .border(tok.border_width, outline)
        .box_shadow(tok.shadow_control)
        .hover_motion(Anim::INSTANT, Anim::INSTANT)
        .hover_border(tok.accent)
        .press_offset(tok.press_shift, tok.press_shift)
        .child(
            ThemeMiniPreview::new(format!("{key}-preview"), &theme.colors)
                .style(choice.style)
                .height(preview_height)
                .popover_width(72.0)
                .build(),
        )
        .child(title.pt(4.0))
        .child(
            text(choice.description)
                .shrink()
                .wrap()
                .font(type_scale::SUBTITLE)
                .color(tok.card_fg.alpha(0.7)),
        )
        .key(key)
}
