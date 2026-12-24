//! Persistent `bookmarks.json` + per-script file store with in-memory script cache
//! and `BOOKMARKS_EVENT_BUS` notifications.

use crate::{Bookmark, BookmarkEntry, ScriptLanguage};
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, OnceLock};
use tokio::sync::broadcast;
pub use tokio::sync::broadcast::error::RecvError as BroadcastRecvError;
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum BookmarkEvent {
    Added(Bookmark),
    Updated(Bookmark),
    Removed(Uuid),
    Reordered(Vec<Uuid>),
    Reloaded,
}

pub static BOOKMARKS_EVENT_BUS: LazyLock<broadcast::Sender<BookmarkEvent>> = LazyLock::new(|| {
    let (tx, _) = broadcast::channel(32);
    tx
});

/// Held for a whole change, so that two changes at once cannot undo each other.
static CHANGING: Mutex<()> = Mutex::new(());

static BOOKMARKS_CACHE: OnceLock<RwLock<BookmarksData>> = OnceLock::new();

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
struct BookmarksData {
    pub bookmarks: Vec<Bookmark>,
    pub order: Vec<Uuid>,
    /// In-memory cache of filename -> script contents to avoid synchronous disk
    /// reads on the UI thread during virtualized scrolling and sidebar rendering.
    #[serde(skip)]
    pub scripts: HashMap<String, String>,
}

impl BookmarksData {
    fn index_of(&self, id: Uuid) -> io::Result<usize> {
        let found = self.bookmarks.iter().position(|b| b.id == id);
        found.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "This bookmark is gone"))
    }
}

/// Writes next to `path` and swaps the file in, so a failed write leaves the old one whole.
fn replace_file(path: &Path, content: &str) -> io::Result<()> {
    let mut partial = path.as_os_str().to_owned();
    partial.push(".tmp");
    let partial = PathBuf::from(partial);
    fs::write(&partial, content)
        .and_then(|()| fs::rename(&partial, path))
        .inspect_err(|_| {
            let _ = fs::remove_file(&partial);
        })
}

/// The extension of a script's name, with its dot.
fn script_extension(name: &str) -> Option<&str> {
    let ext = &name[name.rfind(['.', ','])?..];
    matches!(&ext[1..], "sh" | "py" | "js" | "rb").then_some(ext)
}

/// `name` with the extension of its old file, unless it brings its own.
pub(crate) fn keep_extension(name: &str, old_filename: &str) -> String {
    match (script_extension(name), script_extension(old_filename)) {
        (None, Some(kept)) => format!("{}{kept}", name.trim()),
        _ => name.to_string(),
    }
}

pub struct BookmarksManager;

impl BookmarksManager {
    #[allow(clippy::unnecessary_wraps)]
    fn get_base_dir() -> Option<PathBuf> {
        let config_dir = boxxy_sys_utils::get_config_dir().join("bookmarks");
        if !config_dir.exists() {
            let _ = fs::create_dir_all(&config_dir);
        }
        Some(config_dir)
    }

    fn get_index_path() -> Option<PathBuf> {
        Self::get_base_dir().map(|d| d.join("bookmarks.json"))
    }

    fn get_script_path(filename: &str) -> Option<PathBuf> {
        Self::get_base_dir().map(|d| d.join(filename))
    }

    #[must_use]
    pub fn get_runs_dir() -> Option<PathBuf> {
        let config_dir = boxxy_sys_utils::get_config_dir();
        let runs_dir = config_dir.join("cache").join("bookmarks").join("runs");
        if !runs_dir.exists() {
            let _ = fs::create_dir_all(&runs_dir);
        }
        Some(runs_dir)
    }

    /// Saves a filled-in script as a new executable file and returns its path. Blocks on the disk.
    pub fn write_run(filename: &str, script: &str) -> io::Result<PathBuf> {
        let dir = Self::get_runs_dir().ok_or(io::ErrorKind::NotFound)?;
        let name = Path::new(filename)
            .file_name()
            .map_or_else(|| "script".into(), |n| n.to_string_lossy());
        let (stem, ext) = match name.rfind('.') {
            Some(dot) => name.split_at(dot),
            None => (&*name, ""),
        };
        let id = Uuid::new_v4().simple().to_string();
        let path = dir.join(format!("{stem}-{}{ext}", &id[..6]));
        fs::write(&path, script)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o755))?;
        }
        Ok(path)
    }

    pub fn clean_runs_dir() {
        if let Some(runs_dir) = Self::get_runs_dir() {
            let _ = fs::remove_dir_all(&runs_dir);
            let _ = fs::create_dir_all(&runs_dir);
        }
    }

    fn load_from_disk() -> BookmarksData {
        let mut data = BookmarksData::default();
        if let Some(path) = Self::get_index_path()
            && let Ok(content) = fs::read_to_string(path)
            && let Ok(d) = serde_json::from_str::<BookmarksData>(&content)
        {
            data = d;
        }

        if data.order.len() != data.bookmarks.len() {
            data.order = data.bookmarks.iter().map(|b| b.id).collect();
        }

        let mut migrated = false;
        let existing_bookmarks = data.bookmarks.clone();
        for bm in &mut data.bookmarks {
            if !bm.script.is_empty() {
                if bm.filename.is_empty() {
                    bm.filename = Self::generate_unique_filename_in(
                        &existing_bookmarks,
                        &bm.name,
                        &bm.script,
                        Some(bm.id),
                    );
                }
                if let Some(path) = Self::get_script_path(&bm.filename) {
                    let _ = fs::write(path, &bm.script);
                    data.scripts.insert(bm.filename.clone(), bm.script.clone());
                    bm.script.clear();
                    migrated = true;
                }
            } else if !bm.filename.is_empty()
                && let Some(path) = Self::get_script_path(&bm.filename)
                && let Ok(script_content) = fs::read_to_string(path)
            {
                data.scripts.insert(bm.filename.clone(), script_content);
            }
        }

        if migrated
            && let Some(path) = Self::get_index_path()
            && let Ok(content) = serde_json::to_string_pretty(&data)
        {
            let _ = fs::write(path, content);
        }

        data
    }

    pub fn init() {
        Self::clean_runs_dir();
        let _ = BOOKMARKS_CACHE.get_or_init(|| RwLock::new(Self::load_from_disk()));
    }

    /// Reads everything from the disk again and tells the listeners. Blocks on the disk.
    pub fn reload() {
        *Self::cache().write() = Self::load_from_disk();
        let _ = BOOKMARKS_EVENT_BUS.send(BookmarkEvent::Reloaded);
    }

    fn cache() -> &'static RwLock<BookmarksData> {
        BOOKMARKS_CACHE.get_or_init(|| RwLock::new(Self::load_from_disk()))
    }

    fn get_data() -> BookmarksData {
        Self::cache().read().clone()
    }

    /// Writes the index, then shows the change to readers. A failed write changes nothing.
    fn save_data(data: BookmarksData) -> io::Result<()> {
        let path = Self::get_index_path().ok_or(io::ErrorKind::NotFound)?;
        replace_file(&path, &serde_json::to_string_pretty(&data)?)?;
        *Self::cache().write() = data;
        Ok(())
    }

    fn script_path(filename: &str) -> io::Result<PathBuf> {
        Self::get_script_path(filename).ok_or_else(|| io::ErrorKind::NotFound.into())
    }

    /// Every bookmark in order with its script. Reads scripts that are not cached from the disk.
    #[must_use]
    pub fn entries() -> Vec<BookmarkEntry> {
        Self::list()
            .into_iter()
            .map(|bookmark| {
                let script = Self::get_script(&bookmark.filename);
                BookmarkEntry::from_bookmark(bookmark, script)
            })
            .collect()
    }

    #[must_use]
    pub fn list() -> Vec<Bookmark> {
        let data = Self::get_data();
        let mut sorted = Vec::with_capacity(data.bookmarks.len());

        for id in &data.order {
            if let Some(bm) = data.bookmarks.iter().find(|b| &b.id == id) {
                sorted.push(bm.clone());
            }
        }

        for bm in data.bookmarks {
            if !data.order.contains(&bm.id) {
                sorted.push(bm);
            }
        }

        sorted
    }

    #[must_use]
    pub fn count() -> usize {
        Self::cache().read().bookmarks.len()
    }

    pub fn add(name: String, script: String) -> io::Result<Bookmark> {
        let _changing = CHANGING.lock();
        let mut data = Self::get_data();
        let filename = Self::generate_unique_filename_in(&data.bookmarks, &name, &script, None);
        let path = Self::script_path(&filename)?;
        replace_file(&path, &script)?;

        data.scripts.insert(filename.clone(), script.clone());
        let mut bookmark = Bookmark::new(name, String::new(), filename);
        data.bookmarks.push(bookmark.clone());
        data.order.push(bookmark.id);
        if let Err(err) = Self::save_data(data) {
            let _ = fs::remove_file(path);
            return Err(err);
        }

        bookmark.script = script;
        let _ = BOOKMARKS_EVENT_BUS.send(BookmarkEvent::Added(bookmark.clone()));
        Ok(bookmark)
    }

    /// Replaces the name and the script. A new name also renames the script file.
    pub fn update(id: Uuid, name: String, script: String) -> io::Result<Bookmark> {
        let _changing = CHANGING.lock();
        let mut data = Self::get_data();
        let idx = data.index_of(id)?;
        let old = data.bookmarks[idx].clone();
        let filename = if old.name == name && !old.filename.is_empty() {
            old.filename.clone()
        } else {
            let named = keep_extension(&name, &old.filename);
            Self::generate_unique_filename_in(&data.bookmarks, &named, &script, Some(id))
        };
        let path = Self::script_path(&filename)?;
        replace_file(&path, &script)?;

        let moved = filename != old.filename;
        let old_script = data.scripts.remove(&old.filename);
        data.scripts.insert(filename.clone(), script.clone());
        data.bookmarks[idx].name = name;
        data.bookmarks[idx].filename = filename;
        let mut updated = data.bookmarks[idx].clone();
        if let Err(err) = Self::save_data(data) {
            let _ = match old_script {
                Some(script) if !moved => replace_file(&path, &script),
                _ => fs::remove_file(path),
            };
            return Err(err);
        }
        if moved && !old.filename.is_empty() {
            let _ = fs::remove_file(Self::script_path(&old.filename)?);
        }

        updated.script = script;
        let _ = BOOKMARKS_EVENT_BUS.send(BookmarkEvent::Updated(updated.clone()));
        Ok(updated)
    }

    /// Changes the name and the script's filename, which keeps its extension. A missing script
    /// stays missing under its old filename, so that putting the file back still works.
    pub fn rename(id: Uuid, name: String) -> io::Result<()> {
        let script = {
            let data = Self::cache().read();
            data.bookmarks[data.index_of(id)?].filename.clone()
        };
        let script = Self::get_script(&script);

        let _changing = CHANGING.lock();
        let mut data = Self::get_data();
        let idx = data.index_of(id)?;
        let old = data.bookmarks[idx].filename.clone();
        let mut moved = None;
        if let Some(script) = script {
            let named = keep_extension(&name, &old);
            let filename =
                Self::generate_unique_filename_in(&data.bookmarks, &named, &script, Some(id));
            if filename != old {
                let paths = (Self::script_path(&old)?, Self::script_path(&filename)?);
                fs::rename(&paths.0, &paths.1)?;
                moved = Some(paths);
                data.scripts.remove(&old);
                data.scripts.insert(filename.clone(), script);
                data.bookmarks[idx].filename = filename;
            }
        }
        data.bookmarks[idx].name = name;
        let renamed = data.bookmarks[idx].clone();
        if let Err(err) = Self::save_data(data) {
            if let Some((old, new)) = moved {
                let _ = fs::rename(new, old);
            }
            return Err(err);
        }
        let _ = BOOKMARKS_EVENT_BUS.send(BookmarkEvent::Updated(renamed));
        Ok(())
    }

    /// Removes the bookmark, then its script file.
    pub fn delete(id: Uuid) -> io::Result<()> {
        let _changing = CHANGING.lock();
        let mut data = Self::get_data();
        let idx = data.index_of(id)?;
        let filename = data.bookmarks.remove(idx).filename;
        data.scripts.remove(&filename);
        data.order.retain(|u| u != &id);
        Self::save_data(data)?;
        let _ = BOOKMARKS_EVENT_BUS.send(BookmarkEvent::Removed(id));
        if filename.is_empty() {
            return Ok(());
        }
        match fs::remove_file(Self::script_path(&filename)?) {
            Err(err) if err.kind() != io::ErrorKind::NotFound => Err(err),
            _ => Ok(()),
        }
    }

    /// Saves a new order. Bookmarks it does not name go to the end.
    pub fn reorder(mut order: Vec<Uuid>) -> io::Result<()> {
        let _changing = CHANGING.lock();
        let mut data = Self::get_data();
        order.retain(|id| data.index_of(*id).is_ok());
        for bookmark in &data.bookmarks {
            if !order.contains(&bookmark.id) {
                order.push(bookmark.id);
            }
        }
        data.order.clone_from(&order);
        Self::save_data(data)?;
        let _ = BOOKMARKS_EVENT_BUS.send(BookmarkEvent::Reordered(order));
        Ok(())
    }

    #[must_use]
    pub fn get_by_id(id: Uuid) -> Option<Bookmark> {
        let data = Self::get_data();
        if let Some(mut bm) = data.bookmarks.into_iter().find(|b| b.id == id) {
            bm.script = Self::get_script(&bm.filename).unwrap_or_default();
            return Some(bm);
        }
        None
    }

    #[must_use]
    pub fn get_script(filename: &str) -> Option<String> {
        if filename.is_empty() {
            return None;
        }
        if let Some(cached) = Self::cache().read().scripts.get(filename).cloned() {
            return Some(cached);
        }
        if let Some(path) = Self::get_script_path(filename)
            && let Ok(content) = fs::read_to_string(path)
        {
            Self::cache()
                .write()
                .scripts
                .insert(filename.to_string(), content.clone());
            return Some(content);
        }
        None
    }

    pub(crate) fn generate_unique_filename_in(
        existing: &[Bookmark],
        name: &str,
        script: &str,
        current_id: Option<Uuid>,
    ) -> String {
        let normalized_name = {
            let trimmed = name.trim();
            if let Some(prefix) = trimmed.strip_suffix(",py") {
                format!("{prefix}.py")
            } else if let Some(prefix) = trimmed.strip_suffix(",sh") {
                format!("{prefix}.sh")
            } else {
                trimmed.to_string()
            }
        };

        let default_ext = ScriptLanguage::detect(&normalized_name, script).default_extension();

        let (base, ext) = if let Some(pos) = normalized_name.rfind('.') {
            let (b, e) = normalized_name.split_at(pos);
            if e.len() > 1 && matches!(e, ".sh" | ".py" | ".js" | ".rb") {
                (b, e)
            } else {
                (normalized_name.as_str(), default_ext)
            }
        } else {
            (normalized_name.as_str(), default_ext)
        };

        let sanitized = base
            .chars()
            .map(|c| {
                if c.is_alphanumeric() || c == '-' || c == '_' {
                    c
                } else {
                    '_'
                }
            })
            .collect::<String>();

        let sanitized = if sanitized.is_empty() {
            "bookmark".to_string()
        } else {
            sanitized
        };

        let mut filename = format!("{sanitized}{ext}");
        let mut count = 1;

        while existing
            .iter()
            .any(|b| b.filename == filename && Some(b.id) != current_id)
        {
            count += 1;
            filename = format!("{sanitized}_{count}{ext}");
        }

        filename
    }
}
