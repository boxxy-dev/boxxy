//! The folder a user could trust so that Vibe Mode need not ask again.
//!
//! It is only offered if trusting it would have allowed the very thing that asks now. So no button
//! promises something that the checks refuse anyway.

use super::{CommandRequest, Decision, Reason, decide_command, may_write_file};
use crate::engine::project::find_project_root;
use crate::engine::vibe_guard::enters_folder;
use boxxy_claw_protocol::CommandRule;
use boxxy_core_toolbox::utils::resolve_path;
use boxxy_settings::{Settings, normalize_vibe_dir_path, validate_vibe_trusted_dir};
use std::path::{Path, PathBuf};

/// Folders in home that hold the files of many programs.
const SHARED_HOME_DIRS: &[&str] = &[
    ".cache",
    ".config",
    ".local",
    ".local/share",
    ".local/state",
];

/// What the user can choose instead of answering each time: a rule, or a folder to trust. Never
/// both, because one more button is enough.
#[must_use]
pub fn offer_for_command(
    settings: &Settings,
    request: CommandRequest<'_>,
) -> (Option<CommandRule>, Option<String>) {
    let folder = folder_for_command(settings, request);
    let rule = if folder.is_none() {
        decide_command(settings, request).into_rule()
    } else {
        None
    };
    (rule, folder)
}

fn folder_for_command(settings: &Settings, request: CommandRequest<'_>) -> Option<String> {
    if !request.vibe || !request.cwd_is_known || decide_command(settings, request).is_allowed() {
        return None;
    }
    let dir = enters_folder(request.command, request.cwd)
        .map_or_else(|| request.cwd.to_string(), |(dir, _)| dir);
    first_that_helps(settings, &dir, |settings| {
        decide_command(settings, request) == Decision::Allow(Reason::Vibe)
    })
}

/// The folder to trust so that `path` may be written without asking.
#[must_use]
pub fn folder_for_file(settings: &Settings, path: &str, cwd: &str, vibe: bool) -> Option<String> {
    if !vibe || may_write_file(settings, path, cwd, vibe) {
        return None;
    }
    let file = PathBuf::from(resolve_path(cwd, path));
    first_that_helps(settings, file.parent()?.to_str()?, |settings| {
        may_write_file(settings, path, cwd, vibe)
    })
}

fn first_that_helps(
    settings: &Settings,
    dir: &str,
    is_allowed: impl Fn(&Settings) -> bool,
) -> Option<String> {
    let dir = normalize_vibe_dir_path(dir)?;
    let home = normalize_vibe_dir_path("~");
    candidates(&dir, home.as_deref())
        .into_iter()
        .filter(|dir| !is_too_broad(dir, home.as_deref()))
        .filter_map(|dir| validate_vibe_trusted_dir(dir.to_str()?).ok())
        .find(|dir| {
            let mut trusting = settings.clone();
            trusting.vibe_trusted_dirs.push(dir.clone());
            is_allowed(&trusting)
        })
}

/// The project of `dir`, the program whose settings are there, or `dir` itself.
fn candidates(dir: &Path, home: Option<&Path>) -> Vec<PathBuf> {
    // Without a project it returns `dir`, which comes last here.
    let project = find_project_root(dir, home).filter(|root| root.join(".git").exists());
    let program = home.and_then(|home| {
        let config = home.join(".config");
        let name = dir.strip_prefix(&config).ok()?.components().next()?;
        Some(config.join(name))
    });
    project
        .into_iter()
        .chain(program)
        .chain([dir.to_path_buf()])
        .collect()
}

/// Whether `dir` is shared by many programs or users, like `~/.config` or `/tmp`.
fn is_too_broad(dir: &Path, home: Option<&Path>) -> bool {
    match home.and_then(|home| dir.strip_prefix(home).ok()) {
        Some(inside) => SHARED_HOME_DIRS
            .iter()
            .any(|shared| inside == Path::new(shared)),
        // `/` is a component too.
        None => dir.components().count() < 3,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_settings_of_a_program_are_trusted_as_a_whole() {
        let home = Path::new("/home/someone");
        let first = |dir: &str| {
            candidates(Path::new(dir), Some(home))
                .into_iter()
                .find(|dir| !is_too_broad(dir, Some(home)))
        };
        let hypr = Some(home.join(".config/hypr"));
        assert_eq!(first("/home/someone/.config/hypr"), hypr);
        assert_eq!(first("/home/someone/.config/hypr/scripts"), hypr);
        let notes = "/home/someone/Documents/notes";
        assert_eq!(first(notes), Some(notes.into()));
        for shared in [
            "/home/someone/.config",
            "/home/someone/.local/share",
            "/tmp",
            "/opt",
        ] {
            assert!(is_too_broad(Path::new(shared), Some(home)), "{shared}");
        }
        assert!(!is_too_broad(Path::new("/opt/app"), Some(home)));
    }
}
