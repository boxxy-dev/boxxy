//! What a character knows about the project the user is in.

mod instructions;
#[cfg(test)]
mod tests;

pub use instructions::{InstructionFile, ProjectInstructions, load_project_instructions};

use std::path::{Path, PathBuf};

/// The nearest folder with `.git`, from `cwd` upwards, or `cwd` itself without one.
///
/// `.git` may be a file, as in worktrees and submodules. `home` and `/` are never projects, and
/// nothing above `home` is searched. Both paths must be canonical.
#[must_use]
pub fn find_project_root(cwd: &Path, home: Option<&Path>) -> Option<PathBuf> {
    if cwd.parent().is_none() || home.is_some_and(|h| h.starts_with(cwd)) {
        return None;
    }
    let root = cwd
        .ancestors()
        .take_while(|dir| dir.parent().is_some() && home != Some(*dir))
        .find(|dir| dir.join(".git").exists())
        .unwrap_or(cwd);
    Some(root.to_path_buf())
}
