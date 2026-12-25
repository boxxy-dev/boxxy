//! The card: a picture of the character with everything about it on top, then the conversation,
//! the character picker or the notice that the agent is off, and the prompt.

mod hero;
mod picker;
mod transcript;

use boxxy_claw_protocol::characters::CharacterInfo;
use boxxy_claw_ui::character_style::{cached_avatar, resolve_character_display_name};
use boxxy_core_widgets::{TactileButton, TactileTone};
use boxxy_settings::Settings;
use boxxy_themes::{
    BoxxyChrome, BoxxyTokens, ThemeStyle, boxxy_tokens, build_boxxy_kit_styled, parse_rune_color,
    type_scale,
};
use rune::{Color, Cx, El, Key, KeyEvent, ScrollSpec, Tx, col, el, row, text};
use rune_kit::{Kit, TextInput};

use crate::state::{PICKER_COLUMNS, Spotlight};
use crate::surface;

pub(crate) const CARD_WIDTH: f32 = 760.0;
const SIDE_PADDING: f32 = 18.0;
/// Space kept around the card, also for its shadow.
const MARGIN: f32 = 16.0;
const FALLBACK_COLOR: u32 = 0x9b_5de5;

fn tint_of(info: &CharacterInfo) -> Color {
    parse_rune_color(&info.config.color, Color::srgb(FALLBACK_COLOR))
}

/// What every part of the card needs.
struct Card<'a> {
    s: &'a Spotlight,
    kit: &'a Kit,
    tok: &'a BoxxyTokens,
    name: String,
    /// The character's colour.
    tint: Color,
}

pub(crate) fn view(s: &Spotlight, cx: &mut Cx<Spotlight>) -> El {
    let settings = Settings::load();
    let kit = build_boxxy_kit_styled(
        &settings.app_theme_id,
        settings.follow_system_scheme,
        settings.custom_accent_color.as_deref(),
        settings
            .interface_style
            .style_name()
            .and_then(ThemeStyle::from_name),
        cx.system_dark(),
    );
    let tok = boxxy_tokens(&kit);
    let info = s.character();
    let card = Card {
        s,
        kit: &kit,
        tok: &tok,
        name: info.map_or_else(
            || "Character Spotlight".to_string(),
            resolve_character_display_name,
        ),
        tint: info.map_or_else(|| Color::srgb(FALLBACK_COLOR), tint_of),
    };
    let (width, mut height) = cx.window_size();
    if let Some(screen) = s.options.max_height {
        height = height.min(screen);
    }
    let size = (
        CARD_WIDTH.min(width - 2.0 * MARGIN).max(0.0),
        (height - 2.0 * MARGIN).max(0.0),
    );
    el().key("spotlight-root")
        .w_full()
        .h_full()
        .center()
        .on_press(|_: &mut Spotlight, _: &mut Tx| surface::hide())
        .on_key_preview(on_key)
        .child(card.view(size))
}

/// Works wherever the focus is.
pub(crate) fn on_key(s: &mut Spotlight, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let mods = ev.mods;
    if mods.logo {
        return false;
    }
    let ctrl = mods.cmd || mods.ctrl;
    let only_ctrl = ctrl && !mods.shift && !mods.alt;
    let plain = !ctrl && !mods.shift && !mods.alt;
    if only_ctrl && ev.is_command('k') {
        s.toggle_picker();
        return true;
    }
    if s.picked.is_some() {
        let step = match &ev.key {
            Key::Escape => {
                s.toggle_picker();
                return true;
            }
            Key::Enter => {
                s.confirm_pick();
                return true;
            }
            Key::Tab if !ctrl && !mods.alt => {
                if mods.shift {
                    -1
                } else {
                    1
                }
            }
            Key::Down => PICKER_COLUMNS.cast_signed(),
            Key::Up => -PICKER_COLUMNS.cast_signed(),
            Key::Right if s.search.text.is_empty() => 1,
            Key::Left if s.search.text.is_empty() => -1,
            _ => return false,
        };
        s.move_pick(step);
        if let Some(at) = s.picked {
            tx.scroll_into_view(picker::row_key(at));
        }
        return true;
    }
    match &ev.key {
        Key::Escape => surface::hide(),
        Key::Enter if ctrl => s.continue_in_terminal(),
        Key::Enter if plain && s.prompt.focused => s.submit(tx),
        Key::Tab if ctrl => s.cycle(mods.shift),
        Key::Up if plain && s.prompt.focused => return s.recall(true),
        Key::Down if plain && s.prompt.focused => return s.recall(false),
        Key::Text(digit) if mods.alt && !ctrl => {
            let Some(n @ 1..=9) = digit.parse::<usize>().ok() else {
                return false;
            };
            s.open_nth(n - 1);
        }
        _ if only_ctrl && ev.is_command('n') => s.start_new(),
        _ if only_ctrl && ev.is_command('w') => s.exit(),
        _ => return false,
    }
    true
}

impl Card<'_> {
    fn view(&self, (width, max_height): (f32, f32)) -> El {
        let border = self.tok.border_width;
        let inner = width - 2.0 * border;
        let mut body = col()
            .w_full()
            .min_h(0.0)
            .shrink()
            .px(SIDE_PADDING)
            .pt(12.0)
            .pb(16.0)
            .gap(12.0);
        if !self.s.online {
            body = body.child(self.offline());
        } else if self.s.picked.is_some() {
            body = body.child(self.picker(inner - 2.0 * SIDE_PADDING));
        } else {
            body = body
                .children(self.tasks())
                .child(self.transcript(inner - 2.0 * SIDE_PADDING))
                .child(self.composer());
        }
        col()
            .key("spotlight-card")
            .w(width)
            .max_h(max_height)
            .min_h(0.0)
            .padding(border)
            .radius(CARD_RADIUS)
            .fill(self.tok.card_bg)
            .border(border, self.tok.ink_border)
            .box_shadow(self.tok.shadow_popover)
            // A press on the card must not reach the root, which hides it.
            .on_press(|_: &mut Spotlight, _: &mut Tx| {})
            .child(
                col()
                    .w_full()
                    .min_h(0.0)
                    .shrink()
                    .clip_rounded(CARD_RADIUS - border)
                    .child(self.hero((max_height * 0.36).min(HERO_HEIGHT)))
                    .child(body),
            )
    }

    fn dim(&self, label: impl Into<String>) -> El {
        text(label.into())
            .font(type_scale::CAPTION)
            .color(self.tok.card_fg.alpha(0.6))
    }

    fn offline(&self) -> El {
        let (label, color) = match &self.s.start_error {
            Some(error) => (
                format!("Boxxy Agent could not be started: {error}"),
                self.tok.destructive_text,
            ),
            None => (
                "Starting Boxxy Agent in the background…".to_string(),
                self.tok.card_fg,
            ),
        };
        row()
            .key("spotlight-offline")
            .w_full()
            .gap(12.0)
            .items_center()
            .child(
                text(label)
                    .grow(1.0)
                    .shrink()
                    .wrap()
                    .font(type_scale::BODY)
                    .color(color),
            )
            .child(
                TactileButton::new("spotlight-start-agent", "Start Agent")
                    .tone(TactileTone::Suggested)
                    .build(self.kit)
                    .press_on_return()
                    .on_press(|s: &mut Spotlight, _: &mut Tx| s.start_agent()),
            )
    }

    fn composer(&self) -> El {
        let can_send = self.s.can_send();
        let prompt = TextInput::new(&self.s.prompt)
            .width(None)
            .height(40.0)
            .placeholder(format!("Ask {} anything…", self.name))
            .label("Message")
            .on_edit(|s: &mut Spotlight| &mut s.prompt)
            .on_change(|s: &mut Spotlight, _| s.typed())
            .build(self.kit)
            .key("spotlight-prompt")
            .grow(1.0)
            .shrink();
        let send = TactileButton::header_icon(
            "spotlight-send",
            "boxxy-paper-plane-symbolic",
            "Send Message",
        )
        .tone(TactileTone::Suggested)
        .disabled(!can_send)
        .build(self.kit)
        .size(44.0, 40.0)
        .on_press(|s: &mut Spotlight, tx: &mut Tx| s.submit(tx));
        col()
            .w_full()
            .gap(9.0)
            .items_center()
            .child(
                row()
                    .w_full()
                    .gap(10.0)
                    .items_center()
                    .child(prompt)
                    .child(send),
            )
            .child(self.dim(
                "Enter Send  •  Ctrl+Enter Boxxy  •  Ctrl+K Characters  •  Ctrl+N New  •  \
                 Ctrl+Tab Next  •  Esc Hide",
            ))
    }
}

/// Space for the scroll bar of a list.
const GUTTER: f32 = 14.0;
const HERO_HEIGHT: f32 = 264.0;
const CARD_RADIUS: f32 = 16.0;
