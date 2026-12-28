//! The custom OpenAI-compatible endpoints of the APIs page, and the subpage that adds one.

use boxxy_core_widgets::{
    BoxedEntryRow, BoxedPasswordRow, PasswordFieldState, PillCtaButton, TactileTone,
};
use boxxy_settings::Settings;
use boxxy_themes::boxxy_tokens;
use rune::{Anim, Color, TextEdit, row};
use rune_kit::Kit;

use super::controls::{pref_group, pref_group_with_desc, pref_info_row, pref_row_labels};
use super::page::{PrefGroup, PrefPage, PrefRow};
use super::pages_apis::{build_api_password_row, has_env_fallback, key_row_title};
use super::{PreferencesAction, PreferencesLiveControls, PreferencesSubpage};

/// The names in `Settings::api_keys` that belong to a built-in provider or service.
pub(super) fn provider_key_names() -> Vec<String> {
    let mut names: Vec<String> = boxxy_models::get_providers()
        .iter()
        .map(|p| p.name().to_string())
        .collect();
    names.push("Tavily".to_string());
    names
}

pub(super) fn is_provider_key_name(name: &str) -> bool {
    provider_key_names().iter().any(|n| n == name)
}

/// `desired`, with a number when an endpoint or a built-in provider already has that name.
/// API keys are stored by name, so two of them would share one key.
pub(super) fn unique_endpoint_name(settings: &Settings, desired: &str) -> String {
    let desired = match desired.trim() {
        "" => "Custom Endpoint",
        name => name,
    };
    let mut taken = provider_key_names();
    taken.extend(
        settings
            .openai_compatible_endpoints
            .iter()
            .map(|e| e.name.trim().to_string()),
    );
    let mut unique = desired.to_string();
    let mut counter = 1usize;
    while taken.iter().any(|n| n.eq_ignore_ascii_case(&unique)) {
        unique = format!("{desired} ({counter})");
        counter += 1;
    }
    unique
}

pub(super) fn endpoint_editor_page<S, L>(
    controls: &PreferencesLiveControls,
    kit: &Kit,
    get_controls_opt: Option<L>,
    on_action: impl Fn(&mut S, PreferencesAction) + Clone + 'static,
) -> PrefPage
where
    S: 'static,
    L: for<'a> Fn(&'a mut S) -> &'a mut PreferencesLiveControls + Clone + 'static,
{
    let page = |rows| {
        PrefPage::new(22.0)
            .key("pref-custom-endpoint-subpage")
            .child(pref_group_with_desc(
                "Connect custom OpenAI-compatible API endpoints",
                Some(
                    "Configure a custom OpenAI-compatible server with automatic /models discovery.",
                ),
                rows,
            ))
    };
    let Some(lens) = get_controls_opt else {
        return page(vec![pref_info_row(
            "Custom OpenAI-Compatible Endpoint",
            Some("Configure a custom /v1 gateway"),
            "Read-only",
            kit,
        )]);
    };

    let l_name = lens.clone();
    let l_url = lens.clone();
    let l_key = lens.clone();
    page(vec![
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
            .build(kit),
            "Base URL",
        ),
        PrefRow::new(
            BoxedPasswordRow::from_state(
                "pref-new-endpoint-key",
                "API Key (Optional)",
                &controls.new_ep_key,
                move |st: &mut S| &mut l_key(st).new_ep_key,
            )
            .placeholder("Optional bearer token…")
            .build(kit),
            "API Key (Optional)",
        ),
    ])
    .footer(
        row().w_full().justify_end().items_center().pb(12.0).child(
            PillCtaButton::new("pref-add-custom-endpoint-btn", "Add Endpoint")
                .tone(TactileTone::Suggested)
                .build(kit)
                .on_press(move |st: &mut S| {
                    let c = lens(st);
                    let base_url = c.new_ep_url_edit.text.trim().to_string();
                    if base_url.is_empty() {
                        return;
                    }
                    let name = c.new_ep_name_edit.text.clone();
                    let api_key = c.new_ep_key.edit.text.clone();
                    c.new_ep_name_edit = TextEdit::new("");
                    c.new_ep_key = PasswordFieldState::default();
                    c.new_ep_url_edit = TextEdit::new("");
                    on_action(
                        st,
                        PreferencesAction::AddCustomEndpoint {
                            name,
                            base_url,
                            api_key,
                        },
                    );
                    on_action(st, PreferencesAction::SetSubpage(PreferencesSubpage::None));
                }),
        ),
    )
}

#[allow(clippy::too_many_lines)]
pub(super) fn endpoints_group<S, L>(
    s: &Settings,
    controls: &PreferencesLiveControls,
    kit: &Kit,
    get_controls_opt: Option<&L>,
    on_action: &(impl Fn(&mut S, PreferencesAction) + Clone + 'static),
) -> PrefGroup
where
    S: 'static,
    L: for<'a> Fn(&'a mut S) -> &'a mut PreferencesLiveControls + Clone + 'static,
{
    let tok = boxxy_tokens(kit);
    let mut endpoint_rows = Vec::new();
    for (idx, ep) in s.openai_compatible_endpoints.iter().enumerate() {
        if let Some(lens) = get_controls_opt {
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

        // A name from an old `settings.json` can belong to a provider, which has its own key row.
        if !is_provider_key_name(&ep.name) {
            let direct = s.api_keys.get(&ep.name).map_or("", String::as_str);
            let title = key_row_title(
                &format!("{} — API Key (Optional)", ep.name),
                direct,
                has_env_fallback(s, &ep.name),
            );
            endpoint_rows.push(build_api_password_row(
                format!("pref-custom-endpoint-key-{idx}"),
                &ep.name,
                title,
                "Optional bearer token…",
                false,
                controls,
                kit,
                get_controls_opt,
                on_action,
            ));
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
        .keywords("litellm vllm gateway api key token"),
    );

    pref_group(
        "Connect custom OpenAI-compatible API endpoints",
        endpoint_rows,
    )
}
