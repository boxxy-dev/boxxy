//! One Boxxy runs per session. It owns `dev.boxxy.BoxxyTerminal` (or `.Devel`) on the session bus,
//! and later launches hand their `LaunchRequest` and `XDG_ACTIVATION_TOKEN` to it.
//!
//! The GTK version has the same name. While it still runs, a launch opens a window there: a second
//! app would replace the `boxxy-agent` that its shells run in.

#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::sync::OnceLock;

use boxxy_agent::ipc::{connect_control_session, is_service_unavailable};
use boxxy_cli::LaunchRequest;
use serde::{Deserialize, Serialize};
use zbus::fdo::RequestNameFlags;
use zbus::{Connection, Variant};

use crate::windows;

/// Canonical D-Bus object path for the single-instance activation bridge.
pub(crate) const ACTIVATION_OBJECT_PATH: &str = "/dev/boxxy/BoxxyTerminal/Activation";

/// Canonical D-Bus interface name for CLI launch forwarding.
pub(crate) const ACTIVATION_INTERFACE: &str = "dev.boxxy.BoxxyTerminal.Activation";

/// What every GTK app answers to.
const GTK_INTERFACE: &str = "org.freedesktop.Application";

/// Kept for as long as the app runs, and the name with it.
static PRIMARY: OnceLock<Connection> = OnceLock::new();

/// Wire payload forwarded over session D-Bus from a secondary CLI invocation to the running
/// primary `boxxy-terminal` instance.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct ActivationPayload {
    pub(crate) request: LaunchRequest,
    /// Optional Wayland `XDG_ACTIVATION_TOKEN` for seamless compositor focus handoff.
    pub(crate) activation_token: Option<String>,
}

impl ActivationPayload {
    #[must_use]
    pub(crate) fn from_env_with_request(request: LaunchRequest) -> Self {
        let activation_token = std::env::var("XDG_ACTIVATION_TOKEN")
            .ok()
            .filter(|s| !s.trim().is_empty());
        Self {
            request,
            activation_token,
        }
    }

    /// Serializes this payload as compact JSON for D-Bus transport.
    ///
    /// # Errors
    /// Returns a JSON serialization error string.
    pub(crate) fn to_json(&self) -> Result<String, String> {
        serde_json::to_string(self).map_err(|e| e.to_string())
    }

    /// Deserializes an [`ActivationPayload`] from JSON.
    ///
    /// # Errors
    /// Returns a JSON deserialization error string.
    pub(crate) fn from_json(raw: &str) -> Result<Self, String> {
        serde_json::from_str(raw).map_err(|e| e.to_string())
    }
}

/// Resolves the session D-Bus well-known name for the current build/instance
/// (`dev.boxxy.BoxxyTerminal` or `dev.boxxy.BoxxyTerminal.Devel`).
#[must_use]
pub(crate) fn single_instance_bus_name() -> &'static str {
    boxxy_sys_utils::app_id()
}

/// Attempts to forward `payload` to an already-running primary instance over the session D-Bus.
/// Returns `Ok(true)` if forwarded to an existing instance, or `Ok(false)` if no primary instance
/// owns the bus name (meaning this process should become the primary instance).
pub(crate) async fn try_forward_to_primary(payload: &ActivationPayload) -> Result<bool, String> {
    let Ok(conn) = connect_control_session().await else {
        return Ok(false);
    };
    let bus_name = single_instance_bus_name();
    let owned = async {
        let dbus = zbus::fdo::DBusProxy::new(&conn).await.ok()?;
        dbus.name_has_owner(bus_name.try_into().ok()?).await.ok()
    };
    if owned.await != Some(true) {
        return Ok(false);
    }
    let json = payload.to_json()?;
    let reply = conn
        .call_method(
            Some(bus_name),
            ACTIVATION_OBJECT_PATH,
            Some(ACTIVATION_INTERFACE),
            "ActivateLaunch",
            &(json,),
        )
        .await;
    match reply {
        Ok(_) => Ok(true),
        Err(err) if is_service_unavailable(&err) || is_unknown_method(&err) => {
            Ok(activate_gtk(&conn, payload).await)
        }
        Err(err) => {
            log::warn!("The running Boxxy did not take the launch: {err}");
            Ok(false)
        }
    }
}

fn is_unknown_method(err: &zbus::Error) -> bool {
    match err {
        zbus::Error::MethodError(name, ..) => name
            .as_str()
            .starts_with("org.freedesktop.DBus.Error.Unknown"),
        zbus::Error::FDO(err) => matches!(
            err.as_ref(),
            zbus::fdo::Error::UnknownMethod(_) | zbus::fdo::Error::UnknownInterface(_)
        ),
        _ => false,
    }
}

/// Opens a window in the GTK version. It gets neither a folder nor a command.
async fn activate_gtk(conn: &Connection, payload: &ActivationPayload) -> bool {
    let bus_name = single_instance_bus_name();
    let path = format!("/{}", bus_name.replace('.', "/"));
    let mut platform_data = HashMap::new();
    if let Some(token) = &payload.activation_token {
        platform_data.insert("activation-token", Variant::from(token.as_str()));
    }
    let reply = conn
        .call_method(
            Some(bus_name),
            path.as_str(),
            Some(GTK_INTERFACE),
            "Activate",
            &(platform_data,),
        )
        .await;
    reply.is_ok()
}

struct Activation;

#[zbus::interface(name = "dev.boxxy.BoxxyTerminal.Activation")]
impl Activation {
    async fn activate_launch(&self, payload: &str) -> zbus::fdo::Result<()> {
        let payload =
            ActivationPayload::from_json(payload).map_err(zbus::fdo::Error::InvalidArgs)?;
        if windows::launch(payload) {
            Ok(())
        } else {
            Err(zbus::fdo::Error::Failed("no window is open".to_string()))
        }
    }
}

/// Takes launches from now on. If another Boxxy has the name, `replace` asks it to give it up, and
/// otherwise this one gets it when the other exits.
pub(crate) async fn serve(replace: bool) -> zbus::Result<()> {
    let conn = zbus::connection::Builder::session()
        .serve_at(ACTIVATION_OBJECT_PATH, Activation)
        // Keeps quick launches in order.
        .serve_calls_sequentially(true)
        .build()
        .await?;
    let flags = if replace {
        RequestNameFlags::REPLACE_EXISTING
    } else {
        RequestNameFlags::empty()
    };
    conn.request_name_with_flags(single_instance_bus_name(), flags)
        .await?;
    let _ = PRIMARY.set(conn);
    Ok(())
}
