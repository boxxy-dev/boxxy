use super::custom_endpoints::unique_endpoint_name;
use super::*;
use boxxy_themes::build_boxxy_kit;
use rune::{Env, Runtime, el};

fn runtime(settings: Settings) -> Runtime<PreferencesDialogHost> {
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
        (1100.0, 1400.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt
}

fn click(rt: &mut Runtime<PreferencesDialogHost>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
}

fn settings(rt: &Runtime<PreferencesDialogHost>) -> &Settings {
    &rt.state.inner.as_deref().unwrap().settings
}

fn add(name: &str, api_key: &str) -> PreferencesAction {
    PreferencesAction::AddCustomEndpoint {
        name: name.to_string(),
        base_url: "https://gateway.example/v1".to_string(),
        api_key: api_key.to_string(),
    }
}

#[test]
fn a_new_endpoint_is_saved_with_its_key() {
    let mut rt = runtime(Settings::default());
    click(&mut rt, "pref-add-custom-endpoint-row");
    for _ in 0..60 {
        rt.frame(1.0 / 60.0);
    }
    assert!(rt.find("pref-new-endpoint-key").is_some());
    let controls = &mut rt.state.controls;
    controls.new_ep_name_edit = TextEdit::new("Gateway");
    controls.new_ep_key.edit = TextEdit::new(" sk-gateway ");

    // Without a URL nothing is added, and nothing typed is lost.
    rt.frame(1.0 / 60.0);
    click(&mut rt, "pref-add-custom-endpoint-btn");
    assert!(settings(&rt).openai_compatible_endpoints.is_empty());
    assert_eq!(rt.state.controls.new_ep_key.edit.text, " sk-gateway ");

    rt.state.controls.new_ep_url_edit = TextEdit::new("https://gateway.example/v1");
    rt.frame(1.0 / 60.0);
    click(&mut rt, "pref-add-custom-endpoint-btn");
    assert_eq!(settings(&rt).openai_compatible_endpoints[0].name, "Gateway");
    assert_eq!(settings(&rt).get_effective_api_key("Gateway"), "sk-gateway");
    assert!(rt.state.controls.new_ep_key.edit.text.is_empty());
}

#[test]
fn an_endpoint_without_a_key_can_get_one_later() {
    let mut st = PreferencesUiState::new(Settings::default(), Vec::new());
    let _ = st.apply_action(add("Gateway", "  "));
    assert!(!st.settings.api_keys.contains_key("Gateway"));

    let mut rt = runtime(st.settings);
    click(&mut rt, "pref-custom-endpoint-key-0-edit");
    assert!(rt.state.controls.api_key_fields["Gateway"].edit.focused);
    rt.paste("sk-later");
    rt.frame(1.0 / 60.0);
    assert_eq!(settings(&rt).get_effective_api_key("Gateway"), "sk-later");
}

#[test]
fn endpoints_never_share_a_key() {
    let mut st = PreferencesUiState::new(Settings::default(), Vec::new());
    for provider in ["OpenAI", "Tavily"] {
        st.settings
            .api_keys
            .insert(provider.to_string(), "provider-key".to_string());
    }
    for (name, key) in [
        ("Gateway", "first"),
        ("Gateway", "second"),
        ("OpenAI", "third"),
        ("tavily", "fourth"),
    ] {
        let _ = st.apply_action(add(name, key));
    }
    let keys = &st.settings.api_keys;
    for (name, key) in [
        ("Gateway", "first"),
        ("Gateway (1)", "second"),
        ("OpenAI (1)", "third"),
        ("tavily (1)", "fourth"),
        ("OpenAI", "provider-key"),
        ("Tavily", "provider-key"),
    ] {
        assert_eq!(keys[name], key, "{name}");
    }
    assert_eq!(unique_endpoint_name(&st.settings, " "), "Custom Endpoint");

    let _ = st.apply_action(PreferencesAction::RemoveCustomEndpoint(1));
    assert!(!st.settings.api_keys.contains_key("Gateway (1)"));
    assert_eq!(st.settings.api_keys["Gateway"], "first");

    // Older versions allowed the name of a provider. Removing the endpoint keeps its key.
    st.settings.openai_compatible_endpoints[0].name = "OpenAI".to_string();
    let _ = st.apply_action(PreferencesAction::RemoveCustomEndpoint(0));
    assert_eq!(st.settings.api_keys["OpenAI"], "provider-key");
}
