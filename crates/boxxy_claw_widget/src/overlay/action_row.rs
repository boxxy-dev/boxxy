//! The row under the composer: the drawer's buttons and what the agent is doing, then a tip.

use boxxy_core_widgets::{TactileButton, TactileTone};
use boxxy_themes::{boxxy_tokens, type_scale};
use rune::{El, Tx, row, text};
use rune_kit::Kit;

use super::{OverlayAction, TerminalOverlayState};
use crate::btw::btw_button_view;
use crate::claw_indicator::claw_thinking_pill_view;
use crate::proposal::Proposal;
use crate::state::{OverlayMode, OverlayState};

pub(super) fn overlay_action_row<S: 'static>(
    state: &TerminalOverlayState,
    kit: &Kit,
    on_action: impl Fn(&mut S, OverlayAction, &mut Tx) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let button = |btn: El, action: OverlayAction| {
        let on_action = on_action.clone();
        btn.on_press(move |s: &mut S, tx: &mut Tx| on_action(s, action.clone(), tx))
    };

    let mut start = row()
        .key("overlay-actions")
        .gap(8.0)
        .items_center()
        .min_w(0.0)
        .shrink();
    if state.mode == OverlayMode::Claw {
        start = start.child(
            button(
                TactileButton::new("overlay-open-sidebar", "")
                    .icon("boxxy-bug-symbolic")
                    .a11y_label("Open in Sidebar")
                    .tone(TactileTone::Flat)
                    .build(kit)
                    .help("Open in Sidebar"),
                OverlayAction::ToggleSidebar,
            )
            .preserve_focus_on_press(true),
        );
    }
    match state.overlay_state {
        OverlayState::Thinking => {
            let on_indicator = on_action.clone();
            start = start.child(claw_thinking_pill_view(
                &state.indicator,
                kit,
                move |s, a, tx| on_indicator(s, OverlayAction::Indicator(a), tx),
            ));
        }
        OverlayState::Action(ref proposal) => {
            let reject_tone = match proposal {
                Proposal::Bookmark { .. } => TactileTone::default(),
                _ => TactileTone::Destructive,
            };
            start = start
                .child(button(
                    TactileButton::new("overlay-reject", proposal.reject_label())
                        .tone(reject_tone)
                        .build(kit),
                    OverlayAction::RejectProposal,
                ))
                .child(button(
                    TactileButton::new("overlay-accept", proposal.approve_label())
                        .tone(TactileTone::Suggested)
                        .build(kit),
                    OverlayAction::AcceptProposal,
                ));
            if let Some(label) = proposal.always_allow_label() {
                start = start.flex_wrap().child(button(
                    TactileButton::new("overlay-always-allow", label)
                        .build(kit)
                        .shrink()
                        .min_w(0.0)
                        .press_on_return(),
                    OverlayAction::AlwaysAllow,
                ));
            }
            if proposal.trust_folder().is_some() {
                start = start.flex_wrap().child(button(
                    TactileButton::new("overlay-trust-folder", "Trust this folder")
                        .build(kit)
                        .shrink()
                        .min_w(0.0)
                        .press_on_return(),
                    OverlayAction::TrustFolder,
                ));
            }
        }
        // There is no answer to say "Okay" to yet.
        OverlayState::Idle if state.shows_picker() => {}
        OverlayState::Idle | OverlayState::Pending => {
            start = start.child(button(
                TactileButton::new("overlay-ok", "Okay")
                    .tone(TactileTone::Secondary)
                    .build(kit),
                OverlayAction::DismissOkay,
            ));
        }
    }
    if state.shows_btw() {
        let on_btw = on_action.clone();
        start = start.child(btw_button_view(&state.btw, kit, move |s, a, tx| {
            on_btw(s, OverlayAction::Btw(a), tx);
        }));
    }
    if state.is_escape_armed() {
        start = start.child(
            text("Press Escape again to interrupt")
                .key("overlay-escape-hint")
                .role("status")
                .shrink()
                .truncate()
                .font(type_scale::CAPTION_HEADING)
                .color(tok.warning_text),
        );
    }

    let mut tip = row()
        .key("overlay-tip-slot")
        .grow(1.0)
        .min_w(0.0)
        .px(12.0)
        .justify_center();
    if let Some(label) = state
        .tips
        .current_tip()
        .filter(|_| !state.is_escape_armed())
    {
        tip = tip.child(
            text(label)
                .key(format!("overlay-tip-{label}"))
                .shrink()
                .truncate()
                .font(type_scale::CAPTION)
                .color(tok.window_fg.alpha(0.55))
                .help(label),
        );
    }

    row()
        .key("overlay-action-row")
        .w_full()
        .min_h(38.0)
        .items_center()
        .child(start)
        .child(tip)
}
