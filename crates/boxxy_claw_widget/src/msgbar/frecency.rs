//! Remembers which files were picked with `@`, and how recently, across restarts.

use std::collections::HashMap;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

const MAX_FILES: usize = 1_000;
const DAY_MS: f64 = 86_400_000.0;

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Pick {
    path: String,
    frequency: u32,
    last_open_ms: u64,
}

impl Pick {
    #[expect(clippy::cast_precision_loss, reason = "a rough weight")]
    fn weight(&self, now_ms: u64) -> f64 {
        let days = now_ms.saturating_sub(self.last_open_ms) as f64 / DAY_MS;
        f64::from(self.frequency) / (1.0 + days)
    }
}

#[derive(Default)]
pub(super) struct Frecency {
    loaded: bool,
    picks: HashMap<String, Pick>,
}

static FRECENCY: LazyLock<Mutex<Frecency>> = LazyLock::new(Mutex::default);
/// Held while the file is written, so writes do not mix.
static WRITING: Mutex<()> = Mutex::new(());

fn file_path() -> PathBuf {
    boxxy_sys_utils::get_config_dir()
        .join("cache")
        .join("file_frecency.jsonl")
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

pub(super) fn with<R>(f: impl FnOnce(&Frecency) -> R) -> R {
    f(&FRECENCY.lock())
}

/// Reads the saved picks once. Blocks.
pub(super) fn load() {
    if FRECENCY.lock().loaded {
        return;
    }
    let text = std::fs::read_to_string(file_path()).unwrap_or_default();
    let mut frecency = FRECENCY.lock();
    if !std::mem::replace(&mut frecency.loaded, true) {
        frecency.merge(&text);
    }
}

/// Counts a pick of `path`, an `@` mention without its `@` and line range.
pub(super) fn record(root: &Path, path: &str) {
    let path = match path.strip_prefix("~/") {
        Some(rest) => std::env::home_dir().unwrap_or_default().join(rest),
        None => root.join(path),
    };
    {
        let mut frecency = FRECENCY.lock();
        frecency.add(&path, now_ms());
        // Files are only offered after `load`, except in tests.
        if !frecency.loaded {
            return;
        }
    }
    boxxy_sys_utils::runtime().spawn_blocking(move || {
        let _writing = WRITING.lock();
        if let Err(err) = save(&path) {
            log::warn!("Failed to save picked files: {err}");
        }
    });
}

/// Appends one pick, or rewrites the file once it holds too many.
fn save(path: &Path) -> std::io::Result<()> {
    let (lines, compact) = {
        let mut frecency = FRECENCY.lock();
        let compact = frecency.prune();
        let lines: String = if compact {
            frecency.picks.values().filter_map(line).collect()
        } else {
            let pick = frecency.picks.get(path.to_string_lossy().as_ref());
            pick.and_then(line).unwrap_or_default()
        };
        (lines, compact)
    };
    let file = file_path();
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    if compact {
        return std::fs::write(file, lines);
    }
    std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)?
        .write_all(lines.as_bytes())
}

fn line(pick: &Pick) -> Option<String> {
    serde_json::to_string(pick).ok().map(|json| json + "\n")
}

impl Frecency {
    /// Adds saved picks. A later line replaces an earlier one for the same file.
    fn merge(&mut self, text: &str) {
        let mut saved: HashMap<String, Pick> = HashMap::new();
        for pick in text
            .lines()
            .filter_map(|l| serde_json::from_str::<Pick>(l).ok())
        {
            saved.insert(pick.path.clone(), pick);
        }
        for (path, pick) in saved {
            self.picks
                .entry(path)
                .and_modify(|new| new.frequency = new.frequency.saturating_add(pick.frequency))
                .or_insert(pick);
        }
    }

    pub(super) fn add(&mut self, path: &Path, now_ms: u64) {
        let path = path.to_string_lossy();
        let path = path.trim_end_matches('/').to_string();
        let pick = self.picks.entry(path.clone()).or_insert(Pick {
            path,
            frequency: 0,
            last_open_ms: 0,
        });
        pick.frequency = pick.frequency.saturating_add(1);
        pick.last_open_ms = now_ms;
    }

    /// Drops the oldest picks beyond the limit, with room to spare. `false` when all fit.
    fn prune(&mut self) -> bool {
        if self.picks.len() <= MAX_FILES {
            return false;
        }
        let mut picks: Vec<Pick> = self.picks.drain().map(|(_, pick)| pick).collect();
        picks.sort_by_key(|p| std::cmp::Reverse(p.last_open_ms));
        picks.truncate(MAX_FILES * 9 / 10);
        self.picks = picks.into_iter().map(|p| (p.path.clone(), p)).collect();
        true
    }

    /// Weights of the files below `root`, by relative path.
    pub(super) fn below(&self, root: &Path) -> HashMap<&str, f64> {
        let now = now_ms();
        self.picks
            .values()
            .filter_map(|p| {
                let rel = Path::new(&p.path).strip_prefix(root).ok()?.to_str()?;
                Some((rel, p.weight(now)))
            })
            .collect()
    }
}
