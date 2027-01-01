//! Window sidebar mode switcher (`Claw` | `Bookmarks` | `Colors`) and virtualized 889-palette
//! live terminal ANSI color browser (`El::virtual_rows`).

#![forbid(unsafe_code)]

use std::borrow::Cow;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;

use boxxy_core_widgets::{EditField, HEADER_ICON_HEIGHT, HEADER_ICON_WIDTH, TactileButton};
use boxxy_themes::{
    BoxxyChrome, BoxxyTokens, ParsedPaletteStatic, SIDEBAR_PADDING, boxxy_tokens, filter_palettes,
    list_palettes, parse_rune_color, type_scale,
};
use rune::{
    Anim, El, GrowthSpec, Key, KeyEvent, ScrollSpec, Spring, Transition, Tx, col, el, row, text,
};
use rune_kit::Kit;

const PALETTE_ROW_HEIGHT: f32 = 36.0;
const PALETTE_ROW_GAP: f32 = 10.0;
/// How many palettes Page Up and Page Down pass.
const PALETTE_PAGE: usize = 10;

/// The Colors page, whose focus takes the keyboard from the terminal.
pub const COLORS_PANE_KEY: &str = "sidebar-colors-pane";

/// What the Colors page does to the terminal's palette.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PaletteAction {
    Select(String),
    /// Shows it without saving, as holding an arrow key passes many.
    Preview(String),
    /// Saves the one that was previewed last.
    Save,
}

/// Top-level mode tab in the main window sidebar (`Claw` | `Bookmarks` | `Colors`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SidebarTab {
    #[default]
    Claw,
    Bookmarks,
    Colors,
}

impl SidebarTab {
    pub const ALL: [Self; 3] = [Self::Claw, Self::Bookmarks, Self::Colors];

    #[must_use]
    pub const fn id(self) -> &'static str {
        match self {
            Self::Claw => "claw",
            Self::Bookmarks => "bookmarks",
            Self::Colors => "colors",
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Claw => "Claw",
            Self::Bookmarks => "Bookmarks",
            Self::Colors => "Colors",
        }
    }

    #[must_use]
    pub const fn icon(self) -> &'static str {
        match self {
            Self::Claw => "boxxy-boxxyclaw-symbolic",
            Self::Bookmarks => "boxxy-bookmark-filled-symbolic",
            Self::Colors => "boxxy-appearance-symbolic",
        }
    }
}

/// Pure-Rust state for the window sidebar's `Colors` tab (889 compiled ANSI palettes).
#[derive(Clone, Debug)]
pub struct ColorsSidebarState {
    pub query: String,
    pub active_palette: String,
    filtered: Arc<[ParsedPaletteStatic]>,
    revision: u64,
}

impl Default for ColorsSidebarState {
    fn default() -> Self {
        Self::new("Catppuccin Mocha")
    }
}

impl ColorsSidebarState {
    #[must_use]
    pub fn new(active_palette: impl Into<String>) -> Self {
        let all: Arc<[ParsedPaletteStatic]> = Arc::from(list_palettes());
        Self {
            query: String::new(),
            active_palette: active_palette.into(),
            filtered: all,
            revision: 1,
        }
    }

    /// Updates the filter query and refreshes the cached static slice only when `query` changed.
    pub fn set_query(&mut self, query: impl Into<String>) {
        let next = query.into();
        if self.query != next {
            self.filtered = Arc::from(filter_palettes(&next));
            self.query = next;
            self.revision = self.revision.wrapping_add(1);
        }
    }

    #[must_use]
    pub fn filtered_palettes(&self) -> &[ParsedPaletteStatic] {
        &self.filtered
    }

    #[must_use]
    pub fn filtered_arc(&self) -> Arc<[ParsedPaletteStatic]> {
        Arc::clone(&self.filtered)
    }

    /// The palette that `key` moves to from the active one, or from outside the list when the
    /// search hides it.
    fn neighbor(&self, key: &Key) -> Option<ParsedPaletteStatic> {
        let last = self.filtered.len().checked_sub(1)?;
        let current = self.filtered.iter().position(|p| self.is_active(p));
        let to = match key {
            Key::Home => 0,
            Key::End => last,
            Key::Down => current.map_or(0, |i| i + 1),
            Key::PageDown => current.map_or(0, |i| i + PALETTE_PAGE),
            Key::Up => current.map_or(last, |i| i.saturating_sub(1)),
            Key::PageUp => current.map_or(last, |i| i.saturating_sub(PALETTE_PAGE)),
            _ => return None,
        };
        self.filtered.get(to.min(last)).copied()
    }

    fn is_active(&self, palette: &ParsedPaletteStatic) -> bool {
        is_named(palette, &self.active_palette)
    }

    #[must_use]
    pub fn version_stamp(&self, is_dark: bool) -> u64 {
        let mut h = DefaultHasher::new();
        self.revision.hash(&mut h);
        is_dark.hash(&mut h);
        self.active_palette.hash(&mut h);
        h.finish()
    }
}

fn is_named(palette: &ParsedPaletteStatic, name: &str) -> bool {
    name.eq_ignore_ascii_case(palette.name) || name.eq_ignore_ascii_case(palette.id)
}

/// The keys of the whole Colors page: moving through the palettes, typing a search, and Escape or
/// Enter to go back to the terminal.
fn palette_keys<S: 'static>(
    key_prefix: &str,
    state: &ColorsSidebarState,
    on_filter: impl Fn(&mut S, String) + 'static,
    on_palette: impl Fn(&mut S, PaletteAction) + 'static,
) -> impl Fn(&mut S, &KeyEvent, &mut Tx) -> bool + 'static {
    let state = state.clone();
    let list = format!("{key_prefix}-colors-scroll");
    let clear = format!("{key_prefix}-colors-search-clear");
    move |s: &mut S, ev: &KeyEvent, tx: &mut Tx| {
        if ev.mods.ctrl || ev.mods.alt || ev.mods.logo {
            return false;
        }
        match &ev.key {
            Key::Up | Key::Down | Key::PageUp | Key::PageDown | Key::Home | Key::End => {
                if let Some(palette) = state.neighbor(&ev.key) {
                    tx.scroll_into_view_in(list.as_str(), palette_row_key(palette.id));
                    if !state.is_active(&palette) {
                        on_palette(s, PaletteAction::Preview(palette.name.to_string()));
                    }
                }
            }
            Key::Text(ch) if !ch.is_empty() => {
                on_filter(s, format!("{}{ch}", state.query));
            }
            Key::Backspace => {
                let mut next = state.query.clone();
                next.pop();
                on_filter(s, next);
            }
            Key::Escape if !state.query.is_empty() => on_filter(s, String::new()),
            Key::Escape => tx.blur(),
            Key::Enter if !tx.focus_within(&clear) => tx.blur(),
            _ => return false,
        }
        true
    }
}

fn palette_row_key(id: &str) -> String {
    format!(
        "sidebar-palette-{}",
        id.to_ascii_lowercase().replace(' ', "-")
    )
}

fn render_palette_preview_row<S: 'static>(
    pal: &ParsedPaletteStatic,
    is_active: bool,
    tok: &BoxxyTokens,
    on_palette: impl Fn(&mut S, PaletteAction) + 'static,
) -> El {
    let variant = if tok.is_dark { pal.dark } else { pal.light };
    let bg = parse_rune_color(variant.background, tok.card_bg);
    let fg = parse_rune_color(variant.foreground, tok.card_fg);
    let border_col = if is_active {
        tok.accent
    } else {
        tok.ink_border
    };

    let mut swatches = row().items_center().gap(5.0).a11y_hidden();
    for color in &variant.colors[1..=6] {
        let c = parse_rune_color(color, tok.accent);
        swatches = swatches.child(
            el().size(11.0, 11.0)
                .radius(3.0)
                .fill(c)
                .border(1.0, tok.ink_border.alpha(0.65)),
        );
    }

    let mut title_row = row().grow(1.0).min_w(0.0).items_center().gap(6.0);
    if is_active {
        title_row = title_row.child(
            el().size(15.0, 15.0)
                .radius(7.5)
                .fill(tok.accent)
                .border(1.2, tok.ink_border)
                .center()
                .a11y_hidden()
                .child(boxxy_gpa::icon_el(
                    "boxxy-object-select-symbolic",
                    10.0,
                    tok.accent_fg,
                )),
        );
    }
    title_row = title_row.child(
        text(pal.name)
            .shrink()
            .truncate()
            .font(type_scale::HEADING)
            .color(fg),
    );

    let chosen_name = pal.name.to_string();
    row()
        .key(palette_row_key(pal.id))
        .role("option")
        .label(pal.name)
        // The list has the keyboard, so that it keeps it while rows scroll away.
        .focusable(false)
        .w_full()
        .h(PALETTE_ROW_HEIGHT)
        .px(10.0)
        .gap(8.0)
        .items_center()
        .justify_between()
        .radius(7.0)
        .fill(bg)
        .border(tok.border_width, border_col)
        .box_shadow(tok.shadow_control)
        .motion(Spring::NONE)
        .hover_motion(Anim::INSTANT, Anim::INSTANT)
        .press_offset(tok.press_shift, tok.press_shift)
        .on_press(move |s: &mut S| on_palette(s, PaletteAction::Select(chosen_name.clone())))
        .child(title_row)
        .child(swatches)
}

/// Rune's own layout spring, which moves the content aside, so the sidebar's edge stays on it.
pub const SIDEBAR_SLIDE: Spring = Spring::new(0.3, 0.0);
/// Height of the sidebar's header, which is above its page.
const SIDEBAR_HEADER_HEIGHT: f32 = 48.0;
/// Width of the icons that choose the sidebar's page, with the space around them.
pub const SIDEBAR_HEADER_ICONS_WIDTH: f32 = 3.0 * HEADER_ICON_WIDTH + 2.0 * 6.0 + 12.0 + 6.0;

/// The header of a sidebar that is `width` wide: the name and the icons of its pages, right of
/// `start`. While the sidebar slides, the icons keep to its edge and the name stays in place until
/// the edge has passed it. Rune plays no motion of what is inside a leaving element, so the parts
/// around the name are there while the sidebar is closed, too.
#[must_use]
pub fn window_sidebar_header_view<S: 'static>(
    key_prefix: &str,
    start: f32,
    width: f32,
    open: bool,
    active_tab: SidebarTab,
    kit: &Kit,
    on_switch_tab: impl Fn(&mut S, SidebarTab) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let travel = width + tok.chrome_border;
    let closed_by = if open { 0.0 } else { travel };

    let title_w = (width - start - SIDEBAR_HEADER_ICONS_WIDTH).max(0.0);
    let name = open.then(|| {
        text(active_tab.label())
            .shrink()
            .truncate()
            .font(type_scale::TITLE_4)
            .color(tok.sidebar_fg)
            .transition(Transition::opacity())
            .transition_motion(SIDEBAR_SLIDE, SIDEBAR_SLIDE)
    });
    let title = row()
        .key(format!("{key_prefix}-title"))
        .absolute(closed_by, 0.0)
        .size(title_w, HEADER_ICON_HEIGHT)
        .pl(10.0)
        .items_center()
        .children(name);

    let icons = open.then(|| {
        let mut icons = row()
            .key(format!("{key_prefix}-switcher"))
            .absolute(width - start - SIDEBAR_HEADER_ICONS_WIDTH + 6.0, 6.0)
            .gap(6.0)
            .items_center()
            .transition(Transition::offset(-travel, 0.0).fade_last(0.01))
            .transition_motion(SIDEBAR_SLIDE, SIDEBAR_SLIDE);
        for tab in SidebarTab::ALL {
            let on_tab = on_switch_tab.clone();
            let key = format!("{key_prefix}-tab-{}", tab.id());
            icons = icons.child(
                TactileButton::header_icon(key, tab.icon(), tab.label())
                    .in_header(tok.sidebar_fg)
                    .selected(tab == active_tab)
                    .build(kit)
                    .help(tab.label())
                    .on_press(move |s: &mut S| on_tab(s, tab)),
            );
        }
        icons
    });

    el().key(format!("{key_prefix}-header"))
        .absolute(start, 0.0)
        .size((width - start).max(0.0), SIDEBAR_HEADER_HEIGHT)
        .clip_rounded(0.0)
        .child(
            el().absolute(-closed_by, 6.0)
                .size(title_w, HEADER_ICON_HEIGHT)
                .clip_rounded(0.0)
                .child(title),
        )
        .children(icons)
}

/// Renders the active page of the shared window sidebar, below the room for its header.
#[must_use]
#[allow(clippy::too_many_arguments, clippy::too_many_lines)]
pub fn window_sidebar_body_view<S: 'static>(
    key_prefix: &str,
    active_tab: SidebarTab,
    claw_state: &boxxy_claw_ui::ClawSidebarState,
    history_search: Option<&EditField<'_, S>>,
    colors_state: &ColorsSidebarState,
    bookmarks: impl FnOnce() -> El,
    kit: &Kit,
    on_claw_action: impl Fn(&mut S, boxxy_claw_ui::SidebarAction, &mut Tx) + Clone + 'static,
    on_filter_change: impl Fn(&mut S, String) + Clone + 'static,
    on_palette: impl Fn(&mut S, PaletteAction) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);

    let body = match active_tab {
        SidebarTab::Colors => {
            let items = colors_state.filtered_arc();
            let count = items.len();
            let on_clear_filter = on_filter_change.clone();
            let on_key = palette_keys(
                key_prefix,
                colors_state,
                on_filter_change,
                on_palette.clone(),
            );
            let on_save = on_palette.clone();

            let display_query = if colors_state.query.is_empty() {
                format!("Search {count} palettes…")
            } else {
                colors_state.query.clone()
            };
            let query_color = if colors_state.query.is_empty() {
                tok.card_fg.alpha(0.50)
            } else {
                tok.card_fg
            };

            let mut search_bar = row()
                .key(format!("{key_prefix}-colors-search"))
                .role("searchbox")
                .label("Filter terminal palettes")
                .focusable(true)
                .focus_on_press()
                .w_full()
                .min_h(32.0)
                .px(10.0)
                .py(4.0)
                .gap(6.0)
                .items_center()
                .radius(kit.radius.md)
                .fill(tok.field(tok.card_bg, tok.sidebar_bg))
                .border(tok.border_width, tok.outline(tok.ink_border))
                .box_shadow(tok.shadow_entry)
                .focus_ring(2.0, -2.0, tok.accent)
                .child(boxxy_gpa::icon_el(
                    "boxxy-edit-find-symbolic",
                    13.5,
                    tok.card_fg.alpha(0.68),
                ))
                .child(
                    text(display_query)
                        .grow(1.0)
                        .min_w(0.0)
                        .shrink()
                        .truncate()
                        .font(type_scale::BODY)
                        .color(query_color),
                )
                .child(
                    el().px(5.0)
                        .py(1.0)
                        .radius(4.0)
                        .fill(tok.window_bg)
                        .border(1.0, tok.outline(tok.ink_border))
                        .child(
                            text(format!("{count}"))
                                .font(type_scale::CAPTION_HEADING.mono())
                                .color(tok.card_fg.alpha(0.75)),
                        ),
                );

            if !colors_state.query.is_empty() {
                search_bar = search_bar.child(
                    el().key(format!("{key_prefix}-colors-search-clear"))
                        .role("button")
                        .label("Clear palette search")
                        .focusable(true)
                        .preserve_focus_on_press(true)
                        .size(20.0, 20.0)
                        .hit_slop(4.0)
                        .center()
                        .radius(10.0)
                        .hover_fill(tok.window_bg)
                        .on_press(move |s: &mut S| on_clear_filter(s, String::new()))
                        .child(boxxy_gpa::icon_el(
                            "boxxy-entry-clear-symbolic",
                            11.5,
                            tok.card_fg.alpha(0.75),
                        )),
                );
            }

            let list_el = if count == 0 {
                el().w_full()
                    .px(12.0)
                    .py(14.0)
                    .radius(8.0)
                    .fill(tok.panel(tok.card_bg, tok.sidebar_bg))
                    .border(tok.border_width, tok.panel_border)
                    .child(
                        text("No terminal palettes match your search.")
                            .shrink()
                            .wrap()
                            .font(type_scale::BODY)
                            .color(tok.card_fg.alpha(0.72)),
                    )
            } else {
                let items_for_keys = Arc::clone(&items);
                let items_for_rows = items;
                let active_pal = colors_state.active_palette.clone();
                let kit_rows = kit.clone();
                let version = colors_state.version_stamp(tok.is_dark);

                col()
                    .key(format!("{key_prefix}-colors-scroll"))
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .role("listbox")
                    .label("Terminal palettes")
                    .focusable(true)
                    .focus_on_press()
                    .no_focus_ring()
                    .scroll(ScrollSpec {
                        stick_bottom: false,
                    })
                    .child(
                        col()
                            .key(format!("{key_prefix}-colors-virtual-list"))
                            .w_full()
                            .pr(8.0)
                            .py(2.0)
                            .gap(PALETTE_ROW_GAP)
                            .growth(GrowthSpec::default())
                            .virtual_rows_version(version)
                            .virtual_rows::<S>(
                                count,
                                PALETTE_ROW_HEIGHT + PALETTE_ROW_GAP,
                                move |_s: &S, idx: usize| {
                                    if let Some(p) = items_for_keys.get(idx) {
                                        Cow::Owned(palette_row_key(p.id))
                                    } else {
                                        Cow::Owned(format!("sidebar-palette-{idx}"))
                                    }
                                },
                                move |_s: &S, idx: usize| {
                                    let tok_row = boxxy_tokens(&kit_rows);
                                    if let Some(pal) = items_for_rows.get(idx) {
                                        let is_active = is_named(pal, &active_pal);
                                        render_palette_preview_row(
                                            pal,
                                            is_active,
                                            &tok_row,
                                            on_palette.clone(),
                                        )
                                    } else {
                                        el().h(PALETTE_ROW_HEIGHT)
                                    }
                                },
                            ),
                    )
                    .boxxy_scroll_bar(&tok)
            };

            col()
                .key(format!("{key_prefix}-colors-pane"))
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .gap(8.0)
                .on_key(on_key)
                .on_key_up(move |s: &mut S, ev: &KeyEvent, _tx: &mut Tx| {
                    if matches!(
                        ev.key,
                        Key::Up | Key::Down | Key::PageUp | Key::PageDown | Key::Home | Key::End
                    ) {
                        on_save(s, PaletteAction::Save);
                    }
                    false
                })
                .child(search_bar)
                .child(list_el)
        }
        SidebarTab::Claw => el()
            .key(format!("{key_prefix}-claw-pane"))
            .w_full()
            .grow(1.0)
            .min_h(0.0)
            .child(boxxy_claw_ui::claw_sidebar_view(
                claw_state,
                history_search,
                chrono::Utc::now(),
                kit,
                on_claw_action,
            )),
        SidebarTab::Bookmarks => bookmarks(),
    };

    col()
        .w_full()
        .h_full()
        .min_h(0.0)
        .px(SIDEBAR_PADDING)
        .pt(SIDEBAR_HEADER_HEIGHT)
        .pb(12.0)
        .child(body)
}
