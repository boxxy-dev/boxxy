use crate::store::atomic_write_file;
use arc_swap::ArcSwap;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;
use std::sync::{Arc, LazyLock};

static APP_STATE_PERSIST_LOCK: Mutex<()> = Mutex::new(());
pub(crate) static APP_STATE_CACHE: LazyLock<ArcSwap<AppState>> =
    LazyLock::new(|| ArcSwap::from_pointee(AppState::default()));

#[derive(Debug, Serialize, Deserialize, Clone, PartialEq, Eq)]
#[serde(default)]
pub struct AppState {
    pub sidebar_visible: bool,
    pub active_sidebar_page: String,
    pub window_width: i32,
    pub window_height: i32,
    pub is_maximized: bool,
    /// The desktop's interface font at the last launch, as a Pango description (`Lexend, 11`),
    /// used until the desktop answers.
    pub interface_font: Option<String>,
}

impl Default for AppState {
    fn default() -> Self {
        Self {
            sidebar_visible: false,
            active_sidebar_page: "claw".to_string(),
            window_width: 1200,
            window_height: 800,
            is_maximized: false,
            interface_font: None,
        }
    }
}

impl AppState {
    fn get_path() -> Option<PathBuf> {
        let config_dir = boxxy_sys_utils::get_config_dir();
        if !config_dir.exists() {
            fs::create_dir_all(&config_dir).ok()?;
        }
        Some(config_dir.join("state.json"))
    }

    pub fn init() {
        let state = if let Some(path) = Self::get_path()
            && let Ok(content) = fs::read_to_string(path)
            && !content.trim().is_empty()
            && let Ok(mut s) = serde_json::from_str::<Self>(&content)
        {
            if s.active_sidebar_page == "assistant" {
                s.active_sidebar_page = "claw".to_string();
            }
            s.window_width = s.window_width.max(320);
            s.window_height = s.window_height.max(240);
            s
        } else {
            Self::default()
        };
        APP_STATE_CACHE.store(Arc::new(state));
    }

    #[must_use]
    pub fn load() -> Self {
        (**APP_STATE_CACHE.load()).clone()
    }

    /// Atomically updates the state, persisting only on change.
    pub fn update(mutator: impl FnOnce(&mut Self)) {
        let _guard = APP_STATE_PERSIST_LOCK.lock();
        let current = Self::load();
        let mut next = current.clone();
        mutator(&mut next);
        if next != current {
            next.persist();
        }
    }

    pub fn save(&self) {
        let _guard = APP_STATE_PERSIST_LOCK.lock();
        self.persist();
    }

    fn persist(&self) {
        APP_STATE_CACHE.store(Arc::new(self.clone()));
        if let Some(path) = Self::get_path() {
            match serde_json::to_string_pretty(self) {
                Ok(content) => {
                    if let Err(e) = atomic_write_file(&path, &content) {
                        log::warn!("Failed to persist app state to '{}': {e}", path.display());
                    }
                }
                Err(e) => {
                    log::warn!("Failed to serialize app state: {e}");
                }
            }
        }
    }
}
