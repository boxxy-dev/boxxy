use boxxy_themes::{
    BoxxyTokens, ThemeStyle, boxxy_tokens, build_boxxy_kit, build_boxxy_kit_styled,
};
use rune::{Color, Cx, El, Env, Key, KeyEvent, Mods, Runtime, TextEdit, col};
use rune_kit::Kit;

use super::*;

#[test]
fn autocomplete_keyboard_navigation_and_utf8_cursor_splicing() {
    let mut ac = sample_autocomplete_state();
    assert!(ac.open);
    assert_eq!(ac.selected_idx, 0);

    assert_eq!(
        ac.handle_key(&Key::Down, false),
        AutocompleteKeyOutcome::Navigated(1)
    );
    assert_eq!(
        ac.handle_key(&Key::Down, false),
        AutocompleteKeyOutcome::Navigated(2)
    );
    assert_eq!(
        ac.handle_key(&Key::Down, false),
        AutocompleteKeyOutcome::Navigated(0)
    );
    assert_eq!(
        ac.handle_key(&Key::Up, false),
        AutocompleteKeyOutcome::Navigated(2)
    );

    let accepted = ac.handle_key(&Key::Enter, false);
    assert_eq!(
        accepted,
        AutocompleteKeyOutcome::Accepted {
            item_id: "cmd".to_string(),
            insert_text: "/debate".to_string(),
            replace_range: 0..1,
        }
    );
    assert!(!ac.open);

    // UTF-8 safe cursor splicing
    let (spliced, cursor) =
        splice_completion("hello @src world", 6..10, "@crates/app/src/main.rs", true);
    assert_eq!(spliced, "hello @crates/app/src/main.rs world");
    assert_eq!(cursor, 29);

    let (spliced_end, cursor_end) = splice_completion("ask :ni", 4..7, ":niko-una", true);
    assert_eq!(spliced_end, "ask :niko-una ");
    assert_eq!(cursor_end, 14);
}

#[test]
fn tactile_button_and_editable_avatar_interactions_in_headless_runtime() {
    #[derive(Default)]
    struct State {
        clicks: u32,
        edit_clicked: bool,
        ac: AutocompleteState,
    }

    fn view(s: &State, _cx: &mut Cx<State>) -> El {
        let kit = build_boxxy_kit("boxxy-dark", false, None, true);
        col()
            .w_full()
            .h_full()
            .gap(12.0)
            .child(
                TactileButton::new("action-btn", "Run")
                    .tone(TactileTone::Suggested)
                    .build(&kit)
                    .on_press(|st: &mut State| st.clicks += 1),
            )
            .child(EditableAvatar::new("user-av", "ME").build(
                &kit,
                |st: &mut State| st.edit_clicked = true,
                |_| {},
            ))
            .child(
                AutocompletePopover::new("ac", &s.ac).build(&kit, |st: &mut State, idx, _| {
                    let _ = st.ac.accept(Some(idx));
                }),
            )
    }

    let env = Env {
        system_dark: true,
        scale: 1.0,
    };
    let mut rt = Runtime::new(
        State {
            ac: sample_autocomplete_state(),
            ..State::default()
        },
        view,
        (600.0, 420.0),
        env,
    );
    rt.frame(0.0);

    let (bx, by) = rt.find("action-btn").expect("action-btn present");
    rt.pointer_down(bx, by);
    rt.pointer_up(bx, by);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.clicks, 1);

    let (ex, ey) = rt.find("user-av-edit").expect("avatar present");
    rt.pointer_down(ex, ey);
    rt.pointer_up(ex, ey);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.edit_clicked);

    let (ix, iy) = rt.find("ac-row-1").expect("autocomplete row present");
    rt.pointer_down(ix, iy);
    rt.pointer_up(ix, iy);
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.ac.open);
}

#[test]
fn boxxy_filter_dropdown_searches_889_palettes_selects_and_stays_zero_hz_idle() {
    struct State {
        combo: ComboboxState,
        options: Vec<ComboboxOption>,
        selected_id: String,
    }

    fn view(s: &State, _cx: &mut Cx<State>) -> El {
        let kit = build_boxxy_kit("boxxy-dark", false, None, true);
        let mut layer = Vec::new();
        let trigger = BoxxyFilterDropdown::new("pal-dd", &s.combo, &s.options, |st: &mut State| {
            &mut st.combo
        })
        .label("Terminal Palette")
        .search_placeholder("Search palettes…")
        .current(Some(&s.selected_id))
        .width(260.0)
        .on_choose(|st: &mut State, id, _| st.selected_id = id.to_string())
        .build(&kit, &mut layer);
        kit_root(col().padding(20.0).child(trigger), layer)
    }

    let options: Vec<ComboboxOption> = boxxy_themes::list_palettes()
        .into_iter()
        .map(|p| ComboboxOption::new(p.id, p.name))
        .collect();
    assert!(options.len() >= 800);

    let mut rt = Runtime::new(
        State {
            combo: ComboboxState::default(),
            options,
            selected_id: "adventure-time".to_string(),
        },
        view,
        (640.0, 480.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert!(!rt.animating(), "closed dropdown must stay 0 Hz idle");

    // Click trigger to open virtualized combobox popover (trigger turns active accent green)
    let (tx, ty) = rt.find("pal-dd-visual").expect("dropdown trigger present");
    rt.pointer_down(tx, ty);
    rt.pointer_up(tx, ty);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.combo.is_open());

    let kit = build_boxxy_kit("boxxy-dark", false, None, true);
    let tok = boxxy_tokens(&kit);
    let visual = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("pal-dd-visual"))
        .expect("open trigger mounted");
    assert_eq!(visual.fill, tok.accent, "open trigger highlights in accent");
    let divider = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("divider"))
        .expect("Rune still mounts the search divider");
    assert_eq!(divider.fill.a, 0.0, "no line under the search field");

    // Type filter query into focused search field and press Enter to pick Dracula
    for ch in ["d", "r", "a", "c", "u", "l", "a"] {
        rt.key(KeyEvent {
            key: Key::Text(ch.into()),
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(rt.state.combo.search().text, "dracula");

    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.combo.is_open(), "Enter chooses and closes");
    assert!(
        rt.state.selected_id.eq_ignore_ascii_case("dracula"),
        "expected dracula selected, got {}",
        rt.state.selected_id
    );
}

#[test]
fn boxxy_select_opens_chooses_and_dismisses_on_escape() {
    struct State {
        sel: SelectState,
        mode: String,
    }

    fn view(s: &State, _cx: &mut Cx<State>) -> El {
        let kit = build_boxxy_kit("boxxy-dark", false, None, true);
        let mut layer = Vec::new();
        let opts = [
            SelectOption::new("all", "All Modes (12)"),
            SelectOption::new("dark", "Dark (8)"),
            SelectOption::new("light", "Light (4)"),
        ];
        let trigger = BoxxySelect::options("mode-sel", opts)
            .label("Theme Mode")
            .current(Some(&s.mode))
            .open_state(&s.sel, |st: &mut State| &mut st.sel)
            .on_choose(|st: &mut State, id, _| st.mode = id.to_string())
            .compact()
            .build(&kit, &mut layer);
        kit_root(col().padding(20.0).child(trigger), layer)
    }

    let mut rt = Runtime::new(
        State {
            sel: SelectState::default(),
            mode: "all".to_string(),
        },
        view,
        (500.0, 360.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    let (sx, sy) = rt.find("mode-sel-trigger").expect("select trigger present");
    rt.pointer_down(sx, sy);
    rt.pointer_up(sx, sy);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.sel.is_open());

    let (ox, oy) = rt
        .find("mode-sel-option-dark")
        .expect("dark option present");
    rt.pointer_down(ox, oy);
    rt.pointer_up(ox, oy);
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.sel.is_open());
    assert_eq!(rt.state.mode, "dark");

    // Reopen and dismiss via Escape
    rt.pointer_down(sx, sy);
    rt.pointer_up(sx, sy);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.sel.is_open());
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.sel.is_open());
}

/// The options of an open dropdown that are filled with the solid highlight color.
fn highlighted_options<S: 'static>(rt: &Runtime<S>, prefix: &str) -> Vec<String> {
    let accent = boxxy_tokens(&build_boxxy_kit("boxxy-dark", false, None, true)).accent;
    let elements = rt.elements();
    let fills: Vec<_> = elements.iter().filter(|e| e.fill == accent).collect();
    elements
        .iter()
        .filter_map(|e| {
            let id = e.key.as_deref()?.strip_prefix(prefix)?;
            let inside = |f: &&rune::ElementInfo| {
                f.rect[1] >= e.rect[1] - 0.5 && f.rect[1] + f.rect[3] <= e.rect[1] + e.rect[3] + 0.5
            };
            fills.iter().any(inside).then(|| id.to_string())
        })
        .collect()
}

fn press<S: 'static>(rt: &mut Runtime<S>, key: Key) {
    rt.key(KeyEvent {
        key,
        mods: Mods::default(),
    });
    settle(rt);
}

fn settle<S: 'static>(rt: &mut Runtime<S>) {
    for _ in 0..20 {
        rt.frame(1.0 / 60.0);
    }
}

fn hover<S: 'static>(rt: &mut Runtime<S>, key: &str) {
    let (x, y) = rt.find(key).expect("option shown");
    rt.pointer_move(x, y);
    settle(rt);
}

#[test]
fn searchable_dropdown_has_one_highlight_moved_by_the_last_input() {
    struct State {
        combo: ComboboxState,
        options: Vec<ComboboxOption>,
        chosen: String,
    }

    fn view(s: &State, _cx: &mut Cx<State>) -> El {
        let kit = build_boxxy_kit("boxxy-dark", false, None, true);
        let mut layer = Vec::new();
        let trigger =
            BoxxyFilterDropdown::new("dd", &s.combo, &s.options, |st: &mut State| &mut st.combo)
                .current(Some(&s.chosen))
                .on_choose(|st: &mut State, id, _| st.chosen = id.to_string())
                .build(&kit, &mut layer);
        kit_root(col().padding(20.0).child(trigger), layer)
    }

    let mut rt = Runtime::new(
        State {
            combo: ComboboxState::default(),
            options: (0..30)
                .map(|i| ComboboxOption::new(format!("m{i}"), format!("Model {i}")))
                .collect(),
            chosen: "m2".to_string(),
        },
        view,
        (500.0, 480.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let (x, y) = rt.find("dd-visual").expect("trigger present");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    assert_eq!(highlighted_options(&rt, "dd-option-"), ["m2"]);

    hover(&mut rt, "dd-option-m5");
    assert_eq!(highlighted_options(&rt, "dd-option-"), ["m5"]);

    press(&mut rt, Key::Down);
    assert_eq!(highlighted_options(&rt, "dd-option-"), ["m6"]);

    // The list scrolls under the resting mouse, which must not take the highlight back.
    for _ in 0..10 {
        press(&mut rt, Key::Down);
    }
    assert_eq!(highlighted_options(&rt, "dd-option-"), ["m16"]);
    assert!(!rt.animating());

    press(&mut rt, Key::Enter);
    assert_eq!(rt.state.chosen, "m16");
}

#[test]
fn select_has_one_highlight_moved_by_the_last_input() {
    struct State {
        sel: SelectState,
        chosen: String,
    }

    fn view(s: &State, _cx: &mut Cx<State>) -> El {
        let kit = build_boxxy_kit("boxxy-dark", false, None, true);
        let mut layer = Vec::new();
        let options = (0..5).map(|i| SelectOption::new(format!("o{i}"), format!("Option {i}")));
        let trigger = BoxxySelect::options("sel", options)
            .current(Some(&s.chosen))
            .open_state(&s.sel, |st: &mut State| &mut st.sel)
            .on_choose(|st: &mut State, id, _| st.chosen = id.to_string())
            .build(&kit, &mut layer);
        kit_root(col().padding(20.0).child(trigger), layer)
    }

    let mut rt = Runtime::new(
        State {
            sel: SelectState::default(),
            chosen: "o1".to_string(),
        },
        view,
        (500.0, 480.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let (x, y) = rt.find("sel-trigger").expect("trigger present");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    assert_eq!(highlighted_options(&rt, "sel-option-"), ["o1"]);

    hover(&mut rt, "sel-option-o3");
    assert_eq!(highlighted_options(&rt, "sel-option-"), ["o3"]);

    press(&mut rt, Key::Up);
    assert_eq!(highlighted_options(&rt, "sel-option-"), ["o2"]);
    assert!(!rt.animating());

    press(&mut rt, Key::Enter);
    assert_eq!(rt.state.chosen, "o2");

    // Reopening starts from the chosen option again.
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(&mut rt);
    assert_eq!(highlighted_options(&rt, "sel-option-"), ["o2"]);
}

#[test]
fn boxed_password_and_entry_rows_toggle_reveal_focus_edit_and_delete() {
    struct State {
        url: TextEdit,
        pw: PasswordFieldState,
        deleted: bool,
        cancelled: bool,
    }

    fn view(s: &State, _cx: &mut Cx<State>) -> El {
        let kit = build_boxxy_kit("boxxy-dark", false, None, true);
        col().w(440.0).padding(16.0).child(
            BoxedList::new("api-list")
                .row(
                    BoxedEntryRow::new("ollama-url", "Base URL", &s.url, |st: &mut State| {
                        &mut st.url
                    })
                    .mono(true)
                    .on_cancel(|st: &mut State, _| st.cancelled = true)
                    .build(&kit),
                )
                .row(
                    BoxedPasswordRow::from_state(
                        "openai-key",
                        "OpenAI API Key",
                        &s.pw,
                        |st: &mut State| &mut st.pw,
                    )
                    .on_delete("Remove OpenAI API Key", |st: &mut State, _| {
                        st.deleted = true;
                    })
                    .build(&kit),
                )
                .build(&kit),
        )
    }

    let mut rt = Runtime::new(
        State {
            url: TextEdit::new("http://localhost:11434"),
            pw: PasswordFieldState::new("sk-test-12345"),
            deleted: false,
            cancelled: false,
        },
        view,
        (520.0, 300.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert!(!rt.state.pw.revealed);

    // Toggle password reveal eye
    let (rx, ry) = rt.find("openai-key-reveal").expect("reveal button present");
    rt.pointer_down(rx, ry);
    rt.pointer_up(rx, ry);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.pw.revealed);

    // Click Edit pencil on Base URL row -> focuses the field; pressing Escape triggers on_cancel & blurs
    let (ex, ey) = rt.find("ollama-url-edit").expect("edit button present");
    rt.pointer_down(ex, ey);
    rt.pointer_up(ex, ey);
    rt.frame(1.0 / 60.0);
    assert!(
        rt.state.url.focused,
        "edit pencil focuses the plain TextInput"
    );

    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
    assert!(rt.state.cancelled);
    assert!(!rt.state.url.focused);

    // Click Trash delete button on OpenAI key row
    let (dx, dy) = rt.find("openai-key-delete").expect("delete button present");
    rt.pointer_down(dx, dy);
    rt.pointer_up(dx, dy);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.deleted);
}

#[test]
fn color_swatch_picker_opens_popover_and_commits_hex_and_swatch_picks() {
    struct State {
        picker: ColorSwatchPickerState,
        committed: Option<String>,
    }

    fn view(s: &State, _cx: &mut Cx<State>) -> El {
        let kit = build_boxxy_kit("boxxy-dark", false, s.committed.as_deref(), true);
        let mut layer = Vec::new();
        let trigger =
            ColorSwatchPicker::new("accent-pick", &s.picker, |st: &mut State| &mut st.picker)
                .preset_hexes(["#7ec868", "#ff7eb6", "#00acc1"])
                .on_commit(|st: &mut State, hex_code, _| st.committed = Some(hex_code))
                .build(&kit, &mut layer);
        kit_root(col().padding(24.0).child(trigger), layer)
    }

    let mut rt = Runtime::new(
        State {
            picker: ColorSwatchPickerState::from_hex("#7ec868"),
            committed: None,
        },
        view,
        (540.0, 440.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert!(!rt.state.picker.open);

    // Click 28x28 swatch trigger to open ColorPicker popover
    let (sx, sy) = rt
        .find("accent-pick-swatch")
        .expect("swatch trigger present");
    rt.pointer_down(sx, sy);
    rt.pointer_up(sx, sy);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.picker.open);

    // Click suggested swatch1 (#ff7eb6) inside open ColorPicker
    let (wx, wy) = rt.find("swatch1").expect("preset swatch1 mounted");
    rt.pointer_down(wx, wy);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(wx, wy);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.committed.as_deref(), Some("#ff7eb6"));
    assert_eq!(rt.state.picker.hex_string(), "#ff7eb6");

    // Escape closes the popover cleanly
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.picker.open);
}

#[test]
fn theme_mini_preview_mounts_floating_popover_card_in_full_mode() {
    #[allow(clippy::trivially_copy_pass_by_ref)]
    fn view(dark: &bool, _cx: &mut Cx<bool>) -> El {
        let builtins = boxxy_themes::app_theme::builtin_app_themes();
        let colors = if *dark {
            &builtins[0].colors
        } else {
            &builtins[1].colors
        };
        col().padding(12.0).child(
            ThemeMiniPreview::new("mini", colors)
                .size(340.0, 148.0)
                .build(),
        )
    }

    let mut rt = Runtime::new(true, view, (400.0, 220.0), Env::new(true, 1.0));
    rt.frame(0.0);
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.key.as_deref() == Some("mini-popover")),
        "full ThemeMiniPreview must include floating bottom-right popover card"
    );
    assert!(!rt.animating());
}

#[test]
fn portrait_cache_loads_png_and_respects_stat_ttl() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("portrait.png");
    let png_bytes = boxxy_gpa::png_asset("dev.boxxy.BoxxyTerminal").expect("bundled app png");
    std::fs::write(&path, png_bytes).expect("write png");

    let cache = PortraitImageCache::new();
    assert!(cache.get_cached(&path).is_none());
    assert!(cache.load_or_refresh_blocking(&path));
    let pixels = cache.get_cached(&path).expect("decoded pixels");
    assert_ne!(pixels.size(), (0, 0));
    assert!(
        pixels.with_rgba(|_, _, _| ()).is_none(),
        "cached pixels carry mip levels (raw RGBA pixelates when drawn small)"
    );
    assert!(cache.is_fresh(&path));
    // Second call with unchanged mtime/len returns false (no redundant decode)
    assert!(!cache.load_or_refresh_blocking(&path));
}

#[test]
fn editable_avatar_offers_removal_only_for_a_picture() {
    fn view(s: &(bool, u32, u32), _cx: &mut Cx<(bool, u32, u32)>) -> El {
        let kit = build_boxxy_kit("boxxy-dark", false, None, true);
        let picture =
            s.0.then(|| rune::Pixels::from_rgba(1, 1, vec![200, 90, 90, 255]));
        col()
            .px(20.0)
            .py(20.0)
            .child(EditableAvatar::new("av", "ME").pixels(picture).build(
                &kit,
                |s: &mut (bool, u32, u32)| s.1 += 1,
                |s: &mut (bool, u32, u32)| s.2 += 1,
            ))
    }
    let env = Env {
        system_dark: true,
        scale: 1.0,
    };
    let mut rt = Runtime::new((true, 0, 0), view, (200.0, 120.0), env);
    rt.frame(0.0);
    let (x, y) = rt.find("av-edit").unwrap();
    let press = |rt: &mut Runtime<_>, x: f32, y: f32| {
        rt.pointer_move(x, y);
        rt.frame(0.1);
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(0.1);
    };
    press(&mut rt, x, y);
    // The pen badge belongs to the picture.
    press(&mut rt, x + 19.0, y + 19.0);
    assert_eq!((rt.state.1, rt.state.2), (2, 0));
    let (x, y) = rt.find("av-remove").unwrap();
    press(&mut rt, x, y);
    assert_eq!((rt.state.1, rt.state.2), (2, 1));

    rt.state.0 = false;
    rt.update(|_, _| {});
    rt.frame(0.1);
    assert!(rt.find("av-remove").is_none());
}

#[test]
fn a_loading_avatar_cannot_be_pressed() {
    fn view(_: &Vec<()>, _cx: &mut Cx<Vec<()>>) -> El {
        let kit = build_boxxy_kit("boxxy-dark", false, None, true);
        col()
            .px(20.0)
            .py(20.0)
            .child(EditableAvatar::new("av", "ME").loading(true).build(
                &kit,
                |s: &mut Vec<()>| s.push(()),
                |s: &mut Vec<()>| s.push(()),
            ))
    }
    let env = Env {
        system_dark: true,
        scale: 1.0,
    };
    let mut rt = Runtime::new(Vec::new(), view, (200.0, 120.0), env);
    rt.frame(0.0);
    let (x, y) = rt.find("av-loading").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.1);
    assert!(rt.state.is_empty());
}

#[test]
fn core_stories_are_registered_via_rune_register() {
    let names = registered_story_names();
    for expected in [
        "Core/TactileButton",
        "Core/PillCtaButton",
        "Core/LinkedStrip",
        "Core/BoxedList",
        "Core/BoxxySelect",
        "Core/BoxxyFilterDropdown",
        "Core/BoxedEntryAndPasswordRows",
        "Core/ColorSwatchPicker",
        "Core/ThemeMiniPreview",
        "Core/ColorDot",
        "Core/PortraitBanner",
        "Core/AutocompletePopover",
        "Core/EditableAvatar",
        "Core/AvatarCropDialog",
    ] {
        assert!(names.contains(&expected), "missing story {expected}");
    }
}

#[test]
fn boxed_list_border_layout_across_fractional_scales_empty_row_collapse_and_boxxy_switch() {
    use rune::Color;

    #[derive(Default)]
    struct State {
        empty_url: TextEdit,
        empty_pw: PasswordFieldState,
        sw_on: bool,
        sw_disabled: bool,
    }

    fn view(s: &State, _cx: &mut Cx<State>) -> El {
        let kit = build_boxxy_kit("boxxy-dark", false, None, true);
        col()
            .w(460.0)
            .padding(16.0)
            .gap(12.0)
            .child(
                BoxedList::new("boxed")
                    .row(
                        BoxedEntryRow::new(
                            "empty-entry",
                            "Base URL (default: http://localhost:8080/v1)",
                            &s.empty_url,
                            |st: &mut State| &mut st.empty_url,
                        )
                        .placeholder("http://localhost:8080/v1")
                        .build(&kit),
                    )
                    .row(
                        BoxedPasswordRow::from_state(
                            "empty-pw",
                            "Tavily API Key",
                            &s.empty_pw,
                            |st: &mut State| &mut st.empty_pw,
                        )
                        .placeholder("tvly-…")
                        .build(&kit),
                    )
                    .row(
                        BoxedRow::new("sw-row", "Use Native Model Search")
                            .activatable(true)
                            .trailing(
                                BoxxySwitch::new("sw-active", s.sw_on)
                                    .a11y_label("Use Native Model Search")
                                    .build_with_toggle(&kit, |st: &mut State| {
                                        st.sw_on = !st.sw_on;
                                    }),
                            )
                            .build(&kit),
                    )
                    .build(&kit),
            )
            .child(
                BoxxySwitch::new("sw-disabled", s.sw_disabled)
                    .disabled(true)
                    .build_with_toggle(&kit, |st: &mut State| {
                        st.sw_disabled = !st.sw_disabled;
                    }),
            )
    }

    // 1. Verify `.border_layout()` insets `boxed-inner` inside `boxed` across 1.0x, 1.25x, 1.5x, 2.0x
    for scale in [1.0_f32, 1.25, 1.5, 2.0] {
        let mut rt = Runtime::new(
            State::default(),
            view,
            (520.0, 360.0),
            Env::new(true, scale),
        );
        rt.frame(0.0);
        let els = rt.elements();
        let outer = els
            .iter()
            .find(|e| e.key.as_deref() == Some("boxed"))
            .expect("BoxedList outer mounted");
        let inner = els
            .iter()
            .find(|e| e.key.as_deref() == Some("boxed-inner"))
            .expect("BoxedList inner clip container mounted");
        // Chromium / Rune device-pixel border snapping floors fractional device pixels (`2.0 * 1.25 = 2.5 -> 2 px = 1.6 pt`)
        let expected_bw = (2.0 * scale).floor().max(1.0) / scale;
        assert!(
            (inner.rect[0] - (outer.rect[0] + expected_bw)).abs() < 0.05,
            "scale {scale}: left border inset mismatch (outer={:?}, inner={:?})",
            outer.rect,
            inner.rect
        );
        assert!(
            (inner.rect[1] - (outer.rect[1] + expected_bw)).abs() < 0.05,
            "scale {scale}: top border inset mismatch (outer={:?}, inner={:?})",
            outer.rect,
            inner.rect
        );
        assert!(
            (inner.rect[2] - (outer.rect[2] - 2.0 * expected_bw)).abs() < 0.05,
            "scale {scale}: horizontal border inset mismatch (outer={:?}, inner={:?})",
            outer.rect,
            inner.rect
        );
        assert!(
            (inner.rect[3] - (outer.rect[3] - 2.0 * expected_bw)).abs() < 0.05,
            "scale {scale}: vertical border inset mismatch (outer={:?}, inner={:?})",
            outer.rect,
            inner.rect
        );

        let entry_row = els
            .iter()
            .find(|e| e.key.as_deref() == Some("empty-entry"))
            .expect("empty-entry row");
        let pw_row = els
            .iter()
            .find(|e| e.key.as_deref() == Some("empty-pw"))
            .expect("empty-pw row");
        let sw_row = els
            .iter()
            .find(|e| e.key.as_deref() == Some("sw-row"))
            .expect("sw-row");
        assert_eq!(entry_row.fill, Color::TRANSPARENT);
        assert_eq!(pw_row.fill, Color::TRANSPARENT);
        assert_eq!(sw_row.fill, Color::TRANSPARENT);
    }

    // 2. Empty-unfocused `AdwEntryRow` / `AdwPasswordEntryRow` focuses on direct row body click
    let mut rt = Runtime::new(State::default(), view, (520.0, 360.0), Env::new(true, 1.0));
    rt.frame(0.0);
    assert!(!rt.state.empty_pw.edit.focused);
    let pw_rect = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("empty-pw"))
        .expect("empty-pw")
        .rect;
    // Click left/center of the empty password row (well away from trailing `✎` / `👁` buttons)
    rt.pointer_down(pw_rect[0] + 60.0, pw_rect[1] + pw_rect[3] * 0.5);
    rt.pointer_up(pw_rect[0] + 60.0, pw_rect[1] + pw_rect[3] * 0.5);
    rt.frame(1.0 / 60.0);
    assert!(
        rt.state.empty_pw.edit.focused,
        "clicking anywhere on an empty-unfocused BoxedPasswordRow must focus its TextInput"
    );
    // Blur focused TextInput caret with Escape so no caret blink timer remains active
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.empty_pw.edit.focused);

    // 3. `BoxxySwitch` toggles when enabled and ignores clicks when disabled
    assert!(!rt.state.sw_on);
    let (swx, swy) = rt.find("sw-active").expect("sw-active mounted");
    rt.pointer_down(swx, swy);
    let knob_x = |rt: &Runtime<State>| {
        rt.elements()
            .iter()
            .find(|e| e.path.contains("sw-active/"))
            .expect("knob")
            .rect[0]
    };
    let off = knob_x(&rt);
    rt.pointer_up(swx, swy);
    rt.frame(0.001);
    rt.frame(0.05);
    assert!(rt.state.sw_on);
    let halfway = knob_x(&rt);
    rt.frame(0.5);
    let on = knob_x(&rt);
    assert!(
        off < halfway && halfway < on,
        "the knob slides: {off} {halfway} {on}"
    );

    let (dwx, dwy) = rt.find("sw-disabled").expect("sw-disabled mounted");
    rt.pointer_down(dwx, dwy);
    rt.pointer_up(dwx, dwy);
    for _ in 0..25 {
        rt.frame(1.0 / 60.0);
    }
    assert!(
        !rt.state.sw_disabled,
        "disabled BoxxySwitch must not toggle"
    );
    assert!(
        !rt.animating(),
        "BoxxySwitch and BoxedList must rest at 0 Hz"
    );
}

#[test]
fn portrait_cache_loads_from_a_thread_without_a_tokio_context() {
    let dir = tempfile::tempdir().expect("tempdir");
    let path = dir.path().join("AVATAR.png");
    let png_bytes = boxxy_gpa::png_asset("dev.boxxy.BoxxyTerminal").expect("bundled app png");
    std::fs::write(&path, png_bytes).expect("write png");
    let cache = crate::PortraitImageCache::new();
    let (tx, rx) = std::sync::mpsc::channel();

    // Rune press handlers run on the UI thread, which never enters a Tokio runtime.
    cache.request_load(path.clone(), move || {
        let _ = tx.send(());
    });

    rx.recv_timeout(std::time::Duration::from_secs(10))
        .expect("avatar decode reports ready");
    assert!(cache.get_cached(&path).is_some());
}

#[test]
fn header_buttons_have_no_fill_at_rest_in_the_soft_style() {
    type State = (Kit, bool);
    fn view((kit, selected): &State, _: &mut Cx<State>) -> El {
        let button = TactileButton::header_icon("btn", "boxxy-plus-symbolic", "Add")
            .in_header(boxxy_tokens(kit).headerbar_fg)
            .selected(*selected)
            .build(kit);
        col().child(button)
    }
    fn fill(style: ThemeStyle, selected: bool) -> (Color, BoxxyTokens) {
        let kit = build_boxxy_kit_styled("boxxy-dark", false, None, Some(style), true);
        let tok = boxxy_tokens(&kit).into_owned();
        let env = Env::new(true, 1.0);
        let mut rt = Runtime::new((kit, selected), view, (200.0, 100.0), env);
        rt.frame(0.0);
        let all = rt.elements();
        let button = all.iter().find(|e| e.key.as_deref() == Some("btn"));
        (button.unwrap().fill, tok)
    }
    let (soft, _) = fill(ThemeStyle::Soft, false);
    assert_eq!(soft.a, 0.0);
    let (selected, tok) = fill(ThemeStyle::Soft, true);
    assert_eq!(selected, tok.accent);
    let (tactile, tok) = fill(ThemeStyle::Tactile, false);
    assert_eq!(tactile, tok.card_bg);
}
