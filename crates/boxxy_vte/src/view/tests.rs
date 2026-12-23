use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use arc_swap::ArcSwap;
use base64::Engine;
use rune::{
    App, AppSpec, Color, Cx, Env, Family, GridRow, Key, KeyEvent, KeyModifierState, Mods, Runtime,
    Shape,
};

use super::*;
use crate::engine::grid::Scroll;
use crate::engine::index::{Column, Line, Point, Side};
use crate::engine::selection::{Selection, SelectionType};
use crate::engine::term::TermMode;
use crate::terminal::HeadlessTerminal;
use crate::terminal::vi_controller::ViCommand;

#[test]
fn metrics_invalidate_on_scale_and_zoom_and_stay_positive() {
    let mut m = TerminalFontMetrics::default();
    let cfg = TerminalFontConfig::default();

    let rev1 = m.revision;
    assert!(!m.ensure_updated(&cfg, 1.0));
    assert_eq!(m.revision, rev1);
    assert!(m.char_width > 2.0);
    assert!(m.char_height > 4.0);

    // Fractional Wayland scale transitions invalidate & recompute
    for scale in [1.25_f32, 1.5, 2.0] {
        let prev = m.revision;
        assert!(m.ensure_updated(&cfg, scale));
        assert_eq!(m.revision, prev + 1);
        assert!((m.char_height * scale - (m.char_height * scale).round()).abs() < 1e-3);
    }

    // Zoom transition invalidates
    let mut zoomed = cfg.clone();
    zoomed.zoom = 1.5;
    assert!(m.ensure_updated(&zoomed, 2.0));
    assert!(m.font_size > cfg.effective_size());
}

#[test]
#[cfg(not(target_os = "macos"))]
fn font_size_converts_points_to_logical_pixels_and_clamps_in_points() {
    let size = |size_pt: f32, interface_zoom: f32| {
        TerminalFontConfig {
            size_pt,
            interface_zoom,
            ..TerminalFontConfig::default()
        }
        .effective_size()
    };
    assert!((size(16.0, 1.0) - 21.333).abs() < 0.01);
    assert!((size(16.0, 1.5) - 21.333 / 1.5).abs() < 0.01);
    assert!((size(2.0, 1.0) - 8.0).abs() < 0.01);
    assert!((size(200.0, 1.0) - 128.0).abs() < 0.01);
}

#[test]
fn metrics_invalidate_on_font_epoch_and_with_families_transition() {
    let cfg = TerminalFontConfig {
        family: String::new(),
        size_pt: 17.0,
        zoom: 1.0,
        interface_zoom: 1.0,
        cell_width_scale: 1.0,
        cell_height_scale: 1.0,
    };

    let mut m = TerminalFontMetrics::default();
    let (epoch_a, rev_a, cw_a) = {
        let _guard = rune::text::with_families("Inter", "Inter");
        m.ensure_updated(&cfg, 1.0);
        assert!(
            !m.ensure_updated(&cfg, 1.0),
            "settled second call in scope A must hit cache"
        );
        (rune::text::font_epoch(), m.revision, m.char_width)
    };

    let (epoch_b, cw_b) = {
        let _guard = rune::text::with_families("Inter", "ui-monospace");
        let epoch_now = rune::text::font_epoch();
        assert_ne!(
            epoch_now, epoch_a,
            "with_families scope must advance font_epoch"
        );
        let _ = m.ensure_updated(&cfg, 1.0);
        assert!(
            !m.ensure_updated(&cfg, 1.0),
            "settled second call in scope B must hit cache"
        );
        (epoch_now, m.char_width)
    };

    assert_ne!(epoch_a, epoch_b);
    assert!(rev_a >= 1);
    assert!(cw_a > 2.0 && cw_b > 2.0);
}

#[test]
fn legacy_pango_font_strings_sanitize_and_resolve_to_system_mono_or_fallback_stack() {
    assert_eq!(sanitize_font_family_name(""), "");
    assert_eq!(sanitize_font_family_name("Monospace"), "Monospace");
    assert_eq!(sanitize_font_family_name("Monospace 12"), "Monospace");
    assert_eq!(
        sanitize_font_family_name("FantasqueSansM Nerd Font Mono 14"),
        "FantasqueSansM Nerd Font Mono"
    );
    assert_eq!(
        sanitize_font_family_name("JetBrains Mono 12.5"),
        "JetBrains Mono"
    );
    assert_eq!(sanitize_font_family_name("Hack 11pt"), "Hack");
    assert_eq!(sanitize_font_family_name("Fira Code 14px"), "Fira Code");

    // Version numbers (< 5) and leading numbers must never be stripped.
    assert_eq!(
        sanitize_font_family_name("Noto Sans Symbols 2"),
        "Noto Sans Symbols 2"
    );
    assert_eq!(sanitize_font_family_name("Source Sans 3"), "Source Sans 3");
    assert_eq!(
        sanitize_font_family_name("3270 Nerd Font"),
        "3270 Nerd Font"
    );
    assert_eq!(sanitize_font_family_name("B612 Mono"), "B612 Mono");

    for generic in ["", "monospace", "Monospace", "Monospace 12", "ui-monospace"] {
        let cfg = TerminalFontConfig {
            family: generic.to_string(),
            ..TerminalFontConfig::default()
        };
        assert_eq!(
            cfg.resolved_family(),
            Family::SystemMono,
            "generic family {generic:?} must resolve to Family::SystemMono"
        );
    }

    let custom_cfg = TerminalFontConfig {
        family: "FantasqueSansM Nerd Font Mono 14".to_string(),
        ..TerminalFontConfig::default()
    };
    match custom_cfg.resolved_family() {
        Family::Named(list) => {
            assert_eq!(list, "\"FantasqueSansM Nerd Font Mono\", ui-monospace");
        }
        other => panic!("expected Family::Named with ui-monospace fallback, got {other:?}"),
    }
}

#[test]
fn cell_width_and_height_scales_apply_tracking_and_centered_baseline() {
    let base_cfg = TerminalFontConfig {
        family: String::new(),
        size_pt: 14.0,
        zoom: 1.0,
        interface_zoom: 1.0,
        cell_width_scale: 1.0,
        cell_height_scale: 1.0,
    };
    let mut base_m = TerminalFontMetrics::default();
    base_m.ensure_updated(&base_cfg, 1.0);
    assert_eq!(base_m.tracking, 0.0);

    for w_scale in [0.85_f32, 1.0, 1.25, 1.5] {
        let cfg = TerminalFontConfig {
            cell_width_scale: w_scale,
            ..base_cfg.clone()
        };
        let mut m = TerminalFontMetrics::default();
        m.ensure_updated(&cfg, 1.0);

        let sample = "0123456789ABCDEF";
        let (shaped_w, _) = rune::text::measure(sample, &[], m.text_style, None);
        let expected_w = sample.len() as f32 * m.char_width;
        assert!(
            (shaped_w - expected_w).abs() < 0.25,
            "16-char run width {shaped_w} drifted from 16 * char_width {expected_w} at w_scale={w_scale}"
        );
    }

    let tall_cfg = TerminalFontConfig {
        cell_height_scale: 1.6,
        ..base_cfg
    };
    let mut tall_m = TerminalFontMetrics::default();
    tall_m.ensure_updated(&tall_cfg, 1.0);
    assert!(tall_m.char_height > base_m.char_height);
    assert!(tall_m.glyph_offset_y > 2.0);
    assert!(tall_m.baseline > base_m.baseline);
    assert!(tall_m.baseline < tall_m.char_height);
}

#[test]
fn procedural_box_drawing_blocks_and_powerline_cover_all_codepoints() {
    let fg = Color::WHITE;
    for cp in (0x2500u32..=0x257F)
        .chain(0x2580u32..=0x259F)
        .chain(0xE0B0u32..=0xE0BF)
    {
        let ch = char::from_u32(cp).expect("valid scalar");
        assert!(
            is_procedural_cell_char(ch),
            "U+{cp:04X} must be flagged procedural"
        );
        let (shape, handled) = try_append_cell_shape(Shape::new(), ch, 16.0, 0.0, 9.0, 18.0, fg);
        assert!(handled, "U+{cp:04X} must be handled");
        assert!(
            !shape.is_empty(),
            "U+{cp:04X} ({ch:?}) must emit non-empty vector geometry"
        );
    }
}

#[test]
fn terminal_view_builds_and_reuses_two_generation_row_cache() {
    let rs = demo_terminal_fixture(72, 10);
    let mut state = TerminalViewState::new(rs);

    let _el1 = terminal_view(&mut state, "term-1", 1.0);
    let (hits1, misses1) = state.cache.stats();
    assert!(misses1 > 0);

    // Second render with identical RenderState hits cache on every single row!
    let _el2 = terminal_view(&mut state, "term-1", 1.0);
    let (hits2, misses2) = state.cache.stats();
    assert_eq!(misses2, misses1);
    assert_eq!(hits2 - hits1, 10);
}

#[test]
fn grid_row_rc_ptr_eq_reused_across_cursor_blinks_selection_drags_and_scrollback() {
    let mut h = HeadlessTerminal::new(48, 6);
    for idx in 0..10 {
        h.feed(format!("history-and-viewport-row-{idx:02}\r\n").as_bytes());
    }
    h.feed(b"active-prompt-line");

    let rs = Arc::new(ArcSwap::from_pointee(h.render_state()));
    let mut tv = TerminalViewState::new(rs);
    let _ = terminal_view(&mut tv, "term-reuse", 1.25);

    let collect_row_ptrs = |tv: &mut TerminalViewState| -> Vec<Rc<GridRow>> {
        let snap = tv.render_state.load();
        (0..snap.screen_lines)
            .map(|r| {
                let row_cells = &snap.cells[r * snap.columns..(r + 1) * snap.columns];
                let hash = cache::hash_row_cells(row_cells, snap.columns);
                tv.cache.get(hash).expect("cached row hit").grid_row
            })
            .collect()
    };

    let (_, misses_initial) = tv.cache.stats();
    let ptrs_frame1 = collect_row_ptrs(&mut tv);
    assert_eq!(ptrs_frame1.len(), 6);

    // 1. Cursor blink + link hover + search highlight + selection drag must cause 0 misses
    // and preserve 100% `Rc::ptr_eq` across every visible `GridRow`.
    tv.cursor_blink_visible = false;
    tv.hovered_link = Some((2, 0, 10));
    tv.search_query = Some("row".to_string());
    {
        let mut sel = Selection::new(
            SelectionType::Simple,
            Point::new(Line(1), Column(2)),
            Side::Left,
        );
        sel.update(Point::new(Line(3), Column(12)), Side::Right);
        h.term.selection = Some(sel);
        tv.render_state.store(Arc::new(h.render_state()));
    }
    let _ = terminal_view(&mut tv, "term-reuse", 1.25);
    let (_, misses_after_overlays) = tv.cache.stats();
    assert_eq!(
        misses_after_overlays, misses_initial,
        "cursor blink, selection drag, search, and hover must not rebuild any GridRow"
    );
    let ptrs_frame2 = collect_row_ptrs(&mut tv);
    for (a, b) in ptrs_frame1.iter().zip(ptrs_frame2.iter()) {
        assert!(
            Rc::ptr_eq(a, b),
            "Rc<GridRow> identity must hold across overlays"
        );
    }

    // 2. Scroll up 2 lines into scrollback history: rows 0..4 of frame 1 shift to rows 2..6
    // of frame 3 and must reuse the exact same `Rc<GridRow>` pointers!
    h.term.scroll_display(Scroll::Delta(2));
    tv.render_state.store(Arc::new(h.render_state()));
    let _ = terminal_view(&mut tv, "term-reuse", 1.25);
    let ptrs_scrolled = collect_row_ptrs(&mut tv);
    for i in 0..4 {
        assert!(
            Rc::ptr_eq(&ptrs_frame1[i], &ptrs_scrolled[i + 2]),
            "scrolled row {i} -> {} must reuse identical Rc<GridRow>",
            i + 2
        );
    }
}

#[test]
fn native_rune_grid_exposes_terminal_role_rows_box_drawing_and_caret_for_a11y() {
    let rs = demo_terminal_fixture(78, 8);
    let tv = Rc::new(RefCell::new(TerminalViewState::new(rs)));
    let mut rt = Runtime::new(
        tv,
        |s: &Rc<RefCell<TerminalViewState>>, cx: &mut Cx<Rc<RefCell<TerminalViewState>>>| {
            let scale = cx.env().scale;
            let mut v = s.borrow_mut();
            terminal_view(&mut v, "term-a11y", scale)
        },
        (760.0, 220.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let tree = rt.accessibility_tree();
    let has_terminal_node = tree.nodes.iter().any(|(_, n)| {
        format!("{:?}", n.role()).eq_ignore_ascii_case("terminal") && n.text_selection().is_some()
    });
    assert!(
        has_terminal_node,
        "rune::grid must expose Role::Terminal with active caret text_selection"
    );

    let mut combined_a11y_text = String::new();
    for (_, node) in &tree.nodes {
        if let Some(val) = node.value() {
            combined_a11y_text.push_str(val);
            combined_a11y_text.push('\n');
        }
    }
    assert!(combined_a11y_text.contains("boxxy-rune"));
    assert!(combined_a11y_text.contains("Undercurl"));
    assert!(combined_a11y_text.contains("👨‍👩‍👧‍👦"));
    assert!(combined_a11y_text.contains("╭──┬──╮"));
    assert!(combined_a11y_text.contains("boxxy.dev"));
    assert!(combined_a11y_text.contains("cargo test -p boxxy-vte"));
}

#[test]
fn kitty_three_layer_z_index_separates_cell_backgrounds_and_snaps_across_fractional_scales() {
    let mut h = HeadlessTerminal::new(32, 8);
    // Colored cell background on row 2, cols 2..10
    h.feed(b"\x1b[3;3H\x1b[48;2;40;90;60;38;2;255;255;255m LAYERED \x1b[0m");
    let px_b64 = base64::engine::general_purpose::STANDARD.encode([255u8, 0, 0, 255]);
    // z=-2_000_000_000 (BelowCellBg), z=-10 (BelowText), z=10 (AboveText)
    let seq = format!(
        "\x1b[2;3H\x1b_Gq=2,a=T,C=1,i=1,f=32,s=1,v=1,c=4,r=2,z=-2000000000;{px_b64}\x1b\\\
         \x1b[3;3H\x1b_Gq=2,a=T,C=1,i=2,f=32,s=1,v=1,c=4,r=2,z=-10;{px_b64}\x1b\\\
         \x1b[4;3H\x1b_Gq=2,a=T,C=1,i=3,f=32,s=1,v=1,c=4,r=2,z=10;{px_b64}\x1b\\"
    );
    h.feed(seq.as_bytes());

    let rs = Arc::new(ArcSwap::from_pointee(h.render_state()));
    let tv = Rc::new(RefCell::new(TerminalViewState::new(rs)));

    for scale in [1.0_f32, 1.25, 1.5, 1.75, 2.0] {
        // Verify adjacent snapped cell edges share exact 0.0 px boundary across all columns.
        let cw = {
            let mut v = tv.borrow_mut();
            let TerminalViewState {
                ref mut metrics,
                ref config,
                ..
            } = *v;
            metrics.ensure_updated(&config.font, scale);
            metrics.char_width
        };
        let pad = snap_grid(10.0, scale);
        for col in 0..31 {
            let r_left = snap_box_edges(
                pad + col as f32 * cw,
                pad,
                pad + (col + 1) as f32 * cw,
                pad + 18.0,
                scale,
            );
            let r_right = snap_box_edges(
                pad + (col + 1) as f32 * cw,
                pad,
                pad + (col + 2) as f32 * cw,
                pad + 18.0,
                scale,
            );
            assert!(
                ((r_left[0] + r_left[2]) - r_right[0]).abs() < 1e-5,
                "adjacent snapped columns cracked at col {col}, scale {scale}"
            );
        }

        let mut rt = Runtime::new(
            Rc::clone(&tv),
            |s: &Rc<RefCell<TerminalViewState>>, cx: &mut Cx<Rc<RefCell<TerminalViewState>>>| {
                let sc = cx.env().scale;
                let mut v = s.borrow_mut();
                terminal_view(&mut v, "term-kitty3", sc)
            },
            (400.0, 220.0),
            Env::new(true, scale),
        );
        rt.frame(0.0);

        // All 3 Kitty textures uploaded and separate cell-bg canvas mounted for `BelowText` compliance!
        assert_eq!(rt.state.borrow().kitty_cache.len(), 3);
        assert!(rt.find("term-kitty3-k-bg-0").is_some());
        assert!(rt.find("term-kitty3-bg").is_some());
        assert!(rt.find("term-kitty3-k-mid-0").is_some());
        assert!(rt.find("term-kitty3-grid").is_some());
        assert!(rt.find("term-kitty3-k-top-0").is_some());
    }
}

#[test]
fn cursor_blink_rests_at_zero_hz_when_unfocused_or_steady() {
    let rs = demo_terminal_fixture(40, 6);
    let mut state = TerminalViewState::new(rs);
    // Default steady cursor -> 0 Hz
    assert!(!state.cursor_should_blink());

    // Blinking cursor via DECSCUSR 1 (`CSI 1 SP q`)
    let mut h = crate::terminal::HeadlessTerminal::new(40, 6);
    h.feed(b"\x1b[1 qhello");
    let mut blink_rs = crate::engine::term::RenderState::default();
    blink_rs.update_from(&mut h.term, 2);
    state.render_state.store(Arc::new(blink_rs));

    assert!(state.cursor_should_blink());
    state.focused = false;
    assert!(!state.cursor_should_blink());
    state.focused = true;
    state.set_visible(false);
    assert!(!state.cursor_should_blink());
}

#[test]
fn simd_viewport_search_finds_literal_matches() {
    let rs = demo_terminal_fixture(72, 8);
    let snap = rs.load();
    let matches = collect_viewport_search_matches(&snap, "boxxy", true);
    assert!(matches.len() >= 3, "expected >= 3 matches, got {matches:?}");
}

#[test]
fn non_ascii_and_powerline_cells_pin_wide_glyphs_and_emit_vector_caps() {
    let mut h = crate::terminal::HeadlessTerminal::new(40, 2);
    // Simulate a Starship/fish prompt mixing wide emoji + powerline PUA + ASCII text + OSC 8 link.
    h.feed(
        "🌊 \u{e0b6}\x1b]8;;https://boxxy.dev\x1b\\~/boxxy\x1b]8;;\x1b\\\u{e0b4} main".as_bytes(),
    );
    let rs = h.render_state();
    let row0 = &rs.cells[0..40];
    let style = TerminalFontMetrics::default().text_style;
    let cached = painter::build_cached_row(
        row0,
        &TerminalPalette::boxxy_dark(),
        None,
        style,
        8.0,
        16.0,
        0.66,
        true,
        true,
    );
    let gr = &cached.grid_row;
    assert!(
        gr.is_byte_order(),
        "GridRow must enforce logical byte_order"
    );
    assert!(
        gr.overlay_shape().is_some(),
        "Powerline rounded caps must attach procedural vector Shape"
    );
    assert_eq!(
        gr.cell_count(),
        1,
        "wide emoji `🌊` must sit in a pinned GridCell"
    );
    assert_eq!(
        gr.links().len(),
        1,
        "OSC 8 hyperlink must attach to GridRow"
    );
    // `🌊` occupies cols 0..2, space at col 2, `\u{e0b6}` at col 3, `~/boxxy` at bytes 4..11,
    // `\u{e0b4}` at col 11, space at col 12, `main` at bytes 13..17.
    assert_eq!(gr.text(), "    ~/boxxy  main");
    let reading = gr
        .reading_line_text()
        .expect("procedural reading_line present");
    assert!(reading.contains('\u{e0b6}') && reading.contains('\u{e0b4}'));
}

#[test]
fn headless_powerline_box_table_and_block_cursor_sit_flush_at_column_n() {
    let mut h = HeadlessTerminal::new(48, 6);
    h.feed(
        concat!(
            "\x1b[38;2;126;200;104m\u{e0b6}\x1b[48;2;126;200;104;38;2;29;29;32m boxxy \x1b[0;38;2;126;200;104m\u{e0b0}\x1b[0m\r\n",
            "╭──────┬──────╮  ╔══════╗  ░▒▓█\r\n",
            "│ cell │  ok  │  ║ data ║  ▁▃▅▇\r\n",
            "╰──────┴──────╯  ╚══════╝  ▙▛▜▟\r\n",
            "sa ds df cv d"
        )
        .as_bytes(),
    );

    let rs = Arc::new(ArcSwap::from_pointee(h.render_state()));
    let view_ref = Rc::new(RefCell::new(TerminalViewState::new(rs)));

    for scale in [1.0_f32, 1.25, 1.5, 2.0] {
        let mut rt = Runtime::new(
            Rc::clone(&view_ref),
            |s: &Rc<RefCell<TerminalViewState>>, cx: &mut Cx<Rc<RefCell<TerminalViewState>>>| {
                let sc = cx.env().scale;
                let mut v = s.borrow_mut();
                terminal_view(&mut v, "term-vte01", sc)
            },
            (520.0, 220.0),
            Env::new(true, scale),
        );
        rt.frame(0.0);

        let v = rt.state.borrow();
        let snap = v.render_state.load();
        assert_eq!(snap.cursor_point.line.0, 4);
        assert_eq!(snap.cursor_point.column.0, 13);

        let typed = "sa ds df cv d";
        let (shaped_w, _) = rune::text::measure(typed, &[], v.metrics.text_style, None);
        let cursor_col_x = 13.0 * v.metrics.char_width;
        assert!(
            (shaped_w - cursor_col_x).abs() < 0.25,
            "typed run advance {shaped_w} drifted from block cursor x {cursor_col_x} at scale {scale}"
        );
    }
}

#[test]
fn headless_runtime_verifies_kitty_rgba_indexed_csi_u_drag_copy_and_vi_yank() {
    struct HarnessState {
        term: Rc<RefCell<HeadlessTerminal>>,
        view: Rc<RefCell<TerminalViewState>>,
        last_seen_gen: u64,
        pty_out: Vec<Vec<u8>>,
        yanked: Option<String>,
    }

    fn init_harness() -> HarnessState {
        let mut h = HeadlessTerminal::new(50, 12);
        h.feed(b"\x1b[=3uhello world from boxxy-vte\r\nsecond line");
        let rs = Arc::new(ArcSwap::from_pointee(h.render_state()));
        let generation = rs.load().generation;
        HarnessState {
            term: Rc::new(RefCell::new(h)),
            view: Rc::new(RefCell::new(TerminalViewState::new(rs))),
            last_seen_gen: generation,
            pty_out: Vec::new(),
            yanked: None,
        }
    }

    let spec = AppSpec {
        poll: Some(|s: &mut HarnessState, _now, _tx| {
            let g = s.view.borrow().render_state.load().generation;
            if g != s.last_seen_gen {
                s.last_seen_gen = g;
                true
            } else {
                false
            }
        }),
        ..AppSpec::new(
            "VTE Test",
            (520.0, 280.0),
            init_harness,
            |s: &HarnessState, cx: &mut Cx<HarnessState>| {
                let scale = cx.env().scale;
                let mut v = s.view.borrow_mut();
                terminal_view(&mut v, "term", scale)
            },
        )
    };
    let app = App::new(spec);

    let mut rt = app.headless_runtime((520.0, 280.0), Env::new(true, 1.0));
    rt.frame(0.0);

    // 1. Verify Kitty CSI u keystroke encoding under mode 3 (DISAMBIGUATE | REPORT_EVENT_TYPES)
    let mode = rt.state.term.borrow().mode();
    assert!(mode.contains(TermMode::DISAMBIGUATE_ESC_CODES | TermMode::REPORT_EVENT_TYPES));
    let encoded = translate_rune_key_event(
        &KeyEvent {
            key: Key::Text("c".into()),
            mods: Mods::CTRL,
        },
        KeyModifierState::default(),
        None,
        mode,
        KeyEventType::Press,
    )
    .expect("CSI u Ctrl+C");
    assert_eq!(encoded, b"\x1b[99;5u");
    rt.state.pty_out.push(encoded);

    // 2. Verify drag selection + copy resolution
    {
        let mut t = rt.state.term.borrow_mut();
        let mut sel = Selection::new(
            SelectionType::Simple,
            Point::new(Line(0), Column(6)),
            Side::Left,
        );
        sel.update(Point::new(Line(0), Column(10)), Side::Right);
        t.term.selection = Some(sel);
        let snap = t.render_state();
        let copied = resolve_copy_text(&snap, None, None);
        assert_eq!(copied.as_deref(), Some("world"));
        rt.state.view.borrow().render_state.store(Arc::new(snap));
    }
    rt.frame(1.0 / 60.0);

    // 3. Verify Vi mode toggle + `yy` yank
    {
        let mut v = rt.state.view.borrow_mut();
        let mut t = rt.state.term.borrow_mut();
        let toggle_act = v.vi.toggle();
        t.term.vi_apply_action(toggle_act);
        assert_eq!(
            handle_rune_vi_key(
                &mut v.vi,
                &KeyEvent {
                    key: Key::Text("y".into()),
                    mods: Mods::NONE,
                }
            ),
            ViCommand::None
        );
        let cmd = handle_rune_vi_key(
            &mut v.vi,
            &KeyEvent {
                key: Key::Text("y".into()),
                mods: Mods::NONE,
            },
        );
        assert!(matches!(cmd, ViCommand::Engine(_)));
        let yanked = if let ViCommand::Engine(act) = cmd {
            t.term.vi_apply_action(act).clipboard_text
        } else {
            None
        };
        drop(t);
        drop(v);
        rt.state.yanked = yanked;
    }
    assert_eq!(rt.state.yanked.as_deref(), Some("second line"));

    // 4. Verify Kitty RGBA + indexed textures upload & clear cleanly on unmap
    let mut kitty_snap = (*demo_terminal_fixture(72, 12).load_full()).clone();
    kitty_snap.generation = rt.state.last_seen_gen + 1;
    rt.state
        .view
        .borrow()
        .render_state
        .store(Arc::new(kitty_snap));
    rt.frame(2.0 / 60.0);
    assert_eq!(rt.state.view.borrow().kitty_cache.len(), 2);
    rt.state.view.borrow_mut().set_visible(false);
    assert!(rt.state.view.borrow().kitty_cache.is_empty());
}

#[test]
fn headless_pointer_selection_modes_shift_extend_autoscroll_osc133_and_sgr_mouse() {
    use rune::{Drag, PhysicalInput, PointerButton, Tx, el};
    use std::time::Duration;

    struct GestureHarness {
        term: Rc<RefCell<HeadlessTerminal>>,
        view: Rc<RefCell<TerminalViewState>>,
        pty_writes: Rc<RefCell<Vec<Vec<u8>>>>,
    }

    // Populate 14 history lines + 6 visible lines, ending with an OSC 133 `cl=line` prompt.
    let mut h = HeadlessTerminal::new(40, 6);
    for idx in 0..14 {
        h.feed(format!("history-line-{idx:02} alpha beta\r\n").as_bytes());
    }
    h.feed(b"first visible words here\r\n");
    h.feed(b"block-A1 block-B1\r\n");
    h.feed(b"block-A2 block-B2\r\n");
    h.feed(b"\x1b]133;A;cl=line\x07$ \x1b]133;B\x07echo hello");

    let rs = Arc::new(ArcSwap::from_pointee(h.render_state()));
    let harness = GestureHarness {
        term: Rc::new(RefCell::new(h)),
        view: Rc::new(RefCell::new(TerminalViewState::new(rs))),
        pty_writes: Rc::new(RefCell::new(Vec::new())),
    };

    fn view_fn(s: &GestureHarness, cx: &mut Cx<GestureHarness>) -> rune::El {
        let scale = cx.env().scale;
        let (tw, th, term_el) = {
            let mut v = s.view.borrow_mut();
            let (tw, th) = v.preferred_size(scale);
            let el = terminal_view_sized(&mut v, "term-ptr", scale, Some((tw, th)));
            (tw, th, el)
        };
        el().key("ptr-surface")
            .size(tw, th)
            .pointer_buttons([PointerButton::Middle, PointerButton::Secondary])
            .on_drag(move |st: &mut GestureHarness, d: &mut Drag, tx: &mut Tx| {
                let input = PointerDragInput::from_rune(d, tx, tw, th);
                let rs_arc = st.view.borrow().render_state.clone();
                let outcome = {
                    let mut v = st.view.borrow_mut();
                    let mut t = st.term.borrow_mut();
                    let mut writes = st.pty_writes.borrow_mut();
                    let mut target = HeadlessPointerTarget::new(&mut t, &rs_arc, &mut writes);
                    v.handle_pointer_drag(input, &mut target)
                };
                match outcome {
                    PointerDragOutcome::ArmAutoscroll => {
                        tx.drag_repeat_after(Duration::from_millis(AUTOSCROLL_INTERVAL_MS));
                    }
                    PointerDragOutcome::PublishSelection => {
                        tx.offer_primary_selection(|g: &GestureHarness| {
                            g.view
                                .borrow()
                                .render_state
                                .load()
                                .selection_text()
                                .unwrap_or_default()
                        });
                        if let Some(txt) = rs_arc.load().selection_text() {
                            tx.copy(txt);
                        }
                    }
                    _ => {}
                }
            })
            .child(term_el)
    }

    let mut rt = Runtime::new(harness, view_fn, (480.0, 220.0), Env::new(true, 1.0));
    rt.frame(0.0);

    let (pad, cw, ch) = {
        let v = rt.state.view.borrow();
        (
            v.config.padding,
            v.metrics.char_width,
            v.metrics.char_height,
        )
    };
    let cell_center = |col: usize, row: usize| -> (f32, f32) {
        (
            pad + (col as f32 + 0.25) * cw,
            pad + (row as f32 + 0.5) * ch,
        )
    };
    let cell_right = |col: usize, row: usize| -> (f32, f32) {
        (
            pad + (col as f32 + 0.85) * cw,
            pad + (row as f32 + 0.5) * ch,
        )
    };

    // Visible rows on the 6-line viewport:
    // row 0: history-line-12 alpha beta
    // row 1: history-line-13 alpha beta
    // row 2: first visible words here
    // row 3: block-A1 block-B1
    // row 4: block-A2 block-B2
    // row 5: $ echo hello

    // 1. Single-click drag selection (`Simple`) across "visible" on row 2 (cols 6..=12)
    let (x0, y2) = cell_center(6, 2);
    let (x1, _) = cell_right(12, 2);
    rt.pointer_down(x0, y2);
    rt.pointer_move(x1, y2);
    rt.pointer_up(x1, y2);
    rt.frame(0.02);
    let copied = rt.take_copy_request().expect("copy queued on drag release");
    assert_eq!(copied.content().text(), "visible");

    // 2. Shift + Click extends existing selection to "visible words" (end of col 18)
    let (x_words_end, _) = cell_right(18, 2);
    rt.physical_input(PhysicalInput::Modifiers(Mods::SHIFT));
    rt.pointer_down(x_words_end, y2);
    rt.pointer_up(x_words_end, y2);
    rt.physical_input(PhysicalInput::Modifiers(Mods::NONE));
    rt.frame(0.02);
    let extended = rt.take_copy_request().expect("copy queued on Shift+Click");
    assert_eq!(extended.content().text(), "visible words");

    // 3. Double-click word (`Semantic`) selection on "words" (col 15, row 2)
    // Advance > 0.5s first so multi-click counter starts fresh at 1.
    let (xw, _) = cell_center(15, 2);
    rt.frame(0.6);
    rt.pointer_down(xw, y2);
    rt.pointer_up(xw, y2);
    rt.frame(0.05);
    rt.pointer_down(xw, y2);
    rt.pointer_up(xw, y2);
    rt.frame(0.05);
    let _ = rt.take_copy_request();
    assert_eq!(
        rt.state.view.borrow().resolve_active_copy_text().as_deref(),
        Some("words")
    );

    // 4. Triple-click full-line (`Lines`) selection on row 2 (within 0.5s double-click window!)
    rt.pointer_down(xw, y2);
    rt.pointer_up(xw, y2);
    rt.frame(0.05);
    let _ = rt.take_copy_request();
    assert_eq!(
        rt.state.view.borrow().resolve_active_copy_text().as_deref(),
        Some("first visible words here\n")
    );

    // 5. Alt + drag rectangular block selection across rows 3..=4, cols 0..=7 ("block-A1\nblock-A2")
    rt.frame(0.6);
    let (bx0, by0) = cell_center(0, 3);
    let (bx1, by1) = cell_right(7, 4);
    rt.physical_input(PhysicalInput::Modifiers(Mods::ALT));
    rt.pointer_down(bx0, by0);
    rt.pointer_move(bx1, by1);
    rt.pointer_up(bx1, by1);
    rt.physical_input(PhysicalInput::Modifiers(Mods::NONE));
    rt.frame(0.02);
    let block_copy = rt.take_copy_request().expect("block selection copy");
    assert_eq!(block_copy.content().text(), "block-A1\nblock-A2");

    // 6. OSC 133 prompt click-to-move-cursor: cursor is at end of `$ echo hello` (col 12, row 5);
    // unmodified single click at col 7 (`h` of `hello`) emits 5 `\x1b[D` left-arrow steps!
    rt.frame(0.6);
    let (px, py) = cell_center(7, 5);
    rt.pointer_down(px, py);
    rt.pointer_up(px, py);
    rt.frame(0.02);
    assert_eq!(
        rt.state.pty_writes.borrow().last().map(Vec::as_slice),
        Some(b"\x1b[D\x1b[D\x1b[D\x1b[D\x1b[D".as_slice())
    );

    // 7. Edge autoscroll: drag upward into top edge zone (`y = 1.0`) and step 30ms frames!
    rt.frame(0.6);
    assert_eq!(rt.state.view.borrow().render_state.load().display_offset, 0);
    let (ax, ay) = cell_center(4, 3);
    rt.pointer_down(ax, ay);
    rt.pointer_move(ax, 1.0);
    rt.frame(0.01);
    rt.frame(0.03);
    rt.frame(0.03);
    assert!(
        rt.state.view.borrow().render_state.load().display_offset > 0,
        "25ms edge autoscroll must scroll up into history while held in top zone"
    );
    rt.pointer_up(ax, 1.0);
    rt.frame(0.02);
    let offset_after_release = rt.state.view.borrow().render_state.load().display_offset;
    rt.frame(0.10);
    assert_eq!(
        rt.state.view.borrow().render_state.load().display_offset,
        offset_after_release,
        "autoscroll must stop immediately (0 Hz) on pointer release"
    );

    // 8. SGR `1006` + `1002` `MOUSE_DRAG` reporting & passive TUI selection extraction
    {
        let mut t = rt.state.term.borrow_mut();
        t.term.scroll_display(Scroll::Bottom);
        t.feed(b"\r\n\x1b[?1002;1006h\x1b[7mTUI_SELECTED\x1b[0m normal");
        let snap = t.render_state();
        rt.state.view.borrow().render_state.store(Arc::new(snap));
        rt.state.pty_writes.borrow_mut().clear();
    }
    rt.frame(0.6);
    let (mx0, my5) = cell_center(0, 5);
    let (mx1, _) = cell_center(11, 5);
    rt.pointer_down(mx0, my5);
    rt.pointer_move(mx0 + 1.0, my5);
    rt.pointer_move(mx1, my5);
    rt.pointer_up(mx1, my5);
    rt.frame(0.02);

    let writes = rt.state.pty_writes.borrow().clone();
    assert_eq!(
        writes,
        vec![
            b"\x1b[<0;1;6M".to_vec(),
            b"\x1b[<32;12;6M".to_vec(),
            b"\x1b[<0;12;6m".to_vec(),
        ]
    );
    assert_eq!(
        rt.state.view.borrow().resolve_active_copy_text().as_deref(),
        Some("TUI_SELECTED")
    );
}

#[test]
fn headless_keyboard_selection_escape_osc133_kitty_csi_u_xkb_fallback_and_ime() {
    use rune::{Ime, PhysicalInput, PhysicalKeyCode, Tx};

    struct KeyHarness {
        term: Rc<RefCell<HeadlessTerminal>>,
        view: Rc<RefCell<TerminalViewState>>,
        pty_writes: Rc<RefCell<Vec<Vec<u8>>>>,
    }

    let mut h = HeadlessTerminal::new(48, 5);
    // Feed 14 lines with two distinct OSC 133 prompt blocks (`A` -> `B` -> `C`) in history.
    h.feed(b"\x1b]133;A\x07$ \x1b]133;B\x07first-prompt\r\n\x1b]133;C\x07");
    for idx in 0..6 {
        h.feed(format!("output-row-{idx}\r\n").as_bytes());
    }
    h.feed(b"\x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07second-prompt\r\n\x1b]133;C\x07");
    for idx in 0..5 {
        h.feed(format!("more-output-{idx}\r\n").as_bytes());
    }
    h.feed(b"select me now");

    let rs = Arc::new(ArcSwap::from_pointee(h.render_state()));
    let init = KeyHarness {
        term: Rc::new(RefCell::new(h)),
        view: Rc::new(RefCell::new(TerminalViewState::new(rs))),
        pty_writes: Rc::new(RefCell::new(Vec::new())),
    };

    let spec = AppSpec {
        on_key: Some(|s: &mut KeyHarness, ev: &KeyEvent, tx: &mut Tx| {
            let input = TerminalKeyInput::from_rune(ev, tx);
            let rs_arc = s.view.borrow().render_state.clone();
            let outcome = {
                let mut v = s.view.borrow_mut();
                let mut t = s.term.borrow_mut();
                let mut writes = s.pty_writes.borrow_mut();
                let mut target = HeadlessPointerTarget::new(&mut t, &rs_arc, &mut writes);
                v.handle_terminal_key_down(&input, &mut target)
            };
            outcome != TerminalKeyOutcome::NotHandled
        }),
        ..AppSpec::without_init(
            "VTE-05 Keyboard & IME",
            (520.0, 200.0),
            |s: &KeyHarness, cx: &mut Cx<KeyHarness>| {
                let sc = cx.env().scale;
                let mut v = s.view.borrow_mut();
                terminal_view(&mut v, "term-k", sc)
            },
        )
    };
    let app = spec
        .with_state(init)
        .modifier_keys()
        .on_key_up_capture(|s: &mut KeyHarness, ev: &KeyEvent, tx: &mut Tx| {
            let input = TerminalKeyInput::from_rune(ev, tx);
            let rs_arc = s.view.borrow().render_state.clone();
            let mut v = s.view.borrow_mut();
            let mut t = s.term.borrow_mut();
            let mut writes = s.pty_writes.borrow_mut();
            let mut target = HeadlessPointerTarget::new(&mut t, &rs_arc, &mut writes);
            v.handle_terminal_key_up(&input, &mut target)
        })
        .on_ime(|s: &mut KeyHarness, ime: &Ime, _tx: &mut Tx| {
            let rs_arc = s.view.borrow().render_state.clone();
            let mut v = s.view.borrow_mut();
            let mut t = s.term.borrow_mut();
            let mut writes = s.pty_writes.borrow_mut();
            let mut target = HeadlessPointerTarget::new(&mut t, &rs_arc, &mut writes);
            v.handle_ime_event(ime, &mut target)
        });

    let mut rt = app.headless_runtime((520.0, 200.0), Env::new(true, 1.0));
    rt.frame(0.0);

    // 1. Seed a selection on "select" (line 4, cols 0..=5), adjust with `Shift+Right` x 3 -> "select me",
    // then press unmodified `Escape` to clear selection WITHOUT sending `\x1b` to the PTY!
    {
        let mut t = rt.state.term.borrow_mut();
        let mut sel = Selection::new(
            SelectionType::Simple,
            Point::new(Line(4), Column(0)),
            Side::Left,
        );
        sel.update(Point::new(Line(4), Column(5)), Side::Right);
        t.term.selection = Some(sel);
        rt.state
            .view
            .borrow()
            .render_state
            .store(Arc::new(t.render_state()));
    }
    rt.frame(0.016);
    assert_eq!(
        rt.state.view.borrow().resolve_active_copy_text().as_deref(),
        Some("select")
    );

    for _ in 0..3 {
        rt.key(KeyEvent {
            key: Key::Right,
            mods: Mods::SHIFT,
        });
    }
    rt.frame(0.016);
    assert_eq!(
        rt.state.view.borrow().resolve_active_copy_text().as_deref(),
        Some("select me")
    );

    // First Escape clears selection and emits ZERO bytes to PTY!
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::NONE,
    });
    rt.frame(0.016);
    assert!(rt.state.view.borrow().resolve_active_copy_text().is_none());
    assert!(
        rt.state.pty_writes.borrow().is_empty(),
        "Escape clearing selection must not leak \\x1b to the PTY"
    );

    // Second Escape (with no selection active) sends `\x1b` to PTY!
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::NONE,
    });
    rt.frame(0.016);
    assert_eq!(
        rt.state.pty_writes.borrow().last().map(Vec::as_slice),
        Some(b"\x1b".as_slice())
    );

    // 2. `OSC 133` `Ctrl+Shift+PageUp` / `Ctrl+Shift+PageDown` prompt jumps
    assert_eq!(rt.state.view.borrow().render_state.load().display_offset, 0);
    rt.key(KeyEvent {
        key: Key::PageUp,
        mods: Mods::CTRL.union(Mods::SHIFT),
    });
    rt.frame(0.016);
    let offset_p2 = rt.state.view.borrow().render_state.load().display_offset;
    assert!(
        offset_p2 > 0,
        "Ctrl+Shift+PageUp must jump to previous OSC 133 prompt"
    );

    rt.key(KeyEvent {
        key: Key::PageUp,
        mods: Mods::CTRL.union(Mods::SHIFT),
    });
    rt.frame(0.016);
    let offset_p1 = rt.state.view.borrow().render_state.load().display_offset;
    assert!(
        offset_p1 > offset_p2,
        "second Ctrl+Shift+PageUp must jump to earlier OSC 133 prompt"
    );

    rt.key(KeyEvent {
        key: Key::PageDown,
        mods: Mods::CTRL.union(Mods::SHIFT),
    });
    rt.frame(0.016);
    assert_eq!(
        rt.state.view.borrow().render_state.load().display_offset,
        offset_p2,
        "Ctrl+Shift+PageDown must jump forward to next OSC 133 prompt"
    );

    // 3. Non-Latin XKB layout fallback: Cyrillic `'с'` on `PhysicalKeyCode::KeyC` + `Ctrl` -> `\x03`!
    rt.state.pty_writes.borrow_mut().clear();
    rt.physical_key_input(
        PhysicalInput::Key {
            key: PhysicalKeyCode::KeyC,
            mods: Mods::CTRL,
            pressed: true,
            repeat: false,
            text: None,
            consumed_mods: Default::default(),
        },
        KeyEvent {
            key: Key::Text("с".into()),
            mods: Mods::CTRL,
        },
        Some('с'),
    );
    rt.frame(0.016);
    assert_eq!(
        rt.state.pty_writes.borrow().last().map(Vec::as_slice),
        Some(b"\x03".as_slice()),
        "Ctrl + Cyrillic 'с' on KeyC must emit \\x03 SIGINT via PhysicalKeyCode fallback"
    );

    // 4. Full Kitty `CSI u` mode `7` (`DISAMBIGUATE | REPORT_EVENT_TYPES | REPORT_ALTERNATE_KEYS`):
    // press, repeat (`:2u`), release (`:3u`), and Cyrillic alternate base key (`1089::99;5u`)!
    {
        let mut t = rt.state.term.borrow_mut();
        t.feed(b"\x1b[=7u");
        rt.state
            .view
            .borrow()
            .render_state
            .store(Arc::new(t.render_state()));
        rt.state.pty_writes.borrow_mut().clear();
    }
    rt.frame(0.016);

    // Press, repeat, and release `Ctrl+a`
    for (pressed, repeat) in [(true, false), (true, true), (false, false)] {
        rt.physical_key_input(
            PhysicalInput::Key {
                key: PhysicalKeyCode::KeyA,
                mods: Mods::CTRL,
                pressed,
                repeat,
                text: None,
                consumed_mods: Default::default(),
            },
            KeyEvent {
                key: Key::Command('a'),
                mods: Mods::CTRL,
            },
            Some('a'),
        );
    }
    // Press `Ctrl+с` (Cyrillic `U+0441` = 1089, Latin base `'c'` = 99) under REPORT_ALTERNATE_KEYS
    rt.physical_key_input(
        PhysicalInput::Key {
            key: PhysicalKeyCode::KeyC,
            mods: Mods::CTRL,
            pressed: true,
            repeat: false,
            text: None,
            consumed_mods: Default::default(),
        },
        KeyEvent {
            key: Key::Text("с".into()),
            mods: Mods::CTRL,
        },
        Some('с'),
    );
    rt.frame(0.016);

    assert_eq!(
        *rt.state.pty_writes.borrow(),
        vec![
            b"\x1b[97;5u".to_vec(),       // Press
            b"\x1b[97;5:2u".to_vec(),     // Repeat
            b"\x1b[97;5:3u".to_vec(),     // Release
            b"\x1b[1089::99;5u".to_vec(), // Alternate base key
        ]
    );

    // 5. Wayland / Desktop IME (`Ime::Preedit` inline overlay -> `Ime::Commit` PTY delivery)
    rt.state.pty_writes.borrow_mut().clear();
    rt.ime(Ime::Preedit("にほん".into(), Some((0, 9)), Vec::new()));
    rt.frame(0.016);
    assert!(
        rt.find("term-k-ime-preedit").is_some(),
        "active IME Preedit must render inline at the cursor cell"
    );

    rt.ime(Ime::Commit("日本".into()));
    rt.frame(0.016);
    assert!(
        rt.find("term-k-ime-preedit").is_none(),
        "IME Commit must clear the inline Preedit overlay"
    );
    assert_eq!(
        rt.state.pty_writes.borrow().last().map(Vec::as_slice),
        Some("日本".as_bytes())
    );
}

#[test]
fn block_cursor_glyph_lands_at_once_when_typing_mid_line() {
    use rune::Tx;

    struct TypeHarness {
        term: HeadlessTerminal,
        view: RefCell<TerminalViewState>,
    }

    let mut h = HeadlessTerminal::new(40, 4);
    // Cursor sits on the `b` of `bcd`.
    h.feed(b"abcd\x1b[3D");
    let rs = Arc::new(ArcSwap::from_pointee(h.render_state()));
    let init = TypeHarness {
        term: h,
        view: RefCell::new(TerminalViewState::new(rs)),
    };
    let spec = AppSpec {
        on_key: Some(|s: &mut TypeHarness, ev: &KeyEvent, _tx: &mut Tx| {
            match &ev.key {
                // Insert before the cursor, as a shell line editor does.
                Key::Text(t) => s.term.feed(format!("\x1b[@{t}").as_bytes()),
                Key::End => s.term.feed(b"\x1b[20G"),
                Key::Home => s.term.feed(b"\x1b[1G"),
                _ => return false,
            };
            let next = Arc::new(s.term.render_state());
            s.view.borrow().render_state.store(next);
            true
        }),
        ..AppSpec::without_init(
            "Cursor glyph",
            (520.0, 200.0),
            |s: &TypeHarness, cx: &mut Cx<TypeHarness>| {
                let scale = cx.env().scale;
                terminal_view(&mut s.view.borrow_mut(), "term-c", scale)
            },
        )
    };
    let mut rt = spec
        .with_state(init)
        .headless_runtime((520.0, 200.0), Env::new(true, 1.0));
    rt.frame(0.0);
    rt.frame(1.0);

    let cw = rt.state.view.borrow().metrics.char_width;
    let glyph_x = |rt: &Runtime<TypeHarness>| rt.find("term-c-cursor-glyph").map(|(x, _)| x);
    let before = glyph_x(&rt).expect("glyph under the block cursor");

    let press = |rt: &mut Runtime<TypeHarness>, key: Key| {
        rt.key(KeyEvent {
            key,
            mods: Mods::NONE,
        });
        rt.frame(0.001);
    };

    press(&mut rt, Key::Text("x".into()));
    let after = glyph_x(&rt).expect("glyph follows the cursor");
    assert!(
        (after - before - cw).abs() < 1.0,
        "glyph must jump one cell, moved {} of {cw}",
        after - before
    );
    assert!(!rt.animating(), "typing mid-line must not animate");

    // Moving onto a blank cell and back must not fade the glyph out or in.
    press(&mut rt, Key::End);
    assert!(glyph_x(&rt).is_none());
    assert!(!rt.animating(), "glyph must not fade out");
    press(&mut rt, Key::Home);
    assert!(glyph_x(&rt).is_some());
    assert!(!rt.animating(), "glyph must not fade in");
}
