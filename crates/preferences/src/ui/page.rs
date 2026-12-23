//! Pages as data: rows and groups keep the text they are found by, so searching looks at what a
//! page really shows and hides the rest.

use crate::ui::controls::group_view;
use rune::{El, col};
use rune_kit::Kit;

/// What the user typed, split into words. A row has to contain all of them, in any order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchQuery(Vec<String>);

impl SearchQuery {
    #[must_use]
    pub fn new(typed: &str) -> Self {
        Self(
            typed
                .split_whitespace()
                .map(|word| word.to_lowercase())
                .collect(),
        )
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn matches(&self, page: &str, group: &str, row: &PrefRow) -> bool {
        if self.is_empty() {
            return true;
        }
        let text = format!("{page} {group} {}", row.text).to_lowercase();
        self.0.iter().all(|word| text.contains(word.as_str()))
    }
}

/// A row and the text it is found by: its title, its subtitle and any [`PrefRow::keywords`].
pub struct PrefRow {
    el: El,
    text: String,
}

impl PrefRow {
    #[must_use]
    pub fn new(el: El, text: impl Into<String>) -> Self {
        Self {
            el,
            text: text.into(),
        }
    }

    #[must_use]
    pub fn labeled(el: El, title: &str, subtitle: Option<&str>) -> Self {
        Self::new(el, format!("{title} {}", subtitle.unwrap_or_default()))
    }

    /// Other words people may look for this row with.
    #[must_use]
    pub fn keywords(mut self, words: &str) -> Self {
        self.text.push(' ');
        self.text.push_str(words);
        self
    }

    /// Changes how the row looks, not how it is found.
    #[must_use]
    pub fn map(mut self, change: impl FnOnce(El) -> El) -> Self {
        self.el = change(self.el);
        self
    }
}

/// A boxed list of rows with an optional header.
pub struct PrefGroup {
    pub(super) key: String,
    pub(super) title: String,
    pub(super) description: Option<String>,
    pub(super) trailing: Option<El>,
    pub(super) rows: Vec<PrefRow>,
}

/// One category, or a subpage of it.
pub struct PrefPage {
    key: Option<String>,
    gap: f32,
    top: Option<PrefRow>,
    groups: Vec<PrefGroup>,
    footer: Option<El>,
}

impl PrefPage {
    #[must_use]
    pub const fn new(gap: f32) -> Self {
        Self {
            key: None,
            gap,
            top: None,
            groups: Vec::new(),
            footer: None,
        }
    }

    #[must_use]
    pub fn key(mut self, key: impl Into<String>) -> Self {
        self.key = Some(key.into());
        self
    }

    /// Content above the groups.
    #[must_use]
    pub fn top(mut self, top: PrefRow) -> Self {
        self.top = Some(top);
        self
    }

    #[must_use]
    pub fn child(mut self, group: PrefGroup) -> Self {
        self.groups.push(group);
        self
    }

    /// Buttons below the groups. Search does not look at them.
    #[must_use]
    pub fn footer(mut self, footer: El) -> Self {
        self.footer = Some(footer);
        self
    }

    /// Keeps the rows that match. The titles of the page and of a group count for their rows.
    #[must_use]
    pub fn filter(mut self, title: &str, query: &SearchQuery) -> Self {
        self.top = self.top.filter(|top| query.matches(title, "", top));
        for group in &mut self.groups {
            group
                .rows
                .retain(|row| query.matches(title, &group.title, row));
        }
        self.groups.retain(|group| !group.rows.is_empty());
        self
    }

    #[must_use]
    pub const fn is_empty(&self) -> bool {
        self.top.is_none() && self.groups.is_empty()
    }

    #[must_use]
    pub fn build(self, kit: &Kit) -> El {
        let mut page = col().w_full().gap(self.gap);
        if let Some(key) = self.key {
            page = page.key(key);
        }
        if let Some(top) = self.top {
            page = page.child(top.el);
        }
        for group in self.groups {
            page = page.child(group_view(group, kit));
        }
        page.children(self.footer)
    }
}

impl PrefGroup {
    pub(super) fn take_rows(&mut self) -> Vec<El> {
        self.rows.drain(..).map(|row| row.el).collect()
    }
}
