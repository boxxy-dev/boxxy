//! One Spotlight runs per session. It owns `dev.boxxy.BoxxyTerminal.Spotlight` on the session bus,
//! and later `+spotlight` commands and the GNOME extension reach it there.

use serde::{Deserialize, Serialize};
use zbus::Connection;
use zbus::fdo::{RequestNameFlags, RequestNameReply};
use zbus::object_server::SignalEmitter;

use crate::surface;

pub(crate) const OBJECT_PATH: &str = "/dev/boxxy/Spotlight";
pub(crate) const INTERFACE: &str = "dev.boxxy.BoxxyTerminal.Spotlight";

/// What to do with the window.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpotlightAction {
    #[default]
    Toggle,
    Hide,
    /// Only start the process, so that the first use is fast.
    Start,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SpotlightRequest {
    #[serde(default)]
    pub action: SpotlightAction,
    /// Id or folder name of the character to open.
    #[serde(default)]
    pub character: Option<String>,
    /// Lets the window take the focus on Wayland.
    #[serde(default)]
    pub activation_token: Option<String>,
    #[serde(flatten)]
    pub(crate) options: Options,
}

/// Choices that whoever opens Spotlight makes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Options {
    pub(crate) default_character: Option<String>,
    /// Open a new conversation unless the character has one going.
    pub(crate) always_new: bool,
    /// The caller brings the terminal to the front on the `RaiseTerminal` signal.
    pub(crate) raises_terminal: bool,
    /// Height of the screen, which may be less than the window's.
    pub(crate) max_height: Option<f32>,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            default_character: None,
            always_new: true,
            raises_terminal: false,
            max_height: None,
        }
    }
}

impl SpotlightRequest {
    /// Reads the activation token that the desktop gave this process.
    #[must_use]
    pub fn from_env(action: SpotlightAction, character: Option<String>) -> Self {
        let activation_token = std::env::var("XDG_ACTIVATION_TOKEN")
            .ok()
            .filter(|token| !token.trim().is_empty());
        Self {
            action,
            character,
            activation_token,
            options: Options::default(),
        }
    }
}

pub(crate) struct Spotlight;

#[zbus::interface(name = "dev.boxxy.BoxxyTerminal.Spotlight")]
impl Spotlight {
    /// Takes a [`SpotlightRequest`] as JSON.
    async fn request(&self, request: &str) -> zbus::fdo::Result<()> {
        let request = serde_json::from_str(request)
            .map_err(|err| zbus::fdo::Error::InvalidArgs(err.to_string()))?;
        if surface::apply(request) {
            Ok(())
        } else {
            Err(zbus::fdo::Error::Failed("still starting".to_string()))
        }
    }

    /// An answer came while Spotlight was hidden.
    #[zbus(signal)]
    pub(crate) async fn reply_ready(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;

    /// A conversation went to the terminal, which now has to come to the front.
    #[zbus(signal)]
    pub(crate) async fn raise_terminal(emitter: &SignalEmitter<'_>) -> zbus::Result<()>;
}

/// Takes the name and returns the connection that holds it. If another Spotlight has it, passes
/// `request` on and returns `None`.
pub(crate) async fn claim_or_forward(
    request: &SpotlightRequest,
) -> zbus::Result<Option<Connection>> {
    let conn = zbus::connection::Builder::session()
        .serve_at(OBJECT_PATH, Spotlight)
        // Keeps quick toggles and hides in order.
        .serve_calls_sequentially(true)
        .build()
        .await?;
    let name = boxxy_sys_utils::spotlight_app_id();
    let reply = conn
        .request_name_with_flags(name, RequestNameFlags::DO_NOT_QUEUE)
        .await;
    match reply {
        Ok(RequestNameReply::PrimaryOwner | RequestNameReply::AlreadyOwner) => Ok(Some(conn)),
        Ok(_) | Err(zbus::Error::NameTaken) => {
            forward(&conn, name, request).await?;
            Ok(None)
        }
        Err(err) => Err(err),
    }
}

async fn forward(conn: &Connection, name: &str, request: &SpotlightRequest) -> zbus::Result<()> {
    let json =
        serde_json::to_string(request).map_err(|err| zbus::Error::Failure(err.to_string()))?;
    let mut tries = 0;
    loop {
        let reply = conn
            .call_method(
                Some(name),
                OBJECT_PATH,
                Some(INTERFACE),
                "Request",
                &(&json,),
            )
            .await;
        match reply {
            Ok(_) => return Ok(()),
            // The other one has the name but is still starting.
            Err(zbus::Error::MethodError(..)) if tries < 20 => {
                tries += 1;
                tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            }
            Err(err) => return Err(err),
        }
    }
}
