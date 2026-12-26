//! Commands the user always allows in one project.
//!
//! A rule is never matched as text. A command is reduced to the rule that would cover it, such as
//! `cargo test`, and that rule has to be on the project's list. What cannot be reduced asks.

use super::tools::rule_for;
use super::{Decision, Reason};
use crate::engine::project::find_project_root;
use crate::engine::vibe_guard::{
    has_unsafe_shell_expansion, is_reader, is_safe_dev_pseudo_path, is_safe_vibe_command,
    split_shell_segments, tokenize_subcommand,
};
use boxxy_claw_protocol::CommandRule;
use boxxy_settings::{Settings, normalize_vibe_dir_path};
use std::path::{Path, PathBuf};

/// More folders than any sensible command walks through.
const MAX_DIRS: usize = 8;

/// Variables that change what a tool prints, but not what it runs.
const HARMLESS_ENV: &[&str] = &[
    "CI",
    "CARGO_TERM_COLOR",
    "FORCE_COLOR",
    "NODE_ENV",
    "NO_COLOR",
    "PYTHONDONTWRITEBYTECODE",
    "PYTHONUNBUFFERED",
    "RUST_BACKTRACE",
    "RUST_LOG",
];

pub(super) fn decide(settings: &Settings, command: &str, cwd: &str) -> Decision {
    let Some((project, rules)) = rules_needed(command, cwd) else {
        return Decision::Ask { rule: None };
    };
    let allowed: Vec<&str> = settings.allowed_commands(&project).collect();
    let mut missing = rules
        .into_iter()
        .filter(|rule| !allowed.contains(&rule.as_str()));
    match (missing.next(), missing.next()) {
        (None, _) => Decision::Allow(Reason::ProjectRule),
        (Some(command), None) => Decision::Ask {
            rule: project.to_str().map(|project| CommandRule {
                project: project.to_string(),
                command,
            }),
        },
        // One button cannot allow two things.
        (Some(_), Some(_)) => Decision::Ask { rule: None },
    }
}

/// The project `command` runs in and the rules it needs there, or `None` if no rule can cover it.
fn rules_needed(command: &str, cwd: &str) -> Option<(PathBuf, Vec<String>)> {
    if !is_plain(command) || has_unsafe_shell_expansion(command) {
        return None;
    }
    let cwd = normalize_vibe_dir_path(cwd)?.canonicalize().ok()?;
    let project = project_of(&cwd)?;
    // A `cd` may fail, so the command has to be fine in every folder it may be in.
    let mut dirs = vec![cwd];
    let mut rules: Vec<String> = Vec::new();
    for segment in split_shell_segments(command)? {
        let (tokens, redirects) = tokenize_subcommand(&segment.raw)?;
        if !redirects.iter().all(|to| is_safe_dev_pseudo_path(to)) {
            return None;
        }
        let start = tokens.iter().position(|t| !is_harmless_env(t))?;
        let (program, args) = tokens[start..].split_first()?;
        if program == "cd" {
            let [target] = args else { return None };
            enter(target, &mut dirs, &project)?;
        } else if let Some(rule) = rule_for(program, args, &dirs, &project) {
            if !rules.contains(&rule) {
                rules.push(rule);
            }
        } else {
            let dirs: Vec<String> = dirs.iter().map(|d| d.display().to_string()).collect();
            if start > 0 || !is_reader(program, args, &dirs, segment.piped_from_previous) {
                return None;
            }
        }
    }
    let trusted = [project.to_str()?.to_string()];
    let is_safe = dirs.iter().all(|dir| {
        dir.to_str()
            .is_some_and(|dir| is_safe_vibe_command(command, dir, &trusted))
    });
    (is_safe && !rules.is_empty()).then_some((project, rules))
}

/// The project that `path` belongs to. `path` must be canonical.
pub(super) fn project_of(path: &Path) -> Option<PathBuf> {
    let home = std::env::home_dir().and_then(|home| home.canonicalize().ok());
    let dir = if path.is_dir() { path } else { path.parent()? };
    find_project_root(dir, home.as_deref())
}

/// Adds the folders that `cd target` may lead to. `None` if one is not in the project.
fn enter(target: &str, dirs: &mut Vec<PathBuf>, project: &Path) -> Option<()> {
    if target.starts_with(['-', '~']) || target.contains(['*', '?', '[']) {
        return None;
    }
    for dir in dirs.clone() {
        // Like the shell, which removes `..` from the path without following symlinks.
        let next = normalize_vibe_dir_path(dir.join(target).to_str()?)?;
        let Ok(real) = next.canonicalize() else {
            continue;
        };
        if project_of(&real)? != project {
            return None;
        }
        if !dirs.contains(&next) {
            dirs.push(next);
        }
    }
    (dirs.len() <= MAX_DIRS).then_some(())
}

/// Whether every shell reads `command` in the same way, so that the checks see what will run.
fn is_plain(command: &str) -> bool {
    !command.chars().any(|c| {
        c.is_control()
            || (c.is_whitespace() && c != ' ')
            || matches!(c, '\\' | '$' | '`' | '!' | '#' | '^')
    })
}

fn is_harmless_env(token: &str) -> bool {
    token
        .split_once('=')
        .is_some_and(|(name, _)| HARMLESS_ENV.contains(&name))
}
