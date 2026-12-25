//! Floating neo-brutalist [`AutocompletePopover`] anchored via [`rune::El::anchored_fit`],
//! supporting keyboard navigation, disabled rows, UTF-8-safe cursor splicing, WCAG
//! luminance-contrasted badges, and optional icons or circular character avatars.

#![forbid(unsafe_code)]

use std::ops::Range;

use boxxy_themes::app_theme::contrast_fg_for_hex;
use boxxy_themes::{BoxxyChrome, BoxxyTokens, boxxy_tokens, parse_rune_color, type_scale};
use rune::{Align, Anim, Color, El, Key, Pixels, ScrollSpec, Side, Tx, col, el, row, text};
use rune_kit::Kit;

/// A single suggestion row inside [`AutocompletePopover`].
#[derive(Clone, Debug)]
pub struct AutocompleteItem {
    pub id: String,
    pub label: String,
    /// A second line below the label.
    pub subtitle: Option<String>,
    /// A few words after the label.
    pub detail: Option<String>,
    /// Shown, but cannot be chosen.
    pub disabled: bool,
    /// Icon name, for a row without an avatar.
    pub icon: Option<&'static str>,
    pub badge: Option<String>,
    /// Optional `#RRGGBB` badge fill; foreground ink is computed automatically via WCAG contrast.
    pub badge_hex: Option<String>,
    /// Optional circular character avatar (`20 × 20 pt`).
    pub avatar: Option<Pixels>,
    /// Exact text spliced into the target input buffer on acceptance.
    pub insert_text: String,
}

impl AutocompleteItem {
    #[must_use]
    pub fn new(
        id: impl Into<String>,
        label: impl Into<String>,
        insert_text: impl Into<String>,
    ) -> Self {
        Self {
            id: id.into(),
            label: label.into(),
            subtitle: None,
            detail: None,
            disabled: false,
            icon: None,
            badge: None,
            badge_hex: None,
            avatar: None,
            insert_text: insert_text.into(),
        }
    }

    #[must_use]
    pub fn detail(mut self, detail: impl Into<String>) -> Self {
        self.detail = Some(detail.into());
        self
    }

    #[must_use]
    pub fn subtitle(mut self, subtitle: impl Into<String>) -> Self {
        self.subtitle = Some(subtitle.into());
        self
    }

    #[must_use]
    pub const fn icon(mut self, icon: &'static str) -> Self {
        self.icon = Some(icon);
        self
    }

    #[must_use]
    pub const fn disabled(mut self, disabled: bool) -> Self {
        self.disabled = disabled;
        self
    }

    #[must_use]
    pub fn badge(mut self, badge: impl Into<String>, hex_color: Option<String>) -> Self {
        self.badge = Some(badge.into());
        self.badge_hex = hex_color;
        self
    }

    #[must_use]
    pub fn avatar(mut self, pixels: Pixels) -> Self {
        self.avatar = Some(pixels);
        self
    }
}

/// Outcome of routing a keystroke to [`AutocompleteState::handle_key`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AutocompleteKeyOutcome {
    /// Key was not handled by the popup.
    Ignored,
    /// Selection moved up/down (popup remains open).
    Navigated(usize),
    /// User pressed `Enter` or `Tab` to accept the selected item's `insert_text`.
    Accepted {
        item_id: String,
        insert_text: String,
        replace_range: Range<usize>,
    },
    /// User pressed `Escape` to dismiss the popup.
    Dismissed,
}

/// Pure-Rust keyboard-navigable state for [`AutocompletePopover`].
#[derive(Clone, Debug, Default)]
pub struct AutocompleteState {
    pub open: bool,
    pub items: Vec<AutocompleteItem>,
    pub selected_idx: usize,
    pub replace_range: Range<usize>,
}

/// Rows that Page Up and Page Down move by.
const PAGE_ROWS: usize = 8;

impl AutocompleteState {
    /// Shows `items`. The selection stays on the same item while the query is unchanged, so a
    /// list that loads more does not move it.
    pub fn show(&mut self, items: Vec<AutocompleteItem>, replace_range: Range<usize>) {
        let kept = (self.open && self.replace_range == replace_range)
            .then(|| self.items.get(self.selected_idx))
            .flatten()
            .and_then(|old| items.iter().position(|i| i.id == old.id && !i.disabled));
        self.selected_idx = kept
            .or_else(|| items.iter().position(|i| !i.disabled))
            .unwrap_or(0);
        self.items = items;
        self.replace_range = replace_range;
        self.open = !self.items.is_empty();
    }

    pub fn dismiss(&mut self) {
        self.open = false;
        self.items.clear();
        self.selected_idx = 0;
    }

    pub fn move_up(&mut self) {
        self.step(false);
    }

    pub fn move_down(&mut self) {
        self.step(true);
    }

    /// Moves to the next row that can be chosen, around the ends.
    fn step(&mut self, down: bool) {
        let count = self.items.len();
        let mut idx = self.selected_idx;
        for _ in 0..count {
            idx = if down { idx + 1 } else { idx + count - 1 } % count;
            if !self.items[idx].disabled {
                self.selected_idx = idx;
                return;
            }
        }
    }

    /// Moves by a page, stopping at the ends.
    fn page(&mut self, down: bool) {
        let from = self.selected_idx;
        let enabled = |idx: &usize| !self.items[*idx].disabled;
        let target = if down {
            let to = (from + PAGE_ROWS).min(self.items.len().saturating_sub(1));
            (from..=to).rev().find(enabled)
        } else {
            (from.saturating_sub(PAGE_ROWS)..=from).find(enabled)
        };
        self.selected_idx = target.unwrap_or(from);
    }

    /// Accepts the currently selected item (or `index` if provided) and closes the popup.
    /// A disabled item is not accepted.
    #[must_use]
    pub fn accept(&mut self, index: Option<usize>) -> Option<AutocompleteKeyOutcome> {
        if !self.open {
            return None;
        }
        let idx = index.unwrap_or(self.selected_idx);
        let chosen = self.items.get(idx).filter(|i| !i.disabled)?.clone();
        let range = self.replace_range.clone();
        self.dismiss();
        Some(AutocompleteKeyOutcome::Accepted {
            item_id: chosen.id,
            insert_text: chosen.insert_text,
            replace_range: range,
        })
    }

    /// Routes navigation, `Tab`/`Enter` and `Escape` while the popup is open. `shift` turns
    /// `Tab` around and leaves the other keys to the field.
    #[must_use]
    pub fn handle_key(&mut self, key: &Key, shift: bool) -> AutocompleteKeyOutcome {
        if !self.open || self.items.is_empty() {
            return AutocompleteKeyOutcome::Ignored;
        }
        match key {
            Key::Tab if shift => self.move_up(),
            Key::Escape => {
                self.dismiss();
                return AutocompleteKeyOutcome::Dismissed;
            }
            _ if shift => return AutocompleteKeyOutcome::Ignored,
            Key::Up => self.move_up(),
            Key::Down => self.move_down(),
            Key::PageUp => self.page(false),
            Key::PageDown => self.page(true),
            Key::Tab | Key::Enter => {
                return self.accept(None).unwrap_or(AutocompleteKeyOutcome::Ignored);
            }
            _ => return AutocompleteKeyOutcome::Ignored,
        }
        AutocompleteKeyOutcome::Navigated(self.selected_idx)
    }
}

/// Key of the scrolling list inside the popup `key`.
#[must_use]
pub fn autocomplete_scroll_key(key: &str) -> String {
    format!("{key}-scroll")
}

/// Key of a row inside the popup `key`.
#[must_use]
pub fn autocomplete_row_key(key: &str, index: usize) -> String {
    format!("{key}-row-{index}")
}

/// Splices `insert_text` into `source` across `replace_range` (clamped safely to UTF-8 char
/// boundaries), returning `(updated_text, new_cursor_byte_offset)`.
#[must_use]
pub fn splice_completion(
    source: &str,
    replace_range: Range<usize>,
    insert_text: &str,
    append_space: bool,
) -> (String, usize) {
    let mut start = replace_range.start.min(source.len());
    let mut end = replace_range.end.min(source.len()).max(start);
    while start > 0 && !source.is_char_boundary(start) {
        start -= 1;
    }
    while end < source.len() && !source.is_char_boundary(end) {
        end += 1;
    }

    let mut out = String::with_capacity(source.len() + insert_text.len() + 1);
    out.push_str(&source[..start]);
    out.push_str(insert_text);
    if append_space && !insert_text.ends_with(' ') && !source[end..].starts_with(' ') {
        out.push(' ');
    }
    let cursor = out.len();
    out.push_str(&source[end..]);
    (out, cursor)
}

/// Floating neo-brutalist autocomplete popup anchored to an input element via `El::anchored_fit`.
pub struct AutocompletePopover<'a> {
    key: String,
    anchor_key: Option<String>,
    state: &'a AutocompleteState,
    side: Side,
    width: f32,
}

/// Tallest the list grows before it scrolls.
const MAX_LIST_HEIGHT: f32 = 300.0;

impl<'a> AutocompletePopover<'a> {
    #[must_use]
    pub fn new(key: impl Into<String>, state: &'a AutocompleteState) -> Self {
        Self {
            key: key.into(),
            anchor_key: None,
            state,
            side: Side::Top,
            width: 340.0,
        }
    }

    /// Anchors this popup to `anchor_key` using Rune's [`El::anchored_fit`].
    #[must_use]
    pub fn anchored_to(mut self, anchor_key: impl Into<String>, side: Side) -> Self {
        self.anchor_key = Some(anchor_key.into());
        self.side = side;
        self
    }

    #[must_use]
    pub const fn width(mut self, width: f32) -> Self {
        self.width = width;
        self
    }

    /// Builds the popup [`El`] (returns an empty zero-size [`El`] when closed or empty).
    /// `on_select` attaches click handlers for each row index. Clicks leave the keyboard focus
    /// where it is.
    #[must_use]
    pub fn build<S: 'static>(
        self,
        kit: &Kit,
        on_select: impl Fn(&mut S, usize, &mut Tx) + Clone + 'static,
    ) -> El {
        if !self.state.open || self.state.items.is_empty() {
            return el().key(self.key);
        }

        let tok = boxxy_tokens(kit);
        let rows = self.state.items.iter().enumerate().map(|(idx, item)| {
            let row = item_row(item, idx == self.state.selected_idx, &tok)
                .key(autocomplete_row_key(&self.key, idx));
            if item.disabled {
                return row.on_press(|_: &mut S, tx: &mut Tx| tx.live_only());
            }
            let handler = on_select.clone();
            let hover = if idx == self.state.selected_idx {
                tok.hover_on(tok.accent, tok.accent_fg)
            } else {
                tok.surface_hover
            };
            row.hover_fill(hover)
                .on_press(move |s: &mut S, tx: &mut Tx| handler(s, idx, tx))
        });
        let scroll_key = autocomplete_scroll_key(&self.key);
        let list = col()
            .key(self.key.as_str())
            .role("listbox")
            .label("Suggestions")
            .w(self.width)
            .px(6.0)
            .py(6.0)
            .min_h(0.0)
            .radius(kit.radius.md)
            .fill(tok.popover_bg)
            .border(tok.border_width, tok.ink_border)
            .box_shadow(tok.shadow_popover)
            .preserve_focus_on_press(true)
            .child(
                col()
                    .key(scroll_key)
                    .w_full()
                    .shrink()
                    .min_h(0.0)
                    .max_h(MAX_LIST_HEIGHT)
                    .scroll(ScrollSpec::default())
                    .child(col().w_full().gap(2.0).children(rows))
                    .boxxy_scroll_bar(&tok),
            );

        if let Some(anchor) = self.anchor_key {
            list.anchored_fit(anchor, self.side, Align::Start, 6.0)
        } else {
            list
        }
    }
}

fn item_row(item: &AutocompleteItem, selected: bool, tok: &BoxxyTokens) -> El {
    let (fill, fg) = if selected && !item.disabled {
        (tok.accent, tok.accent_fg)
    } else {
        (Color::TRANSPARENT, tok.popover_fg)
    };
    let mut row_el = row()
        .role("option")
        .label(item.label.clone())
        .a11y_selected(selected)
        .focusable(false)
        .preserve_focus_on_press(true)
        .w_full()
        .px(8.0)
        .py(5.0)
        .gap(10.0)
        .items_center()
        .radius(6.0)
        .fill(fill)
        .hover_motion(Anim::INSTANT, Anim::INSTANT);
    if item.disabled {
        row_el = row_el.opacity(0.48);
    }
    if let Some(avatar) = &item.avatar {
        row_el = row_el.child(
            el().size(28.0, 28.0)
                .radius(14.0)
                .clip_rounded(14.0)
                .border(tok.thin_border, tok.ink_border)
                .pixels(avatar),
        );
    } else if let Some(icon) = item.icon {
        row_el = row_el.child(boxxy_gpa::icon_el(icon, 16.0, fg.alpha(0.7)));
    }

    let mut label = text(item.label.as_str())
        .truncate_middle()
        .font(type_scale::BODY)
        .color(fg);
    // A bare command keeps its name whole and its description beside it.
    let bare = item.avatar.is_none() && item.icon.is_none() && item.badge.is_none();
    if bare && item.subtitle.is_none() {
        label = label.min_w(76.0);
    } else {
        label = label.shrink();
    }
    let mut words = col().min_w(0.0).gap(1.0).child(label);
    if let Some(subtitle) = &item.subtitle {
        words = words.child(
            text(subtitle.as_str())
                .shrink()
                .truncate()
                .font(type_scale::CAPTION)
                .color(fg.alpha(0.75)),
        );
    }
    if !bare || item.subtitle.is_some() {
        words = words.grow(1.0);
    }
    row_el = row_el.child(words);

    if let Some(detail) = &item.detail {
        row_el = row_el.child(
            text(detail.as_str())
                .shrink()
                .truncate()
                .font(type_scale::CAPTION)
                .color(fg.alpha(0.75)),
        );
    }
    if let Some(badge) = &item.badge {
        let (badge_bg, badge_fg) = match item.badge_hex.as_deref() {
            Some(hex) => (
                parse_rune_color(hex, tok.secondary),
                parse_rune_color(&contrast_fg_for_hex(hex), tok.secondary_fg),
            ),
            None => (tok.secondary, tok.secondary_fg),
        };
        row_el = row_el.child(
            el().px(6.0)
                .py(2.0)
                .radius(5.0)
                .fill(badge_bg)
                .border(tok.thin_border, tok.ink_border)
                .child(
                    text(badge.as_str())
                        .font(type_scale::em(0.9, 700.0))
                        .color(badge_fg),
                ),
        );
    }
    row_el
}
