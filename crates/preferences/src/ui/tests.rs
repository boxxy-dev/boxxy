use super::*;
use boxxy_settings::{InterfaceStyle, ProjectPermissions};
use boxxy_themes::app_theme::{AppThemeColors, AppThemeDefinition, builtin_app_themes};
use boxxy_themes::build_boxxy_kit;
use rune::{Env, Key, KeyEvent, Mods, Runtime, el};

fn synthetic_light_community_theme() -> AppThemeDefinition {
    let base = builtin_app_themes().remove(1);
    AppThemeDefinition {
        id: "cotton-candy".to_string(),
        uuid: Some("a1b4c720-8e3f-4d19-9c2a-5f6e7d8c9b05".to_string()),
        name: "Cotton Candy".to_string(),
        author: "nukeop".to_string(),
        authors: vec!["nukeop".to_string()],
        description: "Soft pastels in baby pink and sky blue.".to_string(),
        is_dark: false,
        style: boxxy_themes::ThemeStyle::Tactile,
        is_builtin: false,
        is_v2_package: true,
        schema_version: 2,
        version: Some("1.2.0".to_string()),
        license: Some("MIT".to_string()),
        homepage: Some("https://example.com/cotton-candy".to_string()),
        recommended_palette: Some("Catppuccin Latte".to_string()),
        partner_theme: None,
        tags: vec!["pastel".to_string(), "light".to_string()],
        colors: AppThemeColors {
            accent: "#ff7eb6".to_string(),
            ..base.colors
        },
        status: boxxy_themes::app_theme::ThemeStatusColors::default(),
    }
}

#[test]
fn settings_know_every_bundled_shader() {
    let bundled: Vec<&str> = boxxy_shaders::BUNDLED_SHADERS
        .iter()
        .map(|s| s.id)
        .collect();
    assert_eq!(boxxy_settings::BUNDLED_SHADER_IDS, bundled);

    let gone = format!(
        r#"{{ "cursor_shader": "{}gone" }}"#,
        boxxy_shaders::BUNDLED_PREFIX
    );
    let settings = Settings::from_json_migrated(&gone).unwrap();
    assert_eq!(settings.cursor_shader, None);
}

#[test]
fn preferences_host_is_lazy_and_walks_all_13_categories_with_zero_gtk_themes() {
    let mut host = PreferencesDialogHost::new();
    assert!(!host.is_open());

    host.open(Settings::default(), None, Vec::new());
    assert!(host.is_open());

    let env = Env {
        system_dark: true,
        scale: 1.0,
    };
    let mut rt = Runtime::new(
        host,
        |h: &PreferencesDialogHost, cx| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, cx.system_dark());
            preferences_dialog_view_with_lens(
                h,
                &kit,
                |st: &mut PreferencesDialogHost| st,
                |st: &mut PreferencesDialogHost, act| {
                    let _ = st.apply_action(act);
                },
            )
            .unwrap_or_else(el)
        },
        (1000.0, 700.0),
        env,
    );
    rt.frame(0.0);

    // Pinned Boxxy Store CTA present
    assert!(rt.find("pref-boxxy-store-cta").is_some());

    // Walk all 13 categories via sidebar clicks and verify each page mounts cleanly
    for cat in PreferencesCategory::ALL {
        let key = format!("pref-cat-{}", cat.page_name());
        let (x, y) = rt
            .find(&key)
            .unwrap_or_else(|| panic!("missing sidebar category {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);

        assert_eq!(
            rt.state.inner.as_deref().map(|s| s.active_category),
            Some(cat)
        );
        assert!(rt.find(&format!("pref-page-{}", cat.page_name())).is_some());

        if cat == PreferencesCategory::Themes {
            // Confirm Boxxy official themes exist and zero GTK/Adwaita theme buttons exist
            assert!(rt.find("pref-theme-boxxy-dark").is_some());
            assert!(rt.find("pref-theme-boxxy-light").is_some());
            assert!(rt.find("pref-follow-system-scheme").is_some());
            assert!(rt.find("pref-accent-custom-picker-swatch").is_some());
            assert!(rt.find("pref-themes-terminal-colors-link").is_some());
            assert!(rt.find("pref-community-themes-empty").is_some());
            assert!(rt.find("pref-theme-default-gtk").is_none());
            assert!(rt.find("pref-theme-adwaita").is_none());
        }
    }

    // Real-time global search filtering
    let _ = rt
        .state
        .apply_action(PreferencesAction::SearchChanged("vibe".to_string()));
    let matches = rt
        .state
        .inner
        .as_deref()
        .expect("open")
        .matching_categories();
    assert_eq!(matches, [PreferencesCategory::Toolbox]);

    // Close drops Box<PreferencesUiState>
    let _ = rt.state.apply_action(PreferencesAction::Close);
    assert!(!rt.state.is_open());
}

#[test]
fn terminal_page_parity_controls_respond_to_pointer_interactions() {
    let mut host = PreferencesDialogHost::new();
    host.open(Settings::default(), Some("appearance"), Vec::new());

    let env = Env {
        system_dark: true,
        scale: 1.0,
    };
    let mut rt = Runtime::new(
        host,
        |h: &PreferencesDialogHost, cx| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, cx.system_dark());
            preferences_dialog_view_with_lens(
                h,
                &kit,
                |st: &mut PreferencesDialogHost| st,
                |st: &mut PreferencesDialogHost, act| {
                    let _ = st.apply_action(act);
                },
            )
            .unwrap_or_else(el)
        },
        (1100.0, 960.0),
        env,
    );
    rt.frame(0.0);

    // Core Terminal page parity controls exist
    assert!(rt.find("pref-font-btn").is_some());
    assert!(rt.find("pref-bg-image-browse").is_some());
    assert!(rt.find("pref-terminal-colors-row").is_some());
    assert!(rt.find("pref-opacity-thumb").is_some());
    assert!(rt.find("pref-frosted-glass").is_some());
    assert!(rt.find("pref-colored-tabs").is_some());
    assert!(rt.find("pref-padding-inc").is_some());

    // Toggle Frosted Glass via pill switch click
    let before_glass = rt.state.inner.as_deref().unwrap().settings.frosted_glass;
    let (x, y) = rt.find("pref-frosted-glass").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    assert_eq!(
        rt.state.inner.as_deref().unwrap().settings.frosted_glass,
        !before_glass
    );

    // Step Padding via spin '+' button click
    let before_pad = rt.state.inner.as_deref().unwrap().settings.padding;
    let (px, py) = rt.find("pref-padding-inc").unwrap();
    rt.pointer_down(px, py);
    rt.pointer_up(px, py);
    rt.frame(1.0 / 60.0);
    assert_eq!(
        rt.state.inner.as_deref().unwrap().settings.padding,
        before_pad + 2
    );

    // A quick palette applies right away; the color scheme row asks for the sidebar.
    let (tx, ty) = rt.find("pref-pal-Dracula").unwrap();
    rt.pointer_down(tx, ty);
    rt.pointer_up(tx, ty);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.inner.as_deref().unwrap().settings.theme, "Dracula");
    let (tx, ty) = rt.find("pref-terminal-colors-row").unwrap();
    rt.pointer_down(tx, ty);
    rt.pointer_up(tx, ty);
    rt.frame(1.0 / 60.0);
    assert_eq!(
        rt.state.inner.as_deref().unwrap().last_host_signal,
        Some(PreferencesHostSignal::OpenTerminalColors)
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn themes_page_official_accent_community_removal_and_terminal_link_interactions() {
    let mut host = PreferencesDialogHost::new();
    let mut settings = Settings::default();
    settings.follow_system_scheme = false;
    settings.app_theme_id = "boxxy-dark".to_string();
    host.open(
        settings,
        Some("themes"),
        vec![synthetic_light_community_theme()],
    );

    let mut rt = Runtime::new(
        host,
        |h: &PreferencesDialogHost, cx| {
            let st = h.inner.as_deref();
            let theme_id = st.map_or("boxxy-dark", |s| s.settings.app_theme_id.as_str());
            let follow = st.is_some_and(|s| s.settings.follow_system_scheme);
            let accent = st.and_then(|s| s.settings.custom_accent_color.as_deref());
            let kit = build_boxxy_kit(theme_id, follow, accent, cx.system_dark());
            preferences_dialog_view_with_lens(
                h,
                &kit,
                |st: &mut PreferencesDialogHost| st,
                |st: &mut PreferencesDialogHost, act| {
                    let _ = st.apply_action(act);
                },
            )
            .unwrap_or_else(el)
        },
        (1150.0, 960.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // 1. Official & Community rows carry all 4 signature preview dots (`[window_bg, accent, secondary, highlight]`)
    assert!(rt.find("pref-theme-boxxy-dark-dot-bg").is_some());
    assert!(rt.find("pref-theme-boxxy-dark-dot-acc").is_some());
    assert!(rt.find("pref-theme-boxxy-dark-dot-sec").is_some());
    assert!(rt.find("pref-theme-boxxy-dark-dot-hi").is_some());
    assert!(
        rt.find("pref-community-theme-cotton-candy-dot-bg")
            .is_some()
    );

    // 2. Custom Accent Color picker popover + Default reset button
    let (cx, cy) = rt
        .find("pref-accent-custom-picker-swatch")
        .expect("custom color swatch trigger");
    rt.pointer_down(cx, cy);
    rt.pointer_up(cx, cy);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.controls.accent_picker.open);

    // Pick Bubblegum Pink (#ff7eb6, index 4 in ACCENT_PRESETS) inside open ColorPicker
    let (swx, swy) = rt.find("swatch4").expect("ACCENT_PRESETS swatch4");
    rt.pointer_down(swx, swy);
    rt.frame(1.0 / 60.0);
    rt.pointer_up(swx, swy);
    rt.frame(1.0 / 60.0);
    assert_eq!(
        rt.state
            .inner
            .as_deref()
            .unwrap()
            .settings
            .custom_accent_color
            .as_deref(),
        Some("#ff7eb6")
    );

    // Dismiss picker with Escape, then reset back to theme default via `Default` button
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.controls.accent_picker.open);

    let (rx, ry) = rt.find("pref-accent-reset").expect("Default reset button");
    rt.pointer_down(rx, ry);
    rt.pointer_up(rx, ry);
    rt.frame(1.0 / 60.0);
    assert!(
        rt.state
            .inner
            .as_deref()
            .unwrap()
            .settings
            .custom_accent_color
            .is_none()
    );

    // 3. Select light Community Theme (`cotton-candy`), then delete it via `🗑` confirmation modal
    // and verify automatic fallback to `boxxy-light` (matching `was_dark == false`).
    let (tx, ty) = rt
        .find("pref-community-theme-cotton-candy")
        .expect("cotton-candy row");
    rt.pointer_down(tx, ty);
    rt.pointer_up(tx, ty);
    rt.frame(1.0 / 60.0);
    assert_eq!(
        rt.state.inner.as_deref().unwrap().settings.app_theme_id,
        "cotton-candy"
    );

    let (dx, dy) = rt
        .find("pref-remove-community-theme-cotton-candy")
        .expect("cotton-candy trash button");
    rt.pointer_down(dx, dy);
    rt.pointer_up(dx, dy);
    rt.frame(1.0 / 60.0);
    assert!(rt.find("pref-confirm-remove-theme-modal").is_some());

    let (okx, oky) = rt
        .find("pref-confirm-remove-theme-confirm")
        .expect("confirm Remove CTA");
    rt.pointer_down(okx, oky);
    rt.pointer_up(okx, oky);
    rt.frame(1.0 / 60.0);

    let ui = rt.state.inner.as_deref().unwrap();
    assert!(ui.community_themes.is_empty());
    assert_eq!(
        ui.settings.app_theme_id, "boxxy-light",
        "removing active light community theme must fall back to Boxxy Light"
    );
    assert_eq!(
        ui.last_host_signal,
        Some(PreferencesHostSignal::RemoveCommunityTheme {
            slug: "cotton-candy".to_string()
        })
    );
    assert!(
        rt.find("pref-community-themes-empty").is_some(),
        "empty state row appears once last community theme is removed"
    );

    // 4. The terminal's color scheme is picked on the Terminal page
    let (lx, ly) = rt
        .find("pref-themes-terminal-colors-link")
        .expect("terminal colors link");
    rt.pointer_down(lx, ly);
    rt.pointer_up(lx, ly);
    rt.frame(1.0 / 60.0);
    assert_eq!(
        rt.state.inner.as_deref().unwrap().active_category,
        PreferencesCategory::Terminal
    );
    assert!(rt.find("pref-terminal-colors-row").is_some());
}

#[test]
fn apis_page_boxed_password_and_entry_rows_preserve_models_on_edit_and_revert_overrides_on_remove()
{
    let mut settings = Settings::default();
    settings
        .api_keys
        .insert("OpenAI".to_string(), "sk-openai-initial".to_string());
    settings
        .api_keys
        .insert("Anthropic".to_string(), "sk-ant-initial".to_string());
    settings
        .api_keys
        .insert("Tavily".to_string(), "tvly-initial".to_string());
    let providers = boxxy_models::get_providers();
    let openai_mp = providers
        .iter()
        .find(|p| p.name() == "OpenAI")
        .unwrap()
        .create_model_provider(0, None, None);
    let anthropic_mp = providers
        .iter()
        .find(|p| p.name() == "Anthropic")
        .unwrap()
        .create_model_provider(0, None, None);

    settings.claw_model = Some(openai_mp);
    settings
        .character_models
        .insert("levi-kujo".to_string(), anthropic_mp);

    let mut host = PreferencesDialogHost::new();
    host.open(settings, Some("apis"), Vec::new());

    let mut rt = Runtime::new(
        host,
        |h: &PreferencesDialogHost, cx| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, cx.system_dark());
            preferences_dialog_view_with_lens(
                h,
                &kit,
                |st: &mut PreferencesDialogHost| st,
                |st: &mut PreferencesDialogHost, act| {
                    let _ = st.apply_action(act);
                },
            )
            .unwrap_or_else(el)
        },
        (1150.0, 980.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // Verify BoxedPasswordRow & BoxedEntryRow controls are mounted
    assert!(rt.find("pref-api-key-openai").is_some());
    assert!(rt.find("pref-api-key-anthropic").is_some());
    assert!(rt.find("pref-tavily-api-key").is_some());
    assert!(rt.find("pref-ollama-base-url").is_some());
    assert!(rt.find("pref-llamacpp-base-url").is_some());

    // 1. Toggle OpenAI API key reveal eye `👁`
    assert!(!rt.state.controls.api_key_fields["OpenAI"].revealed);
    let (rx, ry) = rt
        .find("pref-api-key-openai-reveal")
        .expect("OpenAI reveal eye button");
    rt.pointer_down(rx, ry);
    rt.pointer_up(rx, ry);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.controls.api_key_fields["OpenAI"].revealed);

    // 2. Editing Anthropic key (even temporarily clearing it!) MUST preserve character_models override
    let _ = rt.state.apply_action(PreferencesAction::SetApiKey {
        provider: "Anthropic".to_string(),
        value: String::new(),
    });
    assert!(
        rt.state
            .inner
            .as_deref()
            .unwrap()
            .settings
            .character_models
            .contains_key("levi-kujo"),
        "clearing key during edit must NOT wipe character model override"
    );

    // 3. Clicking Trash `🗑` on Anthropic row removes key AND reverts broken character override
    let (dx, dy) = rt
        .find("pref-api-key-anthropic-delete")
        .expect("Anthropic trash delete button");
    rt.pointer_down(dx, dy);
    rt.pointer_up(dx, dy);
    rt.frame(1.0 / 60.0);
    let after_del = &rt.state.inner.as_deref().unwrap().settings;
    assert!(!after_del.api_keys.contains_key("Anthropic"));
    assert!(
        !after_del.character_models.contains_key("levi-kujo"),
        "removing provider must revert broken character overrides to default"
    );
    assert!(
        after_del.claw_model.is_some(),
        "default OpenAI model stays intact"
    );

    // 4. Click Edit pencil `✎` on Ollama Base URL `BoxedEntryRow` and append port digit
    let (ex, ey) = rt
        .find("pref-ollama-base-url-edit")
        .expect("Ollama Base URL edit button");
    rt.pointer_down(ex, ey);
    rt.pointer_up(ex, ey);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.controls.ollama_url_edit.focused);
}

#[test]
fn pref_page_apis_scrolls_vertically_and_drives_auto_hiding_overlay_scrollbar_at_zero_hz_rest() {
    let settings = Settings::default();
    let mut host = PreferencesDialogHost::new();
    host.open(settings, Some("apis"), Vec::new());

    let dark_kit = build_boxxy_kit("boxxy-dark", false, None, true);
    let dark_tok = boxxy_themes::boxxy_tokens(&dark_kit).into_owned();

    let mut rt = Runtime::new(
        host,
        |h: &PreferencesDialogHost, cx| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, cx.system_dark());
            preferences_dialog_view_with_lens(
                h,
                &kit,
                |st: &mut PreferencesDialogHost| st,
                |st: &mut PreferencesDialogHost, act| {
                    let _ = st.apply_action(act);
                },
            )
            .unwrap_or_else(el)
        },
        (920.0, 420.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    // The page reports where it is scrolled to after its first frame.
    rt.frame(0.016);

    // 1. `col().scroll(...)` gives `pref-page-apis` genuine vertical overflow (`max_scroll > 0`)
    let (_, max_y) = rt
        .scroll_max_f64("pref-page-apis")
        .expect("pref-page-apis scroll viewport mounted");
    assert!(
        max_y > 100.0,
        "pref-page-apis must overflow vertically inside a 420pt viewport (got max_y={max_y})"
    );

    // Find the content pane's right-side overlay scrollbar (`x > 300`, distinct from sidebar's at `x < 250`)
    let find_page_sb_and_thumb = |els: &[rune::ElementInfo]| {
        let sb = els
            .iter()
            .find(|e| e.key.as_deref() == Some("scroll-bar") && e.rect[0] > 300.0)
            .expect("pref-page-apis overlay scroll-bar mounted");
        let thumb = els
            .iter()
            .find(|e| e.key.as_deref() == Some("thumb") && e.rect[0] > 300.0)
            .expect("pref-page-apis overlay thumb mounted");
        (sb.clone(), thumb.clone())
    };

    // 2. Invisible (`opacity == 0.0`) and 0 Hz idle at rest
    let (sb_rest, _) = find_page_sb_and_thumb(&rt.elements());
    assert_eq!(
        sb_rest.opacity, 0.0,
        "overlay scrollbar must rest at opacity 0.0"
    );
    assert!(
        !rt.animating() && !rt.frame(0.016),
        "Preferences dialog must stay 0 Hz idle at rest"
    );

    // 3. Wheel scroll over content pane scrolls `pref-page-apis` and reveals 6 pt rest thumb
    rt.wheel(600.0, 220.0, -140.0);
    for _ in 0..20 {
        rt.frame(0.016);
    }
    let (_, off_y) = rt.scroll_offset_f64("pref-page-apis").unwrap();
    assert!(
        off_y > 50.0,
        "wheel gesture must advance pref-page-apis scroll offset"
    );

    let (sb_scroll, thumb_scroll) = find_page_sb_and_thumb(&rt.elements());
    assert!(
        sb_scroll.opacity > 0.95,
        "scrolling must pulse overlay scrollbar visible (got {})",
        sb_scroll.opacity
    );
    assert!(
        (thumb_scroll.rect[2] - 6.0).abs() < 0.25,
        "scrolling thumb width must be 6 pt (got {})",
        thumb_scroll.rect[2]
    );
    assert_eq!(thumb_scroll.fill, dark_tok.scrollbar_thumb_rest);

    // 4. Pointer hover over thumb widens to 12 pt `tok.accent` with `window_bg @ 78%` trough
    let tx = thumb_scroll.rect[0] + thumb_scroll.rect[2] * 0.5;
    let ty = thumb_scroll.rect[1] + thumb_scroll.rect[3] * 0.5;
    rt.pointer_move(tx, ty);
    for _ in 0..25 {
        rt.frame(0.016);
    }
    let (sb_hover, thumb_hover) = find_page_sb_and_thumb(&rt.elements());
    assert!(
        (thumb_hover.rect[2] - 12.0).abs() < 0.25,
        "hovered thumb must widen to 12 pt (got {})",
        thumb_hover.rect[2]
    );
    assert_eq!(thumb_hover.fill, dark_tok.accent);
    assert_eq!(sb_hover.fill, dark_tok.window_bg.alpha(0.78));

    // 5. Move pointer away and advance past 750 ms hold + fade tail -> settles to 0.0 at 0 Hz
    rt.pointer_move(360.0, 200.0);
    for _ in 0..90 {
        rt.frame(0.02);
    }
    let (sb_settled, _) = find_page_sb_and_thumb(&rt.elements());
    assert_eq!(
        sb_settled.opacity, 0.0,
        "overlay scrollbar must fade back to 0.0"
    );
    assert!(
        !rt.animating(),
        "settled Preferences dialog must return to 0 Hz idle"
    );
}

#[test]
fn apis_page_boxed_borders_custom_endpoint_subpage_and_models_status_host_signal() {
    for scale in [1.0_f32, 1.25, 1.5, 2.0] {
        let mut host = PreferencesDialogHost::new();
        host.open(Settings::default(), Some("apis"), Vec::new());

        let mut rt = Runtime::new(
            host,
            |h: &PreferencesDialogHost, cx| {
                let kit = build_boxxy_kit("boxxy-dark", false, None, cx.system_dark());
                preferences_dialog_view_with_lens(
                    h,
                    &kit,
                    |st: &mut PreferencesDialogHost| st,
                    |st: &mut PreferencesDialogHost, act| {
                        let _ = st.apply_action(act);
                    },
                )
                .unwrap_or_else(el)
            },
            (1100.0, 1050.0),
            Env::new(true, scale),
        );
        rt.frame(0.0);

        // Verify top `Add AI Provider` card and `Enable Web search` BoxedList reserve 2.0 pt border_layout
        let els = rt.elements();
        let expected_bw = (2.0 * scale).floor().max(1.0) / scale;
        for key in ["pref-group-add-provider", "pref-boxed-enable-web-search"] {
            let outer = els
                .iter()
                .find(|e| e.key.as_deref() == Some(key))
                .unwrap_or_else(|| panic!("missing outer BoxedList {key}"));
            let inner_key = format!("{key}-inner");
            let inner = els
                .iter()
                .find(|e| e.key.as_deref() == Some(inner_key.as_str()))
                .unwrap_or_else(|| panic!("missing inner clip {inner_key}"));
            assert!(
                (inner.rect[0] - (outer.rect[0] + expected_bw)).abs() < 0.05
                    && (inner.rect[1] - (outer.rect[1] + expected_bw)).abs() < 0.05,
                "scale {scale}: {key} border_layout inset mismatch"
            );
        }
    }

    // Verify `Add Endpoint…` subpage and `Models Status` -> `PreferencesHostSignal::OpenModelSelection`
    let mut host = PreferencesDialogHost::new();
    host.open(Settings::default(), Some("apis"), Vec::new());
    let mut rt = Runtime::new(
        host,
        |h: &PreferencesDialogHost, cx| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, cx.system_dark());
            preferences_dialog_view_with_lens(
                h,
                &kit,
                |st: &mut PreferencesDialogHost| st,
                |st: &mut PreferencesDialogHost, act| {
                    let _ = st.apply_action(act);
                },
            )
            .unwrap_or_else(el)
        },
        (1100.0, 1050.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // Click `Models Status` row -> emits `PreferencesHostSignal::OpenModelSelection`
    let (mx, my) = rt
        .find("pref-models-status-row")
        .expect("Models Status row mounted");
    rt.pointer_down(mx, my);
    rt.pointer_up(mx, my);
    rt.frame(1.0 / 60.0);
    assert_eq!(
        rt.state.inner.as_deref().unwrap().last_host_signal,
        Some(PreferencesHostSignal::OpenModelSelection)
    );

    // Click `Add Endpoint…` row -> opens `PreferencesSubpage::CustomEndpointEditor`
    let (epx, epy) = rt
        .find("pref-add-custom-endpoint-row")
        .expect("Add Endpoint… row mounted");
    rt.pointer_down(epx, epy);
    rt.pointer_up(epx, epy);
    rt.frame(1.0 / 60.0);
    assert_eq!(
        rt.state.inner.as_deref().unwrap().subpage,
        PreferencesSubpage::CustomEndpointEditor
    );
    assert!(rt.find("pref-new-endpoint-name").is_some());
    assert!(rt.find("pref-new-endpoint-url").is_some());
}

#[test]
fn terminal_settings_follow_gtk_ranges_steps_and_tint_coupling() {
    let mut st = PreferencesUiState::new(Settings::default(), Vec::new());
    st.settings.opacity = 1.0;
    st.settings.frosted_glass = false;
    st.settings.background_image_path = None;

    let _ = st.apply_action(PreferencesAction::ToggleFrostedGlass);
    assert_eq!(st.settings.opacity, 0.80);
    let _ = st.apply_action(PreferencesAction::ToggleFrostedGlass);
    assert_eq!(st.settings.opacity, 1.0);

    // A background image keeps the tint when Frosted Glass goes off, and clearing it resets it.
    st.settings.background_image_path = Some("bg.png".to_string());
    st.settings.frosted_glass = true;
    st.settings.opacity = 0.5;
    let _ = st.apply_action(PreferencesAction::ToggleFrostedGlass);
    assert_eq!(st.settings.opacity, 0.5);
    let _ = st.apply_action(PreferencesAction::ClearBackgroundImage);
    assert_eq!(st.settings.opacity, 1.0);

    for (action, low, high) in [
        (PreferencesAction::StepPadding as fn(i32) -> _, 0.0, 60.0),
        (PreferencesAction::StepLineSpacing, 1.0, 3.0),
        (PreferencesAction::StepColumnSpacing, 1.0, 3.0),
        (PreferencesAction::StepPreviewMaxWidth, 90.0, 600.0),
        (PreferencesAction::StepPreviewMaxHeight, 90.0, 600.0),
    ] {
        for (delta, expected) in [(-5000, low), (5000, high)] {
            let act: PreferencesAction = action(delta);
            let s = {
                let _ = st.apply_action(act.clone());
                &st.settings
            };
            let value = match act {
                PreferencesAction::StepPadding(_) => f64::from(s.padding),
                PreferencesAction::StepLineSpacing(_) => s.cell_height_scale,
                PreferencesAction::StepColumnSpacing(_) => s.cell_width_scale,
                PreferencesAction::StepPreviewMaxWidth(_) => f64::from(s.preview_max_width),
                _ => f64::from(s.preview_max_height),
            };
            assert_eq!(value, expected, "{act:?}");
        }
    }
}

#[test]
fn terminal_dropdowns_slider_and_cursor_color_change_settings() {
    let mut settings = Settings::default();
    settings.opacity = 1.0;
    settings.cursor_color_override = false;
    let mut host = PreferencesDialogHost::new();
    host.open(settings, Some("appearance"), Vec::new());
    let mut rt = Runtime::new(
        host,
        |h: &PreferencesDialogHost, cx| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, cx.system_dark());
            preferences_dialog_view_with_lens(
                h,
                &kit,
                |st: &mut PreferencesDialogHost| st,
                |st: &mut PreferencesDialogHost, act| {
                    let _ = st.apply_action(act);
                },
            )
            .unwrap_or_else(el)
        },
        (1100.0, 2400.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let settings =
        |rt: &Runtime<PreferencesDialogHost>| rt.state.inner.as_deref().unwrap().settings.clone();

    // Dragging the thumb moves the tint before the button is released.
    let (x, y) = rt.find("pref-opacity-thumb").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_move(x - 89.0, y);
    rt.frame(1.0 / 60.0);
    let dragged = settings(&rt).opacity;
    assert!((dragged - 0.55).abs() < 0.03, "{dragged}");
    rt.pointer_up(x - 89.0, y);
    rt.frame(1.0 / 60.0);
    assert_eq!(settings(&rt).opacity, dragged);

    // Opening the list changes nothing; choosing from the keyboard does.
    let before = settings(&rt).cursor_shape;
    let (x, y) = rt.find("pref-cursor-shape-trigger").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.controls.cursor_shape_select.is_open());
    assert_eq!(settings(&rt).cursor_shape, before);
    for key in [Key::Down, Key::Down, Key::Enter] {
        rt.key(KeyEvent {
            key,
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);
    }
    assert!(!rt.state.controls.cursor_shape_select.is_open());
    assert_ne!(settings(&rt).cursor_shape, before);

    // The color opens only while the custom color is on.
    for on in [false, true] {
        let (x, y) = rt.find("pref-cursor-color-picker-swatch").unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert_eq!(rt.state.controls.cursor_picker.open, on);
        if !on {
            rt.update(|s, _| {
                let _ = s.apply_action(PreferencesAction::ToggleCursorColorOverride);
            });
            rt.frame(1.0 / 60.0);
        }
    }
}

#[test]
fn font_chooser_filters_previews_and_applies_only_on_select() {
    let mut settings = Settings::default();
    settings.font_name = "Alpha Mono".to_string();
    settings.font_size = 14;
    let mut host = PreferencesDialogHost::new();
    host.open(settings, Some("appearance"), Vec::new());
    let mut rt = Runtime::new(
        host,
        |h: &PreferencesDialogHost, cx| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, cx.system_dark());
            preferences_dialog_view_with_lens(
                h,
                &kit,
                |st: &mut PreferencesDialogHost| st,
                |st: &mut PreferencesDialogHost, act| {
                    let _ = st.apply_action(act);
                },
            )
            .unwrap_or_else(el)
        },
        (1100.0, 800.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let font = |rt: &Runtime<PreferencesDialogHost>| {
        let s = &rt.state.inner.as_deref().unwrap().settings;
        (s.font_name.clone(), s.font_size)
    };
    let press = |rt: &mut Runtime<PreferencesDialogHost>, key: &str| {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
    };
    let open = |rt: &mut Runtime<PreferencesDialogHost>| {
        press(rt, "pref-font-btn");
        let families = [
            ("Alpha Mono", true),
            ("Beta Sans", false),
            ("Gamma Mono", true),
        ];
        rt.update(|s, _| {
            let state = s.inner.as_deref_mut().unwrap();
            assert_eq!(
                state.last_host_signal,
                Some(PreferencesHostSignal::LoadFonts)
            );
            let chooser = state.font_chooser.as_mut().unwrap();
            chooser.set_families(
                families
                    .map(|(name, monospace)| FontFamily {
                        name: name.into(),
                        monospace,
                    })
                    .to_vec(),
            );
        });
        rt.frame(1.0 / 60.0);
    };

    // Only monospaced families show until the filter goes off, and Cancel keeps the old font.
    open(&mut rt);
    click_card_edge(&mut rt, "pref-font-chooser");
    assert!(rt.find("pref-font-chooser").is_some());
    assert!(rt.find("pref-font-Gamma Mono").is_some());
    assert!(rt.find("pref-font-Beta Sans").is_none());
    press(&mut rt, "pref-font-monospace");
    press(&mut rt, "pref-font-Beta Sans");
    press(&mut rt, "pref-font-cancel");
    assert_eq!(font(&rt), ("Alpha Mono".to_string(), 14));
    assert!(rt.find("pref-font-chooser").is_none());

    // The search field has the keyboard; arrows and Enter work from there.
    open(&mut rt);
    for ch in ["g", "a", "m"] {
        rt.key(KeyEvent {
            key: Key::Text(ch.into()),
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.find("pref-font-Alpha Mono").is_none());
    press(&mut rt, "pref-font-size-inc");
    press(&mut rt, "pref-font-Gamma Mono");
    press(&mut rt, "pref-font-select");
    assert_eq!(font(&rt), ("Gamma Mono".to_string(), 15));

    open(&mut rt);
    for key in [Key::Up, Key::Enter] {
        rt.key(KeyEvent {
            key,
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);
    }
    assert_eq!(font(&rt), ("Alpha Mono".to_string(), 15));
}

#[test]
fn row_text_never_leaves_its_row_or_touches_a_control() {
    let settings = Settings {
        font_name: "An Extremely Long Font Family Name That Goes On And On Monospace".to_string(),
        background_image_path: Some(format!("/pictures/{}.png", "wallpaper".repeat(20))),
        project_permissions: vec![allowed(
            &format!("/projects/{}", "a-long-folder/".repeat(12)),
            &["cargo test", &format!("npm run {}", "long-name".repeat(20))],
        )],
        ..Settings::default()
    };
    let mut host = PreferencesDialogHost::new();
    host.open(settings, None, Vec::new());
    let characters = ["alpha", "a-character-with-a-rather-long-name"];
    host.inner.as_mut().unwrap().show_characters(
        &Arc::new(characters.map(super::characters_tests::character).to_vec()),
        &Arc::default(),
    );
    for width in [1000.0, 760.0, 640.0, 560.0] {
        let mut rt = Runtime::new(
            host.clone(),
            |h: &PreferencesDialogHost, cx| {
                let kit = build_boxxy_kit("boxxy-dark", false, None, cx.system_dark());
                preferences_dialog_view_with_lens(
                    h,
                    &kit,
                    |st: &mut PreferencesDialogHost| st,
                    |st: &mut PreferencesDialogHost, act| {
                        let _ = st.apply_action(act);
                    },
                )
                .unwrap_or_else(el)
            },
            (width, 700.0),
            Env::new(true, 1.0),
        );
        for (step, cat) in PreferencesCategory::ALL.into_iter().enumerate() {
            rt.update(|h, _| {
                let _ = h.apply_action(PreferencesAction::SelectCategory(cat));
            });
            rt.frame(step as f64);
            rt.frame(step as f64 + 0.5);
            let all = rt.elements();
            let texts: Vec<_> = all
                .iter()
                .filter(|e| {
                    !e.exiting
                        && !e.truncate
                        && !matches!(e.role, "textbox" | "searchbox")
                        && e.text_size.is_some()
                })
                .collect();
            for e in &texts {
                let [w, h] = e.text_size.unwrap();
                assert!(
                    e.rect[2] > 60.0_f32.min(w) - 1.0,
                    "{cat:?} at {width}: {:?} is squeezed to {}",
                    e.text,
                    e.rect[2]
                );
                assert!(
                    w <= e.rect[2] + 1.0 && h <= e.rect[3] + 1.0,
                    "{cat:?} at {width}: {:?} is {w}x{h} in {:?}",
                    e.text,
                    e.rect
                );
                for c in all.iter().filter(|c| {
                    !c.exiting
                        && matches!(c.role, "button" | "switch" | "slider")
                        && !e.path.starts_with(&c.path)
                        && c.scrolled == e.scrolled
                }) {
                    let dx = (e.rect[0] + w).min(c.rect[0] + c.rect[2]) - e.rect[0].max(c.rect[0]);
                    let dy = (e.rect[1] + h).min(c.rect[1] + c.rect[3]) - e.rect[1].max(c.rect[1]);
                    assert!(
                        dx <= 1.0 || dy <= 1.0,
                        "{cat:?} at {width}: {:?} overlaps {:?}",
                        e.text,
                        c.key
                    );
                }
            }
        }
    }
}

fn dialog(host: PreferencesDialogHost) -> Runtime<PreferencesDialogHost> {
    dialog_of_height(host, 700.0)
}

pub(super) fn dialog_of_height(
    host: PreferencesDialogHost,
    height: f32,
) -> Runtime<PreferencesDialogHost> {
    let mut rt = Runtime::new(
        host,
        |h: &PreferencesDialogHost, cx| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, cx.system_dark());
            preferences_dialog_view_with_lens(
                h,
                &kit,
                |st: &mut PreferencesDialogHost| st,
                |st: &mut PreferencesDialogHost, act| {
                    let _ = st.apply_action(act);
                },
            )
            .unwrap_or_else(el)
        },
        (1000.0, height),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt
}

pub(super) fn type_text(rt: &mut Runtime<PreferencesDialogHost>, typed: &str) {
    for ch in typed.chars() {
        rt.key(KeyEvent {
            key: Key::Text(ch.to_string()),
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);
    }
}

#[test]
fn typing_right_after_opening_searches_rows_like_gtk() {
    let mut host = PreferencesDialogHost::new();
    host.open(Settings::default(), None, Vec::new());
    let mut rt = dialog(host);

    type_text(&mut rt, "the");
    let state = rt.state.inner.as_deref().unwrap();
    assert_eq!(state.search_query, "the");
    assert_eq!(state.active_category, PreferencesCategory::Terminal);
    let hits = state.matching_categories();
    for hit in [
        PreferencesCategory::Terminal,
        PreferencesCategory::Themes,
        PreferencesCategory::Shaders,
        PreferencesCategory::Characters,
        PreferencesCategory::DesktopIntegrations,
        PreferencesCategory::Skills,
        PreferencesCategory::ClawUi,
        PreferencesCategory::Toolbox,
        PreferencesCategory::Shortcuts,
    ] {
        assert!(hits.contains(&hit), "{hit:?} is missing from {hits:?}");
    }

    // Only the rows that match are left, without groups that have none.
    assert!(rt.find("pref-preserve-cwd").is_some());
    assert!(rt.find("pref-opacity-thumb").is_some());
    assert!(rt.find("pref-padding-inc").is_none());
    assert!(rt.find("pref-cursor-blink").is_none());
    assert!(rt.find("pref-boxed-previews").is_none());

    let (x, y) = rt.find("pref-global-search-clear").unwrap();
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    assert!(rt.find("pref-padding-inc").is_some());
}

#[test]
fn search_finds_settings_by_any_words_people_use() {
    use PreferencesCategory as C;
    let mut host = PreferencesDialogHost::new();
    host.open(Settings::default(), None, Vec::new());
    let shaders = boxxy_shaders::discover_shader_catalog();
    host.inner.as_mut().unwrap().set_shaders(shaders);
    for (typed, first) in [
        ("cursor shape", C::Terminal),
        ("shape CURSOR", C::Terminal),
        ("transparency", C::Terminal),
        ("wallpaper", C::Terminal),
        ("chromeless", C::Terminal),
        ("accent", C::Themes),
        ("crt", C::Shaders),
        ("glitch", C::Shaders),
        ("copilot", C::Apis),
        ("anthropic", C::Apis),
        ("personas", C::Characters),
        ("nautilus", C::DesktopIntegrations),
        ("stdio", C::Mcp),
        ("euro", C::ClawUi),
        ("vibe", C::Toolbox),
        ("always allow", C::Toolbox),
        ("allowed commands", C::Toolbox),
        ("hotkey", C::Shortcuts),
        ("dreaming", C::Toolbox),
        ("privacy", C::About),
    ] {
        let _ = host.apply_action(PreferencesAction::SearchChanged(typed.to_string()));
        let state = host.inner.as_deref().unwrap();
        assert_eq!(state.matching_categories().first(), Some(&first), "{typed}");
    }
}

#[test]
fn every_category_the_sidebar_lists_has_something_to_show() {
    let mut host = PreferencesDialogHost::new();
    host.open(
        Settings::default(),
        None,
        vec![synthetic_light_community_theme()],
    );
    let mut rt = dialog(host);
    for typed in ["the", "a", "color", "shell", "api key", "cotton"] {
        rt.update(|h, _| {
            let _ = h.apply_action(PreferencesAction::SearchChanged(typed.to_string()));
        });
        let hits = rt
            .state
            .inner
            .as_deref()
            .unwrap()
            .matching_categories()
            .to_vec();
        assert!(!hits.is_empty(), "{typed}");
        for cat in hits {
            rt.update(|h, _| {
                let _ = h.apply_action(PreferencesAction::SelectCategory(cat));
            });
            rt.frame(1.0 / 60.0);
            assert!(rt.find("pref-search-empty").is_none(), "{typed}: {cat:?}");
        }
    }

    rt.update(|h, _| {
        let _ = h.apply_action(PreferencesAction::SearchChanged("zzz".to_string()));
    });
    rt.frame(1.0 / 60.0);
    assert!(rt.find("pref-search-empty").is_some());

    // A link to a page without a match ends the search.
    rt.update(|h, _| {
        let _ = h.apply_action(PreferencesAction::SelectCategory(
            PreferencesCategory::About,
        ));
    });
    rt.frame(1.0 / 60.0);
    assert!(rt.find("pref-about-news-web").is_some());
    assert_eq!(rt.state.controls.search_edit.text, "");
}

/// Opens a page in a window that is tall enough to show all of it.
fn page(category: PreferencesCategory) -> Runtime<PreferencesDialogHost> {
    let mut host = PreferencesDialogHost::new();
    host.open(Settings::default(), Some(category.page_name()), Vec::new());
    dialog_of_height(host, 2000.0)
}

pub(super) fn click(rt: &mut Runtime<PreferencesDialogHost>, key: &str, now: f64) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(now);
    rt.frame(now + 0.5);
}

fn state(rt: &Runtime<PreferencesDialogHost>) -> &PreferencesUiState {
    rt.state.inner.as_deref().unwrap()
}

#[test]
fn advanced_page_edits_the_shell_command_and_path_pattern() {
    let mut rt = page(PreferencesCategory::Advanced);
    let default_regex = Settings::default().custom_regex;

    click(&mut rt, "pref-login-shell", 2.0);
    click(&mut rt, "pref-pty-persistence", 3.0);
    click(&mut rt, "pref-use-custom-command", 4.0);
    click(&mut rt, "pref-custom-command-field", 5.0);
    type_text(&mut rt, "fish -P");
    let s = &state(&rt).settings;
    assert_ne!(s.login_shell, Settings::default().login_shell);
    assert_ne!(s.pty_persistence, Settings::default().pty_persistence);
    assert!(s.use_custom_command);
    assert_eq!(s.custom_command, "fish -P");

    // An unfinished pattern is not saved.
    click(&mut rt, "pref-custom-regex-field", 7.0);
    let saved = |rt: &Runtime<PreferencesDialogHost>| state(rt).settings.custom_regex.clone();
    let before = saved(&rt);
    rt.key(KeyEvent {
        key: Key::Text("a".to_string()),
        mods: Mods {
            ctrl: true,
            ..Mods::default()
        },
    });
    type_text(&mut rt, "(");
    assert!(state(&rt).custom_regex_invalid);
    assert_eq!(saved(&rt), before);
    type_text(&mut rt, "x)");
    assert!(!state(&rt).custom_regex_invalid);
    assert_eq!(saved(&rt), "(x)");

    click(&mut rt, "pref-reset-regex", 9.0);
    assert_eq!(saved(&rt), default_regex);
    assert_eq!(rt.state.controls.custom_regex_edit.text, default_regex);
}

/// Clicks the padding of a dialog's card, where no control is.
fn click_card_edge(rt: &mut Runtime<PreferencesDialogHost>, key: &str) {
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    let rect = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("missing {key}"))
        .rect;
    let (x, y) = (rect[0] + 7.0, rect[1] + rect[3] / 2.0);
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
}

#[test]
fn reset_everything_asks_first() {
    let mut rt = page(PreferencesCategory::Advanced);
    click(&mut rt, "pref-reset-everything", 2.0);
    assert!(state(&rt).confirm_reset_everything);
    click_card_edge(&mut rt, "pref-confirm-reset-everything-modal");
    assert!(state(&rt).confirm_reset_everything);
    click(&mut rt, "pref-confirm-reset-everything-cancel", 3.0);
    assert!(!state(&rt).confirm_reset_everything);
    assert_eq!(state(&rt).last_host_signal, None);

    click(&mut rt, "pref-reset-everything", 4.0);
    click(&mut rt, "pref-confirm-reset-everything-confirm", 5.0);
    assert_eq!(
        state(&rt).last_host_signal,
        Some(PreferencesHostSignal::ResetEverything)
    );
}

#[test]
fn integration_rows_run_one_job_at_a_time() {
    let mut rt = page(PreferencesCategory::DesktopIntegrations);
    click(&mut rt, "pref-install-gnome-mcp", 2.0);
    let install = PreferencesHostSignal::RunIntegration {
        integration: Integration::GnomeMcp,
        job: IntegrationJob::Install(None),
    };
    assert_eq!(state(&rt).last_host_signal, Some(install));
    assert!(state(&rt).integration(Integration::GnomeMcp).is_busy());
    assert!(
        !state(&rt)
            .integration(Integration::GnomeCompanion)
            .is_busy()
    );

    rt.update(|h, _| h.inner.as_deref_mut().unwrap().last_host_signal = None);
    click(&mut rt, "pref-install-gnome-mcp", 3.0);
    assert_eq!(state(&rt).last_host_signal, None);

    click(&mut rt, "pref-nautilus-ext", 4.0);
    assert_eq!(
        state(&rt).last_host_signal,
        Some(PreferencesHostSignal::SyncNautilusExtension(false))
    );
}

#[test]
fn toolbox_page_adds_trusted_folders_and_asks_before_commands_by_default() {
    let mut rt = page(PreferencesCategory::Toolbox);
    let dirs = |rt: &Runtime<PreferencesDialogHost>| state(rt).settings.vibe_trusted_dirs.clone();
    let enter = |rt: &mut Runtime<PreferencesDialogHost>| {
        rt.key(KeyEvent {
            key: Key::Enter,
            mods: Mods::default(),
        });
        rt.frame(4.0);
    };
    click(&mut rt, "pref-vibe-dir-field", 2.0);

    type_text(&mut rt, "/etc");
    enter(&mut rt);
    assert!(state(&rt).vibe_dir_error.is_some());
    assert!(dirs(&rt).is_empty());
    assert_eq!(rt.state.controls.vibe_dir_edit.text, "/etc");

    type_text(&mut rt, "x");
    assert_eq!(state(&rt).vibe_dir_error, None);
    click(&mut rt, "pref-vibe-add", 5.0);
    assert_eq!(dirs(&rt), ["/etcx"]);
    assert_eq!(rt.state.controls.vibe_dir_edit.text, "");
    assert!(rt.find("pref-vibe-add").is_none());

    click(&mut rt, "pref-vibe-browse", 6.0);
    assert_eq!(
        state(&rt).last_host_signal,
        Some(PreferencesHostSignal::BrowseVibeFolder)
    );
    click(&mut rt, "pref-vibe-rem-0", 7.0);
    assert!(dirs(&rt).is_empty());

    assert!(state(&rt).settings.ask_before_shell);
    click(&mut rt, "pref-ask-before-shell", 8.0);
    assert!(!state(&rt).settings.ask_before_shell);

    assert!(state(&rt).settings.use_project_instructions);
    click(&mut rt, "pref-project-instructions", 9.0);
    assert!(!state(&rt).settings.use_project_instructions);
}

fn allowed(dir: &str, commands: &[&str]) -> ProjectPermissions {
    ProjectPermissions {
        dir: dir.to_string(),
        commands: commands.iter().map(ToString::to_string).collect(),
    }
}

#[test]
fn allowed_commands_can_be_taken_back() {
    let real = tempfile::tempdir().unwrap();
    let real = real.path().to_str().unwrap();
    let mut rt = page(PreferencesCategory::Toolbox);
    let shows = |rt: &Runtime<PreferencesDialogHost>, text: &str| {
        let all = rt.elements();
        all.iter()
            .filter(|e| !e.exiting && e.text.as_deref() == Some(text))
            .count()
    };
    assert_eq!(shows(&rt, "No Commands Yet"), 1);

    let settings = Settings {
        project_permissions: vec![
            allowed(real, &["cargo test", "cargo fmt"]),
            allowed("/projects/gone", &["make check"]),
            allowed("/projects/web", &["npm test", "npm run build"]),
        ],
        ..Settings::default()
    };
    rt.update(|h, _| {
        h.open(settings.clone(), Some("toolbox"), Vec::new());
    });
    rt.frame(2.0);
    assert_eq!(shows(&rt, "No Commands Yet"), 0);
    assert_eq!(shows(&rt, "This folder no longer exists"), 2);
    let left = |rt: &Runtime<PreferencesDialogHost>| state(rt).settings.project_permissions.clone();

    click(&mut rt, "pref-allowed-0-0", 3.0);
    assert_eq!(left(&rt)[0], allowed(real, &["cargo fmt"]));
    click(&mut rt, "pref-allowed-project-2", 4.0);
    // Without commands, the project is gone too.
    click(&mut rt, "pref-allowed-1-0", 5.0);
    assert_eq!(left(&rt), [allowed(real, &["cargo fmt"])]);
    assert!(settings.differs_for_agent(&state(&rt).settings));

    // A project is found by its commands, and a command by its project.
    for (typed, is_found) in [("cargo fmt", true), (real, true), ("npm", false)] {
        rt.update(|h, _| {
            let _ = h.apply_action(PreferencesAction::SearchChanged(typed.to_string()));
            let _ = h.apply_action(PreferencesAction::SelectCategory(
                PreferencesCategory::Toolbox,
            ));
        });
        rt.frame(6.0);
        if is_found {
            assert!(rt.find("pref-allowed-project-0").is_some(), "{typed}");
            assert!(rt.find("pref-allowed-0-0").is_some(), "{typed}");
        } else {
            assert_eq!(shows(&rt, "npm test"), 0);
        }
    }
}

#[test]
fn the_agent_hears_of_permissions_but_not_of_looks() {
    let old = Settings::default();
    let looks = Settings {
        font_size: old.font_size + 1,
        opacity: 0.5,
        interface_style: InterfaceStyle::Soft,
        ..old.clone()
    };
    assert!(!old.differs_for_agent(&looks));
    let permissions = Settings {
        ask_before_shell: false,
        ..old.clone()
    };
    assert!(old.differs_for_agent(&permissions));
}

fn mcp_page(names: &[&str]) -> Runtime<PreferencesDialogHost> {
    let mut settings = Settings::default();
    for name in names {
        settings
            .mcp_servers
            .push(boxxy_mcp::config::McpServerConfig {
                name: (*name).to_string(),
                transport: boxxy_mcp::config::McpTransport::Stdio {
                    command: format!("/bin/{name}"),
                    args: Vec::new(),
                    env: Default::default(),
                },
                enabled: false,
                always_inline: false,
                timeout_ms: 60_000,
                max_retries: 3,
                backoff: Default::default(),
            });
    }
    let mut host = PreferencesDialogHost::new();
    host.open(settings, Some("mcp"), Vec::new());
    dialog_of_height(host, 1200.0)
}

#[test]
fn mcp_servers_can_be_added_edited_and_removed() {
    let mut rt = mcp_page(&["alpha", "beta"]);
    click(&mut rt, "pref-mcp-add", 1.0);
    assert!(
        rt.state.controls.mcp_editor.name.focused,
        "the name is ready to be typed"
    );

    // Without a command it stays open and says why.
    type_text(&mut rt, "alpha");
    click(&mut rt, "pref-mcp-save", 2.0);
    assert_eq!(state(&rt).settings.mcp_servers.len(), 2);
    assert!(state(&rt).toast.is_some());
    assert!(rt.state.controls.mcp_editor.show_errors);

    click(&mut rt, "pref-mcp-command-edit", 3.0);
    type_text(&mut rt, "uvx");
    click(&mut rt, "pref-mcp-always-inline", 4.0);
    click(&mut rt, "pref-mcp-save", 5.0);
    let servers = &state(&rt).settings.mcp_servers;
    assert_eq!(servers.len(), 3);
    assert_eq!(servers[2].name, "alpha (1)");
    assert!(servers[2].always_inline && servers[2].enabled);
    assert_eq!(state(&rt).subpage, PreferencesSubpage::None);

    // The editor starts from the server it was opened for, not from what was typed last.
    click(&mut rt, "pref-mcp-edit-1", 6.0);
    assert_eq!(rt.state.controls.mcp_editor.name.text, "beta");
    assert_eq!(rt.state.controls.mcp_editor.command.text, "/bin/beta");
    click(&mut rt, "pref-mcp-cancel", 7.0);

    click(&mut rt, "pref-mcp-remove-0", 8.0);
    let names: Vec<_> = state(&rt)
        .settings
        .mcp_servers
        .iter()
        .map(|s| s.name.as_str())
        .collect();
    assert_eq!(names, ["beta", "alpha (1)"]);
}

#[test]
fn subpages_slide_in_from_the_right_and_back_out() {
    fn left(rt: &Runtime<PreferencesDialogHost>, key: &str) -> Option<f32> {
        rt.elements()
            .iter()
            .find(|e| e.key.as_deref() == Some(key))
            .map(|e| e.rect[0])
    }
    let press = |rt: &mut Runtime<PreferencesDialogHost>, key: &str| {
        let (x, y) = rt.find(key).unwrap();
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
    };

    for (category, button) in [("mcp", "pref-mcp-add"), ("apis", "pref-add-provider-btn")] {
        let mut host = PreferencesDialogHost::new();
        host.open(Settings::default(), Some(category), Vec::new());
        let mut rt = dialog(host);
        rt.frame(1.0);
        let rest = left(&rt, "pref-slide-page").unwrap();

        press(&mut rt, button);
        rt.frame(0.001);
        rt.frame(0.05);
        let list = left(&rt, "pref-slide-page").expect("the list is still leaving");
        let subpage = left(&rt, "pref-slide-subpage").unwrap();
        assert!(list < rest - 10.0, "{category}: {list} {rest}");
        assert!(subpage > rest + 10.0, "{category}: {subpage} {rest}");
        rt.frame(0.5);
        rt.frame(0.5);
        assert_eq!(left(&rt, "pref-slide-page"), None);
        assert_eq!(left(&rt, "pref-slide-subpage"), Some(rest));

        press(&mut rt, "pref-subpage-back");
        rt.frame(0.001);
        rt.frame(0.05);
        assert!(left(&rt, "pref-slide-page").unwrap() < rest - 10.0);
        assert!(left(&rt, "pref-slide-subpage").unwrap() > rest + 10.0);
        rt.frame(0.5);
        rt.frame(0.5);
        assert_eq!(left(&rt, "pref-slide-page"), Some(rest));

        // Another category does not slide.
        press(&mut rt, "pref-cat-skills");
        rt.frame(0.001);
        rt.frame(0.05);
        let slides: Vec<_> = rt
            .elements()
            .iter()
            .filter(|e| e.key.as_deref() == Some("pref-slide-page"))
            .map(|e| e.rect[0])
            .collect();
        assert!(slides.iter().all(|&x| x == rest), "{slides:?}");
    }
}

#[test]
fn about_page_copies_the_version_and_opens_links() {
    let mut rt = page(PreferencesCategory::About);
    click(&mut rt, "pref-about-version", 1.0);
    assert_eq!(
        state(&rt).toast.as_ref().map(|t| t.text.as_str()),
        Some("Version copied to clipboard")
    );
    click(&mut rt, "pref-about-website", 2.0);
    assert_eq!(
        state(&rt).last_host_signal,
        Some(PreferencesHostSignal::OpenUrl("https://boxxy.dev"))
    );
}

#[test]
fn a_page_keeps_its_scroll_position_while_a_subpage_is_open() {
    fn offset(rt: &Runtime<PreferencesDialogHost>) -> f64 {
        rt.scroll_offset_f64("pref-page-mcp").unwrap().1
    }
    let names: Vec<String> = (0..30).map(|i| format!("server{i}")).collect();
    let names: Vec<&str> = names.iter().map(String::as_str).collect();
    let mut rt = mcp_page(&names);
    rt.wheel(600.0, 600.0, -400.0);
    rt.frame(1.0);
    rt.frame(1.0);
    let before = offset(&rt);
    assert!(before > 100.0, "{before}");

    let edit = (0..30)
        .map(|i| format!("pref-mcp-edit-{i}"))
        .find(|key| {
            rt.find(key)
                .is_some_and(|(_, y)| (400.0..900.0).contains(&y))
        })
        .expect("a server in view");
    click(&mut rt, &edit, 1.0);
    click(&mut rt, "pref-subpage-back", 1.0);
    assert_eq!(offset(&rt), before);

    // Another category starts at its top, and so does this one afterwards.
    click(&mut rt, &edit, 1.0);
    click(&mut rt, "pref-cat-skills", 1.0);
    click(&mut rt, "pref-cat-mcp", 1.0);
    assert_eq!(offset(&rt), 0.0);
}

#[test]
fn the_style_of_controls_can_be_chosen_for_every_theme() {
    let mut host = PreferencesDialogHost::new();
    host.open(Settings::default(), Some("themes"), Vec::new());
    let st = host.inner.as_ref().unwrap();
    assert_eq!(st.settings.interface_style, InterfaceStyle::Theme);
    let _ = host.apply_action(PreferencesAction::SetInterfaceStyle(InterfaceStyle::Soft));
    let st = host.inner.as_ref().unwrap();
    assert_eq!(st.settings.interface_style, InterfaceStyle::Soft);
}

#[test]
fn every_interface_style_is_one_of_the_themes_crate() {
    use boxxy_themes::ThemeStyle;
    let of = |style: InterfaceStyle| style.style_name().and_then(ThemeStyle::from_name);
    assert_eq!(of(InterfaceStyle::Theme), None);
    assert_eq!(of(InterfaceStyle::Tactile), Some(ThemeStyle::Tactile));
    assert_eq!(of(InterfaceStyle::Soft), Some(ThemeStyle::Soft));
    assert_eq!(of(InterfaceStyle::Glass), Some(ThemeStyle::Glass));
}
