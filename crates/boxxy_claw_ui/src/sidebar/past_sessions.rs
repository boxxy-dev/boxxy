//! The list of conversations, in groups, and the menu behind each one's `⋮`.

use std::rc::Rc;

use boxxy_core_widgets::{
    EditField, MenuLead, RenameLabels, item_menu, menu_item, rename_item, rename_row,
};
use boxxy_themes::{BoxxyChrome, BoxxyTokens, Surface, boxxy_tokens, parse_rune_color, type_scale};
use rune::{
    Align, Anim, Color, El, HasPopup, Pixels, ScrollSpec, Side, Spring, Transition, Tx, col, el,
    row, text,
};
use rune_kit::Kit;

use super::history::{HistoryState, history_links};
use crate::character_style::round_avatar;

pub(super) const LIST_SCROLL_KEY: &str = "past-sessions-scroll";

/// Characters look the same size in the list and in "Continue with…".
const AVATAR_SIZE: f32 = 22.0;
/// Shows on the avatar that the character is in this conversation, or in another one.
const DOT_SIZE: f32 = 9.0;

/// How long the pointer rests on a row before its card shows.
const CARD_DELAY: f32 = 0.45;
const CARD_WIDTH: f32 = 340.0;
const CARD_AVATAR_SIZE: f32 = 34.0;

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
    /// The character is busy with another conversation, so someone else has to continue this one.
    Busy { background: bool },
}

/// The heading a conversation is listed under.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub enum SessionGroup {
    Now,
    Pinned,
    Today,
    Yesterday,
    Week,
    #[default]
    Older,
    /// A search result, without a heading.
    Found,
}

impl SessionGroup {
    const fn heading(self) -> Option<&'static str> {
        Some(match self {
            Self::Now => "Now",
            Self::Pinned => "Pinned",
            Self::Today => "Today",
            Self::Yesterday => "Yesterday",
            Self::Week => "Previous 7 days",
            Self::Older => "Older",
            Self::Found => return None,
        })
    }
}

/// What an open conversation is doing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SessionStatus {
    /// It waits for the user to approve something.
    NeedsYou,
    Working,
}

#[derive(Debug, Clone, Default)]
pub struct PastSessionItem {
    pub session_id: String,
    /// Empty when it has none yet.
    pub title: String,
    pub agent_name: String,
    pub color_hex: String,
    pub avatar: Option<Pixels>,
    pub age: String,
    /// Empty for the home folder.
    pub folder: String,
    /// What was said about the searched text.
    pub excerpt: String,
    /// What the card shows on hover: names and values.
    pub facts: Vec<(&'static str, String)>,
    pub pinned: bool,
    pub archived: bool,
    pub group: SessionGroup,
    pub in_use: SessionUse,
    pub status: Option<SessionStatus>,
    /// The conversation shown in the active pane.
    pub is_current: bool,
    /// The conversation that the character is in instead. It can be left for this one if `in_use`
    /// says that the character is free.
    pub busy_with: Option<String>,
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

impl SessionMenu {
    /// Opens `menu` or opens and closes its parts. Returns `false` if `action` is about something
    /// else.
    pub fn update(menu: &mut Option<Self>, action: &PastSessionAction) -> bool {
        match action {
            PastSessionAction::OpenMenu(id) | PastSessionAction::Choose(id) => {
                *menu = Some(Self {
                    session_id: id.clone(),
                    renaming: false,
                    choosing_character: matches!(action, PastSessionAction::Choose(_)),
                });
            }
            PastSessionAction::ToggleRename => {
                if let Some(menu) = menu {
                    menu.renaming = !menu.renaming;
                }
            }
            PastSessionAction::ToggleCharacters => {
                if let Some(menu) = menu {
                    menu.choosing_character = !menu.choosing_character;
                }
            }
            _ => return false,
        }
        true
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PastSessionAction {
    /// Continue it here, or go to where it is open.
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
    SetArchived {
        session_id: String,
        archived: bool,
    },
    /// Let the model name it again.
    RegenerateTitle(String),
    Delete(String),
    OpenMenu(String),
    /// Open the menu with the characters that could continue it.
    Choose(String),
    CloseMenu,
    ToggleRename,
    ToggleCharacters,
    Search(String),
    ShowArchived(bool),
    ShowMore,
    /// The pointer came to a row, or left it.
    Hover {
        session_id: String,
        over: bool,
    },
}

impl PastSessionItem {
    fn shown_title(&self) -> &str {
        match self.title.trim() {
            "" => "Untitled Session",
            title => title,
        }
    }

    fn summary(&self) -> String {
        let state = match (self.status, self.in_use) {
            (Some(SessionStatus::NeedsYou), _) => "Needs you",
            (Some(SessionStatus::Working), _) => "Working…",
            (None, _) if self.is_current => "In this pane",
            (None, SessionUse::Active { background: true }) => "In background",
            (None, SessionUse::Active { background: false }) => "Open",
            (None, SessionUse::Busy { .. }) => "Busy elsewhere",
            (None, SessionUse::Free) => self.age.as_str(),
        };
        let parts = [self.agent_name.as_str(), state, self.folder.as_str()];
        let parts: Vec<&str> = parts.into_iter().filter(|p| !p.is_empty()).collect();
        parts.join(" • ")
    }

    /// The card's facts for a screen reader.
    fn facts_text(&self) -> String {
        let facts = self
            .facts
            .iter()
            .map(|(name, value)| format!("{name}: {value}"));
        facts.collect::<Vec<_>>().join(", ")
    }

    /// What the dot on the avatar means.
    const fn use_label(&self) -> Option<&'static str> {
        Some(match self.in_use {
            SessionUse::Free => return None,
            _ if self.is_current => "In this pane",
            SessionUse::Active { background: true } => "In background",
            SessionUse::Active { background: false } => "Open",
            SessionUse::Busy { .. } => "In another conversation",
        })
    }

    const fn dot_color(&self, tok: &BoxxyTokens) -> Option<Color> {
        match self.in_use {
            SessionUse::Free => None,
            SessionUse::Active { .. } => Some(tok.success_text),
            SessionUse::Busy { .. } => Some(tok.warning_text),
        }
    }

    /// The end of the row.
    fn trailing(&self) -> &str {
        match self.status {
            Some(SessionStatus::NeedsYou) => "Needs you",
            Some(SessionStatus::Working) => "Working…",
            None => &self.age,
        }
    }
}

/// The list, or a placeholder while it is empty.
pub(super) fn past_sessions_view<S: 'static>(
    sessions: &[PastSessionItem],
    history: &HistoryState,
    menu: Option<&SessionMenu>,
    tok: &BoxxyTokens,
    on_action: impl Fn(&mut S, PastSessionAction, &mut Tx) + Clone + 'static,
) -> El {
    let links = history_links(history, tok, on_action.clone());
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
                text(history.empty_text())
                    .shrink()
                    .wrap()
                    .align(Align::Center)
                    .font(type_scale::BODY)
                    .color(tok.sidebar_fg.alpha(0.55)),
            )
            .children(links.into_iter().map(El::justify_center));
    }
    let mut rows = Vec::with_capacity(sessions.len() + 6);
    let mut group = None;
    for item in sessions {
        if group != Some(item.group) {
            if let Some(heading) = item.group.heading() {
                rows.push(group_heading(heading, group.is_none(), tok));
            }
            group = Some(item.group);
        }
        let menu_open = menu.is_some_and(|m| m.session_id == item.session_id);
        rows.push(session_row(item, menu_open, tok, on_action.clone()));
    }
    col()
        .key(LIST_SCROLL_KEY)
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
                .children(rows)
                .children(links),
        )
        .boxxy_scroll_bar(tok)
}

fn group_heading(label: &str, first: bool, tok: &BoxxyTokens) -> El {
    text(label)
        .role("heading")
        .px(8.0)
        .pt(if first { 0.0 } else { 10.0 })
        .pb(2.0)
        .font(type_scale::CAPTION_HEADING)
        .color(tok.sidebar_fg.alpha(0.6))
}

fn row_key(session_id: &str) -> String {
    format!("past-sess-{session_id}")
}

pub(super) fn menu_button_key(session_id: &str) -> String {
    format!("past-menu-{session_id}")
}

/// The `⋮` of a conversation, in `color` until the pointer is on it. Without what a press does.
#[must_use]
pub fn session_menu_button(key: String, menu_open: bool, color: Color, tok: &BoxxyTokens) -> El {
    let mut dots = el()
        .key(key)
        .role("button")
        .label("Conversation Options")
        .has_popup(HasPopup::Menu)
        .expanded(menu_open)
        .focusable(true)
        .press_on_return()
        .size(28.0, 28.0)
        .radius(14.0)
        .center()
        .hover_group()
        .hover_fill(tok.window_bg);
    if menu_open {
        dots = dots.fill(tok.window_bg);
    }
    dots.child(
        boxxy_gpa::icon_el(
            "boxxy-view-more-symbolic",
            16.0,
            if menu_open { tok.window_fg } else { color },
        )
        .group_color(tok.window_fg),
    )
}

fn session_row<S: 'static>(
    item: &PastSessionItem,
    menu_open: bool,
    tok: &BoxxyTokens,
    on_action: impl Fn(&mut S, PastSessionAction, &mut Tx) + Clone + 'static,
) -> El {
    let busy = matches!(item.in_use, SessionUse::Busy { .. });
    // The open menu keeps its row highlighted.
    let on_row = |c: Color| if menu_open { tok.hover_fg } else { c };

    let shown = |rest| if menu_open { 1.0 } else { rest };

    let mut avatar = el().child(round_avatar(
        item.avatar.as_ref(),
        &item.agent_name,
        parse_rune_color(&item.color_hex, tok.accent),
        AVATAR_SIZE,
    ));
    if let Some(color) = item.dot_color(tok) {
        let at = AVATAR_SIZE - DOT_SIZE + 2.0;
        avatar = avatar.child(
            el().absolute(at, at)
                .size(DOT_SIZE, DOT_SIZE)
                .radius(DOT_SIZE / 2.0)
                .fill(color)
                .border(tok.thin_border, tok.sidebar_bg),
        );
    }
    let mut lines = col().grow(1.0).min_w(0.0).gap(2.0).child(
        text(item.shown_title())
            .shrink()
            .truncate()
            .font(type_scale::BODY)
            .color(on_row(tok.sidebar_fg))
            .group_color(tok.hover_fg),
    );
    if !item.excerpt.is_empty() {
        lines = lines.child(
            text(&item.excerpt)
                .shrink()
                .max_lines(2)
                .font(type_scale::CAPTION)
                .color(on_row(tok.sidebar_fg.alpha(0.7)))
                .group_color(tok.hover_fg),
        );
    }
    let mut trailing = row().gap(5.0).items_center();
    // The heading says it otherwise.
    if item.pinned && item.group != SessionGroup::Pinned {
        trailing = trailing.child(boxxy_gpa::icon_el(
            "boxxy-view-pin-symbolic",
            12.0,
            tok.accent,
        ));
    }
    let trailing = trailing.child(text(item.trailing()).font(type_scale::CAPTION).color(
        if item.status == Some(SessionStatus::NeedsYou) {
            tok.warning_text
        } else {
            tok.sidebar_fg.alpha(0.55)
        },
    ));

    let mut body = row()
        .key(format!("past-open-{}", item.session_id))
        .grow(1.0)
        .min_w(0.0)
        .min_h(34.0)
        .gap(8.0)
        .items_center()
        .px(8.0)
        .py(5.0)
        .role("button")
        .label(format!("{}, {}", item.shown_title(), item.summary()))
        .description(item.facts_text())
        .child(avatar)
        .child(lines)
        // The menu button takes its place.
        .child(el().group_opacity(1.0 - shown(0.0), 0.0).child(trailing));
    let id = item.session_id.clone();
    let (on_row_press, action) = (
        on_action.clone(),
        if busy {
            PastSessionAction::Choose(id)
        } else {
            PastSessionAction::Resume(id)
        },
    );
    body = body
        .focusable(true)
        .press_on_return()
        .on_press(move |s: &mut S, tx: &mut Tx| on_row_press(s, action.clone(), tx));
    if busy {
        body = body.opacity(0.7);
    }

    // Not on the row, so that the card goes away over the menu button.
    let (hovered, on_hover) = (item.session_id.clone(), on_action.clone());
    body = body.on_hover_change(move |s: &mut S, over, tx: &mut Tx| {
        let session_id = hovered.clone();
        on_hover(s, PastSessionAction::Hover { session_id, over }, tx);
    });
    let id = item.session_id.clone();
    let dots = session_menu_button(
        menu_button_key(&item.session_id),
        menu_open,
        tok.hover_fg,
        tok,
    )
    .on_press(move |s: &mut S, tx: &mut Tx| {
        on_action(s, PastSessionAction::OpenMenu(id.clone()), tx);
    });

    let mut highlight = el().absolute(0.0, 0.0).w_full().h_full().radius(10.0);
    if item.is_current {
        highlight = highlight.fill(tok.accent.alpha(0.16));
    }
    row()
        .key(row_key(&item.session_id))
        .w_full()
        .items_center()
        .hover_group()
        .child(highlight)
        .child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .radius(10.0)
                .fill(tok.surface_hover)
                .border(tok.border_width, tok.control_border)
                .box_shadow(tok.shadow_control)
                .group_opacity(shown(0.0), 1.0),
        )
        .child(body)
        .child(
            row()
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .pr(4.0)
                .items_center()
                .justify_end()
                .child(el().group_opacity(shown(0.0), 1.0).child(dots)),
        )
}

/// What there is to know about the conversation below the pointer, beside its row. Belongs at the
/// window's root, like the menu.
pub(super) fn session_card_view(item: &PastSessionItem, kit: &Kit) -> El {
    let tok = boxxy_tokens(kit);
    let dim = tok.popover_fg.alpha(0.6);
    let mut who = col().grow(1.0).min_w(0.0).gap(1.0).child(
        text(&item.agent_name)
            .shrink()
            .truncate()
            .font(type_scale::HEADING)
            .color(tok.popover_fg),
    );
    if let (Some(label), Some(color)) = (item.use_label(), item.dot_color(&tok)) {
        who = who.child(text(label).font(type_scale::CAPTION).color(color));
    }
    let facts = item.facts.iter().map(|(name, value)| {
        row()
            .w_full()
            .gap(12.0)
            .child(text(*name).w(76.0).font(type_scale::CAPTION).color(dim))
            .child(
                text(value)
                    .grow(1.0)
                    .min_w(0.0)
                    .shrink()
                    .max_lines(3)
                    .font(type_scale::CAPTION)
                    .color(tok.popover_fg),
            )
    });
    col()
        .key(format!("past-card-{}", item.session_id))
        .role("tooltip")
        .label(format!("About {}", item.shown_title()))
        .w(CARD_WIDTH)
        .px(12.0)
        .py(12.0)
        .gap(10.0)
        .radius(kit.radius.md)
        .surface(&tok, Surface::Popup)
        .child(
            row()
                .w_full()
                .gap(10.0)
                .items_center()
                .child(round_avatar(
                    item.avatar.as_ref(),
                    &item.agent_name,
                    parse_rune_color(&item.color_hex, tok.accent),
                    CARD_AVATAR_SIZE,
                ))
                .child(who),
        )
        .child(col().w_full().gap(5.0).children(facts))
        .enter_delay(CARD_DELAY)
        .transition(Transition::opacity())
        .transition_motion(Spring::new(0.15, 0.0), Anim::INSTANT)
        .anchored_fit(row_key(&item.session_id), Side::Right, Align::Start, 24.0)
}

/// The open conversation menu, below the button with the key `anchor`. Belongs at the window's
/// root, so that nothing clips it.
#[must_use]
pub fn session_menu_view<S: 'static>(
    item: &PastSessionItem,
    menu: &SessionMenu,
    anchor: String,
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

    let mut list = item_menu("past-menu", "Conversation Options", kit);
    let busy = matches!(item.in_use, SessionUse::Busy { .. });
    if let Some(other) = item.busy_with.as_ref().filter(|_| busy) {
        list = list.child(
            menu_item(
                "past-menu-go-to",
                MenuLead::Icon("boxxy-right-symbolic"),
                &format!("Go to Where {} Is", item.agent_name),
                tok.popover_fg,
                &tok,
            )
            .on_press(press(PastSessionAction::Resume(other.clone()))),
        );
    }
    list = list.child(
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
    list = list.child(
        menu_item(
            "past-menu-regenerate",
            MenuLead::Icon("boxxy-view-refresh-symbolic"),
            "Regenerate Title",
            tok.popover_fg,
            &tok,
        )
        .on_press(press(PastSessionAction::RegenerateTitle(id()))),
    );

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

    let archive = menu_item(
        "past-menu-archive",
        MenuLead::Icon("boxxy-folder-open-symbolic"),
        if item.archived {
            "Move Out of Archive"
        } else {
            "Archive Conversation"
        },
        tok.popover_fg,
        &tok,
    );
    list = list.child(if active {
        archive.disabled(true).opacity(0.45)
    } else {
        archive.on_press(press(PastSessionAction::SetArchived {
            session_id: id(),
            archived: !item.archived,
        }))
    });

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

    list.anchored_fit(anchor, Side::Bottom, Align::Center, 4.0)
        .modal_tx(true, press(PastSessionAction::CloseMenu))
}
