//! The cards shown before a conversation starts: who to talk to, and with which model.

use boxxy_themes::{BoxxyTokens, boxxy_tokens, parse_rune_color, type_scale};
use rune::{Align, Color, Cursor, El, Pixels, SurfaceFit, Tx, col, el, row, text};
use rune_kit::Kit;

const CARD_WIDTH: f32 = 256.0;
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

/// Actions emitted by `CharacterPicker`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CharacterPickerAction {
    SelectCharacter(String),
    OpenModelSelection(Option<String>),
    OpenCharactersPreferences,
    OpenBoxxyStore,
}

/// State backing the empty-state `CharacterPicker`.
#[derive(Clone, Debug, Default)]
pub struct CharacterPickerState {
    pub cards: Vec<CharacterCardModel>,
    pub selected_id: Option<String>,
    pub models_link: ModelsLink,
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
        Some(card)
    }
}

/// Renders the picker into `avail_width`: heading, cards, greeting, links.
#[must_use]
pub fn character_picker_view<S: 'static>(
    state: &CharacterPickerState,
    avail_width: f32,
    kit: &Kit,
    on_action: impl Fn(&mut S, CharacterPickerAction, &mut Tx) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let card_width = CARD_WIDTH.min(avail_width);
    let columns = (((avail_width + CARD_GAP) / (CARD_WIDTH + CARD_GAP)) as usize).max(1);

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
        .items_center()
        .child(
            text("Pick a character to start a new conversation.")
                .key("char-picker-heading")
                .role("heading")
                .shrink()
                .align(Align::Center)
                .font(type_scale::em(1.24, 700.0))
                .color(tok.window_fg.alpha(0.90)),
        )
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
    root.child(links_view(state, &tok, on_action))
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
        .justify_center()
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

    let inner_radius = (10.0 - tok.border_width).max(0.0);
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
        .child(
            col()
                .w_full()
                .grow(1.0)
                .clip_rounded(inner_radius)
                .child(picture_view(card, selected, tint, &tok))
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
                        .child(model_pills(&card.model, &tok)),
                ),
        );

    if card.in_use {
        return body
            .disabled(true)
            .opacity(0.45)
            .help("Active in another terminal pane");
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

/// The portrait, or the round avatar on a tinted stage, or the initials.
fn picture_view(card: &CharacterCardModel, selected: bool, tint: Color, tok: &BoxxyTokens) -> El {
    let stage = el()
        .key(format!("char-card-picture-{}", card.id))
        .w_full()
        .aspect_ratio(16.0 / 9.0);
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
    if card.has_custom_override {
        stage = stage.child(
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
    let mut pills = row()
        .max_w_full()
        .gap(5.0)
        .pt(3.0)
        .items_center()
        .child(pill(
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
