//! The "Set Shortcut" subpage: shows the pressed keys, what they get in the way of, and the current
//! shortcuts.

use crate::ui::controls::{pref_icon_button, pref_row_container};
use crate::ui::page::{PrefPage, PrefRow};
use crate::ui::pages_shortcuts::{
    PILL_TEXT, chord_text, default_names, notice, pill, plain_name, smart_pill,
};
use crate::ui::{PreferencesAction, PreferencesSubpage, PreferencesUiState, ShortcutAction};
use boxxy_core_widgets::{BoxxySwitch, TactileButton, TactileTone, labeled_row, row_labels};
use boxxy_keybindings::{
    Chord, ChordStatus, CompiledKeymap, OutgoingOverride, ShortcutId, is_usually_taken_by_desktop,
    spec_for, terminal_builtin_label,
};
use boxxy_themes::{BoxxyTokens, boxxy_tokens, type_scale};
use rune::{El, col, row, text};
use rune_kit::Kit;

/// The area that shows the pressed keys. It has the focus while nothing else on the subpage does.
pub const SHORTCUT_CAPTURE_KEY: &str = "pref-shortcut-capture";

pub(super) fn recorder_page<S: 'static>(
    id: ShortcutId,
    state: &PreferencesUiState,
    km: &CompiledKeymap,
    kit: &Kit,
    on_action: &(impl Fn(&mut S, PreferencesAction) + Clone + 'static),
) -> PrefPage {
    let tok = boxxy_tokens(kit);
    let recorder = state.shortcut_recorder;
    let dim = tok.window_fg.alpha(0.60);
    let caption = |words: String| {
        text(words)
            .font(type_scale::CAPTION)
            .color(dim)
            .shrink()
            .wrap()
    };

    let heading = col()
        .w_full()
        .items_center()
        .gap(3.0)
        .child(
            text(spec_for(id).title)
                .font(type_scale::TITLE_3)
                .color(tok.window_fg)
                .shrink()
                .wrap(),
        )
        .child(caption(format!("Default: {}", default_names(id))));

    let hint = if recorder.pending.is_some() {
        "Enter to save · Backspace to clear · Esc to cancel"
    } else {
        "Esc to cancel · Backspace to disable"
    };
    let capture = col()
        .w_full()
        .items_center()
        .gap(6.0)
        .child(capture_zone(recorder.pending, &tok))
        .child(caption(hint.to_string()));

    let notices = if let Some(reason) = recorder.refused {
        vec![notice(reason, None, &tok)]
    } else if let Some(chord) = recorder.pending {
        pending_notices(id, chord, recorder.smart, km, &tok)
    } else {
        current_notices(id, km, kit, on_action)
    };

    let mut body = col()
        .key("pref-shortcut-recorder")
        .w_full()
        .gap(16.0)
        .child(heading)
        .child(capture)
        .children(current_chips(id, km, kit, on_action));
    if recorder.pending.is_some() && id.supports_performable() {
        body = body.child(smart_switch(recorder.smart, kit, on_action.clone()));
    }
    PrefPage::new(16.0).top(PrefRow::new(
        body.children(notices)
            .child(recorder_buttons(id, recorder.pending, km, kit, on_action)),
        "",
    ))
}

fn capture_zone(pending: Option<Chord>, tok: &BoxxyTokens) -> El {
    let (label, fill, border) = match pending {
        Some(chord) => (
            format!("{}. Press another combination to change", plain_name(chord)),
            0.10,
            1.0,
        ),
        None => ("Press a key combination".to_string(), 0.06, 0.70),
    };
    let zone = col()
        .key(SHORTCUT_CAPTURE_KEY)
        .role("group")
        .label(label)
        .focusable(true)
        .w_full()
        .min_h(96.0)
        .px(16.0)
        .py(20.0)
        .gap(8.0)
        .items_center()
        .justify_center()
        .radius(10.0)
        .fill(tok.accent.alpha(fill))
        .border(1.5, tok.accent.alpha(border));
    let hint = |words: &str, font| {
        text(words)
            .font(font)
            .color(tok.window_fg.alpha(0.60))
            .shrink()
            .wrap()
    };
    match pending {
        Some(chord) => zone
            .child(
                pill(tok)
                    .px(14.0)
                    .py(6.0)
                    .radius(8.0)
                    .fill(tok.accent.alpha(0.16))
                    .border(1.5, tok.accent)
                    .child(chord_text(
                        chord,
                        type_scale::em(1.05, 600.0),
                        tok.window_fg,
                    )),
            )
            .child(hint(
                "Press another combination to change",
                type_scale::CAPTION,
            )),
        None => zone.child(hint("Press a key combination…", type_scale::BODY)),
    }
}

/// The current shortcuts, each with a button to remove it.
fn current_chips<S: 'static>(
    id: ShortcutId,
    km: &CompiledKeymap,
    kit: &Kit,
    on_action: &(impl Fn(&mut S, PreferencesAction) + Clone + 'static),
) -> Option<El> {
    let tok = boxxy_tokens(kit);
    let chords = km.chords_for(id);
    if chords.is_empty() {
        return None;
    }
    let chips = chords.iter().enumerate().map(|(index, &chord)| {
        let on_remove = on_action.clone();
        pill(&tok)
            .pr(4.0)
            .child(chord_text(chord, PILL_TEXT, tok.card_fg))
            .children(chord.performable.then(|| smart_pill(&tok)))
            .child(
                pref_icon_button(
                    &format!("pref-shortcut-remove-{index}"),
                    "boxxy-cross-small-symbolic",
                    &format!("Remove {}", plain_name(chord)),
                    false,
                    kit,
                )
                .size(20.0, 20.0)
                .hit_slop(3.0)
                .press_on_return()
                .on_press(move |s: &mut S| {
                    on_remove(
                        s,
                        PreferencesAction::Shortcuts(ShortcutAction::Remove(chord)),
                    );
                }),
            )
    });
    Some(
        row()
            .w_full()
            .flex_wrap()
            .items_center()
            .gap(8.0)
            .child(
                text("Current")
                    .font(type_scale::CAPTION)
                    .color(tok.window_fg.alpha(0.60)),
            )
            .children(chips.collect::<Vec<_>>()),
    )
}

fn smart_switch<S: 'static>(
    smart: bool,
    kit: &Kit,
    on_action: impl Fn(&mut S, PreferencesAction) + 'static,
) -> El {
    const TITLE: &str = "Smart Shortcut";
    let tok = boxxy_tokens(kit);
    let labels = row_labels(
        TITLE,
        Some("Pass the keys to the terminal when there is nothing to do"),
        kit,
    );
    let switch = BoxxySwitch::new("pref-shortcut-smart", smart)
        .a11y_label(TITLE)
        .build_with_toggle(kit, move |s: &mut S| {
            on_action(s, PreferencesAction::Shortcuts(ShortcutAction::ToggleSmart));
        });
    pref_row_container(labeled_row(labels, switch))
        .radius(kit.radius.lg)
        .fill(tok.panel(tok.card_bg, tok.window_bg))
        .border(tok.border_width, tok.panel_border)
}

/// The other actions that `chord` belongs to.
fn owners(chord: Chord, id: ShortcutId, km: &CompiledKeymap) -> Vec<&'static str> {
    ShortcutId::ALL
        .into_iter()
        .filter(|&other| other != id)
        .filter(|&other| {
            km.chords_for(other)
                .iter()
                .any(|c| c.signature() == chord.signature())
        })
        .map(|other| spec_for(other).title)
        .collect()
}

/// What saving `chord` would get in the way of.
fn pending_notices(
    id: ShortcutId,
    chord: Chord,
    smart: bool,
    km: &CompiledKeymap,
    tok: &BoxxyTokens,
) -> Vec<El> {
    let mut messages = Vec::new();
    let owners = owners(chord, id, km);
    if !owners.is_empty() {
        messages.push(format!(
            "Already used by “{}”. Saving removes it there.",
            owners.join("” and “")
        ));
    }
    let can_be_smart = id.supports_performable();
    if let Some(builtin) = terminal_builtin_label(id, chord)
        && !(smart && can_be_smart)
    {
        messages.push(if can_be_smart {
            format!(
                "Overrides {builtin}. Turn on Smart Shortcut to pass it on when there is nothing to do."
            )
        } else {
            format!("Overrides {builtin} while the terminal is focused.")
        });
    }
    if is_usually_taken_by_desktop(chord) {
        messages
            .push("Your desktop usually keeps these keys, so they may never reach Boxxy.".into());
    }
    messages.iter().map(|m| notice(m, None, tok)).collect()
}

/// What the current shortcuts get in the way of, and what takes them first.
fn current_notices<S: 'static>(
    id: ShortcutId,
    km: &CompiledKeymap,
    kit: &Kit,
    on_action: &(impl Fn(&mut S, PreferencesAction) + Clone + 'static),
) -> Vec<El> {
    let tok = boxxy_tokens(kit);
    let button = |key: String, label: String, action: PreferencesAction| {
        let on_press = on_action.clone();
        TactileButton::new(key, label)
            .compact_btn()
            .build(kit)
            .press_on_return()
            .on_press(move |s: &mut S| on_press(s, action.clone()))
    };
    let go_to = |other: ShortcutId| {
        button(
            format!("pref-shortcut-go-{other}"),
            format!("Go to {}", spec_for(other).title),
            PreferencesAction::SetSubpage(PreferencesSubpage::ShortcutCapture { id: other }),
        )
    };

    let diagnostics = km.diagnostics_for(id);
    let mut notices = Vec::new();
    for &(chord, status) in &diagnostics.chord_statuses {
        if let ChordStatus::ShadowedBy(winner) = status {
            let message = format!(
                "{} runs {} instead, which comes first.",
                plain_name(chord),
                spec_for(winner).title
            );
            notices.push(notice(&message, Some(go_to(winner)), &tok));
        }
    }
    for over in &diagnostics.outgoing_overrides {
        notices.push(match over {
            OutgoingOverride::Action {
                chord,
                shadowed_action,
                shadowed_has_active_alt,
            } => {
                let other = spec_for(*shadowed_action).title;
                let mut message = format!("{} comes before {other}.", plain_name(*chord));
                if *shadowed_has_active_alt {
                    message.push_str(" Its other shortcut still works.");
                }
                notice(&message, Some(go_to(*shadowed_action)), &tok)
            }
            OutgoingOverride::TerminalBuiltin {
                chord,
                builtin_label,
                can_make_performable,
            } => {
                let message = format!(
                    "{} overrides {builtin_label} while the terminal is focused.",
                    plain_name(*chord)
                );
                let make_smart = can_make_performable.then(|| {
                    button(
                        format!("pref-shortcut-make-smart-{chord}"),
                        "Make Smart".to_string(),
                        PreferencesAction::Shortcuts(ShortcutAction::MakeSmart(*chord)),
                    )
                });
                notice(&message, make_smart, &tok)
            }
        });
    }
    notices
}

fn recorder_buttons<S: 'static>(
    id: ShortcutId,
    pending: Option<Chord>,
    km: &CompiledKeymap,
    kit: &Kit,
    on_action: &(impl Fn(&mut S, PreferencesAction) + Clone + 'static),
) -> El {
    let button = |key: &str, label: &str, tone: TactileTone, action: PreferencesAction| {
        let on_press = on_action.clone();
        TactileButton::new(key, label)
            .tone(tone)
            .build(kit)
            .press_on_return()
            .on_press(move |s: &mut S| on_press(s, action.clone()))
    };
    let shortcut = PreferencesAction::Shortcuts;
    let current = km.chords_for(id);

    let mut left = row().gap(8.0);
    if !current.is_empty() {
        left = left.child(button(
            "pref-shortcut-disable",
            "Disable",
            TactileTone::Destructive,
            shortcut(ShortcutAction::Disable),
        ));
    }
    if km.is_customized(id) {
        left = left.child(button(
            "pref-shortcut-reset",
            "Reset",
            TactileTone::Default,
            shortcut(ShortcutAction::Reset(id)),
        ));
    }

    let mut right = row().gap(8.0).child(button(
        "pref-shortcut-cancel",
        "Cancel",
        TactileTone::Default,
        PreferencesAction::SetSubpage(PreferencesSubpage::None),
    ));
    if let Some(chord) = pending {
        if !current.is_empty() && !current.iter().any(|c| c.signature() == chord.signature()) {
            right = right.child(
                button(
                    "pref-shortcut-add",
                    "Add",
                    TactileTone::Default,
                    shortcut(ShortcutAction::Add),
                )
                .help("Keep the current shortcut and add this one"),
            );
        }
        let label = if owners(chord, id, km).is_empty() {
            "Save"
        } else {
            "Replace"
        };
        right = right.child(button(
            "pref-shortcut-save",
            label,
            TactileTone::Suggested,
            shortcut(ShortcutAction::Save),
        ));
    } else {
        right = right.child(
            TactileButton::new("pref-shortcut-save", "Save")
                .tone(TactileTone::Suggested)
                .disabled(true)
                .build(kit),
        );
    }
    row()
        .w_full()
        .flex_wrap()
        .gap(8.0)
        .justify_between()
        .child(left)
        .child(right)
}
