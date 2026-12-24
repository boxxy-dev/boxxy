use crate::pty::registry::PtyRegistry;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use tokio::sync::{Notify, RwLock};

#[derive(Clone)]
pub struct AgentState {
    pub tracked_pids: Arc<RwLock<HashSet<u32>>>,
    /// Wakes idle PTY child-waiter tasks immediately when `set_foreground_tracking(pid, true)`
    /// enables `/proc` foreground polling, allowing untracked and detached shells to sleep
    /// with zero periodic timer wakeups.
    pub tracking_wakeup: Arc<Notify>,
    pub api_keys: Arc<RwLock<HashMap<String, String>>>,
    pub ollama_url: Arc<RwLock<String>>,
    /// Daemon-wide PTY session table. Carries viewer count, persistence
    /// flag, and (when detached) the reader task + ring buffer. See
    /// `crate::pty::registry` for the full lifecycle. Already
    /// cheap-cloneable via an internal `Arc`; don't double-wrap.
    pub pty_registry: PtyRegistry,
    /// PIDs requested for restoration by an external desktop companion while
    /// no Boxxy UI window was open. Drained by the first window that connects.
    pub pending_restores: Arc<RwLock<Vec<u32>>>,
    /// `(character_id, cwd)` entries requested via `RequestSpawnCharacter` while
    /// no Boxxy UI window was open. Drained by the first window that connects.
    pub pending_character_spawns: Arc<RwLock<Vec<(String, String)>>>,
    /// `(holder_id, session_id, character_id, cwd)` entries requested via
    /// `RequestContinueSession` while no Boxxy UI window was open. Drained by
    /// the first window that connects.
    #[allow(clippy::type_complexity)]
    pub pending_session_continuations: Arc<RwLock<Vec<(String, String, String, String)>>>,
}

impl Default for AgentState {
    fn default() -> Self {
        Self {
            tracked_pids: Arc::new(RwLock::new(HashSet::new())),
            tracking_wakeup: Arc::new(Notify::new()),
            api_keys: Arc::new(RwLock::new(HashMap::new())),
            ollama_url: Arc::new(RwLock::new(String::new())),
            pty_registry: PtyRegistry::new(),
            pending_restores: Arc::new(RwLock::new(Vec::new())),
            pending_character_spawns: Arc::new(RwLock::new(Vec::new())),
            pending_session_continuations: Arc::new(RwLock::new(Vec::new())),
        }
    }
}

impl AgentState {
    pub fn new() -> Self {
        Self::default()
    }
}
