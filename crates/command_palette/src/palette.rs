//! Native Rune `CommandPalette` overlay (`Ctrl+Shift+P`): a modal search field that keeps the
//! keyboard while `Up`/`Down`/`PageUp`/`PageDown` move through an `El::virtual_rows` list.

use crate::catalog::{CommandItem, CommandKind, builtin_commands};
use crate::search::{IndexedEntry, ranked_visible_indices};
use boxxy_keybindings::Chord;
use boxxy_themes::{BoxxyChrome, BoxxyTokens, Surface, boxxy_tokens, type_scale};
use rune::{
    El, Key, KeyEvent, ScrollSpec, TextEdit, TextStyle, Transition, Tx, col, el, row, text,
};
use rune_kit::{Kit, TextInput};
use std::borrow::Cow;

const SCROLL_KEY: &str = "cmd-palette-scroll";
const PAGE_ROWS: usize = 6;

const ROW_HEIGHT: f32 = 56.0;
const ROW_GAP: f32 = 2.0;
/// Space around the rows, which also holds the shadow of a highlighted one.
const LIST_PAD: f32 = 10.0;
const LIST_HEIGHTS: (f32, f32) = (260.0, 460.0);
const CARD_WIDTHS: (f32, f32) = (288.0, 478.0);
/// From the top of the window to the card.
const TOP: f32 = 68.0;

/// Resolved command emitted when the user activates a row in the Command Palette.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CommandActivation {
    pub title: String,
    pub action: String,
    pub parameter: Option<String>,
    pub kind: CommandKind,
}

/// Actions emitted by interactive elements inside [`command_palette_view`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommandPaletteAction {
    /// The search field was edited; its text is already in the state.
    QueryChanged,
    MoveNext,
    MovePrev,
    PageDown,
    PageUp,
    ActivateSelected,
    /// Runs the command with this [`CommandItem::row_key`].
    ActivateRow(String),
    Dismiss,
}

/// Pure-Rust MVU state for the `Ctrl+Shift+P` Command Palette overlay.
#[derive(Clone, Debug)]
pub struct CommandPaletteState {
    pub open: bool,
    pub query_edit: TextEdit,
    static_count: usize,
    entries: Vec<IndexedEntry>,
    scores: Vec<Option<u32>>,
    visible_indices: Vec<usize>,
    pub selected_pos: usize,
    pub version: u64,
}

impl Default for CommandPaletteState {
    fn default() -> Self {
        Self::new()
    }
}

impl CommandPaletteState {
    #[must_use]
    pub fn new() -> Self {
        Self::with_static_commands(builtin_commands())
    }

    #[must_use]
    pub fn with_static_commands(static_items: Vec<CommandItem>) -> Self {
        let static_count = static_items.len();
        let entries: Vec<IndexedEntry> = static_items.into_iter().map(IndexedEntry::new).collect();
        let mut scores = Vec::with_capacity(entries.len());
        let visible_indices = ranked_visible_indices(&entries, "", &mut scores);
        Self {
            open: false,
            query_edit: TextEdit::new(""),
            static_count,
            entries,
            scores,
            visible_indices,
            selected_pos: 0,
            version: 1,
        }
    }

    /// Opens the palette, synchronizes live keybinding chords, resets the query and selection,
    /// and focuses the search field.
    pub fn open(&mut self) {
        self.sync_shortcuts();
        self.open = true;
        self.set_query("");
        self.query_edit.focused = true;
    }

    /// Closes the palette.
    pub fn close(&mut self) {
        self.open = false;
    }

    /// Toggles the palette open/closed.
    pub fn toggle(&mut self) {
        if self.open {
            self.close();
        } else {
            self.open();
        }
    }

    /// Synchronizes static command shortcut badges with the active `boxxy_keybindings::keymap()`.
    pub fn sync_shortcuts(&mut self) {
        let fresh = builtin_commands();
        if fresh.len() != self.static_count {
            return;
        }
        let mut changed = false;
        for (idx, item) in fresh.into_iter().enumerate() {
            if self.entries[idx].item.shortcut != item.shortcut {
                self.entries[idx] = IndexedEntry::new(item);
                changed = true;
            }
        }
        if changed {
            self.version += 1;
        }
    }

    /// Replaces the bookmarks. The selected command stays selected while it still matches.
    pub fn set_bookmarks(&mut self, commands: Vec<CommandItem>) {
        self.replace_dynamic(CommandKind::Bookmark, commands);
    }

    /// Replaces the past conversations, which are listed last.
    pub fn set_conversations(&mut self, commands: Vec<CommandItem>) {
        self.replace_dynamic(CommandKind::Conversation, commands);
    }

    fn replace_dynamic(&mut self, kind: CommandKind, commands: Vec<CommandItem>) {
        let dynamic = &self.entries[self.static_count..];
        let current = dynamic.iter().map(|e| &e.item).filter(|i| i.kind == kind);
        if current.eq(&commands) {
            return;
        }

        let selected = self.selected_item().map(CommandItem::row_key);
        let mut others = self.entries.split_off(self.static_count);
        others.retain(|e| e.item.kind != kind);
        let new = commands.into_iter().map(IndexedEntry::new);
        if kind == CommandKind::Conversation {
            self.entries.extend(others);
            self.entries.extend(new);
        } else {
            self.entries.extend(new);
            self.entries.extend(others);
        }
        self.recompute_visible();
        if let Some(pos) = selected.and_then(|key| self.position_of(&key)) {
            self.selected_pos = pos;
        }
    }

    /// Replaces the search query, re-scores all entries, and resets selection to row 0.
    pub fn set_query(&mut self, query: &str) {
        let focused = self.query_edit.focused;
        self.query_edit = TextEdit::new(query);
        self.query_edit.set_caret(query.len());
        self.query_edit.focused = focused;
        self.recompute_visible();
    }

    fn recompute_visible(&mut self) {
        self.visible_indices =
            ranked_visible_indices(&self.entries, &self.query_edit.text, &mut self.scores);
        self.selected_pos = 0;
        self.version += 1;
    }

    #[must_use]
    pub fn total_entries(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    pub fn visible_count(&self) -> usize {
        self.visible_indices.len()
    }

    #[must_use]
    pub fn visible_item(&self, visible_pos: usize) -> Option<&CommandItem> {
        let &entry_idx = self.visible_indices.get(visible_pos)?;
        self.entries.get(entry_idx).map(|e| &e.item)
    }

    #[must_use]
    pub fn selected_item(&self) -> Option<&CommandItem> {
        self.visible_item(self.selected_pos)
    }

    fn position_of(&self, row_key: &str) -> Option<usize> {
        (0..self.visible_count()).find(|&pos| {
            self.visible_item(pos)
                .is_some_and(|i| i.row_key() == row_key)
        })
    }

    pub fn move_next(&mut self) {
        let len = self.visible_indices.len();
        if len == 0 {
            self.selected_pos = 0;
            return;
        }
        self.selected_pos = (self.selected_pos + 1) % len;
        self.version += 1;
    }

    pub fn move_prev(&mut self) {
        let len = self.visible_indices.len();
        if len == 0 {
            self.selected_pos = 0;
            return;
        }
        self.selected_pos = if self.selected_pos == 0 {
            len - 1
        } else {
            self.selected_pos - 1
        };
        self.version += 1;
    }

    pub fn page_down(&mut self) {
        let len = self.visible_indices.len();
        if len == 0 {
            self.selected_pos = 0;
            return;
        }
        self.selected_pos = (self.selected_pos + PAGE_ROWS).min(len - 1);
        self.version += 1;
    }

    pub fn page_up(&mut self) {
        if self.visible_indices.is_empty() {
            self.selected_pos = 0;
            return;
        }
        self.selected_pos = self.selected_pos.saturating_sub(PAGE_ROWS);
        self.version += 1;
    }

    /// Activates the visible row at `visible_pos`, closing the palette and returning its payload.
    pub fn activate_visible(&mut self, visible_pos: usize) -> Option<CommandActivation> {
        let item = self.visible_item(visible_pos)?.clone();
        self.open = false;
        let activation = CommandActivation {
            title: item.title,
            action: item.action,
            parameter: item.parameter,
            kind: item.kind,
        };
        Some(activation)
    }

    /// Activates the currently selected row.
    pub fn activate_selected(&mut self) -> Option<CommandActivation> {
        self.activate_visible(self.selected_pos)
    }

    /// Applies a [`CommandPaletteAction`] to state, returning `Some(CommandActivation)` if a
    /// command was activated.
    pub fn apply_action(
        &mut self,
        action: CommandPaletteAction,
        tx: &mut Tx,
    ) -> Option<CommandActivation> {
        match action {
            CommandPaletteAction::QueryChanged => {
                self.recompute_visible();
                tx.scroll_to(SCROLL_KEY, 0.0, 0.0);
                return None;
            }
            CommandPaletteAction::MoveNext => self.move_next(),
            CommandPaletteAction::MovePrev => self.move_prev(),
            CommandPaletteAction::PageDown => self.page_down(),
            CommandPaletteAction::PageUp => self.page_up(),
            CommandPaletteAction::ActivateSelected => return self.activate_selected(),
            CommandPaletteAction::ActivateRow(key) => {
                return self.activate_visible(self.position_of(&key)?);
            }
            CommandPaletteAction::Dismiss => {
                self.close();
                return None;
            }
        }
        if let Some(item) = self.selected_item() {
            tx.scroll_into_view_in(SCROLL_KEY, item.row_key());
        }
        None
    }

    /// The selection move for a key pressed in the search field. An input method that is
    /// composing keeps its keys.
    fn navigation(&self, ev: &KeyEvent) -> Option<CommandPaletteAction> {
        if self.query_edit.is_composing() {
            return None;
        }
        match ev.key {
            Key::Down => Some(CommandPaletteAction::MoveNext),
            Key::Up => Some(CommandPaletteAction::MovePrev),
            Key::PageDown => Some(CommandPaletteAction::PageDown),
            Key::PageUp => Some(CommandPaletteAction::PageUp),
            _ => None,
        }
    }
}

/// One keycap per key of `chord`.
fn keycaps(chord: Chord, selected: bool, tok: &BoxxyTokens) -> El {
    let (lit_fill, lit_border) = (tok.ink_border.alpha(0.12), tok.ink_border.alpha(0.35));
    let lit_fg = if selected {
        tok.accent_fg
    } else {
        tok.hover_fg
    };
    let (fill, border, fg) = if selected {
        (lit_fill, lit_border, lit_fg)
    } else {
        (tok.card_bg, tok.ink_border.alpha(0.45), tok.card_fg)
    };
    row()
        .gap(6.0)
        .items_center()
        .children(chord.key_labels().into_iter().map(|key| {
            el().h(24.0)
                .min_w(26.0)
                .px(5.0)
                .center()
                .radius(6.0)
                .fill(fill)
                .group_fill(lit_fill)
                .border(tok.thin_border, border)
                .group_border(lit_border)
                .child(
                    text(key)
                        .font(type_scale::em(0.85, 400.0))
                        .color(fg)
                        .group_color(lit_fg),
                )
        }))
}

fn render_palette_row<S: 'static>(
    item: &CommandItem,
    selected: bool,
    tok: &BoxxyTokens,
    on_action: impl Fn(&mut S, CommandPaletteAction, &mut Tx) + Clone + 'static,
) -> El {
    let face = el()
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .radius(10.0)
        .border(tok.border_width, tok.ink_border)
        .box_shadow(tok.shadow_control);
    let face = if selected {
        face.fill(tok.accent)
    } else {
        face.fill(tok.surface_hover).group_opacity(0.0, 1.0)
    };
    let lit_fg = if selected {
        tok.accent_fg
    } else {
        tok.hover_fg
    };
    let label = |content: &str, font: TextStyle, fg, lit: f32| {
        text(content.to_string())
            .font(font)
            .shrink()
            .truncate()
            .color(if selected { lit_fg.alpha(lit) } else { fg })
            .group_color(lit_fg.alpha(lit))
    };

    let key = item.row_key();
    let mut r = row()
        .key(key.clone())
        .role("option")
        .label(item.title.clone())
        .a11y_selected(selected)
        .w_full()
        .h(ROW_HEIGHT)
        .px(20.0)
        .gap(12.0)
        .items_center()
        .focusable(false)
        .hover_group()
        .on_press(move |s: &mut S, tx: &mut Tx| {
            on_action(s, CommandPaletteAction::ActivateRow(key.clone()), tx);
        })
        .child(face)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(label(
                    &item.title,
                    type_scale::em(1.0, if selected { 700.0 } else { 600.0 }),
                    tok.popover_fg,
                    1.0,
                ))
                .child(label(
                    item.display_subtitle(),
                    type_scale::em(1.0, 500.0).mono(),
                    tok.popover_fg.alpha(0.55),
                    0.82,
                )),
        );
    if let Some(chord) = item.shortcut {
        r = r.child(keycaps(chord, selected, tok));
    }
    r
}

/// Renders the anchored `Ctrl+Shift+P` Command Palette overlay when `state.open` is `true`.
#[must_use]
pub fn command_palette_view<S: 'static>(
    state: &CommandPaletteState,
    kit: Kit,
    get_state: impl Fn(&S) -> &CommandPaletteState + Clone + 'static,
    get_state_mut: impl for<'a> Fn(&'a mut S) -> &'a mut CommandPaletteState + Clone + 'static,
    on_action: impl Fn(&mut S, CommandPaletteAction, &mut Tx) + Clone + 'static,
) -> Option<El> {
    if !state.open {
        return None;
    }

    let tok = boxxy_tokens(&kit);
    let visible_count = state.visible_count();
    let version = state.version;

    let search_input = {
        let lens = get_state_mut.clone();
        let (on_change, on_submit, on_nav) =
            (on_action.clone(), on_action.clone(), on_action.clone());
        TextInput::new(&state.query_edit)
            .plain()
            .width(None)
            .height(24.0)
            .text_style(type_scale::BODY.lh(20.0))
            .placeholder("Search commands...")
            .label("Search commands")
            .on_edit(move |s: &mut S| &mut lens(s).query_edit)
            .on_change(move |s: &mut S, tx| on_change(s, CommandPaletteAction::QueryChanged, tx))
            .on_submit(move |s: &mut S, tx| {
                on_submit(s, CommandPaletteAction::ActivateSelected, tx);
            })
            .on_key_preview(move |s: &mut S, ev, tx| {
                let Some(action) = get_state_mut(s).navigation(ev) else {
                    return false;
                };
                on_nav(s, action, tx);
                true
            })
            .build(&kit)
            .key("cmd-palette-search")
            .active_descendant(state.selected_item().map_or_default(CommandItem::row_key))
            .grow(1.0)
            .min_w(0.0)
    };

    let search_bar = row()
        .key("cmd-palette-search-bar")
        .w_full()
        .h(34.0)
        // The field adds its own space before the text.
        .px(9.0)
        .items_center()
        .radius(9.0)
        .fill(tok.card_bg)
        .border(tok.border_width, tok.accent)
        .box_shadow(tok.shadow_control)
        .child(boxxy_gpa::icon_el(
            "boxxy-edit-find-symbolic",
            16.0,
            tok.card_fg.alpha(0.65),
        ))
        .child(search_input);

    let rows = visible_count as f32;
    let list_height = (rows * (ROW_HEIGHT + ROW_GAP) - ROW_GAP + 2.0 * LIST_PAD)
        .clamp(LIST_HEIGHTS.0, LIST_HEIGHTS.1);
    let list_body = if visible_count == 0 {
        let dim = tok.popover_fg.alpha(0.55);
        col()
            .key("cmd-palette-empty")
            .w_full()
            .h(list_height)
            .shrink()
            .min_h(0.0)
            .gap(8.0)
            .center()
            .child(boxxy_gpa::icon_el("boxxy-edit-find-symbolic", 24.0, dim))
            .child(
                text("No matching commands")
                    .font(type_scale::BODY)
                    .color(dim),
            )
    } else {
        let get_key = get_state.clone();
        let get_build = get_state;
        let on_act_row = on_action.clone();
        let kit_rows = kit.clone();

        col()
            .key(SCROLL_KEY)
            .role("listbox")
            .label("Commands")
            .w_full()
            .h(list_height)
            .shrink()
            .min_h(0.0)
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(
                col()
                    .key("cmd-palette-virtual-list")
                    .w_full()
                    .px(8.0)
                    .py(LIST_PAD)
                    .gap(ROW_GAP)
                    .growth(rune::GrowthSpec::default())
                    .virtual_rows_version(version)
                    .virtual_rows::<S>(
                        visible_count,
                        ROW_HEIGHT,
                        move |s: &S, idx: usize| {
                            Cow::Owned(
                                get_key(s)
                                    .visible_item(idx)
                                    .map_or_default(CommandItem::row_key),
                            )
                        },
                        move |s: &S, idx: usize| {
                            let st = get_build(s);
                            let tok_row = boxxy_tokens(&kit_rows);
                            if let Some(item) = st.visible_item(idx) {
                                render_palette_row(
                                    item,
                                    idx == st.selected_pos,
                                    &tok_row,
                                    on_act_row.clone(),
                                )
                            } else {
                                el().h(ROW_HEIGHT)
                            }
                        },
                    ),
            )
            .boxxy_scroll_bar(&tok)
    };

    let on_dismiss = on_action;
    let card = col()
        .key("cmd-palette-card")
        .role("dialog")
        .label("Command Palette")
        .modal_tx(true, move |s: &mut S, tx: &mut Tx| {
            on_dismiss(s, CommandPaletteAction::Dismiss, tx);
        })
        .w_full()
        .min_w(CARD_WIDTHS.0)
        .max_w(CARD_WIDTHS.1)
        .shrink()
        .min_h(0.0)
        .px(14.0)
        .py(14.0)
        .gap(6.0)
        .radius(12.0)
        .surface(&tok, Surface::Popup)
        .child(search_bar)
        .child(list_body);

    let overlay = col()
        .key("cmd-palette-overlay")
        .w_full()
        .h_full()
        .pt(TOP)
        .pb(14.0)
        .px(14.0)
        .items_center()
        .transition(Transition::none())
        .instant_changes()
        .child(card);

    Some(overlay)
}
