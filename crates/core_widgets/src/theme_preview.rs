//! Shared zero-image vector [`ThemeMiniPreview`] widget rendering miniature Boxxy neo-brutalist
//! window chrome (tabs and window buttons, sidebar with a Store button, a card with the three
//! identity colors, and a popover in the corner showing `popover_bg` against `card_bg`) directly from [`AppThemeColors`].

#![forbid(unsafe_code)]

use boxxy_themes::app_theme::{AppThemeColors, ThemeStyle};
use boxxy_themes::{
    hard_shadow, parse_rune_color, soft_control_bg, soft_hairline, soft_panel, soft_shadow,
};
use rune::{Color, El, col, el, row, spacer};

/// Builder for a zero-image vector Boxxy window theme preview mockup.
#[derive(Clone, Debug)]
pub struct ThemeMiniPreview<'a> {
    key: String,
    colors: &'a AppThemeColors,
    style: ThemeStyle,
    width: Option<f32>,
    height: f32,
}

impl<'a> ThemeMiniPreview<'a> {
    #[must_use]
    pub fn new(key: impl Into<String>, colors: &'a AppThemeColors) -> Self {
        Self {
            key: key.into(),
            colors,
            style: ThemeStyle::default(),
            width: None,
            height: 148.0,
        }
    }

    #[must_use]
    pub const fn style(mut self, style: ThemeStyle) -> Self {
        self.style = style;
        self
    }

    /// Sets an explicit fixed `(width, height)` in points (when `width` is unset, fills parent width).
    #[must_use]
    pub const fn size(mut self, width: f32, height: f32) -> Self {
        self.width = Some(width);
        self.height = height;
        self
    }

    /// Sets the preview height while filling the available parent width (`w_full()`).
    #[must_use]
    pub const fn height(mut self, height: f32) -> Self {
        self.height = height;
        self
    }

    #[must_use]
    #[allow(clippy::too_many_lines)]
    pub fn build(self) -> El {
        let colors = self.colors;
        let window_bg = parse_rune_color(&colors.window_bg, Color::srgb(0x1d1d20));
        let window_fg = parse_rune_color(&colors.window_fg, Color::WHITE);
        let sidebar_bg = parse_rune_color(&colors.sidebar_bg, window_bg);
        let sidebar_fg = parse_rune_color(&colors.sidebar_fg, window_fg);
        let card_bg = parse_rune_color(&colors.card_bg, window_bg);
        let card_fg = parse_rune_color(&colors.card_fg, window_fg);
        let header_bg = parse_rune_color(&colors.headerbar_bg, window_bg);
        let header_fg = parse_rune_color(&colors.headerbar_fg, window_fg);
        let popover_bg = parse_rune_color(&colors.popover_bg, sidebar_bg);
        let popover_fg = parse_rune_color(&colors.popover_fg, sidebar_fg);
        let accent = parse_rune_color(&colors.accent, Color::srgb(0x7ec868));
        let accent_fg = parse_rune_color(&colors.accent_fg, Color::BLACK);
        let secondary = parse_rune_color(&colors.secondary, Color::srgb(0x7dc4e4));
        let secondary_fg = parse_rune_color(&colors.secondary_fg, Color::BLACK);
        let highlight = parse_rune_color(&colors.highlight, Color::srgb(0xf5b971));
        let highlight_fg = parse_rune_color(&colors.highlight_fg, Color::BLACK);
        let shadow_col = parse_rune_color(&colors.shadow, Color::BLACK);
        let soft = self.style == ThemeStyle::Soft;
        let ink = if soft {
            soft_hairline(window_bg, window_fg)
        } else {
            parse_rune_color(&colors.ink_border, Color::BLACK)
        };
        // Soft buttons have a fill of their own instead of an outline.
        let (control_ink, control_bg) = if soft {
            let is_dark = window_bg.luminance() < window_fg.luminance();
            (
                Color::TRANSPARENT,
                soft_control_bg(
                    [card_bg, window_bg, sidebar_bg, popover_bg],
                    card_fg,
                    is_dark,
                ),
            )
        } else {
            (ink, card_bg)
        };
        let (panel_ink, panel_bg) = if soft {
            (
                Color::TRANSPARENT,
                soft_panel(card_bg, window_bg, [window_bg, card_bg]),
            )
        } else {
            (ink, card_bg)
        };
        let chrome_line = if soft { 0.0 } else { 2.0 };
        let outline = |width: f32| if soft { 1.0 } else { width };
        let lift = |x: f32, y: f32| {
            if soft {
                soft_shadow(y * 0.5, y * 2.0, shadow_col.alpha(0.2))
            } else {
                hard_shadow(x, y, shadow_col)
            }
        };

        let compact = self.height < 110.0;
        let hdr_h = if compact { 20.0 } else { 28.0 };

        // A tactile box with a bar in place of its label, `bar` as a share of its width.
        let labeled = |w: Option<f32>, h: f32, radius: f32, fill: Color, fg: Color, bar: f32| {
            let frame = row()
                .h(h)
                .radius(radius)
                .fill(fill)
                .border(outline(1.5), control_ink)
                .items_center()
                .justify_center()
                .child(el().w_frac(bar).h(3.0).radius(1.5).fill(fg));
            match w {
                Some(w) => frame.w(w),
                None => frame.w_full(),
            }
        };
        let lifted = lift(1.5, 2.0);
        let line = |w: f32, h: f32, color: Color| el().w_frac(w).h(h).radius(h * 0.5).fill(color);

        // 1. Header bar: sidebar button, an active and an inactive tab, window buttons.
        let (tab_w, tab_h) = if compact { (40.0, 12.0) } else { (106.0, 18.0) };
        let window_button = || {
            if soft {
                let icon = el().size(6.0, 6.0).radius(2.0).fill(header_fg.alpha(0.80));
                return el().size(15.0, 15.0).center().child(icon);
            }
            el().size(15.0, 15.0)
                .radius(4.5)
                .fill(control_bg)
                .border(outline(1.5), control_ink)
                .box_shadow(lift(1.0, 1.5))
        };
        let tab = |fill, fg, bar| {
            el().w(tab_w)
                .shrink()
                .child(labeled(None, tab_h, 5.0, fill, fg, bar))
        };
        let mut header = row()
            .w_full()
            .h(hdr_h)
            .fill(header_bg)
            .px(if compact { 6.0 } else { 8.0 })
            .gap(5.0)
            .items_center();
        if !compact {
            let (sidebar_button, lifted) = if soft {
                (
                    Color::TRANSPARENT,
                    soft_shadow(0.0, 0.0, Color::TRANSPARENT),
                )
            } else {
                (control_bg, lift(1.5, 1.5))
            };
            header = header.child(
                labeled(
                    Some(17.0),
                    16.0,
                    5.0,
                    sidebar_button,
                    header_fg.alpha(0.80),
                    0.55,
                )
                .box_shadow(lifted)
                .mr(4.0),
            );
        }
        header = header
            .child(tab(accent, accent_fg.alpha(0.85), 0.70))
            .child(tab(control_bg, card_fg.alpha(0.55), 0.66))
            .child(spacer());
        if !compact {
            header = header.child(window_button()).child(window_button());
        }

        // 2. Sidebar: the selected row, two muted ones and the Store button.
        let mut sidebar = col()
            .w_frac(0.24)
            .min_w(44.0)
            .max_w(140.0)
            .h_full()
            .fill(sidebar_bg)
            .px(if compact { 5.0 } else { 8.0 })
            .pt(8.0)
            .pb(8.0)
            .gap(if compact { 5.0 } else { 12.0 })
            .child(
                labeled(
                    None,
                    if compact { 11.0 } else { 18.0 },
                    6.0,
                    accent,
                    accent_fg.alpha(0.88),
                    0.58,
                )
                .box_shadow(lifted),
            )
            .child(line(0.68, 3.5, sidebar_fg.alpha(0.45)))
            .child(line(0.50, 3.5, sidebar_fg.alpha(0.45)));
        if !compact {
            sidebar = sidebar.child(spacer()).child(
                labeled(None, 16.0, 8.0, highlight, highlight_fg.alpha(0.88), 0.56)
                    .box_shadow(lifted),
            );
        }

        // 3. A card with the three identity colors, and a popover over the window's corner.
        let pill = |w: f32, h: f32, fill: Color, fg: Color| {
            let w = if compact { w * 0.5 } else { w };
            labeled(Some(w), h, 7.0, fill, fg.alpha(0.88), 0.70)
        };
        let main_card = col()
            .w_frac(if compact { 1.0 } else { 0.72 })
            .h_full()
            .fill(panel_bg)
            .border(outline(2.0), panel_ink)
            .radius(8.0)
            .box_shadow(lift(2.5, 3.0))
            .px(if compact { 6.0 } else { 11.0 })
            .py(if compact { 6.0 } else { 11.0 })
            .gap(if compact { 3.0 } else { 5.0 })
            .child(line(0.46, 4.5, card_fg.alpha(0.86)))
            .child(line(0.72, 3.0, card_fg.alpha(0.42)))
            .child(line(0.54, 3.0, window_fg.alpha(0.30)))
            .child(spacer())
            .child(
                row()
                    .gap(6.0)
                    .items_center()
                    .child(pill(62.0, 16.0, accent, accent_fg).box_shadow(lifted))
                    .child(pill(54.0, 14.0, secondary, secondary_fg))
                    .child(pill(50.0, 14.0, highlight, highlight_fg)),
            );
        let mut main_stage = el()
            .grow(1.0)
            .min_w(0.0)
            .h_full()
            .fill(window_bg)
            .pl(if compact { 6.0 } else { 12.0 })
            .pr(if compact { 6.0 } else { 14.0 })
            .pt(if compact { 6.0 } else { 10.0 })
            .pb(if compact { 8.0 } else { 20.0 })
            .child(main_card);
        if !compact && self.width.is_none_or(|w| w >= 240.0) {
            main_stage = main_stage.child(
                col()
                    .key(format!("{}-popover", self.key))
                    .pin(None, Some(14.0), Some(10.0), None)
                    .w(if self.width.is_some_and(|w| w < 400.0) {
                        72.0
                    } else {
                        108.0
                    })
                    .h(54.0)
                    .fill(popover_bg)
                    .border(outline(1.8), ink)
                    .radius(7.0)
                    .box_shadow(lift(3.0, 3.5))
                    .px(6.0)
                    .pt(6.0)
                    .gap(4.0)
                    .child(
                        el().w_full()
                            .h(14.0)
                            .fill(control_bg)
                            .border(outline(1.2), control_ink)
                            .radius(4.0),
                    )
                    .child(
                        el().w_full()
                            .h(12.0)
                            .fill(accent)
                            .border(outline(1.2), control_ink)
                            .radius(4.0),
                    )
                    .child(line(0.88, 3.0, popover_fg.alpha(0.65))),
            );
        }

        let mut frame = col()
            .key(self.key)
            .a11y_hidden()
            .h(self.height)
            .fill(window_bg)
            .border(outline(2.0), ink)
            .border_layout()
            .radius(10.0)
            .box_shadow(lift(4.0, 5.0))
            .child(
                col()
                    .w_full()
                    .h_full()
                    .clip_rounded(8.0)
                    .child(header)
                    .child(el().w_full().h(chrome_line).fill(ink))
                    .child(
                        row()
                            .grow(1.0)
                            .min_h(0.0)
                            .w_full()
                            .child(sidebar)
                            .child(el().w(chrome_line).h_full().fill(ink))
                            .child(main_stage),
                    ),
            );

        frame = match self.width {
            Some(w) => frame.w(w),
            None => frame.w_full(),
        };
        frame
    }
}

/// Convenience function rendering a fixed-size [`ThemeMiniPreview`].
#[must_use]
pub fn theme_mini_preview(
    key: impl Into<String>,
    colors: &AppThemeColors,
    width: f32,
    height: f32,
) -> El {
    ThemeMiniPreview::new(key, colors)
        .size(width, height)
        .build()
}
