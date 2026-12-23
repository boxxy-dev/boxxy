//! What the composer suggests for `@file`, `:character`, `/command`, and the arguments of
//! `/debate`, `/drama` and `/resume`.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use boxxy_core_widgets::AutocompleteItem;
use rune::Pixels;

use super::file_index::{self, FileQuery};
use super::slash::{CommandContext, command_items};

/// A character other than the one in this pane.
#[derive(Debug, Clone)]
pub struct CompletionCharacter {
    /// The package name that `:name` mentions.
    pub slug: String,
    pub name: String,
    pub role: String,
    pub color_hex: String,
    pub avatar: Option<Pixels>,
    /// Working in some pane.
    pub in_use: bool,
}

/// A past conversation that `/resume` offers.
#[derive(Debug, Clone)]
pub struct ResumeSessionSummary {
    pub session_id: String,
    pub title: String,
    pub messages: i64,
    /// Its age, or where it is open.
    pub status: String,
    pub agent_name: String,
    pub color_hex: Option<String>,
    pub avatar: Option<Pixels>,
    pub pinned: bool,
    /// Its character is busy with another conversation.
    pub unavailable: bool,
}

/// What the suggestions depend on besides the text. The host keeps it current.
#[derive(Debug, Clone, Default)]
pub struct CompletionContext {
    /// Folder that `@` paths are relative to.
    pub cwd: PathBuf,
    pub characters: Vec<CompletionCharacter>,
    pub recent_sessions: Rc<[ResumeSessionSummary]>,
    pub commands: CommandContext,
}

/// Something to load in the background before the suggestions are complete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompletionSource {
    Files(PathBuf),
    Sessions,
}

/// The part of the text that is being completed.
enum Trigger<'a> {
    File(usize, &'a str),
    Character(usize, &'a str),
    /// `/debate ` or `/drama `, and what follows.
    Peer(&'static str, &'a str),
    Resume(&'a str),
    Command(&'a str),
}

/// Finds the trigger nearest before `caret`. Commands count only at the start of the text.
fn trigger(text: &str, caret: usize) -> Option<Trigger<'_>> {
    let before = text.get(..caret)?;
    let start = before
        .rfind(|c: char| c.is_ascii_whitespace())
        .map_or(0, |at| at + 1);
    let word = &before[start..];
    if let Some(query) = word.strip_prefix('@') {
        return Some(Trigger::File(start, query));
    }
    if let Some(query) = word.strip_prefix(':') {
        return Some(Trigger::Character(start, query));
    }
    if before.contains('\n') {
        return None;
    }
    for command in ["/debate ", "/drama "] {
        if let Some(query) = before.strip_prefix(command) {
            // After the name comes the topic.
            return (!query.trim_start().contains(' ')).then_some(Trigger::Peer(command, query));
        }
    }
    if let Some(query) = before.strip_prefix("/resume ") {
        return Some(Trigger::Resume(query));
    }
    let query = word.strip_prefix('/').filter(|_| start == 0)?;
    Some(Trigger::Command(query))
}

/// [`completion_source`] for a field that suggests only files.
pub(crate) fn file_source(text: &str, caret: usize, cwd: &Path) -> Option<CompletionSource> {
    let Trigger::File(_, query) = trigger(text, caret)? else {
        return None;
    };
    FileQuery::parse(cwd, query).map(|q| CompletionSource::Files(q.root))
}

/// [`resolve_completions`] for a field that suggests only files.
pub(crate) fn resolve_files(
    text: &str,
    caret: usize,
    cwd: &Path,
) -> Option<(Range<usize>, Vec<AutocompleteItem>)> {
    let Trigger::File(start, query) = trigger(text, caret)? else {
        return None;
    };
    let items = complete_files(cwd, query)?;
    (!items.is_empty()).then_some((start..caret, items))
}

fn complete_files(cwd: &Path, query: &str) -> Option<Vec<AutocompleteItem>> {
    let query = FileQuery::parse(cwd, query)?;
    let entries = file_index::cached(&query.root)?;
    Some(query.complete(&entries))
}

/// What the suggestions at `caret` need, whether or not it has been loaded.
#[must_use]
pub fn completion_source(
    text: &str,
    caret: usize,
    ctx: &CompletionContext,
) -> Option<CompletionSource> {
    match trigger(text, caret)? {
        Trigger::File(_, query) => {
            FileQuery::parse(&ctx.cwd, query).map(|q| CompletionSource::Files(q.root))
        }
        // Any command may become `/resume`.
        Trigger::Command(_) | Trigger::Resume(_) => Some(CompletionSource::Sessions),
        Trigger::Character(..) | Trigger::Peer(..) => None,
    }
}

/// The range that a suggestion replaces, and the suggestions.
#[must_use]
pub fn resolve_completions(
    text: &str,
    caret: usize,
    ctx: &CompletionContext,
) -> Option<(Range<usize>, Vec<AutocompleteItem>)> {
    let (start, items) = match trigger(text, caret)? {
        Trigger::File(start, query) => (start, complete_files(&ctx.cwd, query)?),
        Trigger::Character(start, query) => {
            let items = characters(ctx, query, ["In Use", "Available"], |slug| {
                format!(":{slug}")
            });
            (start, items)
        }
        Trigger::Peer(command, query) => {
            let query = query.trim().trim_start_matches(['@', ':']);
            let states = ["Active Peer (Swarm)", "Available Guest"];
            let items = characters(ctx, query, states, |slug| format!("{command}:{slug} "));
            (0, items)
        }
        Trigger::Resume(query) => (0, sessions(ctx, query)),
        Trigger::Command(query) => (0, command_items(&ctx.commands, query)),
    };
    (!items.is_empty()).then_some((start..caret, items))
}

fn characters(
    ctx: &CompletionContext,
    query: &str,
    [taken, free]: [&str; 2],
    insert: impl Fn(&str) -> String,
) -> Vec<AutocompleteItem> {
    let query = query.to_lowercase();
    ctx.characters
        .iter()
        .filter(|c| {
            [&c.slug, &c.name, &c.role]
                .iter()
                .any(|s| s.to_lowercase().contains(&query))
        })
        .map(|c| {
            let mut item =
                AutocompleteItem::new(format!("char-{}", c.slug), c.name.clone(), insert(&c.slug))
                    .icon("boxxy-chat-symbolic")
                    .detail(if c.in_use { taken } else { free });
            if !c.role.is_empty() {
                item = item.subtitle(c.role.clone());
            }
            item.avatar.clone_from(&c.avatar);
            item
        })
        .collect()
}

fn sessions(ctx: &CompletionContext, query: &str) -> Vec<AutocompleteItem> {
    let query = query.trim().to_lowercase();
    ctx.recent_sessions
        .iter()
        .filter(|s| {
            s.title.to_lowercase().contains(&query) || s.agent_name.to_lowercase().contains(&query)
        })
        .map(|s| {
            let mut item = AutocompleteItem::new(
                format!("resume-{}", s.session_id),
                format!("{} [{} msgs]", s.title, s.messages),
                format!("/resume {}", s.session_id),
            )
            .icon(if s.pinned {
                "boxxy-view-pin-symbolic"
            } else {
                "boxxy-boxxyclaw-symbolic"
            })
            .detail(s.status.clone())
            .badge(s.agent_name.clone(), s.color_hex.clone())
            .disabled(s.unavailable);
            item.avatar.clone_from(&s.avatar);
            item
        })
        .collect()
}
