//! Host-level desktop notifications.
//!
//! The daemon emits these when a background AI task or reminder completes so the
//! user hears about it across all Linux desktops (COSMIC, KDE, Sway, GNOME),
//! including in Ghost Mode. Talks to `org.freedesktop.Notifications` directly via
//! `zbus`, passing the character's resolved `AVATAR.png` alongside the XDG
//! `"desktop-entry"` hint so desktop shells display the character's portrait while
//! still grouping the alert under Boxxy Terminal.

use std::collections::HashMap;
use zbus::{Connection, Variant};

const APP_NAME: &str = "Boxxy";
const APP_ICON: &str = "dev.boxxy.BoxxyTerminal";
/// Persistent (until the user dismisses). The spec says -1 means
/// "server default"; 0 means "never expire". We pick 0 so long-running
/// results aren't missed if the user steps away.
const EXPIRE_TIMEOUT_MS: i32 = 0;

#[zbus::proxy(
    interface = "org.freedesktop.Notifications",
    default_service = "org.freedesktop.Notifications",
    default_path = "/org/freedesktop/Notifications"
)]
trait FreedesktopNotifications {
    #[allow(clippy::too_many_arguments)]
    async fn notify(
        &self,
        app_name: &str,
        replaces_id: u32,
        app_icon: &str,
        summary: &str,
        body: &str,
        actions: Vec<&str>,
        hints: HashMap<&str, Variant<'_>>,
        expire_timeout: i32,
    ) -> zbus::Result<u32>;
}

async fn resolve_character_icon_path(character_id: Option<&str>) -> Option<String> {
    let cid = character_id?.trim();
    if cid.is_empty() || boxxy_claw_protocol::characters::is_incognito_character(cid) {
        return None;
    }
    let avatar_path = {
        let catalog = boxxy_claw_protocol::characters::CHARACTER_CACHE.load();
        let info = catalog.iter().find(|c| c.config.id == cid)?;
        boxxy_claw_protocol::character_loader::resolve_character_avatar_path(info)?
    };
    if tokio::fs::try_exists(&avatar_path).await.unwrap_or(false) {
        Some(avatar_path.to_string_lossy().into_owned())
    } else {
        None
    }
}

/// Fire-and-forget desktop notification. Errors are logged, never raised —
/// the notification daemon might simply not be running (e.g. headless CI).
pub async fn send(conn: &Connection, title: &str, message: &str, character_id: Option<&str>) {
    let proxy = match FreedesktopNotificationsProxy::new(conn).await {
        Ok(p) => p,
        Err(e) => {
            log::debug!("notifier: no notification service available: {}", e);
            return;
        }
    };

    let custom_avatar = resolve_character_icon_path(character_id).await;
    let app_icon = custom_avatar.as_deref().unwrap_or(APP_ICON);

    let mut hints: HashMap<&str, Variant<'_>> = HashMap::with_capacity(2);
    hints.insert("desktop-entry", Variant::from(APP_ICON));
    if let Some(ref avatar_path) = custom_avatar {
        hints.insert("image-path", Variant::from(avatar_path.as_str()));
    }

    if let Err(e) = proxy
        .notify(
            APP_NAME,
            0,
            app_icon,
            title,
            message,
            Vec::new(),
            hints,
            EXPIRE_TIMEOUT_MS,
        )
        .await
    {
        log::warn!("notifier: Notify() failed: {}", e);
    }
}
