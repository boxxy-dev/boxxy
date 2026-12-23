//! State of the **What's New** dialog: which range and commit are shown, and what the host is
//! asked for. `whats_new_view` draws it.

#![forbid(unsafe_code)]

use std::collections::HashMap;

use rune::Pixels;

use crate::dialog_parts::load_dialog_art;
use crate::whats_new::{
    ChangelogSummary, CommitEntry, ContributorInfo, MAX_WHATS_NEW_COMMITS, WhatsNewRange,
    build_claw_prompt, build_clipboard_prompt, sanitize_commit_ref,
};

/// Whether Claw can read the news out.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ClawReader {
    #[default]
    Ready,
    NoModel,
    /// Every character works in another pane.
    NoCharacter,
}

/// Actions emitted by [`crate::whats_new_dialog_view`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WhatsNewAction {
    Close,
    EditRange,
    TypeFrom(String),
    TypeTo(String),
    FetchRange,
    /// Opens the commit at this row.
    SelectCommit(usize),
    BackToList,
    OpenUrl(String),
    ReadWithClaw,
    AskAnotherAi,
}

/// What the host has to do after [`WhatsNewDialogState::apply`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WhatsNewEffect {
    Fetch(WhatsNewRange),
    OpenUrl(String),
    Copy(String),
    AskClaw(String),
}

/// State for the **What's New** dialog.
#[derive(Clone, Debug, Default)]
pub struct WhatsNewDialogState {
    pub open: bool,
    /// The range that is shown or being fetched.
    pub range: WhatsNewRange,
    pub summary: Option<ChangelogSummary>,
    pub loading: bool,
    /// The row of the commit whose page is open.
    pub selected: Option<usize>,
    /// The range being typed.
    pub draft: Option<WhatsNewRange>,
    /// What went wrong with the range that was asked for last.
    pub notice: Option<String>,
    pub copied: bool,
    pub claw: ClawReader,
    pub avatars: HashMap<String, Pixels>,
}

impl WhatsNewDialogState {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Opens the dialog, which waits for [`Self::show_range`].
    pub fn open(&mut self) {
        *self = Self {
            open: true,
            loading: true,
            avatars: std::mem::take(&mut self.avatars),
            ..Self::default()
        };
    }

    /// Shows a range with what is known about it. `loading` tells that more is on its way.
    pub fn show_range(
        &mut self,
        range: WhatsNewRange,
        summary: Option<ChangelogSummary>,
        loading: bool,
    ) {
        self.range = range;
        self.summary = summary;
        self.loading = loading;
        self.selected = None;
        self.copied = false;
    }

    /// Takes the answer to [`WhatsNewEffect::Fetch`]. After an error the previous range stays.
    pub fn fetched(
        &mut self,
        range: &WhatsNewRange,
        result: Result<(WhatsNewRange, ChangelogSummary), String>,
    ) {
        if self.range != *range {
            return;
        }
        self.loading = false;
        match result {
            Ok((range, summary)) if self.summary.as_ref() == Some(&summary) => self.range = range,
            Ok((range, summary)) => self.show_range(range, Some(summary), false),
            Err(error) => {
                if let Some(s) = &self.summary {
                    self.range = WhatsNewRange::new(&s.from_commit, &s.to_commit);
                }
                self.notice = Some(error);
            }
        }
    }

    /// Goes back one step: out of the range fields, to the list, then out of the dialog.
    pub fn press_escape(&mut self) {
        if self.draft.take().is_none() && self.selected.take().is_none() {
            self.open = false;
        }
    }

    pub fn apply(&mut self, action: WhatsNewAction) -> Option<WhatsNewEffect> {
        match action {
            WhatsNewAction::Close => self.open = false,
            WhatsNewAction::EditRange => self.draft = Some(self.range.clone()),
            WhatsNewAction::TypeFrom(from) => {
                if let Some(draft) = &mut self.draft {
                    draft.from = from;
                }
            }
            WhatsNewAction::TypeTo(to) => {
                if let Some(draft) = &mut self.draft {
                    draft.to = to;
                }
            }
            WhatsNewAction::FetchRange => return self.fetch_draft(),
            WhatsNewAction::SelectCommit(row) => {
                if self.commit(row).is_some() {
                    self.selected = Some(row);
                }
            }
            WhatsNewAction::BackToList => self.selected = None,
            WhatsNewAction::OpenUrl(url) => return Some(WhatsNewEffect::OpenUrl(url)),
            WhatsNewAction::ReadWithClaw => {
                self.open = false;
                let prompt = build_claw_prompt(&self.range, self.summary.as_ref());
                return Some(WhatsNewEffect::AskClaw(prompt));
            }
            WhatsNewAction::AskAnotherAi => {
                self.copied = true;
                let prompt = build_clipboard_prompt(&self.range, self.summary.as_ref());
                return Some(WhatsNewEffect::Copy(prompt));
            }
        }
        None
    }

    fn fetch_draft(&mut self) -> Option<WhatsNewEffect> {
        let draft = self.draft.as_ref()?;
        let range = WhatsNewRange::new(&draft.from, &draft.to);
        if !range.is_valid() {
            return None;
        }
        let limited = sanitize_commit_ref(&draft.from).1 || sanitize_commit_ref(&draft.to).1;
        self.notice =
            limited.then(|| format!("Showing the last {MAX_WHATS_NEW_COMMITS} commits at most"));
        self.draft = None;
        self.selected = None;
        self.range = range.clone();
        self.loading = true;
        Some(WhatsNewEffect::Fetch(range))
    }

    pub(crate) fn commits(&self) -> &[CommitEntry] {
        self.summary.as_ref().map_or(&[], |s| &s.commits)
    }

    /// The commit at a row of the list, which starts with the newest.
    pub(crate) fn commit(&self, row: usize) -> Option<&CommitEntry> {
        self.commits().iter().rev().nth(row)
    }
}

/// A [`WhatsNewDialogState`] for headless `--snap` scenes.
#[must_use]
pub fn demo_whats_new_state() -> WhatsNewDialogState {
    load_dialog_art();
    let commits = [
        (
            "07a8b9c",
            "fix(a11y): read the terminal's text to screen readers",
        ),
        ("f6a7b8c", "ui(window): add an overview of all tabs"),
        (
            "e5f6a7b",
            "perf(vte): draw fast output with fewer resources",
        ),
        (
            "d4e5f6a",
            "feat(preferences): search through all preferences",
        ),
        ("c3d4e5f", "feat(shaders): run Ghostty shaders on the GPU"),
        ("b2c3d4e", "feat(media): play videos inside the terminal"),
        (
            "a1b2c3d",
            "feat(store): browse characters, themes and skills in the Boxxy Store\n\nThe new Boxxy Store brings community characters, themes and skills into the app. Every package is checked before it is installed, and you can undo an installation at any time.\n\nOpen it from the Command Palette or from Preferences.",
        ),
    ];
    let commits: Vec<_> = commits
        .into_iter()
        .enumerate()
        .map(|(day, (sha, message))| CommitEntry {
            short_sha: sha.to_string(),
            message: message.to_string(),
            author: Some(if day % 3 == 0 { "robin" } else { "mii" }.to_string()),
            date: Some(format!("2026-11-{:02}T12:00:00Z", day + 11)),
        })
        .collect();
    let range = WhatsNewRange::new("90a1b2c", "a1b2c3d");
    let contributor = |login: &str| ContributorInfo {
        login: login.to_string(),
        avatar_url: None,
    };
    let summary = ChangelogSummary {
        from_commit: range.from.clone(),
        to_commit: range.to.clone(),
        total_commits: commits.len(),
        files_changed: 48,
        additions: 2841,
        deletions: 967,
        commits,
        contributors: vec![contributor("mii"), contributor("robin")],
    };
    let mut state = WhatsNewDialogState::new();
    state.open();
    state.show_range(range, Some(summary), false);
    state
}
