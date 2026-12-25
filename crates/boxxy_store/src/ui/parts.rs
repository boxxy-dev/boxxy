//! What the tabs of the dialog share: cards, loading states, filters, the search field and
//! the badges of their rows.

#![forbid(unsafe_code)]

use crate::schema::LocalInstallState;
use crate::ui::{StatusFilter, StoreAction};
use boxxy_core_widgets::{EditField, PillCtaButton, TactileButton, TactileTone, boxxy_spinner};
use boxxy_themes::{BoxxyChrome, BoxxyTokens, boxxy_tokens, type_scale};
use rune::{Anim, Color, El, Key, TextEdit, Tx, col, el, row, text, text_input};
use rune_kit::{Kit, TextInput};

pub(super) const LIST_WIDTH: f32 = 300.0;

/// The words, keys and actions in which the tabs differ.
pub(super) struct TabParts {
    /// Starts the keys of the tab's own parts.
    pub key: &'static str,
    /// Starts the keys of its filters and search.
    pub item_key: &'static str,
    pub loading: &'static str,
    pub failed: &'static str,
    pub search_hint: &'static str,
    pub search_label: &'static str,
    /// For All, Installed and Updates.
    pub status_help: [&'static str; 3],
    pub set_status: fn(StatusFilter) -> StoreAction,
    pub set_search: fn(String) -> StoreAction,
}

/// A flat card of the dialog: the list, the details and the loading states.
pub(super) fn card(tok: &BoxxyTokens) -> El {
    col()
        .min_h(0.0)
        .radius(10.0)
        .fill(tok.panel(tok.window_bg, tok.popover_bg))
        .border(tok.thin_border, tok.panel_border)
}

pub(super) fn loading_card(tab: &TabParts, tok: &BoxxyTokens) -> El {
    card(tok)
        .key(format!("{}-loading", tab.key))
        .grow(1.0)
        .w_full()
        .center()
        .gap(10.0)
        .child(boxxy_spinner(28.0))
        .child(
            text(tab.loading)
                .shrink()
                .font(type_scale::BODY)
                .color(tok.popover_fg.alpha(0.7)),
        )
}

pub(super) fn failed_card<S: 'static>(
    tab: &TabParts,
    reason: &str,
    kit: &Kit,
    on_action: impl Fn(&mut S, StoreAction) + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    card(&tok)
        .key(format!("{}-failed", tab.key))
        .grow(1.0)
        .w_full()
        .center()
        .px(16.0)
        .gap(10.0)
        .child(boxxy_gpa::icon_el(
            "boxxy-dialog-warning-symbolic",
            36.0,
            tok.popover_fg,
        ))
        .child(
            text(tab.failed)
                .shrink()
                .font(type_scale::TITLE_3)
                .color(tok.popover_fg),
        )
        .child(
            el().max_w(460.0).child(
                text(reason)
                    .shrink()
                    .wrap()
                    .font(type_scale::BODY)
                    .color(tok.popover_fg.alpha(0.7)),
            ),
        )
        .child(
            PillCtaButton::new(format!("{}-try-again", tab.key), "Try Again")
                .build(kit)
                .on_press(move |s: &mut S| on_action(s, StoreAction::RefreshActiveTab)),
        )
}

pub(super) fn notice_banner<S: 'static>(
    tab: &TabParts,
    notice: &str,
    kit: &Kit,
    on_action: impl Fn(&mut S, StoreAction) + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    row()
        .key(format!("{}-notice", tab.key))
        .w_full()
        .px(10.0)
        .py(6.0)
        .gap(8.0)
        .items_center()
        .radius(8.0)
        .fill(tok.warning_bg.alpha(0.18))
        .border(1.0, tok.warning_bg.alpha(0.42))
        .child(boxxy_gpa::icon_el(
            "boxxy-dialog-warning-symbolic",
            15.0,
            tok.warning_text,
        ))
        .child(
            text(notice)
                .grow(1.0)
                .min_w(0.0)
                .shrink()
                .wrap()
                .font(type_scale::em(0.86, 600.0))
                .color(tok.warning_text),
        )
        .child(
            TactileButton::new(format!("{}-retry", tab.key), "Retry")
                .tone(TactileTone::Flat)
                .compact_btn()
                .build(kit)
                .on_press(move |s: &mut S| on_action(s, StoreAction::RefreshActiveTab)),
        )
}

pub(super) fn status_filter<S: 'static>(
    tab: &TabParts,
    current: StatusFilter,
    tok: &BoxxyTokens,
    on_action: &(impl Fn(&mut S, StoreAction) + Clone + 'static),
) -> El {
    let mut group = row()
        .key(format!("{}-status", tab.item_key))
        .role("radiogroup")
        .label("Filter by status")
        .min_h(34.0)
        .px(4.0)
        .py(4.0)
        .gap(2.0)
        .items_center()
        .radius(9.0)
        .fill(tok.trough)
        .border(tok.border_width, tok.control_border);
    for (status, help) in [
        StatusFilter::All,
        StatusFilter::Installed,
        StatusFilter::Updates,
    ]
    .into_iter()
    .zip(tab.status_help)
    {
        let active = current == status;
        let (on_action, set) = (on_action.clone(), tab.set_status);
        let fg = if active { tok.accent_fg } else { tok.card_fg };
        let mut toggle = el()
            .key(format!("{}-filter-{}", tab.item_key, status.label()))
            .role("radio")
            .label(status.label())
            .checked(active)
            .focusable(true)
            .press_on_return()
            .min_h(26.0)
            .px(10.0)
            .center()
            .radius(6.0)
            .hover_motion(Anim::INSTANT, Anim::INSTANT)
            .help(help)
            .on_press(move |s: &mut S| on_action(s, set(status)))
            .child(
                text(status.label())
                    .shrink()
                    .font(type_scale::em(1.0, if active { 700.0 } else { 600.0 }))
                    .color(fg),
            );
        toggle = if active {
            toggle
                .fill(tok.accent)
                .border(tok.thin_border, tok.control_border)
                .box_shadow(tok.shadow_entry)
        } else {
            toggle.hover_fill(tok.accent.alpha(0.16))
        };
        group = group.child(toggle);
    }
    group
}

pub(super) fn search_bar<S: 'static>(
    tab: &TabParts,
    query: &str,
    idle: &TextEdit,
    field: Option<&EditField<'_, S>>,
    kit: &Kit,
    on_action: &(impl Fn(&mut S, StoreAction) + Clone + 'static),
) -> El {
    let tok = boxxy_tokens(kit);
    let set = tab.set_search;
    let input = match field {
        Some(field) => {
            let (access, read) = (field.access.clone(), field.access.clone());
            let (peek, reset) = (field.access.clone(), field.access.clone());
            let (on_change, on_escape) = (on_action.clone(), on_action.clone());
            TextInput::new(field.edit)
                .plain()
                .width(None)
                .height(24.0)
                .text_style(type_scale::BODY.lh(20.0))
                .placeholder(tab.search_hint)
                .label(tab.search_label)
                .on_edit(move |s: &mut S| access(s))
                .on_change(move |s: &mut S, _| {
                    let query = read(s).text.clone();
                    on_change(s, set(query));
                })
                .on_key_preview(move |s: &mut S, ev, _| {
                    let edit = peek(s);
                    if ev.key != Key::Escape || edit.is_composing() || edit.text.is_empty() {
                        return false;
                    }
                    *reset(s) = TextEdit::new("");
                    reset(s).focused = true;
                    on_escape(s, set(String::new()));
                    true
                })
                .build(kit)
        }
        None => text_input(idle, type_scale::BODY)
            .single_line()
            .color(tok.card_fg)
            .placeholder(tab.search_hint, tok.card_fg.alpha(0.5)),
    }
    .key(format!("{}-search", tab.item_key))
    .grow(1.0)
    .min_w(0.0);

    let focused = field.is_some_and(|f| f.edit.focused);
    let mut bar = row()
        .key(format!("{}-search-bar", tab.item_key))
        .grow(1.0)
        .min_w(0.0)
        .min_h(34.0)
        .px(9.0)
        .items_center()
        .radius(9.0)
        .fill(tok.field(tok.card_bg, tok.popover_bg))
        .border(tok.border_width, tok.field_border(focused))
        .box_shadow(tok.shadow_entry)
        .child(boxxy_gpa::icon_el(
            "boxxy-edit-find-symbolic",
            14.0,
            tok.card_fg.alpha(0.68),
        ))
        .child(input);
    if !query.is_empty() {
        let on_clear = on_action.clone();
        let reset = field.map(|f| f.access.clone());
        bar = bar.child(
            el().key(format!("{}-search-clear", tab.item_key))
                .role("button")
                .label("Clear search")
                .focusable(true)
                .press_on_return()
                .size(20.0, 20.0)
                .center()
                .radius(10.0)
                .hover_fill(tok.window_bg)
                .on_press(move |s: &mut S| {
                    if let Some(edit) = &reset {
                        *edit(s) = TextEdit::new("");
                    }
                    on_clear(s, set(String::new()));
                })
                .child(boxxy_gpa::icon_el(
                    "boxxy-entry-clear-symbolic",
                    11.5,
                    tok.card_fg.alpha(0.75),
                )),
        );
    }
    bar
}

/// What a row says about its package. `word` is for an installed one, which stands out when it is
/// `in_use`.
pub(super) fn row_badge(
    state: &LocalInstallState,
    busy: bool,
    word: &str,
    in_use: bool,
    tok: &BoxxyTokens,
) -> Option<El> {
    let pill = |label: &str, weight: f32, fill: Color, fg: Color| {
        el().px(9.0)
            .py(2.0)
            .radius(9999.0)
            .fill(fill)
            .child(text(label).font(type_scale::em(0.74, weight)).color(fg))
    };
    if busy {
        return Some(
            pill("…", 800.0, tok.accent, tok.accent_fg).border(tok.thin_border, tok.control_border),
        );
    }
    match state {
        LocalInstallState::NotInstalled | LocalInstallState::Incompatible { .. } => None,
        LocalInstallState::Installed { .. } if in_use => Some(
            pill(word, 800.0, tok.accent, tok.accent_fg)
                .border(tok.thin_border, tok.control_border),
        ),
        LocalInstallState::Installed { .. } => Some(
            pill(
                word,
                700.0,
                tok.popover_fg.alpha(0.1),
                tok.popover_fg.alpha(0.9),
            )
            .border(1.0, tok.outline(tok.ink_border.alpha(0.6))),
        ),
        LocalInstallState::UpdateAvailable { .. } => Some(
            pill("Update", 800.0, tok.highlight, tok.highlight_fg)
                .border(tok.thin_border, tok.control_border),
        ),
    }
}

/// A tag or category.
pub(super) fn tag_pill(label: &str, tok: &BoxxyTokens) -> El {
    el().px(8.0)
        .py(1.0)
        .radius(9999.0)
        .fill(tok.secondary)
        .border(tok.thin_border, tok.control_border)
        .child(
            text(label)
                .shrink()
                .font(type_scale::em(0.78, 700.0))
                .color(tok.secondary_fg),
        )
}

/// Something to confirm before a package changes.
pub(super) struct Question {
    pub title: String,
    pub body: String,
    pub confirm: &'static str,
    pub tone: TactileTone,
    pub on_confirm: StoreAction,
    pub on_cancel: StoreAction,
}

/// The question over the whole window.
pub(super) fn question_view<S: 'static>(
    question: &Question,
    kit: &Kit,
    on_action: impl Fn(&mut S, StoreAction) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let press = |action: StoreAction| {
        let on_action = on_action.clone();
        move |s: &mut S, _: &mut Tx| on_action(s, action.clone())
    };
    let card = col()
        .key("store-question")
        .role("alertdialog")
        .label(question.title.as_str())
        .modal_tx(false, press(question.on_cancel.clone()))
        .w(420.0)
        .px(18.0)
        .py(16.0)
        .gap(12.0)
        .radius(12.0)
        .fill(tok.popover_bg)
        .border(tok.border_width, tok.ink_border)
        .box_shadow(tok.shadow_popover)
        .child(
            text(question.title.as_str())
                .shrink()
                .wrap()
                .font(type_scale::TITLE_2)
                .color(tok.popover_fg),
        )
        .child(
            text(question.body.as_str())
                .shrink()
                .wrap()
                .font(type_scale::BODY)
                .color(tok.popover_fg.alpha(0.85)),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .justify_end()
                .items_center()
                .child(
                    TactileButton::new("store-question-cancel", "Cancel")
                        .build(kit)
                        .on_press(press(question.on_cancel.clone())),
                )
                .child(
                    TactileButton::new("store-question-confirm", question.confirm)
                        .tone(question.tone)
                        .build(kit)
                        .on_press(press(question.on_confirm.clone())),
                ),
        );
    el().key("store-question-layer")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .dialog_layer(&tok)
        .items_center()
        .justify_center()
        .child(card)
}
