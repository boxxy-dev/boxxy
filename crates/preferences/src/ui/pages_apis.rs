//! Preferences Page 4: **APIs & Subscriptions** (`BoxedPasswordRow` & `BoxedEntryRow` parity):
//! - Separate **API Keys** and **Subscriptions** groups (plus connected OAuth rows for `ChatGPT` /
//!   GitHub Copilot, and `+ Add Provider` subpage).
//! - Masked `BoxedPasswordRow`s with `✎` edit focus, `👁` reveal/hide toggle, and `🗑` destructive
//!   delete (preserving model assignments during key edits and reverting broken character
//!   overrides on removal).
//! - **Enable Web Search** (`Tavily API Key` `BoxedPasswordRow` + `Use Native Model Search` switch).
//! - **Configure Local Ollama** (`Base URL` `BoxedEntryRow`), **llama.cpp (`llama-server`)**
//!   (`Base URL` `BoxedEntryRow` + optional `API Key` `BoxedPasswordRow`), and **Custom
//!   OpenAI-Compatible Endpoints** editor rows.

use crate::ui::controls::{
    pref_action_row, pref_card, pref_group, pref_group_with_desc, pref_info_row,
    pref_row_container, pref_row_labels, pref_switch_row,
};
use crate::ui::page::{PrefPage, PrefRow};
use crate::ui::{
    PreferencesAction, PreferencesHostSignal, PreferencesLiveControls, PreferencesSubpage,
    PreferencesUiState,
};
use boxxy_core_widgets::{
    BoxedEntryRow, BoxedPasswordRow, PasswordFieldState, TactileButton, TactileTone, labeled_row,
};
use boxxy_settings::{ModelConfigState, Settings};
use boxxy_themes::{boxxy_tokens, type_scale};
use rune::{Anim, Color, TextEdit, col, row, text};
use rune_kit::Kit;

fn subscription_key_entry_title(prov_name: &str) -> String {
    if prov_name.ends_with("Plan") {
        format!("{prov_name} Key")
    } else {
        format!("{prov_name} Subscription Key")
    }
}

fn has_env_fallback(settings: &Settings, provider: &str) -> bool {
    let mut probe = settings.clone();
    probe.api_keys.remove(provider);
    !probe.get_effective_api_key(provider).trim().is_empty()
}

fn key_row_title(base_title: &str, direct_key: &str, env_fallback: bool) -> String {
    if direct_key.trim().is_empty() && env_fallback {
        format!("{base_title} (Set from environment)")
    } else {
        base_title.to_string()
    }
}

fn sanitize_key_slug(raw: &str) -> String {
    raw.trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect()
}

#[allow(clippy::too_many_arguments)]
fn build_api_password_row<S, L>(
    row_key: String,
    prov_name: &str,
    title: String,
    placeholder: &str,
    with_delete: bool,
    controls: &PreferencesLiveControls,
    kit: &Kit,
    get_controls_opt: Option<&L>,
    on_action: &(impl Fn(&mut S, PreferencesAction) + Clone + 'static),
) -> PrefRow
where
    S: 'static,
    L: for<'a> Fn(&'a mut S) -> &'a mut PreferencesLiveControls + Clone + 'static,
{
    let empty_fallback = PasswordFieldState::default();
    let field_state = controls
        .api_key_fields
        .get(prov_name)
        .unwrap_or(&empty_fallback);

    if let Some(lens) = get_controls_opt {
        let edit_prov = prov_name.to_string();
        let edit_lens = lens.clone();
        let rev_prov = prov_name.to_string();
        let rev_lens = lens.clone();
        let chg_prov = prov_name.to_string();
        let chg_lens = lens.clone();
        let on_set = on_action.clone();

        let text = format!("{title} token secret");
        let mut pw_row = BoxedPasswordRow::new_opt(
            row_key,
            title,
            &field_state.edit,
            field_state.revealed,
            move |st: &mut S| {
                edit_lens(st)
                    .api_key_fields
                    .get_mut(&edit_prov)
                    .map(|f| &mut f.edit)
            },
            move |st: &mut S, _| {
                if let Some(f) = rev_lens(st).api_key_fields.get_mut(&rev_prov) {
                    f.toggle_revealed();
                }
            },
        )
        .placeholder(placeholder)
        .on_change(move |st: &mut S, _| {
            if let Some(val) = chg_lens(st)
                .api_key_fields
                .get(&chg_prov)
                .map(|f| f.edit.text.clone())
            {
                on_set(
                    st,
                    PreferencesAction::SetApiKey {
                        provider: chg_prov.clone(),
                        value: val,
                    },
                );
            }
        });

        if with_delete {
            let del_prov = prov_name.to_string();
            let on_del = on_action.clone();
            pw_row = pw_row.on_delete(format!("Remove {prov_name}"), move |st: &mut S, _| {
                on_del(st, PreferencesAction::RemoveApiKey(del_prov.clone()));
            });
        }
        PrefRow::new(pw_row.build(kit), text)
    } else if with_delete {
        let del_prov = prov_name.to_string();
        let on_del = on_action.clone();
        pref_action_row(
            &format!("{row_key}-delete"),
            &title,
            Some("Configured credential"),
            "Remove",
            TactileTone::Destructive,
            kit,
            move |st: &mut S| on_del(st, PreferencesAction::RemoveApiKey(del_prov.clone())),
        )
    } else {
        pref_info_row(&title, None, "••••••••", kit)
    }
}

/// Renders Page 4: **APIs & Subscriptions** with interactive [`BoxedPasswordRow`] & [`BoxedEntryRow`]
/// controls when `get_controls_opt` is provided.
#[must_use]
pub fn apis_page_with_controls<S: 'static>(
    state: &PreferencesUiState,
    controls: &PreferencesLiveControls,
    kit: &Kit,
    get_controls_mut: impl for<'a> Fn(&'a mut S) -> &'a mut PreferencesLiveControls + Clone + 'static,
    on_action: impl Fn(&mut S, PreferencesAction) + Clone + 'static,
) -> PrefPage {
    apis_page_inner(state, controls, kit, Some(get_controls_mut), on_action)
}

#[must_use]
pub(super) fn apis_page_readonly_controls<S: 'static>(
    state: &PreferencesUiState,
    controls: &PreferencesLiveControls,
    kit: &Kit,
    on_action: impl Fn(&mut S, PreferencesAction) + Clone + 'static,
) -> PrefPage {
    type NoLens<S> = fn(&mut S) -> &mut PreferencesLiveControls;
    apis_page_inner::<S, NoLens<S>>(state, controls, kit, None, on_action)
}

#[allow(clippy::too_many_lines)]
fn apis_page_inner<S, L>(
    state: &PreferencesUiState,
    controls: &PreferencesLiveControls,
    kit: &Kit,
    get_controls_opt: Option<L>,
    on_action: impl Fn(&mut S, PreferencesAction) + Clone + 'static,
) -> PrefPage
where
    S: 'static,
    L: for<'a> Fn(&'a mut S) -> &'a mut PreferencesLiveControls + Clone + 'static,
{
    let s = &state.settings;

    // ── Add Provider Subpage ──────────────────────────────────────────────────
    if state.subpage == PreferencesSubpage::AddProvider {
        let providers = boxxy_models::get_providers();
        let mut sub_rows = Vec::new();
        let mut key_rows = Vec::new();

        sub_rows.push(pref_info_row(
            "ChatGPT Plus / Pro",
            Some(if boxxy_ai_core::is_chatgpt_oauth_signed_in() {
                "Connected via OAuth"
            } else {
                "OAuth loopback sign-in"
            }),
            if boxxy_ai_core::is_chatgpt_oauth_signed_in() {
                "Connected"
            } else {
                "OAuth"
            },
            kit,
        ));
        sub_rows.push(pref_info_row(
            "GitHub Copilot",
            Some(if boxxy_ai_core::is_copilot_oauth_signed_in() {
                "Connected via OAuth"
            } else {
                "OAuth device flow sign-in"
            }),
            if boxxy_ai_core::is_copilot_oauth_signed_in() {
                "Connected"
            } else {
                "OAuth"
            },
            kit,
        ));

        for prov in &providers {
            if !prov.requires_api_key() || prov.uses_oauth() {
                continue;
            }
            let pname = prov.name().to_string();
            let slug = sanitize_key_slug(&pname);
            if !s.get_effective_api_key(&pname).is_empty() {
                continue;
            }
            let label = if prov.is_subscription() {
                subscription_key_entry_title(&pname)
            } else {
                format!("{pname} API Key")
            };

            let row_el = if let Some(ref lens) = get_controls_opt {
                let empty_pw = PasswordFieldState::default();
                let draft = controls.add_provider_keys.get(&pname).unwrap_or(&empty_pw);
                let p_edit = pname.clone();
                let l_edit = lens.clone();
                let p_rev = pname.clone();
                let l_rev = lens.clone();
                let p_commit = pname.clone();
                let l_commit = lens.clone();
                let on_save = on_action.clone();

                PrefRow::new(
                    BoxedPasswordRow::new_opt(
                        format!("pref-add-prov-key-{slug}"),
                        label.clone(),
                        &draft.edit,
                        draft.revealed,
                        move |st: &mut S| {
                            l_edit(st)
                                .add_provider_keys
                                .get_mut(&p_edit)
                                .map(|f| &mut f.edit)
                        },
                        move |st: &mut S, _| {
                            if let Some(f) = l_rev(st).add_provider_keys.get_mut(&p_rev) {
                                f.toggle_revealed();
                            }
                        },
                    )
                    .placeholder("Paste key and press Enter…")
                    .on_commit(move |st: &mut S, _| {
                        if let Some(val) = l_commit(st)
                            .add_provider_keys
                            .get(&p_commit)
                            .map(|f| f.edit.text.trim().to_string())
                            .filter(|v| !v.is_empty())
                        {
                            if let Some(f) = l_commit(st).add_provider_keys.get_mut(&p_commit) {
                                f.edit = TextEdit::new("");
                            }
                            on_save(
                                st,
                                PreferencesAction::SetApiKey {
                                    provider: p_commit.clone(),
                                    value: val,
                                },
                            );
                            on_save(st, PreferencesAction::SetSubpage(PreferencesSubpage::None));
                        }
                    })
                    .build(kit),
                    label,
                )
            } else {
                pref_info_row(&label, None, "API Key", kit)
            };

            if prov.is_subscription() {
                sub_rows.push(row_el);
            } else {
                key_rows.push(row_el);
            }
        }

        if key_rows.is_empty() {
            key_rows.push(pref_info_row(
                "All API Key Providers Configured",
                None,
                "Complete",
                kit,
            ));
        }

        return PrefPage::new(22.0)
            .key("pref-add-provider-subpage")
            .child(pref_group("Subscriptions (OAuth & Coding Plans)", sub_rows))
            .child(pref_group("API Key Providers", key_rows));
    }

    // ── Custom OpenAI-Compatible Endpoint Editor Subpage ──────────────────────
    if state.subpage == PreferencesSubpage::CustomEndpointEditor {
        let rows = if let Some(ref lens) = get_controls_opt {
            let l_name = lens.clone();
            let l_url = lens.clone();
            let l_add = lens.clone();
            let on_create = on_action;
            vec![
                PrefRow::new(
                    BoxedEntryRow::new(
                        "pref-new-endpoint-name",
                        "Endpoint Name",
                        &controls.new_ep_name_edit,
                        move |st: &mut S| &mut l_name(st).new_ep_name_edit,
                    )
                    .placeholder("e.g. Local vLLM")
                    .build(kit),
                    "Endpoint Name",
                ),
                PrefRow::new(
                    BoxedEntryRow::new(
                        "pref-new-endpoint-url",
                        "Base URL",
                        &controls.new_ep_url_edit,
                        move |st: &mut S| &mut l_url(st).new_ep_url_edit,
                    )
                    .placeholder("http://localhost:8000/v1")
                    .mono(true)
                    .trailing(
                        TactileButton::new("pref-add-custom-endpoint-btn", "Add Endpoint")
                            .icon("boxxy-plus-symbolic")
                            .tone(TactileTone::Suggested)
                            .build(kit)
                            .on_press(move |st: &mut S| {
                                let c = l_add(st);
                                let name = c.new_ep_name_edit.text.trim().to_string();
                                let base_url = c.new_ep_url_edit.text.trim().to_string();
                                if !base_url.is_empty() {
                                    c.new_ep_name_edit = TextEdit::new("");
                                    c.new_ep_url_edit = TextEdit::new("");
                                    on_create(
                                        st,
                                        PreferencesAction::AddCustomEndpoint { name, base_url },
                                    );
                                    on_create(
                                        st,
                                        PreferencesAction::SetSubpage(PreferencesSubpage::None),
                                    );
                                }
                            }),
                    )
                    .build(kit),
                    "Base URL",
                ),
            ]
        } else {
            vec![pref_info_row(
                "Custom OpenAI-Compatible Endpoint",
                Some("Configure a custom /v1 gateway"),
                "Read-only",
                kit,
            )]
        };

        return PrefPage::new(22.0)
            .key("pref-custom-endpoint-subpage")
            .child(pref_group_with_desc(
                "Connect custom OpenAI-compatible API endpoints",
                Some(
                    "Configure a custom OpenAI-compatible server with automatic /models discovery.",
                ),
                rows,
            ));
    }

    let tok = boxxy_tokens(kit);
    let providers = boxxy_models::get_providers();
    let mut unconfigured_count = 0usize;
    let mut api_key_rows = Vec::new();
    let mut subscription_rows = Vec::new();

    if boxxy_ai_core::is_chatgpt_oauth_signed_in() {
        subscription_rows.push(pref_info_row(
            "ChatGPT Subscription",
            Some("Signed in via OAuth"),
            "Connected",
            kit,
        ));
    } else {
        unconfigured_count += 1;
    }

    if boxxy_ai_core::is_copilot_oauth_signed_in() {
        subscription_rows.push(pref_info_row(
            "GitHub Copilot",
            Some("Signed in via OAuth"),
            "Connected",
            kit,
        ));
    } else {
        unconfigured_count += 1;
    }

    for prov in &providers {
        if !prov.requires_api_key() || prov.uses_oauth() {
            continue;
        }
        let pname = prov.name();
        let direct = s.api_keys.get(pname).map_or("", String::as_str);
        let env_fb = has_env_fallback(s, pname);
        // Keep row mounted while present in `s.api_keys` (even if temporarily cleared during
        // live editing) OR when backed by an environment variable!
        let is_present = s.api_keys.contains_key(pname) || env_fb;
        if !is_present {
            unconfigured_count += 1;
            continue;
        }

        let slug = sanitize_key_slug(pname);
        if prov.is_subscription() {
            let base = subscription_key_entry_title(pname);
            let title = key_row_title(&base, direct, env_fb);
            subscription_rows.push(build_api_password_row(
                format!("pref-sub-key-{slug}"),
                pname,
                title,
                "Enter subscription key…",
                true,
                controls,
                kit,
                get_controls_opt.as_ref(),
                &on_action,
            ));
        } else {
            let base = format!("{pname} API Key");
            let title = key_row_title(&base, direct, env_fb);
            api_key_rows.push(build_api_password_row(
                format!("pref-api-key-{slug}"),
                pname,
                title,
                "Enter API key…",
                true,
                controls,
                kit,
                get_controls_opt.as_ref(),
                &on_action,
            ));
        }
    }

    // ── 1. Top Card: `Add AI Provider` (no redundant section title) ───────────
    let on_add = on_action.clone();
    let add_sub = if unconfigured_count == 0 {
        "All built-in providers and subscriptions are configured."
    } else {
        "Connect a pay-as-you-go API key or flat-rate subscription."
    };
    let mut add_text = format!(
        "Add AI Provider {add_sub} subscription oauth sign in login chatgpt codex github copilot"
    );
    for prov in &providers {
        add_text.push(' ');
        add_text.push_str(prov.name());
    }
    let add_btn_row = PrefRow::new(
        pref_row_container(labeled_row(
            pref_row_labels("Add AI Provider", Some(add_sub), kit),
            TactileButton::new("pref-add-provider-btn", "Add Provider")
                .icon("boxxy-plus-symbolic")
                .tone(TactileTone::Suggested)
                .disabled(unconfigured_count == 0)
                .build(kit)
                .on_press(move |st: &mut S| {
                    on_add(
                        st,
                        PreferencesAction::SetSubpage(PreferencesSubpage::AddProvider),
                    );
                }),
        )),
        add_text,
    );

    let mut page =
        PrefPage::new(20.0).child(pref_card("pref-group-add-provider", vec![add_btn_row]));

    // ── 2. `API Keys` ─────────────────────────────────────────────────────────
    if !api_key_rows.is_empty() {
        page = page.child(pref_group_with_desc(
            "API Keys",
            Some("Configured pay-as-you-go LLM provider keys."),
            api_key_rows,
        ));
    }

    // ── 3. `Subscriptions` ────────────────────────────────────────────────────
    if !subscription_rows.is_empty() {
        page = page.child(pref_group_with_desc(
            "Subscriptions",
            Some("Active AI and coding subscriptions without per-token API billing."),
            subscription_rows,
        ));
    }

    // ── 4. `Connect custom OpenAI-compatible API endpoints` ───────────────────
    let mut endpoint_rows = Vec::new();
    for (idx, ep) in s.openai_compatible_endpoints.iter().enumerate() {
        if let Some(ref lens) = get_controls_opt {
            let fallback_url = TextEdit::new(&ep.base_url);
            let url_edit = controls
                .custom_ep_url_edits
                .get(&idx)
                .unwrap_or(&fallback_url);
            let l_edit = lens.clone();
            let l_read = lens.clone();
            let on_upd = on_action.clone();
            let on_rem = on_action.clone();
            endpoint_rows.push(PrefRow::new(
                BoxedEntryRow::new_opt(
                    format!("pref-custom-endpoint-{idx}"),
                    format!("{} — Base URL", ep.name),
                    url_edit,
                    move |st: &mut S| l_edit(st).custom_ep_url_edits.get_mut(&idx),
                )
                .placeholder("https://api.example.com/v1")
                .mono(true)
                .on_change(move |st: &mut S, _| {
                    if let Some(url) = l_read(st)
                        .custom_ep_url_edits
                        .get(&idx)
                        .map(|e| e.text.clone())
                    {
                        on_upd(
                            st,
                            PreferencesAction::UpdateCustomEndpointUrl {
                                index: idx,
                                base_url: url,
                            },
                        );
                    }
                })
                .on_delete(format!("Remove {}", ep.name), move |st: &mut S, _| {
                    on_rem(st, PreferencesAction::RemoveCustomEndpoint(idx));
                })
                .build(kit),
                format!("{} Base URL {}", ep.name, ep.base_url),
            ));
        } else {
            endpoint_rows.push(pref_info_row(&ep.name, Some(&ep.base_url), "Custom", kit));
        }
    }

    let on_open_ep = on_action.clone();
    endpoint_rows.push(
        PrefRow::labeled(
            row()
                .key("pref-add-custom-endpoint-row")
                .role("button")
                .label("Add Endpoint…")
                .focusable(true)
                .w_full()
                .min_h(52.0)
                .px(14.0)
                .py(10.0)
                .gap(12.0)
                .items_center()
                .justify_between()
                .fill(Color::TRANSPARENT)
                .hover_fill(tok.window_bg)
                .hover_motion(Anim::INSTANT, Anim::INSTANT)
                .on_press(move |st: &mut S| {
                    on_open_ep(
                        st,
                        PreferencesAction::SetSubpage(PreferencesSubpage::CustomEndpointEditor),
                    );
                })
                .child(pref_row_labels(
                    "Add Endpoint…",
                    Some("Configure a custom OpenAI-compatible server and its models."),
                    kit,
                ))
                .child(boxxy_gpa::icon_el(
                    "boxxy-plus-symbolic",
                    15.0,
                    tok.card_fg.alpha(0.85),
                )),
            "Add Endpoint…",
            Some("Configure a custom OpenAI-compatible server and its models."),
        )
        .keywords("litellm vllm gateway"),
    );

    page = page.child(pref_group(
        "Connect custom OpenAI-compatible API endpoints",
        endpoint_rows,
    ));

    // ── 5. `Enable Web search` (`Tavily API Key` + `Use Native Model Search`) ─
    let tavily_direct = s.api_keys.get("Tavily").map_or("", String::as_str);
    let tavily_env = has_env_fallback(s, "Tavily");
    let tavily_has_any = !tavily_direct.trim().is_empty() || tavily_env;
    let tavily_title = key_row_title("Tavily API Key", tavily_direct, tavily_env);
    let tavily_row = build_api_password_row(
        "pref-tavily-api-key".to_string(),
        "Tavily",
        tavily_title,
        "tvly-…",
        tavily_has_any,
        controls,
        kit,
        get_controls_opt.as_ref(),
        &on_action,
    );
    let on_native = on_action.clone();
    let native_search_row = pref_switch_row(
        "pref-apis-native-search",
        "Use Native Model Search",
        Some("Use built-in search from Gemini, GPT, or Claude instead of external search engines."),
        s.use_native_search,
        kit,
        move |st: &mut S| on_native(st, PreferencesAction::ToggleNativeSearch),
    )
    .keywords("anthropic openai");
    page = page.child(pref_group(
        "Enable Web search",
        vec![tavily_row, native_search_row],
    ));

    // ── 6. `Configure Local Ollama settings` (`Base URL`) ─────────────────────
    let ollama_row = if let Some(ref lens) = get_controls_opt {
        let edit_lens = lens.clone();
        let read_lens = lens.clone();
        let on_url = on_action.clone();
        PrefRow::new(
            BoxedEntryRow::new(
                "pref-ollama-base-url",
                "Base URL",
                &controls.ollama_url_edit,
                move |st: &mut S| &mut edit_lens(st).ollama_url_edit,
            )
            .placeholder("http://localhost:11434")
            .mono(true)
            .on_change(move |st: &mut S, _| {
                let url = read_lens(st).ollama_url_edit.text.clone();
                on_url(st, PreferencesAction::SetOllamaBaseUrl(url));
            })
            .build(kit),
            "Base URL server host",
        )
    } else {
        pref_info_row("Base URL", None, &s.ollama_base_url, kit)
    };
    page = page.child(pref_group(
        "Configure Local Ollama settings",
        vec![ollama_row],
    ));

    // ── 7. `llama.cpp (llama-server)` ─────────────────────────────────────────
    let llamacpp_url_row = if let Some(ref lens) = get_controls_opt {
        let edit_lens = lens.clone();
        let read_lens = lens.clone();
        let on_url = on_action.clone();
        PrefRow::new(
            BoxedEntryRow::new(
                "pref-llamacpp-base-url",
                "Base URL (default: http://localhost:8080/v1)",
                &controls.llamacpp_url_edit,
                move |st: &mut S| &mut edit_lens(st).llamacpp_url_edit,
            )
            .placeholder("http://localhost:8080/v1")
            .mono(true)
            .on_change(move |st: &mut S, _| {
                let url = read_lens(st).llamacpp_url_edit.text.clone();
                on_url(st, PreferencesAction::SetLlamaCppBaseUrl(url));
            })
            .build(kit),
            "Base URL server host router",
        )
    } else {
        pref_info_row(
            "Base URL (default: http://localhost:8080/v1)",
            None,
            if s.llama_cpp_base_url.is_empty() {
                "http://localhost:8080/v1"
            } else {
                &s.llama_cpp_base_url
            },
            kit,
        )
    };
    let llamacpp_direct = s.api_keys.get("llama.cpp").map_or("", String::as_str);
    let llamacpp_env = has_env_fallback(s, "llama.cpp");
    let llamacpp_key_title = key_row_title("API Key (Optional)", llamacpp_direct, llamacpp_env);
    let llamacpp_key_row = build_api_password_row(
        "pref-llamacpp-api-key".to_string(),
        "llama.cpp",
        llamacpp_key_title,
        "Optional bearer token…",
        !llamacpp_direct.trim().is_empty() || llamacpp_env,
        controls,
        kit,
        get_controls_opt.as_ref(),
        &on_action,
    );
    page = page.child(pref_group_with_desc(
        "llama.cpp (llama-server)",
        Some("Connect to a local or remote llama-server instance with automatic model discovery."),
        vec![llamacpp_url_row, llamacpp_key_row],
    ));

    // ── 8. `Models Selection` (`Models Status` activatable row) ───────────────
    let (status_title, status_sub, status_color) = if s.is_models_selection_complete() {
        let custom_count = s.character_models.len();
        let sub = match custom_count {
            0 => "Boxxy Claw is ready to use.".to_string(),
            1 => "Default model and 1 character override ready.".to_string(),
            n => format!("Default model and {n} character overrides ready."),
        };
        ("All Models are set", sub, tok.success_text)
    } else if let Some(broken_default) = s.default_model_broken_reason() {
        (
            "Default model is broken",
            format!("{broken_default} Open Models Selection to choose a new default model."),
            tok.warning_text,
        )
    } else if let Some(broken_secondary) = s.secondary_model_broken_reason() {
        (
            "Models selection needs attention",
            broken_secondary,
            tok.warning_text,
        )
    } else {
        let sub = match s.resolve_model_state(&s.claw_model) {
            ModelConfigState::OllamaOffline => {
                "Ollama is offline. Check that it is running.".to_string()
            }
            ModelConfigState::LlamaCppOffline => {
                "llama.cpp is offline. Check that llama-server is running.".to_string()
            }
            _ => "Open Models Selection to set your default model.".to_string(),
        };
        ("Models selection is incomplete", sub, tok.warning_text)
    };

    let on_models = on_action;
    let models_text = format!("{status_title} {status_sub} status default model claw memories");
    let models_status_row = PrefRow::new(
        row()
            .key("pref-models-status-row")
            .role("button")
            .label(format!("Models Status: {status_title}"))
            .focusable(true)
            .w_full()
            .min_h(52.0)
            .px(14.0)
            .py(10.0)
            .gap(12.0)
            .items_center()
            .justify_between()
            .fill(Color::TRANSPARENT)
            .hover_fill(tok.window_bg)
            .hover_motion(Anim::INSTANT, Anim::INSTANT)
            .on_press(move |st: &mut S| {
                on_models(
                    st,
                    PreferencesAction::HostSignal(PreferencesHostSignal::OpenModelSelection),
                );
            })
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(2.0)
                    .child(
                        text(status_title)
                            .font(type_scale::BODY)
                            .color(status_color)
                            .shrink()
                            .wrap(),
                    )
                    .child(
                        text(status_sub)
                            .font(type_scale::SUBTITLE)
                            .color(tok.card_fg.alpha(0.60))
                            .shrink()
                            .wrap(),
                    ),
            )
            .child(boxxy_gpa::icon_el(
                "boxxy-external-link-symbolic",
                15.0,
                tok.card_fg.alpha(0.85),
            )),
        models_text,
    );

    page.child(pref_group("Models Selection", vec![models_status_row]))
}
