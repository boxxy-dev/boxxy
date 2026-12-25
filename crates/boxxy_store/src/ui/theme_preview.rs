//! Shared zero-image vector [`ThemeMiniPreview`] re-exports and 14-token click-to-copy hex
//! swatch grid (`AppThemeColors::inspectable_tokens()`) for [`crate::ui::BoxxyStoreDialog`].

#![forbid(unsafe_code)]

use boxxy_core_widgets::ColorDot;
pub use boxxy_core_widgets::{ThemeMiniPreview, theme_mini_preview};
use boxxy_themes::app_theme::AppThemeColors;
use boxxy_themes::{boxxy_tokens, parse_rune_color, type_scale};
use rune::{Anim, El, Spring, Tx, TxHandler, row, text};
use rune_kit::Kit;

/// Returns the 14 canonical `(role_name, hex)` inspectable theme tokens from [`AppThemeColors`].
#[must_use]
pub fn theme_token_swatches(colors: &AppThemeColors) -> [(&'static str, &str); 14] {
    colors.inspectable_tokens()
}

/// Renders the 14-token click-to-copy `[● token_name  #rrggbb]` hex swatch grid for a theme's
/// detail pane, copying to the clipboard. `on_copy` gets the token and its color.
#[must_use]
pub fn theme_token_swatch_grid<S: 'static>(
    slug: &str,
    colors: &AppThemeColors,
    kit: &Kit,
    on_copy: impl Fn(&mut S, &'static str, String) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let swatches = theme_token_swatches(colors);

    let mut grid = row()
        .key(format!("store-theme-swatches-{slug}"))
        .w_full()
        .flex_wrap()
        .gap(6.0);

    for (token_id, hex_code) in swatches {
        let swatch_col = parse_rune_color(hex_code, tok.card_bg);
        let hex_owned = hex_code.to_string();
        let cb = on_copy.clone();

        let dot = ColorDot::new(
            format!("store-theme-swatch-dot-{slug}-{token_id}"),
            swatch_col,
        )
        .size(14.0)
        .build(kit)
        .a11y_hidden();

        let chip = row()
            .key(format!("store-theme-swatch-{slug}-{token_id}"))
            .role("button")
            .label(format!("Copy {token_id} ({hex_code})"))
            .help(format!("Click to copy {token_id} ({hex_code})"))
            .focusable(true)
            .min_h(30.0)
            .px(9.0)
            .py(4.0)
            .gap(6.0)
            .items_center()
            .fill(tok.panel(tok.window_bg, tok.window_bg))
            .hover_fill(tok.hover_on(tok.panel(tok.window_bg, tok.window_bg), tok.card_fg))
            .border(tok.thin_border, tok.control_border)
            .radius(9.0)
            .box_shadow(tok.lift(1.5, 2.0))
            .motion(Spring::NONE)
            .hover_motion(Anim::INSTANT, Anim::INSTANT)
            .press_offset(tok.press_shift, tok.press_shift)
            .on_press(TxHandler::new(move |s: &mut S, tx: &mut Tx| {
                tx.copy(hex_owned.as_str());
                cb(s, token_id, hex_owned.clone());
            }))
            .child(dot)
            .child(
                text(token_id)
                    .shrink()
                    .truncate()
                    .font(type_scale::CAPTION)
                    .color(tok.window_fg),
            )
            .child(
                text(hex_code)
                    .shrink()
                    .font(type_scale::em(0.9, 400.0).mono())
                    .color(tok.window_fg.alpha(0.6)),
            );

        grid = grid.child(chip);
    }

    grid
}
