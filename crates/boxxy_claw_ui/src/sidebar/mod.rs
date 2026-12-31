//! The window's Claw sidebar: who the active pane talks to and its reminders, or the history of
//! conversations, above the models, context and MCP servers in use.

mod character;
pub mod commands;
pub mod history;
pub mod past_sessions;
mod rules;
pub mod tasks;

use boxxy_claw_protocol::{
    CommandInfo, IntervalPhase, IntervalSchedule, ProjectRuleFile, ProjectRules, PromptCache,
    ScheduledTask, SessionUsage, TaskStatus, TaskType, format_number_with_commas,
};
use boxxy_core_widgets::EditField;
use boxxy_themes::{BoxxyTokens, boxxy_tokens, type_scale};
use character::{hero_view, page_button};
use chrono::{DateTime, TimeDelta, Utc};
use commands::{CommandAction, commands_view};
use history::{HistoryState, history_header};
use past_sessions::{
    OtherCharacter, PastSessionAction, PastSessionItem, SessionGroup, SessionMenu, SessionStatus,
    SessionUse, past_sessions_view, session_card_view, session_menu_view,
};
use rune::{Align, El, Pixels, Tx, col, el, row, text};
use rune_kit::Kit;
use tasks::{TaskAction, tasks_section_view};
use uuid::Uuid;

use crate::character_style::Speaker;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SidebarAction {
    OpenModelSelection,
    OpenDreamsModelSelection,
    OpenMcpSettings,
    /// Open an instruction file, by its full path.
    OpenProjectRule(String),
    Task(TaskAction),
    Command(CommandAction),
    PastSession(PastSessionAction),
    /// Show the conversations instead of the character, or the character again.
    ShowHistory(bool),
}

/// The character the active pane talks to.
#[derive(Clone, Debug, Default)]
pub struct SidebarAgent {
    /// Empty for a private chat and for a character that no longer exists.
    pub character_id: String,
    pub speaker: Speaker,
    pub duties: String,
    pub portrait: Option<Pixels>,
    pub vibe: bool,
    pub sleep: bool,
    pub pinned: bool,
    pub web_search: bool,
    /// A private chat keeps no memories, tasks or switches.
    pub incognito: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SidebarModels {
    pub claw: String,
    pub dreams: String,
    pub search: &'static str,
    /// Why the default model cannot be used.
    pub broken: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct McpServerRow {
    pub name: String,
    pub connected: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ClawSidebarState {
    pub agent: Option<SidebarAgent>,
    pub memories: u64,
    pub tasks: Vec<ScheduledTask>,
    /// Commands in the background, oldest first.
    pub commands: Vec<CommandInfo>,
    pub usage: SessionUsage,
    pub project_rules: ProjectRules,
    /// What the conversation has cost, or `None` while it is free.
    pub spent: Option<String>,
    /// The user wants to see the conversations during one.
    pub history_open: bool,
    pub history: HistoryState,
    pub past_sessions: Vec<PastSessionItem>,
    pub menu: Option<SessionMenu>,
    /// The conversation below the pointer.
    pub hovered: Option<String>,
    pub models: SidebarModels,
    pub dream_status: &'static str,
    pub mcp_servers: Vec<McpServerRow>,
}

impl ClawSidebarState {
    /// Whether the list of conversations shows. Without a character there is nothing else.
    #[must_use]
    pub const fn shows_history(&self) -> bool {
        self.agent.is_none() || self.history_open
    }

    /// Applies what an action changes here. The app carries out the rest.
    pub fn apply_action(&mut self, action: SidebarAction, now: DateTime<Utc>) {
        match action {
            SidebarAction::Task(TaskAction::TogglePause(id)) => {
                if let Some(task) = self.tasks.iter_mut().find(|t| t.id == id) {
                    task.toggle_pause_at(now);
                }
            }
            SidebarAction::Task(TaskAction::Dismiss(id)) => self.tasks.retain(|t| t.id != id),
            SidebarAction::Task(TaskAction::DismissAll) => self.tasks.clear(),
            SidebarAction::PastSession(action) => self.apply_past_session(action),
            SidebarAction::ShowHistory(open) => {
                self.history_open = open;
                self.menu = None;
                self.hovered = None;
            }
            SidebarAction::Command(CommandAction::Dismiss(id)) => {
                self.commands.retain(|c| c.id != id);
            }
            // The list changes once the command is gone.
            SidebarAction::Command(CommandAction::Stop(_))
            | SidebarAction::OpenModelSelection
            | SidebarAction::OpenDreamsModelSelection
            | SidebarAction::OpenMcpSettings
            | SidebarAction::OpenProjectRule(_) => {}
        }
    }

    fn apply_past_session(&mut self, action: PastSessionAction) {
        match action {
            PastSessionAction::OpenMenu(session_id) => {
                self.menu = Some(SessionMenu {
                    session_id,
                    ..SessionMenu::default()
                });
                return;
            }
            PastSessionAction::Choose(session_id) => {
                self.menu = Some(SessionMenu {
                    session_id,
                    choosing_character: true,
                    ..SessionMenu::default()
                });
                return;
            }
            PastSessionAction::ToggleRename => {
                if let Some(menu) = &mut self.menu {
                    menu.renaming = !menu.renaming;
                }
                return;
            }
            PastSessionAction::ToggleCharacters => {
                if let Some(menu) = &mut self.menu {
                    menu.choosing_character = !menu.choosing_character;
                }
                return;
            }
            PastSessionAction::SetPinned { session_id, pinned } => {
                // An unpinned one stays in place until the app knows where it belongs.
                if let Some(item) = self.past_session_mut(&session_id) {
                    item.pinned = pinned;
                    if pinned && item.group != SessionGroup::Found {
                        item.group = item.group.min(SessionGroup::Pinned);
                    }
                }
                self.past_sessions.sort_by_key(|s| s.group);
            }
            PastSessionAction::Rename { session_id, title } => {
                if let Some(item) = self.past_session_mut(&session_id) {
                    item.title = title;
                }
            }
            PastSessionAction::Delete(id)
            | PastSessionAction::SetArchived { session_id: id, .. } => {
                self.past_sessions.retain(|s| s.session_id != id);
            }
            PastSessionAction::Search(query) => {
                self.history.filter.query = query;
                self.history.filter.pages = 0;
            }
            PastSessionAction::ShowArchived(archived) => {
                self.history.filter.archived = archived;
                self.history.filter.pages = 0;
            }
            PastSessionAction::ShowMore => self.history.filter.pages += 1,
            PastSessionAction::Hover { session_id, over } => {
                // The next row may say so first.
                if over {
                    self.hovered = Some(session_id);
                } else if self.hovered.as_ref() == Some(&session_id) {
                    self.hovered = None;
                }
                return;
            }
            PastSessionAction::Resume(_)
            | PastSessionAction::RegenerateTitle(_)
            | PastSessionAction::ContinueWith { .. }
            | PastSessionAction::CloseMenu => {}
        }
        self.menu = None;
        self.hovered = None;
    }

    fn past_session_mut(&mut self, id: &str) -> Option<&mut PastSessionItem> {
        self.past_sessions.iter_mut().find(|s| s.session_id == id)
    }
}

/// The sidebar's content, without padding around it.
#[must_use]
pub fn claw_sidebar_view<S: 'static>(
    state: &ClawSidebarState,
    search: Option<&EditField<'_, S>>,
    now: DateTime<Utc>,
    kit: &Kit,
    on_action: impl Fn(&mut S, SidebarAction, &mut Tx) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let mut root = col()
        .key("claw-sidebar-root")
        .w_full()
        .h_full()
        .min_h(0.0)
        .gap(12.0);
    let page_button = state.agent.as_ref().map(|agent| {
        let (on_switch, history) = (on_action.clone(), state.shows_history());
        page_button(agent, history, kit, &tok).on_press(move |s: &mut S, tx: &mut Tx| {
            on_switch(s, SidebarAction::ShowHistory(!history), tx);
        })
    });
    if let Some(agent) = state.agent.as_ref().filter(|_| !state.shows_history()) {
        let corner = row()
            .absolute(0.0, 0.0)
            .w_full()
            .justify_end()
            .children(page_button);
        root = root.child(
            el().w_full()
                .child(hero_view(state, agent, kit, &tok))
                .child(corner),
        );
        let on_task = on_action.clone();
        root = root.child(if agent.incognito {
            el().grow(1.0)
        } else {
            let commands = (!state.commands.is_empty())
                .then(|| commands_view(&state.commands, now, &tok, on_action.clone()));
            tasks_section_view(
                &agent.speaker.name,
                &state.tasks,
                commands,
                now,
                &tok,
                move |s, a, tx| on_task(s, SidebarAction::Task(a), tx),
            )
        });
    } else {
        let on_session = on_action.clone();
        let on_session = move |s: &mut S, a, tx: &mut Tx| {
            on_session(s, SidebarAction::PastSession(a), tx);
        };
        root = root
            .children(history_header(
                &state.history,
                search,
                page_button,
                kit,
                &tok,
                on_session.clone(),
            ))
            .child(past_sessions_view(
                &state.past_sessions,
                &state.history,
                state.menu.as_ref(),
                &tok,
                on_session,
            ));
    }
    root.child(footer_view(state, &tok, on_action))
}

/// The open menu of a past conversation, for the root of the window.
#[must_use]
pub fn past_session_menu_view<S: 'static>(
    state: &ClawSidebarState,
    rename: Option<&EditField<'_, S>>,
    kit: &Kit,
    on_action: impl Fn(&mut S, SidebarAction, &mut Tx) + Clone + 'static,
) -> Option<El> {
    let menu = state.menu.as_ref().filter(|_| state.shows_history())?;
    let mut sessions = state.past_sessions.iter();
    let item = sessions.find(|s| s.session_id == menu.session_id)?;
    Some(session_menu_view(
        item,
        menu,
        rename,
        kit,
        move |s, a, tx| on_action(s, SidebarAction::PastSession(a), tx),
    ))
}

/// The card about the conversation below the pointer, for the root of the window.
#[must_use]
pub fn past_session_card_view(state: &ClawSidebarState, kit: &Kit) -> Option<El> {
    let id = state
        .hovered
        .as_ref()
        .filter(|_| state.menu.is_none() && state.shows_history())?;
    let mut sessions = state.past_sessions.iter();
    let item = sessions.find(|s| s.session_id == *id)?;
    Some(session_card_view(item, kit))
}

fn footer_view<S: 'static>(
    state: &ClawSidebarState,
    tok: &BoxxyTokens,
    on_action: impl Fn(&mut S, SidebarAction, &mut Tx) + Clone + 'static,
) -> El {
    let press = |action: SidebarAction| {
        let on_action = on_action.clone();
        move |s: &mut S, tx: &mut Tx| on_action(s, action.clone(), tx)
    };
    if state.shows_history() {
        return compact_footer_view(state, tok, on_action);
    }
    let models = &state.models;
    let dream_status = match state.dream_status {
        "" => "Idle",
        status => status,
    };
    let mut models_box = section("Models")
        .key("sb-models-panel")
        .child(section_header(
            "Models",
            link("sb-models-btn", "Change…", tok)
                .help("Select AI Models")
                .on_press(press(SidebarAction::OpenModelSelection)),
            tok,
        ))
        .child(
            model_row("sb-models-claw-row", "Claw", &models.claw, tok)
                .on_press(press(SidebarAction::OpenModelSelection)),
        )
        .child(
            model_row("sb-models-dreams-row", "Dreams", &models.dreams, tok)
                .on_press(press(SidebarAction::OpenDreamsModelSelection)),
        )
        .child(value_row("Dream Cycle", dream_status, tok))
        .child(value_row("Search", models.search, tok));
    if let Some(reason) = &models.broken {
        models_box = models_box.child(
            broken_model_row(reason, tok).on_press(press(SidebarAction::OpenModelSelection)),
        );
    }

    let mut footer = col()
        .key("claw-sidebar-footer")
        .w_full()
        .gap(12.0)
        .child(models_box);
    if let Some(agent) = &state.agent {
        if !agent.incognito && !state.project_rules.files.is_empty() {
            footer = footer.child(rules::project_rules_view(
                &state.project_rules,
                tok,
                on_action.clone(),
            ));
        }
        footer = footer.child(context_view(state, tok));
    }

    let mcp = section("MCP servers")
        .key("sb-mcp-panel")
        .child(section_header(
            "MCP",
            link("sb-mcp-btn", "Configure…", tok)
                .help("Configure MCP Servers")
                .on_press(press(SidebarAction::OpenMcpSettings)),
            tok,
        ))
        .children(state.mcp_servers.iter().map(|server| {
            let (color, status) = if server.connected {
                (tok.success_text, "Connected")
            } else {
                (tok.destructive_text, "Not connected")
            };
            row()
                .w_full()
                .gap(6.0)
                .items_center()
                .child(text("•").font(type_scale::CAPTION).color(color))
                .child(
                    text(&server.name)
                        .grow(1.0)
                        .min_w(0.0)
                        .shrink()
                        .truncate()
                        .font(type_scale::CAPTION_HEADING)
                        .color(tok.sidebar_fg),
                )
                .child(
                    text(status)
                        .font(type_scale::CAPTION)
                        .color(tok.sidebar_fg.alpha(0.55)),
                )
        }));
    footer.child(mcp)
}

fn broken_model_row(reason: &str, tok: &BoxxyTokens) -> El {
    row()
        .key("sb-models-broken-banner")
        .role("button")
        .label("Default model broken, fix")
        .help(reason.to_string())
        .focusable(true)
        .press_on_return()
        .w_full()
        .px(8.0)
        .py(4.0)
        .gap(6.0)
        .items_center()
        .radius(6.0)
        .fill(tok.warning_bg.alpha(0.18))
        .hover_fill(tok.warning_bg.alpha(0.28))
        .child(boxxy_gpa::icon_el(
            "boxxy-dialog-warning-symbolic",
            13.0,
            tok.warning_text,
        ))
        .child(
            text("Default model broken · Fix…")
                .shrink()
                .truncate()
                .font(type_scale::CAPTION)
                .color(tok.warning_text),
        )
}

/// One line for the models and one for the MCP servers, so the list of conversations has room.
fn compact_footer_view<S: 'static>(
    state: &ClawSidebarState,
    tok: &BoxxyTokens,
    on_action: impl Fn(&mut S, SidebarAction, &mut Tx) + Clone + 'static,
) -> El {
    let press = |action: SidebarAction| {
        let on_action = on_action.clone();
        move |s: &mut S, tx: &mut Tx| on_action(s, action.clone(), tx)
    };
    let mut footer = col().key("claw-sidebar-footer").w_full().gap(10.0);
    if let Some(reason) = &state.models.broken {
        footer = footer.child(
            broken_model_row(reason, tok).on_press(press(SidebarAction::OpenModelSelection)),
        );
    }
    let connected = state.mcp_servers.iter().filter(|s| s.connected).count();
    let mcp = match state.mcp_servers.len() {
        0 => "None".to_string(),
        all => format!("{connected} of {all} connected"),
    };
    footer = footer.child(
        model_row("sb-models-claw-row", "Model", &state.models.claw, tok)
            .hit_slop_xy(0.0, 5.0)
            .on_press(press(SidebarAction::OpenModelSelection)),
    );
    footer.child(
        value_row("MCP", &mcp, tok)
            .key("sb-mcp-row")
            .role("button")
            .label(format!("MCP servers: {mcp}"))
            .help("Configure MCP Servers")
            .focusable(true)
            .press_on_return()
            .hit_slop_xy(0.0, 5.0)
            .on_press(press(SidebarAction::OpenMcpSettings)),
    )
}

fn context_view(state: &ClawSidebarState, tok: &BoxxyTokens) -> El {
    let tokens = format_number_with_commas(state.usage.display_tokens());
    let mut context = section("Context")
        .key("sb-context-panel")
        .child(heading("Context", tok))
        .child(value_row("Tokens", &format!("{tokens} tokens"), tok));
    if let Some(percent) = state.usage.context_percent() {
        context = context.child(value_row("Window", &format!("{percent}% used"), tok));
    }
    if let Some(cached) = state.usage.cache_label() {
        context = context.child(value_row("Cache", &cached, tok));
    }
    if let Some(spent) = &state.spent {
        context = context.child(value_row("Spent", spent, tok));
    }
    context
}

fn section(label: &str) -> El {
    col().role("group").label(label).w_full().gap(4.0)
}

fn heading(label: &str, tok: &BoxxyTokens) -> El {
    text(label)
        .font(type_scale::CAPTION_HEADING)
        .color(tok.sidebar_fg)
}

fn section_header(label: &str, link: El, tok: &BoxxyTokens) -> El {
    row()
        .w_full()
        .items_center()
        .justify_between()
        .child(heading(label, tok))
        .child(link)
}

/// A small accent-coloured text button.
fn link(key: &str, label: &str, tok: &BoxxyTokens) -> El {
    el().key(key.to_string())
        .role("button")
        .label(label)
        .focusable(true)
        .press_on_return()
        .px(6.0)
        .py(1.0)
        .hit_slop_xy(0.0, 4.0)
        // The text, not its hover background, lines up with the values below.
        .mr(-6.0)
        .radius(6.0)
        .hover_fill(tok.accent.alpha(0.08))
        .child(text(label).font(type_scale::CAPTION).color(tok.accent))
}

fn value_row(name: &str, value: &str, tok: &BoxxyTokens) -> El {
    row()
        .w_full()
        .gap(8.0)
        .items_center()
        .child(
            text(name)
                .font(type_scale::CAPTION)
                .color(tok.sidebar_fg.alpha(0.55)),
        )
        .child(
            text(value)
                .grow(1.0)
                .min_w(0.0)
                .shrink()
                .truncate()
                .align(Align::End)
                .font(type_scale::CAPTION)
                .color(tok.sidebar_fg),
        )
}

fn model_row(key: &str, name: &str, value: &str, tok: &BoxxyTokens) -> El {
    value_row(name, value, tok)
        .key(key.to_string())
        .role("button")
        .label(format!("{name} model: {value}"))
        .help("Select AI Models")
        .focusable(true)
        .press_on_return()
        // Up to the next row.
        .hit_slop_xy(0.0, 2.0)
}

/// A sidebar as it looks during a conversation, with an interval session and a reminder.
#[must_use]
pub fn demo_sidebar_state(now: DateTime<Utc>) -> ClawSidebarState {
    let task = |payload: &str, secs, interval| ScheduledTask {
        id: Uuid::new_v4(),
        task_type: TaskType::Notification,
        payload: payload.to_string(),
        due_at: now + TimeDelta::seconds(secs),
        status: TaskStatus::Pending,
        interval,
        paused_remaining_ms: None,
    };
    ClawSidebarState {
        hovered: None,
        agent: Some(SidebarAgent {
            character_id: "niko-una".to_string(),
            speaker: Speaker {
                name: "Niko Una".to_string(),
                color_hex: "#7ec868".to_string(),
                avatar: None,
            },
            duties: "Systems engineering, Rust & Rune GPU architecture".to_string(),
            vibe: true,
            pinned: true,
            web_search: true,
            ..SidebarAgent::default()
        }),
        memories: 62,
        tasks: vec![
            task(
                "Deep focus Rust sprint",
                845,
                Some(IntervalSchedule {
                    total_rounds: 4,
                    current_round: 2,
                    work_secs: 1500,
                    break_secs: 300,
                    phase: IntervalPhase::Work,
                    phase_started_at: now - TimeDelta::seconds(655),
                    round_label: "Round".to_string(),
                }),
            ),
            task("Check nightly CI build status", 180, None),
        ],
        commands: Vec::new(),
        usage: SessionUsage {
            context_tokens: 24_800,
            context_window: Some(200_000),
            total_tokens: 68_420,
            cost_usd: 0.14,
            tools_used: 3,
            prompt_cache: PromptCache::new(24_000, 22_320, true),
        },
        project_rules: ProjectRules {
            root: "/home/demo/projects/boxxy".to_string(),
            files: [
                ("AGENTS.md", 29_300, false),
                ("crates/boxxy_claw_ui/AGENTS.md", 71_200, true),
            ]
            .map(|(name, size_bytes, truncated)| ProjectRuleFile {
                path: format!("/home/demo/projects/boxxy/{name}"),
                size_bytes,
                truncated,
            })
            .to_vec(),
        },
        spent: Some("$0.14".to_string()),
        history_open: false,
        history: HistoryState {
            archived: 3,
            ..HistoryState::default()
        },
        past_sessions: demo_past_sessions(),
        menu: None,
        models: SidebarModels {
            claw: "Claude Sonnet 4 (Custom)".to_string(),
            dreams: "Claude Haiku 4".to_string(),
            search: "Native",
            broken: None,
        },
        dream_status: "Standby (UI Open)",
        mcp_servers: [("context7", true), ("blender", false)]
            .map(|(name, connected)| McpServerRow {
                name: name.to_string(),
                connected,
            })
            .to_vec(),
    }
}

fn demo_past_sessions() -> Vec<PastSessionItem> {
    let others: std::rc::Rc<[OtherCharacter]> = [("levi-kujo", "Levi Kujo", "#e5a50a")]
        .map(|(id, name, color)| OtherCharacter {
            id: id.to_string(),
            name: name.to_string(),
            color_hex: color.to_string(),
            avatar: None,
        })
        .into();
    let session =
        |id: &str, title: &str, agent: &str, color: &str, group, in_use| PastSessionItem {
            session_id: id.to_string(),
            title: title.to_string(),
            agent_name: agent.to_string(),
            color_hex: color.to_string(),
            age: "3h".to_string(),
            pinned: group == SessionGroup::Pinned,
            group,
            in_use,
            others: others.clone(),
            ..PastSessionItem::default()
        };
    let busy = SessionUse::Busy { background: false };
    let active = SessionUse::Active { background: true };
    let (green, violet) = ("#7ec868", "#7C5CFF");
    vec![
        PastSessionItem {
            status: Some(SessionStatus::Working),
            ..session(
                "s1",
                "Port the sidebar",
                "Niko Una",
                green,
                SessionGroup::Now,
                active,
            )
        },
        PastSessionItem {
            busy_with: Some("s1".to_string()),
            ..session(
                "s2",
                "Explain the borrow checker error",
                "Niko Una",
                green,
                SessionGroup::Pinned,
                busy,
            )
        },
        session(
            "s3",
            "Nightly build",
            "Kuro",
            violet,
            SessionGroup::Today,
            SessionUse::Free,
        ),
        session(
            "s4",
            "",
            "Kuro",
            violet,
            SessionGroup::Older,
            SessionUse::Free,
        ),
    ]
}
