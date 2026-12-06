//! Daemon-wide notification DTOs (`boxxy-agent` → `boxxy-window`).
//!
//! Carries system-level daemon warnings and errors (character hot-reload parse failures,
//! MCP permanent configuration/auth challenges, Ghost-Mode Dream Cycle credential errors,
//! OS file-watcher exhaustion, and legacy DB `.bak` resets) across D-Bus without coupling
//! `boxxy-claw-protocol` or `boxxy-agent` to GTK widget types or `"win.*"` action strings.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum DaemonNotificationLevel {
    Info,
    Warning,
    Error,
}

/// Semantic UI navigation targets triggered when the user clicks a toast's action button.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum DaemonNotificationTarget {
    /// Opens Preferences directly on a category slug from `PREFERENCE_CATEGORIES`
    /// (e.g. `"mcp"`, `"characters"`, `"apis"`, `"skills"`).
    OpenPreferencesPage(String),
    /// Opens `GlobalModelSelectorDialog` (optionally pre-selecting a character UUID or the Dreams tab).
    OpenModelSelection {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        character_id: Option<String>,
        #[serde(default, skip_serializing_if = "std::ops::Not::not")]
        open_dreams: bool,
    },
    /// Opens `<config_dir>/boxxyclaw/characters/` in the system file manager.
    OpenCharactersFolder,
    /// Opens `<config_dir>/boxxyclaw/` in the system file manager (e.g. to inspect `boxxy.db.bak`).
    OpenClawDataFolder,
    /// Raises the window and focuses the specified terminal pane.
    FocusPane { pane_id: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonNotificationAction {
    pub label: String,
    pub target: DaemonNotificationTarget,
}

impl DaemonNotificationAction {
    #[must_use]
    pub fn new(label: impl Into<String>, target: DaemonNotificationTarget) -> Self {
        Self {
            label: label.into(),
            target,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DaemonNotification {
    /// Stable deduplication key (e.g. `"character:reload"`, `"mcp:fault:github"`, `"dreaming:auth"`).
    /// Coalesces repeated faults in the daemon queue and suppresses duplicate toasts while latched.
    pub dedup_key: String,
    pub level: DaemonNotificationLevel,
    pub title: String,
    pub message: String,
    /// When `true`, sets `adw::Toast` timeout to `0` (remains visible until dismissed or clicked);
    /// otherwise uses a readable non-blocking timeout.
    #[serde(default)]
    pub persistent: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub action: Option<DaemonNotificationAction>,
}

impl DaemonNotification {
    #[must_use]
    pub fn new(
        dedup_key: impl Into<String>,
        level: DaemonNotificationLevel,
        title: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            dedup_key: dedup_key.into(),
            level,
            title: title.into(),
            message: message.into(),
            persistent: false,
            action: None,
        }
    }

    #[must_use]
    pub const fn with_persistent(mut self, persistent: bool) -> Self {
        self.persistent = persistent;
        self
    }

    #[must_use]
    pub fn with_action(
        mut self,
        label: impl Into<String>,
        target: DaemonNotificationTarget,
    ) -> Self {
        self.action = Some(DaemonNotificationAction::new(label, target));
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn daemon_notification_roundtrips_all_targets_and_defaults() {
        let notif = DaemonNotification::new(
            "mcp:fault:alpha",
            DaemonNotificationLevel::Error,
            "MCP 'alpha' Needs Auth",
            "Server returned HTTP 401 Unauthorized.",
        )
        .with_persistent(true)
        .with_action(
            "MCP Settings",
            DaemonNotificationTarget::OpenPreferencesPage("mcp".to_string()),
        );

        let json = serde_json::to_string(&notif).expect("serialize DaemonNotification");
        let decoded: DaemonNotification =
            serde_json::from_str(&json).expect("deserialize DaemonNotification");
        assert_eq!(decoded, notif);

        // Minimal payload without optional fields deserializes cleanly.
        let minimal_json = r#"{"dedup_key":"watcher:limit","level":"Warning","title":"Watch Limit","message":"Reached max_user_watches"}"#;
        let minimal: DaemonNotification =
            serde_json::from_str(minimal_json).expect("deserialize minimal notification");
        assert!(!minimal.persistent);
        assert!(minimal.action.is_none());

        for target in [
            DaemonNotificationTarget::OpenModelSelection {
                character_id: None,
                open_dreams: false,
            },
            DaemonNotificationTarget::OpenModelSelection {
                character_id: None,
                open_dreams: true,
            },
            DaemonNotificationTarget::OpenModelSelection {
                character_id: Some("char-1".to_string()),
                open_dreams: false,
            },
            DaemonNotificationTarget::OpenCharactersFolder,
            DaemonNotificationTarget::OpenClawDataFolder,
            DaemonNotificationTarget::FocusPane {
                pane_id: "pane-42".to_string(),
            },
        ] {
            let encoded = serde_json::to_string(&target).expect("serialize target");
            let roundtrip: DaemonNotificationTarget =
                serde_json::from_str(&encoded).expect("deserialize target");
            assert_eq!(roundtrip, target);
        }
    }
}
