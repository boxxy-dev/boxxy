use super::*;

#[test]
fn indexes_all_static_svg_gpa_and_png_assets() {
    let svgs = all_static_icon_names();
    let gpas = all_gpa_icon_names();
    let pngs = all_png_asset_names();

    assert!(
        svgs.len() >= 55,
        "expected >= 55 static SVG icons, got {}",
        svgs.len()
    );
    assert!(
        gpas.len() >= 15,
        "expected >= 15 Grappa .gpa icons, got {}",
        gpas.len()
    );
    assert!(
        pngs.len() >= 3,
        "expected >= 3 PNG assets, got {}",
        pngs.len()
    );

    assert!(static_icon("boxxy-settings-symbolic").is_some());
    assert!(static_icon("boxxy-settings-symbolic.svg").is_some());
    assert!(static_icon("python").is_some());
    assert!(png_asset("dev.boxxy.BoxxyTerminal").is_some());
    assert!(png_asset("whats_new_banner.png").is_some());
}

#[test]
fn symbolic_svgs_use_current_color_while_brand_svgs_keep_colors() {
    let settings = static_icon("boxxy-settings-symbolic").expect("settings icon");
    assert!(
        settings.body.contains("currentColor"),
        "symbolic SVG must rewrite ink to currentColor: {}",
        settings.body
    );

    let python = static_icon("python").expect("python icon");
    assert!(
        python.body.contains("#0288d1") && python.body.contains("#fdd835"),
        "non-symbolic SVG must keep brand colors"
    );
}

#[test]
fn every_gpa_icon_parses_and_renders_non_empty_visible_svg() {
    for name in all_gpa_icon_names() {
        let doc = gpa_icon(name).expect("indexed gpa icon");
        let state = doc.primary_visible_state();
        let body = doc.build_svg_body(state, 0.25);
        assert!(
            !body.is_empty(),
            "gpa icon `{name}` produced empty SVG body in primary visible state `{state}`"
        );
        assert!(
            body.contains("currentColor") || body.contains('#'),
            "gpa icon `{name}` missing paint color in state `{state}`: {body}"
        );
    }
}

#[test]
fn bell_is_static_in_state_0_and_animated_in_state_1() {
    let bell = gpa_icon("boxxy-bell").expect("boxxy-bell");
    assert!(!bell.is_animated_in_state(Some("0")));
    assert!(bell.is_animated_in_state(Some("1")));

    // State 0 caches identical OwnedIcon identity (0 Hz idle)
    let a = bell.render_icon(Some("0"), 0.0);
    let b = bell.render_icon(Some("0"), 1.5);
    assert_eq!(a.id(), b.id());

    // State 1 translates attached bell paths over time
    let f0 = bell.build_svg_body("1", 0.0);
    let f1 = bell.build_svg_body("1", 0.15);
    assert_ne!(f0, f1, "ringing bell state 1 should animate over time");
}

#[test]
fn active_loaders_animate_and_respect_zero_hz_idle_gates() {
    for name in [
        "boxxy-spinner",
        "boxxy-celestial-loader",
        "boxxy-terminal-working",
    ] {
        let doc = gpa_icon(name).expect("loader icon");
        let state = doc.primary_visible_state();
        assert!(
            doc.is_animated_in_state(Some(state)),
            "expected `{name}` to be animated in `{state}`"
        );

        let frame_a = doc.build_svg_body(state, 0.0);
        let frame_b = doc.build_svg_body(state, 0.45);
        assert_ne!(
            frame_a, frame_b,
            "loader `{name}` should produce distinct dash frames over time"
        );

        let mut pb = GpaPlayback::default();
        // Zero Hz idle when hidden, unfocused, or paused
        assert!(!pb.needs_tick(doc, false, true));
        assert!(!pb.needs_tick(doc, true, false));
        pb.paused = true;
        assert!(!pb.needs_tick(doc, true, true));
        assert!(!pb.advance(doc, 1.0 / 60.0, true, true));

        // Active when unpaused, visible, and focused
        pb.paused = false;
        assert!(pb.needs_tick(doc, true, true));
        assert!(pb.advance(doc, 1.0 / 60.0, true, true));
        assert!(pb.elapsed_secs > 0.0);
    }
}

#[test]
fn static_gpa_icons_never_schedule_ticks_and_cache_identity() {
    for name in [
        "boxxy-terminal",
        "boxxy-git",
        "boxxy-pencil",
        "boxxy-monitor",
        "boxxy-boxxyclaw",
    ] {
        let doc = gpa_icon(name).expect("static gpa icon");
        assert!(!doc.is_animated_in_state(None));
        let pb = GpaPlayback::default();
        assert!(!pb.needs_tick(doc, true, true));

        let first = doc.render_icon(None, 0.0);
        let second = doc.render_icon(None, 2.0);
        assert_eq!(first.id(), second.id());
    }
}

#[test]
fn the_bell_moves_while_it_rings_and_shows_at_rest() {
    let bell = gpa_icon("boxxy-bell").expect("bell");
    let body = |state, secs| bell.build_svg_body(state, secs);
    assert!(!body("0", 0.0).is_empty());
    assert_ne!(body("1", 0.0), body("1", 0.1));
}
