//! Persistent terminal background image management under `<config_dir>/backgrounds/`.

use std::fs;
use std::path::{Path, PathBuf};

/// Copies a user-selected background image into `<config_dir>/backgrounds/` so it persists
/// across restarts and sandbox boundaries.
#[must_use]
pub fn copy_background_image(src_path: &Path) -> Option<String> {
    let config_dir = get_backgrounds_dir();
    fs::create_dir_all(&config_dir).ok()?;

    let extension = src_path.extension()?.to_str()?;
    let filename = format!("bg_{}.{}", uuid::Uuid::new_v4(), extension);
    let dest_path = config_dir.join(filename);

    fs::copy(src_path, &dest_path).ok()?;
    dest_path.to_str().map(ToString::to_string)
}

/// Deletes a previously copied background image strictly inside `<config_dir>/backgrounds/`.
pub fn delete_background_image(path: &str) {
    if let Ok(path) = Path::new(path).canonicalize()
        && let Ok(config_dir) = get_backgrounds_dir().canonicalize()
        && path.starts_with(config_dir)
    {
        let _ = fs::remove_file(path);
    }
}

fn get_backgrounds_dir() -> PathBuf {
    boxxy_sys_utils::get_config_dir().join("backgrounds")
}
