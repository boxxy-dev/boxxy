//! The Bookmarks page of the window's sidebar: a search field, the bookmarks, the menu behind
//! each one's `⋮`, and the question before one is deleted.

use std::rc::Rc;

use crate::parser::BookmarkTemplate;
use crate::{Bookmark, ScriptLanguage};
use boxxy_core_widgets::{
    EditField, MenuLead, RenameLabels, TactileButton, TactileTone, item_menu, menu_item,
    rename_item, rename_row,
};
use boxxy_themes::{BoxxyChrome, BoxxyTokens, boxxy_tokens, type_scale};
use rune::{
    Align, Color, Cursor, Drag, El, HasPopup, Key, Phase, ScrollSpec, Side, TextEdit, Tx, col, el,
    row, text,
};
use rune_kit::{Kit, TextInput};
use uuid::Uuid;

const SCROLL_KEY: &str = "bookmarks-scroll";
const ROW_HEIGHT: f32 = 40.0;
const ROW_GAP: f32 = 2.0;
/// How far left of its handle a drag may go before it no longer moves the row.
const DRAG_MARGIN: f32 = 24.0;
/// How often a drag held at the edge of the list scrolls on.
const DRAG_SCROLL: std::time::Duration = std::time::Duration::from_millis(120);

const RENAME: RenameLabels<'static> = RenameLabels {
    prefix: "bm",
    item: "Rename",
    field: "Bookmark name",
};

/// A bookmark with its script and what the rows show of it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BookmarkEntry {
    pub bookmark: Bookmark,
    /// `None` when the script file is missing.
    pub script: Option<String>,
    pub language: ScriptLanguage,
    pub placeholder_count: usize,
}

impl BookmarkEntry {
    #[must_use]
    pub fn from_bookmark(bookmark: Bookmark, script: Option<String>) -> Self {
        let content = script.as_deref().unwrap_or_default();
        let language = bookmark.language(content);
        let placeholder_count = BookmarkTemplate::parse(content).placeholders.len();
        Self {
            bookmark,
            script,
            language,
            placeholder_count,
        }
    }

    /// The script, or nothing when its file is missing.
    #[must_use]
    pub fn script_text(&self) -> &str {
        self.script.as_deref().unwrap_or_default()
    }

    /// `needle` is in lower case.
    fn matches(&self, needle: &str) -> bool {
        [
            &self.bookmark.name,
            &self.bookmark.filename,
            self.script_text(),
        ]
        .iter()
        .any(|field| field.to_lowercase().contains(needle))
    }
}

/// The open menu of one bookmark.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BookmarkMenu {
    pub id: Uuid,
    pub renaming: bool,
}

/// A bookmark being dragged, and the place it would take. `None` while it is outside the list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BookmarkDrag {
    pub id: Uuid,
    pub to: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BookmarksSidebarAction {
    /// The search changed to this text.
    Search(String),
    New,
    Run(Uuid),
    RunInNewTab(Uuid),
    Edit(Uuid),
    Rename {
        id: Uuid,
        name: String,
    },
    Copy(Uuid),
    AskDelete(Uuid),
    CancelDelete,
    Delete(Uuid),
    OpenMenu(Uuid),
    CloseMenu,
    ToggleRename,
    Drag(BookmarkDrag),
    Drop,
    CancelDrag,
}

#[derive(Clone, Debug, Default)]
pub struct BookmarksSidebarState {
    entries: Rc<[BookmarkEntry]>,
    query: String,
    /// The entries that match the search.
    found: Vec<usize>,
    pub menu: Option<BookmarkMenu>,
    /// The bookmark that is deleted once the user agrees.
    pub deleting: Option<Uuid>,
    pub drag: Option<BookmarkDrag>,
}

impl BookmarksSidebarState {
    #[must_use]
    pub fn new(entries: Vec<BookmarkEntry>) -> Self {
        let mut state = Self::default();
        state.set_entries(entries);
        state
    }

    #[must_use]
    pub fn entries(&self) -> &[BookmarkEntry] {
        &self.entries
    }

    #[must_use]
    pub fn entry(&self, id: Uuid) -> Option<&BookmarkEntry> {
        self.entries.iter().find(|e| e.bookmark.id == id)
    }

    /// Replaces the bookmarks. What was open for one that is gone closes.
    pub fn set_entries(&mut self, entries: Vec<BookmarkEntry>) {
        self.entries = entries.into();
        let gone = |id: Uuid| !self.entries.iter().any(|e| e.bookmark.id == id);
        self.menu.take_if(|m| gone(m.id));
        self.deleting.take_if(|id| gone(*id));
        // Its place was counted in the old list.
        self.drag = None;
        self.search();
    }

    fn search(&mut self) {
        let needle = self.query.trim().to_lowercase();
        let entries = self.entries.iter().enumerate();
        self.found = entries
            .filter(|(_, e)| needle.is_empty() || e.matches(&needle))
            .map(|(idx, _)| idx)
            .collect();
    }

    /// Applies what an action changes here. Returns the new order after a drop that moved a
    /// bookmark. The app carries out the rest.
    pub fn apply_action(&mut self, action: &BookmarksSidebarAction) -> Option<Vec<Uuid>> {
        match action {
            BookmarksSidebarAction::Search(query) => {
                self.query.clone_from(query);
                self.drag = None;
                self.search();
            }
            BookmarksSidebarAction::OpenMenu(id) => {
                self.menu = Some(BookmarkMenu {
                    id: *id,
                    renaming: false,
                });
            }
            BookmarksSidebarAction::ToggleRename => {
                if let Some(menu) = &mut self.menu {
                    menu.renaming = !menu.renaming;
                }
            }
            BookmarksSidebarAction::AskDelete(id) => {
                self.menu = None;
                self.deleting = Some(*id);
            }
            BookmarksSidebarAction::CancelDelete | BookmarksSidebarAction::Delete(_) => {
                self.deleting = None;
            }
            BookmarksSidebarAction::Drag(drag) => self.drag = Some(*drag),
            BookmarksSidebarAction::CancelDrag => self.drag = None,
            BookmarksSidebarAction::Drop => return self.drop_dragged(),
            BookmarksSidebarAction::New
            | BookmarksSidebarAction::Run(_)
            | BookmarksSidebarAction::RunInNewTab(_)
            | BookmarksSidebarAction::Edit(_)
            | BookmarksSidebarAction::Rename { .. }
            | BookmarksSidebarAction::Copy(_)
            | BookmarksSidebarAction::CloseMenu => self.menu = None,
        }
        None
    }

    fn drop_dragged(&mut self) -> Option<Vec<Uuid>> {
        let drag = self.drag.take()?;
        let to = drag.to?;
        let mut order: Vec<Uuid> = self.entries.iter().map(|e| e.bookmark.id).collect();
        let from = order.iter().position(|id| *id == drag.id)?;
        if from == to || to >= order.len() {
            return None;
        }
        let id = order.remove(from);
        order.insert(to, id);
        Some(order)
    }
}

fn new_button() -> TactileButton {
    TactileButton::new("bookmarks-new", "+ New")
        .tone(TactileTone::Suggested)
        .a11y_label("New Bookmark")
}

/// The page's content, without padding around it. `width` is how wide it is drawn.
#[must_use]
pub fn bookmarks_sidebar_view<S: 'static>(
    state: &BookmarksSidebarState,
    search: Option<&EditField<'_, S>>,
    width: f32,
    kit: &Kit,
    on_action: impl Fn(&mut S, BookmarksSidebarAction, &mut Tx) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let page = col()
        .key("bookmarks-sidebar")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(8.0);
    let dim = tok.sidebar_fg.alpha(0.55);
    let on_new = on_action.clone();
    let new = new_button()
        .build(kit)
        .on_press(move |s: &mut S, tx: &mut Tx| on_new(s, BookmarksSidebarAction::New, tx));

    if state.entries.is_empty() {
        return page.child(
            col()
                .key("bookmarks-empty")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .px(20.0)
                .gap(12.0)
                .center()
                .child(boxxy_gpa::icon_el(
                    "boxxy-user-bookmarks-symbolic",
                    48.0,
                    dim,
                ))
                .child(
                    text("No Bookmarks Yet")
                        .font(type_scale::TITLE_3)
                        .color(tok.sidebar_fg),
                )
                .child(
                    text(
                        "Save Bash or Python scripts with {{{variable}}} placeholders for \
                         one-click execution in your active terminal.",
                    )
                    .shrink()
                    .wrap()
                    .align(Align::Center)
                    .font(type_scale::CAPTION)
                    .color(dim),
                )
                .child(el().pt(8.0).child(new)),
        );
    }

    let mut page = page;
    if let Some(field) = search {
        page = page.child(search_bar(field, kit, &tok, on_action.clone()));
    }
    let list = if state.found.is_empty() {
        col()
            .key("bookmarks-no-results")
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .gap(8.0)
            .center()
            .child(boxxy_gpa::icon_el("boxxy-edit-find-symbolic", 24.0, dim))
            .child(
                text("No matching bookmarks")
                    .font(type_scale::BODY)
                    .color(dim),
            )
    } else {
        // Rows of a search are not in the places that a drag would save.
        let movable = state.query.trim().is_empty() && state.entries.len() > 1;
        let rows = state.found.iter().enumerate().map(|(place, &idx)| {
            let entry = &state.entries[idx];
            bookmark_row(
                state,
                entry,
                movable.then_some(DragSpace { place, width }),
                &tok,
                on_action.clone(),
            )
        });
        col()
            .key(SCROLL_KEY)
            .label("Bookmarks")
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
                    .gap(ROW_GAP)
                    .children(rows),
            )
            .boxxy_scroll_bar(&tok)
    };
    page.child(list).child(new.w_full())
}

fn search_bar<S: 'static>(
    field: &EditField<'_, S>,
    kit: &Kit,
    tok: &BoxxyTokens,
    on_action: impl Fn(&mut S, BookmarksSidebarAction, &mut Tx) + Clone + 'static,
) -> El {
    let clear = {
        let (access, on_action) = (field.access.clone(), on_action.clone());
        move |s: &mut S, tx: &mut Tx| {
            let edit = access(s);
            let focused = edit.focused;
            *edit = TextEdit::new("");
            edit.focused = focused;
            on_action(s, BookmarksSidebarAction::Search(String::new()), tx);
        }
    };
    let (access, read, peek) = (
        field.access.clone(),
        field.access.clone(),
        field.access.clone(),
    );
    let on_escape = clear.clone();
    let input = TextInput::new(field.edit)
        .plain()
        .width(None)
        .height(24.0)
        .text_style(type_scale::BODY.lh(20.0))
        .placeholder("Search bookmarks...")
        .label("Search bookmarks")
        .on_edit(move |s: &mut S| access(s))
        .on_change(move |s: &mut S, tx| {
            let query = read(s).text.clone();
            on_action(s, BookmarksSidebarAction::Search(query), tx);
            tx.scroll_to(SCROLL_KEY, 0.0, 0.0);
        })
        .on_key_preview(move |s: &mut S, ev, tx| {
            let edit = peek(s);
            if ev.key != Key::Escape || edit.is_composing() {
                return false;
            }
            if edit.text.is_empty() {
                tx.blur();
            } else {
                on_escape(s, tx);
            }
            true
        })
        .build(kit)
        .key("bookmarks-search")
        .grow(1.0)
        .min_w(0.0);
    let mut bar = row()
        .key("bookmarks-search-bar")
        .w_full()
        .min_h(32.0)
        // The field adds its own space before the text.
        .px(9.0)
        .items_center()
        .radius(kit.radius.md)
        .fill(tok.card_bg)
        .border(
            tok.border_width,
            if field.edit.focused {
                tok.accent
            } else {
                tok.ink_border
            },
        )
        .box_shadow(tok.shadow_entry)
        .child(boxxy_gpa::icon_el(
            "boxxy-edit-find-symbolic",
            13.5,
            tok.card_fg.alpha(0.68),
        ))
        .child(input);
    if !field.edit.text.is_empty() {
        bar = bar.child(
            el().key("bookmarks-search-clear")
                .role("button")
                .label("Clear search")
                .focusable(true)
                .press_on_return()
                .size(20.0, 20.0)
                .center()
                .radius(10.0)
                .hover_fill(tok.window_bg)
                .on_press(clear)
                .child(boxxy_gpa::icon_el(
                    "boxxy-entry-clear-symbolic",
                    11.5,
                    tok.card_fg.alpha(0.75),
                )),
        );
    }
    bar
}

fn row_key(id: Uuid) -> String {
    format!("bm-row-{id}")
}

fn menu_button_key(id: Uuid) -> String {
    format!("bm-menu-{id}")
}

/// Where a row can be dragged: its place in the list, and how wide the list is.
#[derive(Clone, Copy)]
struct DragSpace {
    place: usize,
    width: f32,
}

impl DragSpace {
    /// The place under the pointer, or `None` when it is not over the list. The handle stays put
    /// during a drag, so its own coordinates also follow the list while it scrolls.
    fn target(self, drag: &Drag, count: usize) -> Option<usize> {
        let steps = ((drag.y - drag.h / 2.0) / (ROW_HEIGHT + ROW_GAP)).round();
        let place = self.place as f32 + steps;
        let beside = drag.x < -DRAG_MARGIN || drag.x > self.width;
        // One row past either end still means that end.
        let past = place < -1.0 || place > count as f32;
        (!beside && !past).then(|| place.clamp(0.0, count as f32 - 1.0) as usize)
    }
}

fn drag_handle<S: 'static>(
    state: &BookmarksSidebarState,
    id: Uuid,
    space: Option<DragSpace>,
    color: Color,
    lit: Color,
    on_action: impl Fn(&mut S, BookmarksSidebarAction, &mut Tx) + 'static,
) -> El {
    let handle = el()
        .key(format!("bm-drag-{id}"))
        .w(24.0)
        .h_full()
        .center()
        .a11y_hidden()
        .child(boxxy_gpa::icon_el("boxxy-drag-handle-symbolic", 14.0, color).group_color(lit));
    let Some(space) = space else {
        return handle.opacity(0.35);
    };
    let entries = state.entries.clone();
    let dragging = state.drag.is_some_and(|d| d.id == id);
    handle
        .cursor(if dragging {
            Cursor::Grabbing
        } else {
            Cursor::Grab
        })
        .on_drag(move |s: &mut S, d: &mut Drag, tx: &mut Tx| match d.phase {
            Phase::Down => {}
            Phase::Move => {
                let to = space.target(d, entries.len());
                on_action(s, BookmarksSidebarAction::Drag(BookmarkDrag { id, to }), tx);
                if let Some(to) = to {
                    // The next row in the direction of the drag, so that the list scrolls on.
                    let next = if to < space.place {
                        to.saturating_sub(1)
                    } else {
                        (to + 1).min(entries.len() - 1)
                    };
                    tx.scroll_into_view_in(SCROLL_KEY, row_key(entries[next].bookmark.id));
                    tx.drag_repeat_after(DRAG_SCROLL);
                }
            }
            Phase::Up if d.cancelled() => on_action(s, BookmarksSidebarAction::CancelDrag, tx),
            Phase::Up => on_action(s, BookmarksSidebarAction::Drop, tx),
        })
}

fn bookmark_row<S: 'static>(
    state: &BookmarksSidebarState,
    entry: &BookmarkEntry,
    space: Option<DragSpace>,
    tok: &BoxxyTokens,
    on_action: impl Fn(&mut S, BookmarksSidebarAction, &mut Tx) + Clone + 'static,
) -> El {
    let id = entry.bookmark.id;
    let menu_open = state.menu.as_ref().is_some_and(|m| m.id == id);
    let dragged = state.drag.is_some_and(|d| d.id == id);
    // The open menu keeps its row highlighted.
    let lit = menu_open || dragged;
    let on_row = |c: Color| if lit { tok.accent_fg } else { c };
    let missing = entry.script.is_none();

    let icon = if missing {
        boxxy_gpa::icon_el(
            "boxxy-dialog-warning-symbolic",
            16.0,
            on_row(tok.warning_text),
        )
    } else {
        boxxy_gpa::icon_el(entry.language.icon_name(), 16.0, on_row(tok.sidebar_fg))
    };
    let mut body = row()
        .key(format!("bm-run-{id}"))
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .gap(8.0)
        .items_center()
        .role("button")
        .label(format!("Run {}", entry.bookmark.name))
        .child(icon.group_color(tok.accent_fg))
        .child(
            text(entry.bookmark.name.clone())
                .grow(1.0)
                .min_w(0.0)
                .shrink()
                .truncate()
                .font(type_scale::BODY)
                .color(on_row(tok.sidebar_fg))
                .group_color(tok.accent_fg),
        );
    if entry.placeholder_count > 0 {
        let count = entry.placeholder_count;
        body = body.child(
            el().key(format!("bm-badge-{id}"))
                .px(5.0)
                .py(1.0)
                .radius(4.0)
                .fill(tok.card_bg)
                .border(1.5, tok.ink_border)
                .help(format!(
                    "{count} template variable{}",
                    if count == 1 { "" } else { "s" }
                ))
                .child(
                    text(format!("{{{count}}}"))
                        .font(type_scale::CAPTION.mono())
                        .color(tok.highlight_readable),
                ),
        );
    }
    body = if missing {
        body.disabled(true).help("The script file is missing")
    } else {
        let on_run = on_action.clone();
        body.focusable(true)
            .press_on_return()
            .on_press(move |s: &mut S, tx: &mut Tx| {
                on_run(s, BookmarksSidebarAction::Run(id), tx);
            })
    };

    let on_menu = on_action.clone();
    let mut dots = el()
        .key(menu_button_key(id))
        .role("button")
        .label("Bookmark Options")
        .help("Bookmark Options")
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
            on_menu(s, BookmarksSidebarAction::OpenMenu(id), tx);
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

    let shown = |rest| if lit { 1.0 } else { rest };
    let mut item = row()
        .key(row_key(id))
        .w_full()
        .h(ROW_HEIGHT)
        .pr(6.0)
        .gap(4.0)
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
        .child(drag_handle(
            state,
            id,
            space,
            on_row(tok.sidebar_fg.alpha(0.55)),
            tok.accent_fg,
            on_action,
        ))
        .child(body)
        .child(el().group_opacity(shown(0.0), 1.0).child(dots));
    if let Some(space) = space
        && let Some(drag) = state.drag
        && drag.to == Some(space.place)
        && !dragged
    {
        let from = state.entries.iter().position(|e| e.bookmark.id == drag.id);
        let below = from.is_some_and(|from| from < space.place);
        item = item.child(
            el().key("bm-drop-line")
                .absolute(0.0, if below { ROW_HEIGHT - 1.0 } else { -2.0 })
                .w_full()
                .h(3.0)
                .radius(1.5)
                .fill(tok.accent),
        );
    }
    item
}

/// The open bookmark menu. Belongs at the window's root, so the sidebar does not clip it.
#[must_use]
pub fn bookmark_menu_view<S: 'static>(
    state: &BookmarksSidebarState,
    rename: Option<&EditField<'_, S>>,
    kit: &Kit,
    on_action: impl Fn(&mut S, BookmarksSidebarAction, &mut Tx) + Clone + 'static,
) -> Option<El> {
    let menu = state.menu.as_ref()?;
    let entry = state.entry(menu.id)?;
    let id = menu.id;
    let tok = boxxy_tokens(kit);
    let press = |action: BookmarksSidebarAction| {
        let on_action = on_action.clone();
        move |s: &mut S, tx: &mut Tx| on_action(s, action.clone(), tx)
    };
    let item = |key: &str, icon, label, color, action, enabled: bool| {
        let item = menu_item(key, MenuLead::Icon(icon), label, color, &tok);
        if enabled {
            item.on_press(press(action))
        } else {
            item.disabled(true).opacity(0.45)
        }
    };
    let has_script = entry.script.is_some();

    let mut list = item_menu("bm-menu", "Bookmark Options", kit)
        .child(item(
            "bm-menu-new-tab",
            "boxxy-tab-new-symbolic",
            "Run in New Tab",
            tok.popover_fg,
            BookmarksSidebarAction::RunInNewTab(id),
            has_script,
        ))
        .child(item(
            "bm-menu-edit",
            "boxxy-document-edit-symbolic",
            "Edit",
            tok.popover_fg,
            BookmarksSidebarAction::Edit(id),
            true,
        ));
    if let Some(field) = rename {
        list = list.child(rename_item(
            RENAME,
            &entry.bookmark.name,
            menu.renaming,
            field,
            &tok,
            press(BookmarksSidebarAction::ToggleRename),
        ));
        if menu.renaming {
            let on_save = on_action.clone();
            let current = entry.bookmark.name.clone();
            list = list.child(rename_row(RENAME, field, kit, move |s, name, tx| {
                let action = if name.is_empty() || name == current {
                    BookmarksSidebarAction::CloseMenu
                } else {
                    BookmarksSidebarAction::Rename { id, name }
                };
                on_save(s, action, tx);
            }));
        }
    }
    let list = list
        .child(item(
            "bm-menu-copy",
            "boxxy-edit-copy-symbolic",
            "Copy Script",
            tok.popover_fg,
            BookmarksSidebarAction::Copy(id),
            has_script,
        ))
        .child(item(
            "bm-menu-delete",
            "boxxy-user-trash-symbolic",
            "Delete",
            tok.destructive_text,
            BookmarksSidebarAction::AskDelete(id),
            true,
        ));
    Some(
        list.anchored_fit(menu_button_key(id), Side::Bottom, Align::Center, 4.0)
            .modal_tx(true, press(BookmarksSidebarAction::CloseMenu)),
    )
}

/// The question before a bookmark is deleted, over the whole window.
#[must_use]
pub fn bookmark_delete_view<S: 'static>(
    state: &BookmarksSidebarState,
    kit: &Kit,
    on_action: impl Fn(&mut S, BookmarksSidebarAction, &mut Tx) + Clone + 'static,
) -> Option<El> {
    let id = state.deleting?;
    let entry = state.entry(id)?;
    let tok = boxxy_tokens(kit);
    let press = |action: BookmarksSidebarAction| {
        let on_action = on_action.clone();
        move |s: &mut S, tx: &mut Tx| on_action(s, action.clone(), tx)
    };
    let card = col()
        .key("bm-delete-card")
        .role("dialog")
        .label("Delete Bookmark?")
        .modal_tx(true, press(BookmarksSidebarAction::CancelDelete))
        .w(420.0)
        .px(18.0)
        .py(16.0)
        .gap(12.0)
        .radius(12.0)
        .fill(tok.popover_bg)
        .border(tok.border_width, tok.ink_border)
        .box_shadow(tok.shadow_popover)
        .child(
            text("Delete Bookmark?")
                .font(type_scale::TITLE_2)
                .color(tok.popover_fg),
        )
        .child(
            text(format!(
                "“{}” and its script file will be deleted. This cannot be undone.",
                entry.bookmark.name
            ))
            .shrink()
            .wrap()
            .font(type_scale::BODY)
            .color(tok.popover_fg.alpha(0.85)),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .justify_end()
                .items_center()
                .child(
                    TactileButton::new("bm-delete-cancel", "Cancel")
                        .build(kit)
                        .on_press(press(BookmarksSidebarAction::CancelDelete)),
                )
                .child(
                    TactileButton::new("bm-delete-confirm", "Delete")
                        .tone(TactileTone::Destructive)
                        .build(kit)
                        .on_press(press(BookmarksSidebarAction::Delete(id))),
                ),
        );
    Some(
        el().key("bm-delete-backdrop")
            .absolute(0.0, 0.0)
            .w_full()
            .h_full()
            .dialog_layer(&tok)
            .items_center()
            .justify_center()
            .child(card),
    )
}
