//! The link to `boxxy-agent`. One task follows what the agent announces, and another carries out
//! [`Command`]s one after the other.

use std::collections::HashMap;
use std::pin::Pin;
use std::process::Stdio;
use std::sync::OnceLock;
use std::time::Duration;

use anyhow::Context;
use boxxy_agent::ipc::{AgentProxy, connect_agent_proxy};
use boxxy_claw_protocol::characters::{CharacterInfo, RegistrySnapshot};
use boxxy_claw_protocol::{
    ClawEngineEvent, ClawMessage, CompanionSessionSnapshot, PendingTaskInfo,
};
use boxxy_claw_ui::character_style::{CHARACTER_IMAGES, card_image_paths, note_character_image};
use boxxy_settings::Settings;
use futures_util::StreamExt;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc::{UnboundedReceiver, UnboundedSender, unbounded_channel};
use tokio::task::JoinHandle;
use zbus::Connection;
use zbus::object_server::SignalEmitter;

use crate::service;
use crate::surface;

const HISTORY_LIMIT: u32 = 100;
const TRIM_DELAY: Duration = Duration::from_secs(5);

/// Starts the agent, and returns once it answers.
pub type StartAgent = fn() -> Pin<Box<dyn Future<Output = anyhow::Result<()>> + Send>>;

pub(crate) enum Command {
    /// Asks again for what the agent does not announce.
    Refresh,
    /// `busy` while a turn still runs.
    Hidden {
        busy: bool,
    },
    StartAgent,
    /// Keeps the folder name of the last character.
    Remember(String),
    Open {
        epoch: u64,
        character_id: String,
        force_new: bool,
    },
    /// Stops following the open conversation. Parked, the agent keeps it if it was used.
    Leave {
        park: bool,
    },
    /// Ends the conversation of a character.
    Close(String),
    Send {
        session_id: String,
        text: String,
    },
    Abort(String),
    FocusPane(String),
    Continue {
        holder_id: String,
        session_id: String,
        character_id: String,
    },
    RaiseTerminal {
        by_caller: bool,
        token: Option<String>,
    },
    CancelTask {
        pane_id: String,
        task_id: String,
    },
    ReplyReady,
    LoadPictures {
        avatars: Vec<CharacterInfo>,
        portrait: Option<Box<CharacterInfo>>,
    },
}

pub(crate) enum Event {
    Online(bool),
    StartFailed(String),
    Registry(RegistrySnapshot),
    Thinking(HashMap<String, String>),
    Tasks(Vec<PendingTaskInfo>),
    History(Vec<String>),
    LastCharacter(String),
    Opened {
        epoch: u64,
        result: Result<CompanionSessionSnapshot, String>,
    },
    Claw {
        session_id: String,
        event: Box<ClawEngineEvent>,
    },
    SendFailed(String),
    /// Pictures or settings changed.
    Redraw,
}

static COMMANDS: OnceLock<UnboundedSender<Command>> = OnceLock::new();

/// Gives `command` back when there is no link.
pub(crate) fn send(command: Command) -> Option<Command> {
    match COMMANDS.get() {
        Some(commands) => commands.send(command).err().map(|err| err.0),
        None => Some(command),
    }
}

/// Call it once the surface is built, which takes the events.
pub(crate) fn connect(conn: Connection, start_agent: StartAgent) {
    let (tx, rx) = unbounded_channel();
    if COMMANDS.set(tx).is_err() {
        return;
    }
    boxxy_sys_utils::runtime().spawn(async move {
        if let Some(slug) = Memory::load().await.last_character {
            surface::send(Event::LastCharacter(slug));
        }
        let agent = match connect_agent_proxy(&conn).await {
            Ok(agent) => agent,
            Err(err) => {
                log::error!("Could not reach the session bus: {err}");
                return;
            }
        };
        let follower = agent.clone();
        tokio::spawn(async move {
            if let Err(err) = follow_agent(&follower).await {
                log::error!("Could not follow boxxy-agent: {err}");
            }
        });
        Worker {
            agent,
            start_agent,
            holder: None,
            follower: None,
        }
        .run(rx)
        .await;
    });
}

/// What Spotlight keeps between runs. The terminal writes `state.json`, so it has its own file.
#[derive(Default, Serialize, Deserialize)]
struct Memory {
    last_character: Option<String>,
}

impl Memory {
    fn path() -> std::path::PathBuf {
        boxxy_sys_utils::get_config_dir().join("spotlight.json")
    }

    async fn load() -> Self {
        let json = tokio::fs::read(Self::path()).await.unwrap_or_default();
        serde_json::from_slice(&json).unwrap_or_default()
    }

    async fn save(&self) -> anyhow::Result<()> {
        let path = Self::path();
        let temp = path.with_extension("json.tmp");
        tokio::fs::write(&temp, serde_json::to_vec(self)?).await?;
        Ok(tokio::fs::rename(&temp, &path).await?)
    }
}

/// Reports what went wrong, except that the agent is gone, which [`follow_agent`] tells.
fn parsed<T: DeserializeOwned>(what: &str, json: zbus::Result<String>) -> Option<T> {
    let json = match json {
        Ok(json) => json,
        Err(err) => {
            if !boxxy_agent::ipc::is_service_unavailable(&err) {
                log::warn!("{what} failed: {err}");
            }
            return None;
        }
    };
    serde_json::from_str(&json)
        .inspect_err(|err| log::warn!("{what} gave an unknown answer: {err}"))
        .ok()
}

async fn fetch_registry(agent: &AgentProxy<'_>) {
    let json = agent.get_registry_snapshot().await;
    if let Some(snapshot) = parsed("GetRegistrySnapshot", json) {
        surface::send(Event::Registry(snapshot));
    }
}

async fn refresh(agent: &AgentProxy<'_>) {
    #[derive(Deserialize)]
    struct Status {
        #[serde(default)]
        thinking_holders: HashMap<String, String>,
    }
    let status = async {
        if let Some(status) = parsed::<Status>("GetDaemonStatus", agent.get_daemon_status().await) {
            surface::send(Event::Thinking(status.thinking_holders));
        }
    };
    let tasks = async {
        if let Some(tasks) = parsed("GetPendingTasks", agent.get_pending_tasks().await) {
            surface::send(Event::Tasks(tasks));
        }
    };
    let history = async {
        let json = agent.get_prompt_history(HISTORY_LIMIT).await;
        if let Some(prompts) = parsed("GetPromptHistory", json) {
            surface::send(Event::History(prompts));
        }
    };
    tokio::join!(status, tasks, history);
}

async fn is_running(agent: &AgentProxy<'_>) -> zbus::Result<bool> {
    let bus = zbus::fdo::DBusProxy::new(agent.inner().connection()).await?;
    Ok(bus
        .name_has_owner(agent.inner().destination().to_owned())
        .await?)
}

async fn follow_agent(agent: &AgentProxy<'static>) -> zbus::Result<()> {
    let mut owners = agent.inner().receive_owner_changed().await?;
    let mut claims = agent.receive_claims_changed().await?;
    let mut tasks = agent.receive_pending_tasks_changed().await?;
    let mut online = is_running(agent).await?;
    if online {
        surface::send(Event::Online(true));
        tokio::join!(fetch_registry(agent), refresh(agent));
    }
    loop {
        tokio::select! {
            Some(owner) = owners.next() => {
                if online {
                    surface::send(Event::Online(false));
                }
                online = owner.is_some();
                if online {
                    surface::send(Event::Online(true));
                    tokio::join!(fetch_registry(agent), refresh(agent));
                }
            }
            Some(signal) = claims.next() => {
                let json = signal.args().map(|args| args.snapshot_json);
                if let Some(snapshot) = parsed("ClaimsChanged", json) {
                    surface::send(Event::Registry(snapshot));
                }
            }
            Some(signal) = tasks.next() => {
                let json = signal.args().map(|args| args.tasks_json);
                if let Some(tasks) = parsed("PendingTasksChanged", json) {
                    surface::send(Event::Tasks(tasks));
                }
            }
            else => return Ok(()),
        }
    }
}

struct Worker {
    agent: AgentProxy<'static>,
    start_agent: StartAgent,
    /// Who the agent takes Spotlight for in the open conversation, unless a pane has it.
    holder: Option<String>,
    follower: Option<JoinHandle<()>>,
}

impl Worker {
    async fn run(mut self, mut commands: UnboundedReceiver<Command>) {
        while let Some(command) = commands.recv().await {
            if let Err(err) = self.carry_out(command).await {
                log::warn!("{err:#}");
            }
        }
    }

    async fn carry_out(&mut self, command: Command) -> anyhow::Result<()> {
        let agent = &self.agent;
        match command {
            Command::Refresh => {
                let agent = agent.clone();
                tokio::spawn(async move { refresh(&agent).await });
                // The terminal may have changed the theme.
                tokio::task::spawn_blocking(Settings::init).await?;
                surface::send(Event::Redraw);
            }
            Command::Hidden { busy: false } if was_replaced() => {
                log::info!("Boxxy was updated, so this Spotlight ends");
                surface::quit();
            }
            Command::Hidden { .. } => {
                boxxy_sys_utils::memory::schedule_idle_memory_trim(TRIM_DELAY);
            }
            Command::StartAgent => {
                if !is_running(agent).await?
                    && let Err(err) = (self.start_agent)().await
                {
                    surface::send(Event::StartFailed(format!("{err:#}")));
                }
            }
            Command::Remember(slug) => Memory {
                last_character: Some(slug),
            }
            .save()
            .await
            .context("could not save the last character")?,
            Command::Open {
                epoch,
                character_id,
                force_new,
            } => self.open(epoch, character_id, force_new).await,
            Command::Leave { park } => {
                if let Some(follower) = self.follower.take() {
                    follower.abort();
                }
                if let Some(holder) = self.holder.take().filter(|_| park) {
                    agent.park_companion_holder(holder).await?;
                }
            }
            Command::Close(character_id) => {
                agent.close_companion_session(character_id).await?;
            }
            Command::Send { session_id, text } => {
                let message = ClawMessage::ClawQuery {
                    prompt_id: None,
                    query: text,
                    snapshot: String::new(),
                    cwd: home(),
                    image_attachments: Vec::new(),
                    image_attachment_meta: Vec::new(),
                    from_companion: true,
                };
                if let Err(err) = post(agent, session_id.clone(), &message).await {
                    surface::send(Event::SendFailed(session_id));
                    return Err(err);
                }
            }
            Command::Abort(session_id) => post(agent, session_id, &ClawMessage::Abort).await?,
            Command::FocusPane(pane_id) => agent.request_focus_pane(pane_id).await?,
            Command::Continue {
                holder_id,
                session_id,
                character_id,
            } => {
                agent
                    .request_continue_session(holder_id, session_id, character_id, home())
                    .await?;
            }
            Command::RaiseTerminal {
                by_caller: true, ..
            } => service::Spotlight::raise_terminal(&self.emitter()?).await?,
            Command::RaiseTerminal { token, .. } => launch_terminal(token)?,
            Command::CancelTask { pane_id, task_id } => {
                agent.cancel_pending_task(pane_id, task_id).await?;
            }
            Command::ReplyReady => service::Spotlight::reply_ready(&self.emitter()?).await?,
            Command::LoadPictures { avatars, portrait } => {
                let round = avatars.iter().filter_map(
                    boxxy_claw_protocol::character_loader::resolve_character_avatar_path,
                );
                let wide = portrait.iter().flat_map(|info| card_image_paths(info));
                for path in round.chain(wide) {
                    CHARACTER_IMAGES.request_load(path, || {
                        note_character_image();
                        surface::send(Event::Redraw);
                    });
                }
            }
        }
        Ok(())
    }

    fn emitter(&self) -> zbus::Result<SignalEmitter<'static>> {
        SignalEmitter::new(self.agent.inner().connection(), service::OBJECT_PATH)
    }

    async fn open(&mut self, epoch: u64, character_id: String, force_new: bool) {
        let json = self
            .agent
            .open_companion_session(character_id, force_new)
            .await;
        let result: Result<CompanionSessionSnapshot, String> = parsed("OpenCompanionSession", json)
            .unwrap_or_else(|| Err("Could not connect to Boxxy Agent.".to_string()));
        if let Ok(snapshot) = &result {
            self.holder = (snapshot.surface_owner != "pane").then(|| snapshot.holder_id.clone());
        }
        let session_id = result.as_ref().ok().map(|s| s.session_id.clone());
        let events = match &session_id {
            Some(id) => self
                .agent
                .receive_claw_event_with_args(&[(0, id)])
                .await
                .inspect_err(|err| log::error!("Could not follow the conversation: {err}"))
                .ok(),
            None => None,
        };
        surface::send(Event::Opened { epoch, result });
        let (Some(session_id), Some(mut events)) = (session_id, events) else {
            return;
        };
        let follower = tokio::spawn(async move {
            while let Some(signal) = events.next().await {
                let json = signal.args().map(|args| args.event_json);
                if let Some(event) = parsed("ClawEvent", json) {
                    surface::send(Event::Claw {
                        session_id: session_id.clone(),
                        event,
                    });
                }
            }
        });
        if let Some(old) = self.follower.replace(follower) {
            old.abort();
        }
    }
}

/// Whether an update has put another file in the place of this program.
fn was_replaced() -> bool {
    std::fs::read_link("/proc/self/exe")
        .is_ok_and(|path| path.to_string_lossy().ends_with(" (deleted)"))
}

fn home() -> String {
    std::env::var("HOME").unwrap_or_default()
}

async fn post(
    agent: &AgentProxy<'_>,
    session_id: String,
    message: &ClawMessage,
) -> anyhow::Result<()> {
    let json = serde_json::to_string(message)?;
    agent
        .post_claw_message(session_id, json)
        .await
        .context("could not send a message to boxxy-agent")
}

fn launch_terminal(token: Option<String>) -> anyhow::Result<()> {
    let exe = std::env::current_exe().context("could not find the path of Boxxy")?;
    let mut command = tokio::process::Command::new(exe);
    command
        .arg("--present")
        .envs(boxxy_sys_utils::env::daemon_spawn_env(
            &boxxy_sys_utils::get_config_dir(),
        ))
        .stdin(Stdio::null());
    if let Some(token) = token {
        command.env("XDG_ACTIVATION_TOKEN", token);
    }
    let mut child = command.spawn().context("could not start Boxxy")?;
    tokio::spawn(async move { child.wait().await });
    Ok(())
}
