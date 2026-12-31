//! The history of conversations: which of them the sidebar and the first screen of the drawer list,
//! the search through them, and the changes that the user makes to them.

#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use boxxy_ai_core::AiCredentials;
use boxxy_claw_protocol::PersistentClawRow;
use boxxy_claw_ui::character_style::{character_images_revision, format_relative_age};
use boxxy_claw_ui::{
    HistoryFilter, HistoryState, PastSessionAction, PastSessionItem, SessionStatus, SidebarAction,
};
use boxxy_command_palette::{CommandItem, CommandPaletteState};
use boxxy_db::Db;
use boxxy_db::models::ConversationMatch;
use boxxy_db::store::Store;
use boxxy_settings::Settings;
use boxxy_terminal::PickerSources;
use boxxy_window::SidebarTab;
use rune::Tx;

use crate::claw_completion::{MAX_SESSIONS, SessionOwner};
use crate::history_rows::{
    RowSources, display_title, history_rows, recent_conversations, short_dir, title_of,
};
use crate::live::LiveSession;
use crate::live_claw::ClawUpdate;
use crate::live_converse::Converse;
use crate::live_sidebar::SidebarUpdate;

const MAX_IN_PALETTE: usize = 100;
/// Messages are searched once the user stops typing for this long.
const SEARCH_DELAY: Duration = Duration::from_millis(150);
const MAX_FOUND: i64 = 200;
/// Deleted conversations are really gone after this, which is longer than their toast shows.
const UNDO_SECS: u32 = 60;
const TITLE_TIMEOUT: Duration = Duration::from_secs(60);
/// How much of a conversation the model reads to name it.
const TITLE_CONTEXT_CHARS: usize = 6_000;
const TITLE_PROMPT: &str = "You are a conversation title generator. Summarize what the conversation is about in 3 to 6 words. MUST BE UNDER 40 CHARACTERS. Output ONLY the raw title, no quotes, no punctuation. Capitalize it like a title.";

pub(crate) const SEARCH_KEY: &str = "history-search";

/// What the lists of conversations are built from besides the conversations.
#[derive(Default)]
pub(crate) struct HistorySync {
    /// What the first screen of each pane shows.
    recents: HashMap<String, (u64, PickerSources)>,
    search: TextSearch,
    /// Something was said or named, so the list must be read again.
    pub(crate) stale: bool,
    /// Boxxy was started to go on with the last conversation.
    pub(crate) continue_at_start: bool,
    /// What the Command Palette lists, by the revision of the list, while it is open.
    in_palette: Option<u64>,
}

/// The search through what was said.
#[derive(Default)]
struct TextSearch {
    asked: String,
    /// Counts searches, so that only the last one runs.
    latest: Arc<AtomicU64>,
    hits: Vec<ConversationMatch>,
    revision: u64,
}

/// An edit of a past conversation.
pub(crate) enum SessionChange {
    Pin(String, bool),
    Rename(String, String),
    Archive(String, bool),
    Trash(String, bool),
}

impl SessionChange {
    async fn save(self) -> anyhow::Result<()> {
        let db = Db::new().await?;
        let store = Store::new(db.pool());
        match self {
            Self::Pin(id, pinned) => store.set_session_pinned(&id, pinned).await,
            Self::Rename(id, title) => store.rename_session_title(&id, &title).await,
            Self::Archive(id, archived) => store.set_session_archived(&id, archived).await,
            Self::Trash(id, trashed) => store.set_session_trashed(&id, trashed).await,
        }
    }
}

impl LiveSession {
    /// What the rows of the sidebar are built from now. Starts a search if there is a new one.
    pub(crate) fn row_sources(
        &self,
        filter: &HistoryFilter,
        open: Vec<(String, Option<SessionStatus>)>,
        current: Option<String>,
        pane_id: &str,
        sources: &PickerSources,
    ) -> RowSources {
        self.search_messages(filter.query.trim());
        RowSources {
            revision: self.resume_sessions.borrow().revision(),
            sources: sources.clone(),
            filter: filter.clone(),
            found: self.history.borrow().search.revision,
            open,
            current,
            pane_id: pane_id.to_string(),
        }
    }

    pub(crate) fn build_history(&self, from: &RowSources) -> (Vec<PastSessionItem>, HistoryState) {
        history_rows(
            self.resume_sessions.borrow().sessions(),
            from,
            &self.history.borrow().search.hits,
        )
    }

    /// Looks for `query` in what was said, unless that was the last thing looked for.
    fn search_messages(&self, query: &str) {
        let search = &mut self.history.borrow_mut().search;
        if search.asked == query {
            return;
        }
        search.asked = query.to_string();
        // Until the answer comes, those that still match stay.
        let words = query.to_lowercase();
        search
            .hits
            .retain(|hit| !words.is_empty() && hit.excerpt.to_lowercase().contains(&words));
        search.revision += 1;
        let id = search.latest.fetch_add(1, Ordering::Relaxed) + 1;
        if query.chars().count() < 2 {
            return;
        }
        let (query, latest, updates) = (query.to_string(), search.latest.clone(), self.updates());
        boxxy_sys_utils::runtime().spawn(async move {
            tokio::time::sleep(SEARCH_DELAY).await;
            if latest.load(Ordering::Relaxed) != id {
                return;
            }
            let hits = async {
                let db = Db::new().await?;
                Store::new(db.pool())
                    .search_conversations(&query, MAX_FOUND)
                    .await
            };
            match hits.await {
                Ok(hits) => {
                    updates.claw(ClawUpdate::Sidebar(SidebarUpdate::Found { query, hits }));
                }
                Err(err) => log::warn!("Failed to search conversations: {err:#}"),
            }
        });
    }

    pub(crate) fn messages_found(&self, query: &str, hits: Vec<ConversationMatch>) {
        let search = &mut self.history.borrow_mut().search;
        if search.asked == query {
            search.hits = hits;
            search.revision += 1;
        }
    }

    /// Offers the last conversations in every drawer that shows the characters.
    /// Returns `true` when one changed.
    pub(crate) fn sync_recent_conversations(&self) -> bool {
        let panes: Vec<String> = {
            let win = self.window.borrow();
            let panes = win.tabs.iter().flat_map(|t| t.terminal.panes.values());
            panes
                .filter(|p| p.shows_claw_picker())
                .map(|p| p.id.clone())
                .collect()
        };
        let is_new = {
            let recents = &mut self.history.borrow_mut().recents;
            recents.retain(|id, _| panes.contains(id));
            panes.iter().any(|pane| !recents.contains_key(pane))
        };
        if panes.is_empty() {
            return false;
        }
        if is_new {
            self.read_sessions();
        }
        let sources = PickerSources::current(character_images_revision());
        let revision = self.resume_sessions.borrow().revision();
        let mut changed = false;
        for pane_id in panes {
            {
                let recents = &mut self.history.borrow_mut().recents;
                let same = recents
                    .get(&pane_id)
                    .is_some_and(|(read, from)| *read == revision && from.is_same(&sources));
                if same {
                    continue;
                }
                recents.insert(pane_id.clone(), (revision, sources.clone()));
            }
            let resume = self.resume_sessions.borrow();
            let has_history = resume.sessions().iter().any(|s| !s.archived);
            let (recent, character) = recent_conversations(resume.sessions(), &sources);
            if let Some(pane) = self.window.borrow_mut().pane_mut(&pane_id) {
                pane.show_recent_conversations(recent, character.as_deref(), has_history);
                changed = true;
            }
        }
        changed
    }

    /// Lists the last conversations in the Command Palette while it is open.
    pub(crate) fn sync_palette_conversations(&self, palette: &mut CommandPaletteState) -> bool {
        if !palette.open {
            self.history.borrow_mut().in_palette = None;
            return false;
        }
        let shown = self.history.borrow().in_palette;
        if shown.is_none() {
            self.read_sessions();
        }
        let resume = self.resume_sessions.borrow();
        if shown == Some(resume.revision()) {
            return false;
        }
        self.history.borrow_mut().in_palette = Some(resume.revision());
        let sources = PickerSources::current(character_images_revision());
        let sessions = resume.sessions().iter().filter(|s| !s.archived);
        let commands = sessions.take(MAX_IN_PALETTE).map(|s| {
            let folder = s.last_cwd.as_deref().map_or_default(short_dir);
            let age = s.updated_at.as_deref().and_then(format_relative_age);
            let name = SessionOwner::find(s, &sources).name(s);
            let parts = [name, age.unwrap_or_default(), folder];
            let parts: Vec<String> = parts.into_iter().filter(|p| !p.is_empty()).collect();
            CommandItem::conversation(display_title(s), parts.join(" • "), &s.id)
        });
        palette.set_conversations(commands.collect());
        true
    }

    /// Looks for the last conversation, to go on with it. Without one, a new one starts in `cwd`.
    pub(crate) fn continue_last(&self, cwd: Option<String>, at_start: bool) {
        let cwd = cwd.unwrap_or_default();
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn(async move {
            let session_id = last_session().await.unwrap_or_else(|err| {
                log::warn!("Failed to find the last conversation: {err:#}");
                None
            });
            updates.claw(ClawUpdate::Sidebar(SidebarUpdate::ContinueLast {
                session_id,
                cwd,
                at_start,
            }));
        });
    }

    pub(crate) fn last_found(
        &self,
        session_id: Option<String>,
        cwd: String,
        at_start: bool,
        tx: &mut Tx,
    ) {
        let Some(session_id) = session_id else {
            self.converse(Converse::Choose, cwd, at_start, tx);
            self.notify("No conversations yet".to_string(), None);
            return;
        };
        let mut claims = PickerSources::current(0).claims.to_vec();
        claims.retain(|claim| claim.session_id == session_id);
        if claims.is_empty() {
            let with = Converse::Session {
                session_id,
                character_id: None,
            };
            self.converse(with, cwd, at_start, tx);
        } else {
            self.go_on_with(session_id, None, tx);
        }
    }

    /// Opens the sidebar on the conversations, with the keyboard in their search.
    pub(crate) fn show_history(&self, tx: &mut Tx) {
        let mut win = self.window.borrow_mut();
        win.sidebar_open = true;
        win.sidebar_tab = SidebarTab::Claw;
        win.claw_sidebar.history_open = true;
        tx.focus(SEARCH_KEY, true);
    }

    /// Opens the menu of a conversation in the sidebar, with the characters that are free.
    pub(crate) fn choose_character(&self, id: String, tx: &mut Tx) {
        self.show_history(tx);
        self.window
            .borrow_mut()
            .claw_sidebar
            .history
            .filter
            .archived = false;
        // An open menu keeps the rows as they are, so they must be there first.
        self.fill_claw_sidebar();
        let sidebar = &mut self.window.borrow_mut().claw_sidebar;
        if sidebar.past_sessions.iter().any(|s| s.session_id == id) {
            let action = SidebarAction::PastSession(PastSessionAction::Choose(id));
            sidebar.apply_action(action, chrono::Utc::now());
        }
    }

    /// Changes a conversation in the database, then lists them all again.
    pub(crate) fn change_session(&self, change: SessionChange) {
        let purge = matches!(change, SessionChange::Trash(_, true));
        let list = self.relist_sessions();
        boxxy_sys_utils::runtime().spawn(async move {
            if let Err(err) = change.save().await {
                log::warn!("Failed to change a past conversation: {err:#}");
            }
            list.await;
            if purge {
                // A little longer, because the database counts whole seconds.
                tokio::time::sleep(Duration::from_secs(u64::from(UNDO_SECS) + 2)).await;
                if let Err(err) = purge_deleted().await {
                    log::warn!("Failed to delete a past conversation: {err:#}");
                }
            }
        });
    }

    /// Hides a conversation and offers to bring it back.
    pub(crate) fn delete_session(&self, id: String) {
        let title = {
            let resume = self.resume_sessions.borrow();
            let session = resume.sessions().iter().find(|s| s.id == id);
            session.map_or("", title_of).to_string()
        };
        let title = if title.is_empty() {
            "Untitled Session".to_string()
        } else {
            title
        };
        let toasts = &mut self.window.borrow_mut().toast_region;
        toasts.push_deleted(id.clone(), title);
        self.change_session(SessionChange::Trash(id, true));
    }

    /// Opens a new tab in the conversation's folder and goes on with it there.
    pub(crate) fn open_session_in_tab(&self, session_id: String, character_id: Option<String>) {
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn(async move {
            let cwd = session_folder(&session_id).await;
            updates.claw(ClawUpdate::Sidebar(SidebarUpdate::OpenInTab {
                session_id,
                character_id,
                cwd,
            }));
        });
    }

    /// Lets the model name the conversation again.
    pub(crate) fn regenerate_title(&self, id: String) {
        let list = self.relist_sessions();
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn(async move {
            match tokio::time::timeout(TITLE_TIMEOUT, name_session(&id)).await {
                Ok(Ok(())) => {}
                Ok(Err(err)) => updates.send(title_failed(format!("{err:#}"))),
                Err(_) => updates.send(title_failed("The model took too long.".to_string())),
            }
            list.await;
        });
    }
}

fn title_failed(body: String) -> crate::live::LiveEvent {
    crate::live::LiveEvent::Notice {
        title: "Could not find a new title".to_string(),
        body: Some(body),
    }
}

/// The last conversation of all.
async fn last_session() -> anyhow::Result<Option<String>> {
    let db = Db::new().await?;
    let sessions = Store::new(db.pool())
        .get_all_conversations(MAX_SESSIONS)
        .await?;
    Ok(sessions
        .into_iter()
        .filter(|s| !s.archived)
        .max_by(|a, b| a.updated_at.cmp(&b.updated_at))
        .map(|s| s.id))
}

/// Deletes for good what can no longer be brought back.
pub(crate) async fn purge_deleted() -> anyhow::Result<u64> {
    let db = Db::new().await?;
    Store::new(db.pool())
        .purge_trashed_sessions(UNDO_SECS)
        .await
}

/// The folder a conversation was in, if it still exists.
async fn session_folder(id: &str) -> Option<String> {
    let db = Db::new().await.ok()?;
    let session = Store::new(db.pool()).get_session(id).await.ok()??;
    let dir = session.last_cwd.filter(|dir| !dir.is_empty())?;
    let is_dir = tokio::fs::metadata(&dir).await.is_ok_and(|m| m.is_dir());
    is_dir.then_some(dir)
}

async fn name_session(id: &str) -> anyhow::Result<()> {
    let db = Db::new().await?;
    let store = Store::new(db.pool());
    let mut said = String::new();
    for event in store.get_claw_events(id).await? {
        let (who, text) = match serde_json::from_str(&event) {
            Ok(PersistentClawRow::User { content, .. }) => ("User", content),
            Ok(PersistentClawRow::Diagnosis { content, .. }) => ("Assistant", content),
            _ => continue,
        };
        let text: String = text.chars().take(800).collect();
        said.push_str(&format!("{who}: {text}\n\n"));
        if said.len() > TITLE_CONTEXT_CHARS {
            break;
        }
    }
    anyhow::ensure!(!said.is_empty(), "Nothing was said in this conversation.");

    let settings = Settings::load();
    let creds = AiCredentials::new(
        settings.get_effective_api_keys(),
        settings.ollama_base_url.clone(),
    )
    .with_llama_cpp_url(settings.llama_cpp_base_url.clone())
    .with_custom_endpoints(settings.openai_compatible_endpoints.clone());
    let model = settings
        .effective_memory_model()
        .or_else(|| settings.claw_model.clone());
    let agent = boxxy_ai_core::create_agent(&model, &creds, TITLE_PROMPT);
    let (answer, ..) = agent.prompt(&said).await?;
    let title = answer.trim().trim_matches(['"', '\'']).trim();
    anyhow::ensure!(!title.is_empty(), "The model gave no title.");
    store.rename_session_title(id, title).await
}
