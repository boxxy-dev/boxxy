use crate::config::{ModelConfigState, Settings};
use crate::ui_utils::{
    Debouncer, PageHooks, SearchRow, SubpageHeader, VoidCallbackSlot, show_toast,
};
use adw::prelude::*;
use boxxy_ai_core::{refresh_chatgpt_auth_status, refresh_copilot_auth_status};
use gtk4 as gtk;
use gtk4::glib;
use libadwaita as adw;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

mod catalog_provider_dialog;
mod oauth_rows;
mod openai_compat_dialog;

use catalog_provider_dialog::subscription_key_entry_title;
use oauth_rows::{OAuthProviderKind, build_connected_oauth_row};

#[derive(Clone, PartialEq, Eq)]
struct ProvidersSignature {
    api_keys: Vec<(String, String, bool)>,
    oauth: Vec<(&'static str, bool, bool, String)>,
    sub_keys: Vec<(String, String, bool)>,
}

fn compute_providers_signature(s: &Settings) -> ProvidersSignature {
    let providers = boxxy_model_selection::get_providers();
    let mut api_keys = Vec::new();
    let mut sub_keys = Vec::new();

    for p in providers {
        if !p.requires_api_key() || p.uses_oauth() {
            continue;
        }
        let name = p.name().to_string();
        let effective = s.get_effective_api_key(&name);
        if effective.is_empty() {
            continue;
        }
        let direct = s.api_keys.get(&name).cloned().unwrap_or_default();
        let from_env = direct.trim().is_empty();
        if p.is_subscription() {
            sub_keys.push((name, direct, from_env));
        } else {
            api_keys.push((name, direct, from_env));
        }
    }

    let oauth = OAuthProviderKind::ALL
        .into_iter()
        .map(|k| {
            (
                k.provider_name(),
                k.is_signed_in(),
                k.is_from_env(),
                k.format_subtitle(),
            )
        })
        .collect();

    ProvidersSignature {
        api_keys,
        oauth,
        sub_keys,
    }
}

fn tag_status_title_label_once(widget: &gtk::Widget, title: &str) -> bool {
    if let Some(label) = widget.downcast_ref::<gtk::Label>()
        && label.text() == title
    {
        label.add_css_class("status-title");
        return true;
    }
    let mut child = widget.first_child();
    while let Some(c) = child {
        if tag_status_title_label_once(&c, title) {
            return true;
        }
        child = c.next_sibling();
    }
    false
}

fn make_unique_endpoint_name(
    endpoints: &[boxxy_model_selection::OpenAiCompatibleEndpoint],
    desired: &str,
    skip_index: Option<usize>,
) -> String {
    let base = desired.trim();
    let base = if base.is_empty() {
        "Custom Endpoint"
    } else {
        base
    };
    let mut candidate = base.to_string();
    let mut counter = 1usize;
    while endpoints
        .iter()
        .enumerate()
        .any(|(i, ep)| Some(i) != skip_index && ep.name == candidate)
    {
        candidate = format!("{base} ({counter})");
        counter += 1;
    }
    candidate
}

#[allow(clippy::too_many_arguments)]
fn build_configured_key_row(
    prov_name: &str,
    base_title: &str,
    direct_key: &str,
    has_env_fallback: bool,
    toast_anchor: &adw::PreferencesGroup,
    last_sig_inner: &Rc<RefCell<Option<ProvidersSignature>>>,
    update_status: &Rc<dyn Fn(&Settings)>,
    render_ref: &VoidCallbackSlot,
) -> (String, adw::PasswordEntryRow) {
    let title = if direct_key.trim().is_empty() && has_env_fallback {
        format!("{base_title} (Set from environment)")
    } else {
        base_title.to_string()
    };

    let row = adw::PasswordEntryRow::builder()
        .use_markup(false)
        .title(&title)
        .build();
    row.set_text(direct_key);

    let debouncer = Debouncer::new();
    debouncer.bind_flush_lifecycle(&row);
    {
        let prov_name_inner = prov_name.to_string();
        let base_title_owned = base_title.to_string();
        let update_status_inner = Rc::clone(update_status);
        let row_clone = row.clone();
        let last_sig_edit = last_sig_inner.clone();
        let debouncer_edit = debouncer.clone();
        row.connect_changed(move |entry| {
            let new_val = entry.text().to_string();
            if new_val.trim().is_empty() && has_env_fallback {
                row_clone.set_title(&format!("{base_title_owned} (Set from environment)"));
            } else {
                row_clone.set_title(&base_title_owned);
            }

            let prov_save = prov_name_inner.clone();
            let update_status_save = Rc::clone(&update_status_inner);
            let last_sig_save = last_sig_edit.clone();
            debouncer_edit.schedule(Duration::from_millis(250), move || {
                // Do NOT call check_and_unset_invalid_models() on text edits so
                // clearing/pasting a rotated key never wipes claw_model/memory_model.
                let updated = Settings::update(|s| {
                    s.api_keys.insert(prov_save.clone(), new_val.clone());
                });
                *last_sig_save.borrow_mut() = Some(compute_providers_signature(&updated));
                update_status_save(&updated);
            });
        });
    }
    {
        let debouncer_act = debouncer;
        row.connect_entry_activated(move |_| debouncer_act.flush());
    }

    let del_btn = gtk::Button::builder()
        .icon_name("user-trash-symbolic")
        .valign(gtk::Align::Center)
        .css_classes(["flat", "destructive-action"])
        .tooltip_text("Remove provider")
        .build();
    {
        let render_ref_inner = render_ref.clone();
        let update_status_inner = Rc::clone(update_status);
        let prov_name_del = prov_name.to_string();
        let anchor = toast_anchor.clone();
        del_btn.connect_clicked(move |_| {
            let was_default_broken = Settings::load().default_model_broken_reason().is_some();
            Settings::remove_env_api_key(&prov_name_del);
            let mut reverted_count = 0usize;
            let updated = Settings::update(|s| {
                s.api_keys.remove(&prov_name_del);
                reverted_count = s.revert_non_default_invalid_models();
            });
            update_status_inner(&updated);
            if !was_default_broken
                && let Some(reason) = updated.default_model_broken_reason()
            {
                show_toast(&anchor, &format!("Default model is broken: {reason}"));
            } else if reverted_count > 0 {
                show_toast(
                    &anchor,
                    &format!(
                        "{prov_name_del} removed — {reverted_count} character override(s) reverted to default model."
                    ),
                );
            }
            let render_ref_idle = render_ref_inner.clone();
            glib::idle_add_local_once(move || {
                if let Some(render) = render_ref_idle.borrow().as_ref() {
                    render();
                }
            });
        });
    }
    row.add_suffix(&del_btn);

    let extra = match prov_name {
        "Moonshot" => " kimi",
        "xAI" => " grok",
        "Z.ai" | "Z.ai Coding Plan" => " zai glm zhipu coding plan subscription",
        "OpenCode Go" => " opencode go subscription",
        _ => "",
    };
    let haystack = format!("{}{} api key", prov_name.to_lowercase(), extra);
    (haystack, row)
}

#[allow(clippy::too_many_lines)]
pub(crate) fn setup_apis_page(builder: &gtk::Builder) -> PageHooks {
    let apis_stack: gtk::Stack = builder.object("apis_stack").unwrap();
    let page_apis: adw::PreferencesPage = builder.object("page_apis").unwrap();
    let subpage_header = SubpageHeader::from_builder(builder);
    let page_openai_compat_editor: adw::PreferencesPage =
        builder.object("page_openai_compat_editor").unwrap();
    let page_catalog_provider_editor: adw::PreferencesPage =
        builder.object("page_catalog_provider_editor").unwrap();
    let group_add_provider: adw::PreferencesGroup = builder.object("group_add_provider").unwrap();
    let dynamic_apis_group: adw::PreferencesGroup = builder.object("dynamic_apis_group").unwrap();
    let group_subscriptions: adw::PreferencesGroup = builder.object("group_subscriptions").unwrap();
    let add_catalog_provider_row: adw::ActionRow =
        builder.object("add_catalog_provider_row").unwrap();
    let add_catalog_provider_btn: gtk::Button =
        builder.object("add_catalog_provider_btn").unwrap();
    let group_openai_compatible: adw::PreferencesGroup =
        builder.object("group_openai_compatible").unwrap();
    let add_openai_compat_row: adw::ActionRow = builder.object("add_openai_compat_row").unwrap();
    let group_search_engines: adw::PreferencesGroup =
        builder.object("group_search_engines").unwrap();

    let editor_page = openai_compat_dialog::OpenAiCompatEditorPage::new(
        &page_openai_compat_editor,
        &apis_stack,
        &subpage_header,
    );
    let catalog_editor_page = catalog_provider_dialog::CatalogProviderEditorPage::new(
        &page_catalog_provider_editor,
        &apis_stack,
        &subpage_header,
    );
    let tavily_api_key_entry: adw::PasswordEntryRow =
        builder.object("tavily_api_key_entry").unwrap();
    let native_search_switch: adw::SwitchRow = builder.object("native_search_switch").unwrap();
    let ollama_base_url_entry: adw::EntryRow = builder.object("ollama_base_url_entry").unwrap();
    let group_ollama_api: adw::PreferencesGroup = builder.object("group_ollama_api").unwrap();
    let llamacpp_base_url_entry: adw::EntryRow = builder.object("llamacpp_base_url_entry").unwrap();
    let llamacpp_api_key_entry: adw::PasswordEntryRow =
        builder.object("llamacpp_api_key_entry").unwrap();
    let group_llamacpp_api: adw::PreferencesGroup = builder.object("group_llamacpp_api").unwrap();
    let group_model_status: adw::PreferencesGroup = builder.object("group_model_status").unwrap();
    let model_status_row: adw::ActionRow = builder.object("model_status_row").unwrap();

    // Tag the internal title label once on construction so `.model-status-*/.status-title` CSS applies
    model_status_row.set_use_markup(false);
    let _ = tag_status_title_label_once(model_status_row.upcast_ref(), "Models Status");

    let is_syncing = Rc::new(Cell::new(false));
    let active_search_query: Rc<RefCell<String>> = Rc::new(RefCell::new(String::new()));
    let initial = Settings::load();

    let update_model_status: Rc<dyn Fn(&Settings)> = {
        let row = model_status_row.clone();
        Rc::new(move |s: &Settings| {
            let is_complete = s.is_models_selection_complete();
            if is_complete {
                row.set_title("All Models are set");
                let custom_count = s.character_models.len();
                let subtitle = match custom_count {
                    0 => "Boxxy Claw is ready to use.".to_string(),
                    1 => "Default model and 1 character override ready.".to_string(),
                    n => format!("Default model and {n} character overrides ready."),
                };
                row.set_subtitle(&subtitle);
                row.remove_css_class("model-status-warning");
                row.add_css_class("model-status-success");
            } else if let Some(broken_default) = s.default_model_broken_reason() {
                row.set_title("Default model is broken");
                row.set_subtitle(&format!(
                    "{broken_default} Open Models Selection to choose a new default model."
                ));
                row.remove_css_class("model-status-success");
                row.add_css_class("model-status-warning");
            } else if let Some(broken_secondary) = s.secondary_model_broken_reason() {
                row.set_title("Models selection needs attention");
                row.set_subtitle(&broken_secondary);
                row.remove_css_class("model-status-success");
                row.add_css_class("model-status-warning");
            } else {
                row.set_title("Models selection is incomplete");
                let subtitle = match s.resolve_model_state(&s.claw_model) {
                    ModelConfigState::OllamaOffline => {
                        "Ollama is offline. Check that it is running.".to_string()
                    }
                    ModelConfigState::LlamaCppOffline => {
                        "llama.cpp is offline. Check that llama-server is running.".to_string()
                    }
                    _ => "Open Models Selection to set your default model.".to_string(),
                };
                row.set_subtitle(&subtitle);
                row.remove_css_class("model-status-success");
                row.add_css_class("model-status-warning");
            }
        })
    };
    update_model_status(&initial);

    // --- Configured API Keys & Active Subscriptions Management ---
    let catalog_added_rows: Rc<RefCell<Vec<(String, adw::PasswordEntryRow)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let subscription_added_rows: Rc<RefCell<Vec<(String, gtk::Widget, bool)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let last_providers_sig: Rc<RefCell<Option<ProvidersSignature>>> = Rc::new(RefCell::new(None));
    let render_catalog_list: VoidCallbackSlot = Rc::new(RefCell::new(None));

    let render_catalog_impl: Rc<dyn Fn()> = {
        let api_group = dynamic_apis_group.clone();
        let sub_group = group_subscriptions.clone();
        let add_row = add_catalog_provider_row.clone();
        let add_btn = add_catalog_provider_btn.clone();
        let api_rows_inner = catalog_added_rows.clone();
        let sub_rows_inner = subscription_added_rows.clone();
        let last_sig_inner = last_providers_sig.clone();
        let render_ref = render_catalog_list.clone();
        let update_status = update_model_status.clone();
        let query_ref = active_search_query.clone();

        Rc::new(move || {
            for (_, row) in api_rows_inner.borrow_mut().drain(..) {
                api_group.remove(&row);
            }
            for (_, widget, _) in sub_rows_inner.borrow_mut().drain(..) {
                sub_group.remove(&widget);
            }

            let current = Settings::load();
            *last_sig_inner.borrow_mut() = Some(compute_providers_signature(&current));

            let providers = boxxy_model_selection::get_providers();
            let mut unconfigured_count = 0usize;

            let mut new_api_rows = Vec::new();
            let mut new_sub_rows: Vec<(String, gtk::Widget, bool)> = Vec::new();

            // 1. Connected OAuth Subscriptions (ChatGPT, GitHub Copilot)
            for kind in OAuthProviderKind::ALL {
                if kind.is_signed_in() {
                    let render_after_signout: Rc<dyn Fn()> = {
                        let render_ref = render_ref.clone();
                        Rc::new(move || {
                            if let Some(render) = render_ref.borrow().as_ref() {
                                render();
                            }
                        })
                    };
                    let row = build_connected_oauth_row(
                        kind,
                        &sub_group,
                        &update_status,
                        &render_after_signout,
                    );
                    sub_group.add(&row);
                    new_sub_rows.push((
                        kind.search_haystack().to_string(),
                        row.upcast::<gtk::Widget>(),
                        false,
                    ));
                } else {
                    unconfigured_count += 1;
                }
            }

            // 2. Configured API-Key Providers & Key-Based Subscriptions (OpenCode Go, Z.ai Coding Plan)
            for prov in &providers {
                if !prov.requires_api_key() || prov.uses_oauth() {
                    continue;
                }

                let prov_name = prov.name().to_string();
                let direct_key = current
                    .api_keys
                    .get(&prov_name)
                    .cloned()
                    .unwrap_or_default();
                let effective_key = current.get_effective_api_key(&prov_name);

                if effective_key.is_empty() {
                    unconfigured_count += 1;
                    continue;
                }

                let has_env_fallback = {
                    let mut probe = (*current).clone();
                    probe.api_keys.remove(&prov_name);
                    !probe.get_effective_api_key(&prov_name).is_empty()
                };

                if prov.is_subscription() {
                    let base_title = subscription_key_entry_title(&prov_name);
                    let (haystack, row) = build_configured_key_row(
                        &prov_name,
                        &base_title,
                        &direct_key,
                        has_env_fallback,
                        &sub_group,
                        &last_sig_inner,
                        &update_status,
                        &render_ref,
                    );
                    sub_group.add(&row);
                    new_sub_rows.push((haystack, row.upcast::<gtk::Widget>(), true));
                } else {
                    let base_title = format!("{prov_name} API Key");
                    let (haystack, row) = build_configured_key_row(
                        &prov_name,
                        &base_title,
                        &direct_key,
                        has_env_fallback,
                        &api_group,
                        &last_sig_inner,
                        &update_status,
                        &render_ref,
                    );
                    api_group.add(&row);
                    new_api_rows.push((haystack, row));
                }
            }

            let q = query_ref.borrow().clone();
            let mut any_sub_visible = false;
            for (haystack, widget, _) in &new_sub_rows {
                let m = q.is_empty() || haystack.contains(&q);
                widget.set_visible(m);
                if m {
                    any_sub_visible = true;
                }
            }
            sub_group.set_visible(!new_sub_rows.is_empty() && any_sub_visible);

            let mut any_api_visible = false;
            for (haystack, row) in &new_api_rows {
                let m = q.is_empty() || haystack.contains(&q);
                row.set_visible(m);
                if m {
                    any_api_visible = true;
                }
            }
            api_group.set_visible(!new_api_rows.is_empty() && any_api_visible);

            *api_rows_inner.borrow_mut() = new_api_rows;
            *sub_rows_inner.borrow_mut() = new_sub_rows;

            if unconfigured_count == 0 {
                add_row.set_sensitive(false);
                add_btn.set_sensitive(false);
                add_row.set_subtitle("All built-in providers and subscriptions are configured.");
            } else {
                add_row.set_sensitive(true);
                add_btn.set_sensitive(true);
                add_row.set_subtitle("Connect a pay-as-you-go API key or flat-rate subscription.");
            }
        })
    };
    *render_catalog_list.borrow_mut() = Some(render_catalog_impl.clone());
    render_catalog_impl();

    // Refresh OAuth status from disk whenever the APIs page is mapped.
    {
        let render_on_map = render_catalog_impl.clone();
        let last_sig_map = last_providers_sig.clone();
        let update_status_map = update_model_status.clone();
        page_apis.connect_map(move |_| {
            let render_inner = render_on_map.clone();
            let last_sig_inner = last_sig_map.clone();
            let update_inner = update_status_map.clone();
            glib::spawn_future_local(async move {
                let _ = tokio::task::spawn_blocking(|| {
                    let _ = refresh_chatgpt_auth_status();
                    let _ = refresh_copilot_auth_status();
                })
                .await;
                let s = Settings::load();
                update_inner(&s);
                if *last_sig_inner.borrow() != Some(compute_providers_signature(&s)) {
                    render_inner();
                }
            });
        });
    }

    {
        let render_ref = render_catalog_list;
        let update_status = update_model_status.clone();
        add_catalog_provider_btn.connect_clicked(move |_| {
            let s = Settings::load();
            let providers = boxxy_model_selection::get_providers();

            let mut unconfigured_api = Vec::new();
            let mut unconfigured_sub_keys = Vec::new();
            for p in providers {
                if !p.requires_api_key() || p.uses_oauth() {
                    continue;
                }
                if s.get_effective_api_key(p.name()).is_empty() {
                    if p.is_subscription() {
                        unconfigured_sub_keys.push(p.name().to_string());
                    } else {
                        unconfigured_api.push(p.name().to_string());
                    }
                }
            }

            let unconfigured_oauth: Vec<OAuthProviderKind> = OAuthProviderKind::ALL
                .into_iter()
                .filter(|k| !k.is_signed_in())
                .collect();

            if unconfigured_api.is_empty()
                && unconfigured_oauth.is_empty()
                && unconfigured_sub_keys.is_empty()
            {
                return;
            }

            let render_ref_add = render_ref.clone();
            let update_status_add = update_status.clone();
            let render_ref_oauth = render_ref.clone();
            let update_status_oauth = update_status.clone();

            catalog_editor_page.open_editor(
                unconfigured_api,
                unconfigured_oauth,
                unconfigured_sub_keys,
                move |provider_name, key| {
                    let updated = Settings::update(|s| {
                        s.api_keys.insert(provider_name.clone(), key.clone());
                    });
                    update_status_add(&updated);
                    let render_ref_idle = render_ref_add.clone();
                    glib::idle_add_local_once(move || {
                        if let Some(render) = render_ref_idle.borrow().as_ref() {
                            render();
                        }
                    });
                },
                move || {
                    let current = Settings::load();
                    update_status_oauth(&current);
                    let render_ref_idle = render_ref_oauth.clone();
                    glib::idle_add_local_once(move || {
                        if let Some(render) = render_ref_idle.borrow().as_ref() {
                            render();
                        }
                    });
                },
            );
        });
    }

    // --- OpenAI-Compatible Endpoints Management ---
    let compat_added_rows: Rc<RefCell<Vec<(String, adw::ActionRow)>>> =
        Rc::new(RefCell::new(Vec::new()));
    let last_endpoints: Rc<RefCell<Vec<boxxy_model_selection::OpenAiCompatibleEndpoint>>> =
        Rc::new(RefCell::new(Vec::new()));
    let render_compat_list: VoidCallbackSlot = Rc::new(RefCell::new(None));

    let render_compat_impl: Rc<dyn Fn()> = {
        let group = group_openai_compatible.clone();
        let added_rows_inner = compat_added_rows.clone();
        let last_ep_inner = last_endpoints.clone();
        let render_ref = render_compat_list.clone();
        let update_status = update_model_status.clone();
        let editor_page = editor_page.clone();

        Rc::new(move || {
            let mut rows_vec = added_rows_inner.borrow_mut();
            for (_, row) in rows_vec.drain(..) {
                group.remove(&row);
            }

            let endpoints = Settings::load().openai_compatible_endpoints.clone();
            last_ep_inner.borrow_mut().clone_from(&endpoints);

            for (idx, ep) in endpoints.into_iter().enumerate() {
                let model_count = ep.models.len();
                let models_summary = if ep.auto_discover_models && model_count == 0 {
                    "Auto-discover (/models)".to_string()
                } else if ep.auto_discover_models {
                    format!(
                        "Auto-discover + {} {}",
                        model_count,
                        if model_count == 1 {
                            "override"
                        } else {
                            "overrides"
                        }
                    )
                } else {
                    format!(
                        "{} {}",
                        model_count,
                        if model_count == 1 { "model" } else { "models" }
                    )
                };
                let cost_badge = if ep.zero_cost {
                    " • Free/Subscription"
                } else {
                    ""
                };
                let subtitle = format!("{} • {}{}", ep.base_url, models_summary, cost_badge);
                let model_ids: Vec<&str> = ep.models.iter().map(|m| m.id.as_str()).collect();
                let haystack =
                    format!("{} {} {}", ep.name, ep.base_url, model_ids.join(" ")).to_lowercase();

                let row = adw::ActionRow::new();
                row.set_use_markup(false);
                row.set_title(&ep.name);
                row.set_subtitle(&subtitle);

                let switch = gtk::Switch::builder()
                    .active(ep.enabled)
                    .valign(gtk::Align::Center)
                    .build();

                {
                    let update_status_inner = update_status.clone();
                    let ep_name = ep.name.clone();
                    let last_ep_sw = last_ep_inner.clone();
                    let toast_anchor = group.clone();
                    switch.connect_active_notify(move |sw| {
                        let active = sw.is_active();
                        let was_default_broken =
                            Settings::load().default_model_broken_reason().is_some();
                        let updated = Settings::update(|s| {
                            if let Some(target) = s
                                .openai_compatible_endpoints
                                .iter_mut()
                                .find(|e| e.name == ep_name)
                                && target.enabled != active
                            {
                                target.enabled = active;
                            }
                        });
                        last_ep_sw
                            .borrow_mut()
                            .clone_from(&updated.openai_compatible_endpoints);
                        update_status_inner(&updated);
                        if !active
                            && !was_default_broken
                            && let Some(reason) = updated.default_model_broken_reason()
                        {
                            show_toast(
                                &toast_anchor,
                                &format!("Default model is broken: {reason}"),
                            );
                        }
                    });
                }
                row.add_suffix(&switch);

                let edit_btn = gtk::Button::builder()
                    .icon_name("document-edit-symbolic")
                    .valign(gtk::Align::Center)
                    .tooltip_text("Edit endpoint")
                    .css_classes(["flat"])
                    .build();
                {
                    let ep_clone = ep.clone();
                    let old_name = ep.name.clone();
                    let render_ref_inner = render_ref.clone();
                    let update_status_inner = update_status.clone();
                    let editor_page_edit = editor_page.clone();

                    edit_btn.connect_clicked(move |_| {
                        let initial_key = Settings::load()
                            .api_keys
                            .get(&old_name)
                            .cloned()
                            .unwrap_or_default();
                        let old_name_clone = old_name.clone();
                        let render_ref_inner2 = render_ref_inner.clone();
                        let update_status_inner2 = update_status_inner.clone();

                        editor_page_edit.open_editor(
                            Some(&ep_clone),
                            &initial_key,
                            move |mut new_ep, new_key| {
                                let updated = Settings::update(|s| {
                                    new_ep.name = make_unique_endpoint_name(
                                        &s.openai_compatible_endpoints,
                                        &new_ep.name,
                                        Some(idx),
                                    );
                                    if old_name_clone != new_ep.name {
                                        s.api_keys.remove(&old_name_clone);
                                        for slot in [&mut s.claw_model, &mut s.memory_model] {
                                            if let Some(
                                                boxxy_model_selection::ModelProvider::OpenAiCompatible {
                                                    provider_name,
                                                    ..
                                                },
                                            ) = slot
                                                && *provider_name == old_name_clone
                                            {
                                                provider_name.clone_from(&new_ep.name);
                                            }
                                        }
                                        for mp in s.character_models.values_mut() {
                                            if let boxxy_model_selection::ModelProvider::OpenAiCompatible {
                                                provider_name,
                                                ..
                                            } = mp
                                                && *provider_name == old_name_clone
                                            {
                                                provider_name.clone_from(&new_ep.name);
                                            }
                                        }
                                    }
                                    if new_key.trim().is_empty() {
                                        s.api_keys.remove(&new_ep.name);
                                    } else {
                                        s.api_keys.insert(new_ep.name.clone(), new_key.clone());
                                    }
                                    if idx < s.openai_compatible_endpoints.len() {
                                        s.openai_compatible_endpoints[idx] = new_ep.clone();
                                    }
                                    s.sanitize_unconfigured_models();
                                });
                                update_status_inner2(&updated);
                                let render_ref_idle = render_ref_inner2.clone();
                                glib::idle_add_local_once(move || {
                                    if let Some(render) = render_ref_idle.borrow().as_ref() {
                                        render();
                                    }
                                });
                            },
                        );
                    });
                }
                row.add_suffix(&edit_btn);

                let del_btn = gtk::Button::builder()
                    .icon_name("user-trash-symbolic")
                    .valign(gtk::Align::Center)
                    .tooltip_text("Remove endpoint")
                    .css_classes(["flat", "destructive-action"])
                    .build();
                {
                    let render_ref_inner = render_ref.clone();
                    let update_status_inner = update_status.clone();
                    let ep_name = ep.name.clone();
                    let toast_anchor = group.clone();
                    del_btn.connect_clicked(move |_| {
                        let was_default_broken =
                            Settings::load().default_model_broken_reason().is_some();
                        let mut reverted_count = 0usize;
                        let updated = Settings::update(|s| {
                            if idx < s.openai_compatible_endpoints.len() {
                                s.openai_compatible_endpoints.remove(idx);
                            }
                            s.api_keys.remove(&ep_name);
                            reverted_count = s.revert_non_default_invalid_models();
                        });
                        update_status_inner(&updated);
                        if !was_default_broken
                            && let Some(reason) = updated.default_model_broken_reason()
                        {
                            show_toast(
                                &toast_anchor,
                                &format!("Default model is broken: {reason}"),
                            );
                        } else if reverted_count > 0 {
                            show_toast(
                                &toast_anchor,
                                &format!(
                                    "{ep_name} removed — {reverted_count} character override(s) reverted to default model."
                                ),
                            );
                        }
                        let render_ref_idle = render_ref_inner.clone();
                        glib::idle_add_local_once(move || {
                            if let Some(render) = render_ref_idle.borrow().as_ref() {
                                render();
                            }
                        });
                    });
                }
                row.add_suffix(&del_btn);

                group.add(&row);
                rows_vec.push((haystack, row));
            }
        })
    };
    *render_compat_list.borrow_mut() = Some(render_compat_impl.clone());
    render_compat_impl();

    {
        let render_ref = render_compat_list;
        let update_status = update_model_status.clone();
        let editor_page_add = editor_page;
        add_openai_compat_row.connect_activated(move |_| {
            let render_ref_inner = render_ref.clone();
            let update_status_inner = update_status.clone();

            editor_page_add.open_editor(None, "", move |mut new_ep, key| {
                let updated = Settings::update(|s| {
                    new_ep.name = make_unique_endpoint_name(
                        &s.openai_compatible_endpoints,
                        &new_ep.name,
                        None,
                    );
                    if !key.trim().is_empty() {
                        s.api_keys.insert(new_ep.name.clone(), key.clone());
                    }
                    s.openai_compatible_endpoints.push(new_ep.clone());
                });
                update_status_inner(&updated);
                let render_ref_idle = render_ref_inner.clone();
                glib::idle_add_local_once(move || {
                    if let Some(render) = render_ref_idle.borrow().as_ref() {
                        render();
                    }
                });
            });
        });
    }

    let update_tavily_title = |entry: &adw::PasswordEntryRow, s: &Settings, direct_text: &str| {
        let has_env_fallback = {
            let mut probe = s.clone();
            probe.api_keys.remove("Tavily");
            !probe.get_effective_api_key("Tavily").trim().is_empty()
        };
        let desired = if direct_text.trim().is_empty() && has_env_fallback {
            "Tavily API Key (Set from environment)"
        } else {
            "Tavily API Key"
        };
        if entry.title().as_str() != desired {
            entry.set_title(desired);
        }
    };

    let initial_tavily = initial.api_keys.get("Tavily").cloned().unwrap_or_default();
    tavily_api_key_entry.set_text(&initial_tavily);
    update_tavily_title(&tavily_api_key_entry, &initial, &initial_tavily);
    let tavily_debouncer = Debouncer::new();
    tavily_debouncer.bind_flush_lifecycle(&tavily_api_key_entry);
    {
        let is_syncing = is_syncing.clone();
        let debouncer = tavily_debouncer.clone();
        tavily_api_key_entry.connect_changed(move |entry| {
            if is_syncing.get() {
                return;
            }
            let new_val = entry.text().to_string();
            let snap = Settings::load();
            update_tavily_title(entry, &snap, &new_val);
            debouncer.schedule(Duration::from_millis(250), move || {
                Settings::update(|s| {
                    s.api_keys.insert("Tavily".to_string(), new_val.clone());
                });
            });
        });
    }
    tavily_api_key_entry.connect_entry_activated(move |_| tavily_debouncer.flush());

    native_search_switch.set_active(initial.use_native_search);
    {
        let is_syncing = is_syncing.clone();
        native_search_switch.connect_active_notify(move |row| {
            if is_syncing.get() {
                return;
            }
            let active = row.is_active();
            Settings::update(|s| {
                s.use_native_search = active;
            });
        });
    }

    ollama_base_url_entry.set_text(&initial.ollama_base_url);
    let ollama_debouncer = Debouncer::new();
    ollama_debouncer.bind_flush_lifecycle(&ollama_base_url_entry);
    {
        let is_syncing = is_syncing.clone();
        let debouncer = ollama_debouncer.clone();
        ollama_base_url_entry.connect_changed(move |entry| {
            if is_syncing.get() {
                return;
            }
            let new_url = entry.text().to_string();
            debouncer.schedule(Duration::from_millis(250), move || {
                Settings::update(|s| {
                    s.ollama_base_url.clone_from(&new_url);
                });
            });
        });
    }
    ollama_base_url_entry.connect_entry_activated(move |_| ollama_debouncer.flush());

    let update_llamacpp_url_title = |entry: &adw::EntryRow, direct_text: &str| {
        let env_url = boxxy_sys_utils::env::llamacpp_api_base_url();
        let desired = match env_url {
            Some(ref url) if direct_text.trim().is_empty() => {
                format!("Base URL (Set from environment: {url})")
            }
            _ => "Base URL (default: http://localhost:8080/v1)".to_string(),
        };
        if entry.title().as_str() != desired {
            entry.set_title(&desired);
        }
    };

    let update_llamacpp_key_title =
        |entry: &adw::PasswordEntryRow, s: &Settings, direct_text: &str| {
            let has_env_fallback = {
                let mut probe = s.clone();
                probe.api_keys.remove("llama.cpp");
                !probe.get_effective_api_key("llama.cpp").trim().is_empty()
            };
            let desired = if direct_text.trim().is_empty() && has_env_fallback {
                "API Key (Optional - set from environment)"
            } else {
                "API Key (Optional)"
            };
            if entry.title().as_str() != desired {
                entry.set_title(desired);
            }
        };

    llamacpp_base_url_entry.set_text(&initial.llama_cpp_base_url);
    update_llamacpp_url_title(&llamacpp_base_url_entry, &initial.llama_cpp_base_url);
    let llamacpp_url_debouncer = Debouncer::new();
    llamacpp_url_debouncer.bind_flush_lifecycle(&llamacpp_base_url_entry);
    {
        let is_syncing = is_syncing.clone();
        let debouncer = llamacpp_url_debouncer.clone();
        llamacpp_base_url_entry.connect_changed(move |entry| {
            if is_syncing.get() {
                return;
            }
            let new_url = entry.text().to_string();
            update_llamacpp_url_title(entry, &new_url);
            debouncer.schedule(Duration::from_millis(250), move || {
                Settings::update(|s| {
                    s.llama_cpp_base_url.clone_from(&new_url);
                });
            });
        });
    }
    llamacpp_base_url_entry.connect_entry_activated(move |_| llamacpp_url_debouncer.flush());

    let initial_llamacpp_key = initial
        .api_keys
        .get("llama.cpp")
        .cloned()
        .unwrap_or_default();
    llamacpp_api_key_entry.set_text(&initial_llamacpp_key);
    update_llamacpp_key_title(&llamacpp_api_key_entry, &initial, &initial_llamacpp_key);
    let llamacpp_key_debouncer = Debouncer::new();
    llamacpp_key_debouncer.bind_flush_lifecycle(&llamacpp_api_key_entry);
    {
        let is_syncing = is_syncing.clone();
        let debouncer = llamacpp_key_debouncer.clone();
        llamacpp_api_key_entry.connect_changed(move |entry| {
            if is_syncing.get() {
                return;
            }
            let new_val = entry.text().to_string();
            let snap = Settings::load();
            update_llamacpp_key_title(entry, &snap, &new_val);
            debouncer.schedule(Duration::from_millis(250), move || {
                Settings::update(|s| {
                    if new_val.trim().is_empty() {
                        s.api_keys.remove("llama.cpp");
                    } else {
                        s.api_keys.insert("llama.cpp".to_string(), new_val.clone());
                    }
                });
            });
        });
    }
    llamacpp_api_key_entry.connect_entry_activated(move |_| llamacpp_key_debouncer.flush());

    let s_add_cat = SearchRow::new(
        &add_catalog_provider_row,
        "add provider catalog api key subscription subscriptions oauth sign in login device code gemini anthropic claude openai openrouter deepseek moonshot kimi xai grok zai glm zhipu coding plan mistral codestral minimax groq opencode zen go chatgpt codex github copilot",
    );
    let s_models = SearchRow::new(
        &model_status_row,
        "open models selection ai claw memories status chatgpt codex github copilot openai openrouter opencode zai llama cpp",
    );
    let s_add_compat = SearchRow::new(
        &add_openai_compat_row,
        "openai compatible endpoints opencode zen go litellm vllm llamacpp custom base url model auto discover",
    );
    let s_ollama = SearchRow::new(&ollama_base_url_entry, "base url ollama local");
    let s_llamacpp_url = SearchRow::new(
        &llamacpp_base_url_entry,
        "llama cpp llama-server local remote router base url api key",
    );
    let s_llamacpp_key = SearchRow::new(
        &llamacpp_api_key_entry,
        "llama cpp llama-server local remote router base url api key",
    );
    let s_tavily = SearchRow::new(&tavily_api_key_entry, "tavily api key search engines");
    let s_native = SearchRow::new(
        &native_search_switch,
        "use native model search engines built in gemini gpt chatgpt claude anthropic openai",
    );

    let catalog_rows_sync = catalog_added_rows.clone();
    let sub_rows_sync = subscription_added_rows.clone();
    let tavily_sync = tavily_api_key_entry;
    let native_sync = native_search_switch;
    let ollama_sync = ollama_base_url_entry;
    let llamacpp_url_sync = llamacpp_base_url_entry;
    let llamacpp_key_sync = llamacpp_api_key_entry;

    let sync = Box::new(move |s: &Settings| {
        is_syncing.set(true);

        update_model_status(s);

        let any_key_focused = catalog_rows_sync
            .borrow()
            .iter()
            .any(|(_, r)| r.has_focus() || r.focus_child().is_some())
            || sub_rows_sync
                .borrow()
                .iter()
                .any(|(_, w, editable)| *editable && (w.has_focus() || w.focus_child().is_some()));

        if !any_key_focused && *last_providers_sig.borrow() != Some(compute_providers_signature(s))
        {
            render_catalog_impl();
        }

        if *last_endpoints.borrow() != s.openai_compatible_endpoints {
            render_compat_impl();
        }

        let tavily_val = s.api_keys.get("Tavily").map_or("", String::as_str);
        if !tavily_sync.has_focus() && tavily_sync.focus_child().is_none() {
            if tavily_sync.text().as_str() != tavily_val {
                tavily_sync.set_text(tavily_val);
            }
            update_tavily_title(&tavily_sync, s, tavily_val);
        }

        if native_sync.is_active() != s.use_native_search {
            native_sync.set_active(s.use_native_search);
        }

        if !ollama_sync.has_focus()
            && ollama_sync.focus_child().is_none()
            && ollama_sync.text().as_str() != s.ollama_base_url
        {
            ollama_sync.set_text(&s.ollama_base_url);
        }

        if !llamacpp_url_sync.has_focus() && llamacpp_url_sync.focus_child().is_none() {
            if llamacpp_url_sync.text().as_str() != s.llama_cpp_base_url {
                llamacpp_url_sync.set_text(&s.llama_cpp_base_url);
            }
            update_llamacpp_url_title(&llamacpp_url_sync, &s.llama_cpp_base_url);
        }

        let llamacpp_key_val = s.api_keys.get("llama.cpp").map_or("", String::as_str);
        if !llamacpp_key_sync.has_focus() && llamacpp_key_sync.focus_child().is_none() {
            if llamacpp_key_sync.text().as_str() != llamacpp_key_val {
                llamacpp_key_sync.set_text(llamacpp_key_val);
            }
            update_llamacpp_key_title(&llamacpp_key_sync, s, llamacpp_key_val);
        }

        is_syncing.set(false);
    });

    let add_compat_filter = add_openai_compat_row;
    let filter = Box::new(move |query: &str| {
        query.clone_into(&mut active_search_query.borrow_mut());

        let add_visible = s_add_cat.apply(query);
        group_add_provider.set_visible(add_visible);

        let mut any_cat_visible = false;
        let api_rows_borrow = catalog_added_rows.borrow();
        for (haystack, row) in api_rows_borrow.iter() {
            let m = query.is_empty() || haystack.contains(query);
            row.set_visible(m);
            if m {
                any_cat_visible = true;
            }
        }
        dynamic_apis_group.set_visible(!api_rows_borrow.is_empty() && any_cat_visible);

        let mut subscriptions_visible = false;
        let sub_rows_borrow = subscription_added_rows.borrow();
        for (haystack, widget, _) in sub_rows_borrow.iter() {
            let m = query.is_empty() || haystack.contains(query);
            widget.set_visible(m);
            if m {
                subscriptions_visible = true;
            }
        }
        group_subscriptions.set_visible(!sub_rows_borrow.is_empty() && subscriptions_visible);

        let mut compat_visible = s_add_compat.apply(query);
        for (haystack, row) in compat_added_rows.borrow().iter() {
            let m = query.is_empty() || compat_visible || haystack.contains(query);
            row.set_visible(m);
            if m {
                compat_visible = true;
            }
        }
        if compat_visible {
            add_compat_filter.set_visible(true);
        }
        group_openai_compatible.set_visible(compat_visible);

        let models_visible = s_models.apply(query);
        group_model_status.set_visible(models_visible);

        let ollama_visible = s_ollama.apply(query);
        group_ollama_api.set_visible(ollama_visible);

        let llamacpp_visible = s_llamacpp_url.apply(query) | s_llamacpp_key.apply(query);
        group_llamacpp_api.set_visible(llamacpp_visible);

        let search_visible = s_tavily.apply(query) | s_native.apply(query);
        group_search_engines.set_visible(search_visible);

        add_visible
            || subscriptions_visible
            || any_cat_visible
            || compat_visible
            || ollama_visible
            || llamacpp_visible
            || models_visible
            || search_visible
    });

    (sync, filter)
}
