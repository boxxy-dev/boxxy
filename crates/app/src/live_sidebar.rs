//! Fills the Claw sidebar from the active pane, the settings and the database, and carries out
//! what is pressed in it.

#![forbid(unsafe_code)]

use std::future::Future;
use std::sync::Arc;

use boxxy_claw_protocol::characters::{
    CLAIMS_CACHE, CharacterClaim, CharacterInfo, INCOGNITO_COLOR, INCOGNITO_DISPLAY_NAME,
    INCOGNITO_DUTIES, MCP_STATUS_CACHE, find_character_exact, is_incognito_character,
    subscribe_mcp_status_changes, update_mcp_status_cache,
};
use boxxy_claw_protocol::{ClawMessage, SessionUsage, format_currency_amount};
use boxxy_claw_ui::character_style::{
    Speaker, cached_avatar, cached_portrait, character_images_revision,
};
use boxxy_claw_ui::{
    CommandAction, McpServerRow, PastSessionAction, SidebarAction, SidebarAgent, SidebarModels,
    TaskAction, has_running_command, has_running_task, prettify_character_name,
    resolve_character_display_name,
};
use boxxy_core_toolbox::{
    TavilyProvider, check_opencode_search, opencode_search_enabled, opencode_search_revision,
};
use boxxy_db::Db;
use boxxy_db::models::ConversationMatch;
use boxxy_db::store::Store;
use boxxy_models::ModelProvider;
use boxxy_settings::{Currency, Settings};
use boxxy_terminal::{ClawEffect, PaneState, PickerSources, try_get_agent};
use boxxy_window::{AppWindowState, SidebarTab};
use rune::{Tx, WakeKey};

use crate::history_rows::{RowSources, open_sessions};
use crate::live::LiveSession;
use crate::live_claw::ClawUpdate;
use crate::live_converse::Converse;
use crate::live_history::SessionChange;

/// Counts down the reminders and counts up the running commands in the sidebar.
const WAKE_SIDEBAR_TASKS: WakeKey = WakeKey::new(0xB0CC_0603);

/// Results of the sidebar's background work.
pub(crate) enum SidebarUpdate {
    /// Remembered facts, or none when they could not be counted.
    Memories(Option<u64>),
    DreamStatus(&'static str),
    /// Exchange rates, MCP connections or what is known about `OpenCode` search are newer.
    Refresh,
    /// Conversations in which `query` was said.
    Found {
        query: String,
        hits: Vec<ConversationMatch>,
    },
    /// Go on with a conversation in a new tab, in its folder if that still exists.
    OpenInTab {
        session_id: String,
        character_id: Option<String>,
        cwd: Option<String>,
    },
    /// A copy of the conversation `from`, by its id, for the pane that showed it.
    Branched {
        pane_id: String,
        from: String,
        branch: Result<String, String>,
    },
    /// Go on with the last conversation. Without one, the characters show in `cwd`.
    ContinueLast {
        session_id: Option<String>,
        cwd: String,
        at_start: bool,
    },
}

/// What the sidebar was last filled from.
#[derive(Default)]
pub(crate) struct SidebarSync {
    /// The pane it shows, while it is on screen.
    shown: Option<String>,
    /// The character registry when conversations were last read.
    #[allow(clippy::type_complexity)]
    listed: Option<(Arc<Vec<CharacterInfo>>, Arc<Vec<CharacterClaim>>)>,
    /// The conversations were on show.
    history_shown: bool,
    /// What their rows were built from.
    rows: Option<RowSources>,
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
        self.history_shown = true;
    }
}

#[derive(Clone)]
struct FooterSources {
    settings: Arc<Settings>,
    mcp: Arc<Vec<(String, bool)>>,
    character_id: String,
    web_search: bool,
    /// Goes up when `OpenCode` search was turned on or off.
    opencode_search: u64,
}

impl FooterSources {
    fn is_same(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.settings, &other.settings)
            && Arc::ptr_eq(&self.mcp, &other.mcp)
            && self.character_id == other.character_id
            && self.web_search == other.web_search
            && self.opencode_search == other.opencode_search
    }
}

impl LiveSession {
    /// Brings the sidebar up to date while it shows. Returns `true` when it must redraw.
    pub(crate) fn sync_claw_sidebar(&self, now: f64, tx: &mut Tx) -> bool {
        let mut changed = self.fill_claw_sidebar();
        let win = self.window.borrow();
        let sync = &mut *self.sidebar.borrow_mut();
        let ticking = is_visible(&win)
            && !win.claw_sidebar.shows_history()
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
        let open = open_sessions(win);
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
        // A conversation starts with its character.
        if state.agent.is_none() && agent.is_some() {
            state.history_open = false;
        }
        if !same_agent(state.agent.as_ref(), agent.as_ref()) {
            state.agent = agent;
            changed = true;
        }

        if state.agent.is_some() {
            if !state.shows_history() {
                state.menu = None;
            }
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
        }

        let history_shown = state.shows_history();
        let opened = !std::mem::replace(&mut sync.history_shown, history_shown);
        if history_shown {
            let stale = std::mem::take(&mut self.history.borrow_mut().stale);
            let registry = (sources.catalog.clone(), sources.claims.clone());
            let unread = sync.listed.as_ref().is_none_or(|(catalog, claims)| {
                !Arc::ptr_eq(catalog, &registry.0) || !Arc::ptr_eq(claims, &registry.1)
            });
            if switched || ended || unread || (opened && was_shown) || stale {
                sync.listed = Some(registry);
                let list = self.relist_sessions();
                boxxy_sys_utils::runtime().spawn(list);
            }
            let current = pane.claw.as_ref().and_then(|c| c.session.id());
            let from = self.row_sources(
                &state.history.filter,
                open,
                current.map(str::to_string),
                &pane.id,
                &sources,
            );
            changed |= self.fill_history(sync, state, from);
        }

        let footer = FooterSources {
            settings: sources.settings,
            mcp: MCP_STATUS_CACHE.load_full(),
            character_id,
            web_search,
            opencode_search: opencode_search_revision(),
        };
        let footer_changed = !sync.footer.as_ref().is_some_and(|f| f.is_same(&footer));
        if switched || footer_changed {
            let model = footer
                .settings
                .resolve_character_model(&footer.character_id);
            if let Some(key) = opencode_search_key(&footer, model.as_ref()) {
                self.in_background(async move {
                    check_opencode_search(&key).await;
                    Some(SidebarUpdate::Refresh)
                });
            }
        }
        if footer_changed {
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
    fn fill_history(
        &self,
        sync: &mut SidebarSync,
        state: &mut boxxy_claw_ui::ClawSidebarState,
        from: RowSources,
    ) -> bool {
        if state.menu.is_some() || sync.rows.as_ref().is_some_and(|rows| rows.is_same(&from)) {
            return false;
        }
        (state.past_sessions, state.history) = self.build_history(&from);
        sync.rows = Some(from);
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
            SidebarAction::ShowHistory(_) => self
                .window
                .borrow_mut()
                .claw_sidebar
                .apply_action(action, chrono::Utc::now()),
            // The window opens these.
            SidebarAction::OpenModelSelection
            | SidebarAction::OpenDreamsModelSelection
            | SidebarAction::OpenMcpSettings => {}
        }
    }

    pub(crate) fn handle_past_session(&self, action: PastSessionAction, tx: &mut Tx) {
        match action {
            PastSessionAction::Resume(id) => self.go_on_with(id, None, tx),
            PastSessionAction::ContinueWith {
                session_id,
                character_id,
            } => self.go_on_with(session_id, Some(character_id), tx),
            PastSessionAction::SetPinned { session_id, pinned } => {
                // An open conversation keeps its own copy of the pin.
                self.post_to_session(&session_id, &ClawMessage::TogglePin(pinned), tx);
                self.change_session(SessionChange::Pin(session_id, pinned));
            }
            PastSessionAction::Rename { session_id, title } => {
                self.change_session(SessionChange::Rename(session_id, title));
            }
            PastSessionAction::SetArchived {
                session_id,
                archived,
            } => self.change_session(SessionChange::Archive(session_id, archived)),
            PastSessionAction::RegenerateTitle(id) => self.regenerate_title(id),
            PastSessionAction::Delete(id) => self.delete_session(id),
            PastSessionAction::Hover { .. }
            | PastSessionAction::OpenMenu(_)
            | PastSessionAction::Choose(_)
            | PastSessionAction::Search(_)
            | PastSessionAction::ShowArchived(_)
            | PastSessionAction::ShowMore
            | PastSessionAction::CloseMenu
            | PastSessionAction::ToggleRename
            | PastSessionAction::ToggleCharacters => {}
        }
    }

    /// Goes on with a conversation in the active pane, or goes to where it is open. A turn that is
    /// running in the pane is not interrupted, so then it gets a new tab.
    pub(crate) fn go_on_with(&self, id: String, character_id: Option<String>, tx: &mut Tx) {
        let Some(pane_id) = self.active_pane_id() else {
            return;
        };
        let (current, busy) = {
            let mut win = self.window.borrow_mut();
            win.claw_sidebar.history_open = false;
            let open = open_sessions(&win);
            let claw = win.pane(&pane_id).and_then(|p| p.claw.as_deref());
            let current = claw.and_then(|c| c.session.id()).map(str::to_string);
            let status = open.iter().find(|(id, _)| Some(id) == current.as_ref());
            (current, status.is_some_and(|(_, status)| status.is_some()))
        };
        if current.as_ref() == Some(&id) {
            self.with_claw_pane(&pane_id, tx, |pane| {
                pane.reveal_claw_drawer();
                Vec::new()
            });
            return;
        }
        let is_open = CLAIMS_CACHE.load().iter().any(|c| c.session_id == id);
        if busy && !is_open {
            self.open_session_in_tab(id, character_id);
            return;
        }
        self.with_claw_pane(&pane_id, tx, |pane| {
            pane.resume_claw_session(&id, character_id)
        });
    }

    /// Sends to a conversation if a pane of any window has it.
    fn post_to_session(&self, id: &str, msg: &ClawMessage, tx: &mut Tx) {
        let owner = CLAIMS_CACHE
            .load()
            .iter()
            .find(|c| c.session_id == id)
            .map(|c| c.holder_id.clone());
        let Some(pane_id) = owner else {
            return;
        };
        let live = self.window_of_pane(&pane_id);
        live.run_claw_effect(&pane_id, ClawEffect::Post(msg.clone()), tx);
    }

    pub(crate) fn active_pane_id(&self) -> Option<String> {
        let win = self.window.borrow();
        Some(win.active_tab()?.terminal.active_pane_id.clone())
    }

    pub(crate) fn sidebar_updated(&self, update: SidebarUpdate, tx: &mut Tx) {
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
            SidebarUpdate::Found { query, hits } => self.messages_found(&query, hits),
            SidebarUpdate::OpenInTab {
                session_id,
                character_id,
                cwd,
            } => {
                drop(win);
                let with = Converse::Session {
                    session_id,
                    character_id,
                };
                self.converse(with, cwd.unwrap_or_default(), false, tx);
            }
            SidebarUpdate::Branched {
                pane_id,
                from,
                branch,
            } => {
                drop(win);
                self.branched(&pane_id, &from, branch, tx);
            }
            SidebarUpdate::ContinueLast {
                session_id,
                cwd,
                at_start,
            } => {
                drop(win);
                self.last_found(session_id, cwd, at_start, tx);
            }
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

fn has_tavily_key(settings: &Settings) -> bool {
    !settings
        .get_effective_api_key(TavilyProvider::NAME)
        .is_empty()
}

/// The `OpenCode` key that would pay for searches, if its workspace allows them.
fn opencode_search_key(sources: &FooterSources, model: Option<&ModelProvider>) -> Option<String> {
    let settings = &sources.settings;
    settings
        .opencode_search_provider(model, sources.web_search, has_tavily_key(settings))
        .map(|provider| settings.get_effective_api_key(provider))
}

fn sidebar_models(sources: &FooterSources) -> SidebarModels {
    let settings = &sources.settings;
    let id = &sources.character_id;
    let not_set = || "Not Set".to_string();
    let model = settings.resolve_character_model(id);
    let has_tavily_key = has_tavily_key(settings);
    let opencode_search = opencode_search_key(sources, model.as_ref())
        .is_some_and(|key| opencode_search_enabled(&key));
    let search = settings
        .web_search_engine(
            model.as_ref(),
            sources.web_search,
            has_tavily_key,
            opencode_search,
        )
        .label();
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
