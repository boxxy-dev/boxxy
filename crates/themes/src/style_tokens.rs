//! What [`ThemeStyle`] decides: outlines, shadows, corners, and hover and press colors.

// A new style must not fall into the branch of another one.
#![deny(clippy::wildcard_enum_match_arm)]

use rune::theme::{srgb_decode, srgb_encode};
use rune::{Color, Shadow};
use rune_kit::Radius;

use crate::app_theme::{AppThemeColors, AppThemeDefinition, ThemeStyle, builtin_app_themes};
use crate::kit_bridge::{BOXXY_BORDER_WIDTH, BoxxyTokens, hard_shadow, mix_srgb, parse_rune_color};

const HAIRLINE: f32 = 0.18;
const SOFT_HOVER: f32 = 0.10;
const SOFT_PRESS: f32 = 0.18;
/// Row hovers are fainter than controls, so that a button on a hovered row still shows.
/// For dark and light themes.
const SOFT_ROW: (f32, f32) = (0.10, 0.07);
const SOFT_CONTROL: (f32, f32) = (0.14, 0.11);
/// How much stronger it may get when it would not show on one of the theme's surfaces.
const CONTROL_STEP: f32 = 0.01;
const MAX_CONTROL_STEPS: u8 = 16;

/// How far a card's color is from what is below it, for dark and light backgrounds.
const SOFT_PANEL: (f32, f32) = (0.08, 0.05);
/// The same for text fields, which are easier to see than cards.
const SOFT_FIELD: (f32, f32) = (0.12, 0.08);
/// The smallest difference that shows without an outline, in one sRGB channel.
const MIN_PANEL_GAP: f32 = 0.045;
const MIN_TEXT_CONTRAST: f32 = 4.5;

/// How opaque glass is where its text allows it, see [`see_through`]. For dark and light themes:
/// light glass turns gray over a dark terminal unless it is milkier.
pub(crate) const GLASS_POPUP: (f32, f32) = (0.60, 0.82);
/// Sidebars, over the desktop or the blurred window behind a dialog.
pub(crate) const GLASS_SIDEBAR: (f32, f32) = (0.55, 0.70);
/// Dialogs have more text than menus.
pub(crate) const GLASS_DIALOG: (f32, f32) = (0.76, 0.93);
/// The part of a dialog beside its sidebar.
pub(crate) const GLASS_CONTENT: (f32, f32) = (0.84, 0.94);
const GLASS_CONTROL: (f32, f32) = (0.66, 0.82);
const GLASS_PANEL: (f32, f32) = (0.55, 0.70);
const SEE_THROUGH_STEP: f32 = 0.02;
/// Light on the upper edge of glass, and shade on its lower one: of controls, and of the larger
/// popups and dialogs.
const GLASS_CONTROL_LIGHT: (f32, f32) = (0.20, 0.80);
const GLASS_CONTROL_SHADE: (f32, f32) = (0.10, 0.08);
const GLASS_LIGHT: (f32, f32) = (0.34, 0.95);
const GLASS_SHADE: (f32, f32) = (0.40, 0.16);

/// The theme colors that styles build on.
pub(crate) struct StyleColors {
    pub is_dark: bool,
    pub window_bg: Color,
    pub window_fg: Color,
    pub card_bg: Color,
    pub card_fg: Color,
    pub sidebar_bg: Color,
    pub popover_bg: Color,
    pub accent: Color,
    pub accent_fg: Color,
    pub ink_border: Color,
    pub shadow: Color,
}

pub(crate) struct StyleTokens {
    pub ink_border: Color,
    pub border_width: f32,
    pub thin_border: f32,
    pub chrome_border: f32,
    pub tab_gap: f32,
    pub control_border: Color,
    pub panel_border: Color,
    pub control_bg: Color,
    pub trough: Color,
    pub press_shift: f32,
    pub scrollbar_radius: f32,
    pub scrollbar_thumb: Color,
    pub surface_hover: Color,
    pub surface_press: Color,
    pub menu_hover: Color,
    pub hover_fg: Color,
    pub shadow_control: Shadow,
    pub shadow_control_pressed: Shadow,
    pub shadow_card: Shadow,
    pub shadow_pill_hover: Shadow,
    pub shadow_popover: Shadow,
    pub shadow_entry: Shadow,
    pub shadow_menu_hover: Shadow,
}

impl StyleTokens {
    pub(crate) fn new(style: ThemeStyle, c: &StyleColors) -> Self {
        match style {
            ThemeStyle::Tactile => Self::tactile(c),
            ThemeStyle::Soft => Self::soft(c),
            ThemeStyle::Glass => Self::glass(c),
        }
    }

    fn tactile(c: &StyleColors) -> Self {
        Self {
            ink_border: c.ink_border,
            border_width: BOXXY_BORDER_WIDTH,
            thin_border: 1.5,
            chrome_border: BOXXY_BORDER_WIDTH,
            tab_gap: 4.0,
            control_border: c.ink_border,
            panel_border: c.ink_border,
            control_bg: c.card_bg,
            trough: c.window_bg,
            press_shift: 1.0,
            scrollbar_radius: 2.0,
            scrollbar_thumb: if c.is_dark {
                c.window_fg.alpha(0.42)
            } else {
                c.ink_border.alpha(0.45)
            },
            surface_hover: mix_srgb(c.card_bg, c.accent, 0.82),
            surface_press: c.accent,
            menu_hover: c.accent,
            hover_fg: c.accent_fg,
            shadow_control: hard_shadow(2.0, 3.0, c.shadow),
            shadow_control_pressed: hard_shadow(1.0, 1.0, c.shadow),
            shadow_card: hard_shadow(3.0, 4.0, c.shadow),
            shadow_pill_hover: hard_shadow(4.0, 5.0, c.shadow),
            shadow_popover: hard_shadow(4.0, 5.0, c.shadow),
            shadow_entry: hard_shadow(2.0, 2.0, c.shadow),
            shadow_menu_hover: hard_shadow(2.0, 2.0, c.shadow),
        }
    }

    fn soft(c: &StyleColors) -> Self {
        let strength = if c.is_dark { 1.8 } else { 1.0 };
        let shadow = |y, blur, alpha: f32| soft_shadow(y, blur, c.shadow.alpha(alpha * strength));
        let none = soft_shadow(0.0, 0.0, Color::TRANSPARENT);
        let row = if c.is_dark { SOFT_ROW.0 } else { SOFT_ROW.1 };
        let surface_hover = tint(c.card_bg, c.card_fg, row);
        let control_bg = soft_control_bg(
            [c.card_bg, c.window_bg, c.sidebar_bg, c.popover_bg],
            c.card_fg,
            c.is_dark,
        );
        Self {
            ink_border: soft_hairline(c.window_bg, c.window_fg),
            border_width: 1.0,
            thin_border: 1.0,
            chrome_border: 0.0,
            // As far apart as the fills of tactile tabs, whose outlines add to the gap.
            tab_gap: 4.0 + 2.0 * BOXXY_BORDER_WIDTH,
            control_border: Color::TRANSPARENT,
            panel_border: Color::TRANSPARENT,
            control_bg,
            trough: control_bg,
            press_shift: 0.0,
            scrollbar_radius: 6.0,
            scrollbar_thumb: c.window_fg.alpha(0.42),
            surface_hover,
            surface_press: tint(c.card_bg, c.card_fg, SOFT_PRESS),
            menu_hover: surface_hover,
            hover_fg: c.card_fg,
            shadow_control: shadow(1.0, 2.0, 0.10),
            shadow_control_pressed: none,
            shadow_card: shadow(1.0, 4.0, 0.14),
            shadow_pill_hover: shadow(2.0, 6.0, 0.16),
            shadow_popover: shadow(4.0, 16.0, 0.20),
            shadow_entry: none,
            shadow_menu_hover: none,
        }
    }
}

impl StyleTokens {
    /// [`Self::soft`], with see-through controls that a lit edge sets apart. Lists, cards and
    /// text fields are content, which has no edge.
    fn glass(c: &StyleColors) -> Self {
        let soft = Self::soft(c);
        let control_bg = see_through(soft.control_bg, c.card_fg, GLASS_CONTROL);
        let strength = if c.is_dark { 1.8 } else { 1.0 };
        Self {
            control_bg,
            trough: control_bg,
            shadow_popover: soft_shadow(8.0, 28.0, c.shadow.alpha(0.24 * strength)),
            ..soft
        }
    }
}

impl BoxxyTokens {
    /// The top and bottom color of the edge of a raised control, whose top may catch the light.
    #[must_use]
    pub fn control_edge(&self) -> (Color, Color) {
        match self.style {
            ThemeStyle::Tactile | ThemeStyle::Soft => (self.control_border, self.control_border),
            ThemeStyle::Glass => self.glass_edge(GLASS_CONTROL_LIGHT, GLASS_CONTROL_SHADE),
        }
    }

    /// The same for popups and dialogs of glass.
    pub(crate) fn large_glass_edge(&self) -> (Color, Color) {
        self.glass_edge(GLASS_LIGHT, GLASS_SHADE)
    }

    fn glass_edge(&self, light: (f32, f32), shade: (f32, f32)) -> (Color, Color) {
        let pick = |(dark, light)| if self.is_dark { dark } else { light };
        (
            Color::WHITE.alpha(pick(light)),
            Color::BLACK.alpha(pick(shade)),
        )
    }

    /// Whether the sidebar shows the blurred desktop, where the compositor can blur.
    #[must_use]
    pub const fn wants_desktop(&self) -> bool {
        match self.style {
            ThemeStyle::Tactile | ThemeStyle::Soft => false,
            ThemeStyle::Glass => true,
        }
    }

    /// Whether dialogs blur what is behind them. Then the dialog and what dims the window appear
    /// on their own: while a parent of theirs fades, they can't blur past it.
    pub(crate) const fn blurs_dialogs(&self) -> bool {
        match self.style {
            ThemeStyle::Tactile | ThemeStyle::Soft => false,
            ThemeStyle::Glass => self.can_blur,
        }
    }

    /// Whether the main window's header bar has the color of the terminal below it.
    #[must_use]
    pub const fn header_continues_terminal(&self) -> bool {
        match self.style {
            ThemeStyle::Tactile => false,
            ThemeStyle::Soft | ThemeStyle::Glass => true,
        }
    }

    /// Whether buttons in header bars are only an icon until they are pointed at.
    #[must_use]
    pub const fn bare_header_buttons(&self) -> bool {
        match self.style {
            ThemeStyle::Tactile => false,
            ThemeStyle::Soft | ThemeStyle::Glass => true,
        }
    }

    /// Hover and pressed colors of a control that already has a strong color, such as a selected
    /// or a destructive button.
    #[must_use]
    pub fn solid_hover_press(&self, fill: Color, fg: Color) -> (Color, Color) {
        match self.style {
            ThemeStyle::Tactile => (fill, fill),
            ThemeStyle::Soft | ThemeStyle::Glass => {
                (self.hover_on(fill, fg), self.press_on(fill, fg))
            }
        }
    }

    /// Tokens for a small picture of a theme with these `colors`.
    #[must_use]
    pub fn for_preview(style: ThemeStyle, colors: &AppThemeColors) -> Self {
        let window_bg = parse_rune_color(&colors.window_bg, Color::BLACK);
        let window_fg = parse_rune_color(&colors.window_fg, Color::WHITE);
        let def = AppThemeDefinition {
            style,
            is_dark: window_bg.luminance() < window_fg.luminance(),
            ..builtin_app_themes().swap_remove(0)
        };
        Self::from_theme(&def, colors)
    }

    /// An outline in a small picture of a theme, `width` being the tactile one.
    #[must_use]
    pub const fn preview_outline(&self, width: f32) -> f32 {
        match self.style {
            ThemeStyle::Tactile => width,
            ThemeStyle::Soft | ThemeStyle::Glass => 1.0,
        }
    }

    /// A shadow in a small picture of a theme, `x` and `y` being its tactile offset.
    #[must_use]
    pub fn preview_lift(&self, x: f32, y: f32) -> Shadow {
        match self.style {
            ThemeStyle::Tactile => hard_shadow(x, y, self.shadow),
            ThemeStyle::Soft | ThemeStyle::Glass => {
                soft_shadow(y * 0.5, y * 2.0, self.shadow.alpha(0.2))
            }
        }
    }

    /// The fill of a popover in a small picture of a theme. Nothing is blurred in one, so glass
    /// only lets the colors behind it through.
    #[must_use]
    pub fn preview_popover(&self) -> Color {
        match self.style {
            ThemeStyle::Tactile | ThemeStyle::Soft => self.popover_bg,
            ThemeStyle::Glass => self.popover_bg.alpha(0.6),
        }
    }

    /// The top and bottom color of the sidebar in a small picture of a theme. Glass has some of the
    /// desktop shine through, for which the theme's own colors stand in.
    #[must_use]
    pub fn preview_sidebar(&self) -> (Color, Color) {
        match self.style {
            ThemeStyle::Tactile | ThemeStyle::Soft => (self.sidebar_bg, self.sidebar_bg),
            ThemeStyle::Glass => (
                self.sidebar_bg.mix(self.secondary, 0.45),
                self.sidebar_bg.mix(self.highlight, 0.30),
            ),
        }
    }

    /// The hover color of a control filled with `fill` whose text stays `fg`.
    #[must_use]
    pub fn hover_on(&self, fill: Color, fg: Color) -> Color {
        match self.style {
            ThemeStyle::Tactile => self.surface_hover,
            ThemeStyle::Soft | ThemeStyle::Glass => tint(fill, fg, SOFT_HOVER),
        }
    }

    /// Like [`Self::hover_on`], but for buttons in a menu.
    #[must_use]
    pub fn menu_hover_on(&self, fill: Color, fg: Color) -> Color {
        match self.style {
            ThemeStyle::Tactile => self.menu_hover,
            ThemeStyle::Soft | ThemeStyle::Glass => tint(fill, fg, SOFT_HOVER),
        }
    }

    /// The pressed color of a control filled with `fill` whose text stays `fg`.
    #[must_use]
    pub fn press_on(&self, fill: Color, fg: Color) -> Color {
        match self.style {
            ThemeStyle::Tactile => self.accent,
            ThemeStyle::Soft | ThemeStyle::Glass => tint(fill, fg, SOFT_PRESS),
        }
    }

    /// The hover color of a button without a fill whose icon is `fg`, on any background.
    #[must_use]
    pub fn bare_hover(&self, fg: Color) -> Color {
        fg.alpha(SOFT_HOVER)
    }

    /// The pressed color to go with [`Self::bare_hover`].
    #[must_use]
    pub fn bare_press(&self, fg: Color) -> Color {
        fg.alpha(SOFT_PRESS)
    }

    /// The fill of a list or card that would be `fill`, on the background `below`. The soft style
    /// has no outline there, so it picks another color when the two are too close.
    #[must_use]
    pub fn panel(&self, fill: Color, below: Color) -> Color {
        match self.style {
            ThemeStyle::Tactile => fill,
            ThemeStyle::Soft => soft_panel(fill, below, [self.window_bg, self.card_bg]),
            ThemeStyle::Glass => {
                let solid = soft_panel(fill, below, [self.window_bg, self.card_bg]);
                see_through(solid, self.card_fg, GLASS_PANEL)
            }
        }
    }

    /// The fill of a text field that would be `fill`, on the background `below`.
    #[must_use]
    pub fn field(&self, fill: Color, below: Color) -> Color {
        match self.style {
            ThemeStyle::Tactile => fill,
            ThemeStyle::Soft => soft_field(fill, below),
            ThemeStyle::Glass => see_through(soft_field(fill, below), self.card_fg, GLASS_PANEL),
        }
    }

    /// The outline of a text field. The soft style only has one while the field has the keyboard.
    #[must_use]
    pub fn field_border(&self, focused: bool) -> Color {
        let tactile = if focused {
            self.accent
        } else {
            self.ink_border
        };
        self.field_border_or(tactile, focused)
    }

    /// Like [`Self::field_border`], but always `tactile` in the tactile style.
    #[must_use]
    pub fn field_border_or(&self, tactile: Color, focused: bool) -> Color {
        match self.style {
            ThemeStyle::Tactile => tactile,
            ThemeStyle::Soft | ThemeStyle::Glass => {
                if focused {
                    self.accent
                } else {
                    Color::TRANSPARENT
                }
            }
        }
    }

    /// An outline that only the tactile style has, for pills whose fill is enough.
    #[must_use]
    pub const fn outline(&self, tactile: Color) -> Color {
        match self.style {
            ThemeStyle::Tactile => tactile,
            ThemeStyle::Soft | ThemeStyle::Glass => Color::TRANSPARENT,
        }
    }

    /// These tokens for a header bar that continues what is below it, the terminal. Does
    /// nothing unless [`Self::header_continues_terminal`].
    #[must_use]
    pub fn with_header_like(&self, below: Color) -> Self {
        let mut tok = self.clone();
        if self.header_continues_terminal() {
            tok.headerbar_bg = below;
            if contrast(self.headerbar_fg, below) < MIN_TEXT_CONTRAST {
                tok.headerbar_fg = if contrast(Color::WHITE, below) > contrast(Color::BLACK, below)
                {
                    Color::WHITE
                } else {
                    Color::BLACK
                };
            }
        }
        tok
    }

    /// The shadow of a small raised part, `x` and `y` being its offset in the tactile style.
    #[must_use]
    pub const fn lift(&self, x: f32, y: f32) -> Shadow {
        match self.style {
            ThemeStyle::Tactile => hard_shadow(x, y, self.shadow),
            ThemeStyle::Soft | ThemeStyle::Glass => self.shadow_control,
        }
    }
}

pub(crate) const fn style_radius(style: ThemeStyle) -> Radius {
    match style {
        ThemeStyle::Tactile => Radius {
            xs: 2.0,
            sm: 4.0,
            md: 8.0,
            lg: 10.0,
            xl: 12.0,
        },
        ThemeStyle::Soft => Radius {
            xs: 4.0,
            sm: 6.0,
            md: 9.0,
            lg: 12.0,
            xl: 15.0,
        },
        ThemeStyle::Glass => Radius {
            xs: 5.0,
            sm: 8.0,
            md: 12.0,
            lg: 15.0,
            xl: 18.0,
        },
    }
}

/// The outline of the soft style. It is opaque, so that `alpha` still only ever fades it.
fn soft_hairline(window_bg: Color, window_fg: Color) -> Color {
    tint(window_bg, window_fg, HAIRLINE)
}

/// The fill of buttons in the soft style, which have no outline: a tint of the card color, strong
/// enough to show on each of the `surfaces` (card, window, sidebar, popup) and on lists there.
fn soft_control_bg(surfaces: [Color; 4], card_fg: Color, is_dark: bool) -> Color {
    let [card_bg, window_bg, ..] = surfaces;
    let shows = |color: Color| {
        surfaces.into_iter().all(|below| {
            let panel = |fill| soft_panel(fill, below, [window_bg, card_bg]);
            [below, panel(card_bg), panel(window_bg)]
                .into_iter()
                .all(|surface| gap(color, surface) >= MIN_PANEL_GAP)
        })
    };
    let (dark, light) = SOFT_CONTROL;
    let start = if is_dark { dark } else { light };
    (0..=MAX_CONTROL_STEPS)
        .map(|step| tint(card_bg, card_fg, start + f32::from(step) * CONTROL_STEP))
        .find(|color| shows(*color))
        .unwrap_or_else(|| tint(card_bg, card_fg, start))
}

/// The largest difference in one sRGB channel.
fn gap(a: Color, b: Color) -> f32 {
    let gap = |a: f32, b: f32| (srgb_encode(a) - srgb_encode(b)).abs();
    gap(a.r, b.r).max(gap(a.g, b.g)).max(gap(a.b, b.b))
}

/// [`BoxxyTokens::panel`] of the soft style, with `others` to try before a tint of `below`.
fn soft_panel(fill: Color, below: Color, others: [Color; 2]) -> Color {
    let differs = |color: Color| gap(color, below) >= MIN_PANEL_GAP;
    let fits = |color: &Color| differs(*color) && is_dark(*color) == is_dark(fill);
    if differs(fill) {
        fill
    } else if let Some(color) = others.into_iter().find(fits) {
        color
    } else {
        away(below, SOFT_PANEL)
    }
}

/// [`BoxxyTokens::field`] of the soft style.
fn soft_field(fill: Color, below: Color) -> Color {
    if is_dark(fill) == is_dark(below) {
        away(below, SOFT_FIELD)
    } else {
        fill
    }
}

/// `color` with `alpha` or, where `fg` on it could become hard to read, more. That is measured over
/// white and black, so it holds for whatever is behind, but text never has to be easier to read
/// than on the solid color.
#[must_use]
pub(crate) fn see_through(color: Color, fg: Color, (dark, light): (f32, f32)) -> Color {
    let wanted = MIN_TEXT_CONTRAST.min(contrast(fg, color));
    let readable = |alpha: f32| {
        [Color::WHITE, Color::BLACK]
            .into_iter()
            .all(|behind| contrast(fg, tint(behind, color.alpha(1.0), alpha)) >= wanted)
    };
    let mut alpha = if is_dark(color) { dark } else { light };
    while alpha < 1.0 && !readable(alpha) {
        alpha += SEE_THROUGH_STEP;
    }
    color.alpha(alpha.min(1.0))
}

fn is_dark(color: Color) -> bool {
    contrast(Color::WHITE, color) > contrast(Color::BLACK, color)
}

/// `color`, lighter when it is dark and darker when it is light.
fn away(color: Color, (dark, light): (f32, f32)) -> Color {
    if is_dark(color) {
        tint(color, Color::WHITE, dark)
    } else {
        tint(color, Color::BLACK, light)
    }
}

fn contrast(a: Color, b: Color) -> f32 {
    let (a, b) = (a.luminance() + 0.05, b.luminance() + 0.05);
    a.max(b) / a.min(b)
}

const fn soft_shadow(y: f32, blur: f32, color: Color) -> Shadow {
    Shadow {
        x: 0.0,
        y,
        blur,
        spread: 0.0,
        color,
        inset: false,
    }
}

/// `amount` of `fg` over `bg`, mixed as CSS does. Linear light would lift dark colors far more.
fn tint(bg: Color, fg: Color, amount: f32) -> Color {
    let mix = |b: f32, f: f32| {
        let (b, f) = (srgb_encode(b), srgb_encode(f));
        srgb_decode(b + (f - b) * amount)
    };
    Color {
        r: mix(bg.r, fg.r),
        g: mix(bg.g, fg.g),
        b: mix(bg.b, fg.b),
        a: bg.a,
    }
}
