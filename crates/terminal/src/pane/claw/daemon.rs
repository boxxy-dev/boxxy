//! The daemon side of a session. Runs on Tokio, never on the UI thread.

use std::time::Duration;

use anyhow::{Result, bail};
use base64::Engine as _;
use boxxy_claw_protocol::characters::{CLAIMS_CACHE, INCOGNITO_CHARACTER_ID};
use boxxy_claw_protocol::{ClawEngineEvent, ClawMessage};
use tokio::sync::oneshot;
use uuid::Uuid;

use super::session::ClawPrompt;
use crate::agent_manager::{AgentManager, SubscriptionGuard};

/// How long to wait for the terminal's text before sending a prompt without it.
const SNAPSHOT_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OpenGoal {
    /// A new conversation. An empty id means the first available character.
    Start {
        character_id: String,
    },
    Incognito,
    /// A past conversation, replacing `current` when the pane already has one.
    Resume {
        session_id: String,
        current: Option<String>,
        /// Who continues it. `None` leaves it with the character it was with.
        character_id: Option<String>,
    },
    /// Takes over a conversation held outside the terminal, with a turn that still runs.
    TakeOver(Companion),
}

/// A conversation of Boxxy Spotlight or the GNOME extension.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Companion {
    pub holder_id: String,
    pub session_id: String,
    pub character_id: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OpenRequest {
    pub pane_id: String,
    /// Matches the result to the request; an outdated one is ignored.
    pub attempt: u64,
    pub goal: OpenGoal,
    pub vibe: bool,
    pub web_search: bool,
}

pub enum OpenOutcome {
    Ready {
        session_id: String,
        guard: SubscriptionGuard,
    },
    /// The conversation is open in another pane, which now has focus.
    FocusedElsewhere,
    /// The conversation belongs to a detached shell, to be brought back instead.
    RestoreShell { pid: u32, cwd: String },
}

/// Something for the engine, prepared off the UI thread and sent in order.
#[derive(Debug)]
pub enum Outgoing {
    Message(ClawMessage),
    Prompt(ClawPrompt),
    /// Turns Vibe Mode on in a folder that was only just trusted.
    TrustedVibe,
    /// Makes the engine read the settings before it gets what is sent next.
    NewSettings,
    /// Run a prompt that is parked in the engine's queue.
    SendQueued {
        id: Uuid,
        cwd: String,
        snapshot: Option<oneshot::Receiver<String>>,
    },
    /// A side question.
    Btw {
        request_id: Uuid,
        question: String,
        prior: Option<(String, String)>,
        cwd: String,
        snapshot: Option<oneshot::Receiver<String>>,
    },
    CommandFinished {
        exit_code: i32,
        cwd: String,
        snapshot: Option<oneshot::Receiver<String>>,
    },
    Scrollback {
        request_id: Uuid,
        text: Option<oneshot::Receiver<String>>,
    },
}

/// The text that the terminal thread was asked for.
pub(in crate::pane) type SnapshotReply = oneshot::Receiver<String>;

pub(in crate::pane) async fn await_snapshot(text: Option<SnapshotReply>) -> Option<String> {
    tokio::time::timeout(SNAPSHOT_TIMEOUT, text?)
        .await
        .ok()?
        .ok()
}

impl Outgoing {
    pub async fn into_message(self) -> ClawMessage {
        match self {
            Self::Message(msg) => msg,
            Self::TrustedVibe => {
                announce_settings_changed().await;
                ClawMessage::ToggleVibe(true)
            }
            Self::NewSettings => {
                announce_settings_changed().await;
                ClawMessage::SettingsInvalidated
            }
            Self::SendQueued { id, cwd, snapshot } => ClawMessage::SendQueuedPrompt {
                id,
                snapshot: await_snapshot(snapshot).await.unwrap_or_default(),
                cwd,
            },
            Self::Btw {
                request_id,
                question,
                prior,
                cwd,
                snapshot,
            } => ClawMessage::BtwQuery {
                request_id,
                question,
                prior_exchange: prior,
                snapshot: await_snapshot(snapshot).await.unwrap_or_default(),
                cwd,
            },
            Self::CommandFinished {
                exit_code,
                cwd,
                snapshot,
            } => ClawMessage::CommandFinished {
                exit_code,
                snapshot: await_snapshot(snapshot).await.unwrap_or_default(),
                cwd,
            },
            Self::Scrollback { request_id, text } => ClawMessage::ScrollbackReply {
                request_id,
                content: await_snapshot(text)
                    .await
                    .unwrap_or_else(|| "Error: Failed to fetch scrollback.".to_string()),
            },
            Self::Prompt(prompt) => {
                let snapshot = await_snapshot(prompt.snapshot).await.unwrap_or_default();
                if prompt.from_agent {
                    return ClawMessage::UserMessage {
                        message: prompt.text,
                        snapshot,
                        cwd: prompt.cwd,
                        image_attachments: Vec::new(),
                        image_attachment_meta: Vec::new(),
                    };
                }
                let image_attachments = prompt
                    .images
                    .iter()
                    .map(|bytes| base64::engine::general_purpose::STANDARD.encode(bytes))
                    .collect();
                ClawMessage::ClawQuery {
                    prompt_id: Some(prompt.id),
                    query: prompt.text,
                    snapshot,
                    cwd: prompt.cwd,
                    image_attachments,
                    image_attachment_meta: prompt.image_meta,
                    from_companion: false,
                }
            }
        }
    }
}

/// Finds the pane or detached shell that already has `session_id` open.
async fn find_existing_owner(
    agent: &AgentManager,
    session_id: &str,
    pane_id: &str,
) -> Result<Option<OpenOutcome>> {
    let claim = CLAIMS_CACHE
        .load()
        .iter()
        .find(|c| c.session_id == session_id && c.holder_id != pane_id)
        .cloned();
    let Some(claim) = claim else {
        return Ok(None);
    };
    if !claim.owner_bus_name.is_empty() {
        agent.request_focus_pane(claim.holder_id).await?;
        return Ok(Some(OpenOutcome::FocusedElsewhere));
    }
    let detached = agent.list_detached_sessions_detailed().await?;
    Ok(detached
        .into_iter()
        .find(|s| {
            s.session_id == session_id
                || s.character_id == claim.character_id
                || s.pane_id == claim.holder_id
        })
        .map(|s| OpenOutcome::RestoreShell {
            pid: s.pid,
            cwd: s.cwd,
        }))
}

/// Starts or resumes a session. `resume_character` is the character a resumed session belongs to.
/// Events go to `event_tx`; none are lost between the claim and the subscription.
pub async fn open_session(
    agent: &AgentManager,
    request: OpenRequest,
    resume_character: Option<String>,
    event_tx: async_channel::Sender<ClawEngineEvent>,
) -> Result<OpenOutcome> {
    let OpenRequest {
        pane_id,
        goal,
        vibe,
        web_search,
        ..
    } = request;

    let goal = match goal {
        OpenGoal::TakeOver(companion) => {
            let adopted = agent
                .reattach_holder_with_sender(companion.holder_id, pane_id.clone(), event_tx.clone())
                .await?;
            if let Some((session_id, guard)) = adopted {
                return Ok(OpenOutcome::Ready { session_id, guard });
            }
            // It has ended there, so what was saved of it goes on.
            OpenGoal::Resume {
                session_id: companion.session_id,
                current: None,
                character_id: Some(companion.character_id).filter(|id| !id.is_empty()),
            }
        }
        goal => goal,
    };
    let (character_id, resume) = match goal {
        OpenGoal::TakeOver(_) => unreachable!("replaced above"),
        OpenGoal::Start { character_id } => (character_id, None),
        OpenGoal::Incognito => (INCOGNITO_CHARACTER_ID.to_string(), None),
        OpenGoal::Resume {
            session_id,
            current,
            character_id,
        } => {
            if let Some(owner) = find_existing_owner(agent, &session_id, &pane_id).await? {
                return Ok(owner);
            }
            if let Some(current) = current {
                return resume_session(agent, current, session_id, character_id, event_tx).await;
            }
            let owner = character_id.clone().or(resume_character);
            (owner.unwrap_or_default(), Some((session_id, character_id)))
        }
    };
    let incognito = character_id == INCOGNITO_CHARACTER_ID;
    let character_id = if character_id.is_empty() {
        first_character()?
    } else {
        character_id
    };

    let (session_id, guard) = agent
        .create_claw_session_with_sender(pane_id, character_id, event_tx.clone())
        .await?;
    if session_id.is_empty() {
        bail!("The agent did not return a session");
    }
    if let Some((resume, chosen)) = resume {
        return resume_session(agent, session_id, resume, chosen, event_tx).await;
    }
    if !incognito {
        if vibe {
            agent
                .post_claw_message(session_id.clone(), ClawMessage::ToggleVibe(true))
                .await?;
        }
        agent
            .post_claw_message(session_id.clone(), ClawMessage::ToggleWebSearch(web_search))
            .await?;
    }
    agent
        .post_claw_message(session_id.clone(), ClawMessage::Initialize)
        .await?;
    Ok(OpenOutcome::Ready { session_id, guard })
}

fn first_character() -> Result<String> {
    match boxxy_claw_protocol::characters::CHARACTER_CACHE
        .load()
        .first()
    {
        Some(c) => Ok(c.config.id.clone()),
        None => bail!("No characters are installed"),
    }
}

async fn resume_session(
    agent: &AgentManager,
    current: String,
    session_id: String,
    character_id: Option<String>,
    event_tx: async_channel::Sender<ClawEngineEvent>,
) -> Result<OpenOutcome> {
    let guard = agent.subscribe_claw_session(session_id.clone(), event_tx);
    agent
        .post_claw_message(
            current,
            ClawMessage::ResumeSession {
                session_id: session_id.clone(),
                character_id,
            },
        )
        .await?;
    Ok(OpenOutcome::Ready { session_id, guard })
}

/// Sends everything from `outbox` in order. Ends normally when the pane lets go of the session,
/// or with an error when the daemon can no longer be reached.
pub async fn run_outbox(
    agent: &AgentManager,
    session_id: String,
    outbox: async_channel::Receiver<Outgoing>,
) -> Result<()> {
    let lost = agent.daemon_lost();
    tokio::pin!(lost);
    loop {
        tokio::select! {
            biased;
            () = &mut lost => bail!("boxxy-agent stopped"),
            next = outbox.recv() => {
                let Ok(next) = next else { return Ok(()) };
                agent
                    .post_claw_message(session_id.clone(), next.into_message().await)
                    .await?;
            }
        }
    }
}

/// Gives the daemon the current API keys and tells it to read the settings again.
pub async fn announce_settings_changed() {
    let Some(agent) = crate::AGENT_MANAGER.get() else {
        return;
    };
    let settings = boxxy_settings::Settings::load();
    let announced = async {
        agent
            .update_credentials(
                settings.get_effective_api_keys(),
                settings.ollama_base_url.clone(),
            )
            .await?;
        agent.notify_settings_invalidated().await
    };
    if let Err(err) = announced.await {
        log::warn!("Failed to announce changed settings: {err:#}");
    }
}

/// Gives up the pane's character claim in the background.
pub fn release_holder(pane_id: String) {
    if let Some(agent) = crate::AGENT_MANAGER.get() {
        boxxy_sys_utils::runtime().spawn(async move {
            let _ = agent.release_holder(pane_id).await;
        });
    }
}
