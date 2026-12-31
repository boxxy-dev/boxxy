//! What shows before a conversation starts: the last conversations, and cards to pick who to talk to.

use boxxy_claw_ui::character_style::round_avatar;
use boxxy_themes::{BoxxyTokens, boxxy_tokens, parse_rune_color, type_scale};
use rune::{Align, Color, Cursor, El, Pixels, SurfaceFit, Tx, col, el, row, text};
use rune_kit::Kit;

const CARD_WIDTH: f32 = 256.0;
/// With more characters than this the cards get smaller.
const MANY_CARDS: usize = 6;
const SMALL_CARD_WIDTH: f32 = 204.0;
/// The width of the conversations and of the portraits below them.
const COMPACT_WIDTH: f32 = 640.0;
/// Portraits in a row, so that they are the same size with any number of characters.
const TILE_COLUMNS: usize = 3;
/// In a narrow pane there are fewer in a row.
const MIN_TILE_WIDTH: f32 = 112.0;
const TILE_PICTURE_HEIGHT: f32 = 112.0;
const TILE_GAP: f32 = 12.0;
const CARD_GAP: f32 = 16.0;
/// Text over a picture stays readable on any picture.
const BADGE_FILL: u32 = 0x10_1218;

/// The model a character would use, or what is wrong with it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CardModel {
    pub label: String,
    pub thinking: Option<String>,
    pub thinking_off: bool,
    pub needs_setup: bool,
}

/// Data model for a single selectable character card inside `CharacterPicker`.
#[derive(Clone, Debug)]
pub struct CharacterCardModel {
    pub id: String,
    pub name: String,
    pub role: String,
    pub color_hex: String,
    pub portrait: Option<Pixels>,
    pub avatar: Option<Pixels>,
    pub tooltip: Option<String>,
    /// Working in another pane, so it cannot be picked here.
    pub in_use: bool,
    /// The conversation it is in there.
    pub session_id: Option<String>,
    pub model: CardModel,
    pub has_custom_override: bool,
    pub greeting: Option<String>,
}

/// How the link to the model settings reads for the selected character.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModelsLink {
    pub needs_setup: bool,
    pub warn: bool,
    /// Why the default model does not work.
    pub issue: Option<String>,
}

/// A conversation to go on with.
#[derive(Clone, Debug, Default)]
pub struct RecentConversation {
    pub session_id: String,
    pub title: String,
    pub character: String,
    pub color_hex: String,
    pub avatar: Option<Pixels>,
    /// How long ago, or that it is open.
    pub status: String,
    /// Its character is in another conversation.
    pub busy: bool,
}

/// Actions emitted by `CharacterPicker`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CharacterPickerAction {
    SelectCharacter(String),
    /// Go on with a conversation, or go to where it is open.
    Resume(String),
    /// Ask who goes on with a conversation, because its character is busy.
    Choose(String),
    ShowHistory,
    OpenModelSelection(Option<String>),
    OpenCharactersPreferences,
    OpenBoxxyStore,
}

/// State backing the empty-state `CharacterPicker`.
#[derive(Clone, Debug, Default)]
pub struct CharacterPickerState {
    pub cards: Vec<CharacterCardModel>,
    pub selected_id: Option<String>,
    /// The user picked a card, so nothing else may change the selection.
    pub chosen: bool,
    pub models_link: ModelsLink,
    /// The last conversations.
    pub recent: Vec<RecentConversation>,
    /// There are conversations.
    pub has_history: bool,
}

impl CharacterPickerState {
    #[must_use]
    pub fn selected_card(&self) -> Option<&CharacterCardModel> {
        let id = self.selected_id.as_deref()?;
        self.cards.iter().find(|c| c.id == id)
    }

    /// Selects a character, unless another pane has it. Returns the card if it was selected.
    pub fn select(&mut self, id: &str) -> Option<&CharacterCardModel> {
        let card = self.cards.iter().find(|c| c.id == id && !c.in_use)?;
        self.selected_id = Some(card.id.clone());
        self.chosen = true;
        Some(card)
    }
}

/// As few rows as possible, filled evenly: five cards are 3 + 2, not 4 + 1.
fn balanced_columns(cards: usize, fitting: usize) -> usize {
    let rows = cards.div_ceil(fitting).max(1);
    cards.div_ceil(rows).max(1)
}

/// Renders the picker into `avail_width`: heading, cards, greeting, links. With conversations to
/// go on with, the cards make room for them.
#[must_use]
pub fn character_picker_view<S: 'static>(
    state: &CharacterPickerState,
    avail_width: f32,
    kit: &Kit,
    on_action: impl Fn(&mut S, CharacterPickerAction, &mut Tx) + Clone + 'static,
) -> El {
    if !state.recent.is_empty() {
        return compact_view(state, avail_width.min(COMPACT_WIDTH), kit, on_action);
    }
    let tok = boxxy_tokens(kit);
    let wanted = if state.cards.len() > MANY_CARDS {
        SMALL_CARD_WIDTH
    } else {
        CARD_WIDTH
    };
    let card_width = wanted.min(avail_width);
    let fitting = (((avail_width + CARD_GAP) / (wanted + CARD_GAP)) as usize).max(1);
    let columns = balanced_columns(state.cards.len(), fitting);

    let mut grid = col()
        .key("character-picker-grid")
        .w_full()
        .gap(CARD_GAP)
        .items_center();
    for (index, cards) in state.cards.chunks(columns).enumerate() {
        let mut line = row()
            .key(format!("char-picker-row-{index}"))
            .gap(CARD_GAP)
            .items_stretch();
        for card in cards {
            let selected = state.selected_id.as_deref() == Some(card.id.as_str());
            line = line.child(card_view(
                card,
                selected,
                card_width,
                kit,
                on_action.clone(),
            ));
        }
        grid = grid.child(line);
    }

    let mut root = col()
        .key("character-picker")
        .w_full()
        .gap(18.0)
        .pt(24.0)
        .pb(12.0)
        .items_center();
    let title = heading("Pick a character to start a new conversation.", &tok);
    root = root
        .child(title.key("char-picker-heading").align(Align::Center))
        .child(grid);

    if let Some(greeting) = state.selected_card().and_then(|c| c.greeting.as_deref()) {
        root = root.child(
            text(format!("“{greeting}”"))
                .key("char-picker-greeting")
                .wrap()
                .max_w(560.0)
                .align(Align::Center)
                .font(type_scale::em(0.86, 400.0).italic())
                .color(tok.window_fg.alpha(0.80)),
        );
    }
    root.child(links_view(state, &tok, on_action).justify_center())
}

/// The last conversations, a grid of portraits, and what there is to know about the selected
/// character. Everything starts at the same edge.
fn compact_view<S: 'static>(
    state: &CharacterPickerState,
    width: f32,
    kit: &Kit,
    on_action: impl Fn(&mut S, CharacterPickerAction, &mut Tx) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let fitting = ((width + TILE_GAP) / (MIN_TILE_WIDTH + TILE_GAP)) as usize;
    let columns = fitting.clamp(1, TILE_COLUMNS);
    let tile_width = (width + TILE_GAP) / columns as f32 - TILE_GAP;
    let rows = state
        .cards
        .chunks(columns)
        .enumerate()
        .map(|(index, cards)| {
            row()
                .key(format!("char-picker-row-{index}"))
                .gap(TILE_GAP)
                .items_stretch()
                .children(cards.iter().map(|card| {
                    let selected = state.selected_id.as_deref() == Some(card.id.as_str());
                    tile_view(card, selected, tile_width, &tok, on_action.clone())
                }))
        });
    let grid = col()
        .key("character-picker-grid")
        .w_full()
        .gap(TILE_GAP)
        .children(rows);
    let mut start = col()
        .w_full()
        .gap(10.0)
        .child(heading("Start something new", &tok).key("char-picker-heading"))
        .child(grid);
    if let Some(card) = state.selected_card() {
        start = start.child(details_view(card, &tok));
    }
    let content = col()
        .w(width)
        .gap(22.0)
        .child(recent_view(state, width, &tok, on_action.clone()))
        .child(start)
        .child(links_view(state, &tok, on_action).ml(-4.0));
    col()
        .key("character-picker")
        .w_full()
        .pt(24.0)
        .pb(12.0)
        .items_center()
        .child(content)
}

/// Who is selected, with which model, and how they greet.
fn details_view(card: &CharacterCardModel, tok: &BoxxyTokens) -> El {
    let tint = parse_rune_color(&card.color_hex, tok.accent);
    let name = row()
        .grow(1.0)
        .min_w(0.0)
        .shrink()
        .gap(8.0)
        .items_center()
        .child(el().size(8.0, 8.0).radius(4.0).fill(tint))
        .child(
            text(&card.name)
                .shrink()
                .truncate()
                .font(type_scale::em(0.98, 700.0))
                .color(tok.window_fg),
        );
    let mut details = col()
        .key("char-picker-details")
        .w_full()
        .gap(3.0)
        .pt(4.0)
        .child(
            row()
                .w_full()
                .gap(12.0)
                .items_center()
                .child(name)
                .child(model_pills(&card.model, tok)),
        )
        .child(
            text(&card.role)
                .wrap()
                .max_lines(2)
                .font(type_scale::em(0.86, 400.0))
                .color(tok.window_fg.alpha(0.70)),
        );
    if let Some(greeting) = &card.greeting {
        details = details.child(
            text(format!("“{greeting}”"))
                .key("char-picker-greeting")
                .wrap()
                .font(type_scale::em(0.86, 400.0).italic())
                .color(tok.window_fg.alpha(0.80)),
        );
    }
    details
}

/// A portrait with a name.
fn tile_view<S: 'static>(
    card: &CharacterCardModel,
    selected: bool,
    width: f32,
    tok: &BoxxyTokens,
    on_action: impl Fn(&mut S, CharacterPickerAction, &mut Tx) + Clone + 'static,
) -> El {
    let tint = parse_rune_color(&card.color_hex, tok.accent);
    let selected = selected && !card.in_use;
    let picture = picture_stage(card).w_full().h(TILE_PICTURE_HEIGHT);
    let content = col()
        .w_full()
        .grow(1.0)
        .clip_rounded((10.0 - tok.border_width).max(0.0))
        .child(picture_view(picture, card, selected, tint, tok))
        .child(
            row().w_full().px(8.0).py(7.0).justify_center().child(
                text(&card.name)
                    .shrink()
                    .truncate()
                    .font(type_scale::em(0.86, 700.0))
                    .color(tok.card_fg),
            ),
        );
    pressable_card(card, selected, width, content, tok, on_action)
}

fn heading(label: &str, tok: &BoxxyTokens) -> El {
    text(label)
        .role("heading")
        .shrink()
        .truncate()
        .font(type_scale::em(1.24, 700.0))
        .color(tok.window_fg.alpha(0.90))
}

fn recent_view<S: 'static>(
    state: &CharacterPickerState,
    width: f32,
    tok: &BoxxyTokens,
    on_action: impl Fn(&mut S, CharacterPickerAction, &mut Tx) + Clone + 'static,
) -> El {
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
    let rows = state.recent.iter().map(|item| {
        let (on_resume, id) = (on_action.clone(), item.session_id.clone());
        let action = if item.busy {
            CharacterPickerAction::Choose(id)
        } else {
            CharacterPickerAction::Resume(id)
        };
        let color = tok.card_fg.alpha(if item.busy { 0.6 } else { 1.0 });
        row()
            .key(format!("picker-recent-{}", item.session_id))
            .role("button")
            .label(format!("Continue {} with {}", item.title, item.character))
            .focusable(true)
            .press_on_return()
            .w_full()
            .min_h(38.0)
            .px(10.0)
            .gap(10.0)
            .items_center()
            .radius(8.0)
            .hover_fill(tok.card_fg.alpha(0.08))
            .on_press(move |s: &mut S, tx: &mut Tx| {
                on_resume(s, action.clone(), tx);
            })
            .child(round_avatar(
                item.avatar.as_ref(),
                &item.character,
                parse_rune_color(&item.color_hex, tok.accent),
                24.0,
            ))
            .child(
                text(&item.title)
                    .grow(1.0)
                    .min_w(0.0)
                    .shrink()
                    .truncate()
                    .font(type_scale::BODY)
                    .color(color),
            )
            .child(
                text(format!("{} • {}", item.character, item.status))
                    .font(type_scale::CAPTION)
                    .color(tok.card_fg.alpha(0.65)),
            )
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
        .child(
            col()
                .w_full()
                .px(4.0)
                .py(4.0)
                .radius(10.0)
                .fill(tok.panel(tok.card_bg, tok.window_bg))
                .border(tok.border_width, tok.panel_border)
                .border_layout()
                .children(rows),
        )
}

fn links_view<S: 'static>(
    state: &CharacterPickerState,
    tok: &BoxxyTokens,
    on_action: impl Fn(&mut S, CharacterPickerAction, &mut Tx) + Clone + 'static,
) -> El {
    let link = |key: &'static str, label: &str, help: String, color: Color, action| {
        let on_action = on_action.clone();
        let action: CharacterPickerAction = action;
        el().key(key)
            .role("link")
            .label(label)
            .help(help)
            .focusable(true)
            .press_on_return()
            .cursor(Cursor::Pointer)
            .px(4.0)
            .py(2.0)
            .hit_slop_xy(0.0, 2.5)
            .radius(4.0)
            .hover_fill(tok.window_fg.alpha(0.08))
            .on_press(move |s: &mut S, tx: &mut Tx| on_action(s, action.clone(), tx))
            .child(text(label).font(type_scale::em(0.84, 600.0)).color(color))
    };
    let dot = || {
        text("•")
            .font(type_scale::CAPTION)
            .color(tok.window_fg.alpha(0.45))
    };
    let models = &state.models_link;
    let mut links = row()
        .key("char-picker-quick-links")
        .w_full()
        .gap(2.0)
        .items_center()
        .flex_wrap();
    // Otherwise the last conversations have this link.
    if state.has_history && state.recent.is_empty() {
        links = links
            .child(link(
                "picker-all-conversations",
                "All Conversations",
                "Go on with a past conversation".to_string(),
                tok.accent,
                CharacterPickerAction::ShowHistory,
            ))
            .child(dot());
    }
    links
        .child(link(
            "picker-link-models",
            if models.needs_setup {
                "Models Selection · Set up model"
            } else {
                "Models Selection"
            },
            models.issue.as_ref().map_or_else(
                || "Configure default and character-specific AI models".to_string(),
                |issue| format!("Default model issue: {issue} — Click to configure models"),
            ),
            if models.warn {
                tok.warning_text
            } else {
                tok.accent
            },
            CharacterPickerAction::OpenModelSelection(state.selected_id.clone()),
        ))
        .child(dot())
        .child(link(
            "picker-link-characters",
            "Open Characters",
            "Open Characters in Preferences".to_string(),
            tok.accent,
            CharacterPickerAction::OpenCharactersPreferences,
        ))
        .child(dot())
        .child(link(
            "picker-link-store",
            "Boxxy Store",
            "Browse and install community characters in Boxxy Store".to_string(),
            tok.accent,
            CharacterPickerAction::OpenBoxxyStore,
        ))
}

fn card_view<S: 'static>(
    card: &CharacterCardModel,
    selected: bool,
    width: f32,
    kit: &Kit,
    on_action: impl Fn(&mut S, CharacterPickerAction, &mut Tx) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let tint = parse_rune_color(&card.color_hex, tok.accent);
    let selected = selected && !card.in_use;

    let name = row()
        .gap(6.0)
        .items_center()
        .max_w(width - 24.0)
        .child(el().size(8.0, 8.0).radius(4.0).fill(tint))
        .child(
            text(&card.name)
                .shrink()
                .truncate()
                .font(type_scale::em(0.98, 700.0))
                .color(tok.card_fg),
        );
    let role = text(&card.role)
        .wrap()
        .max_lines(2)
        .align(Align::Center)
        .font(type_scale::em(0.78, 400.0))
        .color(tok.card_fg.alpha(0.70));

    let mut picture = picture_view(
        picture_stage(card).w_full().aspect_ratio(16.0 / 9.0),
        card,
        selected,
        tint,
        &tok,
    );
    if card.has_custom_override {
        picture = picture.child(
            col()
                .absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .px(8.0)
                .pb(7.0)
                .justify_end()
                .items_start()
                .child(overlay_badge("Custom")),
        );
    }
    let content = col()
        .w_full()
        .grow(1.0)
        .clip_rounded((10.0 - tok.border_width).max(0.0))
        .child(picture)
        .child(
            col()
                .w_full()
                .grow(1.0)
                .px(10.0)
                .py(10.0)
                .gap(4.0)
                .items_center()
                .child(name)
                .child(el().w_full().grow(1.0).child(role.w_full()))
                .child(model_pills(&card.model, &tok).pt(3.0)),
        );
    pressable_card(card, selected, width, content, &tok, on_action)
}

/// The frame of a card. A press selects the character, or goes to where it is in use.
fn pressable_card<S: 'static>(
    card: &CharacterCardModel,
    selected: bool,
    width: f32,
    content: El,
    tok: &BoxxyTokens,
    on_action: impl Fn(&mut S, CharacterPickerAction, &mut Tx) + Clone + 'static,
) -> El {
    let mut body = col()
        .key(format!("char-card-{}", card.id))
        .role("button")
        .label(format!("Talk to {}", card.name))
        .checked(selected)
        .w(width)
        .radius(10.0)
        .fill(tok.card_bg)
        .border(
            tok.border_width,
            if selected { tok.accent } else { tok.ink_border },
        )
        .border_layout()
        .box_shadow(if selected {
            tok.shadow_card
        } else {
            tok.shadow_control
        })
        .child(content);
    if card.in_use {
        body = body.opacity(0.6);
        let Some(id) = card.session_id.clone() else {
            return body.disabled(true).help("Active in another terminal pane");
        };
        return body
            .focusable(true)
            .press_on_return()
            .hover_border(tok.accent)
            .help(format!("Go to where {} is", card.name))
            .on_press(move |s: &mut S, tx: &mut Tx| {
                on_action(s, CharacterPickerAction::Resume(id.clone()), tx);
            });
    }
    if let Some(tooltip) = &card.tooltip {
        body = body.help(tooltip.clone());
    }
    let id = card.id.clone();
    body.focusable(true)
        .press_on_return()
        .hover_border(tok.accent)
        .on_press(move |s: &mut S, tx: &mut Tx| {
            on_action(s, CharacterPickerAction::SelectCharacter(id.clone()), tx);
        })
}

fn picture_stage(card: &CharacterCardModel) -> El {
    el().key(format!("char-card-picture-{}", card.id))
}

/// The portrait, or the round avatar on a tinted stage, or the initials.
fn picture_view(
    stage: El,
    card: &CharacterCardModel,
    selected: bool,
    tint: Color,
    tok: &BoxxyTokens,
) -> El {
    let mut stage = if let Some(portrait) = &card.portrait {
        stage.pixels_fit(portrait, SurfaceFit::Fill)
    } else if let Some(avatar) = &card.avatar {
        stage
            .linear_gradient(
                std::f32::consts::FRAC_PI_4 * 3.0,
                [(0.0, tint.alpha(0.28)), (1.0, tint.alpha(0.08))],
            )
            .center()
            .child(
                el().size(72.0, 72.0)
                    .radius(36.0)
                    .pixels_fit(avatar, SurfaceFit::Fill),
            )
    } else {
        let initials: String = card
            .name
            .split_whitespace()
            .filter_map(|w| w.chars().next())
            .take(2)
            .collect();
        stage.fill(tint.alpha(0.18)).center().child(
            el().size(64.0, 64.0)
                .radius(32.0)
                .fill(tint.alpha(0.30))
                .center()
                .child(
                    text(initials)
                        .font(type_scale::em(1.6, 700.0))
                        .color(tok.card_fg),
                ),
        )
    };

    let corner = |child: El| {
        row()
            .absolute(0.0, 8.0)
            .w_full()
            .px(8.0)
            .justify_end()
            .child(child)
    };
    if card.in_use {
        stage = stage.child(corner(overlay_badge("In use")));
    } else if selected {
        stage = stage.child(corner(
            el().key(format!("char-card-check-{}", card.id))
                .size(24.0, 24.0)
                .radius(12.0)
                .center()
                .fill(tok.accent)
                .border(tok.thin_border, tok.control_border)
                .child(boxxy_gpa::icon_el(
                    "boxxy-object-select-symbolic",
                    14.0,
                    tok.accent_fg,
                )),
        ));
    }
    stage
}

fn overlay_badge(label: &'static str) -> El {
    el().px(8.0)
        .py(2.0)
        .radius(999.0)
        .fill(Color::srgb(BADGE_FILL).alpha(0.80))
        .border(1.0, Color::WHITE.alpha(0.22))
        .child(
            text(label)
                .font(type_scale::em(0.70, 700.0))
                .color(Color::WHITE),
        )
}

fn model_pills(model: &CardModel, tok: &BoxxyTokens) -> El {
    let pill = |label: &str, fill: Color, color: Color, weight: f32| {
        el().px(8.0)
            .py(2.0)
            .radius(999.0)
            .min_w(0.0)
            .shrink()
            .fill(fill)
            .child(
                text(label)
                    .shrink()
                    .truncate()
                    .font(type_scale::em(0.71, weight))
                    .color(color),
            )
    };
    let quiet = tok.card_fg.alpha(0.08);
    let mut pills = row().max_w_full().gap(5.0).items_center().child(pill(
        &model.label,
        quiet,
        if model.needs_setup {
            tok.warning_text
        } else {
            tok.card_fg.alpha(0.88)
        },
        600.0,
    ));
    if let Some(thinking) = &model.thinking {
        let (fill, color) = if model.thinking_off {
            (quiet, tok.card_fg.alpha(0.62))
        } else {
            (tok.accent.alpha(0.18), tok.accent)
        };
        pills = pills.child(pill(thinking, fill, color, 700.0));
    }
    pills
}

#[cfg(test)]
mod tests {
    use super::balanced_columns;

    #[test]
    fn no_card_is_left_alone_in_the_last_row() {
        let columns = [1, 3, 4, 5, 6, 7, 8, 9].map(|cards| balanced_columns(cards, 4));
        assert_eq!(columns, [1, 3, 4, 3, 3, 4, 4, 3]);
        assert_eq!(balanced_columns(0, 4), 1);
        assert_eq!(balanced_columns(3, 1), 1);
    }
}
