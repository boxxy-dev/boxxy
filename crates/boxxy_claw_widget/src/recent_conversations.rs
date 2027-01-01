//! The last conversations above the characters, and the menu behind each one's `⋮`.

use boxxy_claw_ui::character_style::round_avatar;
use boxxy_claw_ui::{
    PastSessionAction, PastSessionItem, SessionUse, session_menu_button, session_menu_view,
};
use boxxy_core_widgets::{BoxedList, EditField};
use boxxy_themes::{BoxxyTokens, boxxy_tokens, parse_rune_color, type_scale};
use rune::{Cursor, El, Tx, col, el, row, text};
use rune_kit::Kit;

use crate::character_picker::{CharacterPickerAction, CharacterPickerState, heading};

/// A conversation to go on with.
#[derive(Clone, Debug, Default)]
pub struct RecentConversation {
    /// The title, or how it goes on.
    pub title: String,
    /// How long ago, or that it is open.
    pub status: String,
    /// What its menu is about.
    pub item: PastSessionItem,
}

/// Several panes can show the same conversation.
fn menu_button_key(pane_id: &str, session_id: &str) -> String {
    format!("picker-menu-{pane_id}-{session_id}")
}

pub(crate) fn recent_view<S: 'static>(
    state: &CharacterPickerState,
    pane_id: &str,
    width: f32,
    kit: &Kit,
    on_action: impl Fn(&mut S, CharacterPickerAction, &mut Tx) + Clone + 'static,
) -> El {
    let tok = &boxxy_tokens(kit);
    let on_all = on_action.clone();
    let all = el()
        .key("picker-all-conversations")
        .role("link")
        .label("All conversations")
        .focusable(true)
        .press_on_return()
        .cursor(Cursor::Pointer)
        .px(4.0)
        .py(2.0)
        .radius(4.0)
        .hover_fill(tok.window_fg.alpha(0.08))
        .on_press(move |s: &mut S, tx: &mut Tx| {
            on_all(s, CharacterPickerAction::ShowHistory, tx);
        })
        .child(
            text("All conversations")
                .font(type_scale::em(0.84, 600.0))
                .color(tok.accent),
        );
    let menu = state.menu.as_ref().map(|m| m.session_id.as_str());
    let rows = state.recent.iter().map(|recent| {
        let menu_open = menu == Some(recent.item.session_id.as_str());
        recent_row(recent, pane_id, menu_open, tok, on_action.clone())
    });
    col()
        .key("picker-recent")
        .w(width)
        .gap(8.0)
        .child(
            row()
                .w_full()
                .gap(8.0)
                .items_center()
                .justify_between()
                .child(heading("Continue", tok))
                .child(all),
        )
        .child(BoxedList::new("picker-recent-list").rows(rows).build(kit))
}

fn recent_row<S: 'static>(
    recent: &RecentConversation,
    pane_id: &str,
    menu_open: bool,
    tok: &BoxxyTokens,
    on_action: impl Fn(&mut S, CharacterPickerAction, &mut Tx) + Clone + 'static,
) -> El {
    let item = &recent.item;
    let id = item.session_id.clone();
    let busy = matches!(item.in_use, SessionUse::Busy { .. });
    let action = if busy {
        CharacterPickerAction::Choose(id.clone())
    } else {
        CharacterPickerAction::Resume(id.clone())
    };
    // The open menu keeps its row highlighted.
    let shown = if menu_open { 1.0 } else { 0.0 };
    let on_resume = on_action.clone();
    let body = row()
        .key(format!("picker-recent-{id}"))
        .role("button")
        .label(format!(
            "Continue {} with {}",
            recent.title, item.agent_name
        ))
        .focusable(true)
        .press_on_return()
        .grow(1.0)
        .min_w(0.0)
        .min_h(38.0)
        .px(12.0)
        .gap(10.0)
        .items_center()
        .on_press(move |s: &mut S, tx: &mut Tx| {
            on_resume(s, action.clone(), tx);
        })
        .child(round_avatar(
            item.avatar.as_ref(),
            &item.agent_name,
            parse_rune_color(&item.color_hex, tok.accent),
            24.0,
        ))
        .child(
            text(&recent.title)
                .grow(1.0)
                .min_w(0.0)
                .shrink()
                .truncate()
                .font(type_scale::BODY)
                .color(tok.card_fg.alpha(if busy { 0.6 } else { 1.0 })),
        )
        // The menu button takes its place.
        .child(
            el().group_opacity(1.0 - shown, 0.0).child(
                text(format!("{} • {}", item.agent_name, recent.status))
                    .font(type_scale::CAPTION)
                    .color(tok.card_fg.alpha(0.65)),
            ),
        );
    let dots = session_menu_button(menu_button_key(pane_id, &id), menu_open, tok.card_fg, tok)
        .on_press(move |s: &mut S, tx: &mut Tx| {
            let open = PastSessionAction::OpenMenu(id.clone());
            on_action(s, CharacterPickerAction::Conversation(open), tx);
        });
    row()
        .key(format!("picker-recent-row-{}", item.session_id))
        .w_full()
        .items_center()
        .hover_group()
        .child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .fill(tok.card_fg.alpha(0.08))
                .group_opacity(shown, 1.0),
        )
        .child(body)
        .child(
            row()
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .pr(5.0)
                .items_center()
                .justify_end()
                .child(el().group_opacity(shown, 1.0).child(dots)),
        )
}

/// The open menu of one of the last conversations in a pane, for the root of the window.
#[must_use]
pub fn recent_menu_view<S: 'static>(
    state: &CharacterPickerState,
    pane_id: &str,
    rename: Option<&EditField<'_, S>>,
    kit: &Kit,
    on_action: impl Fn(&mut S, CharacterPickerAction, &mut Tx) + Clone + 'static,
) -> Option<El> {
    let (item, menu) = state.open_menu()?;
    Some(session_menu_view(
        item,
        menu,
        menu_button_key(pane_id, &item.session_id),
        rename,
        kit,
        move |s, a, tx| on_action(s, CharacterPickerAction::Conversation(a), tx),
    ))
}
