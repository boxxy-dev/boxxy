use super::*;
use boxxy_models::{
    CharacterModelTarget, ChatGptModel, CopilotModel, CustomModelConfig, GeminiModel,
    ModelAssignmentConfig, ModelProvider, OpenAiApiRoute, OpenAiCompatibleEndpoint,
    OpenRouterConfig, ThinkingLevel, set_chatgpt_account_models, set_copilot_account_models,
};
use boxxy_themes::{boxxy_tokens, build_boxxy_kit};
use rune::{Env, Key, KeyEvent, Mods, Pixels, Runtime, el};
use std::collections::HashMap;
use std::path::PathBuf;

fn sample_api_keys() -> HashMap<String, String> {
    let mut keys = HashMap::new();
    keys.insert("OpenAI".to_string(), "sk-test-openai".to_string());
    keys.insert("Anthropic".to_string(), "sk-test-anthropic".to_string());
    keys.insert("OpenRouter".to_string(), "sk-test-openrouter".to_string());
    keys
}

fn sample_characters() -> Vec<CharacterModelTarget> {
    vec![
        CharacterModelTarget {
            id: "niko-una".to_string(),
            display_name: "Niko Una".to_string(),
            duties: "Lead systems & terminal operations".to_string(),
            color: "#7ec868".to_string(),
            avatar_path: Some(PathBuf::from("/synthetic/avatars/niko.png")),
        },
        CharacterModelTarget {
            id: "levi-kujo".to_string(),
            display_name: "Levi Kujo".to_string(),
            duties: "Rust compiler & performance audits".to_string(),
            color: "#7dc4e4".to_string(),
            avatar_path: None,
        },
    ]
}

#[test]
fn single_selector_supports_filtering_openrouter_7_thinking_levels_and_routing_normalization() {
    let mut sel = SingleModelSelectorState::new(
        None,
        "http://localhost:11434".to_string(),
        sample_api_keys(),
        Vec::new(),
        SelectorOptions {
            layout: SelectorLayout::Horizontal,
            allow_none: true,
            ..SelectorOptions::default()
        },
    );

    assert!(sel.get_current_provider().is_none());

    // Pick Anthropic
    let anth_idx = sel
        .provider_names()
        .iter()
        .position(|&n| n == "Anthropic")
        .expect("Anthropic provider available");
    assert!(sel.apply_action(SelectorAction::SelectProvider(Some(anth_idx))));
    assert!(sel.get_current_provider().is_some());

    // Case-insensitive substring filter
    assert!(!sel.model_list.is_empty());
    let _ = sel.apply_action(SelectorAction::ModelFilterChanged("SONNET".to_string()));
    let filtered = sel.filtered_models();
    assert!(!filtered.is_empty());
    assert!(
        filtered
            .iter()
            .all(|(_, label)| label.to_lowercase().contains("sonnet"))
    );

    // Switch to OpenRouter free-form slug + full 7-option Thinking Level + normalized Provider Routing
    let or_idx = sel
        .provider_names()
        .iter()
        .position(|&n| n == "OpenRouter")
        .expect("OpenRouter provider available");
    let _ = sel.apply_action(SelectorAction::SelectProvider(Some(or_idx)));
    assert!(sel.is_openrouter());
    assert_eq!(
        sel.thinking_levels,
        OpenRouterConfig::thinking_dropdown_labels()
    );
    assert_eq!(sel.thinking_levels.len(), 7);
    assert_eq!(sel.selected_thinking_idx, 0); // Default -> None
    assert!(sel.get_current_provider().is_none()); // empty slug

    assert!(sel.apply_action(SelectorAction::CustomModelChanged(
        "anthropic/claude-sonnet-4.6".to_string()
    )));
    // Select index 4 ("Medium")
    assert!(sel.apply_action(SelectorAction::SelectThinking(4)));
    assert!(sel.apply_action(SelectorAction::OpenRouterRoutingChanged(
        " google-vertex , fireworks , google-vertex ".to_string()
    )));
    assert_eq!(
        sel.get_current_provider(),
        Some(ModelProvider::OpenRouter(OpenRouterConfig {
            model: "anthropic/claude-sonnet-4.6".to_string(),
            thinking: Some(ThinkingLevel::Medium),
            provider_routing: Some("google-vertex, fireworks".to_string()),
        }))
    );
}

#[test]
fn openrouter_provider_routing_renders_below_thinking_level_and_vertical_unselected_hides_rows() {
    // 1. Vertical unselected (`allow_none = true`, `selected_provider_idx = None`) hides Model & Thinking
    let unselected_vert = SingleModelSelectorState::new(
        None,
        "http://localhost:11434".to_string(),
        sample_api_keys(),
        Vec::new(),
        SelectorOptions {
            layout: SelectorLayout::Vertical,
            allow_none: true,
            ..SelectorOptions::default()
        },
    );
    let mut rt_unselected = Runtime::new(
        unselected_vert,
        |s: &SingleModelSelectorState, cx| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, cx.system_dark());
            let mut layer = Vec::new();
            let body = single_model_selector_view_with_lens(
                s,
                "vert-none",
                &kit,
                &mut layer,
                |st| st,
                |st, act| {
                    let _ = st.apply_action(act);
                },
            );
            boxxy_core_widgets::kit_root(body, layer)
        },
        (420.0, 360.0),
        Env {
            system_dark: true,
            scale: 1.0,
        },
    );
    rt_unselected.frame(0.0);
    assert!(rt_unselected.find("vert-none-prov-trigger").is_some());
    assert!(
        rt_unselected.find("vert-none-model-visual").is_none(),
        "vertical allow_none hides Model row until a provider is chosen"
    );
    assert!(
        rt_unselected.find("vert-none-thinking-trigger").is_none(),
        "vertical allow_none hides Thinking Level row until a provider is chosen"
    );

    // 2. Empty providers state renders friendly prompt
    let empty_sel = SingleModelSelectorState::empty(SelectorLayout::Horizontal);
    let mut rt_empty = Runtime::new(
        empty_sel,
        |s: &SingleModelSelectorState, cx| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, cx.system_dark());
            single_model_selector_view(
                s,
                "empty-sel",
                &kit,
                |_: &mut SingleModelSelectorState, _| {},
            )
        },
        (500.0, 120.0),
        Env::default(),
    );
    rt_empty.frame(0.0);
    assert!(rt_empty.find("empty-sel-empty").is_some());

    // 3. OpenRouter places `Provider Routing (Optional)` strictly below `Thinking Level`
    let or_sel = SingleModelSelectorState::new(
        Some(ModelProvider::OpenRouter(
            OpenRouterConfig::new("anthropic/claude-sonnet-4.6")
                .with_thinking(Some(ThinkingLevel::High))
                .with_provider_routing(Some("fireworks".to_string())),
        )),
        "http://localhost:11434".to_string(),
        sample_api_keys(),
        Vec::new(),
        SelectorOptions {
            layout: SelectorLayout::Vertical,
            allow_none: false,
            ..SelectorOptions::default()
        },
    );
    let mut rt_or = Runtime::new(
        or_sel,
        |s: &SingleModelSelectorState, cx| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, cx.system_dark());
            let mut layer = Vec::new();
            let body = single_model_selector_view_with_lens(
                s,
                "or-vert",
                &kit,
                &mut layer,
                |st| st,
                |st, act| {
                    let _ = st.apply_action(act);
                },
            );
            boxxy_core_widgets::kit_root(body, layer)
        },
        (420.0, 420.0),
        Env {
            system_dark: true,
            scale: 1.0,
        },
    );
    rt_or.frame(0.0);

    let (_, prov_y) = rt_or.find("or-vert-prov-trigger").expect("provider row");
    let (_, model_y) = rt_or
        .find("or-vert-custom-model-input")
        .expect("custom model input");
    let (_, think_y) = rt_or
        .find("or-vert-thinking-trigger")
        .expect("thinking row");
    let (_, route_y) = rt_or
        .find("or-vert-openrouter-routing-row")
        .expect("openrouter routing row");
    assert!(prov_y < model_y, "Provider sits above Model");
    assert!(model_y < think_y, "Model sits above Thinking Level");
    assert!(
        think_y < route_y,
        "Provider Routing (Optional) sits strictly below Thinking Level"
    );
}

#[test]
#[allow(clippy::too_many_lines)]
fn global_dialog_gates_done_avatars_badges_escape_and_save_and_jump_in_headless_runtime() {
    let mut initial_overrides = HashMap::new();
    // Broken override whose provider ("DeepSeek") has no configured API key in `sample_api_keys()`
    initial_overrides.insert(
        "niko-una".to_string(),
        ModelProvider::Gemini(GeminiModel::new("gemini-3.8-flash"), None),
    );

    let cfg = ModelAssignmentConfig {
        default_claw_model: None,
        character_models: initial_overrides,
        memory_model: None,
        broken_default_notice: Some("Previous default provider was removed.".to_string()),
        initial_selected_character_id: Some("levi-kujo".to_string()),
        llama_cpp_url: String::new(),
    };
    let state = GlobalModelSelectorState::new(
        cfg,
        sample_characters(),
        "http://localhost:11434".to_string(),
        sample_api_keys(),
        Vec::new(),
    );
    // Pre-populate synthetic avatar pixels for Niko Una (zero disk I/O in view)
    state.avatar_cache.insert_pixels(
        PathBuf::from("/synthetic/avatars/niko.png"),
        Pixels::from_rgba(2, 2, vec![126, 200, 104, 255].repeat(4)),
    );

    assert!(!state.can_confirm());
    assert_eq!(state.selected_char_id.as_deref(), Some("levi-kujo"));
    assert_eq!(
        state.badge_for_character("levi-kujo"),
        OverrideBadgeState::Default
    );
    assert_eq!(
        state.badge_for_character("niko-una"),
        OverrideBadgeState::Broken
    );

    let env = Env {
        system_dark: true,
        scale: 1.0,
    };
    let mut rt = Runtime::new(
        state,
        |s: &GlobalModelSelectorState, cx| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, cx.system_dark());
            global_model_selector_view_with_lens(
                s,
                &kit,
                |st: &mut GlobalModelSelectorState| st,
                |st: &mut GlobalModelSelectorState, act| {
                    let _ = st.apply_action(act);
                },
            )
            .unwrap_or_else(el)
        },
        (960.0, 720.0),
        env,
    );
    rt.frame(0.0);

    // Dialog shell is 760 × 594 with centered ViewSwitcher, avatars, and locked overrides hint
    let dlg_el = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("model-selector-dialog"))
        .expect("dialog card");
    assert_eq!((dlg_el.rect[2], dlg_el.rect[3]), (760.0, 594.0));
    assert!(rt.find("model-broken-default-banner").is_some());
    assert!(rt.find("model-overrides-locked-hint").is_some());
    assert!(rt.find("model-char-avatar-niko-una").is_some());
    assert!(rt.find("model-char-avatar-levi-kujo").is_some());
    assert!(rt.find("model-detail-avatar").is_some());

    // Clicking Done before choosing a default does nothing
    assert!(rt.state.apply_action(ModelDialogAction::Done).is_none());
    assert!(rt.state.open);

    // 1. Open Provider `BoxxySelect` dropdown and pick Anthropic
    let (pbtn_x, pbtn_y) = rt
        .find("default-model-prov-trigger")
        .expect("default provider BoxxySelect trigger");
    rt.pointer_down(pbtn_x, pbtn_y);
    rt.pointer_up(pbtn_x, pbtn_y);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.default_selector.provider_dropdown_open);

    let anth_idx = rt
        .state
        .default_selector
        .provider_names()
        .iter()
        .position(|&n| n == "Anthropic")
        .expect("Anthropic available");
    let (opt_x, opt_y) = rt
        .find(&format!("default-model-prov-option-{anth_idx}"))
        .expect("Anthropic provider option");
    rt.pointer_down(opt_x, opt_y);
    rt.pointer_up(opt_x, opt_y);
    rt.frame(1.0 / 60.0);

    assert!(rt.state.can_confirm());
    assert!(rt.find("model-broken-default-banner").is_none());
    assert!(rt.find("model-overrides-locked-hint").is_none());

    // 2. Open Model `BoxxyFilterDropdown` searchable combobox: verify green active trigger,
    // and verify Escape dismisses ONLY the dropdown while keeping the dialog open!
    let (mbtn_x, mbtn_y) = rt
        .find("default-model-model-visual")
        .expect("default model BoxxyFilterDropdown trigger");
    rt.pointer_down(mbtn_x, mbtn_y);
    rt.pointer_up(mbtn_x, mbtn_y);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.default_selector.model_combo.is_open());

    let kit = build_boxxy_kit("boxxy-dark", false, None, true);
    let tok = boxxy_tokens(&kit);
    let open_visual = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("default-model-model-visual"))
        .expect("open model visual");
    assert_eq!(
        open_visual.fill, tok.accent,
        "open Model combobox trigger highlights in accent green"
    );

    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
    assert!(
        !rt.state.default_selector.model_combo.is_open(),
        "first Escape closes open dropdown popover"
    );
    assert!(rt.state.open, "dialog remains open after dropdown Escape");

    // Re-open combobox, filter "sonnet", and press Enter to choose
    rt.pointer_down(mbtn_x, mbtn_y);
    rt.pointer_up(mbtn_x, mbtn_y);
    rt.frame(1.0 / 60.0);
    for ch in ["s", "o", "n", "n", "e", "t"] {
        rt.key(KeyEvent {
            key: Key::Text(ch.into()),
            mods: Mods::default(),
        });
        rt.frame(1.0 / 60.0);
    }
    rt.key(KeyEvent {
        key: Key::Enter,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.default_selector.model_combo.is_open());

    // 3. Toggle "Use default model" OFF for Levi Kujo -> assigns Custom override
    let (sw_x, sw_y) = rt
        .find("model-char-use-default")
        .expect("character use-default switch");
    rt.pointer_down(sw_x, sw_y);
    rt.pointer_up(sw_x, sw_y);
    rt.frame(1.0 / 60.0);
    assert_eq!(
        rt.state.badge_for_character("levi-kujo"),
        OverrideBadgeState::Custom
    );

    // 4. Switch to Dreams tab and verify Dreams body mounts
    let (dr_x, dr_y) = rt.find("model-tab-dreams").expect("dreams tab button");
    rt.pointer_down(dr_x, dr_y);
    rt.pointer_up(dr_x, dr_y);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.active_tab, ModelDialogTab::Dreams);
    assert!(rt.find("model-dreams-tab-body").is_some());

    // 5. Click "Manage APIs, Subscriptions and Search…" -> preserves valid draft selection in `saved`!
    let (apis_x, apis_y) = rt
        .find("model-open-apis")
        .expect("Manage APIs, Subscriptions and Search… link");
    rt.pointer_down(apis_x, apis_y);
    rt.pointer_up(apis_x, apis_y);
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.open);
    match rt.state.last_outcome {
        Some(ModelDialogOutcome::OpenApis {
            saved:
                Some(ModelDialogSavePayload {
                    ref default_claw,
                    ref character_models,
                    ref memory_model,
                }),
        }) => {
            assert!(default_claw.is_some());
            assert!(character_models.contains_key("levi-kujo"));
            assert!(memory_model.is_none());
        }
        ref other => panic!("expected OpenApis {{ saved: Some(...) }}, got {other:?}"),
    }

    // 6. Re-open via `rt.update` and verify Escape & backdrop click emit Cancelled
    rt.update(|s, _| {
        s.open = true;
        s.last_outcome = None;
    });
    rt.frame(1.0 / 60.0);
    rt.key(KeyEvent {
        key: Key::Escape,
        mods: Mods::default(),
    });
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.open);
    assert_eq!(rt.state.last_outcome, Some(ModelDialogOutcome::Cancelled));

    rt.update(|s, _| {
        s.open = true;
        s.last_outcome = None;
    });
    // The backdrop reaches the window's corners once the dialog has zoomed in.
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }
    // Click outside the 760×594 dialog card on the top-left backdrop (12, 12)
    rt.pointer_down(12.0, 12.0);
    rt.pointer_up(12.0, 12.0);
    rt.frame(1.0 / 60.0);
    assert!(!rt.state.open);
    assert_eq!(rt.state.last_outcome, Some(ModelDialogOutcome::Cancelled));
}

#[test]
fn clicks_on_inactive_fields_and_empty_card_space_keep_the_dialog_open() {
    let mut state = GlobalModelSelectorState::new(
        ModelAssignmentConfig {
            initial_selected_character_id: Some("niko-una".to_string()),
            ..ModelAssignmentConfig::default()
        },
        sample_characters(),
        "http://127.0.0.1:11434".to_string(),
        sample_api_keys(),
        Vec::new(),
    );
    let anth_idx = state
        .default_selector
        .provider_names()
        .iter()
        .position(|&n| n == "Anthropic")
        .expect("Anthropic");
    let _ = state.apply_action(ModelDialogAction::DefaultSelector(
        SelectorAction::SelectProvider(Some(anth_idx)),
    ));

    let mut rt = Runtime::new(
        state,
        |s: &GlobalModelSelectorState, cx| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, cx.system_dark());
            global_model_selector_view_with_lens(
                s,
                &kit,
                |st| st,
                |st, act| {
                    let _ = st.apply_action(act);
                },
            )
            .unwrap_or_else(el)
        },
        (960.0, 720.0),
        Env {
            system_dark: true,
            scale: 1.0,
        },
    );
    for _ in 0..30 {
        rt.frame(1.0 / 60.0);
    }

    let card = rt
        .elements()
        .into_iter()
        .find(|e| e.key.as_deref() == Some("model-selector-dialog"))
        .expect("dialog card")
        .rect;
    let mut points = vec![("card padding", (card[0] + 8.0, card[1] + 8.0))];
    for key in [
        "char-model-prov-trigger",
        "char-model-model-visual",
        "char-model-thinking-trigger",
    ] {
        points.push((key, rt.find(key).expect(key)));
    }
    for (name, (x, y)) in points {
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        assert!(rt.state.open, "click on {name} closed the dialog");
        assert!(!rt.state.any_dropdown_open(), "{name} opened a dropdown");
    }
}

#[test]
fn live_discovery_and_oauth_account_refresh_update_all_selectors() {
    let mut keys = sample_api_keys();
    keys.insert("ChatGPT".to_string(), "oauth-active".to_string());
    keys.insert("GitHub Copilot".to_string(), "oauth-active".to_string());

    let mut ep = OpenAiCompatibleEndpoint::preset_local_server();
    ep.name = "Local Router".to_string();
    ep.base_url = "http://127.0.0.1:8000/v1".to_string();
    ep.models.push(CustomModelConfig {
        id: "override-model".to_string(),
        display_name: "Pinned Override".to_string(),
        route: OpenAiApiRoute::ChatCompletions,
        context_window: Some(131_072),
        thinking_levels: vec![ThinkingLevel::Low, ThinkingLevel::High],
        input_cost_per_1m: None,
        output_cost_per_1m: None,
    });

    let mut dlg = GlobalModelSelectorState::new(
        ModelAssignmentConfig {
            default_claw_model: Some(ModelProvider::ChatGpt(ChatGptModel::Default, None)),
            memory_model: Some(ModelProvider::Copilot(CopilotModel::Default, None)),
            ..ModelAssignmentConfig::default()
        },
        sample_characters(),
        "http://127.0.0.1:11434".to_string(),
        keys,
        vec![ep],
    );

    assert_eq!(dlg.live_discovery_sources().len(), 3);

    // Select "Local Router" on Default selector and apply live discovery result
    let router_idx = dlg
        .default_selector
        .provider_names()
        .iter()
        .position(|&n| n == "Local Router")
        .expect("Local Router registered");
    let _ = dlg.apply_action(ModelDialogAction::DefaultSelector(
        SelectorAction::SelectProvider(Some(router_idx)),
    ));
    dlg.apply_live_discovery(
        "Local Router",
        Ok(vec![
            "override-model".to_string(),
            "discovered-qwen3".to_string(),
        ]),
    );
    assert_eq!(dlg.default_selector.model_list.len(), 2);
    assert_eq!(dlg.default_selector.thinking_levels.len(), 2);

    // Verify ChatGPT & Copilot live account refresh updates selectors when selected
    dlg.default_selector
        .set_model_provider(Some(ModelProvider::ChatGpt(ChatGptModel::Default, None)));
    set_chatgpt_account_models(Some(vec![
        "gpt-6.2-astra".to_string(),
        "gpt-custom-account-tier".to_string(),
    ]));
    dlg.refresh_chatgpt_models();
    assert!(
        dlg.default_selector
            .model_list
            .iter()
            .any(|m| m.contains("gpt-custom-account-tier"))
    );
    set_chatgpt_account_models(None);

    set_copilot_account_models(Some(vec![
        "claude-sonnet-5.5".to_string(),
        "copilot-enterprise-slug".to_string(),
    ]));
    dlg.refresh_copilot_models();
    assert!(
        dlg.dreams_selector
            .model_list
            .iter()
            .any(|m| m.contains("copilot-enterprise-slug"))
    );
    set_copilot_account_models(None);
}

#[test]
fn fractional_scale_dark_and_light_parity_across_characters_and_dreams_tabs() {
    for &system_dark in &[true, false] {
        for &scale in &[1.0_f32, 1.5_f32] {
            let mut overrides = HashMap::new();
            overrides.insert(
                "niko-una".to_string(),
                ModelProvider::OpenRouter(
                    OpenRouterConfig::new("anthropic/claude-sonnet-4.6")
                        .with_thinking(Some(ThinkingLevel::Medium))
                        .with_provider_routing(Some("anthropic".to_string())),
                ),
            );
            let mut state = GlobalModelSelectorState::new(
                ModelAssignmentConfig {
                    character_models: overrides,
                    initial_selected_character_id: Some("niko-una".to_string()),
                    ..ModelAssignmentConfig::default()
                },
                sample_characters(),
                "http://127.0.0.1:11434".to_string(),
                sample_api_keys(),
                Vec::new(),
            );
            let anth_idx = state
                .default_selector
                .provider_names()
                .iter()
                .position(|&n| n == "Anthropic")
                .expect("Anthropic");
            let _ = state.apply_action(ModelDialogAction::DefaultSelector(
                SelectorAction::SelectProvider(Some(anth_idx)),
            ));

            let mut rt = Runtime::new(
                state,
                |s: &GlobalModelSelectorState, cx| {
                    let theme_id = if cx.system_dark() {
                        "boxxy-dark"
                    } else {
                        "boxxy-light"
                    };
                    let kit = build_boxxy_kit(theme_id, false, None, cx.system_dark());
                    global_model_selector_view_with_lens(
                        s,
                        &kit,
                        |st| st,
                        |st, act| {
                            let _ = st.apply_action(act);
                        },
                    )
                    .unwrap_or_else(el)
                },
                (960.0, 720.0),
                Env { system_dark, scale },
            );
            rt.frame(0.0);

            let dlg = rt
                .elements()
                .into_iter()
                .find(|e| e.key.as_deref() == Some("model-selector-dialog"))
                .expect("dialog mounted");
            assert!((dlg.rect[2] - 760.0).abs() < 0.5);
            assert!(
                (dlg.rect[3] - 657.0).abs() < 1.0,
                "sheet grows by one row for the OpenRouter routing field"
            );
            let bottom = |key: &str| {
                rt.elements()
                    .into_iter()
                    .find(|e| e.key.as_deref() == Some(key))
                    .map(|e| e.rect[1] + e.rect[3])
                    .expect(key)
            };
            assert!(
                bottom("model-detail-footer-hint") <= bottom("model-char-detail-card") - 8.0,
                "detail card shows every OpenRouter field and the hint without scrolling"
            );
            assert!(rt.find("model-default-card").is_some());
            assert!(rt.find("model-char-list-frame").is_some());
            assert!(rt.find("model-char-detail-card").is_some());
            assert!(rt.find("char-model-openrouter-routing-row").is_some());

            // Switch to Dreams tab and verify recessed Dreams card + switch + selector
            let (dx, dy) = rt.find("model-tab-dreams").expect("Dreams tab");
            rt.pointer_down(dx, dy);
            rt.pointer_up(dx, dy);
            rt.frame(1.0 / 60.0);
            assert!(rt.find("model-dreams-tab-body").is_some());
            assert!(rt.find("model-dreams-use-default").is_some());
        }
    }
}
