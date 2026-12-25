//! Where the agent keeps command output that is too long for a reply.

use std::path::{Path, PathBuf};

/// Larger than any log in [`tool_output_dir`], so tools can read each of them.
pub const MAX_TOOL_OUTPUT_FILE_BYTES: u64 = 16 * 1024 * 1024;

/// The private folder for command logs. It is usually in memory.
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

/// Whether `path` is one of these logs. They are larger than source files and change all the time.
#[must_use]
pub fn is_tool_output(path: &Path) -> bool {
    path.parent() == Some(tool_output_dir().as_path())
}
