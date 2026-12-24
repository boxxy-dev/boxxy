//! Every character, with a search field.

use boxxy_claw_ui::character_style::round_avatar;

use super::hero::{activity_color, dot};
use super::{
    BoxxyChrome, Card, CharacterInfo, El, GUTTER, PICKER_COLUMNS, ScrollSpec, Spotlight,
    TactileButton, TextInput, Tx, cached_avatar, col, el, resolve_character_display_name, row,
    text, tint_of, type_scale,
};

const AVATAR: f32 = 38.0;
const MAX_HEIGHT: f32 = 300.0;
const GAP: f32 = 8.0;

/// Key of the row with the character at `index`.
pub(super) fn row_key(index: usize) -> String {
    format!("spotlight-picker-row-{}", index / PICKER_COLUMNS)
}

impl Card<'_> {
    pub(super) fn picker(&self, width: f32) -> El {
        let matches = self.s.matches();
        let total = self.s.catalog.len();
        let count = if matches.len() == total {
            total.to_string()
        } else {
            format!("{} / {total}", matches.len())
        };
        let search = TextInput::new(&self.s.search)
            .width(None)
            .height(38.0)
            .placeholder("Search characters…")
            .label("Search characters")
            .on_edit(|s: &mut Spotlight| &mut s.search)
            .on_change(|s: &mut Spotlight, _| s.picked = Some(0))
            .build(self.kit)
            .key("spotlight-search")
            .grow(1.0)
            .shrink();
        let header = row()
            .w_full()
            .gap(10.0)
            .items_center()
            .child(search)
            .child(self.dim(count))
            .child(
                TactileButton::new("spotlight-picker-done", "Done")
                    .build(self.kit)
                    .on_press(|s: &mut Spotlight, _: &mut Tx| s.toggle_picker()),
            );
        let list = if matches.is_empty() {
            el().w_full().py(28.0).center().child(self.dim(format!(
                "No characters matching “{}”",
                self.s.search.text.trim()
            )))
        } else {
            #[allow(clippy::cast_precision_loss)]
            let columns = PICKER_COLUMNS as f32;
            let cell = (width - GUTTER - GAP * (columns - 1.0)) / columns;
            let mut list = col()
                .key("spotlight-picker")
                .w_full()
                .max_h(MAX_HEIGHT)
                .min_h(0.0)
                .shrink()
                .gap(GAP)
                .pr(GUTTER)
                .scroll(ScrollSpec::default());
            for (at, pair) in matches.chunks(PICKER_COLUMNS).enumerate() {
                let first = at * PICKER_COLUMNS;
                let mut cells = row().key(row_key(first)).w_full().gap(GAP);
                for (column, info) in pair.iter().enumerate() {
                    cells = cells.child(self.character_card(info, first + column).w(cell));
                }
                list = list.child(cells);
            }
            list.boxxy_scroll_bar(self.tok)
        };
        col()
            .w_full()
            .min_h(0.0)
            .shrink()
            .gap(12.0)
            .child(header)
            .child(list)
            .child(row().w_full().justify_center().child(
                self.dim(
                    "Type to filter  •  Arrows Navigate  •  Enter Select  •  Esc Back to Chat",
                ),
            ))
    }

    fn character_card(&self, info: &CharacterInfo, index: usize) -> El {
        let tok = self.tok;
        let id = info.config.id.clone();
        let name = resolve_character_display_name(info);
        let tint = tint_of(info);
        let activity = self.s.activity(info);
        let model = info.model_label.as_deref().unwrap_or_default().trim();
        let about = if activity.thinking {
            "Working…".to_string()
        } else if activity.in_terminal && !model.is_empty() {
            format!("Live in Terminal · {model}")
        } else if activity.in_terminal {
            "Live in Terminal".to_string()
        } else if model.is_empty() {
            info.config.duties.clone()
        } else {
            model.to_string()
        };
        let mut title = row().gap(6.0).items_center().child(
            text(name.as_str())
                .shrink()
                .truncate()
                .font(type_scale::em(0.94, 700.0))
                .color(tok.card_fg),
        );
        if let Some(color) = activity_color(&activity, tint) {
            title = title.child(dot(color, 8.0));
        }
        if activity.tasks > 0 {
            title = title
                .child(boxxy_gpa::icon_el(
                    "boxxy-timer-symbolic",
                    11.0,
                    tok.card_fg.alpha(0.7),
                ))
                .child(self.dim(activity.tasks.to_string()));
        }
        let picked = self.s.picked == Some(index);
        let (fill, border) = if picked {
            (tint.alpha(0.22), tint)
        } else if activity.current {
            (tok.card_fg.alpha(0.05), tint.alpha(0.5))
        } else {
            (tok.card_fg.alpha(0.05), tok.card_fg.alpha(0.12))
        };
        let mut card = row()
            .key(format!("spotlight-pick-{id}"))
            .role("button")
            .label(format!("Select {name}"))
            .px(11.0)
            .py(9.0)
            .gap(10.0)
            .radius(12.0)
            .fill(fill)
            .border(2.0, border)
            .items_center()
            .on_hover(move |s: &mut Spotlight| s.picked = Some(index))
            .on_press(move |s: &mut Spotlight, _: &mut Tx| s.open_character(&id))
            .child(round_avatar(
                cached_avatar(info).as_ref(),
                &name,
                tint,
                AVATAR,
            ))
            .child(
                col()
                    .grow(1.0)
                    .shrink()
                    .min_w(0.0)
                    .gap(2.0)
                    .child(title)
                    .child(self.dim(about).shrink().truncate()),
            );
        if self.s.search.text.trim().is_empty() && index < 9 {
            card = card.child(self.dim(format!("Alt+{}", index + 1)));
        }
        card
    }
}
