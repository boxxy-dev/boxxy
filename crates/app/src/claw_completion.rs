//! Loads what the composer suggests: files of the pane's folder and past conversations.

use std::future::Future;
use std::rc::Rc;
use std::time::{Duration, Instant};

use boxxy_claw_protocol::characters::{CharacterInfo, resolve_character};
use boxxy_claw_ui::SessionUse;
use boxxy_claw_ui::character_style::{
    cached_avatar, character_images_revision, format_relative_age, prettify_character_name,
    resolve_character_display_name,
};
use boxxy_claw_widget::{
    ClawInputHost, CompletionSource, ResumeSessionSummary, msgbar::file_index,
};
use boxxy_db::models::Session;
use boxxy_terminal::PickerSources;

use crate::live::LiveSession;
use crate::live_claw::ClawUpdate;
use crate::live_history::purge_deleted;

/// Older lists of conversations are read again while they are in use.
const SESSIONS_TTL: Duration = Duration::from_secs(2);
/// More than anyone looks through, and still quick to read.
pub(crate) const MAX_SESSIONS: i64 = 1_000;
/// Conversations that `/resume` suggests.
const MAX_SUGGESTED: usize = 50;

/// The last conversations, as every composer suggests them.
#[derive(Default)]
pub(crate) struct ResumeSessions {
    read_at: Option<Instant>,
    reading: bool,
    /// Counts requests, so that only the answer to the last one is kept.
    requested: u64,
    /// The request that `sessions` answers.
    listed: u64,
    sessions: Vec<Session>,
    rows: Rc<[ResumeSessionSummary]>,
    /// What `rows` was built from.
    sources: Option<PickerSources>,
}

impl ResumeSessions {
    pub(crate) fn sessions(&self) -> &[Session] {
        &self.sessions
    }

    /// Changes with every new list.
    pub(crate) const fn revision(&self) -> u64 {
        self.listed
    }

    /// Shows `sessions` without reading the database.
    pub(crate) fn preload(&mut self, sessions: Vec<Session>) {
        self.read_at = Some(Instant::now());
        self.requested += 1;
        self.listed = self.requested;
        self.sessions = sessions;
    }

    fn rows(&mut self, sources: &PickerSources) -> Rc<[ResumeSessionSummary]> {
        if !self.sources.as_ref().is_some_and(|s| s.is_same(sources)) {
            let sessions = self.sessions.iter().filter(|s| !s.archived);
            self.rows = sessions
                .take(MAX_SUGGESTED)
                .map(|s| summary(s, sources))
                .collect();
            self.sources = Some(sources.clone());
        }
        self.rows.clone()
    }
}

/// Whose conversation this is, and whether that character is free to continue it.
pub(crate) struct SessionOwner<'a> {
    pub character: Option<&'a CharacterInfo>,
    pub in_use: SessionUse,
    /// The conversation that keeps the character busy.
    pub busy_with: Option<String>,
}

impl<'a> SessionOwner<'a> {
    pub(crate) fn find(session: &Session, sources: &'a PickerSources) -> Self {
        let agent = session.agent_name.as_deref().unwrap_or_default();
        let character = resolve_character(
            &sources.catalog,
            &session.character_id,
            &[&session.character_display_name, agent, &session.name],
        );
        let claim = character.and_then(|c| {
            let mut claims = sources.claims.iter();
            claims.find(|claim| claim.character_id == c.config.id)
        });
        let in_use = claim.map_or(SessionUse::Free, |claim| {
            let background = claim.owner_bus_name.is_empty();
            if claim.session_id == session.id {
                SessionUse::Active { background }
            } else {
                SessionUse::Busy { background }
            }
        });
        let busy_with = claim
            .filter(|_| matches!(in_use, SessionUse::Busy { .. }))
            .map(|claim| claim.session_id.clone())
            .filter(|id| !id.is_empty());
        Self {
            character,
            in_use,
            busy_with,
        }
    }

    pub(crate) fn name(&self, session: &Session) -> String {
        if let Some(character) = self.character {
            return resolve_character_display_name(character);
        }
        let agent = session.agent_name.as_deref().unwrap_or_default();
        match (session.character_display_name.as_str(), agent) {
            ("", "") => "AI Agent".to_string(),
            ("", agent) => prettify_character_name(agent),
            (name, _) => prettify_character_name(name),
        }
    }
}

fn summary(session: &Session, sources: &PickerSources) -> ResumeSessionSummary {
    let owner = SessionOwner::find(session, sources);
    let status = match owner.in_use {
        SessionUse::Free => session
            .updated_at
            .as_deref()
            .and_then(format_relative_age)
            .unwrap_or_else(|| "unknown".to_string()),
        SessionUse::Active { background: true } => "Active in Background".to_string(),
        SessionUse::Active { background: false } => "Active in Tab".to_string(),
        SessionUse::Busy { background: true } => "In Background".to_string(),
        SessionUse::Busy { background: false } => "In Use".to_string(),
    };
    let title = session.title.as_deref().unwrap_or_default().trim();
    ResumeSessionSummary {
        session_id: session.id.clone(),
        title: if title.is_empty() {
            "Untitled Session".to_string()
        } else {
            title.to_string()
        },
        messages: session.message_count,
        status,
        agent_name: owner.name(session),
        color_hex: owner.character.map(|c| c.config.color.clone()),
        avatar: owner.character.and_then(cached_avatar),
        pinned: session.pinned,
        unavailable: matches!(owner.in_use, SessionUse::Busy { .. }),
    }
}

impl LiveSession {
    /// Brings a pane's completion context up to date before its composer uses it.
    pub(crate) fn refresh_completion_context(&self, pane_id: &str) {
        let sources = PickerSources::current(character_images_revision());
        let sessions = self.resume_sessions.borrow_mut().rows(&sources);
        if let Some(pane) = self.window.borrow_mut().pane_mut(pane_id) {
            pane.refresh_completions(&sources, sessions);
        }
    }

    /// Loads what the suggestions at the caret need, unless it is fresh.
    pub(crate) fn load_completions(&self, inputs: &ClawInputHost, pane_id: &str) {
        let source = self.ask_source(inputs, pane_id).unwrap_or_else(|| {
            let win = self.window.borrow();
            let msgbar = win
                .pane(pane_id)
                .and_then(|p| p.aux.as_ref())
                .map(|a| &a.claw_overlay.msgbar);
            let input = inputs.get(pane_id);
            msgbar
                .zip(input)
                .and_then(|(m, i)| m.completion_source(&i.composer))
        });
        match source {
            Some(CompletionSource::Files(root)) => {
                let updates = self.updates();
                file_index::refresh(root, move || updates.claw(ClawUpdate::FilesListed));
            }
            Some(CompletionSource::Sessions) => self.read_sessions(),
            None => {}
        }
    }

    pub(crate) fn read_sessions(&self) {
        {
            let resume = self.resume_sessions.borrow();
            let fresh = resume.read_at.is_some_and(|at| at.elapsed() < SESSIONS_TTL);
            if fresh || resume.reading {
                return;
            }
        }
        boxxy_sys_utils::runtime().spawn(self.relist_sessions());
    }

    /// Lists past conversations when awaited. Lists that were asked for earlier no longer count.
    pub(crate) fn relist_sessions(&self) -> impl Future<Output = ()> + Send + 'static {
        let request = {
            let mut resume = self.resume_sessions.borrow_mut();
            resume.reading = true;
            resume.requested += 1;
            resume.requested
        };
        let updates = self.updates();
        async move {
            if let Err(err) = purge_deleted().await {
                log::warn!("Failed to delete past conversations: {err:#}");
            }
            let sessions = async {
                let db = boxxy_db::Db::new().await?;
                boxxy_db::store::Store::new(db.pool())
                    .get_all_conversations(MAX_SESSIONS)
                    .await
            };
            let sessions = sessions.await.unwrap_or_else(|err| {
                log::warn!("Failed to list past conversations: {err:#}");
                Vec::new()
            });
            updates.claw(ClawUpdate::SessionsListed { request, sessions });
        }
    }

    pub(crate) fn sessions_listed(
        &self,
        inputs: &ClawInputHost,
        request: u64,
        sessions: Vec<Session>,
    ) {
        {
            let mut resume = self.resume_sessions.borrow_mut();
            if resume.requested != request {
                return;
            }
            *resume = ResumeSessions {
                read_at: Some(Instant::now()),
                requested: request,
                listed: request,
                sessions,
                ..ResumeSessions::default()
            };
        }
        self.completions_loaded(inputs);
    }

    /// Shows newly loaded suggestions in the composer that is being typed in. They are looked up
    /// by what it says now, so results for an older text or folder do not show.
    pub(crate) fn completions_loaded(&self, inputs: &ClawInputHost) {
        let focused = self.window.borrow().active_tab().and_then(|t| {
            let id = &t.terminal.active_pane_id;
            let input = inputs.get(id)?;
            (input.composer.focused || input.ask.focused).then(|| (id.clone(), input))
        });
        let Some((pane_id, input)) = focused else {
            return;
        };
        self.refresh_completion_context(&pane_id);
        if let Some(aux) = self
            .window
            .borrow_mut()
            .pane_mut(&pane_id)
            .and_then(|p| p.aux.as_mut())
        {
            let overlay = &mut aux.claw_overlay;
            overlay.msgbar.completions_loaded(&input.composer);
            let cwd = &overlay.msgbar.completion_ctx.cwd;
            overlay.btw.ask.files_loaded(&input.ask, cwd);
        }
    }
}
