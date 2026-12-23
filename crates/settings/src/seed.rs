//! Files that Boxxy keeps outside `settings.json`: the blacklist, the bundled skills and the
//! Nautilus extension.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::settings::Settings;

pub const NAUTILUS_EXTENSION_SCRIPT: &str =
    include_str!("../../../resources/nautilus/open_with_boxxy.py");

pub const BOXXY_THEME_CREATOR_SLUG: &str = "boxxy-theme-creator";
pub const BOXXY_THEME_CREATOR_SKILL: &str =
    include_str!("../../../resources/skills/boxxy-theme-creator/SKILL.md");

pub const BOXXY_SHADER_CREATOR_SLUG: &str = "boxxy-shader-creator";
pub const BOXXY_SHADER_CREATOR_SKILL: &str =
    include_str!("../../../resources/skills/boxxy-shader-creator/SKILL.md");

pub const BOXXY_CHARACTER_CREATOR_SLUG: &str = "boxxy-character-creator";
pub const BOXXY_CHARACTER_CREATOR_SKILL: &str =
    include_str!("../../../resources/skills/boxxy-character-creator/SKILL.md");

pub const BOXXY_SELF_DEV_SLUG: &str = "boxxy-self-dev";
pub const BOXXY_SELF_DEV_SKILL: &str =
    include_str!("../../../resources/skills/boxxy-self-dev/SKILL.md");

const BUNDLED_DEFAULT_OFF_SKILLS: &[(&str, &str)] = &[
    (BOXXY_THEME_CREATOR_SLUG, BOXXY_THEME_CREATOR_SKILL),
    (BOXXY_SHADER_CREATOR_SLUG, BOXXY_SHADER_CREATOR_SKILL),
    (BOXXY_CHARACTER_CREATOR_SLUG, BOXXY_CHARACTER_CREATOR_SKILL),
    (BOXXY_SELF_DEV_SLUG, BOXXY_SELF_DEV_SKILL),
];

const DEFAULT_BLACKLIST: &str = "# Sensitive Path Blacklist

This file defines paths that Boxxy-Claw is strictly forbidden from reading or modifying.
The agent will respect this list for all file operations (reading config files, writing, etc.).
You can add your own sensitive paths here. One path per line. Lines starting with `#` are ignored.

/etc/shadow
/etc/gshadow
/root/.ssh
.ssh/id_rsa
.ssh/id_ed25519
";

/// Path of `BLACKLIST.md`, which is written first when it is missing.
pub fn ensure_blacklist_file() -> io::Result<PathBuf> {
    ensure_blacklist_file_in(&boxxy_sys_utils::get_config_dir())
}

fn ensure_blacklist_file_in(config_dir: &Path) -> io::Result<PathBuf> {
    let claw_dir = config_dir.join("boxxyclaw");
    let path = claw_dir.join("BLACKLIST.md");
    if !path.exists() {
        fs::create_dir_all(&claw_dir)?;
        fs::write(&path, DEFAULT_BLACKLIST)?;
    }
    Ok(path)
}

/// Writes the bundled skills that are missing or out of date. Returns the ones that are new.
fn write_bundled_skills_in(config_dir: &Path) -> Vec<&'static str> {
    let root = config_dir.join("boxxyclaw").join("skills");
    let mut added = Vec::new();
    for &(slug, content) in BUNDLED_DEFAULT_OFF_SKILLS {
        let file = root.join(slug).join("SKILL.md");
        let existing = fs::read_to_string(&file).ok();
        if existing.as_deref() == Some(content) {
            continue;
        }
        let written = fs::create_dir_all(root.join(slug)).and_then(|()| fs::write(&file, content));
        match written {
            Ok(()) if existing.is_none() => added.push(slug),
            Ok(()) => {}
            Err(e) => log::warn!("Failed to write bundled skill '{}': {e}", file.display()),
        }
    }
    added
}

fn nautilus_extension_path() -> Option<PathBuf> {
    const FILE: &str = "nautilus-python/extensions/open_with_boxxy.py";
    let config_dir = boxxy_sys_utils::get_config_dir();
    // Development and temporary instances leave the desktop alone.
    if config_dir != boxxy_sys_utils::get_stable_config_dir() {
        return Some(config_dir.join(FILE));
    }
    std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| Some(std::env::home_dir()?.join(".local/share")))
        .map(|data| data.join(FILE))
}

fn sync_nautilus_extension_at(path: &Path, enabled: bool) -> io::Result<()> {
    if !enabled {
        return match fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        };
    }
    if fs::read_to_string(path).is_ok_and(|existing| existing == NAUTILUS_EXTENSION_SCRIPT) {
        return Ok(());
    }
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, NAUTILUS_EXTENSION_SCRIPT)
}

impl Settings {
    /// Writes the files above that are missing. Reads and writes the disk.
    pub fn ensure_claw_skills() {
        if let Err(e) = ensure_blacklist_file() {
            log::warn!("Failed to write BLACKLIST.md: {e}");
        }
        let added = write_bundled_skills_in(&boxxy_sys_utils::get_config_dir());
        if !added.is_empty() {
            // Only when they are new, so that a skill the user turned on stays on.
            Self::update(|s| {
                for slug in added {
                    if !s.disabled_skills.iter().any(|existing| existing == slug) {
                        s.disabled_skills.push(slug.to_string());
                    }
                }
            });
        }
        Self::sync_nautilus_extension(Self::load().nautilus_integration);
    }

    /// Adds or removes the "Open With Boxxy" entry of the file manager.
    pub fn sync_nautilus_extension(enabled: bool) {
        if let Some(path) = nautilus_extension_path()
            && let Err(e) = sync_nautilus_extension_at(&path, enabled)
        {
            log::warn!(
                "Failed to update Nautilus extension '{}': {e}",
                path.display()
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_files_are_written_and_changed_ones_are_kept_or_refreshed() {
        let tmp = tempfile::tempdir().unwrap();
        let blacklist = ensure_blacklist_file_in(tmp.path()).unwrap();
        fs::write(&blacklist, "/mine\n").unwrap();
        ensure_blacklist_file_in(tmp.path()).unwrap();
        assert_eq!(fs::read_to_string(&blacklist).unwrap(), "/mine\n");

        assert_eq!(write_bundled_skills_in(tmp.path()).len(), 4);
        let skill = tmp.path().join("boxxyclaw/skills/boxxy-self-dev/SKILL.md");
        fs::write(&skill, "old").unwrap();
        assert!(write_bundled_skills_in(tmp.path()).is_empty());
        assert_eq!(fs::read_to_string(&skill).unwrap(), BOXXY_SELF_DEV_SKILL);
    }

    #[test]
    fn the_nautilus_extension_follows_its_setting() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("extensions/open_with_boxxy.py");
        sync_nautilus_extension_at(&path, false).unwrap();
        sync_nautilus_extension_at(&path, true).unwrap();
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            NAUTILUS_EXTENSION_SCRIPT
        );
        sync_nautilus_extension_at(&path, false).unwrap();
        assert!(!path.exists());
    }
}
