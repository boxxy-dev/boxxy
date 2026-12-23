//! Past conversations, shown while the pane has none, and the menu behind each one's `⋮`.

use std::rc::Rc;

use boxxy_core_widgets::{
    EditField, MenuLead, RenameLabels, item_menu, menu_item, rename_item, rename_row,
};
use boxxy_themes::{BoxxyChrome, BoxxyTokens, boxxy_tokens, parse_rune_color, type_scale};
use rune::{Align, Color, El, HasPopup, Pixels, ScrollSpec, Side, Tx, col, el, row, text};
use rune_kit::Kit;

use crate::character_style::round_avatar;

/// Characters look the same size in the list and in "Continue with…".
const AVATAR_SIZE: f32 = 22.0;

const RENAME: RenameLabels<'static> = RenameLabels {
    prefix: "past",
    item: "Rename Conversation",
    field: "Conversation name",
};

/// Who has the character of a conversation now.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum SessionUse {
    #[default]
    Free,
    /// This conversation is open in a pane, or in the background.
    Active { background: bool },
    /// The character is busy with another conversation, so this one cannot be resumed.
    Busy { background: bool },
}

#[derive(Debug, Clone, Default)]
pub struct PastSessionItem {
    pub session_id: String,
    /// Empty when it has none yet.
    pub title: String,
    pub agent_name: String,
    pub color_hex: String,
    pub avatar: Option<Pixels>,
    pub messages: i64,
    pub age: String,
    pub pinned: bool,
    pub in_use: SessionUse,
    /// Who else could continue it.
    pub others: Rc<[OtherCharacter]>,
}

/// A free character that can take over a conversation.
#[derive(Debug, Clone)]
pub struct OtherCharacter {
    pub id: String,
    pub name: String,
    pub color_hex: String,
    pub avatar: Option<Pixels>,
}

/// The open menu of one conversation.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SessionMenu {
    pub session_id: String,
    pub renaming: bool,
    pub choosing_character: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PastSessionAction {
    Resume(String),
    ContinueWith {
        session_id: String,
        character_id: String,
    },
    SetPinned {
        session_id: String,
        pinned: bool,
    },
    Rename {
        session_id: String,
        title: String,
    },
    Delete(String),
    OpenMenu(String),
    CloseMenu,
    ToggleRename,
    ToggleCharacters,
}

impl PastSessionItem {
    fn shown_title(&self) -> &str {
        match self.title.trim() {
            "" => "Untitled Session",
            title => title,
        }
    }

    fn summary(&self) -> String {
        let prefix = match self.in_use {
            SessionUse::Busy { background: true } => "In Background • ",
            SessionUse::Busy { background: false } => "In Use • ",
            SessionUse::Free | SessionUse::Active { .. } => "",
        };
        let word = if self.messages == 1 { "msg" } else { "msgs" };
        format!(
            "{prefix}{} • {} {word} • {}",
            self.agent_name, self.messages, self.age
        )
    }

    const fn help(&self) -> Option<&'static str> {
        match self.in_use {
            SessionUse::Free => None,
            SessionUse::Active { background: true } => Some("Reattach active background session"),
            SessionUse::Active { background: false } => Some("Focus active session"),
            SessionUse::Busy { background: true } => {
                Some("Character is already running in the background")
            }
            SessionUse::Busy { background: false } => Some("Character is currently in use"),
        }
    }
}

/// The list, or a placeholder while it is empty.
pub(super) fn past_sessions_view<S: 'static>(
    sessions: &[PastSessionItem],
    menu: Option<&SessionMenu>,
    tok: &BoxxyTokens,
    on_action: impl Fn(&mut S, PastSessionAction, &mut Tx) + Clone + 'static,
) -> El {
    if sessions.is_empty() {
        return col()
            .key("past-sessions-empty")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .gap(10.0)
            .px(8.0)
            .center()
            .child(boxxy_gpa::icon_el("boxxyclaw", 72.0, tok.sidebar_fg))
            .child(
                text("Conversations will appear here")
                    .shrink()
                    .wrap()
                    .align(Align::Center)
                    .font(type_scale::BODY)
                    .color(tok.sidebar_fg.alpha(0.55)),
            );
    }
    col()
        .key("past-sessions-scroll")
        .label("Past conversations")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .scroll(ScrollSpec::default())
        .child(
            col()
                .w_full()
                // Room for the shadow of a highlighted row.
                .pr(4.0)
                .pb(4.0)
                .gap(2.0)
                .children(sessions.iter().map(|item| {
                    let menu_open = menu.is_some_and(|m| m.session_id == item.session_id);
                    session_row(item, menu_open, tok, on_action.clone())
                })),
        )
        .boxxy_scroll_bar(&tok)
}

fn menu_button_key(session_id: &str) -> String {
    format!("past-menu-{session_id}")
}

fn session_row<S: 'static>(
    item: &PastSessionItem,
    menu_open: bool,
    tok: &BoxxyTokens,
    on_action: impl Fn(&mut S, PastSessionAction, &mut Tx) + Clone + 'static,
) -> El {
    let busy = matches!(item.in_use, SessionUse::Busy { .. });
    // The open menu keeps its row highlighted.
    let on_row = |c: Color| if menu_open { tok.accent_fg } else { c };

    let mut meta = row()
        .w_full()
        .gap(6.0)
        .items_center()
        .child(round_avatar(
            item.avatar.as_ref(),
            &item.agent_name,
            parse_rune_color(&item.color_hex, tok.accent),
            AVATAR_SIZE,
        ))
        .child(
            text(item.summary())
                .shrink()
                .truncate()
                .font(type_scale::CAPTION)
                .color(on_row(tok.sidebar_fg.alpha(0.55)))
                .group_color(tok.accent_fg),
        );
    if item.pinned {
        meta = meta.child(
            boxxy_gpa::icon_el("boxxy-view-pin-symbolic", 14.0, on_row(tok.accent))
                .group_color(tok.accent_fg),
        );
    }
    if matches!(item.in_use, SessionUse::Active { .. }) {
        meta = meta.child(
            boxxy_gpa::icon_el("boxxy-vibe-symbolic", 14.0, on_row(tok.success_text))
                .group_color(tok.accent_fg),
        );
    }

    let mut body = col()
        .key(format!("past-open-{}", item.session_id))
        .grow(1.0)
        .min_w(0.0)
        .gap(4.0)
        .pl(8.0)
        .py(7.0)
        .role("button")
        .label(format!("{}, {}", item.shown_title(), item.summary()))
        .child(
            text(item.shown_title())
                .shrink()
                .truncate()
                .font(type_scale::BODY)
                .color(on_row(tok.sidebar_fg))
                .group_color(tok.accent_fg),
        )
        .child(meta);
    if let Some(help) = item.help() {
        body = body.help(help);
    }
    if busy {
        body = body.opacity(0.5).disabled(true);
    } else {
        let (on_resume, id) = (on_action.clone(), item.session_id.clone());
        body = body
            .focusable(true)
            .press_on_return()
            .on_press(move |s: &mut S, tx: &mut Tx| {
                on_resume(s, PastSessionAction::Resume(id.clone()), tx);
            });
    }

    let id = item.session_id.clone();
    let mut dots = el()
        .key(menu_button_key(&item.session_id))
        .role("button")
        .label("Conversation Options")
        .help("Conversation Options")
        .has_popup(HasPopup::Menu)
        .expanded(menu_open)
        .focusable(true)
        .press_on_return()
        .size(28.0, 28.0)
        .radius(14.0)
        .center()
        .hover_group()
        .hover_fill(tok.window_bg)
        .on_press(move |s: &mut S, tx: &mut Tx| {
            on_action(s, PastSessionAction::OpenMenu(id.clone()), tx);
        });
    if menu_open {
        dots = dots.fill(tok.window_bg);
    }
    let dots = dots.child(
        boxxy_gpa::icon_el(
            "boxxy-view-more-symbolic",
            16.0,
            if menu_open {
                tok.window_fg
            } else {
                tok.accent_fg
            },
        )
        .group_color(tok.window_fg),
    );

    let shown = |rest| if menu_open { 1.0 } else { rest };
    row()
        .key(format!("past-sess-{}", item.session_id))
        .w_full()
        .pr(6.0)
        .gap(6.0)
        .items_center()
        .hover_group()
        .child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .radius(10.0)
                .fill(tok.surface_hover)
                .border(tok.border_width, tok.ink_border)
                .box_shadow(tok.shadow_control)
                .group_opacity(shown(0.0), 1.0),
        )
        .child(body)
        .child(el().group_opacity(shown(0.0), 1.0).child(dots))
}

/// The open conversation menu. Belongs at the window's root, so the sidebar does not clip it.
pub(super) fn session_menu_view<S: 'static>(
    item: &PastSessionItem,
    menu: &SessionMenu,
    rename: Option<&EditField<'_, S>>,
    kit: &Kit,
    on_action: impl Fn(&mut S, PastSessionAction, &mut Tx) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let active = matches!(item.in_use, SessionUse::Active { .. });
    let press = |action: PastSessionAction| {
        let on_action = on_action.clone();
        move |s: &mut S, tx: &mut Tx| on_action(s, action.clone(), tx)
    };
    let id = || item.session_id.clone();

    let mut list = item_menu("past-menu", "Conversation Options", kit).child(
        menu_item(
            "past-menu-pin",
            MenuLead::Icon("boxxy-view-pin-symbolic"),
            if item.pinned {
                "Unpin Conversation"
            } else {
                "Pin Conversation"
            },
            tok.popover_fg,
            &tok,
        )
        .on_press(press(PastSessionAction::SetPinned {
            session_id: id(),
            pinned: !item.pinned,
        })),
    );

    if let Some(field) = rename {
        list = list.child(rename_item(
            RENAME,
            item.title.trim(),
            menu.renaming,
            field,
            &tok,
            press(PastSessionAction::ToggleRename),
        ));
        if menu.renaming {
            let (on_save, session_id) = (on_action.clone(), id());
            list = list.child(rename_row(RENAME, field, kit, move |s, title, tx| {
                let action = if title.is_empty() {
                    PastSessionAction::CloseMenu
                } else {
                    PastSessionAction::Rename {
                        session_id: session_id.clone(),
                        title,
                    }
                };
                on_save(s, action, tx);
            }));
        }
    }

    if !active && !item.others.is_empty() {
        list = list.child(
            menu_item(
                "past-menu-continue",
                MenuLead::Icon("boxxy-chat-symbolic"),
                "Continue with…",
                tok.popover_fg,
                &tok,
            )
            .expanded(menu.choosing_character)
            .on_press(press(PastSessionAction::ToggleCharacters))
            .child(el().grow(1.0))
            .child(boxxy_gpa::icon_el(
                if menu.choosing_character {
                    "boxxy-up-symbolic"
                } else {
                    "boxxy-down-symbolic"
                },
                14.0,
                tok.popover_fg.alpha(0.55),
            )),
        );
        if menu.choosing_character {
            let others = item.others.iter().map(|other| {
                menu_item(
                    &format!("past-menu-char-{}", other.id),
                    MenuLead::Picture(round_avatar(
                        other.avatar.as_ref(),
                        &other.name,
                        parse_rune_color(&other.color_hex, tok.accent),
                        AVATAR_SIZE,
                    )),
                    &other.name,
                    tok.popover_fg,
                    &tok,
                )
                .on_press(press(PastSessionAction::ContinueWith {
                    session_id: id(),
                    character_id: other.id.clone(),
                }))
            });
            list = list.child(
                col()
                    .key("past-menu-characters")
                    .w_full()
                    .shrink()
                    .min_h(0.0)
                    .max_h(240.0)
                    .pl(14.0)
                    .scroll(ScrollSpec::default())
                    .child(col().w_full().gap(2.0).children(others))
                    .boxxy_scroll_bar(&tok),
            );
        }
    }

    let delete = menu_item(
        "past-menu-delete",
        MenuLead::Icon("boxxy-user-trash-symbolic"),
        "Delete Conversation",
        tok.destructive_text,
        &tok,
    );
    list = list.child(if active {
        delete.disabled(true).opacity(0.45)
    } else {
        delete.on_press(press(PastSessionAction::Delete(id())))
    });

    list.anchored_fit(
        menu_button_key(&item.session_id),
        Side::Bottom,
        Align::Center,
        4.0,
    )
    .modal_tx(true, press(PastSessionAction::CloseMenu))
}
