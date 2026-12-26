//! Where the agent keeps command output and web pages that are too long for a reply.

use std::fs::File;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

const MAX_AGE: Duration = Duration::from_hours(24);

/// Larger than any log in [`tool_output_dir`], so tools can read each of them.
pub const MAX_TOOL_OUTPUT_FILE_BYTES: u64 = 16 * 1024 * 1024;

/// The private folder for these files. It is usually in memory.
#[must_use]
pub fn tool_output_dir() -> PathBuf {
    let Some(runtime_dir) = std::env::var_os("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
    else {
        return crate::get_config_dir().join("cache").join("tool-output");
    };
    let dir_name = match crate::instance_id() {
        Some(slug) => format!("boxxy-terminal-{slug}"),
        None => "boxxy-terminal".to_string(),
    };
    runtime_dir.join(dir_name).join("tool-output")
}

/// Creates an empty `<prefix>-<id>.<extension>` in `dir` that only the user can read. Removes files
/// with the same prefix that are older than 24 hours, except those that `is_live` names.
pub fn create_tool_output_file(
    dir: &Path,
    prefix: &str,
    extension: &str,
    is_live: impl Fn(&Path) -> bool,
) -> std::io::Result<(File, PathBuf)> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};

    std::fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(dir)?;
    let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));

    if let (Some(cutoff), Ok(entries)) = (
        SystemTime::now().checked_sub(MAX_AGE),
        std::fs::read_dir(dir),
    ) {
        for entry in entries.flatten() {
            let has_prefix = entry
                .file_name()
                .to_string_lossy()
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.starts_with('-'));
            if has_prefix
                && let Ok(modified) = entry.metadata().and_then(|meta| meta.modified())
                && modified < cutoff
                && !is_live(&entry.path())
            {
                let _ = std::fs::remove_file(entry.path());
            }
        }
    }

    let path = dir.join(format!("{prefix}-{}.{extension}", uuid::Uuid::new_v4()));
    let file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(&path)?;
    Ok((file, path))
}

/// Whether `path` is one of these files. They are larger than source files and change all the time.
#[must_use]
pub fn is_tool_output(path: &Path) -> bool {
    path.parent() == Some(tool_output_dir().as_path())
}
