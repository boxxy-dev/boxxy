//! The drawer's layout. From the top: body, waiting proposal, composer, action row.

use boxxy_themes::{BoxxyChrome, BoxxyTokens, boxxy_tokens, kit_with_text_scale, type_scale};
use boxxy_viewer::structured_viewer_view;
use rune::{Curve, DropFeedback, Easing, El, ScrollSpec, Transition, Tx, col, el, row, text};
use rune_kit::Kit;

use super::action_row::overlay_action_row;
use super::{OverlayAction, TerminalOverlayState};
use crate::character_picker::character_picker_view;
use crate::folder_offer::folder_offer_view;
use crate::msgbar::{
    composer::{ComposerBinding, ComposerEvent},
    plus_menu::plus_menu_view,
    view::{attach_anchor_key, msgbar_view},
};
use crate::proposal::proposal_card_view;
use crate::state::OverlayState;
use crate::vibe_prompt::vibe_prompt_view;

/// Space between the drawer's edge and its content.
const SIDE_PADDING: f32 = 20.0;
/// Shell left visible below the drawer when `bottom_gap` is on.
const BOTTOM_GAP: f32 = 80.0;
const CROSSFADE_SECS: f32 = 0.22;
const MAX_PICKER_WIDTH: f32 = 880.0;

/// Renders the drawer into a pane of `avail_width`, which it fills. `conversation` scrolls itself.
#[must_use]
pub fn terminal_overlay_view<S: 'static>(
    state: &TerminalOverlayState,
    avail_width: f32,
    kit: &Kit,
    conversation: Option<El>,
    composer: Option<&ComposerBinding<'_, S>>,
    on_action: impl Fn(&mut S, OverlayAction, &mut Tx) + Clone + 'static,
) -> El {
    if !state.revealed {
        return el().key("terminal-overlay-hidden");
    }
    let tok = boxxy_tokens(kit);
    let fade = Curve::tween(CROSSFADE_SECS, Easing::EASE_IN_OUT);

    let mut drawer = col()
        .key("terminal-overlay-drawer")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .fill(tok.window_bg);
    if state.bottom_gap {
        drawer = drawer.box_shadow(tok.shadow_popover);
    }
    if state.incognito {
        drawer = drawer.child(incognito_banner(&tok));
    }
    drawer = drawer.child(overlay_body(
        state,
        avail_width,
        kit,
        conversation,
        composer.map_or("", |c| c.pane_id()),
        on_action.clone(),
    ));

    let mut bottom = col()
        .key("overlay-bottom")
        .w_full()
        .px(SIDE_PADDING)
        .pt(12.0)
        .pb(12.0)
        .gap(10.0);
    if let OverlayState::Action(ref proposal) = state.overlay_state {
        let on_accept = on_action.clone();
        let kit = kit_with_text_scale(kit, state.overlay_font_scale);
        bottom = bottom.child(proposal_card_view(
            proposal,
            composer,
            state.incognito,
            &kit,
            move |s, tx| {
                on_accept(s, OverlayAction::AcceptProposal, tx);
            },
        ));
    }
    if let Some(dir) = &state.folder_offer {
        let on_answer = on_action.clone();
        bottom = bottom.child(folder_offer_view(dir, kit, move |s, switch, tx| {
            on_answer(s, OverlayAction::AnswerFolderOffer(switch), tx);
        }));
    }
    let on_msg = on_action.clone();
    bottom = bottom
        .child(msgbar_view(
            &state.msgbar,
            composer,
            state.placeholder(),
            state.overlay_font_scale,
            avail_width - 2.0 * SIDE_PADDING,
            state.incognito,
            kit,
            move |s, a, tx| on_msg(s, OverlayAction::MsgBar(a), tx),
        ))
        .child(overlay_action_row(state, kit, on_action.clone()));
    drawer = drawer.child(bottom);
    if state.bottom_gap {
        drawer = drawer.child(el().w_full().h(tok.border_width).fill(tok.ink_border));
    }

    let mut root = col()
        .key("terminal-overlay")
        .w_full()
        .h_full()
        .min_h(0.0)
        .transition(Transition::opacity())
        .transition_motion(fade, fade)
        .child(drawer);
    if state.bottom_gap {
        root = root.child(el().w_full().h(BOTTOM_GAP));
    }
    if let Some(c) = composer {
        let (on_drop, on_hover) = (c.sender(), c.sender());
        root = root
            .drop_feedback(|_: &S, _| DropFeedback::copy())
            .on_drop_files(move |s: &mut S, paths, tx: &mut Tx| {
                on_drop(s, ComposerEvent::Drop(paths), tx);
            })
            .on_drop_hover(move |s: &mut S, over, tx: &mut Tx| {
                on_hover(s, ComposerEvent::DropHover(over), tx);
            });
    }
    if state.msgbar.plus_open {
        let on_msg = on_action.clone();
        root = root.children(plus_menu_view(
            &state.msgbar,
            state.incognito,
            attach_anchor_key(composer.map_or("", |c| c.pane_id())),
            kit,
            move |s, a, tx| on_msg(s, OverlayAction::MsgBar(a), tx),
        ));
    }
    if let Some(prompt) = &state.vibe_prompt {
        root = root.child(vibe_prompt_view(
            prompt,
            avail_width,
            kit,
            move |s, trust, tx| {
                on_action(s, OverlayAction::AnswerVibePrompt(trust), tx);
            },
        ));
    }
    root
}

/// The conversation, the character picker, or nothing until the first reply.
fn overlay_body<S: 'static>(
    state: &TerminalOverlayState,
    avail_width: f32,
    kit: &Kit,
    conversation: Option<El>,
    pane_id: &str,
    on_action: impl Fn(&mut S, OverlayAction, &mut Tx) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let body = col().w_full().grow(1.0).min_h(0.0);
    if let Some(conversation) = conversation {
        return body.key("overlay-conversation").child(conversation);
    }
    if state.shows_picker() {
        let width = (avail_width - 32.0).clamp(200.0, MAX_PICKER_WIDTH);
        let picker = character_picker_view(&state.picker, pane_id, width, kit, move |s, a, tx| {
            on_action(s, OverlayAction::Picker(a), tx);
        });
        return body
            .key("overlay-picker")
            .scroll(ScrollSpec::default())
            .child(
                col()
                    .w_full()
                    .min_h_frac(1.0)
                    .justify_center()
                    .items_center()
                    .child(el().w(width).child(picker)),
            )
            .boxxy_scroll_bar(&tok);
    }
    if state.diagnosis_viewer.blocks.is_empty() {
        return body.key("overlay-empty");
    }
    body.key("overlay-diagnosis")
        .px(SIDE_PADDING)
        .py(12.0)
        .scroll(ScrollSpec { stick_bottom: true })
        .child(structured_viewer_view(
            &state.diagnosis_viewer,
            (avail_width - 2.0 * SIDE_PADDING).max(200.0),
            &kit_with_text_scale(kit, state.overlay_font_scale),
            |_: &mut S, _, _| {},
        ))
        .boxxy_scroll_bar(&tok)
}

fn incognito_banner(tok: &BoxxyTokens) -> El {
    row()
        .key("incognito-banner")
        .w_full()
        .px(SIDE_PADDING)
        .py(6.0)
        .items_center()
        .fill(tok.highlight_subtle)
        .child(
            text("Inco Gnito · Ephemeral session (not saved to history or memory)")
                .shrink()
                .truncate()
                .font(type_scale::CAPTION)
                .color(tok.highlight_readable),
        )
}
