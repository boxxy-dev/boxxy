//! The card above the composer that says what the agent wants to do.

use boxxy_themes::{BoxxyChrome, boxxy_tokens, type_scale};
use rune::{El, ScrollSpec, Tx, auto_grow, col, el, text, text_input};
use rune_kit::Kit;

use super::Proposal;
use crate::msgbar::composer::{ComposerBinding, ComposerEvent};

const MAX_FIELD_LINES: usize = 8;
const MAX_DETAIL_HEIGHT: f32 = 160.0;
const SCRIPT_PREVIEW_LINES: usize = 15;

fn script_preview(script: &str) -> String {
    let mut lines = script.lines();
    let mut preview = lines
        .by_ref()
        .take(SCRIPT_PREVIEW_LINES)
        .collect::<Vec<_>>()
        .join("\n");
    if lines.next().is_some() {
        preview.push_str("\n\n... (truncated for preview)");
    }
    preview
}

/// `kit` carries the drawer's text scale. `binding` makes a command editable and holds a script's template values.
pub(crate) fn proposal_card_view<S: 'static>(
    proposal: &Proposal,
    binding: Option<&ComposerBinding<'_, S>>,
    incognito: bool,
    kit: &Kit,
    on_accept: impl Fn(&mut S, &mut Tx) + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let mono = tok.scaled(type_scale::BODY.mono());
    let binding = binding.filter(|_| proposal.field_text().is_some());
    let (title, detail) = match proposal {
        Proposal::Command {
            command,
            target_pane_label,
            ..
        } => (
            match target_pane_label.as_deref().filter(|l| !l.is_empty()) {
                Some(label) => format!("Proposed Command for {label}"),
                None => "Proposed Command".to_string(),
            },
            if binding.is_some() {
                String::new()
            } else {
                command.clone()
            },
        ),
        Proposal::FileWrite { path, .. } => ("Proposed File Write".to_string(), path.clone()),
        Proposal::FileDelete { path } => ("Proposed File Delete".to_string(), path.clone()),
        Proposal::KillProcess { pid, name } => {
            ("Kill Process".to_string(), format!("{name} (PID {pid})"))
        }
        Proposal::BackgroundCommand { command, .. } => {
            ("Background Command".to_string(), command.clone())
        }
        Proposal::Bookmark {
            filename, script, ..
        } => (format!("Run {filename}"), script_preview(script)),
        Proposal::GetClipboard => (
            "Read Clipboard".to_string(),
            "Allow character to read clipboard?".to_string(),
        ),
        Proposal::SetClipboard(value) => ("Write Clipboard".to_string(), value.clone()),
        Proposal::None => ("Proposal".to_string(), String::new()),
    };

    let mut card = col()
        .key("overlay-proposal-card")
        .w_full()
        .px(12.0)
        .py(8.0)
        .gap(4.0)
        .radius(8.0)
        .fill(tok.card_bg)
        .border(tok.border_width, tok.accent)
        .box_shadow(tok.shadow_control)
        .child(
            text(title)
                .role("status")
                .shrink()
                .truncate()
                .font(tok.scaled(type_scale::HEADING))
                .color(tok.accent),
        );
    if let Proposal::BackgroundCommand { explanation, .. } = proposal
        && !explanation.is_empty()
    {
        card = card.child(
            text(explanation.clone())
                .w_full()
                .font(tok.scaled(type_scale::BODY))
                .color(tok.card_fg),
        );
    }
    if !detail.is_empty() {
        card = card.child(
            col()
                .key("overlay-proposal-detail")
                .w_full()
                .max_h(MAX_DETAIL_HEIGHT)
                .min_h(0.0)
                .scroll(ScrollSpec::default())
                .child(
                    text(detail)
                        .w_full()
                        .selectable(true)
                        .font(mono)
                        .color(tok.card_fg),
                )
                .boxxy_scroll_bar(&tok),
        );
    }
    let note = proposal
        .always_allow_note()
        .or_else(|| proposal.trust_folder_note())
        .map(|note| {
            text(note)
                .key("overlay-offer-note")
                .w_full()
                .wrap_anywhere()
                .font(tok.scaled(type_scale::CAPTION))
                .color(tok.card_fg.alpha(0.7))
        });
    let Some(binding) = binding else {
        return card.children(note);
    };

    let (label, placeholder) = match proposal {
        Proposal::Bookmark { placeholders, .. } => ("Template values", placeholders.join(", ")),
        _ => ("Command", String::new()),
    };
    let on_change = binding.sender();
    let field = text_input(binding.proposal, mono)
        .key(proposal_field_key(binding.pane_id()))
        .label(label)
        .w_full()
        .color(tok.card_fg)
        .placeholder(placeholder, tok.card_fg.alpha(0.5))
        .private_input(incognito)
        .on_edit_opt(binding.proposal_lens())
        .on_input_change(move |s: &mut S, tx: &mut Tx| {
            on_change(s, ComposerEvent::ProposalEdited, tx);
        })
        .on_submit(on_accept);
    card.child(
        el().w_full()
            .px(8.0)
            .py(5.0)
            .radius(6.0)
            .fill(tok.field(tok.window_bg, tok.card_bg))
            .border(
                1.0,
                tok.field_border_or(tok.ink_border.alpha(0.4), binding.proposal.focused),
            )
            .child(auto_grow(field, 1, MAX_FIELD_LINES)),
    )
    .children(note)
}

#[must_use]
pub fn proposal_field_key(pane_id: &str) -> String {
    format!("overlay-proposal-field-{pane_id}")
}
