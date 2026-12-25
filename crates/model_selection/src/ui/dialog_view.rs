//! Pure-Rust Rune view layer for [`GlobalModelSelectorState`] (`model_selection_dialog.ui` +
//! `dialogs-widgets.css` neo-brutalist GTK Boxxy parity).

use crate::ui::dialog::{
    GlobalModelSelectorState, ModelDialogAction, ModelDialogTab, OverrideBadgeState,
};
use crate::ui::dialog_widgets::{
    character_avatar_el, first_line_duties, override_badge_pill, switch_row,
};
use crate::ui::selector::SingleModelSelectorState;
use crate::ui::selector_view::{single_model_selector_inner, single_model_selector_view_with_lens};
use boxxy_core_widgets::{PillCtaButton, TactileButton, TactileTone, kit_root};
use boxxy_themes::{BoxxyChrome, boxxy_tokens, type_scale};
use rune::{Anim, Color, Cursor, El, ScrollSpec, col, el, row, text};
use rune_kit::Kit;

const DIALOG_WIDTH: f32 = 760.0;
const DIALOG_HEIGHT: f32 = 594.0;
const ROUTING_ROW_HEIGHT: f32 = 63.0;
const DIALOG_WINDOW_MARGIN: f32 = 12.0;
const TAB_WIDTH: f32 = 152.0;
const RECESSED_CARD_BORDER: f32 = 1.5;

const DREAMS_EXPLANATION: &str = "System-wide background model shared across all characters for \
fact extraction, sleep catch-up summaries, and the Dream Cycle. This is a system model and is not \
configured per character. A fast, lightweight model is recommended.";

/// Grows the sheet by one row per visible `Provider Routing` field so the detail card fits without
/// scrolling. Both tabs share one height so switching between them never resizes the sheet.
fn dialog_height(state: &GlobalModelSelectorState) -> f32 {
    [&state.default_selector, &state.char_selector]
        .into_iter()
        .filter(|sel| sel.is_openrouter())
        .fold(DIALOG_HEIGHT, |h, _| h + ROUTING_ROW_HEIGHT)
}

/// Renders the native Rune `GlobalModelSelectorDialog` with live searchable `BoxxyFilterDropdown`
/// model comboboxes when `state.open` is `true`.
#[must_use]
pub fn global_model_selector_view_with_lens<S: 'static>(
    state: &GlobalModelSelectorState,
    kit: &Kit,
    get_state_mut: impl for<'a> Fn(&'a mut S) -> &'a mut GlobalModelSelectorState + Clone + 'static,
    on_action: impl Fn(&mut S, ModelDialogAction) + Clone + 'static,
) -> Option<El> {
    global_model_selector_inner(state, kit, Some(get_state_mut), on_action)
}

/// Renders the native Rune `GlobalModelSelectorDialog` when `state.open` is `true`.
#[must_use]
pub fn global_model_selector_view<S: 'static>(
    state: &GlobalModelSelectorState,
    kit: &Kit,
    on_action: impl Fn(&mut S, ModelDialogAction) + Clone + 'static,
) -> Option<El> {
    type NoLens<S> = fn(&mut S) -> &mut GlobalModelSelectorState;
    global_model_selector_inner::<S, NoLens<S>>(state, kit, None, on_action)
}

#[allow(clippy::too_many_lines)]
fn global_model_selector_inner<S, L>(
    state: &GlobalModelSelectorState,
    kit: &Kit,
    get_state_opt: Option<L>,
    on_action: impl Fn(&mut S, ModelDialogAction) + Clone + 'static,
) -> Option<El>
where
    S: 'static,
    L: for<'a> Fn(&'a mut S) -> &'a mut GlobalModelSelectorState + Clone + 'static,
{
    if !state.open {
        return None;
    }

    let tok = boxxy_tokens(kit);
    let can_confirm = state.can_confirm();
    let mut layer: Vec<El> = Vec::new();

    // Centered 2-Tab ViewSwitcher Header (`[Characters]` `[Dreams]`, equal widths)
    let on_tab_chars = on_action.clone();
    let on_tab_dreams = on_action.clone();
    let chars_active = state.active_tab == ModelDialogTab::Characters;
    let dreams_active = state.active_tab == ModelDialogTab::Dreams;

    let view_switcher = row()
        .key("model-dialog-tabs")
        .items_center()
        .gap(10.0)
        .child(
            TactileButton::new("model-tab-characters", "Characters")
                .icon("boxxy-boxxyclaw-symbolic")
                .tone(if chars_active {
                    TactileTone::Suggested
                } else {
                    TactileTone::Default
                })
                .build(kit)
                .w(TAB_WIDTH)
                .min_h(32.0)
                .py(4.0)
                .on_press(move |s: &mut S| {
                    on_tab_chars(s, ModelDialogAction::SelectTab(ModelDialogTab::Characters));
                }),
        )
        .child(
            TactileButton::new("model-tab-dreams", "Dreams")
                .icon("boxxy-bedtime-symbolic")
                .tone(if dreams_active {
                    TactileTone::Suggested
                } else {
                    TactileTone::Default
                })
                .build(kit)
                .w(TAB_WIDTH)
                .min_h(32.0)
                .py(4.0)
                .on_press(move |s: &mut S| {
                    on_tab_dreams(s, ModelDialogAction::SelectTab(ModelDialogTab::Dreams));
                }),
        );

    let header = row()
        .key("model-selector-header")
        .w_full()
        .px(18.0)
        .pt(16.0)
        .pb(10.0)
        .items_center()
        .justify_center()
        .child(view_switcher);

    let recessed_inner_clip = (kit.radius.lg - RECESSED_CARD_BORDER).max(0.0);

    let body = match state.active_tab {
        ModelDialogTab::Characters => {
            // 1. Mandatory Default for all characters (3-column Horizontal)
            let on_def = on_action.clone();
            let def_sel_el = if let Some(ref lens) = get_state_opt {
                let def_lens = lens.clone();
                single_model_selector_view_with_lens(
                    &state.default_selector,
                    "default-model",
                    kit,
                    &mut layer,
                    move |s: &mut S| &mut def_lens(s).default_selector,
                    move |s: &mut S, act| on_def(s, ModelDialogAction::DefaultSelector(act)),
                )
            } else {
                type NoSelLens<S> = fn(&mut S) -> &mut SingleModelSelectorState;
                single_model_selector_inner::<S, NoSelLens<S>>(
                    &state.default_selector,
                    "default-model",
                    kit,
                    &mut layer,
                    None,
                    move |s: &mut S, act| on_def(s, ModelDialogAction::DefaultSelector(act)),
                )
            };

            let mut default_card = col()
                .key("model-default-card")
                .w_full()
                .px(14.0)
                .py(12.0)
                .gap(6.0)
                .radius(kit.radius.lg)
                .fill(tok.panel(tok.window_bg, tok.popover_bg))
                .border(tok.thin_border, tok.panel_border)
                .border_layout()
                .child(
                    row()
                        .w_full()
                        .items_center()
                        .justify_between()
                        .gap(8.0)
                        .child(
                            text("Default for all characters")
                                .font(type_scale::HEADING)
                                .color(tok.popover_fg)
                                .shrink(),
                        )
                        .child(
                            text("Required — used unless overridden below")
                                .font(type_scale::CAPTION)
                                .color(tok.popover_fg.alpha(0.62))
                                .shrink(),
                        ),
                );

            if let Some(ref notice) = state.broken_default_notice
                && !can_confirm
            {
                default_card = default_card.child(
                    row()
                        .key("model-broken-default-banner")
                        .w_full()
                        .px(10.0)
                        .py(6.0)
                        .gap(8.0)
                        .items_center()
                        .radius(8.0)
                        .fill(tok.warning_bg.alpha(0.18))
                        .border(1.0, tok.warning_bg.alpha(0.45))
                        .border_layout()
                        .child(boxxy_gpa::icon_el(
                            "boxxy-dialog-warning-symbolic",
                            15.0,
                            tok.warning_text,
                        ))
                        .child(
                            text(notice.clone())
                                .font(type_scale::em(0.86, 600.0))
                                .color(tok.warning_text)
                                .grow(1.0)
                                .min_w(0.0)
                                .shrink(),
                        ),
                );
            }

            default_card = default_card.child(def_sel_el);

            // 2. Character Overrides Master-Detail
            let mut overrides_header = row()
                .w_full()
                .items_center()
                .justify_between()
                .gap(8.0)
                .child(
                    text("Character Overrides")
                        .font(type_scale::HEADING)
                        .color(tok.popover_fg)
                        .shrink(),
                );
            if !can_confirm && state.default_selector.has_providers() {
                overrides_header = overrides_header.child(
                    text("Select a default model above first")
                        .key("model-overrides-locked-hint")
                        .font(type_scale::CAPTION)
                        .color(tok.warning_text)
                        .shrink(),
                );
            }

            let mut overrides_sec = col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .gap(8.0)
                .child(overrides_header);

            if !state.characters.is_empty() {
                let mut char_list = col().w_full().px(12.0).py(7.0).gap(3.0);
                for ch in &state.characters {
                    let selected = state.selected_char_id.as_deref() == Some(ch.id.as_str());
                    let badge = state.badge_for_character(&ch.id);
                    let cid = ch.id.clone();
                    let on_sel = on_action.clone();

                    let avatar = character_avatar_el(
                        format!("model-char-avatar-{}", ch.id),
                        ch,
                        34.0,
                        &state.avatar_cache,
                        &tok,
                    );

                    let mut row_el = row()
                        .key(format!("model-char-row-{}", ch.id))
                        .role("option")
                        .label(ch.display_name.clone())
                        .w_full()
                        .px(8.0)
                        .py(6.0)
                        .gap(10.0)
                        .items_center()
                        .radius(kit.radius.md)
                        .border_layout()
                        .hover_motion(Anim::INSTANT, Anim::INSTANT)
                        .on_press(move |s: &mut S| {
                            on_sel(s, ModelDialogAction::SelectCharacter(cid.clone()));
                        });

                    if selected {
                        row_el = row_el.fill(tok.accent.alpha(0.14)).border(1.5, tok.accent);
                    } else {
                        row_el = row_el
                            .fill(Color::TRANSPARENT)
                            .border(1.5, Color::TRANSPARENT)
                            .hover_fill(tok.card_bg)
                            .hover_border(tok.ink_border.alpha(0.75));
                    }

                    row_el = row_el
                        .child(avatar)
                        .child(
                            text(ch.display_name.clone())
                                .font(type_scale::em(1.0, if selected { 700.0 } else { 400.0 }))
                                .color(tok.popover_fg)
                                .grow(1.0)
                                .min_w(0.0)
                                .shrink()
                                .truncate(),
                        )
                        .child(override_badge_pill(badge, &tok));
                    char_list = char_list.child(row_el);
                }

                let left_pane = col()
                    .key("model-char-list-frame")
                    .w(248.0)
                    .h_full()
                    .min_h(0.0)
                    .radius(kit.radius.lg)
                    .fill(tok.panel(tok.window_bg, tok.popover_bg))
                    .border(tok.thin_border, tok.panel_border)
                    .border_layout()
                    .child(
                        col()
                            .key("model-char-list-scroll")
                            .w_full()
                            .h_full()
                            .min_h(0.0)
                            .clip_rounded(recessed_inner_clip)
                            .scroll(ScrollSpec {
                                stick_bottom: false,
                            })
                            .child(char_list)
                            .boxxy_scroll_bar(&tok),
                    );

                let right_pane = if let Some(ch) = state.selected_character() {
                    let uses_default = state.selected_character_uses_default();
                    let badge = state.badge_for_character(&ch.id);
                    let footer_note = match badge {
                        OverrideBadgeState::Default => {
                            "Using the global default model.".to_string()
                        }
                        OverrideBadgeState::Custom => {
                            format!("Only {} will use these settings.", ch.display_name)
                        }
                        OverrideBadgeState::Broken => {
                            let prov_label = state
                                .draft_overrides
                                .get(&ch.id)
                                .map_or("Unknown", |mp| mp.provider_name());
                            format!(
                                "Previous provider ({prov_label}) was removed — pick a new model or enable Use default model."
                            )
                        }
                    };
                    let on_toggle_def = on_action.clone();
                    let on_char_sel = on_action.clone();

                    let char_sel_el = if let Some(ref lens) = get_state_opt {
                        let char_lens = lens.clone();
                        single_model_selector_view_with_lens(
                            &state.char_selector,
                            "char-model",
                            kit,
                            &mut layer,
                            move |s: &mut S| &mut char_lens(s).char_selector,
                            move |s: &mut S, act| {
                                on_char_sel(s, ModelDialogAction::CharacterSelector(act));
                            },
                        )
                    } else {
                        type NoSelLens<S> = fn(&mut S) -> &mut SingleModelSelectorState;
                        single_model_selector_inner::<S, NoSelLens<S>>(
                            &state.char_selector,
                            "char-model",
                            kit,
                            &mut layer,
                            None,
                            move |s: &mut S, act| {
                                on_char_sel(s, ModelDialogAction::CharacterSelector(act));
                            },
                        )
                    };

                    let detail_avatar = character_avatar_el(
                        "model-detail-avatar".to_string(),
                        ch,
                        44.0,
                        &state.avatar_cache,
                        &tok,
                    );

                    let hero = row()
                        .w_full()
                        .items_center()
                        .gap(12.0)
                        .child(detail_avatar)
                        .child(
                            col()
                                .grow(1.0)
                                .min_w(0.0)
                                .gap(2.0)
                                .child(
                                    text(ch.display_name.clone())
                                        .font(type_scale::TITLE_4)
                                        .color(tok.popover_fg)
                                        .shrink()
                                        .truncate(),
                                )
                                .child(
                                    text(first_line_duties(&ch.duties))
                                        .font(type_scale::CAPTION)
                                        .color(tok.popover_fg.alpha(0.68))
                                        .shrink()
                                        .truncate(),
                                ),
                        );

                    let detail_inner = col()
                        .w_full()
                        .min_h_frac(1.0)
                        .px(16.0)
                        .py(14.0)
                        .gap(10.0)
                        .child(hero)
                        .child(switch_row(
                            "model-char-use-default",
                            "Use default model",
                            "Use the global default model settings for this character.",
                            uses_default,
                            !can_confirm,
                            kit,
                            move |s: &mut S| {
                                on_toggle_def(s, ModelDialogAction::ToggleCharacterUseDefault);
                            },
                        ))
                        .child(char_sel_el)
                        .child(
                            col().grow(1.0).justify_end().child(
                                text(footer_note)
                                    .key("model-detail-footer-hint")
                                    .font(type_scale::CAPTION.italic())
                                    .color(if badge == OverrideBadgeState::Broken {
                                        tok.warning_text
                                    } else {
                                        tok.popover_fg.alpha(0.65)
                                    })
                                    .shrink(),
                            ),
                        );

                    col()
                        .key("model-char-detail-card")
                        .grow(1.0)
                        .min_w(0.0)
                        .h_full()
                        .min_h(0.0)
                        .radius(kit.radius.lg)
                        .fill(tok.panel(tok.window_bg, tok.popover_bg))
                        .border(tok.thin_border, tok.panel_border)
                        .border_layout()
                        .child(
                            col()
                                .key("model-char-detail-scroll")
                                .w_full()
                                .grow(1.0)
                                .min_h(0.0)
                                .clip_rounded(recessed_inner_clip)
                                .scroll(ScrollSpec {
                                    stick_bottom: false,
                                })
                                .child(detail_inner)
                                .boxxy_scroll_bar(&tok),
                        )
                } else {
                    el().grow(1.0)
                };

                overrides_sec = overrides_sec.child(
                    row()
                        .w_full()
                        .grow(1.0)
                        .min_h(0.0)
                        .gap(12.0)
                        .opacity(if can_confirm { 1.0 } else { 0.55 })
                        .child(left_pane)
                        .child(right_pane),
                );
            }

            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .px(18.0)
                .pt(4.0)
                .pb(6.0)
                .gap(10.0)
                .child(default_card)
                .child(overrides_sec)
        }
        ModelDialogTab::Dreams => {
            let on_dreams_sw = on_action.clone();
            let on_dreams_sel = on_action.clone();
            let dreams_sel_el = if let Some(lens) = get_state_opt {
                single_model_selector_view_with_lens(
                    &state.dreams_selector,
                    "dreams-model",
                    kit,
                    &mut layer,
                    move |s: &mut S| &mut lens(s).dreams_selector,
                    move |s: &mut S, act| on_dreams_sel(s, ModelDialogAction::DreamsSelector(act)),
                )
            } else {
                type NoSelLens<S> = fn(&mut S) -> &mut SingleModelSelectorState;
                single_model_selector_inner::<S, NoSelLens<S>>(
                    &state.dreams_selector,
                    "dreams-model",
                    kit,
                    &mut layer,
                    None,
                    move |s: &mut S, act| on_dreams_sel(s, ModelDialogAction::DreamsSelector(act)),
                )
            };

            let dreams_inner = col()
                .w_full()
                .px(16.0)
                .py(14.0)
                .gap(12.0)
                .child(
                    col()
                        .w_full()
                        .gap(4.0)
                        .child(
                            text("System Dreams and Memories Model")
                                .font(type_scale::TITLE_4)
                                .color(tok.popover_fg)
                                .shrink(),
                        )
                        .child(
                            text(DREAMS_EXPLANATION)
                                .font(type_scale::CAPTION)
                                .color(tok.popover_fg.alpha(0.68))
                                .shrink(),
                        ),
                )
                .child(
                    el().w_full()
                        .h(tok.thin_border)
                        .fill(tok.ink_border.alpha(0.55)),
                )
                .child(switch_row(
                    "model-dreams-use-default",
                    "Use default character model",
                    "Automatically follow the global default model set on the Characters tab.",
                    state.dreams_use_default,
                    false,
                    kit,
                    move |s: &mut S| on_dreams_sw(s, ModelDialogAction::ToggleDreamsUseDefault),
                ))
                .child(dreams_sel_el);

            let dreams_card = col()
                .key("model-dreams-tab-body")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .radius(kit.radius.lg)
                .fill(tok.panel(tok.window_bg, tok.popover_bg))
                .border(tok.thin_border, tok.panel_border)
                .border_layout()
                .child(
                    col()
                        .key("model-dreams-scroll")
                        .w_full()
                        .grow(1.0)
                        .min_h(0.0)
                        .clip_rounded(recessed_inner_clip)
                        .scroll(ScrollSpec {
                            stick_bottom: false,
                        })
                        .child(dreams_inner)
                        .boxxy_scroll_bar(&tok),
                );

            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .px(18.0)
                .pt(8.0)
                .pb(8.0)
                .child(dreams_card)
        }
    };

    // Footer Bar: `[Manage APIs, Subscriptions and Search…]` + `[Reset to Default] [Done]`
    let on_apis = on_action.clone();
    let on_reset = on_action.clone();
    let on_done = on_action.clone();

    let apis_link = el()
        .key("model-open-apis")
        .role("button")
        .label("Manage APIs, Subscriptions and Search…")
        .focusable(true)
        .cursor(Cursor::Pointer)
        .px(6.0)
        .py(4.0)
        .radius(6.0)
        .fill(Color::TRANSPARENT)
        .border(1.5, Color::TRANSPARENT)
        .border_layout()
        .hover_fill(tok.window_bg)
        .hover_border(tok.ink_border.alpha(0.80))
        .hover_motion(Anim::INSTANT, Anim::INSTANT)
        .on_press(move |s: &mut S| on_apis(s, ModelDialogAction::OpenApisSettings))
        .child(
            text("Manage APIs, Subscriptions and Search…")
                .font(type_scale::CAPTION)
                .color(tok.accent)
                .shrink(),
        );

    let reset_btn = TactileButton::new("model-reset-overrides", "Reset to Default")
        .tone(TactileTone::Default)
        .disabled(state.draft_overrides.is_empty())
        .build(kit);
    let reset_btn = if state.draft_overrides.is_empty() {
        reset_btn
    } else {
        reset_btn.on_press(move |s: &mut S| on_reset(s, ModelDialogAction::ResetAllOverrides))
    };

    let done_btn = PillCtaButton::new("model-done-btn", "Done")
        .tone(TactileTone::Suggested)
        .disabled(!can_confirm)
        .build(kit)
        .min_w(116.0);
    let done_btn = if can_confirm {
        done_btn.on_press(move |s: &mut S| on_done(s, ModelDialogAction::Done))
    } else {
        done_btn
    };

    let footer = row()
        .key("model-selector-footer")
        .w_full()
        .px(18.0)
        .pt(6.0)
        .pb(14.0)
        .items_center()
        .justify_between()
        .gap(10.0)
        .child(apis_link)
        .child(
            row()
                .items_center()
                .gap(10.0)
                .child(reset_btn)
                .child(done_btn),
        );

    let mut dialog_card = col()
        .key("model-selector-dialog")
        .role("dialog")
        .label("Model Selection")
        .w(DIALOG_WIDTH)
        .h(dialog_height(state))
        .max_h_full()
        .min_h(0.0)
        .radius(kit.radius.xl)
        .fill(tok.popover_bg)
        .border(tok.border_width, tok.ink_border)
        .border_layout()
        .box_shadow(tok.shadow_popover)
        // Keeps clicks on inactive fields and between the controls from reaching the backdrop.
        .on_press(|_: &mut S| {})
        .focusable(false)
        .child(header)
        .child(body)
        .child(footer);

    if !state.any_dropdown_open() {
        let on_esc = on_action.clone();
        dialog_card = dialog_card.on_escape(move |s: &mut S, _| {
            on_esc(s, ModelDialogAction::Cancel);
        });
    }

    let on_backdrop = on_action;
    let backdrop = el()
        .key("model-selector-backdrop")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .on_press(move |s: &mut S| on_backdrop(s, ModelDialogAction::Cancel));

    let overlay = el()
        .key("model-selector-overlay")
        .w_full()
        .h_full()
        .py(DIALOG_WINDOW_MARGIN)
        .items_center()
        .justify_center()
        .dialog_scrim(&tok)
        .child(backdrop)
        .child(dialog_card);

    Some(
        kit_root(overlay, layer)
            .key("model-selector-layer")
            .dialog_motion(),
    )
}
