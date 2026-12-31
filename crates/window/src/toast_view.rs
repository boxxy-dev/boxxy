//! How toasts look: a card at the bottom centre of the window that slides in from below.

#![forbid(unsafe_code)]

use boxxy_claw_protocol::DaemonNotificationLevel;
use boxxy_claw_ui::character_style::{resolve_speaker, round_avatar};
use boxxy_core_widgets::{TactileButton, TactileTone};
use boxxy_themes::app_theme::readable_color_on_surface;
use boxxy_themes::{BoxxyChrome, BoxxyTokens, Surface, boxxy_tokens, parse_rune_color, type_scale};
use rune::{Color, Edge, El, Transition, col, el, row, text};
use rune_kit::Kit;

use crate::notifications::{
    CharacterAlert, ToastAction, ToastExitReason, ToastKind, ToastRegionState,
};
use crate::store_bridge::PendingAssetUpdateToast;

const BOTTOM_GAP: f32 = 24.0;
const SIDE_GAP: f32 = 12.0;
/// The longest line of a message, about 46 characters.
const MESSAGE_WIDTH: f32 = 350.0;
const TITLE_WIDTH: f32 = 440.0;
const AVATAR_SIZE: f32 = 28.0;
const CLOSE_SIZE: f32 = 28.0;

/// A toast with one line of text.
fn line(title: &str, tok: &BoxxyTokens) -> El {
    text(title)
        .font(type_scale::HEADING)
        .color(tok.popover_fg)
        .max_w(TITLE_WIDTH)
        .shrink()
        .truncate()
}

fn message(body: &str, tok: &BoxxyTokens) -> El {
    text(body)
        .font(type_scale::em(0.94, 600.0))
        .color(tok.popover_fg)
        .max_w(MESSAGE_WIDTH)
        .shrink()
        .max_lines(2)
}

/// A coloured caption above a message.
fn captioned(caption: El, body: &str, tok: &BoxxyTokens) -> El {
    col()
        .shrink()
        .min_w(0.0)
        .py(2.0)
        .gap(1.0)
        .child(caption)
        .child(message(body, tok))
}

fn caption(title: &str, color: Color) -> El {
    text(title)
        .font(type_scale::CAPTION_HEADING)
        .color(color)
        .max_w(MESSAGE_WIDTH)
        .shrink()
        .truncate()
}

fn character(alert: &CharacterAlert, tok: &BoxxyTokens) -> El {
    let speaker = resolve_speaker(Some(&alert.character_id), Some(&alert.name));
    let avatar = speaker.and_then(|s| s.avatar);
    let color = readable_color_on_surface(&alert.color, tok.is_dark);
    let color = parse_rune_color(&color, tok.popover_fg);
    let verb = if alert.is_reminder {
        "reminds"
    } else {
        "finished a task"
    };
    let who = row()
        .items_center()
        .gap(4.0)
        .child(caption(&alert.name, color))
        .child(
            text(verb)
                .font(type_scale::CAPTION)
                .color(tok.popover_fg.alpha(0.6)),
        );
    row()
        .shrink()
        .min_w(0.0)
        .items_center()
        .gap(10.0)
        .child(round_avatar(
            avatar.as_ref(),
            &alert.name,
            color,
            AVATAR_SIZE,
        ))
        .child(captioned(who, &alert.message, tok))
}

/// The card, on a layer of its own that only takes the pointer where the card is.
fn toast_card<S: 'static>(
    key: &str,
    content: El,
    action: Option<El>,
    kit: &Kit,
    on_close: impl Fn(&mut S) + 'static,
) -> (El, El) {
    let tok = boxxy_tokens(kit);
    let close = el()
        .key(format!("{key}-close"))
        .role("button")
        .label("Close")
        .focusable(true)
        .size(CLOSE_SIZE, CLOSE_SIZE)
        .radius(CLOSE_SIZE / 2.0)
        .center()
        .hover_fill(tok.window_bg)
        .child(boxxy_gpa::icon_el(
            "boxxy-window-close-symbolic",
            14.0,
            tok.popover_fg,
        ))
        .on_press(on_close);
    let card = row()
        .key(key.to_string())
        .role("status")
        .shrink()
        .min_w(0.0)
        .items_center()
        .gap(12.0)
        .pl(16.0)
        .pr(8.0)
        .py(7.0)
        .min_h(48.0)
        .radius(12.0)
        .surface(&tok, Surface::Toast)
        .child(content)
        .children(action)
        .child(close);
    let layer = row()
        .key(format!("{key}-layer"))
        .pin(Some(SIDE_GAP), None, Some(SIDE_GAP), Some(BOTTOM_GAP))
        .justify_center()
        .transition(Transition::move_edge(Edge::Bottom));
    (layer, card)
}

fn action_button(key: String, label: &str, kit: &Kit) -> El {
    TactileButton::new(key, label)
        .tone(TactileTone::Suggested)
        .build(kit)
}

/// Draws the toast on show.
#[must_use]
pub fn toast_region_view<S: 'static>(
    state: &ToastRegionState,
    kit: &Kit,
    on_action: impl Fn(&mut S, ToastAction) + Clone + 'static,
) -> Option<El> {
    let item = state.shown()?;
    let tok = boxxy_tokens(kit);
    let id = item.id.clone();

    let (content, action) = match &item.kind {
        ToastKind::Character(alert) => {
            let jump = ToastAction::JumpToTabPane {
                toast_id: id.clone(),
                tab_id: alert.tab_id.clone(),
                pane_id: alert.pane_id.clone(),
            };
            let action = (!alert.in_view).then_some(("View", jump));
            (character(alert, &tok), action)
        }
        ToastKind::Daemon {
            level,
            title,
            body,
            action_label,
            target,
        } => {
            let color = match level {
                DaemonNotificationLevel::Error => tok.destructive_text,
                DaemonNotificationLevel::Warning => tok.warning_text,
                DaemonNotificationLevel::Info => tok.secondary_readable,
            };
            let content = if title.trim().is_empty() {
                message(body, &tok)
            } else {
                captioned(caption(title, color), body, &tok)
            };
            let action = action_label.as_deref().zip(target.clone());
            let action = action.map(|(label, target)| {
                let toast_id = id.clone();
                (label, ToastAction::DaemonTarget { toast_id, target })
            });
            (content, action)
        }
        ToastKind::News { article_id, title } => {
            let open = ToastAction::OpenNewsArticle {
                toast_id: id.clone(),
                article_id: article_id.clone(),
            };
            let content = line(&format!("Boxxy News: {title}"), &tok);
            (content, Some(("Read", open)))
        }
        ToastKind::Update(offer) => {
            let (title, label) = if offer.ready {
                ("The update is ready", "Restart")
            } else {
                ("A new version of Boxxy is available", "Details")
            };
            let open = ToastAction::OpenUpdate(offer.clone());
            (line(title, &tok), Some((label, open)))
        }
        ToastKind::Deleted { session_id, title } => {
            let restore = ToastAction::RestoreConversation {
                toast_id: id.clone(),
                session_id: session_id.clone(),
            };
            let content = line(&format!("Deleted “{title}”"), &tok);
            (content, Some(("Undo", restore)))
        }
        ToastKind::Info {
            title,
            body: Some(body),
        } => {
            let color = tok.secondary_readable;
            (captioned(caption(title, color), body, &tok), None)
        }
        ToastKind::Info { title, body: None } => (line(title, &tok), None),
    };

    let action = action.map(|(label, action)| {
        let on_action = on_action.clone();
        action_button(format!("toast-action-{id}"), label, kit)
            .on_press(move |s: &mut S| on_action(s, action.clone()))
    });
    let (on_close, close_id) = (on_action.clone(), id.clone());
    let (layer, card) = toast_card(
        &format!("toast-item-{id}"),
        content,
        action,
        kit,
        move |s: &mut S| {
            let (id, reason) = (close_id.clone(), ToastExitReason::UserDismissed);
            on_close(s, ToastAction::Dismiss { id, reason });
        },
    );
    let card = card.on_hover_change(move |s: &mut S, over, _| {
        let id = id.clone();
        on_action(s, ToastAction::Hover { id, over });
    });
    Some(layer.child(card))
}

/// Says that updates for assets are ready, until the user looks at them or closes it.
#[must_use]
pub fn asset_updates_toast_view<S: 'static>(
    toast: &PendingAssetUpdateToast,
    kit: &Kit,
    on_review: impl Fn(&mut S) + 'static,
    on_dismiss: impl Fn(&mut S) + 'static,
) -> Option<El> {
    if !toast.is_visible() {
        return None;
    }
    let content = line(&toast.title, &boxxy_tokens(kit));
    let review =
        action_button("asset-toast-review-btn".to_string(), "Review", kit).on_press(on_review);
    let key = "window-asset-updates-toast";
    let (layer, card) = toast_card(key, content, Some(review), kit, on_dismiss);
    Some(layer.child(card))
}
