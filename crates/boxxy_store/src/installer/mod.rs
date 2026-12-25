//! Local state scanner, `SemVer` compatibility guard, hardened `.tar.gz` extractor,
//! atomic `RENAME_EXCHANGE` directory installer, and safe package uninstaller across
//! Boxxy Store Characters, Themes, and Skills.

pub(crate) mod archive;
pub mod characters;
pub mod skills;
pub mod themes;

#[cfg(test)]
mod tests;

pub use boxxy_asset_updater::{parse_semver_triplet, satisfies_min_version};
pub use characters::{
    RESERVED_CHARACTER_IDS, RESERVED_CHARACTER_SLUGS, classify_catalog_items,
    classify_catalog_items_in, has_any_non_reserved_installed_character,
    has_any_non_reserved_installed_character_in, install_character_tarball,
    install_character_tarball_in, is_reserved_character_id, is_reserved_character_slug,
    remove_installed_character, remove_installed_character_in, validate_store_slug,
};
pub use skills::{
    RESERVED_SKILL_SLUGS, classify_skill_catalog_items, classify_skill_catalog_items_in,
    has_any_non_reserved_installed_skill, has_any_non_reserved_installed_skill_in,
    install_skill_tarball, install_skill_tarball_in, remove_installed_skill,
    remove_installed_skill_in, validate_skill_store_slug,
};
pub use themes::{
    RESERVED_THEME_SLUGS, classify_theme_catalog_items, classify_theme_catalog_items_in,
    has_any_non_reserved_installed_theme, has_any_non_reserved_installed_theme_in,
    install_theme_tarball, install_theme_tarball_in, is_store_theme, is_store_theme_in,
    remove_installed_theme, remove_installed_theme_in, validate_theme_store_slug,
};

pub(crate) const MAX_SLUG_LEN: usize = 48;

/// Whether an installation created a new folder or atomically updated an existing package.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InstallKind {
    FreshInstall,
    Updated,
}

/// Summary returned by character or theme package installers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallOutcome {
    pub slug: String,
    /// Stable package UUID (`CHARACTER.toml` or `THEME.toml` `id`).
    pub character_id: String,
    pub version: String,
    pub kind: InstallKind,
}

impl InstallOutcome {
    /// Package UUID alias usable uniformly for characters and themes.
    #[must_use]
    pub fn package_id(&self) -> &str {
        &self.character_id
    }
}

/// Formats a byte count cleanly for UI buttons and subtitles (`"610 B"`, `"2 KiB"`, `"1.2 MiB"`).
#[must_use]
pub fn format_byte_size(bytes: u64) -> String {
    const KIB: u64 = 1024;
    const MIB: u64 = 1024 * 1024;
    if bytes == 0 {
        return String::new();
    }
    if bytes < KIB {
        format!("{bytes} B")
    } else if bytes < MIB {
        format!("{} KiB", (bytes + KIB / 2) / KIB)
    } else {
        #[allow(clippy::cast_precision_loss)]
        let mib = (bytes as f64) / (MIB as f64);
        format!("{mib:.1} MiB")
    }
}
