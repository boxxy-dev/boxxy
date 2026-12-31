//! What surrounds the list of conversations: the search and the archive.

use boxxy_core_widgets::{EditField, SearchLabels, search_field};
use boxxy_themes::{BoxxyTokens, type_scale};
use rune::{El, Tx, el, row, text};
use rune_kit::Kit;

use super::past_sessions::{LIST_SCROLL_KEY, PastSessionAction};

/// What the user asked to see.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HistoryFilter {
    pub query: String,
    pub archived: bool,
    /// How often "Show more" was pressed.
    pub pages: usize,
}

/// The list's surroundings, filled by the app along with the rows.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HistoryState {
    pub filter: HistoryFilter,
    /// Rows that "Show more" would add.
    pub more: usize,
    /// How many conversations are in the archive.
    pub archived: usize,
}

impl HistoryState {
    /// What to say instead of an empty list.
    pub(super) fn empty_text(&self) -> &'static str {
        if !self.filter.query.trim().is_empty() {
            return "No conversations match your search";
        }
        if self.filter.archived {
            return "Archived conversations will appear here";
        }
        "Conversations will appear here"
    }
}

/// The search with `beside` it, and the way back from the archive.
pub(super) fn history_header<S: 'static>(
    state: &HistoryState,
    search: Option<&EditField<'_, S>>,
    beside: Option<El>,
    kit: &Kit,
    tok: &BoxxyTokens,
    on_action: impl Fn(&mut S, PastSessionAction, &mut Tx) + Clone + 'static,
) -> Vec<El> {
    let mut parts = Vec::new();
    let search = search.map(|field| {
        let on_search = on_action.clone();
        let labels = SearchLabels {
            key: "history-search",
            placeholder: "Search conversations...",
            label: "Search conversations",
            scroll_key: LIST_SCROLL_KEY,
        };
        let search = search_field(labels, field, kit, move |s, query, tx| {
            on_search(s, PastSessionAction::Search(query), tx);
        });
        el().grow(1.0).min_w(0.0).child(search)
    });
    if search.is_some() || beside.is_some() {
        let line = row().w_full().gap(6.0).items_center().justify_end();
        parts.push(line.children(search).children(beside));
    }
    let press = |action: PastSessionAction| {
        let on_action = on_action.clone();
        move |s: &mut S, tx: &mut Tx| on_action(s, action.clone(), tx)
    };
    if state.filter.archived {
        parts.push(
            row()
                .w_full()
                .gap(8.0)
                .items_center()
                .justify_between()
                .child(
                    text("Archived")
                        .font(type_scale::CAPTION_HEADING)
                        .color(tok.sidebar_fg),
                )
                .child(
                    super::link("history-archive-close", "Back", tok)
                        .on_press(press(PastSessionAction::ShowArchived(false))),
                ),
        );
    }
    parts
}

/// The links after the last conversation.
pub(super) fn history_links<S: 'static>(
    state: &HistoryState,
    tok: &BoxxyTokens,
    on_action: impl Fn(&mut S, PastSessionAction, &mut Tx) + Clone + 'static,
) -> Vec<El> {
    let link = |key: &str, label: String, action: PastSessionAction| {
        let on_action = on_action.clone();
        row().w_full().px(8.0).pt(6.0).child(
            super::link(key, &label, tok)
                .ml(-6.0)
                .on_press(move |s: &mut S, tx: &mut Tx| on_action(s, action.clone(), tx)),
        )
    };
    let mut links = Vec::new();
    if state.more > 0 {
        let label = format!("Show more ({})", state.more);
        links.push(link("history-more", label, PastSessionAction::ShowMore));
    }
    if state.archived > 0 && !state.filter.archived && state.filter.query.trim().is_empty() {
        links.push(link(
            "history-archive-open",
            format!("Archived ({})", state.archived),
            PastSessionAction::ShowArchived(true),
        ));
    }
    links
}
