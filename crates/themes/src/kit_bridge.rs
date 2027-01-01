//! Bridge between Boxxy's neo-brutalist theme engine ([`AppThemeDefinition`] / [`AppThemeColors`])
//! and Rune's semantic design token system ([`rune_kit::Kit`] + [`BoxxyTokens`] via [`KitExt`]).
//!
//! Every `boxxy-rune` widget reads its colors, borders, hard-edge offset shadows, and squared
//! inset scrollbars from a [`Kit`] carrying [`BoxxyTokens`], built in O(1) via a revision-stamped
//! cache with zero disk I/O during `view`.

use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::LazyLock;

use boxxy_sys_utils::env;
use parking_lot::Mutex;
use rune::{Anim, Color, Shadow, TextStyle, hex};
use rune_kit::{
    CheckboxColors, DialogMetrics, FieldMetrics, Kit, KitExt, MenuMetrics, PaletteFocus,
    PaletteSeed, PopoverMetrics, PopupBackdrop, PopupRowMetrics, ScrollBarStyle, StateColors,
    SwitchLook,
};

use crate::app_theme::{
    AppThemeColors, AppThemeDefinition, ThemeStyle, builtin_app_themes, community_theme_revision,
    contrast_fg_for_hex, readable_color_on_surface, resolve_effective_app_theme,
    sanitize_hex_color,
};
use crate::style_tokens::{StyleColors, StyleTokens, style_radius};
use crate::type_scale;

/// Standard neo-brutalist crisp ink border width in logical points (`2.0 pt`).
pub const BOXXY_BORDER_WIDTH: f32 = 2.0;

/// Sidebar resize handle clearance: vertical scrollbar tracks sit `5.0 pt` inset from the right
/// edge so the `4.0 pt` sidebar resize handle (`[width - 4, width]`) never collides with
/// scrollbar thumbs.
pub const BOXXY_SCROLLBAR_END_INSET: f32 = 5.0;

/// Space between the window's sidebar and what is in it, on both sides.
pub const SIDEBAR_PADDING: f32 = 12.0;

/// Creates a crisp, zero-blur hard-edge offset shadow characteristic of Boxxy's tactile chrome.
#[must_use]
pub const fn hard_shadow(x: f32, y: f32, color: Color) -> Shadow {
    Shadow {
        x,
        y,
        blur: 0.0,
        spread: 0.0,
        color,
        inset: false,
    }
}

/// Parses a `#RRGGBB` / `#RRGGBBAA` hex string into a [`rune::Color`], falling back to `fallback`
/// if the string is malformed.
#[must_use]
pub fn parse_rune_color(hex_str: &str, fallback: Color) -> Color {
    hex(hex_str).unwrap_or(fallback)
}

/// Mixes two colors (`t = 0.0` returns `a`, `t = 1.0` returns `b`), used for Boxxy's vibrant
/// `surface_hover = mix_srgb(card_bg, accent, 0.82)` tactile hover surface.
#[must_use]
pub fn mix_srgb(a: Color, b: Color, t: f32) -> Color {
    a.mix(b, t.clamp(0.0, 1.0))
}

/// Boxxy's complete neo-brutalist semantic design token extension attached to [`rune_kit::Kit`]
/// via [`Kit::with_ext`] and read via [`Kit::ext::<BoxxyTokens>`] or [`boxxy_tokens`].
#[derive(Clone, Debug, PartialEq)]
pub struct BoxxyTokens {
    // -----------------------------------------------------------------------
    // Theme metadata
    // -----------------------------------------------------------------------
    /// Resolved theme identifier (e.g. `"boxxy-dark"`, `"boxxy-light"`, or community slug).
    pub theme_id: String,
    /// Text size relative to the interface's, for surfaces with their own zoom. Set by
    /// [`kit_with_text_scale`] and applied by [`BoxxyTokens::scaled`].
    pub text_scale: f32,
    /// Display name of the active theme.
    pub theme_name: String,
    /// Overall theme appearance (`true` for dark themes, `false` for light themes).
    pub is_dark: bool,
    /// Perceptual darkness of `card_bg` (drives hybrid-theme code/diff/status text legibility).
    pub card_is_dark: bool,

    // -----------------------------------------------------------------------
    // 18 Core AppThemeColors tokens
    // -----------------------------------------------------------------------
    pub window_bg: Color,
    pub window_fg: Color,
    pub sidebar_bg: Color,
    pub sidebar_fg: Color,
    pub card_bg: Color,
    pub card_fg: Color,
    pub headerbar_bg: Color,
    pub headerbar_fg: Color,
    pub popover_bg: Color,
    pub popover_fg: Color,
    pub accent: Color,
    pub accent_fg: Color,
    pub secondary: Color,
    pub secondary_fg: Color,
    pub highlight: Color,
    pub highlight_fg: Color,
    pub ink_border: Color,
    pub shadow: Color,

    // -----------------------------------------------------------------------
    // Derived identity triad, hover & search tokens
    // -----------------------------------------------------------------------
    /// OKLCH contrast-clamped `secondary` for standalone text/icons on `card_bg` (`@file` tags).
    pub secondary_readable: Color,
    /// Translucent `secondary` wash (`16%` alpha) for subtle metadata chips.
    pub secondary_subtle: Color,
    /// OKLCH contrast-clamped `highlight` for standalone text/icons on `card_bg` (`:character` tags).
    pub highlight_readable: Color,
    /// Translucent `highlight` wash (`22%` alpha) for subtle discovery callouts.
    pub highlight_subtle: Color,
    /// Search match highlight fill (`32%` highlight alpha) paired with `search_match_fg`.
    pub search_match_bg: Color,
    /// Foreground text color on `search_match_bg` (aliases `card_fg`).
    pub search_match_fg: Color,
    /// Hover fill, paired with `hover_fg`: vibrant when tactile (`mix_srgb(card_bg, accent, 0.82)`),
    /// a faint tint of `card_bg` when soft.
    pub surface_hover: Color,
    /// Pressed fill of what hovers with `surface_hover`.
    pub surface_press: Color,
    /// Hover fill of right-click menu items: `accent` when tactile, `surface_hover` when soft.
    pub menu_hover: Color,
    /// Text and icons on `surface_hover` and `menu_hover`.
    pub hover_fg: Color,

    // -----------------------------------------------------------------------
    // Semantic status colors (hybrid-theme aware via `card_is_dark`)
    // -----------------------------------------------------------------------
    pub destructive_bg: Color,
    pub destructive_fg: Color,
    pub destructive_text: Color,
    pub warning_bg: Color,
    pub warning_fg: Color,
    pub warning_text: Color,
    pub success_bg: Color,
    pub success_fg: Color,
    pub success_text: Color,

    // -----------------------------------------------------------------------
    // Geometry & shadows of the theme's style (sizes below are the tactile ones)
    // -----------------------------------------------------------------------
    pub style: ThemeStyle,
    /// Whether glass can blur what is behind it, or has to be solid. Set by [`kit_with_blur`].
    pub can_blur: bool,
    /// Whether the blurred desktop is behind the window. Set by [`kit_over_desktop`].
    pub over_desktop: bool,
    /// Outline width (`2.0 pt` tactile, `1.0 pt` soft).
    pub border_width: f32,
    /// Outline width of small parts and dividers (`1.5 pt` tactile, `1.0 pt` soft).
    pub thin_border: f32,
    /// Width of the `ink_border` lines below header bars and beside sidebars (`0.0` when soft).
    pub chrome_border: f32,
    /// Space between the tabs of a window (`4.0 pt` tactile, `8.0 pt` soft).
    pub tab_gap: f32,
    /// Outline of buttons, tabs, switches and pills: `ink_border` when tactile, none when soft.
    pub control_border: Color,
    /// Outline of lists and cards: `ink_border` when tactile, none when soft. Their fill comes from
    /// [`Self::panel`].
    pub panel_border: Color,
    /// Fill of buttons and tabs: `card_bg` when tactile, a tint of it that stands out without an
    /// outline when soft.
    pub control_bg: Color,
    /// Track of switches and segmented controls.
    pub trough: Color,
    /// How far a pressed control moves right and down (`0.0` when soft).
    pub press_shift: f32,
    /// Standard tactile control shadow (`(2.0, 3.0)`).
    pub shadow_control: Shadow,
    /// Active pressed tactile depression shadow (`(1.0, 1.0)`).
    pub shadow_control_pressed: Shadow,
    /// Elevated content card & pill CTA rest shadow (`(3.0, 4.0)`).
    pub shadow_card: Shadow,
    /// Pill CTA hover lift shadow (`(4.0, 5.0)`).
    pub shadow_pill_hover: Shadow,
    /// Floating popover & modal dialog shadow (`(4.0, 5.0)`).
    pub shadow_popover: Shadow,
    /// Search & text entry rest shadow (`(2.0, 2.0)`).
    pub shadow_entry: Shadow,
    /// Hovered menu/dropdown row shadow (`(2.0, 2.0)`).
    pub shadow_menu_hover: Shadow,

    // -----------------------------------------------------------------------
    // Squared inset scrollbar style
    // -----------------------------------------------------------------------
    pub scrollbar_radius: f32,
    /// Rest / scrolling scrollbar thumb color (`window_fg @ 42%` dark, `ink_border @ 45%` light).
    pub scrollbar_thumb_rest: Color,
    /// Vertical overlay scrollbar style (`6 pt` scrolling / `12 pt` accent hover, `5 pt` end inset).
    pub scrollbar_style: ScrollBarStyle,
}

impl BoxxyTokens {
    /// Builds [`BoxxyTokens`] from a resolved [`AppThemeDefinition`] and effective [`AppThemeColors`].
    #[must_use]
    pub fn from_theme(def: &AppThemeDefinition, colors: &AppThemeColors) -> Self {
        let card_is_dark = colors.card_is_dark();
        let (sec_read_hex, hi_read_hex) = colors.readable_secondary_and_highlight();

        let fallback_bg = if def.is_dark {
            Color::srgb(0x1d1d20)
        } else {
            Color::srgb(0xecfafb)
        };
        let fallback_fg = if def.is_dark {
            Color::WHITE
        } else {
            Color::BLACK
        };

        let window_bg = parse_rune_color(&colors.window_bg, fallback_bg);
        let window_fg = parse_rune_color(&colors.window_fg, fallback_fg);
        let sidebar_bg = parse_rune_color(&colors.sidebar_bg, window_bg);
        let sidebar_fg = parse_rune_color(&colors.sidebar_fg, window_fg);
        let card_bg = parse_rune_color(&colors.card_bg, window_bg);
        let card_fg = parse_rune_color(&colors.card_fg, window_fg);
        let headerbar_bg = parse_rune_color(&colors.headerbar_bg, window_bg);
        let headerbar_fg = parse_rune_color(&colors.headerbar_fg, window_fg);
        let popover_bg = parse_rune_color(&colors.popover_bg, sidebar_bg);
        let popover_fg = parse_rune_color(&colors.popover_fg, sidebar_fg);

        let accent = parse_rune_color(&colors.accent, fallback_fg);
        let accent_fg = parse_rune_color(&colors.accent_fg, fallback_bg);
        let secondary = parse_rune_color(&colors.secondary, accent);
        let secondary_fg = parse_rune_color(&colors.secondary_fg, accent_fg);
        let highlight = parse_rune_color(&colors.highlight, accent);
        let highlight_fg = parse_rune_color(&colors.highlight_fg, accent_fg);
        let ink_border = parse_rune_color(&colors.ink_border, Color::BLACK);
        let shadow = parse_rune_color(&colors.shadow, ink_border);

        let secondary_readable = parse_rune_color(&sec_read_hex, secondary);
        let secondary_subtle = secondary.alpha(0.16);
        let highlight_readable = parse_rune_color(&hi_read_hex, highlight);
        let highlight_subtle = highlight.alpha(0.22);
        let search_match_bg = highlight.alpha(0.32);
        let search_match_fg = card_fg;
        let look = StyleTokens::new(
            def.style,
            &StyleColors {
                is_dark: def.is_dark,
                window_bg,
                window_fg,
                card_bg,
                card_fg,
                sidebar_bg,
                popover_bg,
                accent,
                accent_fg,
                ink_border,
                shadow,
            },
        );

        let destructive_bg = if def.is_dark {
            parse_rune_color("#c01c28", Color::srgb(0xc01c28))
        } else {
            parse_rune_color("#e01b24", Color::srgb(0xe01b24))
        };
        let destructive_fg = Color::WHITE;
        let destructive_text = if card_is_dark {
            parse_rune_color("#ff7b63", destructive_bg)
        } else {
            parse_rune_color("#c01c28", destructive_bg)
        };

        let warning_bg = parse_rune_color("#e5a50a", Color::srgb(0xe5a50a));
        let warning_fg = parse_rune_color("#111418", Color::BLACK);
        let warning_text = if card_is_dark {
            parse_rune_color("#f8e45c", warning_bg)
        } else {
            parse_rune_color("#ae7b03", warning_bg)
        };

        let success_bg = if def.is_dark {
            parse_rune_color("#26a269", Color::srgb(0x26a269))
        } else {
            parse_rune_color("#2ec27e", Color::srgb(0x2ec27e))
        };
        let success_fg = Color::WHITE;
        let success_text = if card_is_dark {
            parse_rune_color("#8ff0a4", success_bg)
        } else {
            parse_rune_color("#1b8553", success_bg)
        };

        // A theme's own status colors, with readable text on and beside them.
        let status = |own: &Option<String>, [bg, fg, beside]: [Color; 3]| match own {
            Some(hex) => [
                parse_rune_color(hex, bg),
                parse_rune_color(&contrast_fg_for_hex(hex), fg),
                parse_rune_color(&readable_color_on_surface(hex, card_is_dark), beside),
            ],
            None => [bg, fg, beside],
        };
        let [destructive_bg, destructive_fg, destructive_text] = status(
            &def.status.danger,
            [destructive_bg, destructive_fg, destructive_text],
        );
        let [warning_bg, warning_fg, warning_text] =
            status(&def.status.warning, [warning_bg, warning_fg, warning_text]);
        let [success_bg, success_fg, success_text] =
            status(&def.status.success, [success_bg, success_fg, success_text]);

        let scrollbar_thumb_rest = look.scrollbar_thumb;
        let scrollbar_style = ScrollBarStyle::neutral(def.is_dark)
            .thumb(scrollbar_thumb_rest)
            .thumb_hover(accent)
            .thumb_press(accent)
            .track_hover(window_bg.alpha(0.78))
            // A strip exactly as wide as the hovered thumb: the kit pads its own.
            .webkit_parts(12.0, 0.0, 3.0)
            .width(6.0)
            .hover_width(12.0)
            .track_offset(0.0, BOXXY_SCROLLBAR_END_INSET);

        Self {
            theme_id: def.id.clone(),
            text_scale: 1.0,
            theme_name: def.name.clone(),
            is_dark: def.is_dark,
            card_is_dark,
            window_bg,
            window_fg,
            sidebar_bg,
            sidebar_fg,
            card_bg,
            card_fg,
            headerbar_bg,
            headerbar_fg,
            popover_bg,
            popover_fg,
            accent,
            accent_fg,
            secondary,
            secondary_fg,
            highlight,
            highlight_fg,
            ink_border: look.ink_border,
            shadow,
            secondary_readable,
            secondary_subtle,
            highlight_readable,
            highlight_subtle,
            search_match_bg,
            search_match_fg,
            surface_hover: look.surface_hover,
            surface_press: look.surface_press,
            menu_hover: look.menu_hover,
            hover_fg: look.hover_fg,
            destructive_bg,
            destructive_fg,
            destructive_text,
            warning_bg,
            warning_fg,
            warning_text,
            success_bg,
            success_fg,
            success_text,
            style: def.style,
            can_blur: true,
            over_desktop: false,
            border_width: look.border_width,
            thin_border: look.thin_border,
            chrome_border: look.chrome_border,
            tab_gap: look.tab_gap,
            control_border: look.control_border,
            panel_border: look.panel_border,
            control_bg: look.control_bg,
            trough: look.trough,
            press_shift: look.press_shift,
            shadow_control: look.shadow_control,
            shadow_control_pressed: look.shadow_control_pressed,
            shadow_card: look.shadow_card,
            shadow_pill_hover: look.shadow_pill_hover,
            shadow_popover: look.shadow_popover,
            shadow_entry: look.shadow_entry,
            shadow_menu_hover: look.shadow_menu_hover,
            scrollbar_radius: look.scrollbar_radius,
            scrollbar_thumb_rest,
            scrollbar_style,
        }
    }

    /// `style` at [`Self::text_scale`].
    #[must_use]
    pub fn scaled(&self, style: TextStyle) -> TextStyle {
        TextStyle {
            size: style.size * self.text_scale,
            line_height: style.line_height * self.text_scale,
            ..style
        }
    }

    /// What dims the window behind a dialog: Adwaita's `floating-sheet > dimming`, twice its
    /// `shade_color`. Glass gets less, because it would blur the dimmed colors.
    #[must_use]
    pub fn dialog_dim(&self) -> Color {
        let dark = if self.blurs_dialogs() { 0.26 } else { 0.50 };
        Color::srgb_u8(0, 0, 6).alpha(if self.is_dark { dark } else { 0.14 })
    }

    /// Returns Boxxy's GTK-parity vertical overlay [`ScrollBarStyle`] (`0.0` opacity at rest,
    /// `6.0 pt` thumb on scroll with `750 ms` hold, `12.0 pt` accent thumb + `window_bg @ 78%`
    /// trough on pointer hover/drag, `5.0 pt` right-edge clearance).
    #[must_use]
    pub const fn overlay_scrollbar(&self) -> ScrollBarStyle {
        self.scrollbar_style
    }

    /// Returns the horizontal variant of Boxxy's GTK-parity overlay [`ScrollBarStyle`].
    #[must_use]
    pub fn overlay_scrollbar_horizontal(&self) -> ScrollBarStyle {
        self.scrollbar_style.horizontal()
    }

    /// Returns the horizontal variant of Boxxy's squared inset [`ScrollBarStyle`].
    #[must_use]
    pub fn scrollbar_style_horizontal(&self) -> ScrollBarStyle {
        self.scrollbar_style.horizontal()
    }
}

impl KitExt for BoxxyTokens {
    fn derive(kit: &Kit) -> Self {
        let builtins = builtin_app_themes();
        let def = if kit.dark { &builtins[0] } else { &builtins[1] };
        Self::from_theme(def, &def.colors)
    }
}

/// Reads [`BoxxyTokens`] from any [`Kit`], borrowing directly when attached via
/// [`build_boxxy_kit`] / [`build_boxxy_kit_for_definition`].
#[must_use]
pub fn boxxy_tokens(kit: &Kit) -> Cow<'_, BoxxyTokens> {
    kit.ext::<BoxxyTokens>()
}

/// `kit` for a surface whose text has its own zoom, such as the Claw drawer.
#[must_use]
pub fn kit_with_text_scale(kit: &Kit, text_scale: f32) -> Kit {
    let tokens = BoxxyTokens {
        text_scale,
        ..boxxy_tokens(kit).into_owned()
    };
    kit.clone().with_ext(tokens)
}

/// Constructs a complete [`rune_kit::Kit`] with [`BoxxyTokens`] attached for an explicit
/// [`AppThemeDefinition`] and optional custom accent override (`#RRGGBB`).
///
/// Performs zero disk I/O and is safe to call from unit tests, headless scenes, or theme previews.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn build_boxxy_kit_for_definition(
    def: &AppThemeDefinition,
    custom_accent_color: Option<&str>,
) -> Kit {
    let effective_colors = match custom_accent_color.and_then(sanitize_hex_color) {
        Some(ref accent_hex) => def.colors.with_accent_override(accent_hex),
        None => def.colors.clone(),
    };
    let tok = BoxxyTokens::from_theme(def, &effective_colors);

    let mut kit = Kit::from_palette_focus(
        PaletteSeed {
            bg: tok.window_bg,
            fg: tok.window_fg,
            accent: tok.accent,
        },
        PaletteFocus::Accent,
    );

    kit.dark = tok.is_dark;
    kit.popover_escape = true;
    // Preserve exact `tok.shadow` color on zero-blur Boxxy hard shadows even when a community
    // theme customizes `shadow` independently from `ink_border`.
    kit.ring = None;

    // Map Rune Kit's semantic surface & border palette to Boxxy's exact tokens.
    kit.c.page = tok.window_bg;
    kit.c.bg_base = tok.window_bg;
    kit.c.bg_deep = tok.window_bg;
    kit.c.layer_01 = tok.card_bg;
    kit.c.layer_02 = tok.popover_bg;
    kit.c.layer_03 = tok.sidebar_bg;
    kit.c.surface_base = tok.window_bg;
    kit.c.surface_raised = tok.card_bg;
    kit.c.surface_raised_base = tok.card_bg;
    kit.c.surface_float = tok.popover_bg;
    kit.c.surface_hover = tok.surface_hover;
    kit.c.surface_raised_hover = tok.surface_hover;

    kit.c.bg_accent = tok.accent;
    kit.c.bg_contrast = tok.accent;
    kit.c.bg_button_neutral = tok.card_bg;
    kit.c.bg_icon_button_contrast = tok.accent;

    kit.c.text_base = tok.window_fg;
    kit.c.text_strong = tok.window_fg;
    kit.c.text_contrast = tok.accent_fg;
    kit.c.text_accent = tok.accent;
    kit.c.submit_fg = tok.accent_fg;
    kit.c.submit_icon = tok.accent_fg;

    kit.c.icon_base = tok.window_fg;
    kit.c.icon_contrast = tok.accent_fg;
    kit.c.icon_accent = tok.accent;

    kit.c.border_base = tok.ink_border;
    kit.c.border_strong = tok.ink_border;
    kit.c.border_hover = tok.ink_border;
    kit.c.border_active = tok.ink_border;
    kit.c.border_focus = tok.accent;
    kit.c.std_border = tok.ink_border;

    kit.c.hover = tok.surface_hover;
    kit.c.pressed = tok.surface_press;

    kit.c.success = StateColors {
        bg: tok.success_bg.alpha(0.18),
        fg: tok.success_text,
        border: tok.success_bg,
        icon: tok.success_bg,
    };
    kit.c.warning = StateColors {
        bg: tok.warning_bg.alpha(0.18),
        fg: tok.warning_text,
        border: tok.warning_bg,
        icon: tok.warning_bg,
    };
    kit.c.danger = StateColors {
        bg: tok.destructive_bg.alpha(0.18),
        fg: tok.destructive_text,
        border: tok.destructive_bg,
        icon: tok.destructive_bg,
    };
    kit.c.info = StateColors {
        bg: tok.secondary_subtle,
        fg: tok.secondary_readable,
        border: tok.secondary,
        icon: tok.secondary,
    };

    // Boxxy neo-brutalist hard-edge elevation shadows.
    kit.elevation.raised = vec![tok.shadow_card];
    kit.elevation.floating = vec![tok.shadow_popover];
    kit.elevation.overlay = vec![tok.shadow_popover];
    kit.elevation.button_neutral = vec![tok.shadow_control];
    kit.elevation.button_contrast = vec![tok.shadow_control];
    kit.elevation.elements = vec![tok.shadow_control];
    kit.elevation.md = vec![tok.shadow_popover];
    kit.elevation = kit.elevation.with_input(vec![tok.shadow_entry]);

    kit.radius = style_radius(tok.style);

    // Stock `rune_kit` controls (text fields, combobox search, tooltips) follow Boxxy's text sizes.
    kit.ty.ui.size = type_scale::BODY.size;
    kit.ty.ui_medium.size = type_scale::BODY.size;
    kit.ty.ui_compact = type_scale::BODY.lh(18.0);
    kit.ty.small = type_scale::CAPTION.lh(15.0);
    kit.ty.small_medium = TextStyle {
        weight: 500.0,
        ..kit.ty.small
    };

    // Zero-lag tactile hover transitions (`Anim::INSTANT` single source of truth).
    kit.motion = kit.motion.hover_motion(Anim::INSTANT, Anim::INSTANT);

    // Neo-brutalist `rune_kit` component metrics (`ink_border` outlines, `popover_bg`, flat switches).
    kit.metrics.popover = Some(PopoverMetrics {
        border_width: tok.border_width,
        border_color: Some(tok.ink_border),
        ..PopoverMetrics::kit(&kit)
    });
    kit.metrics.dialog = Some(DialogMetrics {
        radius: kit.radius.xl,
        fill: Some(tok.popover_bg),
        border_width: tok.border_width,
        border_color: Some(tok.ink_border),
        ..DialogMetrics::kit(&kit)
    });
    kit.metrics.popup_row = Some(PopupRowMetrics {
        height: 30.0,
        radius: kit.radius.sm,
        selected_fill: Some(tok.accent.alpha(0.22)),
    });
    kit.metrics.field = Some(FieldMetrics {
        height: 32.0,
        large_height: 36.0,
        radius: kit.radius.md,
        focus_width: 2.0,
        focus_offset: -2.0,
        ..FieldMetrics::kit(&kit)
    });
    kit.metrics.checkbox = Some(CheckboxColors {
        fill: tok.accent,
        border: tok.ink_border,
        mark: tok.accent_fg,
        unchecked_fill: Some(tok.window_bg),
        unchecked_border: Some(tok.ink_border),
        border_width: tok.border_width,
        ..CheckboxColors::kit(&kit)
    });
    kit.metrics.switch_look = Some(SwitchLook {
        sheen: false,
        knob_depth: false,
        track_border: tok.border_width,
        track_border_off: tok.ink_border,
        track_border_on: tok.ink_border,
    });
    kit.metrics.menu = Some(MenuMetrics {
        border_width: tok.border_width,
        standard_inner_border: tok.border_width,
        border_color: Some(tok.ink_border),
        ..MenuMetrics::kit(&kit)
    });
    set_popup_fill(&mut kit, &tok);

    kit.with_ext(tok)
}

/// What is behind the popups that `rune_kit` draws.
fn set_popup_fill(kit: &mut Kit, tok: &BoxxyTokens) {
    let fill = Some(tok.popup_fill());
    if let Some(menu) = &mut kit.metrics.menu {
        menu.fill = fill;
    }
    kit.metrics.popup_backdrop = Some(PopupBackdrop {
        sigma: tok.popup_blur(),
        fill_alpha: 1.0,
        fill,
    });
}

/// `kit` for a window that can or can't blur. Without blur, text behind a see-through popup would
/// get in the way of its own, so popups are solid then.
#[must_use]
pub fn kit_with_blur(kit: Kit, can_blur: bool) -> Kit {
    let mut tok = boxxy_tokens(&kit).into_owned();
    if tok.can_blur == can_blur {
        return kit;
    }
    tok.can_blur = can_blur;
    let mut kit = kit;
    set_popup_fill(&mut kit, &tok);
    kit.with_ext(tok)
}

/// `kit` for a main window that lets the blurred desktop through, for styles that
/// [want it](BoxxyTokens::wants_desktop).
#[must_use]
pub fn kit_over_desktop(kit: Kit, over_desktop: bool) -> Kit {
    let mut tok = boxxy_tokens(&kit).into_owned();
    let over_desktop = over_desktop && tok.wants_desktop();
    if tok.over_desktop == over_desktop {
        return kit;
    }
    tok.over_desktop = over_desktop;
    kit.with_ext(tok)
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct KitCacheKey {
    theme_id: String,
    /// Whether the system is dark, while following it.
    system_dark: Option<bool>,
    style: Option<ThemeStyle>,
    accent: Option<String>,
    revision: u64,
}

const MAX_CACHED_KITS: usize = 16;

struct KitCache {
    last_revision: u64,
    entries: HashMap<KitCacheKey, Kit>,
}

static KIT_CACHE: LazyLock<Mutex<KitCache>> = LazyLock::new(|| {
    Mutex::new(KitCache {
        last_revision: 0,
        entries: HashMap::new(),
    })
});

/// Resolves the active Boxxy theme (`boxxy-dark`, `boxxy-light`, `follow_system_scheme`, or a
/// community Themes v2 / legacy v1 `.toml` theme) with an optional custom accent override and
/// returns a cached [`rune_kit::Kit`] carrying [`BoxxyTokens`].
///
/// Repeated calls with the same selection and unchanged [`community_theme_revision`] return in
/// O(1) with zero disk I/O.
#[must_use]
pub fn build_boxxy_kit(
    app_theme_id: &str,
    follow_system_scheme: bool,
    custom_accent_color: Option<&str>,
    system_dark: bool,
) -> Kit {
    build_boxxy_kit_styled(
        app_theme_id,
        follow_system_scheme,
        custom_accent_color,
        None,
        system_dark,
    )
}

/// `$BOXXY_THEME` and `$BOXXY_STYLE`, for looking at any screen in any theme and style.
static OVERRIDES: LazyLock<(Option<String>, Option<ThemeStyle>)> = LazyLock::new(|| {
    let style = env::style_override().and_then(|name| ThemeStyle::from_name(&name));
    (env::theme_override(), style)
});

/// [`build_boxxy_kit`] drawn in `style` instead of the theme's own one.
#[must_use]
pub fn build_boxxy_kit_styled(
    app_theme_id: &str,
    follow_system_scheme: bool,
    custom_accent_color: Option<&str>,
    style: Option<ThemeStyle>,
    system_dark: bool,
) -> Kit {
    let (forced_theme, forced_style) = &*OVERRIDES;
    let style = forced_style.or(style);
    let follow_system_scheme = follow_system_scheme && forced_theme.is_none();
    let app_theme_id = forced_theme.as_deref().unwrap_or(app_theme_id);
    let sanitized_accent = custom_accent_color.and_then(sanitize_hex_color);
    let revision = community_theme_revision();
    let key = KitCacheKey {
        theme_id: app_theme_id.trim().to_string(),
        system_dark: follow_system_scheme.then_some(system_dark),
        style,
        accent: sanitized_accent.clone(),
        revision,
    };

    {
        let mut cache = KIT_CACHE.lock();
        if cache.last_revision != revision {
            cache.entries.clear();
            cache.last_revision = revision;
        }
        if let Some(hit) = cache.entries.get(&key) {
            return hit.clone();
        }
    }

    let mut def = resolve_effective_app_theme(app_theme_id, follow_system_scheme, system_dark);
    if let Some(style) = style {
        def.style = style;
    }
    let built = build_boxxy_kit_for_definition(&def, sanitized_accent.as_deref());

    {
        let mut cache = KIT_CACHE.lock();
        // Refresh revision in case the lookup above just refreshed the community cache.
        let latest_rev = community_theme_revision();
        if cache.last_revision != latest_rev {
            cache.entries.clear();
            cache.last_revision = latest_rev;
        }
        if cache.entries.len() >= MAX_CACHED_KITS {
            cache.entries.clear();
        }
        let store_key = KitCacheKey {
            revision: latest_rev,
            ..key
        };
        cache.entries.insert(store_key, built.clone());
    }

    built
}

/// Drops all cached [`Kit`] entries (called on memory trim or in tests).
pub fn clear_kit_cache() {
    KIT_CACHE.lock().entries.clear();
}

#[cfg(test)]
#[path = "kit_bridge_tests.rs"]
mod tests;
