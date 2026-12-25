use std::borrow::Cow;

use rune::{Anim, Color, Cx, El, Env, Runtime, TextEdit, col, el, hex};
use rune_kit::{Checkbox, Kit, Switch, TextInput, popover};

use super::*;
use crate::app_theme::{AppThemeColors, builtin_app_themes, invalidate_community_theme_cache};
use crate::surface::Surface;

fn c(code: &str) -> Color {
    hex(code).expect("valid hex")
}

#[test]
fn boxxy_dark_and_light_kits_attach_exact_tokens_and_metrics() {
    clear_kit_cache();

    let dark_kit = build_boxxy_kit("boxxy-dark", false, None, true);
    let dark_tok = boxxy_tokens(&dark_kit);
    assert!(matches!(dark_tok, Cow::Borrowed(_)));
    assert!(dark_kit.dark);
    assert!(dark_tok.is_dark);
    assert!(dark_tok.card_is_dark);
    assert_eq!(dark_tok.theme_id, "boxxy-dark");
    assert_eq!(dark_tok.window_bg, c("#1d1d20"));
    assert_eq!(dark_tok.sidebar_bg, c("#2e2e32"));
    assert_eq!(dark_tok.card_bg, c("#26262a"));
    assert_eq!(dark_tok.popover_bg, dark_tok.sidebar_bg);
    assert_eq!(dark_tok.accent, c("#7ec868"));
    assert_eq!(dark_tok.secondary, c("#7dc4e4"));
    assert_eq!(dark_tok.highlight, c("#f5b971"));
    assert_eq!(dark_tok.ink_border, c("#050505"));
    assert_eq!(dark_tok.border_width, 2.0);
    assert_eq!(dark_tok.shadow_control.x, 2.0);
    assert_eq!(dark_tok.shadow_control.y, 3.0);
    assert_eq!(dark_tok.shadow_control.blur, 0.0);
    assert_eq!(dark_tok.shadow_card.x, 3.0);
    assert_eq!(dark_tok.shadow_card.y, 4.0);
    assert_eq!(dark_tok.shadow_popover.x, 4.0);
    assert_eq!(dark_tok.shadow_popover.y, 5.0);
    assert_eq!(dark_kit.c.bg_base, dark_tok.window_bg);
    assert_eq!(dark_kit.c.layer_01, dark_tok.card_bg);
    assert_eq!(dark_kit.c.layer_02, dark_tok.popover_bg);
    assert_eq!(dark_kit.c.layer_03, dark_tok.sidebar_bg);
    assert_eq!(dark_kit.c.border_base, dark_tok.ink_border);
    assert!(dark_kit.ring.is_none());
    assert_eq!(dark_kit.motion.hover, Some((Anim::INSTANT, Anim::INSTANT)));

    // Verify all neo-brutalist Kit::metrics overrides
    let pop_m = dark_kit.metrics.popover.expect("popover metrics set");
    assert_eq!(pop_m.border_width, BOXXY_BORDER_WIDTH);
    assert_eq!(pop_m.border_color, Some(dark_tok.ink_border));

    let dlg_m = dark_kit.metrics.dialog.expect("dialog metrics set");
    assert_eq!(dlg_m.radius, dark_kit.radius.xl);
    assert_eq!(dlg_m.fill, Some(dark_tok.popover_bg));
    assert_eq!(dlg_m.border_width, BOXXY_BORDER_WIDTH);
    assert_eq!(dlg_m.border_color, Some(dark_tok.ink_border));

    let row_m = dark_kit.metrics.popup_row.expect("popup_row metrics set");
    assert_eq!(row_m.height, 30.0);
    assert_eq!(row_m.radius, dark_kit.radius.sm);
    assert_eq!(row_m.selected_fill, Some(dark_tok.accent.alpha(0.22)));

    let field_m = dark_kit.metrics.field.expect("field metrics set");
    assert_eq!(field_m.height, 32.0);
    assert_eq!(field_m.large_height, 36.0);
    assert_eq!(field_m.radius, dark_kit.radius.md);
    assert_eq!(field_m.focus_width, 2.0);
    assert_eq!(field_m.focus_offset, -2.0);

    let cb_m = dark_kit.metrics.checkbox.expect("checkbox metrics set");
    assert_eq!(cb_m.fill, dark_tok.accent);
    assert_eq!(cb_m.border, dark_tok.ink_border);
    assert_eq!(cb_m.mark, dark_tok.accent_fg);
    assert_eq!(cb_m.unchecked_fill, Some(dark_tok.window_bg));
    assert_eq!(cb_m.unchecked_border, Some(dark_tok.ink_border));
    assert_eq!(cb_m.border_width, BOXXY_BORDER_WIDTH);

    let sw_m = dark_kit
        .metrics
        .switch_look
        .expect("switch_look metrics set");
    assert!(!sw_m.sheen);
    assert!(!sw_m.knob_depth);
    assert_eq!(sw_m.track_border, BOXXY_BORDER_WIDTH);
    assert_eq!(sw_m.track_border_off, dark_tok.ink_border);
    assert_eq!(sw_m.track_border_on, dark_tok.ink_border);

    let menu_m = dark_kit.metrics.menu.expect("menu metrics set");
    assert_eq!(menu_m.border_width, BOXXY_BORDER_WIDTH);
    assert_eq!(menu_m.standard_inner_border, BOXXY_BORDER_WIDTH);
    assert_eq!(menu_m.border_color, Some(dark_tok.ink_border));
    assert_eq!(menu_m.fill, Some(dark_tok.popover_bg));

    let backdrop_m = dark_kit
        .metrics
        .popup_backdrop
        .expect("popup_backdrop metrics set");
    assert_eq!(backdrop_m.sigma, 0.0);
    assert_eq!(backdrop_m.fill, Some(dark_tok.popover_bg));
    assert_eq!(
        dark_tok.scrollbar_thumb_rest,
        dark_tok.window_fg.alpha(0.42)
    );
    assert_eq!(dark_tok.overlay_scrollbar(), dark_tok.scrollbar_style);
    assert_eq!(
        dark_tok.overlay_scrollbar_horizontal(),
        dark_tok.scrollbar_style_horizontal()
    );

    let light_kit = build_boxxy_kit("boxxy-light", false, None, true);
    let light_tok = boxxy_tokens(&light_kit);
    assert!(!light_kit.dark);
    assert!(!light_tok.is_dark);
    assert!(!light_tok.card_is_dark);
    assert_eq!(light_tok.theme_id, "boxxy-light");
    assert_eq!(light_tok.window_bg, c("#ecfafb"));
    assert_eq!(light_tok.accent, c("#00acc1"));
    assert_eq!(light_tok.secondary, c("#a594f9"));
    assert_eq!(light_tok.highlight, c("#ff9f43"));
    assert_eq!(light_tok.ink_border, c("#111418"));
    assert_eq!(
        light_tok.scrollbar_thumb_rest,
        light_tok.ink_border.alpha(0.45)
    );
}

#[test]
fn follow_system_scheme_switches_between_boxxy_dark_and_light() {
    let sys_dark = build_boxxy_kit("boxxy-light", true, None, true);
    assert_eq!(boxxy_tokens(&sys_dark).theme_id, "boxxy-dark");

    let sys_light = build_boxxy_kit("boxxy-dark", true, None, false);
    assert_eq!(boxxy_tokens(&sys_light).theme_id, "boxxy-light");
}

#[test]
fn accent_override_updates_accent_metrics_and_surface_hover_only() {
    let base = build_boxxy_kit("boxxy-dark", false, None, true);
    let base_tok = boxxy_tokens(&base);

    let custom = build_boxxy_kit("boxxy-dark", false, Some("#ff7eb6"), true);
    let custom_tok = boxxy_tokens(&custom);

    assert_eq!(custom_tok.accent, c("#ff7eb6"));
    assert_eq!(custom_tok.accent_fg, c("#111418"));
    assert_eq!(custom_tok.secondary, base_tok.secondary);
    assert_eq!(custom_tok.highlight, base_tok.highlight);
    assert_ne!(custom_tok.surface_hover, base_tok.surface_hover);
    assert_eq!(
        custom_tok.surface_hover,
        mix_srgb(custom_tok.card_bg, custom_tok.accent, 0.82)
    );
    assert_eq!(
        custom.metrics.checkbox.expect("checkbox").fill,
        c("#ff7eb6")
    );
    assert_eq!(
        custom.metrics.popup_row.expect("popup_row").selected_fill,
        Some(c("#ff7eb6").alpha(0.22))
    );
}

#[test]
fn distinct_shadow_and_ink_border_tokens_are_not_conflated_by_kit_ring() {
    let mut def = builtin_app_themes().remove(0);
    def.colors.ink_border = "#112233".to_string();
    def.colors.shadow = "#aa4488".to_string();

    let kit = build_boxxy_kit_for_definition(&def, None);
    let tok = boxxy_tokens(&kit);
    assert_eq!(tok.ink_border, c("#112233"));
    assert_eq!(tok.shadow, c("#aa4488"));

    let painted: Vec<_> = kit.shadow_layers(&kit.elevation.floating).collect();
    assert_eq!(painted.len(), 1);
    assert_eq!(painted[0].color, c("#aa4488"));
}

#[test]
fn hybrid_light_card_dark_chrome_selects_light_card_status_text() {
    let mut def = builtin_app_themes().remove(0);
    def.id = "hybrid-test".to_string();
    def.name = "Hybrid Test".to_string();
    def.is_dark = true;
    def.colors = AppThemeColors {
        card_bg: "#ffffff".to_string(),
        card_fg: "#111418".to_string(),
        highlight: "#ffe066".to_string(),
        ..def.colors
    };

    let kit = build_boxxy_kit_for_definition(&def, None);
    let tok = boxxy_tokens(&kit);
    assert!(tok.is_dark);
    assert!(!tok.card_is_dark);
    // Light-card readable status colors rather than dark-card pastels
    assert_eq!(tok.destructive_text, c("#c01c28"));
    assert_eq!(tok.success_text, c("#1b8553"));
    assert_eq!(tok.warning_text, c("#ae7b03"));
    // Sunny yellow #ffe066 clamps darker for legibility on white card
    assert_ne!(tok.highlight_readable, c("#ffe066"));
}

#[test]
fn kit_ext_derives_defaults_when_unattached() {
    let plain = Kit::neutral(true);
    let derived = boxxy_tokens(&plain);
    assert!(matches!(derived, Cow::Owned(_)));
    assert_eq!(derived.theme_id, "boxxy-dark");
    assert_eq!(derived.border_width, 2.0);
}

#[test]
fn revision_bump_invalidates_kit_cache() {
    let rev_before = community_theme_revision();
    let _first = build_boxxy_kit("boxxy-dark", false, None, true);
    invalidate_community_theme_cache();
    let rev_after = community_theme_revision();
    assert!(rev_after > rev_before);
    let second = build_boxxy_kit("boxxy-dark", false, None, true);
    assert_eq!(boxxy_tokens(&second).theme_id, "boxxy-dark");
}

#[test]
fn headless_rune_kit_controls_render_with_boxxy_metrics_at_zero_hz_rest() {
    struct State {
        kit: Kit,
        edit: TextEdit,
    }

    fn view(s: &State, _: &mut Cx<State>) -> El {
        let surface = popover::raised(
            &s.kit,
            col()
                .padding(8.0)
                .gap(6.0)
                .child(TextInput::new(&s.edit).build(&s.kit).key("input"))
                .child(
                    Checkbox::new(true)
                        .label("Neo-brutalist")
                        .build(&s.kit)
                        .key("cb"),
                )
                .child(Switch::new(true).build(&s.kit).key("sw")),
            s.kit.radius.md,
        )
        .key("pop");
        col().padding(16.0).child(surface)
    }

    let kit = build_boxxy_kit("boxxy-dark", false, None, true);
    let tok = boxxy_tokens(&kit).into_owned();
    let mut rt = Runtime::new(
        State {
            kit,
            edit: TextEdit::new("boxxy"),
        },
        view,
        (400.0, 240.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let els = rt.elements();
    let pop = els
        .iter()
        .find(|e| e.key.as_deref() == Some("pop"))
        .expect("popover surface mounted");
    assert_eq!(pop.fill, tok.popover_bg);
    assert_eq!(pop.border_color, Some(tok.ink_border));

    let input = els
        .iter()
        .find(|e| e.key.as_deref() == Some("input"))
        .expect("field mounted");
    assert_eq!(input.rect[3], 32.0);

    let gradients = rt
        .instances
        .iter()
        .filter(|i| i.params[1] == rune::render::KIND_GRADIENT)
        .count();
    assert_eq!(
        gradients, 0,
        "flat neo-brutalist switch paints zero gradients"
    );
    assert!(!rt.animating(), "resting controls must stay 0 Hz idle");
}

#[test]
fn overlay_scrollbar_style_rests_hidden_reveals_on_wheel_and_widens_to_accent_on_hover() {
    use crate::BoxxyChrome;
    use rune::ScrollSpec;

    struct ScrollHarness {
        kit: Kit,
    }

    fn view(s: &ScrollHarness, _: &mut Cx<ScrollHarness>) -> El {
        let tok = boxxy_tokens(&s.kit);
        col().w_full().h_full().min_h(0.0).child(
            col()
                .key("vp")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(el().w_full().h(900.0))
                .boxxy_scroll_bar(&tok),
        )
    }

    let kit = build_boxxy_kit("boxxy-dark", false, None, true);
    let tok = boxxy_tokens(&kit).into_owned();
    let mut rt = Runtime::new(
        ScrollHarness { kit },
        view,
        (320.0, 200.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // 1. At rest with overflow: hidden (`opacity == 0.0`) and 0 Hz idle
    let els_rest = rt.elements();
    let sb_rest = els_rest
        .iter()
        .find(|e| e.key.as_deref() == Some("scroll-bar"))
        .expect("overlay scroll-bar mounted");
    assert_eq!(
        sb_rest.opacity, 0.0,
        "overlay scrollbar must be invisible at rest"
    );
    assert!(
        !rt.animating(),
        "resting overlay scrollbar must stay 0 Hz idle"
    );

    // 2. Mouse wheel scroll: reveals 6 pt rest-colored thumb (`window_fg @ 42%`)
    rt.wheel(160.0, 100.0, -80.0);
    for _ in 0..20 {
        rt.frame(0.016);
    }
    let els_scroll = rt.elements();
    let sb_scroll = els_scroll
        .iter()
        .find(|e| e.key.as_deref() == Some("scroll-bar"))
        .expect("scroll-bar");
    assert!(
        sb_scroll.opacity > 0.95,
        "wheel scroll must pulse overlay scrollbar visible (got {})",
        sb_scroll.opacity
    );
    let thumb_scroll = els_scroll
        .iter()
        .find(|e| e.key.as_deref() == Some("thumb"))
        .expect("thumb");
    assert!(
        (thumb_scroll.rect[2] - 6.0).abs() < 0.25,
        "scrolling thumb width must be 6 pt"
    );
    assert_eq!(thumb_scroll.fill, tok.scrollbar_thumb_rest);
    assert_eq!(
        thumb_scroll.radius, 2.0,
        "square corners, not the kit's pill"
    );
    assert_eq!(thumb_scroll.border_color, Some(tok.ink_border.alpha(0.55)));

    // 3. Hover over thumb: widens to 12 pt, switches thumb to `tok.accent` and trough to `window_bg @ 78%`
    let tx = thumb_scroll.rect[0] + thumb_scroll.rect[2] * 0.5;
    let ty = thumb_scroll.rect[1] + thumb_scroll.rect[3] * 0.5;
    rt.pointer_move(tx, ty);
    for _ in 0..25 {
        rt.frame(0.016);
    }
    let els_hover = rt.elements();
    let sb_hover = els_hover
        .iter()
        .find(|e| e.key.as_deref() == Some("scroll-bar"))
        .expect("scroll-bar");
    let thumb_hover = els_hover
        .iter()
        .find(|e| e.key.as_deref() == Some("thumb"))
        .expect("thumb");
    assert!(
        (thumb_hover.rect[2] - 12.0).abs() < 0.25,
        "hovered thumb must widen to 12 pt (got {})",
        thumb_hover.rect[2]
    );
    assert_eq!(thumb_hover.fill, tok.accent);
    assert_eq!(sb_hover.fill, tok.window_bg.alpha(0.78));

    // 4. Move pointer away and advance past 750 ms hold + fade tail -> settles back to 0.0 at 0 Hz
    rt.pointer_move(40.0, 40.0);
    for _ in 0..90 {
        rt.frame(0.02);
    }
    let els_settled = rt.elements();
    let sb_settled = els_settled
        .iter()
        .find(|e| e.key.as_deref() == Some("scroll-bar"))
        .expect("scroll-bar");
    assert_eq!(
        sb_settled.opacity, 0.0,
        "overlay scrollbar must fade back to 0.0"
    );
    assert!(
        !rt.animating(),
        "settled overlay scrollbar must return to 0 Hz idle"
    );
}

#[test]
fn a_themes_status_colors_replace_boxxys_with_readable_text() {
    let mut theme = builtin_app_themes().remove(0);
    let own = BoxxyTokens::from_theme(&theme, &theme.colors);
    theme.status.danger = Some("#ffb3b3".to_string());
    let tok = BoxxyTokens::from_theme(&theme, &theme.colors);
    assert_eq!(tok.destructive_bg, c("#ffb3b3"));
    assert_eq!(tok.destructive_fg, c("#111418"));
    assert_eq!(tok.warning_bg, own.warning_bg);
    assert_eq!(tok.success_text, own.success_text);
}

#[test]
fn the_soft_style_changes_shapes_but_not_colors() {
    for theme in ["boxxy-dark", "boxxy-light"] {
        let own = build_boxxy_kit(theme, false, None, false);
        let soft = build_boxxy_kit_styled(theme, false, None, Some(ThemeStyle::Soft), false);
        let (a, b) = (boxxy_tokens(&own), boxxy_tokens(&soft));
        assert_eq!(a.style, ThemeStyle::Tactile);
        assert_eq!(b.style, ThemeStyle::Soft);
        assert_eq!((a.window_bg, a.card_bg), (b.window_bg, b.card_bg));
        assert_eq!((a.accent, a.accent_fg), (b.accent, b.accent_fg));

        assert_eq!((b.border_width, b.press_shift), (1.0, 0.0));
        assert_eq!(b.ink_border.a, 1.0);
        assert_eq!(b.hover_fg, b.card_fg);

        assert_eq!((a.chrome_border, b.chrome_border), (a.border_width, 0.0));
        // The fills of the tabs are equally far apart.
        assert_eq!(a.tab_gap + 2.0 * a.border_width, b.tab_gap);
        assert_eq!((a.control_border, a.control_bg), (a.ink_border, a.card_bg));
        assert_eq!(b.control_border, Color::TRANSPARENT);
        // Without an outline, only the fill sets a button apart from what is below it.
        for below in [b.window_bg, b.card_bg, b.popover_bg, b.surface_hover] {
            assert_ne!(b.control_bg, below);
        }
        assert!(b.shadow_popover.blur > 0.0 && b.shadow_popover.x == 0.0);
        assert_eq!(soft.metrics.popover.unwrap().border_width, 1.0);

        assert_eq!(a.hover_on(a.accent, a.accent_fg), a.surface_hover);
        assert_ne!(b.hover_on(b.accent, b.accent_fg), b.surface_hover);
    }
}

#[test]
fn soft_panels_always_stand_out_from_what_is_below_them() {
    let gap = |a: Color, b: Color| {
        let gap = |a, b| (rune::theme::srgb_encode(a) - rune::theme::srgb_encode(b)).abs();
        gap(a.r, b.r).max(gap(a.g, b.g)).max(gap(a.b, b.b))
    };
    for theme in ["boxxy-dark", "boxxy-light"] {
        let kit = build_boxxy_kit_styled(theme, false, None, Some(ThemeStyle::Soft), false);
        let tok = boxxy_tokens(&kit);
        assert_eq!(tok.panel_border, Color::TRANSPARENT);
        for below in [tok.window_bg, tok.popover_bg, tok.sidebar_bg, tok.card_bg] {
            for fill in [tok.card_bg, tok.window_bg] {
                let panel = tok.panel(fill, below);
                assert!(gap(panel, below) > 0.04, "{theme}: {panel:?} on {below:?}");
                assert_ne!(panel, tok.control_bg);
            }
        }

        let own = build_boxxy_kit(theme, false, None, false);
        let own = boxxy_tokens(&own);
        assert_eq!(own.panel(own.card_bg, own.window_bg), own.card_bg);
        assert_eq!(own.panel_border, own.ink_border);
    }
}

#[test]
fn the_soft_header_bar_continues_the_terminal_with_readable_text() {
    let kit = |style| build_boxxy_kit_styled("boxxy-dark", false, None, Some(style), true);
    let soft = kit(ThemeStyle::Soft);
    let soft = boxxy_tokens(&soft);

    let dark = soft.with_header_like(c("#262427"));
    assert_eq!(dark.headerbar_bg, c("#262427"));
    assert_eq!(dark.headerbar_fg, soft.headerbar_fg);
    let light = soft.with_header_like(c("#fdf6e3"));
    assert_eq!(light.headerbar_fg, Color::BLACK);

    let tactile = kit(ThemeStyle::Tactile);
    let tactile = boxxy_tokens(&tactile);
    let same = tactile.with_header_like(c("#fdf6e3"));
    assert_eq!(same.headerbar_bg, tactile.headerbar_bg);
}

#[test]
fn soft_text_fields_have_an_outline_only_with_focus() {
    for theme in ["boxxy-dark", "boxxy-light"] {
        let kit = build_boxxy_kit_styled(theme, false, None, Some(ThemeStyle::Soft), false);
        let tok = boxxy_tokens(&kit);
        assert_eq!(tok.field_border(false), Color::TRANSPARENT);
        assert_eq!(tok.field_border(true), tok.accent);
        assert_eq!(tok.field_border_or(tok.ink_border, true), tok.accent);
        assert_eq!(tok.outline(tok.ink_border), Color::TRANSPARENT);
        for below in [tok.window_bg, tok.popover_bg, tok.sidebar_bg, tok.card_bg] {
            assert_ne!(tok.field(tok.card_bg, below), below);
        }

        let own = build_boxxy_kit_styled(theme, false, None, Some(ThemeStyle::Tactile), false);
        let own = boxxy_tokens(&own);
        assert_eq!(own.field(own.card_bg, own.window_bg), own.card_bg);
        assert_eq!(own.field_border(false), own.ink_border);
        assert_eq!(own.field_border(true), own.accent);
        assert_eq!(own.field_border_or(own.ink_border, true), own.ink_border);
    }
}

#[test]
fn soft_buttons_show_on_every_surface_of_themes_with_similar_grays() {
    let gap = |a: Color, b: Color| {
        let gap = |a, b| (rune::theme::srgb_encode(a) - rune::theme::srgb_encode(b)).abs();
        gap(a.r, b.r).max(gap(a.g, b.g)).max(gap(a.b, b.b))
    };
    // Window, sidebar, card and popup of Adwaita Light, Yaru Light, Breeze Light and Adwaita Dark.
    for [window, sidebar, card, popover] in [
        ["#f3f3f5", "#ebebed", "#ffffff", "#ffffff"],
        ["#fafafa", "#f2f2f2", "#ffffff", "#f2f2f2"],
        ["#eff0f1", "#e3e5e7", "#fcfcfc", "#e3e5e7"],
        ["#222226", "#2e2e32", "#343437", "#36363a"],
    ] {
        let is_dark = window == "#222226";
        let mut def = builtin_app_themes()
            .into_iter()
            .find(|def| def.is_dark == is_dark)
            .unwrap();
        def.style = ThemeStyle::Soft;
        def.colors.window_bg = window.to_string();
        def.colors.sidebar_bg = sidebar.to_string();
        def.colors.card_bg = card.to_string();
        def.colors.popover_bg = popover.to_string();
        let kit = build_boxxy_kit_for_definition(&def, None);
        let tok = boxxy_tokens(&kit);
        for below in [tok.window_bg, tok.sidebar_bg, tok.card_bg, tok.popover_bg] {
            let (card, inset) = (
                tok.panel(tok.card_bg, below),
                tok.panel(tok.window_bg, below),
            );
            for surface in [below, card, inset] {
                assert!(
                    gap(tok.control_bg, surface) >= 0.04,
                    "{window}: {surface:?}"
                );
            }
        }
    }
}

#[test]
fn surfaces_are_solid_and_only_raised_ones_have_an_outline() {
    for style in [ThemeStyle::Tactile, ThemeStyle::Soft] {
        for theme in ["boxxy-dark", "boxxy-light"] {
            let kit = build_boxxy_kit_styled(theme, false, None, Some(style), false);
            let tok = boxxy_tokens(&kit);
            for (surface, fill) in [
                (Surface::Sidebar, tok.sidebar_bg),
                (Surface::Header, tok.headerbar_bg),
            ] {
                let look = tok.surface_look(surface);
                assert_eq!((look.fill, look.border, look.shadow), (fill, None, None));
            }
            for (surface, shadow) in [
                (Surface::Popup, tok.shadow_popover),
                (Surface::Dialog, tok.shadow_popover),
                (Surface::Toast, tok.shadow_card),
                (Surface::FloatingButton, tok.shadow_control),
            ] {
                let look = tok.surface_look(surface);
                assert_eq!(look.fill, tok.popover_bg);
                assert_eq!(
                    look.border,
                    Some((tok.border_width, tok.ink_border, tok.ink_border))
                );
                assert_eq!(look.shadow, Some(shadow));
            }
        }
    }
}

/// `color` over `behind`, mixed as the renderer does.
fn over(color: Color, behind: Color) -> Color {
    use rune::theme::{srgb_decode, srgb_encode};
    let mix = |c, b| srgb_decode(srgb_encode(b) + (srgb_encode(c) - srgb_encode(b)) * color.a);
    Color {
        r: mix(color.r, behind.r),
        g: mix(color.g, behind.g),
        b: mix(color.b, behind.b),
        a: 1.0,
    }
}

#[test]
fn text_on_glass_is_readable_whatever_is_behind_it() {
    let contrast = |a: Color, b: Color| {
        let (a, b) = (a.luminance() + 0.05, b.luminance() + 0.05);
        a.max(b) / a.min(b)
    };
    // Besides the built-in themes: text that is only just readable, and light cards in a dark one.
    let variants = [
        None,
        Some(("#808080", "#111111")),
        Some(("#f4f4f4", "#1a1a1a")),
        Some(("#30343c", "#a0a4ac")),
    ];
    for theme in builtin_app_themes() {
        for variant in variants {
            let mut def = theme.clone();
            def.style = ThemeStyle::Glass;
            if let Some((bg, fg)) = variant {
                for color in [&mut def.colors.card_bg, &mut def.colors.popover_bg] {
                    *color = bg.to_string();
                }
                for color in [&mut def.colors.card_fg, &mut def.colors.popover_fg] {
                    *color = fg.to_string();
                }
            }
            let kit = build_boxxy_kit_for_definition(&def, None);
            let tok = boxxy_tokens(&kit);
            let kit = kit_over_desktop(kit.clone(), true);
            let on_desktop = boxxy_tokens(&kit);
            let fill = |surface| on_desktop.surface_look(surface).fill;
            for (glass, solid, fg) in [
                (fill(Surface::Popup), tok.popover_bg, tok.popover_fg),
                (fill(Surface::Dialog), tok.popover_bg, tok.popover_fg),
                (fill(Surface::Sidebar), tok.sidebar_bg, tok.sidebar_fg),
                (fill(Surface::DialogSidebar), tok.sidebar_bg, tok.sidebar_fg),
                (fill(Surface::DialogContent), tok.window_bg, tok.window_fg),
                (fill(Surface::Header), tok.headerbar_bg, tok.headerbar_fg),
                (tok.control_bg, tok.control_bg.alpha(1.0), tok.card_fg),
            ] {
                let wanted = contrast(fg, solid).min(4.5) - 0.01;
                for behind in [Color::WHITE, Color::BLACK, c("#ff0000"), c("#00ff00")] {
                    let shown = contrast(fg, over(glass, behind));
                    assert!(
                        shown >= wanted,
                        "{variant:?} on {behind:?}: {shown} < {wanted}"
                    );
                }
            }
        }
    }
}

#[test]
fn glass_blurs_or_is_solid() {
    const FLOATING: [Surface; 5] = [
        Surface::Popup,
        Surface::Toast,
        Surface::FloatingButton,
        Surface::Dialog,
        Surface::DialogFrame,
    ];
    const PARTS: [Surface; 3] = [
        Surface::DialogSidebar,
        Surface::DialogContent,
        Surface::Header,
    ];
    for theme in ["boxxy-dark", "boxxy-light"] {
        let kit = build_boxxy_kit_styled(theme, false, None, Some(ThemeStyle::Glass), false);
        let tok = boxxy_tokens(&kit).into_owned();
        for surface in FLOATING {
            let look = tok.surface_look(surface);
            assert!(look.fill.a < 1.0 && look.blur.is_some(), "{surface:?}");
        }
        for surface in PARTS {
            let look = tok.surface_look(surface);
            assert!(look.fill.a < 1.0 && look.blur.is_none(), "{surface:?}");
        }
        let backdrop = kit.metrics.popup_backdrop.unwrap();
        assert!(backdrop.sigma > 0.0 && backdrop.fill.unwrap().a < 1.0);

        let kit = kit_with_blur(kit, false);
        let tok = boxxy_tokens(&kit);
        for surface in FLOATING.into_iter().chain(PARTS) {
            let look = tok.surface_look(surface);
            assert_eq!((look.fill.a, look.blur), (1.0, None), "{surface:?}");
        }
        let backdrop = kit.metrics.popup_backdrop.unwrap();
        assert_eq!((backdrop.sigma, backdrop.fill), (0.0, Some(tok.popover_bg)));
        assert_eq!(kit.metrics.menu.unwrap().fill, Some(tok.popover_bg));
    }
}

#[test]
fn only_the_glass_sidebar_shows_the_desktop() {
    for style in [ThemeStyle::Tactile, ThemeStyle::Soft, ThemeStyle::Glass] {
        let kit = build_boxxy_kit_styled("boxxy-dark", false, None, Some(style), false);
        let sidebar = |kit: &Kit| boxxy_tokens(kit).surface_look(Surface::Sidebar).fill.a;
        assert_eq!(sidebar(&kit), 1.0);
        let kit = kit_over_desktop(kit, true);
        assert_eq!(sidebar(&kit) < 1.0, style == ThemeStyle::Glass);
        assert_eq!(sidebar(&kit_over_desktop(kit, false)), 1.0);
    }
}
