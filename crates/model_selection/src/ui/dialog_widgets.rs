//! Avatar, override-status badge pill, and `BoxxySwitch` row helpers for `GlobalModelSelectorDialog`.

use crate::ui::dialog::OverrideBadgeState;
use boxxy_core_widgets::{BoxxySwitch, PortraitImageCache};
use boxxy_models::CharacterModelTarget;
use boxxy_themes::app_theme::is_hex_dark;
use boxxy_themes::{BoxxyTokens, boxxy_tokens, hard_shadow, parse_rune_color, type_scale};
use rune::{Color, El, TextStyle, col, el, row, text};
use rune_kit::Kit;

pub(super) fn first_line_duties(raw: &str) -> &str {
    raw.lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("Boxxy Claw Character")
}

fn character_initials(display_name: &str) -> String {
    let mut out = String::with_capacity(2);
    for word in display_name.split_whitespace() {
        if let Some(ch) = word.chars().find(|c| c.is_alphanumeric()) {
            for up in ch.to_uppercase() {
                out.push(up);
            }
            if out.chars().count() >= 2 {
                break;
            }
        }
    }
    if out.is_empty() {
        display_name
            .chars()
            .next()
            .unwrap_or('?')
            .to_uppercase()
            .to_string()
    } else {
        out
    }
}

pub(super) fn character_avatar_el(
    key: String,
    ch: &CharacterModelTarget,
    size: f32,
    cache: &PortraitImageCache,
    tok: &BoxxyTokens,
) -> El {
    let radius = size * 0.5;

    if let Some(px) = ch.avatar_path.as_deref().and_then(|p| cache.get_cached(p)) {
        return el()
            .key(key)
            .size(size, size)
            .radius(radius)
            .clip_rounded(radius)
            .child(el().w_full().h_full().pixels(&px));
    }

    let bg = parse_rune_color(&ch.color, tok.secondary);
    let fg = if !ch.color.trim().is_empty() {
        if is_hex_dark(&ch.color) {
            Color::WHITE
        } else {
            Color::srgb(0x111418)
        }
    } else {
        tok.secondary_fg
    };
    let initials = character_initials(&ch.display_name);
    let font_size = (size * 0.36).round();

    el().key(key)
        .size(size, size)
        .items_center()
        .justify_center()
        .radius(radius)
        .fill(bg)
        .child(
            text(initials)
                .font(TextStyle::new(font_size, 700.0))
                .color(fg),
        )
}

pub(super) fn override_badge_pill(state: OverrideBadgeState, tok: &BoxxyTokens) -> El {
    match state {
        OverrideBadgeState::Default => el()
            .px(9.0)
            .py(2.0)
            .radius(9999.0)
            .fill(tok.popover_fg.alpha(0.10))
            .border(1.0, tok.ink_border.alpha(0.60))
            .border_layout()
            .child(
                text("Default")
                    .font(type_scale::em(0.74, 700.0))
                    .color(tok.popover_fg.alpha(0.90)),
            ),
        OverrideBadgeState::Custom => el()
            .px(9.0)
            .py(2.0)
            .radius(9999.0)
            .fill(tok.accent)
            .border(1.5, tok.ink_border)
            .border_layout()
            .box_shadow(hard_shadow(1.0, 1.5, tok.shadow))
            .child(
                text("Custom")
                    .font(type_scale::em(0.74, 800.0))
                    .color(tok.accent_fg),
            ),
        OverrideBadgeState::Broken => el()
            .px(9.0)
            .py(2.0)
            .radius(9999.0)
            .fill(tok.warning_bg)
            .border(1.5, tok.ink_border)
            .border_layout()
            .box_shadow(hard_shadow(1.0, 1.5, tok.shadow))
            .child(
                text("Broken")
                    .font(type_scale::em(0.74, 800.0))
                    .color(tok.warning_fg),
            ),
    }
}

pub(super) fn switch_row<S: 'static>(
    key: &str,
    title: &str,
    subtitle: &str,
    active: bool,
    disabled: bool,
    kit: &Kit,
    on_toggle: impl Fn(&mut S) + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    row()
        .w_full()
        .items_center()
        .justify_between()
        .gap(12.0)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(title)
                        .font(type_scale::HEADING)
                        .color(tok.popover_fg)
                        .shrink(),
                )
                .child(
                    text(subtitle)
                        .font(type_scale::CAPTION)
                        .color(tok.popover_fg.alpha(0.68))
                        .shrink(),
                ),
        )
        .child(
            BoxxySwitch::new(key, active)
                .a11y_label(title)
                .disabled(disabled)
                .build_with_toggle(kit, on_toggle),
        )
}
