use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum NotificationLevel {
    Info,
    Success,
    Warning,
    Error,
    Update,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotificationAction {
    pub label: String,
    pub action_name: String, // Full action name like "win.apply-update"
    pub is_primary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Notification {
    pub id: String,
    pub level: NotificationLevel,
    pub title: String,
    pub message: String,
    pub icon_name: String,
    pub actions: Vec<NotificationAction>,
    pub details: Vec<(String, String)>, // Key-Value pairs for the popover (e.g. "Version": "v1.2")
    #[serde(default)]
    /// If true, the notification will not be displayed as an in-app `adw::Toast`.
    /// Useful for background tasks where the result is already visible in the Claw overlay.
    pub suppress_toast: bool,
    #[serde(default)]
    pub character_name: Option<String>,
    #[serde(default)]
    pub character_verb: Option<String>,
    #[serde(default)]
    pub character_color: Option<String>,
    #[serde(default)]
    pub avatar_path: Option<String>,
    #[serde(default)]
    pub focus_pane_id: Option<String>,
}

impl Notification {
    pub fn new_update(
        current_commit: &str,
        new_commit: &str,
        date: &str,
        url: &str,
        checksum_url: Option<String>,
    ) -> Self {
        let mut details = vec![
            ("Current Commit".to_string(), current_commit.to_string()),
            ("New Commit".to_string(), new_commit.to_string()),
            ("Source".to_string(), "github/nightly".to_string()),
            ("Date".to_string(), date.to_string()),
            ("Url".to_string(), url.to_string()),
        ];

        if let Some(checksum_url) = checksum_url {
            details.push(("ChecksumUrl".to_string(), checksum_url));
        }

        let message = "There is a new Boxxy version available".to_string();

        Self {
            id: "update-available".to_string(),
            level: NotificationLevel::Update,
            title: "Update Available".to_string(),
            message,
            icon_name: "boxxy-up-arrow-in-a-star-symbolic".to_string(),
            actions: vec![
                NotificationAction {
                    label: "Download".to_string(),
                    action_name: "win.start-download".to_string(),
                    is_primary: true,
                },
                NotificationAction {
                    label: "Later".to_string(),
                    action_name: "win.dismiss-notification".to_string(),
                    is_primary: false,
                },
            ],
            details,
            suppress_toast: false,
            character_name: None,
            character_verb: None,
            character_color: None,
            avatar_path: None,
            focus_pane_id: None,
        }
    }

    pub fn new_update_ready(version: &str) -> Self {
        Self {
            id: "update-ready".to_string(),
            level: NotificationLevel::Success,
            title: "Update Ready".to_string(),
            message: "The update has been downloaded and is ready to install.".to_string(),
            icon_name: "boxxy-up-arrow-in-a-star-symbolic".to_string(),
            actions: vec![
                NotificationAction {
                    label: "Restart to Update".to_string(),
                    action_name: "win.apply-update".to_string(),
                    is_primary: true,
                },
                NotificationAction {
                    label: "Later".to_string(),
                    action_name: "win.dismiss-notification".to_string(),
                    is_primary: false,
                },
            ],
            details: vec![("Version".to_string(), version.to_string())],
            suppress_toast: false,
            character_name: None,
            character_verb: None,
            character_color: None,
            avatar_path: None,
            focus_pane_id: None,
        }
    }

    pub fn new_info(message: String) -> Self {
        Self {
            id: uuid::Uuid::new_v4().to_string(),
            level: NotificationLevel::Info,
            title: "Information".to_string(),
            message,
            icon_name: "boxxy-chat-symbolic".to_string(),
            actions: vec![NotificationAction {
                label: "Dismiss".to_string(),
                action_name: "win.dismiss-notification".to_string(),
                is_primary: false,
            }],
            details: Vec::new(),
            suppress_toast: false,
            character_name: None,
            character_verb: None,
            character_color: None,
            avatar_path: None,
            focus_pane_id: None,
        }
    }
}
