//! Workspace files for `@` completion: scanned on a worker, cached per folder, and ranked by a
//! fuzzy match weighted by how often and how recently each was picked.

use std::cmp::Ordering;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant, UNIX_EPOCH};

use boxxy_core_widgets::AutocompleteItem;
use frizbee::{Config, Matcher};
use ignore::WalkBuilder;
use parking_lot::Mutex;

use super::frecency::Frecency;

/// Older indexes are scanned again while they are in use.
const INDEX_TTL: Duration = Duration::from_secs(5);
const MAX_CACHED_ROOTS: usize = 12;
const MAX_ENTRIES: usize = 25_000;
const MAX_DEPTH: usize = 12;
/// The home folder and `/` are too large to index in full.
const MAX_SHALLOW_ENTRIES: usize = 8_000;
const SHALLOW_DEPTH: usize = 3;
pub const MAX_RESULTS: usize = 30;

const IGNORED_DIRS: &[&str] = &[
    ".git",
    "target",
    "node_modules",
    ".flatpak-builder",
    ".direnv",
    "__pycache__",
    ".venv",
    "venv",
    ".next",
    "dist",
    "build",
    ".cache",
];

/// Paths never offered, besides those in the user's `BLACKLIST.md`.
const SECRET_PATHS: &[&str] = &[
    "/etc/shadow",
    "/etc/gshadow",
    "/root/.ssh",
    ".ssh/id_rsa",
    ".ssh/id_ed25519",
];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WorkspaceEntry {
    /// Relative to the indexed folder. Ends with `/` for folders.
    pub rel_path: String,
    pub is_dir: bool,
    pub size_bytes: u64,
    pub mtime_secs: u64,
}

impl WorkspaceEntry {
    fn depth(&self) -> usize {
        self.rel_path.trim_end_matches('/').matches('/').count()
    }
}

struct Indexed {
    at: Instant,
    entries: Arc<[WorkspaceEntry]>,
}

#[derive(Default)]
struct Indexes {
    roots: HashMap<PathBuf, Indexed>,
    scanning: HashSet<PathBuf>,
}

static INDEXES: LazyLock<Mutex<Indexes>> = LazyLock::new(Mutex::default);

/// The last scan of `root`, if there was one.
#[must_use]
pub fn cached(root: &Path) -> Option<Arc<[WorkspaceEntry]>> {
    INDEXES.lock().roots.get(root).map(|i| i.entries.clone())
}

/// Puts a finished scan in the cache.
pub fn store(root: PathBuf, entries: Vec<WorkspaceEntry>) {
    let mut indexes = INDEXES.lock();
    indexes.scanning.remove(&root);
    if !indexes.roots.contains_key(&root)
        && indexes.roots.len() >= MAX_CACHED_ROOTS
        && let Some(oldest) = indexes
            .roots
            .iter()
            .min_by_key(|(_, i)| i.at)
            .map(|(root, _)| root.clone())
    {
        indexes.roots.remove(&oldest);
    }
    let indexed = Indexed {
        at: Instant::now(),
        entries: entries.into(),
    };
    indexes.roots.insert(root, indexed);
}

/// Scans `root` on a worker unless its index is fresh or on its way, then calls `done`.
pub fn refresh(root: PathBuf, done: impl FnOnce() + Send + 'static) {
    {
        let mut indexes = INDEXES.lock();
        let fresh = indexes
            .roots
            .get(&root)
            .is_some_and(|i| i.at.elapsed() < INDEX_TTL);
        if fresh || !indexes.scanning.insert(root.clone()) {
            return;
        }
    }
    boxxy_sys_utils::runtime().spawn_blocking(move || {
        super::frecency::load();
        let entries = scan(&root);
        store(root, entries);
        done();
    });
}

/// Lists the files and folders below `root` that git does not ignore. Blocks.
#[must_use]
pub fn scan(root: &Path) -> Vec<WorkspaceEntry> {
    let shallow = root == Path::new("/") || std::env::home_dir().is_some_and(|home| home == root);
    let (max_entries, max_depth) = if shallow {
        (MAX_SHALLOW_ENTRIES, SHALLOW_DEPTH)
    } else {
        (MAX_ENTRIES, MAX_DEPTH)
    };
    let secrets = secret_paths();
    let walker = WalkBuilder::new(root)
        .hidden(false)
        .follow_links(false)
        .max_depth(Some(max_depth))
        .filter_entry(move |entry| {
            let name = entry.file_name().to_str().unwrap_or_default();
            entry.depth() == 0
                || !entry.file_type().is_some_and(|t| t.is_dir())
                || !(IGNORED_DIRS.contains(&name) || shallow && name.starts_with('.'))
        })
        .build();
    let mut entries = Vec::new();
    for entry in walker.flatten() {
        let path = entry.path().to_string_lossy();
        if secrets.iter().any(|s| path.contains(s.as_str())) {
            continue;
        }
        let Some(rel) = entry
            .path()
            .strip_prefix(root)
            .ok()
            .and_then(Path::to_str)
            .filter(|rel| !rel.is_empty())
        else {
            continue;
        };
        let Some(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            entries.push(WorkspaceEntry {
                rel_path: format!("{rel}/"),
                is_dir: true,
                ..WorkspaceEntry::default()
            });
        } else if kind.is_file() {
            let meta = entry.metadata().ok();
            let mtime = meta
                .as_ref()
                .and_then(|m| m.modified().ok())
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok());
            entries.push(WorkspaceEntry {
                rel_path: rel.to_string(),
                is_dir: false,
                size_bytes: meta.as_ref().map_or(0, std::fs::Metadata::len),
                mtime_secs: mtime.map_or(0, |d| d.as_secs()),
            });
        }
        if entries.len() >= max_entries {
            break;
        }
    }
    entries
}

fn secret_paths() -> Vec<String> {
    let custom = boxxy_sys_utils::get_config_dir()
        .join("boxxyclaw")
        .join("BLACKLIST.md");
    let custom = std::fs::read_to_string(custom).unwrap_or_default();
    SECRET_PATHS
        .iter()
        .copied()
        .chain(custom.lines().map(str::trim))
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(str::to_string)
        .collect()
}

/// Splits a line range off an `@` query: `#20-45` or `:20-45`, also with `L` before the numbers
/// or still being typed.
#[must_use]
pub fn split_line_range(query: &str) -> (&str, Option<&str>) {
    let Some(at) = query.rfind(['#', ':']).filter(|at| *at > 0) else {
        return (query, None);
    };
    let number = |s: &str| {
        let digits = s.strip_prefix(['L', 'l']).unwrap_or(s);
        digits.bytes().all(|b| b.is_ascii_digit())
    };
    let tail = &query[at + 1..];
    let is_range = match tail.split_once('-') {
        Some((start, end)) => !start.is_empty() && number(start) && number(end),
        None => number(tail),
    };
    if is_range {
        (&query[..at], Some(&query[at..]))
    } else {
        (query, None)
    }
}

/// Where an `@` query looks for files.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileQuery<'a> {
    pub root: PathBuf,
    /// What stands for `root` in the text: empty, `../`, `~/` or an absolute folder.
    prefix: String,
    path: &'a str,
    range: Option<&'a str>,
}

impl<'a> FileQuery<'a> {
    /// `None` when there is no such folder to look in.
    #[must_use]
    pub fn parse(cwd: &Path, query: &'a str) -> Option<Self> {
        let (path, range) = split_line_range(query);
        let at = |root: PathBuf, prefix: &str, path| Self {
            root,
            prefix: prefix.to_string(),
            path,
            range,
        };
        if path == "~" || path.starts_with("~/") {
            let rest = path.get(2..).unwrap_or_default();
            return Some(at(std::env::home_dir()?, "~/", rest));
        }
        if let Some(slash) = path.rfind('/').filter(|_| path.starts_with('/')) {
            let (dir, rest) = path.split_at(slash + 1);
            return Some(at(PathBuf::from(dir), dir, rest));
        }
        if cwd.as_os_str().is_empty() {
            return None;
        }
        let mut root = cwd;
        let mut rest = if path == ".." { "../" } else { path };
        let mut prefix = String::new();
        while let Some(below) = rest.strip_prefix("../") {
            root = root.parent().unwrap_or(root);
            prefix.push_str("../");
            rest = below;
        }
        let rest = rest.strip_prefix("./").unwrap_or(rest);
        Some(at(root.to_path_buf(), &prefix, rest))
    }

    /// The best matches among `entries`, as completion rows.
    #[must_use]
    pub fn complete(&self, entries: &[WorkspaceEntry]) -> Vec<AutocompleteItem> {
        super::frecency::with(|frecency| {
            rank(entries, self, frecency)
                .into_iter()
                .map(|entry| self.item(entry))
                .collect()
        })
    }

    fn item(&self, entry: &WorkspaceEntry) -> AutocompleteItem {
        let range = self.range.filter(|_| !entry.is_dir).unwrap_or_default();
        let path = format!("{}{}{range}", self.prefix, entry.rel_path);
        let (icon, detail) = if entry.is_dir {
            ("boxxy-folder-open-symbolic", "Folder".to_string())
        } else {
            let is_image = is_image(&entry.rel_path);
            let size = format_size(entry.size_bytes);
            let detail = match range.trim_start_matches(['#', ':', 'L', 'l']) {
                "" if is_image => format!("Image · {size}"),
                "" => size,
                lines => format!("L{lines}"),
            };
            let icon = if is_image {
                "boxxy-image-symbolic"
            } else {
                "boxxy-file-symbolic"
            };
            (icon, detail)
        };
        let insert = format!("@{path}");
        AutocompleteItem::new(format!("file-{path}"), path, insert)
            .icon(icon)
            .detail(detail)
    }
}

fn is_image(path: &str) -> bool {
    Path::new(path)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| {
            ["png", "jpg", "jpeg", "webp", "svg", "gif"]
                .iter()
                .any(|e| ext.eq_ignore_ascii_case(e))
        })
}

#[expect(clippy::cast_precision_loss, reason = "shown with one decimal")]
fn format_size(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    let kb = bytes as f64 / KB;
    if bytes < 1024 {
        format!("{bytes} B")
    } else if kb < KB {
        format!("{kb:.1} KB")
    } else {
        format!("{:.1} MB", kb / KB)
    }
}

/// Sorts only as much as is kept.
fn top<T>(mut items: Vec<T>, compare: impl Fn(&T, &T) -> Ordering) -> Vec<T> {
    if items.len() > MAX_RESULTS {
        items.select_nth_unstable_by(MAX_RESULTS, &compare);
        items.truncate(MAX_RESULTS);
    }
    items.sort_by(compare);
    items
}

fn rank<'e>(
    entries: &'e [WorkspaceEntry],
    query: &FileQuery<'_>,
    frecency: &Frecency,
) -> Vec<&'e WorkspaceEntry> {
    // Only files have lines.
    let candidates: Vec<&WorkspaceEntry> = entries
        .iter()
        .filter(|e| query.range.is_none() || !e.is_dir)
        .collect();
    let picked = frecency.below(&query.root);
    let weight = |e: &WorkspaceEntry| {
        let path = e.rel_path.trim_end_matches('/');
        picked.get(path).copied().unwrap_or(0.0)
    };

    if query.path.is_empty() {
        let weighted = candidates.into_iter().map(|e| (e, weight(e))).collect();
        let best = top(weighted, |(a, wa), (b, wb)| {
            wb.total_cmp(wa)
                .then_with(|| a.is_dir.cmp(&b.is_dir))
                .then_with(|| a.depth().cmp(&b.depth()))
                .then_with(|| b.mtime_secs.cmp(&a.mtime_secs))
                .then_with(|| a.rel_path.cmp(&b.rel_path))
        });
        return best.into_iter().map(|(e, _)| e).collect();
    }

    // `@crates/` lists what is in that folder.
    if query.path.ends_with('/') {
        let children: Vec<_> = candidates
            .iter()
            .copied()
            .filter(|e| {
                e.rel_path.strip_prefix(query.path).is_some_and(|rest| {
                    let name = rest.trim_end_matches('/');
                    !name.is_empty() && !name.contains('/')
                })
            })
            .collect();
        if !children.is_empty() {
            return top(children, |a, b| {
                b.is_dir
                    .cmp(&a.is_dir)
                    .then_with(|| a.rel_path.cmp(&b.rel_path))
            });
        }
    }

    let paths: Vec<&str> = candidates.iter().map(|e| e.rel_path.as_str()).collect();
    let find = |typos| {
        let config = Config::default().max_typos(Some(typos));
        Matcher::new(query.path, &config).match_list(&paths)
    };
    let mut matches = find(0);
    if matches.is_empty() && query.path.len() >= 4 {
        matches = find(1);
    }
    let wanted = query.path.to_lowercase();
    let scored = matches
        .into_iter()
        .filter_map(|m| {
            let entry = *candidates.get(m.index as usize)?;
            let path = entry.rel_path.to_lowercase();
            let name = path.trim_end_matches('/').rsplit('/').next()?;
            let mut score = f64::from(m.score);
            if name == wanted {
                score += 200.0;
            } else if name.starts_with(&wanted) {
                score += 90.0;
            } else if name.contains(&wanted) {
                score += 45.0;
            }
            if path.starts_with(&wanted) {
                score += 60.0;
            }
            Some((entry, score * weight(entry).mul_add(0.35, 1.0)))
        })
        .collect();
    let best = top(scored, |(a, sa), (b, sb)| {
        sb.total_cmp(sa)
            .then_with(|| a.rel_path.len().cmp(&b.rel_path.len()))
            .then_with(|| a.rel_path.cmp(&b.rel_path))
    });
    best.into_iter().map(|(e, _)| e).collect()
}
