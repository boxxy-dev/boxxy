//! `BoxxyTabOverview`: a grid of all tabs with live previews. The active tab shrinks from the
//! window into its card and grows back out of the card that is picked (see [`tab_flight`]).

#![forbid(unsafe_code)]

use boxxy_core_widgets::{EditField, PillCtaButton, TactileButton, TactileTone};
use boxxy_terminal::Direction;
use boxxy_themes::{BoxxyChrome, BoxxyTokens, boxxy_tokens, parse_rune_color, type_scale};
use rune::{Color, Curve, Easing, El, Key, ScrollSpec, Transition, Tx, col, el, row, text};
use rune_kit::{Kit, TextInput};

use crate::application_detector::TabIndicatorKind;
use crate::detached_sessions::{BackgroundShellsDialogState, background_shells_pill};
use crate::shell::{HEADERBAR_HEIGHT, WindowTab};
use crate::tab_bar::TabMeta;
use crate::tab_title::ResolvedTabTitle;

/// The scrolling grid, for bringing a card into view.
pub const OVERVIEW_SCROLL_KEY: &str = "ov-grid-scroll";

/// Key of a tab's card.
#[must_use]
pub fn overview_card_key(tab_id: &str) -> String {
    format!("ov-card-{tab_id}")
}

/// How a tab moves into its card and back. These end at a set time: a spring creeps over its last
/// pixels, and the text of the terminal flickers for as long as it does.
const TO_CARD: Curve = Curve::tween(0.22, Easing::EASE_OUT);
const TO_WINDOW: Curve = Curve::tween(0.18, Easing::EASE_OUT);
const CARD_GAP: f32 = 14.0;
/// A window that is taller than wide gets narrower cards, so that none is much higher than this.
const PREVIEW_MAX_HEIGHT: f32 = 260.0;

/// Actions emitted by [`tab_overview_view`].
#[derive(Clone, Debug, PartialEq)]
pub enum TabOverviewAction {
    SelectTab(usize),
    /// Picks the card that the arrow keys selected.
    SelectCurrent,
    /// An arrow key, in an overview of this width.
    Move(Direction, f32),
    CloseTab(String),
    /// A right-click on a tab's card.
    OpenTabMenu(String),
    NewTab,
    ToggleSearch,
    SetSearchQuery(String),
    LaunchBookmark(String),
    OpenBackgroundShells,
    Dismiss,
}

/// Stateful controller for [`tab_overview_view`].
#[derive(Clone, Debug, Default)]
pub struct TabOverviewState {
    pub open: bool,
    pub search_open: bool,
    pub search_query: String,
    /// The selected card, among those that match the search.
    pub selected_index: usize,
    pub pinned_bookmarks: Vec<String>,
    /// The search has just opened, and its field takes the keyboard.
    pub focus_search: bool,
}

impl TabOverviewState {
    pub fn open_at(&mut self, active_idx: usize) {
        self.open = true;
        self.selected_index = active_idx;
    }

    pub fn open_search(&mut self) {
        self.search_open = true;
        self.focus_search = true;
    }

    pub fn close_search(&mut self) {
        self.search_open = false;
        self.focus_search = false;
        self.search_query.clear();
    }

    pub fn dismiss(&mut self) {
        self.open = false;
        self.close_search();
    }

    /// Adaptive 1–4 column grid layout matching Ptyxis / Boxxy Tab Overview breakpoints.
    #[must_use]
    pub fn grid_columns(width: f32, item_count: usize) -> usize {
        if item_count <= 1 {
            return 1;
        }
        let max_cols = if width >= 1180.0 {
            4
        } else if width >= 820.0 {
            3
        } else if width >= 520.0 {
            2
        } else {
            1
        };
        max_cols.min(item_count)
    }

    /// 2D arrow-key grid navigation across filtered overview cards.
    pub fn navigate_2d(&mut self, dir: Direction, total: usize, cols: usize) {
        if total == 0 || cols == 0 {
            self.selected_index = 0;
            return;
        }
        let cur = self.selected_index.min(total - 1);
        self.selected_index = match dir {
            Direction::Left => cur.saturating_sub(1),
            Direction::Right => (cur + 1).min(total - 1),
            Direction::Up => cur.saturating_sub(cols),
            Direction::Down => (cur + cols).min(total - 1),
        };
    }
}

/// What a card tells about its tab, besides the title.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OverviewCard {
    pub folder: Option<String>,
    pub panes: usize,
    /// The characters that work in the tab.
    pub agents: Vec<String>,
    /// All that the search looks at, in lowercase.
    search: String,
}

impl OverviewCard {
    #[must_use]
    pub fn new(tab: &WindowTab, title: &ResolvedTabTitle, home: Option<&str>) -> Self {
        let folder = tab.cwd().map(|cwd| short_folder(cwd, home));
        let panes = tab.terminal.tree.pane_ids();
        let panes: Vec<_> = panes
            .iter()
            .filter_map(|id| tab.terminal.panes.get(id))
            .collect();
        let agents: Vec<String> = panes
            .iter()
            .filter(|pane| pane.is_claw_active)
            .filter_map(|pane| pane.passive_badge.character_name.clone())
            .collect();
        let mut words = vec![title.title.as_str(), title.tooltip.as_str()];
        words.extend(tab.cwd());
        words.extend(folder.as_deref());
        words.extend(tab.meta.custom_title.as_deref());
        words.extend(tab.meta.color.map(super::super::tab_menu::TabColor::name));
        words.extend(title.app_state.application_category.label());
        for pane in &panes {
            words.extend(pane.foreground_process.as_deref());
        }
        words.extend(agents.iter().map(String::as_str));
        Self {
            search: words.join(" ").to_lowercase(),
            panes: panes.len(),
            folder,
            agents,
        }
    }

    /// Whether every word of `query` is somewhere in what is known of the tab.
    #[must_use]
    pub fn matches(&self, query: &str) -> bool {
        let query = query.to_lowercase();
        query.split_whitespace().all(|w| self.search.contains(w))
    }

    /// `Niko +2`: one character by name, and how many more there are.
    fn agent_label(&self) -> Option<String> {
        let (first, more) = self.agents.split_first()?;
        Some(match more.len() {
            0 => first.clone(),
            n => format!("{first} +{n}"),
        })
    }

    /// The line below the preview: the folder, and who and how much is in the tab.
    fn footer(&self, tok: &BoxxyTokens) -> El {
        let dim = tok.card_fg.alpha(0.7);
        let panes = (self.panes > 1).then(|| format!("{} panes", self.panes));
        let folder = text(self.folder.clone().unwrap_or_default())
            .shrink()
            .truncate_middle()
            .font(type_scale::CAPTION)
            .color(dim);
        let line = row().w_full().h(24.0).px(8.0).gap(8.0).items_center();
        let labels = [(self.agent_label(), tok.card_fg), (panes, dim)];
        let labels = labels.into_iter().filter_map(|(label, color)| {
            let label = text(label?).font(type_scale::CAPTION_HEADING);
            Some(label.color(color))
        });
        line.child(row().grow(1.0).min_w(0.0).child(folder))
            .children(labels)
    }
}

fn short_folder(path: &str, home: Option<&str>) -> String {
    let home = home.map(|h| h.trim_end_matches('/'));
    match home
        .filter(|h| !h.is_empty())
        .and_then(|h| path.strip_prefix(h))
    {
        Some("") => "~".to_string(),
        Some(rest) if rest.starts_with('/') => format!("~{rest}"),
        _ => path.to_string(),
    }
}

/// The two ends of a tab's flight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabPlace {
    Window,
    Card,
}

impl TabPlace {
    const fn arrival(self) -> Curve {
        match self {
            Self::Window => TO_WINDOW,
            Self::Card => TO_CARD,
        }
    }
}

/// Lets `view` of a tab fly between the window and the tab's card: whichever of the two appears
/// starts where the other one was.
#[must_use]
pub fn tab_flight(view: El, tab_id: &str, place: TabPlace) -> El {
    view.matched(format!("tab-flight-{tab_id}"))
        .matched_motion(place.arrival())
}

/// Like [`tab_flight`], for what is above the tab: the header bar of the window and the title of
/// the card. Both keep the size of what is in them.
#[must_use]
pub fn header_flight(view: El, tab_id: &str, place: TabPlace) -> El {
    view.matched(format!("tab-flight-header-{tab_id}"))
        .matched_crop()
        .matched_motion(place.arrival())
}

/// Width of the cards in a grid that is `grid_w` wide, for a window whose panes are `aspect` times
/// as high as wide.
fn card_width(grid_w: f32, columns: usize, aspect: f32) -> f32 {
    let columns = columns.max(1) as f32;
    ((grid_w - CARD_GAP * (columns - 1.0)) / columns)
        .clamp(200.0, 320.0)
        .min(PREVIEW_MAX_HEIGHT / aspect)
        .max(140.0)
}

/// Renders the `BoxxyTabOverview` over the whole window. `preview` draws a tab at a width, and
/// `aspect` is the height of the panes by their width.
#[allow(clippy::too_many_arguments)]
pub fn tab_overview_view<S, F>(
    overview: &TabOverviewState,
    tabs: &[(TabMeta, ResolvedTabTitle)],
    cards: &[OverviewCard],
    active_tab_idx: usize,
    is_dev_mode: bool,
    bg_shells: &BackgroundShellsDialogState,
    width: f32,
    height: f32,
    aspect: f32,
    search: Option<&EditField<'_, S>>,
    kit: &Kit,
    mut preview: impl FnMut(usize, f32) -> El,
    on_action: F,
) -> Option<El>
where
    S: 'static,
    F: Fn(&mut S, TabOverviewAction) + Clone + 'static,
{
    if !overview.open {
        return None;
    }

    let tok = boxxy_tokens(kit);
    let w = width.max(360.0);
    let h = height.max(260.0);

    // Filter tabs via 0ms multi-token search.
    let filtered: Vec<(usize, &(TabMeta, ResolvedTabTitle), &OverviewCard)> = tabs
        .iter()
        .zip(cards)
        .enumerate()
        .filter(|(_, (_, card))| card.matches(&overview.search_query))
        .map(|(idx, (tab, card))| (idx, tab, card))
        .collect();

    // 1. Chromeless top strip: [🔍 search toggle]  "N Tabs"  [DEV · background shells · ×]
    let on_search = on_action.clone();
    let search_btn = TactileButton::header_icon(
        "ov-search-toggle",
        "boxxy-edit-find-symbolic",
        "Search Tabs",
    )
    .in_header(tok.window_fg)
    .selected(overview.search_open || !overview.search_query.is_empty())
    .build(kit)
    .keyboard_focus_only()
    .on_press(move |s: &mut S| on_search(s, TabOverviewAction::ToggleSearch));

    let count_label = if tabs.len() == 1 {
        "1 Tab".to_string()
    } else {
        format!("{} Tabs", tabs.len())
    };

    let mut top_right = row().key("ov-top-right").gap(6.0).items_center();
    if is_dev_mode {
        top_right = top_right.child(
            el().key("ov-dev-badge")
                .px(7.0)
                .py(3.0)
                .radius(6.0)
                .fill(tok.warning_bg)
                .border(tok.border_width, tok.ink_border)
                .child(
                    text("DEV")
                        .font(type_scale::em(0.78, 800.0))
                        .color(tok.warning_fg),
                ),
        );
    }
    if let Some(pill) = background_shells_pill("ov-bg-shells", bg_shells, kit) {
        let on_bg = on_action.clone();
        top_right = top_right.child(pill.keyboard_focus_only().on_press(move |s: &mut S| {
            on_bg(s, TabOverviewAction::OpenBackgroundShells);
        }));
    }
    let on_dismiss = on_action.clone();
    top_right = top_right.child(
        TactileButton::header_icon(
            "ov-close",
            "boxxy-window-close-symbolic",
            "Close Tabs Overview",
        )
        .in_header(tok.window_fg)
        .build(kit)
        .keyboard_focus_only()
        .on_press(move |s: &mut S| on_dismiss(s, TabOverviewAction::Dismiss)),
    );

    let top_strip = row()
        .key("ov-top-strip")
        .w_full()
        .h(HEADERBAR_HEIGHT)
        .px(8.0)
        .items_center()
        .justify_between()
        .window_drag()
        .child(search_btn)
        .child(
            text(count_label)
                .font(type_scale::em(0.98, 700.0))
                .color(tok.window_fg),
        )
        .child(top_right);

    let mut content_col = col()
        .key("ov-body")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(20.0)
        .py(10.0)
        .gap(14.0)
        .items_center();

    // 2. Collapsible search bar + pinned Bookmarks chips.
    if overview.search_open || !overview.search_query.is_empty() {
        let mut search_strip = col()
            .key("ov-search-strip")
            .w((w - 64.0).clamp(260.0, 560.0))
            .gap(8.0)
            .items_center()
            .child(
                row()
                    .key("ov-search-entry")
                    .w_full()
                    .h(34.0)
                    .px(10.0)
                    .gap(8.0)
                    .items_center()
                    .radius(8.0)
                    .fill(tok.field(tok.card_bg, tok.window_bg))
                    .border(
                        tok.border_width,
                        tok.field_border_or(tok.ink_border, search.is_some_and(|f| f.edit.focused)),
                    )
                    .box_shadow(tok.shadow_control)
                    .child(boxxy_gpa::gpa_el(
                        "boxxy-edit-find-symbolic",
                        None,
                        0.0,
                        14.0,
                        tok.card_fg,
                    ))
                    .child(search_input(overview, search, w, kit, &on_action)),
            );

        if !overview.pinned_bookmarks.is_empty() {
            let mut chips = row().key("ov-bookmark-chips").gap(6.0).items_center();
            for bm in &overview.pinned_bookmarks {
                let name = bm.clone();
                let cb = on_action.clone();
                chips = chips.child(
                    TactileButton::new(format!("ov-bm-{name}"), name.clone())
                        .tone(TactileTone::Secondary)
                        .build(kit)
                        .keyboard_focus_only()
                        .on_press(move |s: &mut S| {
                            cb(s, TabOverviewAction::LaunchBookmark(name.clone()));
                        }),
                );
            }
            search_strip = search_strip.child(chips);
        }

        content_col = content_col.child(search_strip);
    }

    // 3. Adaptive 1–4 column card grid with live previews.
    let cols = TabOverviewState::grid_columns(w, filtered.len());
    let grid_w = (w - 48.0).max(240.0);
    let card_w = card_width(grid_w, cols, aspect);

    if filtered.is_empty() {
        content_col = content_col.child(
            el().key("ov-empty")
                .py(48.0)
                .items_center()
                .justify_center()
                .child(
                    text("No matching tabs")
                        .font(type_scale::TITLE_2)
                        .color(tok.window_fg.alpha(0.6)),
                ),
        );
    } else {
        let mut grid_rows = col().key("ov-grid").gap(CARD_GAP).items_center();
        for (chunk_idx, chunk) in filtered.chunks(cols).enumerate() {
            let mut r = row().key(format!("ov-row-{chunk_idx}")).gap(CARD_GAP);
            for (flat_offset, &(orig_idx, (meta, resolved), info)) in chunk.iter().enumerate() {
                let grid_pos = chunk_idx * cols + flat_offset;
                let is_selected = grid_pos == overview.selected_index;
                let is_active = orig_idx == active_tab_idx;

                let border_col = if is_selected {
                    tok.accent
                } else {
                    tok.ink_border
                };

                let hdr_bg = if is_active { tok.accent } else { tok.card_bg };
                let mut card_header = row()
                    .key(format!("ov-card-hdr-{}", meta.id))
                    .w_full()
                    .px(8.0)
                    .py(6.0)
                    .gap(6.0)
                    .items_center()
                    .justify_between();

                let hdr_fg = if is_active {
                    tok.accent_fg
                } else {
                    tok.card_fg
                };

                let mut title_row = row().grow(1.0).min_w(0.0).gap(5.0).items_center();
                if let Some(color) = meta.color {
                    let dot_col = parse_rune_color(&color.hex(), tok.accent);
                    title_row = title_row.child(
                        el().size(14.0, 14.0)
                            .radius(7.0)
                            .fill(dot_col)
                            .border(1.0, tok.ink_border),
                    );
                }
                if meta.indicator != TabIndicatorKind::None
                    && let Some(ic) = meta.indicator.gpa_icon_name()
                {
                    title_row = title_row.child(boxxy_gpa::gpa_el(ic, None, 0.0, 12.0, hdr_fg));
                }
                if let Some(bell) = &meta.bell {
                    title_row = title_row.child(bell.view(12.0, hdr_fg));
                }
                if let Some(ic) = resolved.app_state.application_category.gpa_icon_name() {
                    title_row = title_row.child(boxxy_gpa::gpa_el(ic, None, 0.0, 12.0, hdr_fg));
                }
                title_row = title_row.child(
                    text(resolved.title.clone())
                        .shrink()
                        .truncate()
                        .font(type_scale::em(0.94, 600.0))
                        .color(hdr_fg),
                );

                let tid_close = meta.id.clone();
                let on_close_card = on_action.clone();
                let close_x = el()
                    .key(format!("ov-card-close-{}", meta.id))
                    .role("button")
                    .label(format!("Close {}", resolved.title))
                    .size(18.0, 18.0)
                    .hit_slop(3.0)
                    .radius(4.0)
                    .items_center()
                    .justify_center()
                    .fill(Color::TRANSPARENT)
                    .hover_fill(tok.destructive_bg)
                    .keyboard_focus_only()
                    .on_press(move |s: &mut S| {
                        on_close_card(s, TabOverviewAction::CloseTab(tid_close.clone()));
                    })
                    .child(text("×").font(type_scale::CAPTION_HEADING).color(hdr_fg));

                card_header = card_header.child(title_row).child(close_x);

                let on_select = on_action.clone();
                let (menu_id, on_menu) = (meta.id.clone(), on_action.clone());
                let inner_r = (10.0 - tok.border_width).max(0.0);
                let preview_w = card_w - tok.border_width * 2.0;
                let key = overview_card_key(&meta.id);
                let card = col()
                    .key(key)
                    .role("button")
                    .label(format!("Tab {}", resolved.title))
                    .w(card_w)
                    .radius(10.0)
                    .fill(tok.card_bg)
                    .border(tok.border_width, border_col)
                    .border_layout()
                    .box_shadow(tok.shadow_card)
                    .transition(Transition::scale(0.9))
                    .transition_motion(TO_CARD, TO_WINDOW)
                    .keyboard_focus_only()
                    .on_press(move |s: &mut S| {
                        on_select(s, TabOverviewAction::SelectTab(orig_idx));
                    })
                    .on_secondary_press(move |s: &mut S, _, _: &mut Tx| {
                        on_menu(s, TabOverviewAction::OpenTabMenu(menu_id.clone()));
                    })
                    .child(
                        col()
                            .w_full()
                            .clip_rounded(inner_r)
                            // It starts as wide as the window, and its row does not.
                            .child(header_flight(
                                el().w_full().fill(hdr_bg).child(card_header),
                                &meta.id,
                                TabPlace::Card,
                            ))
                            .child(el().w_full().h(tok.thin_border).fill(tok.ink_border))
                            .child(tab_flight(
                                preview(orig_idx, preview_w),
                                &meta.id,
                                TabPlace::Card,
                            ))
                            .child(el().w_full().h(tok.thin_border).fill(tok.ink_border))
                            .child(info.footer(&tok)),
                    );

                r = r.child(card);
            }
            grid_rows = grid_rows.child(r);
        }
        content_col = content_col.child(
            col()
                .key(OVERVIEW_SCROLL_KEY)
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .items_center()
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(grid_rows)
                .boxxy_scroll_bar(&tok),
        );
    }

    // 4. Floating bottom `+ New Tab` tactile CTA pill.
    let on_new = on_action.clone();
    let new_tab_pill = PillCtaButton::new("ov-new-tab-pill", "+ New Tab")
        .tone(TactileTone::Suggested)
        .build(kit)
        .keyboard_focus_only()
        .on_press(move |s: &mut S| on_new(s, TabOverviewAction::NewTab));

    let bottom_bar = el()
        .key("ov-bottom-cta")
        .w_full()
        .py(14.0)
        .items_center()
        .justify_center()
        .child(new_tab_pill);

    Some(
        col()
            .key("boxxy-tab-overview")
            .absolute(0.0, 0.0)
            .size(w, h)
            .min_h(0.0)
            .fill(tok.window_bg)
            .label("Tabs Overview")
            .transition(Transition::opacity())
            .transition_motion(TO_CARD, TO_WINDOW)
            .focusable(false)
            .keyboard_focus_only()
            .on_press(move |s: &mut S| on_action(s, TabOverviewAction::Dismiss))
            .child(top_strip)
            .child(content_col)
            .child(bottom_bar),
    )
}

/// The field for the search, or its text where there is no field (in demo scenes).
fn search_input<S, F>(
    overview: &TabOverviewState,
    field: Option<&EditField<'_, S>>,
    width: f32,
    kit: &Kit,
    on_action: &F,
) -> El
where
    S: 'static,
    F: Fn(&mut S, TabOverviewAction) + Clone + 'static,
{
    const HINT: &str = "Type to filter tabs…";
    let tok = boxxy_tokens(kit);
    let Some(field) = field else {
        let query = overview.search_query.as_str();
        let (label, alpha) = if query.is_empty() {
            (HINT, 0.55)
        } else {
            (query, 1.0)
        };
        return text(label)
            .shrink()
            .truncate()
            .font(type_scale::BODY)
            .color(tok.card_fg.alpha(alpha));
    };
    let (access, read, peek) = (
        field.access.clone(),
        field.access.clone(),
        field.access.clone(),
    );
    let (on_change, on_key) = (on_action.clone(), on_action.clone());
    TextInput::new(field.edit)
        .plain()
        .width(None)
        .height(24.0)
        .text_style(type_scale::BODY.lh(20.0))
        .placeholder(HINT)
        .label("Search tabs")
        .on_edit(move |s: &mut S| access(s))
        .on_change(move |s: &mut S, _| {
            let query = read(s).text.clone();
            on_change(s, TabOverviewAction::SetSearchQuery(query));
        })
        .on_key_preview(move |s: &mut S, ev, _| {
            if peek(s).is_composing() {
                return false;
            }
            let action = match ev.key {
                Key::Enter => TabOverviewAction::SelectCurrent,
                Key::Up => TabOverviewAction::Move(Direction::Up, width),
                Key::Down => TabOverviewAction::Move(Direction::Down, width),
                _ => return false,
            };
            on_key(s, action);
            true
        })
        .build(kit)
        .key("ov-search")
        .grow(1.0)
        .min_w(0.0)
}
