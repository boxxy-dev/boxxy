//! What the UI shows about the project a conversation works in.

use serde::{Deserialize, Serialize};

/// An instruction file the character was given.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProjectRuleFile {
    pub path: String,
    /// Size of the whole file, even if it was cut.
    pub size_bytes: u64,
    /// Only the beginning was used, because the file is too long.
    #[serde(default)]
    pub truncated: bool,
}

/// The instruction files in use, from the project root down. Without files there are no rules.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProjectRules {
    pub root: String,
    pub files: Vec<ProjectRuleFile>,
}

/// Something the user can always allow in one project.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct CommandRule {
    /// The project's folder, with symlinks resolved.
    pub project: String,
    /// Such as `cargo test`, which also covers its harmless options.
    pub command: String,
}
