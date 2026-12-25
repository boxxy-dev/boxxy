//! Pure-Rust Rune view layer for [`SingleModelSelectorState`] (`BoxxySelect`,
//! `BoxxyFilterDropdown` virtualized model combobox, and neo-brutalist custom inputs).

use crate::ui::selector::{
    LiveDiscoveryStatus, SelectorAction, SelectorLayout, SingleModelSelectorState,
    is_placeholder_model_label,
};
use boxxy_core_widgets::{BoxxyFilterDropdown, BoxxySelect, SelectOption};
use boxxy_themes::{BoxxyTokens, boxxy_tokens, type_scale};
use rune::{El, TextEdit, col, el, row, text, text_input};
use rune_kit::{Kit, Placement, TextInput};

fn field_label(label: &str, tok: &BoxxyTokens) -> El {
    text(label)
        .font(type_scale::CAPTION)
        .color(tok.popover_fg.alpha(0.68))
        .shrink()
}

fn live_status_pill(status: &LiveDiscoveryStatus, tok: &BoxxyTokens) -> Option<El> {
    match status {
        LiveDiscoveryStatus::Idle => None,
        LiveDiscoveryStatus::Loading => Some(
            el().px(6.0)
                .py(1.5)
                .radius(5.0)
                .fill(tok.secondary_subtle)
                .border(tok.thin_border, tok.control_border)
                .border_layout()
                .child(
                    text("Discovering…")
                        .font(type_scale::em(0.74, 700.0))
                        .color(tok.secondary_readable),
                ),
        ),
        LiveDiscoveryStatus::Ready(n) => Some(
            el().px(6.0)
                .py(1.5)
                .radius(5.0)
                .fill(tok.secondary_subtle)
                .border(tok.thin_border, tok.control_border)
                .border_layout()
                .child(
                    text(format!("{n} live"))
                        .font(type_scale::em(0.74, 700.0))
                        .color(tok.secondary_readable),
                ),
        ),
        LiveDiscoveryStatus::Offline(_) => Some(
            el().px(6.0)
                .py(1.5)
                .radius(5.0)
                .fill(tok.warning_bg)
                .border(tok.thin_border, tok.control_border)
                .border_layout()
                .child(
                    text("Offline")
                        .font(type_scale::em(0.74, 700.0))
                        .color(tok.warning_fg),
                ),
        ),
    }
}

#[allow(clippy::too_many_arguments)]
fn neo_brutalist_entry_field<S, L>(
    edit: &TextEdit,
    key: String,
    a11y_label: &str,
    placeholder: &str,
    sensitive: bool,
    kit: &Kit,
    tok: &BoxxyTokens,
    lens_opt: Option<L>,
    get_edit_mut: impl for<'a> Fn(&'a mut SingleModelSelectorState) -> &'a mut TextEdit
    + Clone
    + 'static,
    on_text_changed: impl Fn(&mut S, String) + 'static,
) -> El
where
    S: 'static,
    L: for<'a> Fn(&'a mut S) -> &'a mut SingleModelSelectorState + Clone + 'static,
{
    let border_col = tok.field_border(edit.focused && sensitive);

    let inner = if let Some(lens) = lens_opt {
        let edit_lens = lens.clone();
        let edit_mut_1 = get_edit_mut.clone();
        let read_lens = lens;
        let edit_mut_2 = get_edit_mut;
        let mut ti = TextInput::new(edit)
            .plain()
            .width(None)
            .height(30.0)
            .text_style(type_scale::BODY)
            .placeholder(placeholder)
            .label(a11y_label)
            .on_edit(move |s: &mut S| edit_mut_1(edit_lens(s)))
            .on_change(move |s: &mut S, _| {
                let val = edit_mut_2(read_lens(s)).text.clone();
                on_text_changed(s, val);
            });
        if !sensitive {
            ti = ti.disabled(true);
        }
        ti.build(kit).key(key)
    } else {
        text_input(edit, type_scale::BODY)
            .key(key)
            .w_full()
            .px(8.0)
            .py(6.0)
            .color(tok.card_fg)
            .placeholder(placeholder, tok.card_fg.alpha(0.50))
    };

    el().w_full()
        .min_h(34.0)
        .px(2.0)
        .items_center()
        .radius(kit.radius.md)
        .fill(tok.field(tok.card_bg, tok.panel(tok.window_bg, tok.popover_bg)))
        .border(tok.border_width, border_col)
        .border_layout()
        .box_shadow(tok.shadow_entry)
        .child(inner)
}

/// Renders [`SingleModelSelectorState`] with [`BoxxySelect`] (`Provider`, `Thinking Level`) and
/// [`BoxxyFilterDropdown`] (`Model` searchable virtualized combobox), pushing open overlays into `layer`.
#[must_use]
pub fn single_model_selector_view_with_lens<S: 'static>(
    state: &SingleModelSelectorState,
    key_prefix: &str,
    kit: &Kit,
    layer: &mut Vec<El>,
    get_state_mut: impl for<'a> Fn(&'a mut S) -> &'a mut SingleModelSelectorState + Clone + 'static,
    on_action: impl Fn(&mut S, SelectorAction) + Clone + 'static,
) -> El {
    single_model_selector_inner(
        state,
        key_prefix,
        kit,
        layer,
        Some(get_state_mut),
        on_action,
    )
}

/// Renders [`SingleModelSelectorState`] without a direct state lens (Provider & Thinking Level
/// `BoxxySelect` popovers still function via `on_action`).
#[must_use]
pub fn single_model_selector_view<S: 'static>(
    state: &SingleModelSelectorState,
    key_prefix: &str,
    kit: &Kit,
    on_action: impl Fn(&mut S, SelectorAction) + Clone + 'static,
) -> El {
    let mut unused_layer = Vec::new();
    type NoLens<S> = fn(&mut S) -> &mut SingleModelSelectorState;
    single_model_selector_inner::<S, NoLens<S>>(
        state,
        key_prefix,
        kit,
        &mut unused_layer,
        None,
        on_action,
    )
}

#[allow(clippy::too_many_lines)]
pub(super) fn single_model_selector_inner<S, L>(
    state: &SingleModelSelectorState,
    key_prefix: &str,
    kit: &Kit,
    layer: &mut Vec<El>,
    get_state_opt: Option<L>,
    on_action: impl Fn(&mut S, SelectorAction) + Clone + 'static,
) -> El
where
    S: 'static,
    L: for<'a> Fn(&'a mut S) -> &'a mut SingleModelSelectorState + Clone + 'static,
{
    let tok = boxxy_tokens(kit);
    let disabled_alpha = if state.sensitive { 1.0 } else { 0.55 };

    if !state.has_providers() {
        return el()
            .key(format!("{key_prefix}-empty"))
            .w_full()
            .py(12.0)
            .items_center()
            .justify_center()
            .opacity(disabled_alpha)
            .child(
                text("No configured AI providers found. Add an API key or sign in below.")
                    .font(type_scale::BODY)
                    .color(tok.popover_fg.alpha(0.68))
                    .shrink(),
            );
    }

    // 1. Provider Column (`BoxxySelect`)
    let mut provider_options = Vec::with_capacity(state.providers.len() + 1);
    if state.allow_none {
        provider_options.push(SelectOption::new("none", "Select a provider…"));
    }
    for (idx, p) in state.providers.iter().enumerate() {
        provider_options.push(SelectOption::new(idx.to_string(), p.name()));
    }
    let current_prov_id = match state.selected_provider_idx {
        Some(idx) => Some(idx.to_string()),
        None if state.allow_none => Some("none".to_string()),
        None => None,
    };
    let on_prov_tog = on_action.clone();
    let on_prov_close = on_action.clone();
    let on_prov_choose = on_action.clone();
    let prov_select = BoxxySelect::options(format!("{key_prefix}-prov"), provider_options)
        .label("Provider")
        .placeholder("Select a provider…")
        .current(current_prov_id.as_deref())
        .open(state.provider_dropdown_open && state.sensitive)
        .fill()
        .disabled(!state.sensitive)
        .placement(Placement::BottomStart)
        .on_toggle(move |s: &mut S| on_prov_tog(s, SelectorAction::ToggleProviderDropdown))
        .on_close(move |s: &mut S| on_prov_close(s, SelectorAction::CloseProviderDropdown))
        .on_choose(move |s: &mut S, id, _| {
            let parsed = if id == "none" {
                None
            } else {
                id.parse::<usize>().ok()
            };
            on_prov_choose(s, SelectorAction::SelectProvider(parsed));
        })
        .build(kit, layer);

    let prov_col = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(4.0)
        .child(field_label("Provider", &tok))
        .child(prov_select);

    // When `allow_none && selected_provider_idx.is_none()` in `Vertical` layout, hide Model &
    // Thinking Level rows cleanly (matching GTK `selector.rs:168-182`).
    if state.selected_provider_idx.is_none() && state.layout == SelectorLayout::Vertical {
        return col()
            .key(format!("{key_prefix}-root"))
            .w_full()
            .gap(10.0)
            .opacity(disabled_alpha)
            .child(prov_col);
    }

    // 2. Model Column (`BoxxyFilterDropdown` searchable Combobox or custom Model slug input)
    let mut model_header = row()
        .items_center()
        .justify_between()
        .gap(6.0)
        .child(field_label("Model", &tok));
    if let Some(pill) = live_status_pill(&state.live_status, &tok) {
        model_header = model_header.child(pill);
    }

    let mut model_col = col().grow(1.2).min_w(0.0).gap(4.0).child(model_header);

    if state.uses_custom_entry() {
        let on_slug = on_action.clone();
        let slug_field = neo_brutalist_entry_field(
            &state.custom_model_edit,
            format!("{key_prefix}-custom-model-input"),
            "Model",
            "e.g. anthropic/claude-sonnet-4.6",
            state.sensitive,
            kit,
            &tok,
            get_state_opt.clone(),
            |st| &mut st.custom_model_edit,
            move |s: &mut S, val| on_slug(s, SelectorAction::CustomModelChanged(val)),
        );
        model_col = model_col.child(slug_field);
    } else {
        let has_selectable_model = state.selected_provider_idx.is_some()
            && state
                .model_list
                .iter()
                .any(|m| !is_placeholder_model_label(m));
        let model_enabled = state.sensitive && has_selectable_model;
        let current_model_id = state.selected_model_idx.map(|i| i.to_string());
        let model_label = state
            .selected_model_idx
            .and_then(|i| state.model_list.get(i))
            .map(String::as_str);

        if let Some(ref lens) = get_state_opt {
            let combo_lens = lens.clone();
            let combo_opts = state.combobox_model_options();
            let on_search = on_action.clone();
            let on_choose_model = on_action.clone();
            let model_dd = BoxxyFilterDropdown::new(
                format!("{key_prefix}-model"),
                &state.model_combo,
                &combo_opts,
                move |s: &mut S| &mut combo_lens(s).model_combo,
            )
            .label("Model")
            .placeholder("—")
            .search_placeholder("Search…")
            .current(current_model_id.as_deref())
            .current_label(model_label)
            .fill()
            .min_popup_width(260.0)
            .max_height(260.0)
            .disabled(!model_enabled)
            .on_search_change(move |s: &mut S, q, _| {
                on_search(s, SelectorAction::ModelFilterChanged(q.to_string()));
            })
            .on_choose(move |s: &mut S, id, _| {
                if let Ok(m_idx) = id.parse::<usize>() {
                    on_choose_model(s, SelectorAction::SelectModel(m_idx));
                }
            })
            .build(kit, layer);
            model_col = model_col.child(model_dd);
        } else {
            let select_opts: Vec<SelectOption> = state
                .model_list
                .iter()
                .enumerate()
                .map(|(i, lbl)| {
                    SelectOption::new(i.to_string(), lbl.as_str())
                        .disabled(is_placeholder_model_label(lbl))
                })
                .collect();
            let on_m_tog = on_action.clone();
            let on_m_choose = on_action.clone();
            let model_sel = BoxxySelect::options(format!("{key_prefix}-model"), select_opts)
                .label("Model")
                .placeholder("—")
                .current(current_model_id.as_deref())
                .open(state.model_dropdown_open && model_enabled)
                .fill()
                .disabled(!model_enabled)
                .on_toggle(move |s: &mut S| on_m_tog(s, SelectorAction::ToggleModelDropdown))
                .on_choose(move |s: &mut S, id, _| {
                    if let Ok(m_idx) = id.parse::<usize>() {
                        on_m_choose(s, SelectorAction::SelectModel(m_idx));
                    }
                })
                .build(kit, layer);
            model_col = model_col.child(model_sel);
        }
    }

    // 3. Thinking Level Column (`BoxxySelect`)
    let thinking_enabled = state.sensitive && !state.thinking_levels.is_empty();
    let thinking_placeholder = if state.selected_provider_idx.is_none() {
        "—"
    } else {
        "Default"
    };
    let thinking_opts: Vec<SelectOption> = state
        .thinking_levels
        .iter()
        .enumerate()
        .map(|(idx, lvl)| SelectOption::new(idx.to_string(), lvl.as_str()))
        .collect();
    let current_think_id =
        (!state.thinking_levels.is_empty()).then(|| state.selected_thinking_idx.to_string());
    let on_t_tog = on_action.clone();
    let on_t_close = on_action.clone();
    let on_t_choose = on_action.clone();
    let think_select = BoxxySelect::options(format!("{key_prefix}-thinking"), thinking_opts)
        .label("Thinking Level")
        .placeholder(thinking_placeholder)
        .current(current_think_id.as_deref())
        .open(state.thinking_dropdown_open && thinking_enabled)
        .fill()
        .disabled(!thinking_enabled)
        .placement(Placement::BottomEnd)
        .on_toggle(move |s: &mut S| on_t_tog(s, SelectorAction::ToggleThinkingDropdown))
        .on_close(move |s: &mut S| on_t_close(s, SelectorAction::CloseThinkingDropdown))
        .on_choose(move |s: &mut S, id, _| {
            if let Ok(t_idx) = id.parse::<usize>() {
                on_t_choose(s, SelectorAction::SelectThinking(t_idx));
            }
        })
        .build(kit, layer);

    let think_col = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(4.0)
        .child(field_label("Thinking Level", &tok))
        .child(think_select);

    let columns_box = match state.layout {
        SelectorLayout::Horizontal => row()
            .w_full()
            .gap(10.0)
            .child(prov_col)
            .child(model_col)
            .child(think_col),
        SelectorLayout::Vertical => col()
            .w_full()
            .gap(10.0)
            .child(prov_col)
            .child(model_col)
            .child(think_col),
    };

    let mut root = col()
        .key(format!("{key_prefix}-root"))
        .w_full()
        .gap(10.0)
        .child(columns_box);

    // 4. Optional OpenRouter Upstream Provider Routing Row (strictly below Thinking Level)
    if state.is_openrouter() {
        let on_route = on_action;
        let routing_field = neo_brutalist_entry_field(
            &state.openrouter_routing_edit,
            format!("{key_prefix}-openrouter-routing-input"),
            "Provider Routing (Optional)",
            "Auto (e.g. google-vertex, fireworks)",
            state.sensitive,
            kit,
            &tok,
            get_state_opt,
            |st| &mut st.openrouter_routing_edit,
            move |s: &mut S, val| on_route(s, SelectorAction::OpenRouterRoutingChanged(val)),
        );
        let routing_row = col()
            .key(format!("{key_prefix}-openrouter-routing-row"))
            .w_full()
            .gap(4.0)
            .child(field_label("Provider Routing (Optional)", &tok))
            .child(routing_field);
        root = root.child(routing_row);
    }

    root.opacity(disabled_alpha)
}

/// Legacy compatibility stub (dropdown overlays now mount directly into `kit_root` via `layer`).
#[must_use]
pub fn single_model_selector_popover<S: 'static>(
    _state: &SingleModelSelectorState,
    _key_prefix: &str,
    _kit: &Kit,
    _on_action: impl Fn(&mut S, SelectorAction) + Clone + 'static,
) -> Option<El> {
    None
}
