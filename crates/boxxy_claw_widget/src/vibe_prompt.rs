//! Asks before Vibe Mode first runs in a folder, or says why it cannot.

use boxxy_core_widgets::{TactileButton, TactileTone};
use boxxy_themes::{BoxxyChrome, boxxy_tokens, type_scale};
use rune::{El, Tx, col, el, row, text};
use rune_kit::Kit;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VibePrompt {
    /// Offers to trust this folder.
    Trust(String),
    /// The folder can never be trusted, for this reason.
    Refused(String),
}

impl VibePrompt {
    #[must_use]
    pub const fn heading(&self) -> &'static str {
        match self {
            Self::Trust(_) => "Trust Folder for Vibe Mode?",
            Self::Refused(_) => "Cannot Enable Vibe Mode Here",
        }
    }

    #[must_use]
    pub fn body(&self) -> String {
        match self {
            Self::Trust(dir) => format!(
                "Allow characters in Vibe Mode to automatically run safe commands and edit files inside:\n\n{dir}\n\n(including its subfolders) without asking each time? You can manage trusted folders anytime in Preferences → Toolbox & Permissions."
            ),
            Self::Refused(reason) => format!(
                "{reason}\n\nNavigate to a project folder (for example, cd ~/Projects or cd ~/test) or manage trusted folders in Preferences → Toolbox & Permissions."
            ),
        }
    }
}

/// The dialog over the drawer. `on_answer` gets `true` only for "Trust & Enable".
#[must_use]
pub fn vibe_prompt_view<S: 'static>(
    prompt: &VibePrompt,
    avail_width: f32,
    kit: &Kit,
    on_answer: impl Fn(&mut S, bool, &mut Tx) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let button = |key, label, tone, answer| {
        let on_answer = on_answer.clone();
        TactileButton::new(key, label)
            .tone(tone)
            .build(kit)
            .press_on_return()
            .on_press(move |s: &mut S, tx: &mut Tx| on_answer(s, answer, tx))
    };
    let actions = row().w_full().gap(8.0).justify_end().items_center();
    let actions = match prompt {
        VibePrompt::Trust(_) => actions
            .child(button("vibe-cancel", "Cancel", TactileTone::Default, false))
            .child(
                button("vibe-trust", "Trust & Enable", TactileTone::Suggested, true).autofocus(),
            ),
        VibePrompt::Refused(_) => {
            actions.child(button("vibe-ok", "OK", TactileTone::Default, false).autofocus())
        }
    };
    let card = col()
        .key("vibe-prompt")
        .role("alertdialog")
        .label(prompt.heading())
        .w(420.0_f32.min((avail_width - 24.0).max(200.0)))
        .px(18.0)
        .py(16.0)
        .gap(12.0)
        .radius(12.0)
        .fill(tok.popover_bg)
        .border(tok.border_width, tok.ink_border)
        .box_shadow(tok.shadow_popover)
        .child(
            text(prompt.heading())
                .w_full()
                .wrap()
                .font(type_scale::TITLE_2)
                .color(tok.popover_fg),
        )
        .child(
            text(prompt.body())
                .w_full()
                .wrap()
                .font(type_scale::BODY)
                .color(tok.popover_fg.alpha(0.85)),
        )
        .child(actions);
    let on_dismiss = on_answer;
    el().key("vibe-prompt-backdrop")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .dialog_layer(&tok)
        .center()
        .modal_tx(false, move |s: &mut S, tx: &mut Tx| {
            on_dismiss(s, false, tx);
        })
        .child(card)
}
