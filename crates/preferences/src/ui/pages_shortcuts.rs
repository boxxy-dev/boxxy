//! Preferences Page 11: Shortcuts, every action with its keys, and a filter.

use crate::ui::controls::{
    pref_card, pref_control_row, pref_group, pref_icon_button, pref_press_row,
};
use crate::ui::page::{PrefPage, PrefRow, SearchQuery};
use crate::ui::shortcut_recorder_view::{SHORTCUT_CAPTURE_KEY, recorder_page};
use crate::ui::{
    PreferencesAction, PreferencesHostSignal, PreferencesLiveControls, PreferencesSubpage,
    PreferencesUiState, ShortcutAction,
};
use boxxy_core_widgets::{TactileButton, TactileTone};
use boxxy_keybindings::{
    Chord, ChordStatus, CompiledKeymap, Modifiers, OutgoingOverride, ShortcutCategory, ShortcutId,
    keymap, spec_for,
};
use boxxy_themes::{BoxxyTokens, boxxy_tokens, type_scale};
use rune::{Color, El, TextEdit, TextStyle, Tx, col, el, row, text};
use rune_kit::{Kit, TextInput};

pub(super) const PILL_TEXT: TextStyle = type_scale::em(0.82, 600.0);

/// Every action with its keys, or the recorder for one of them.
#[must_use]
pub fn shortcuts_page<S, L>(
    state: &PreferencesUiState,
    controls: &PreferencesLiveControls,
    kit: &Kit,
    get_controls: Option<L>,
    on_action: impl Fn(&mut S, PreferencesAction) + Clone + 'static,
) -> PrefPage
where
    S: 'static,
    L: for<'a> Fn(&'a mut S) -> &'a mut PreferencesLiveControls + Clone + 'static,
{
    let km = keymap();
    if let Some(id) = state.recorded_shortcut() {
        return recorder_page(id, state, &km, kit, &on_action);
    }

    // The search of the whole dialog replaces the one of this page.
    let is_searching = !SearchQuery::new(&state.search_query).is_empty();
    let filter = SearchQuery::new(if is_searching {
        ""
    } else {
        &controls.shortcut_search.text
    });

    let tok = boxxy_tokens(kit);
    let mut top = Vec::new();
    if !is_searching && let Some(lens) = get_controls {
        top.push(filter_field(controls, kit, lens));
    }
    if !km.warnings().is_empty() {
        let problems: Vec<String> = km
            .warnings()
            .iter()
            .map(|w| format!("{}: {}", w.key, w.message))
            .collect();
        let message = format!("Problem in keybindings.toml — {}", problems.join(" · "));
        top.push(notice(&message, None, &tok));
    }

    let mut page = PrefPage::new(18.0);
    if !top.is_empty() {
        page = page.top(PrefRow::new(
            col().w_full().gap(12.0).children(top),
            "keybindings.toml problem warning",
        ));
    }
    if filter.is_empty() {
        page = page.child(pref_card(
            "pref-boxed-keybindings-file",
            vec![file_row(&km, kit, &on_action)],
        ));
    }

    let mut is_empty = true;
    for category in ShortcutCategory::ALL {
        let rows: Vec<PrefRow> = ShortcutId::ALL
            .into_iter()
            .filter(|&id| spec_for(id).category == category)
            .map(|id| action_row(id, &km, kit, &on_action))
            .filter(|row| filter.matches("", category.title(), row))
            .collect();
        if !rows.is_empty() {
            is_empty = false;
            page = page.child(pref_group(category.title(), rows));
        }
    }
    if is_empty {
        let typed = controls.shortcut_search.text.trim();
        page = page.footer(
            text(format!("No shortcuts match “{typed}”"))
                .key("pref-shortcuts-empty")
                .font(type_scale::BODY)
                .color(tok.window_fg.alpha(0.66))
                .shrink()
                .wrap_anywhere(),
        );
    }
    page
}

fn filter_field<S, L>(controls: &PreferencesLiveControls, kit: &Kit, lens: L) -> El
where
    S: 'static,
    L: for<'a> Fn(&'a mut S) -> &'a mut PreferencesLiveControls + Clone + 'static,
{
    const LABEL: &str = "Search shortcuts by name or keys";
    let tok = boxxy_tokens(kit);
    let edit = &controls.shortcut_search;
    let clear = lens.clone();
    row()
        .w_full()
        .min_h(38.0)
        .px(12.0)
        .gap(8.0)
        .items_center()
        .radius(kit.radius.lg)
        .fill(tok.card_bg)
        .border(
            tok.border_width,
            if edit.focused {
                tok.accent
            } else {
                tok.ink_border
            },
        )
        .box_shadow(tok.shadow_entry)
        .child(boxxy_gpa::icon_el(
            "boxxy-edit-find-symbolic",
            14.0,
            tok.card_fg.alpha(0.65),
        ))
        .child(
            TextInput::new(edit)
                .plain()
                .width(None)
                .height(24.0)
                .placeholder(LABEL)
                .label(LABEL)
                .on_edit(move |s: &mut S| &mut lens(s).shortcut_search)
                .build(kit)
                .key("pref-shortcut-search")
                .grow(1.0)
                .min_w(0.0),
        )
        .children((!edit.text.is_empty()).then(|| {
            pref_icon_button(
                "pref-shortcut-search-clear",
                "boxxy-entry-clear-symbolic",
                "Clear search",
                false,
                kit,
            )
            .on_press(move |s: &mut S| clear(s).shortcut_search = TextEdit::new(""))
        }))
}

fn file_row<S: 'static>(
    km: &CompiledKeymap,
    kit: &Kit,
    on_action: &(impl Fn(&mut S, PreferencesAction) + Clone + 'static),
) -> PrefRow {
    let (on_edit, on_reset) = (on_action.clone(), on_action.clone());
    let can_reset = km.has_any_custom_overrides();
    let mut reset = TactileButton::new("pref-reset-all-shortcuts", "Reset All")
        .tone(TactileTone::Destructive)
        .disabled(!can_reset)
        .build(kit);
    if can_reset {
        reset = reset.on_press(move |s: &mut S| {
            on_reset(s, PreferencesAction::Shortcuts(ShortcutAction::AskResetAll));
        });
    }
    let buttons = row()
        .items_center()
        .gap(8.0)
        .child(
            TactileButton::new("pref-edit-keybindings-toml", "Edit File")
                .icon("boxxy-document-edit-symbolic")
                .build(kit)
                .on_press(move |s: &mut S| {
                    on_edit(
                        s,
                        PreferencesAction::HostSignal(PreferencesHostSignal::OpenKeybindingsToml),
                    );
                }),
        )
        .child(reset);
    pref_control_row(
        "Custom Keybindings File",
        Some("Stored in keybindings.toml for easy dotfile sharing and manual editing"),
        buttons,
        kit,
    )
    .keywords("Edit File Reset All defaults")
}

/// The keys of `chord` as words: `["Ctrl", "Shift", "Space"]`.
fn key_names(chord: Chord) -> Vec<String> {
    let mut names = chord.key_labels();
    names.pop();
    names.push(Chord::new(chord.key, Modifiers::empty(), false).to_human_string());
    names
}

/// The name of `chord` without the `performable:` of a smart shortcut.
pub(super) fn plain_name(chord: Chord) -> String {
    Chord::new(chord.key, chord.modifiers, false).to_human_string()
}

pub(super) fn chord_text(chord: Chord, font: TextStyle, color: Color) -> El {
    let mut keys = row().items_center().gap(4.0);
    for (index, name) in key_names(chord).into_iter().enumerate() {
        if index > 0 {
            keys = keys.child(text("+").font(font).color(color.alpha(0.48)));
        }
        keys = keys.child(text(name).font(font).color(color));
    }
    keys
}

pub(super) fn pill(tok: &BoxxyTokens) -> El {
    row()
        .items_center()
        .gap(4.0)
        .px(9.0)
        .py(3.0)
        .radius(6.0)
        .fill(tok.window_bg)
        .border(1.5, tok.ink_border.alpha(0.72))
}

fn chord_pill(chord: Chord, tok: &BoxxyTokens) -> El {
    pill(tok).child(chord_text(chord, PILL_TEXT, tok.card_fg))
}

pub(super) fn smart_pill(tok: &BoxxyTokens) -> El {
    el().px(7.0)
        .py(1.0)
        .radius(9999.0)
        .fill(tok.secondary_subtle)
        .help("Goes to the terminal when there is nothing to do")
        .child(
            text("smart")
                .font(type_scale::em(0.70, 700.0))
                .color(tok.secondary_readable),
        )
}

/// A shortcut that another action takes first.
fn overridden_pill(chord: Chord, winner: ShortcutId, tok: &BoxxyTokens) -> El {
    let name = plain_name(chord);
    let end = name.len();
    pill(tok)
        .fill(tok.highlight_subtle)
        .border(1.5, tok.highlight.alpha(0.6))
        .help(format!("Overridden by {}", spec_for(winner).title))
        .child(boxxy_gpa::icon_el(
            "boxxy-vibe-symbolic",
            12.0,
            tok.highlight_readable,
        ))
        .child(
            text(name)
                .font(PILL_TEXT)
                .color(tok.highlight_readable)
                .strike(0, end, None),
        )
}

const fn override_name(over: &OutgoingOverride) -> &'static str {
    match over {
        OutgoingOverride::Action {
            shadowed_action, ..
        } => spec_for(*shadowed_action).title,
        OutgoingOverride::TerminalBuiltin { builtin_label, .. } => builtin_label,
    }
}

/// The keys of an action, with badges for custom ones and for those in the way of others.
fn key_pills(id: ShortcutId, km: &CompiledKeymap, tok: &BoxxyTokens) -> El {
    let diagnostics = km.diagnostics_for(id);
    let mut trailing = row().flex_wrap().items_center().justify_end().gap(6.0);
    if diagnostics.has_outgoing_overrides() {
        let names: Vec<&str> = diagnostics
            .outgoing_overrides
            .iter()
            .map(override_name)
            .collect();
        trailing = trailing.child(
            el().px(6.0)
                .py(4.0)
                .center()
                .radius(9999.0)
                .fill(tok.highlight)
                .border(1.5, tok.ink_border)
                .help(format!("Overrides {}", names.join(", ")))
                .child(boxxy_gpa::icon_el(
                    "boxxy-vibe-symbolic",
                    12.0,
                    tok.highlight_fg,
                )),
        );
    }
    if km.is_customized(id) {
        trailing = trailing.child(
            el().px(8.0)
                .py(2.0)
                .radius(9999.0)
                .fill(tok.secondary_subtle)
                .child(
                    text("Custom")
                        .font(type_scale::CAPTION_HEADING)
                        .color(tok.secondary_readable),
                ),
        );
    }
    for &(chord, status) in &diagnostics.chord_statuses {
        trailing = trailing.child(match status {
            ChordStatus::Active => chord_pill(chord, tok),
            ChordStatus::ShadowedBy(winner) => overridden_pill(chord, winner, tok),
        });
        if chord.performable {
            trailing = trailing.child(smart_pill(tok));
        }
    }
    if diagnostics.chord_statuses.is_empty() {
        trailing = trailing.child(
            el().px(9.0)
                .py(3.0)
                .radius(6.0)
                .fill(tok.card_fg.alpha(0.05))
                .child(
                    text("Unbound")
                        .font(type_scale::em(0.78, 400.0))
                        .color(tok.card_fg.alpha(0.52)),
                ),
        );
    }
    trailing
}

/// Opens the recorder. Shows the keys and whether they are custom or get in the way of others.
fn action_row<S: 'static>(
    id: ShortcutId,
    km: &CompiledKeymap,
    kit: &Kit,
    on_action: &(impl Fn(&mut S, PreferencesAction) + Clone + 'static),
) -> PrefRow {
    let tok = boxxy_tokens(kit);
    let spec = spec_for(id);
    let diagnostics = km.diagnostics_for(id);
    let is_custom = km.is_customized(id);

    let mut trailing = key_pills(id, km, &tok);
    if is_custom {
        let on_reset = on_action.clone();
        let default = default_names(id);
        trailing = trailing.child(
            pref_icon_button(
                &format!("pref-sc-reset-{id}"),
                "boxxy-view-refresh-symbolic",
                &format!("Reset {}", spec.title),
                false,
                kit,
            )
            .help(format!("Reset to default ({default})"))
            .on_press(move |s: &mut S| {
                on_reset(s, PreferencesAction::Shortcuts(ShortcutAction::Reset(id)));
            }),
        );
    }

    let names: Vec<String> = km.chords_for(id).iter().copied().map(plain_name).collect();
    let keys = if names.is_empty() {
        "Unbound".to_string()
    } else {
        names.join(", ")
    };
    let on_open = on_action.clone();
    let mut row = pref_press_row(
        &format!("pref-sc-{id}"),
        spec.title,
        None,
        trailing,
        kit,
        move |s: &mut S, tx: &mut Tx| {
            // A field with the focus would get text from input methods while keys are recorded.
            tx.focus_when_shown(SHORTCUT_CAPTURE_KEY, false);
            on_open(
                s,
                PreferencesAction::SetSubpage(PreferencesSubpage::ShortcutCapture { id }),
            );
        },
    )
    .map(|e| e.label(format!("{}: {keys}", spec.title)))
    .keywords("keybinding keyboard hotkey")
    .keywords(&keys)
    .keywords(id.as_str())
    .keywords(&spec.keywords.join(" "));
    if is_custom {
        row = row.keywords("custom modified");
    }
    if diagnostics.has_outgoing_overrides() || diagnostics.has_shadowed_chords() {
        row = row.keywords("override conflict");
    }
    row
}

pub(super) fn default_names(id: ShortcutId) -> String {
    let defaults = spec_for(id).default_triggers;
    if defaults.is_empty() {
        "Unbound".to_string()
    } else {
        defaults.join(" / ")
    }
}

/// A warning with an optional button.
pub(super) fn notice(message: &str, button: Option<El>, tok: &BoxxyTokens) -> El {
    row()
        .w_full()
        .gap(10.0)
        .px(12.0)
        .py(8.0)
        .items_center()
        .radius(8.0)
        .fill(tok.warning_bg.alpha(0.18))
        .border(1.0, tok.warning_bg.alpha(0.42))
        .child(boxxy_gpa::icon_el(
            "boxxy-dialog-warning-symbolic",
            16.0,
            tok.warning_text,
        ))
        .child(
            text(message)
                .font(type_scale::SUBTITLE)
                .color(tok.window_fg)
                .grow(1.0)
                .min_w(0.0)
                .shrink()
                .wrap_anywhere(),
        )
        .children(button)
}
