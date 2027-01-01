//! What shows before a conversation starts: the last conversations, and cards to pick who to talk to.

use boxxy_claw_ui::{PastSessionAction, PastSessionItem, SessionMenu};
use boxxy_themes::{BoxxyTokens, boxxy_tokens, parse_rune_color, type_scale};
use rune::{Color, Cursor, El, Pixels, SurfaceFit, Tx, col, el, row, text};
use rune_kit::Kit;

use crate::recent_conversations::{RecentConversation, recent_view};

/// The width of the conversations and of the portraits below them.
const MAX_WIDTH: f32 = 696.0;
/// Portraits in a row, so that they are the same size with any number of characters.
const TILE_COLUMNS: usize = 3;
/// In a narrow pane there are fewer in a row.
const MIN_TILE_WIDTH: f32 = 112.0;
/// At full width portraits are 16:9, like the pictures. Narrower ones stay this high.
const MIN_TILE_PICTURE_HEIGHT: f32 = 112.0;
const TILE_GAP: f32 = 12.0;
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

/// Actions emitted by `CharacterPicker`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CharacterPickerAction {
    SelectCharacter(String),
    /// Go on with a conversation, or go to where it is open.
    Resume(String),
    /// Ask who goes on with a conversation, because its character is busy.
    Choose(String),
    /// Something in the menu of a conversation, or opening it.
    Conversation(PastSessionAction),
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
    /// The open menu of one of the last conversations.
    pub menu: Option<SessionMenu>,
}

impl CharacterPickerState {
    #[must_use]
    pub fn selected_card(&self) -> Option<&CharacterCardModel> {
        let id = self.selected_id.as_deref()?;
        self.cards.iter().find(|c| c.id == id)
    }

    /// The conversation whose menu is open.
    #[must_use]
    pub fn open_menu(&self) -> Option<(&PastSessionItem, &SessionMenu)> {
        let menu = self.menu.as_ref()?;
        let mut items = self.recent.iter().map(|r| &r.item);
        Some((items.find(|i| i.session_id == menu.session_id)?, menu))
    }

    /// Selects a character, unless another pane has it. Returns the card if it was selected.
    pub fn select(&mut self, id: &str) -> Option<&CharacterCardModel> {
        let card = self.cards.iter().find(|c| c.id == id && !c.in_use)?;
        self.selected_id = Some(card.id.clone());
        self.chosen = true;
        Some(card)
    }
}

/// Renders the picker into `avail_width`: the last conversations if there are any, a grid of
/// portraits, and what there is to know about the selected character. Everything starts at the same
/// edge.
#[must_use]
pub fn character_picker_view<S: 'static>(
    state: &CharacterPickerState,
    pane_id: &str,
    avail_width: f32,
    kit: &Kit,
    on_action: impl Fn(&mut S, CharacterPickerAction, &mut Tx) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let width = avail_width.min(MAX_WIDTH);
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
        .key("char-picker-start")
        .w_full()
        .gap(10.0)
        .child(heading("Start something new", &tok).key("char-picker-heading"))
        .child(grid);
    if let Some(card) = state.selected_card() {
        start = start.child(details_view(card, &tok));
    }
    let recent = (!state.recent.is_empty())
        .then(|| recent_view(state, pane_id, width, kit, on_action.clone()));
    let content = col()
        .w(width)
        .gap(22.0)
        .children(recent)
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

/// A portrait with the model on it, and the name below.
fn tile_view<S: 'static>(
    card: &CharacterCardModel,
    selected: bool,
    width: f32,
    tok: &BoxxyTokens,
    on_action: impl Fn(&mut S, CharacterPickerAction, &mut Tx) + Clone + 'static,
) -> El {
    let tint = parse_rune_color(&card.color_hex, tok.accent);
    let selected = selected && !card.in_use;
    let height = (width * 9.0 / 16.0).max(MIN_TILE_PICTURE_HEIGHT);
    let picture = picture_stage(card).w_full().h(height);
    let color = if card.model.needs_setup {
        tok.warning_bg
    } else {
        Color::WHITE
    };
    let model = bottom_corner(
        overlay_badge(&card.model.label, color).key(format!("char-card-model-{}", card.id)),
    );
    let content = col()
        .w_full()
        .grow(1.0)
        .clip_rounded((10.0 - tok.border_width).max(0.0))
        .child(picture_view(picture, card, selected, tint, tok).child(model))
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

pub(crate) fn heading(label: &str, tok: &BoxxyTokens) -> El {
    text(label)
        .role("heading")
        .shrink()
        .truncate()
        .font(type_scale::em(1.24, 700.0))
        .color(tok.window_fg.alpha(0.90))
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
    row()
        .key("char-picker-quick-links")
        .w_full()
        .gap(2.0)
        .items_center()
        .flex_wrap()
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
            .key("top-corner")
            .absolute(0.0, 8.0)
            .w_full()
            .px(8.0)
            .justify_end()
            .child(child)
    };
    if card.in_use {
        stage = stage.child(corner(overlay_badge("In use", Color::WHITE)));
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

/// Puts a badge into the lower left corner of a picture. The key keeps it from fading in again when
/// the tick comes before it.
fn bottom_corner(badge: El) -> El {
    col()
        .key("bottom-corner")
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .px(8.0)
        .pb(7.0)
        .justify_end()
        .items_start()
        .child(badge)
}

fn overlay_badge(label: &str, color: Color) -> El {
    el().max_w_full()
        .px(8.0)
        .py(2.0)
        .radius(999.0)
        .fill(Color::srgb(BADGE_FILL).alpha(0.80))
        .border(1.0, Color::WHITE.alpha(0.22))
        .child(
            text(label)
                .max_w_full()
                .truncate()
                .font(type_scale::em(0.70, 700.0))
                .color(color),
        )
}

fn pill(label: &str, fill: Color, color: Color, weight: f32) -> El {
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
}

/// The model and how much it thinks.
fn model_pills(model: &CardModel, tok: &BoxxyTokens) -> El {
    let quiet = tok.card_fg.alpha(0.08);
    let color = if model.needs_setup {
        tok.warning_text
    } else {
        tok.card_fg.alpha(0.88)
    };
    let pills =
        row()
            .max_w_full()
            .gap(5.0)
            .items_center()
            .child(pill(&model.label, quiet, color, 600.0));
    let Some(thinking) = &model.thinking else {
        return pills;
    };
    let (fill, color) = if model.thinking_off {
        (quiet, tok.card_fg.alpha(0.62))
    } else {
        (tok.accent.alpha(0.18), tok.accent)
    };
    pills.child(pill(thinking, fill, color, 700.0))
}
