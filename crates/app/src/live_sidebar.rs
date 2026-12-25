//! Fills the Claw sidebar from the active pane, the settings and the database, and carries out
//! what is pressed in it.

#![forbid(unsafe_code)]

use std::future::Future;
use std::rc::Rc;
use std::sync::Arc;

use boxxy_claw_protocol::characters::{
    CharacterClaim, CharacterInfo, INCOGNITO_COLOR, INCOGNITO_DISPLAY_NAME, INCOGNITO_DUTIES,
    MCP_STATUS_CACHE, find_available_characters_in, find_character_exact, is_incognito_character,
    subscribe_mcp_status_changes, update_mcp_status_cache,
};
use boxxy_claw_protocol::{ClawMessage, SessionUsage, format_currency_amount};
use boxxy_claw_ui::character_style::{
    Speaker, cached_avatar, cached_portrait, character_images_revision, format_relative_age,
};
use boxxy_claw_ui::{
    CommandAction, McpServerRow, OtherCharacter, PastSessionAction, PastSessionItem, SidebarAction,
    SidebarAgent, SidebarModels, TaskAction, has_running_command, has_running_task,
    prettify_character_name, resolve_character_display_name,
};
use boxxy_db::Db;
use boxxy_db::models::Session;
use boxxy_db::store::Store;
use boxxy_settings::{Currency, Settings};
use boxxy_terminal::{ClawEffect, PaneState, PickerSources, try_get_agent};
use boxxy_window::{AppWindowState, SidebarTab};
use rune::{Tx, WakeKey};

use crate::claw_completion::SessionOwner;
use crate::live::LiveSession;
use crate::live_claw::ClawUpdate;

/// Counts down the reminders and counts up the running commands in the sidebar.
const WAKE_SIDEBAR_TASKS: WakeKey = WakeKey::new(0xB0CC_0603);

/// Results of the sidebar's background work.
pub(crate) enum SidebarUpdate {
    /// Remembered facts, or none when they could not be counted.
    Memories(Option<u64>),
    DreamStatus(&'static str),
    /// Exchange rates or MCP connections are newer.
    Refresh,
}

/// What the sidebar was last filled from.
#[derive(Default)]
pub(crate) struct SidebarSync {
    /// The pane it shows, while it is on screen.
    shown: Option<String>,
    /// The character registry when conversations were last read.
    #[allow(clippy::type_complexity)]
    listed: Option<(Arc<Vec<CharacterInfo>>, Arc<Vec<CharacterClaim>>)>,
    /// The conversations, and what their rows were built from.
    rows: Option<(u64, PickerSources)>,
    footer: Option<FooterSources>,
    /// The usage when memories were last counted.
    counted: Option<SessionUsage>,
    counting: bool,
    rates_requested: bool,
    pub(crate) tick_due: Option<f64>,
}

impl SidebarSync {
    /// Takes what the sidebar needs from the database as read.
    pub(crate) fn preload(&mut self, pane_id: String, sources: &PickerSources) {
        self.shown = Some(pane_id);
        self.listed = Some((sources.catalog.clone(), sources.claims.clone()));
        self.counting = true;
    }
}

#[derive(Clone)]
struct FooterSources {
    settings: Arc<Settings>,
    mcp: Arc<Vec<(String, bool)>>,
    character_id: String,
    web_search: bool,
}

impl FooterSources {
    fn is_same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.settings, &other.settings)
            && Arc::ptr_eq(&self.mcp, &other.mcp)
            && self.character_id == other.character_id
            && self.web_search == other.web_search
    }
}

/// An edit of a past conversation.
enum SessionChange {
    Pin(String, bool),
    Rename(String, String),
    Delete(String),
}

impl SessionChange {
    async fn save(self) -> anyhow::Result<()> {
        let db = Db::new().await?;
        let store = Store::new(db.pool());
        match self {
            Self::Pin(id, pinned) => store.set_session_pinned(&id, pinned).await,
            Self::Rename(id, title) => store.rename_session_title(&id, &title).await,
            Self::Delete(id) => store.delete_session(&id).await,
        }
    }
}

impl LiveSession {
    /// Brings the sidebar up to date while it shows. Returns `true` when it must redraw.
    pub(crate) fn sync_claw_sidebar(&self, now: f64, tx: &mut Tx) -> bool {
        let mut changed = self.fill_claw_sidebar();
        let win = self.window.borrow();
        let sync = &mut *self.sidebar.borrow_mut();
        let ticking = is_visible(&win)
            && win.claw_sidebar.agent.is_some()
            && (has_running_task(&win.claw_sidebar.tasks)
                || has_running_command(&win.claw_sidebar.commands));
        if !ticking {
            if sync.tick_due.take().is_some() {
                tx.cancel_wake(WAKE_SIDEBAR_TASKS);
            }
            return changed;
        }
        let due = match sync.tick_due {
            Some(due) if now < due => due,
            due => {
                changed |= due.is_some();
                now + 1.0
            }
        };
        sync.tick_due = Some(due);
        tx.wake_at_key(WAKE_SIDEBAR_TASKS, due);
        changed
    }

    pub(crate) fn fill_claw_sidebar(&self) -> bool {
        let mut win = self.window.borrow_mut();
        let sync = &mut *self.sidebar.borrow_mut();
        if !is_visible(&win) {
            if sync.shown.take().is_some() {
                win.claw_sidebar.menu = None;
            }
            return false;
        }
        let win = &mut *win;
        let Some(pane) = win
            .tabs
            .get(win.active_tab_idx)
            .and_then(|t| t.terminal.active_pane())
        else {
            return false;
        };
        let state = &mut win.claw_sidebar;
        let sources = PickerSources::current(character_images_revision());
        self.request_character_images(&sources);
        let mut changed = false;

        let was_shown = sync.shown.is_some();
        let switched = sync.shown.as_deref() != Some(pane.id.as_str());
        if switched {
            sync.shown = Some(pane.id.clone());
            changed = true;
        }
        if !was_shown {
            self.read_agent_status();
        }

        let agent = sidebar_agent(pane, &sources);
        let web_search = agent.as_ref().map_or_else(
            || sources.settings.web_search_on_by_default,
            |a| a.web_search,
        );
        let character_id = agent
            .as_ref()
            .map_or_else(String::new, |a| a.character_id.clone());
        let ended = state.agent.is_some() && agent.is_none();
        if !same_agent(state.agent.as_ref(), agent.as_ref()) {
            state.agent = agent;
            changed = true;
        }

        if state.agent.is_some() {
            state.menu = None;
            let claw = pane.claw.as_deref();
            let usage = claw.map_or_else(SessionUsage::default, |c| c.usage);
            let tasks = claw.map_or(&[][..], |c| &c.tasks);
            if state.tasks != tasks {
                state.tasks = tasks.to_vec();
                changed = true;
            }
            let commands = claw.map_or(&[][..], |c| &c.commands);
            if state.commands != commands {
                state.commands = commands.to_vec();
                changed = true;
            }
            let rules = claw
                .map(|c| &c.project_rules)
                .filter(|_| sources.settings.use_project_instructions);
            if rules.map_or(!state.project_rules.files.is_empty(), |r| {
                state.project_rules != *r
            }) {
                state.project_rules = rules.cloned().unwrap_or_default();
                changed = true;
            }
            let spent = spent(&usage, sources.settings.currency);
            if state.usage != usage || state.spent != spent {
                state.usage = usage;
                state.spent = spent;
                changed = true;
            }
            if (switched || sync.counted != Some(usage)) && !sync.counting {
                sync.counted = Some(usage);
                sync.counting = true;
                self.count_memories();
            }
        } else {
            state.tasks.clear();
            state.commands.clear();
            let registry = (sources.catalog.clone(), sources.claims.clone());
            let unread = sync.listed.as_ref().is_none_or(|(catalog, claims)| {
                !Arc::ptr_eq(catalog, &registry.0) || !Arc::ptr_eq(claims, &registry.1)
            });
            if switched || ended || unread {
                sync.listed = Some(registry);
                let list = self.relist_sessions();
                boxxy_sys_utils::runtime().spawn(list);
            }
            changed |= self.fill_past_sessions(sync, state, &sources);
        }

        let footer = FooterSources {
            settings: sources.settings.clone(),
            mcp: MCP_STATUS_CACHE.load_full(),
            character_id,
            web_search,
        };
        if !sync.footer.as_ref().is_some_and(|f| f.is_same(&footer)) {
            state.models = sidebar_models(&footer);
            state.mcp_servers = mcp_rows(&footer);
            if footer.settings.currency != Currency::Usd && !sync.rates_requested {
                sync.rates_requested = true;
                self.in_background(async {
                    boxxy_sys_utils::fetch_exchange_rates().await;
                    Some(SidebarUpdate::Refresh)
                });
            }
            sync.footer = Some(footer);
            changed = true;
        }
        changed
    }

    /// Rebuilds the rows when something in them changed. An open menu keeps them as they are.
    fn fill_past_sessions(
        &self,
        sync: &mut SidebarSync,
        state: &mut boxxy_claw_ui::ClawSidebarState,
        sources: &PickerSources,
    ) -> bool {
        let resume = self.resume_sessions.borrow();
        let same = sync
            .rows
            .as_ref()
            .is_some_and(|(read, s)| *read == resume.revision() && s.is_same(sources));
        if same || state.menu.is_some() {
            return false;
        }
        sync.rows = Some((resume.revision(), sources.clone()));
        state.past_sessions = past_session_rows(resume.sessions(), sources);
        true
    }

    /// Carries out what was pressed in the sidebar.
    pub(crate) fn handle_sidebar_action(&self, action: SidebarAction, tx: &mut Tx) {
        match action {
            SidebarAction::Task(action) => {
                // The agent answers with the new list.
                let msg = match action {
                    TaskAction::TogglePause(id) => ClawMessage::TogglePauseTask { task_id: id },
                    TaskAction::Dismiss(id) => ClawMessage::CancelTask { task_id: id },
                    TaskAction::DismissAll => ClawMessage::CancelAllTasks,
                };
                if let Some(pane_id) = self.active_pane_id() {
                    self.run_claw_effect(&pane_id, ClawEffect::Post(msg), tx);
                }
            }
            SidebarAction::Command(action) => {
                let msg = match action {
                    CommandAction::Stop(id) => ClawMessage::StopCommand { command_id: id },
                    CommandAction::Dismiss(id) => ClawMessage::DismissCommand { command_id: id },
                };
                if let Some(pane_id) = self.active_pane_id() {
                    self.run_claw_effect(&pane_id, ClawEffect::Post(msg), tx);
                }
            }
            SidebarAction::PastSession(action) => {
                self.window.borrow_mut().claw_sidebar.apply_action(
                    SidebarAction::PastSession(action.clone()),
                    chrono::Utc::now(),
                );
                self.handle_past_session(action, tx);
            }
            SidebarAction::OpenProjectRule(path) => {
                if let Err(e) = tx.open_path(&path) {
                    self.notify(format!("Could not open {path}"), Some(e.to_string()));
                }
            }
            // The window opens these.
            SidebarAction::OpenModelSelection
            | SidebarAction::OpenDreamsModelSelection
            | SidebarAction::OpenMcpSettings => {}
        }
    }

    fn handle_past_session(&self, action: PastSessionAction, tx: &mut Tx) {
        match action {
            PastSessionAction::Resume(id) => self.resume_past_session(&id, None, tx),
            PastSessionAction::ContinueWith {
                session_id,
                character_id,
            } => self.resume_past_session(&session_id, Some(character_id), tx),
            PastSessionAction::SetPinned { session_id, pinned } => {
                self.change_session(SessionChange::Pin(session_id, pinned));
            }
            PastSessionAction::Rename { session_id, title } => {
                self.change_session(SessionChange::Rename(session_id, title));
            }
            PastSessionAction::Delete(id) => self.change_session(SessionChange::Delete(id)),
            PastSessionAction::OpenMenu(_)
            | PastSessionAction::CloseMenu
            | PastSessionAction::ToggleRename
            | PastSessionAction::ToggleCharacters => {}
        }
    }

    fn resume_past_session(&self, id: &str, character_id: Option<String>, tx: &mut Tx) {
        if let Some(pane_id) = self.active_pane_id() {
            self.with_claw_pane(&pane_id, tx, |pane| {
                pane.resume_claw_session(id, character_id)
            });
        }
    }

    pub(crate) fn active_pane_id(&self) -> Option<String> {
        let win = self.window.borrow();
        Some(win.active_tab()?.terminal.active_pane_id.clone())
    }

    /// Changes a conversation in the database, then lists them all again.
    fn change_session(&self, change: SessionChange) {
        let list = self.relist_sessions();
        boxxy_sys_utils::runtime().spawn(async move {
            if let Err(err) = change.save().await {
                log::warn!("Failed to change a past conversation: {err:#}");
            }
            list.await;
        });
    }

    pub(crate) fn sidebar_updated(&self, update: SidebarUpdate) {
        let mut win = self.window.borrow_mut();
        let sync = &mut *self.sidebar.borrow_mut();
        match update {
            SidebarUpdate::Memories(count) => {
                sync.counting = false;
                if let Some(count) = count {
                    win.claw_sidebar.memories = count;
                }
            }
            SidebarUpdate::DreamStatus(status) => win.claw_sidebar.dream_status = status,
            SidebarUpdate::Refresh => {}
        }
    }

    fn in_background(&self, work: impl Future<Output = Option<SidebarUpdate>> + Send + 'static) {
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn(async move {
            if let Some(update) = work.await {
                updates.claw(ClawUpdate::Sidebar(update));
            }
        });
    }

    fn count_memories(&self) {
        self.in_background(async {
            let count = async {
                let db = Db::new().await?;
                Store::new(db.pool()).count_memories().await
            };
            let count = count.await.ok().and_then(|n| u64::try_from(n).ok());
            Some(SidebarUpdate::Memories(count))
        });
    }

    /// Asks the agent what it does in the background and which MCP servers answer.
    fn read_agent_status(&self) {
        self.in_background(async {
            let agent = try_get_agent().await.ok()?;
            if let Ok(statuses) = agent.get_mcp_statuses().await {
                update_mcp_status_cache(statuses);
            }
            let (status, on_battery) = agent.get_maintenance_status().await.ok()?;
            Some(SidebarUpdate::DreamStatus(dream_status(
                &status, on_battery,
            )))
        });
    }

    /// Wakes `poll` when an MCP server connects or drops.
    pub(crate) fn watch_mcp(&self) {
        let mut changes = subscribe_mcp_status_changes();
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn(async move {
            while changes.changed().await.is_ok() {
                updates.claw(ClawUpdate::Sidebar(SidebarUpdate::Refresh));
            }
        });
    }
}

fn is_visible(win: &AppWindowState) -> bool {
    win.sidebar_open && win.sidebar_tab == SidebarTab::Claw && win.window_visible
}

fn dream_status(status: &str, on_battery: bool) -> &'static str {
    match status {
        "disabled" => "Disabled",
        "paused_on_battery" => "Paused (Battery)",
        "paused_ui_attached" if on_battery => "Standby (Battery)",
        "paused_ui_attached" => "Standby (UI Open)",
        "running" => "Consolidating…",
        _ => "Idle",
    }
}

fn spent(usage: &SessionUsage, currency: Currency) -> Option<String> {
    (usage.cost_usd.is_finite() && usage.cost_usd > 0.0).then(|| {
        format_currency_amount(currency.symbol(), usage.cost_usd * currency.rate_from_usd())
    })
}

/// Who the pane talks to, or none while past conversations show.
fn sidebar_agent(pane: &PaneState, sources: &PickerSources) -> Option<SidebarAgent> {
    if !pane.is_claw_active {
        return None;
    }
    let overlay = &pane.aux.as_deref()?.claw_overlay;
    let bar = &overlay.msgbar;
    let name = overlay.agent_name.as_deref().unwrap_or_default();
    if overlay.incognito || is_incognito_character(name) {
        return Some(SidebarAgent {
            speaker: Speaker {
                name: INCOGNITO_DISPLAY_NAME.to_string(),
                color_hex: INCOGNITO_COLOR.to_string(),
                avatar: None,
            },
            duties: INCOGNITO_DUTIES.to_string(),
            incognito: true,
            ..SidebarAgent::default()
        });
    }
    let id = overlay.picker.selected_id.as_deref().unwrap_or_default();
    let info = find_character_exact(&sources.catalog, id, &[name]);
    if info.is_none() && name.is_empty() {
        return None;
    }
    let agent = SidebarAgent {
        vibe: bar.is_vibe,
        sleep: bar.is_sleep,
        pinned: bar.is_pinned,
        web_search: bar.is_web_search,
        ..SidebarAgent::default()
    };
    Some(match info {
        Some(info) => SidebarAgent {
            character_id: info.config.id.clone(),
            speaker: Speaker {
                name: resolve_character_display_name(info),
                color_hex: info.config.color.clone(),
                avatar: cached_avatar(info),
            },
            duties: info.config.duties.clone(),
            portrait: cached_portrait(info),
            ..agent
        },
        None => SidebarAgent {
            speaker: Speaker {
                name: prettify_character_name(name),
                ..Speaker::default()
            },
            duties: "System-eccentric agentic control.".to_string(),
            ..agent
        },
    })
}

/// Pictures count as the same once they are there; the image revision redraws newer ones.
fn same_agent(a: Option<&SidebarAgent>, b: Option<&SidebarAgent>) -> bool {
    let parts = |a: &SidebarAgent| {
        (
            [
                a.character_id.clone(),
                a.speaker.name.clone(),
                a.speaker.color_hex.clone(),
                a.duties.clone(),
            ],
            [
                a.vibe,
                a.sleep,
                a.pinned,
                a.web_search,
                a.incognito,
                a.portrait.is_some(),
                a.speaker.avatar.is_some(),
            ],
        )
    };
    a.map(parts) == b.map(parts)
}

fn sidebar_models(sources: &FooterSources) -> SidebarModels {
    let settings = &sources.settings;
    let id = &sources.character_id;
    let not_set = || "Not Set".to_string();
    let model = settings.resolve_character_model(id);
    let search = if !settings.enable_web_search || !sources.web_search {
        "Off"
    } else if settings.use_native_search
        && model
            .as_ref()
            .is_some_and(boxxy_models::ModelProvider::supports_native_search)
    {
        "Native"
    } else if settings.get_effective_api_key("Tavily").trim().is_empty() {
        "Off"
    } else {
        "Tavily"
    };
    SidebarModels {
        claw: model.map_or_else(not_set, |m| {
            if settings.has_custom_character_model(id) {
                format!("{} (Custom)", m.format_label())
            } else {
                m.format_label()
            }
        }),
        dreams: settings
            .effective_memory_model()
            .map_or_else(not_set, |m| m.format_label()),
        search,
        broken: settings.default_model_broken_reason(),
    }
}

fn mcp_rows(sources: &FooterSources) -> Vec<McpServerRow> {
    let servers = sources.settings.mcp_servers.iter().filter(|s| s.enabled);
    servers
        .map(|server| McpServerRow {
            name: server.name.clone(),
            connected: sources
                .mcp
                .iter()
                .any(|(name, connected)| *name == server.name && *connected),
        })
        .collect()
}

fn past_session_rows(sessions: &[Session], sources: &PickerSources) -> Vec<PastSessionItem> {
    let free: Vec<OtherCharacter> =
        find_available_characters_in(&sources.catalog, &sources.claims, None)
            .into_iter()
            .filter(|c| !is_incognito_character(&c.config.id))
            .map(|c| OtherCharacter {
                id: c.config.id.clone(),
                name: resolve_character_display_name(c),
                color_hex: c.config.color.clone(),
                avatar: cached_avatar(c),
            })
            .collect();
    sessions
        .iter()
        .map(|session| {
            let owner = SessionOwner::find(session, sources);
            let current = owner
                .character
                .map_or(session.character_id.as_str(), |c| c.config.id.as_str());
            let others: Rc<[OtherCharacter]> =
                free.iter().filter(|c| c.id != current).cloned().collect();
            PastSessionItem {
                session_id: session.id.clone(),
                title: session.title.clone().unwrap_or_default(),
                agent_name: owner.name(session),
                color_hex: owner
                    .character
                    .map_or_else(String::new, |c| c.config.color.clone()),
                avatar: owner.character.and_then(cached_avatar),
                messages: session.message_count,
                age: session
                    .updated_at
                    .as_deref()
                    .and_then(format_relative_age)
                    .unwrap_or_else(|| "recent".to_string()),
                pinned: session.pinned,
                in_use: owner.in_use,
                others,
            }
        })
        .collect()
}
