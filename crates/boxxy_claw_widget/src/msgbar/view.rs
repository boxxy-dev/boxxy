//! The composer row: `+`, the text field, what is loading, and the Sleep and Vibe icons.

use boxxy_claw_protocol::SlashCommand;
use boxxy_core_widgets::{AutocompletePopover, TactileButton, TactileTone};
use boxxy_themes::{BoxxyTokens, boxxy_tokens, type_scale};
use rune::{
    El, KeyEvent, PillStyle, Side, Span, TextEdit, TextStyle, Tx, auto_grow, col, el, row, text,
    text_input,
};
use rune_kit::Kit;

use super::composer::{ComposerBinding, ComposerEvent};
use super::{MENTION_PILL, MsgBarAction, MsgBarState};

/// Scans `text` for whitespace-delimited `@file` and `:character` tokens and returns Rune `Span`s.
#[must_use]
pub fn compute_mention_spans(text: &str, tok: &BoxxyTokens) -> Vec<Span> {
    let mut spans = Vec::new();
    let bytes = text.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i > start + 1 {
            let token = &text[start..i];
            if token.starts_with('@') {
                spans.push(
                    Span::new(start, i)
                        .bold()
                        .color(tok.secondary_readable)
                        .bg(tok.secondary_subtle, 2.0),
                );
            } else if token.starts_with(':') {
                spans.push(
                    Span::new(start, i)
                        .bold()
                        .color(tok.highlight_readable)
                        .bg(tok.highlight_subtle, 2.0),
                );
            }
        }
    }

    spans
}

/// Highlights the mentions in a text field, whether typed or accepted as pills.
pub(crate) fn with_mentions(field: El, edit: &TextEdit, tok: &BoxxyTokens) -> El {
    let pill = PillStyle::default()
        .bg(tok.secondary_subtle)
        .fg(tok.secondary_readable);
    let character_pill = PillStyle::default()
        .bg(tok.highlight_subtle)
        .fg(tok.highlight_readable);
    let mut mentions = compute_mention_spans(&edit.text, tok);
    mentions.retain(|span| {
        !edit
            .pills()
            .any(|(pill, _)| pill.contains(&(span.start as usize)))
    });
    field
        .spans(mentions)
        .pill_style(move |id| match id.strip_prefix(MENTION_PILL) {
            Some(mention) if mention.starts_with(':') => character_pill,
            _ => pill,
        })
}

/// Composer text size at 100% overlay zoom (`.boxxy-msgbar textview`, 1.1em).
const BASE_COMPOSER_FONT_PX: f32 = type_scale::BASE_PX * 1.1;

/// Lines the composer grows to before it scrolls inside.
const MAX_COMPOSER_LINES: usize = 8;

/// Key of a pane's text field. Panes show side by side, so their keys must differ.
#[must_use]
pub fn composer_field_key(pane_id: &str) -> String {
    format!("msgbar-input-{pane_id}")
}

/// Key of a pane's `+` button, which its menu opens from.
pub(crate) fn attach_anchor_key(pane_id: &str) -> String {
    format!("msgbar-attach-{pane_id}")
}

/// Key of a pane's suggestions.
#[must_use]
pub fn completions_key(pane_id: &str) -> String {
    format!("msgbar-completions-{pane_id}")
}

const COMPLETIONS_WIDTH: f32 = 540.0;

/// Renders the `MsgBar` composer row and optional floating `AutocompletePopover`.
#[must_use]
#[allow(clippy::too_many_arguments)]
pub fn msgbar_view<S: 'static>(
    state: &MsgBarState,
    composer: Option<&ComposerBinding<'_, S>>,
    placeholder: String,
    font_scale: f32,
    avail_width: f32,
    incognito: bool,
    kit: &Kit,
    on_action: impl Fn(&mut S, MsgBarAction, &mut Tx) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let pane_id = composer.map_or("", |c| c.pane_id());
    let font_size = (BASE_COMPOSER_FONT_PX * font_scale.clamp(0.60, 2.20)).round();
    let blank;
    let edit = if let Some(c) = composer {
        c.edit
    } else {
        blank = TextEdit::new("");
        &blank
    };

    let attach_btn = el().key(attach_anchor_key(pane_id)).child(
        TactileButton::new("msgbar-attach", "")
            .icon("boxxy-plus-symbolic")
            .a11y_label("Message options")
            .tone(TactileTone::Flat)
            .selected(state.plus_open)
            .compact_btn()
            .build(kit)
            .keyboard_focus_only()
            .preserve_focus_on_press(true)
            .help("Add photos & files or session options (/vibe, /sleep, /pin, /web)")
            .on_press(move |s: &mut S, tx: &mut Tx| on_action(s, MsgBarAction::TogglePlusMenu, tx)),
    );

    let input_style = TextStyle::new(font_size, 400.0).lh(font_size * 1.4);
    let field_key = composer_field_key(pane_id);
    // The message can follow `/incognito` in the same text, before the mode is on.
    let private = incognito
        || matches!(
            SlashCommand::parse(&edit.text),
            Some((SlashCommand::Incognito, _))
        );
    let mut field = text_input(edit, input_style)
        .key(field_key.clone())
        .label("Message")
        .w_full()
        .color(tok.card_fg)
        .placeholder(placeholder, tok.card_fg.alpha(0.5))
        .private_input(private);
    field = with_mentions(field, edit, &tok);
    let mut input_el = el()
        .key("msgbar-input-box")
        .grow(1.0)
        .min_w(0.0)
        .px(8.0)
        .py(6.0);
    if let Some(help) = state.hovered_help() {
        input_el = input_el.help(help);
    }
    if let Some(c) = composer {
        let (on_change, on_caret, on_key, on_paste, on_submit) =
            (c.sender(), c.sender(), c.sender(), c.sender(), c.sender());
        field = field
            .on_edit_opt(c.lens())
            .on_input_change(move |s: &mut S, tx: &mut Tx| {
                on_change(s, ComposerEvent::Edited, tx);
            })
            .on_input_selection(move |s: &mut S, tx: &mut Tx| {
                on_caret(s, ComposerEvent::CaretMoved, tx);
            })
            .on_key_preview(move |s: &mut S, ev: &KeyEvent, tx: &mut Tx| {
                on_key(s, ComposerEvent::Key(ev), tx)
            })
            .on_input_paste(move |s: &mut S, content, tx: &mut Tx| {
                on_paste(s, ComposerEvent::Paste(content), tx)
            })
            .on_submit(move |s: &mut S, tx: &mut Tx| {
                on_submit(s, ComposerEvent::Submit, tx);
            });
        if edit.pills().next().is_some() {
            let (on_hover, on_leave) = (c.sender(), c.sender());
            input_el = input_el
                .on_pointer_move_local(move |_: &mut S, p, tx: &mut Tx| {
                    let on_hover = on_hover.clone();
                    tx.live_only();
                    tx.text_offset_at(
                        field_key.clone(),
                        p.window_x,
                        p.window_y,
                        move |s: &mut S, offset, tx| {
                            on_hover(s, ComposerEvent::Hover(offset), tx);
                        },
                    );
                })
                .on_hover_change(move |s: &mut S, inside, tx: &mut Tx| {
                    if inside {
                        tx.live_only();
                    } else {
                        on_leave(s, ComposerEvent::Hover(None), tx);
                    }
                });
        }
    }
    input_el = input_el.child(auto_grow(
        field,
        1,
        // A long placeholder must not grow an empty field.
        if edit.text.is_empty() {
            1
        } else {
            MAX_COMPOSER_LINES
        },
    ));

    let mut badges = row().gap(8.0).items_center();
    if let Some(label) = state.loading_label() {
        badges = badges.child(
            text(label)
                .key("msgbar-loading")
                .role("status")
                .font(type_scale::CAPTION)
                .color(tok.card_fg.alpha(0.7)),
        );
    }
    for (key, icon, label, on) in [
        (
            "msgbar-sleep-icon",
            "boxxy-bedtime-symbolic",
            "Sleep Mode Active",
            state.is_sleep,
        ),
        (
            "msgbar-vibe-icon",
            "boxxy-vibe-symbolic",
            "Vibe Mode Active",
            state.is_vibe,
        ),
    ] {
        if on {
            badges = badges.child(
                el().key(key)
                    .role("img")
                    .label(label)
                    .help(label)
                    .child(boxxy_gpa::icon_el(icon, 16.0, tok.warning_text)),
            );
        }
    }

    let bar_key = format!("msgbar-row-{pane_id}");
    let field_bg = tok.field(tok.card_bg, tok.window_bg);
    let mut bar = row()
        .key(bar_key.clone())
        .w_full()
        .px(8.0)
        .py(6.0)
        .gap(8.0)
        .items_center()
        .radius(10.0)
        .fill(field_bg)
        .border(
            tok.border_width,
            tok.field_border_or(tok.ink_border, edit.focused),
        )
        .box_shadow(tok.shadow_control)
        .child(attach_btn)
        .child(input_el)
        .child(badges);
    if state.drop_hover {
        bar = bar
            .fill(field_bg.mix(tok.accent, 0.12))
            .border(tok.border_width, tok.accent);
    }

    let mut wrapper = col().key("msgbar-root").w_full().gap(6.0);
    if let Some(c) = composer
        && state.autocomplete.open
        && edit.focused
    {
        let on_pick = c.sender();
        wrapper = wrapper.child(
            AutocompletePopover::new(completions_key(pane_id), &state.autocomplete)
                .width(COMPLETIONS_WIDTH.min(avail_width))
                .anchored_to(bar_key, Side::Top)
                .build(kit, move |s: &mut S, idx, tx| {
                    on_pick(s, ComposerEvent::AcceptCompletion(idx), tx);
                }),
        );
    }

    wrapper.child(bar)
}
