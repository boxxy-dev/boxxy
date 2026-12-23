//! Ptyxis-style `BoxxyTabOverview`: chromeless top strip, 0ms multi-token search +
//! pinned Bookmarks chips, adaptive 1–4 column `16:10` card grid with MRU-capped
//! thumbnail cache (`MAX_CACHED_TAB_THUMBNAILS = 6`), 2D keyboard navigation, and
//! floating bottom `+ New Tab` pill.

#![forbid(unsafe_code)]

use std::collections::VecDeque;

use boxxy_core_widgets::{PillCtaButton, TactileButton, TactileTone};
use boxxy_terminal::Direction;
use boxxy_themes::{BoxxyChrome, boxxy_tokens, parse_rune_color, type_scale};
use rune::{Color, El, Pixels, ScrollSpec, Tx, col, el, row, text};
use rune_kit::Kit;

use crate::application_detector::TabIndicatorKind;
use crate::detached_sessions::{BackgroundShellsDialogState, background_shells_pill};
use crate::shell::HEADERBAR_HEIGHT;
use crate::tab_bar::TabMeta;
use crate::tab_title::ResolvedTabTitle;

/// Hard MRU cap on cached `16:10` tab thumbnails to bound GPU/RAM usage.
pub const MAX_CACHED_TAB_THUMBNAILS: usize = 6;

/// Actions emitted by [`tab_overview_view`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TabOverviewAction {
    SelectTab(usize),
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

/// MRU-capped (`MAX_CACHED_TAB_THUMBNAILS = 6`) cache of opaque-backed `16:10` tab thumbnails.
#[derive(Clone, Debug, Default)]
pub struct TabThumbnailCache {
    entries: VecDeque<(String, Pixels)>,
}

impl TabThumbnailCache {
    #[must_use]
    pub fn get(&self, tab_id: &str) -> Option<&Pixels> {
        self.entries
            .iter()
            .find(|(id, _)| id == tab_id)
            .map(|(_, px)| px)
    }

    /// Inserts or refreshes `tab_id` at the front of the MRU queue, evicting the oldest
    /// entry whenever capacity exceeds [`MAX_CACHED_TAB_THUMBNAILS`].
    pub fn insert(&mut self, tab_id: String, pixels: Pixels) {
        self.entries.retain(|(id, _)| id != &tab_id);
        self.entries.push_front((tab_id, pixels));
        while self.entries.len() > MAX_CACHED_TAB_THUMBNAILS {
            self.entries.pop_back();
        }
    }

    pub fn remove(&mut self, tab_id: &str) {
        self.entries.retain(|(id, _)| id != tab_id);
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// Stateful controller for [`tab_overview_view`].
#[derive(Clone, Debug, Default)]
pub struct TabOverviewState {
    pub open: bool,
    pub search_open: bool,
    pub search_query: String,
    pub selected_index: usize,
    pub pinned_bookmarks: Vec<String>,
    pub thumbnails: TabThumbnailCache,
    /// Active tab card serving as the focal-point anchor for spatial spring zoom.
    pub zoom_anchor_tab_id: Option<String>,
}

impl TabOverviewState {
    pub fn open_anchored(&mut self, active_idx: usize, active_tab_id: String) {
        self.open = true;
        self.selected_index = active_idx;
        self.zoom_anchor_tab_id = Some(active_tab_id);
    }

    pub fn dismiss(&mut self) {
        self.open = false;
        self.search_open = false;
        self.search_query.clear();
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

    /// 0ms case-insensitive multi-token AND filter matching tab title, tooltip, or CWD.
    #[must_use]
    pub fn matches_query(title: &str, tooltip: &str, query: &str) -> bool {
        let q = query.trim();
        if q.is_empty() {
            return true;
        }
        let title_lc = title.to_ascii_lowercase();
        let tip_lc = tooltip.to_ascii_lowercase();
        q.split_whitespace().all(|tok| {
            let t = tok.to_ascii_lowercase();
            title_lc.contains(&t) || tip_lc.contains(&t)
        })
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

/// Renders the Ptyxis-style `BoxxyTabOverview` full-window overlay.
#[allow(clippy::too_many_arguments)]
pub fn tab_overview_view<S, F>(
    overview: &TabOverviewState,
    tabs: &[(TabMeta, ResolvedTabTitle)],
    active_tab_idx: usize,
    is_dev_mode: bool,
    bg_shells: &BackgroundShellsDialogState,
    width: f32,
    height: f32,
    kit: &Kit,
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
    let filtered: Vec<(usize, &(TabMeta, ResolvedTabTitle))> = tabs
        .iter()
        .enumerate()
        .filter(|(_, (_, res))| {
            TabOverviewState::matches_query(&res.title, &res.tooltip, &overview.search_query)
        })
        .collect();

    // 1. Chromeless top strip: [🔍 search toggle]  "N Tabs"  [DEV · background shells · ×]
    let on_search = on_action.clone();
    let search_btn = TactileButton::header_icon(
        "ov-search-toggle",
        "boxxy-edit-find-symbolic",
        "Search Tabs",
    )
    .selected(overview.search_open || !overview.search_query.is_empty())
    .build(kit)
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
        top_right = top_right.child(pill.on_press(move |s: &mut S| {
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
        .build(kit)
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
        let query_text = if overview.search_query.is_empty() {
            "Type to filter tabs…".to_string()
        } else {
            overview.search_query.clone()
        };
        let query_col = if overview.search_query.is_empty() {
            tok.card_fg.alpha(0.55)
        } else {
            tok.card_fg
        };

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
                    .fill(tok.card_bg)
                    .border(tok.border_width, tok.ink_border)
                    .box_shadow(tok.shadow_control)
                    .child(boxxy_gpa::gpa_el(
                        "boxxy-edit-find-symbolic",
                        None,
                        0.0,
                        14.0,
                        tok.card_fg,
                    ))
                    .child(
                        text(query_text)
                            .shrink()
                            .truncate()
                            .font(type_scale::BODY)
                            .color(query_col),
                    ),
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
                        .on_press(move |s: &mut S| {
                            cb(s, TabOverviewAction::LaunchBookmark(name.clone()));
                        }),
                );
            }
            search_strip = search_strip.child(chips);
        }

        content_col = content_col.child(search_strip);
    }

    // 3. Adaptive 1–4 column card grid with `16:10` opaque-backed thumbnails.
    let cols = TabOverviewState::grid_columns(w, filtered.len());
    let grid_w = (w - 48.0).max(240.0);
    let card_gap = 14.0_f32;
    let card_w = ((grid_w - card_gap * (cols.saturating_sub(1) as f32)) / cols.max(1) as f32)
        .clamp(200.0, 320.0);
    let thumb_h = (card_w * 0.625).round(); // 16:10 aspect ratio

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
        let mut grid_rows = col().key("ov-grid").gap(card_gap).items_center();
        for (chunk_idx, chunk) in filtered.chunks(cols).enumerate() {
            let mut r = row().key(format!("ov-row-{chunk_idx}")).gap(card_gap);
            for (flat_offset, &(orig_idx, (meta, resolved))) in chunk.iter().enumerate() {
                let grid_pos = chunk_idx * cols + flat_offset;
                let is_selected = grid_pos == overview.selected_index;
                let is_active = orig_idx == active_tab_idx;

                let border_col = if is_selected || is_active {
                    tok.accent
                } else {
                    tok.ink_border
                };

                let thumb_el = if let Some(px) = overview.thumbnails.get(&meta.id) {
                    el().key(format!("ov-thumb-px-{}", meta.id))
                        .w_full()
                        .h(thumb_h)
                        .fill(tok.window_bg)
                        .pixels(px)
                } else {
                    // Tier 3 opaque fallback thumbnail preview.
                    col()
                        .key(format!("ov-thumb-live-{}", meta.id))
                        .w_full()
                        .h(thumb_h)
                        .px(10.0)
                        .py(8.0)
                        .gap(4.0)
                        .fill(tok.window_bg)
                        .child(
                            text(format!("$ {}", resolved.title))
                                .shrink()
                                .truncate()
                                .font(type_scale::em(0.8, 600.0))
                                .color(tok.accent),
                        )
                        .child(
                            text(resolved.tooltip.clone())
                                .shrink()
                                .truncate()
                                .font(type_scale::em(0.8, 400.0))
                                .color(tok.window_fg.alpha(0.65)),
                        )
                };

                let mut card_header = row()
                    .key(format!("ov-card-hdr-{}", meta.id))
                    .w_full()
                    .px(8.0)
                    .py(6.0)
                    .gap(6.0)
                    .items_center()
                    .justify_between()
                    .fill(if is_active { tok.accent } else { tok.card_bg });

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
                    .radius(4.0)
                    .items_center()
                    .justify_center()
                    .fill(Color::TRANSPARENT)
                    .hover_fill(tok.destructive_bg)
                    .on_press(move |s: &mut S| {
                        on_close_card(s, TabOverviewAction::CloseTab(tid_close.clone()));
                    })
                    .child(text("×").font(type_scale::CAPTION_HEADING).color(hdr_fg));

                card_header = card_header.child(title_row).child(close_x);

                let on_select = on_action.clone();
                let (menu_id, on_menu) = (meta.id.clone(), on_action.clone());
                let inner_r = (10.0 - tok.border_width).max(0.0);
                let card = col()
                    .key(format!("ov-card-{}", meta.id))
                    .role("button")
                    .label(format!("Tab {}", resolved.title))
                    .w(card_w)
                    .radius(10.0)
                    .fill(tok.card_bg)
                    .border(tok.border_width, border_col)
                    .border_layout()
                    .box_shadow(tok.shadow_card)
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
                            .child(card_header)
                            .child(el().w_full().h(1.5).fill(tok.ink_border))
                            .child(thumb_el),
                    );

                r = r.child(card);
            }
            grid_rows = grid_rows.child(r);
        }
        content_col = content_col.child(
            col()
                .key("ov-grid-scroll")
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
    let on_new = on_action;
    let new_tab_pill = PillCtaButton::new("ov-new-tab-pill", "+ New Tab")
        .tone(TactileTone::Suggested)
        .build(kit)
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
            .fill(tok.window_bg.alpha(0.96))
            .label("Tabs Overview")
            .child(top_strip)
            .child(content_col)
            .child(bottom_bar),
    )
}
