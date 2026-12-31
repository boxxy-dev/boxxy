//! What the lists of past conversations say: the rows of the sidebar and the ones offered above
//! the characters.

#![forbid(unsafe_code)]

use std::path::Path;
use std::rc::Rc;

use boxxy_claw_protocol::characters::{find_available_characters_in, is_incognito_character};
use boxxy_claw_protocol::{format_currency_amount, format_number_with_commas};
use boxxy_claw_ui::character_style::{cached_avatar, format_relative_age};
use boxxy_claw_ui::{
    HistoryFilter, HistoryState, OtherCharacter, PastSessionItem, SessionGroup, SessionStatus,
    SessionUse, resolve_character_display_name,
};
use boxxy_claw_widget::{OverlayState, RecentConversation};
use boxxy_db::models::{ConversationMatch, Session};
use boxxy_settings::Settings;
use boxxy_terminal::PickerSources;
use boxxy_window::AppWindowState;
use chrono::{Datelike, Local, NaiveDate, NaiveDateTime, TimeZone};

use crate::claw_completion::SessionOwner;

/// Rows that show at first, and that each "Show more" adds.
const PAGE: usize = 40;
/// Conversations offered above the characters.
const MAX_RECENT: usize = 4;

/// Everything the rows of the sidebar depend on.
#[derive(Clone)]
pub(crate) struct RowSources {
    pub(crate) revision: u64,
    pub(crate) sources: PickerSources,
    pub(crate) filter: HistoryFilter,
    pub(crate) found: u64,
    /// The conversations open in this window and what they are doing.
    pub(crate) open: Vec<(String, Option<SessionStatus>)>,
    pub(crate) current: Option<String>,
    pub(crate) pane_id: String,
}

impl RowSources {
    pub(crate) fn is_same(&self, other: &Self) -> bool {
        self.revision == other.revision
            && self.sources.is_same(&other.sources)
            && self.filter == other.filter
            && self.found == other.found
            && self.open == other.open
            && self.current == other.current
            && self.pane_id == other.pane_id
    }
}

/// The conversations open in the window's panes.
pub(crate) fn open_sessions(win: &AppWindowState) -> Vec<(String, Option<SessionStatus>)> {
    let panes = win.tabs.iter().flat_map(|t| t.terminal.panes.values());
    let mut open: Vec<_> = panes
        .filter_map(|pane| {
            let id = pane.claw.as_ref()?.session.id()?.to_string();
            let status = match &pane.aux.as_ref()?.claw_overlay.overlay_state {
                OverlayState::Action(_) => Some(SessionStatus::NeedsYou),
                OverlayState::Thinking | OverlayState::Pending => Some(SessionStatus::Working),
                OverlayState::Idle => None,
            };
            Some((id, status))
        })
        .collect();
    open.sort_by(|a, b| a.0.cmp(&b.0));
    open
}

pub(crate) fn saved_at(session: &Session) -> Option<NaiveDateTime> {
    NaiveDateTime::parse_from_str(session.updated_at.as_deref()?, "%Y-%m-%d %H:%M:%S").ok()
}

pub(crate) fn day_group(session: &Session, today: NaiveDate) -> SessionGroup {
    let Some(at) = saved_at(session) else {
        return SessionGroup::Older;
    };
    let day = Local.from_utc_datetime(&at).date_naive();
    match (today - day).num_days() {
        ..=0 => SessionGroup::Today,
        1 => SessionGroup::Yesterday,
        2..=7 => SessionGroup::Week,
        _ => SessionGroup::Older,
    }
}

pub(crate) fn title_of(session: &Session) -> &str {
    session.title.as_deref().unwrap_or_default().trim()
}

/// The title, or else how the conversation goes on.
pub(crate) fn display_title(session: &Session) -> String {
    let title = title_of(session);
    if !title.is_empty() {
        return title.to_string();
    }
    let prompt = one_line(session.last_prompt.as_deref());
    if prompt.is_empty() {
        "Untitled Session".to_string()
    } else {
        prompt
    }
}

pub(crate) fn one_line(text: Option<&str>) -> String {
    let words: Vec<&str> = text.unwrap_or_default().split_whitespace().collect();
    words.join(" ")
}

/// What the card of a conversation says, without what is unknown.
pub(crate) fn facts(
    session: &Session,
    settings: &Settings,
    now: NaiveDateTime,
) -> Vec<(&'static str, String)> {
    let mut facts = Vec::new();
    if session.message_count > 0 {
        facts.push(("Messages", session.message_count.to_string()));
    }
    if session.total_cost_usd > 0.0 && session.total_cost_usd.is_finite() {
        let currency = &settings.currency;
        let cost = session.total_cost_usd * currency.rate_from_usd();
        facts.push(("Cost", format_currency_amount(currency.symbol(), cost)));
    }
    if let Ok(tokens @ 1..) = u64::try_from(session.context_tokens) {
        let tokens = format_number_with_commas(tokens);
        facts.push(("Context", format!("{tokens} tokens")));
    }
    if let Some(dir) = session.last_cwd.as_deref().filter(|dir| !dir.is_empty()) {
        facts.push(("Location", short_dir(dir)));
    }
    if let Some(at) = saved_at(session) {
        let at = Local.from_utc_datetime(&at).naive_local();
        facts.push(("Last active", date_label(at, now)));
    }
    facts
}

fn date_label(at: NaiveDateTime, now: NaiveDateTime) -> String {
    let format = match (now.date() - at.date()).num_days() {
        ..=0 => "Today, %H:%M",
        1 => "Yesterday, %H:%M",
        _ if at.year() == now.year() => "%b %-d, %H:%M",
        _ => "%b %-d, %Y, %H:%M",
    };
    at.format(format).to_string()
}

/// The folder the conversation was in, except for the home folder, which says nothing about it.
fn folder_name(session: &Session) -> String {
    let dir = session.last_cwd.as_deref().unwrap_or_default();
    if short_dir(dir) == "~" {
        return String::new();
    }
    let name = Path::new(dir).file_name();
    name.map_or_else(String::new, |n| n.to_string_lossy().into_owned())
}

pub(crate) fn short_dir(dir: &str) -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    match dir.strip_prefix(&home) {
        Some(rest) if !home.is_empty() && (rest.is_empty() || rest.starts_with('/')) => {
            format!("~{rest}")
        }
        _ => dir.to_string(),
    }
}

/// The rows for what the user asked to see, and what is around them.
pub(crate) fn history_rows(
    sessions: &[Session],
    from: &RowSources,
    hits: &[ConversationMatch],
) -> (Vec<PastSessionItem>, HistoryState) {
    let filter = &from.filter;
    let query = filter.query.trim().to_lowercase();

    let mut listed: Vec<(&Session, String)> = Vec::new();
    if query.is_empty() {
        let wanted = sessions.iter().filter(|s| s.archived == filter.archived);
        listed.extend(wanted.map(|s| (s, String::new())));
    } else {
        // A search also finds what is in the archive.
        let named = |s: &Session| {
            let owner = SessionOwner::find(s, &from.sources).name(s).to_lowercase();
            let folder = folder_name(s).to_lowercase();
            let names = [title_of(s).to_lowercase(), owner, folder];
            names.iter().any(|name| name.contains(&query))
        };
        let wanted = sessions.iter().filter(|s| !filter.archived || s.archived);
        let (by_name, rest): (Vec<&Session>, Vec<&Session>) = wanted.partition(|s| named(s));
        listed.extend(by_name.into_iter().map(|s| (s, String::new())));
        listed.extend(rest.into_iter().filter_map(|s| {
            let hit = hits.iter().find(|hit| hit.session_id == s.id)?;
            Some((s, hit.excerpt.clone()))
        }));
    }
    let is_open = |s: &Session| {
        matches!(
            SessionOwner::find(s, &from.sources).in_use,
            SessionUse::Active { .. }
        )
    };
    let today = Local::now().date_naive();
    let group = |s: &Session| {
        if !query.is_empty() {
            SessionGroup::Found
        } else if is_open(s) {
            SessionGroup::Now
        } else if s.pinned {
            SessionGroup::Pinned
        } else {
            day_group(s, today)
        }
    };
    let mut listed: Vec<_> = listed
        .into_iter()
        .map(|(s, excerpt)| (group(s), s, excerpt))
        .collect();
    listed.sort_by_key(|(group, ..)| *group);
    let shown = PAGE * (filter.pages + 1);
    let more = listed.len().saturating_sub(shown);
    listed.truncate(shown);

    let free = free_characters(&from.sources);
    let rows = listed
        .into_iter()
        .map(|(group, s, excerpt)| {
            let mut item = history_row(s, from, &free);
            item.group = group;
            item.excerpt = excerpt;
            item
        })
        .collect();
    let archived = sessions.iter().filter(|s| s.archived).count();
    let state = HistoryState {
        filter: filter.clone(),
        more,
        archived,
    };
    (rows, state)
}

pub(crate) fn free_characters(sources: &PickerSources) -> Vec<OtherCharacter> {
    find_available_characters_in(&sources.catalog, &sources.claims, None)
        .into_iter()
        .filter(|c| !is_incognito_character(&c.config.id))
        .map(|c| OtherCharacter {
            id: c.config.id.clone(),
            name: resolve_character_display_name(c),
            color_hex: c.config.color.clone(),
            avatar: cached_avatar(c),
        })
        .collect()
}

/// Whether the character is only busy with what the active pane shows, which can be left for
/// another conversation unless a turn runs.
pub(crate) fn can_swap(owner: &SessionOwner<'_>, from: &RowSources) -> bool {
    let Some(current) = &from.current else {
        return false;
    };
    let running = from
        .open
        .iter()
        .any(|(id, status)| id == current && status.is_some());
    let mut claims = from.sources.claims.iter();
    !running
        && owner.busy_with.as_ref() == Some(current)
        && claims.any(|c| c.session_id == *current && c.holder_id == from.pane_id)
}

pub(crate) fn history_row(
    session: &Session,
    from: &RowSources,
    free: &[OtherCharacter],
) -> PastSessionItem {
    let mut owner = SessionOwner::find(session, &from.sources);
    if can_swap(&owner, from) {
        owner.in_use = SessionUse::Free;
    }
    let character = owner
        .character
        .map_or(session.character_id.as_str(), |c| c.config.id.as_str());
    let others: Rc<[OtherCharacter]> = free.iter().filter(|c| c.id != character).cloned().collect();
    let name = owner.name(session);
    let open = from.open.iter().find(|(id, _)| *id == session.id);
    PastSessionItem {
        session_id: session.id.clone(),
        title: title_of(session).to_string(),
        color_hex: owner
            .character
            .map_or_else(String::new, |c| c.config.color.clone()),
        avatar: owner.character.and_then(cached_avatar),
        age: session
            .updated_at
            .as_deref()
            .and_then(format_relative_age)
            .unwrap_or_else(|| "recent".to_string()),
        folder: folder_name(session),
        facts: facts(session, &from.sources.settings, Local::now().naive_local()),
        pinned: session.pinned,
        archived: session.archived,
        in_use: owner.in_use,
        status: open.and_then(|(_, status)| *status),
        is_current: from.current.as_ref() == Some(&session.id),
        busy_with: owner.busy_with,
        others,
        agent_name: name,
        ..PastSessionItem::default()
    }
}

/// The last conversations, and the character of the very last one.
pub(crate) fn recent_conversations(
    sessions: &[Session],
    sources: &PickerSources,
) -> (Vec<RecentConversation>, Option<String>) {
    let mut latest: Vec<&Session> = sessions.iter().filter(|s| !s.archived).collect();
    // Pinned ones come first in the list, but here it is about where the user left off.
    latest.sort_by(|a, b| b.updated_at.cmp(&a.updated_at));
    let character = latest
        .first()
        .and_then(|s| SessionOwner::find(s, sources).character)
        .map(|c| c.config.id.clone());
    let recent = latest
        .into_iter()
        .take(MAX_RECENT)
        .map(|s| {
            let owner = SessionOwner::find(s, sources);
            let status = match owner.in_use {
                SessionUse::Free => s
                    .updated_at
                    .as_deref()
                    .and_then(format_relative_age)
                    .unwrap_or_else(|| "recent".to_string()),
                SessionUse::Active { background: true } => "In background".to_string(),
                SessionUse::Active { background: false } => "Open".to_string(),
                SessionUse::Busy { .. } => "Busy elsewhere".to_string(),
            };
            RecentConversation {
                session_id: s.id.clone(),
                title: display_title(s),
                character: owner.name(s),
                color_hex: owner
                    .character
                    .map_or_else(String::new, |c| c.config.color.clone()),
                avatar: owner.character.and_then(cached_avatar),
                status,
                busy: matches!(owner.in_use, SessionUse::Busy { .. }),
            }
        })
        .collect();
    (recent, character)
}

#[cfg(test)]
#[path = "history_rows_tests.rs"]
mod tests;
