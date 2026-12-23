//! What the Tabs Overview does to the window: opening, closing, and choosing a tab in it.

#![forbid(unsafe_code)]

use boxxy_terminal::Direction;

use crate::close_protection::CloseScope;
use crate::shell::AppWindowState;
use crate::tab_menu::TabMenuPlace;
use crate::widgets::{OverviewCard, TabOverviewAction, TabOverviewState};

impl AppWindowState {
    pub fn open_tab_overview(&mut self) {
        self.tab_overview.open_at(self.active_tab_idx);
        self.sync_pane_lifecycle();
    }

    pub fn close_tab_overview(&mut self) {
        self.tab_overview.dismiss();
        self.sync_pane_lifecycle();
    }

    /// Escape ends a search first, and then the overview.
    pub fn escape_tab_overview(&mut self) {
        if self.tab_overview.search_open {
            self.tab_overview.close_search();
            self.tab_overview.selected_index = self.active_tab_idx;
        } else {
            self.close_tab_overview();
        }
    }

    /// What the cards tell about their tabs, in the order of [`Self::tabs`].
    #[must_use]
    pub fn overview_cards(&self) -> Vec<OverviewCard> {
        let home = self
            .home_dir_override
            .clone()
            .or_else(|| std::env::var("HOME").ok());
        let tabs = self.tabs.iter().zip(self.resolved_titles());
        tabs.map(|(tab, title)| OverviewCard::new(tab, &title, home.as_deref()))
            .collect()
    }

    /// The tabs that match the search, as indices into [`Self::tabs`].
    fn overview_matches(&self) -> Vec<usize> {
        let query = &self.tab_overview.search_query;
        let cards = self.overview_cards().into_iter().enumerate();
        cards
            .filter(|(_, card)| card.matches(query))
            .map(|(idx, _)| idx)
            .collect()
    }

    /// The tab whose card is selected, while the overview is open.
    #[must_use]
    pub fn overview_selection(&self) -> Option<usize> {
        let overview = &self.tab_overview;
        let matches = || {
            self.overview_matches()
                .get(overview.selected_index)
                .copied()
        };
        overview.open.then(matches).flatten()
    }

    /// Moves the selection in the grid of an overview that is `width` wide.
    pub fn move_in_tab_overview(&mut self, direction: Direction, width: f32) {
        let total = self.overview_matches().len();
        let columns = TabOverviewState::grid_columns(width, total);
        self.tab_overview.navigate_2d(direction, total, columns);
    }

    pub(crate) fn apply_overview_action(&mut self, action: TabOverviewAction) {
        match action {
            TabOverviewAction::SelectTab(idx) => {
                self.select_tab(idx);
                self.close_tab_overview();
            }
            TabOverviewAction::Move(direction, width) => {
                self.move_in_tab_overview(direction, width);
            }
            TabOverviewAction::SelectCurrent => {
                if let Some(idx) = self.overview_selection() {
                    self.select_tab(idx);
                    self.close_tab_overview();
                }
            }
            TabOverviewAction::CloseTab(tab_id) => {
                self.request_close(CloseScope::Tab { tab_id });
            }
            TabOverviewAction::NewTab => {
                self.add_blank_tab();
                self.close_tab_overview();
            }
            TabOverviewAction::ToggleSearch => {
                if self.tab_overview.search_open {
                    self.tab_overview.close_search();
                } else {
                    self.tab_overview.open_search();
                }
            }
            TabOverviewAction::SetSearchQuery(query) => {
                self.tab_overview.search_open = true;
                self.tab_overview.search_query = query;
                self.tab_overview.selected_index = 0;
            }
            TabOverviewAction::LaunchBookmark(_) | TabOverviewAction::Dismiss => {
                self.close_tab_overview();
            }
            TabOverviewAction::OpenTabMenu(tab_id) => {
                self.tab_bar
                    .context_menu
                    .open(tab_id, TabMenuPlace::Overview);
            }
            TabOverviewAction::OpenBackgroundShells => {
                self.close_tab_overview();
                self.bg_shells_dialog.open = true;
            }
        }
    }
}
