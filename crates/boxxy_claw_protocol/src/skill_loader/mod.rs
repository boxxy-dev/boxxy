//! Lightweight YAML frontmatter scanner, Skills v2 `manifest.toml` validator, and skill
//! discovery shared across `boxxy-settings`, `boxxy-claw`, `boxxy-store`, and `boxxy-cli`.

mod manifest;

pub use manifest::{
    ALLOWED_SKILL_PACKAGE_FILES, MAX_SKILL_DESCRIPTION_CHARS, MAX_SKILL_LICENSE_BYTES,
    MAX_SKILL_MANIFEST_BYTES, MAX_SKILL_MD_BYTES, MAX_SKILL_NAME_CHARS,
    MAX_SKILL_PACKAGE_DESCRIPTION_CHARS, MAX_SKILL_SLUG_LEN, MAX_SKILL_TAGS,
    MAX_SKILL_TRIGGER_CHARS, MAX_SKILL_TRIGGERS, MIN_SKILL_BODY_NON_WS_CHARS, RESERVED_SKILL_SLUGS,
    SKILL_SCHEMA_VERSION_V2, SkillDirDiagnostic, SkillManifest, SkillPackageMeta, SkillSource,
    VALID_SKILL_CATEGORIES, ValidatedSkillPackage, diagnose_skills_dir, is_kebab_case_token,
    is_reserved_skill_slug, is_valid_strict_semver, parse_skill_uuid_v4,
    skill_category_display_name, validate_skill_package_dir,
};

use crate::str_utils::cmp_case_insensitive;
use manifest::read_optional_skill_manifest;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs::{DirEntry, File};
use std::io::{ErrorKind, Read};
use std::path::{Path, PathBuf};

/// Maximum bytes read when scanning a skill's YAML frontmatter header for UI display.
pub const MAX_FRONTMATTER_SCAN_BYTES: usize = 4096;

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillFrontmatter {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub triggers: Vec<String>,
    #[serde(default)]
    pub pinned: bool,
}

/// Lightweight metadata summary for a skill on disk, read without loading the markdown body.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillSummary {
    /// Directory name (for `<slug>/SKILL.md`) or file stem (for `<slug>.md`).
    /// Used as the primary identifier in `Settings.disabled_skills` so disabled skills
    /// can be skipped before opening or reading the markdown file.
    pub slug: String,
    /// Display name from frontmatter (falls back to `slug`).
    pub name: String,
    /// Short description from frontmatter (falls back to `"Custom skill"`).
    pub description: String,
    /// Optional `SemVer` string when `<slug>/manifest.toml` is present.
    #[serde(default)]
    pub version: Option<String>,
    /// Optional package authors when `<slug>/manifest.toml` is present.
    #[serde(default)]
    pub authors: Vec<String>,
    /// Optional category slug (`development`, `linux`, etc.) when `<slug>/manifest.toml` is present.
    #[serde(default)]
    pub category: Option<String>,
    /// Origin of the skill (`Bundled`, `Store`, or `Local`).
    #[serde(default)]
    pub source: SkillSource,
    /// `true` when `<slug>/manifest.toml` (`schema_version >= 2`) is present alongside `SKILL.md`.
    #[serde(default)]
    pub is_v2_package: bool,
}

/// Returns the base directory for skills: `~/.config/boxxy-terminal/boxxyclaw/skills/`.
#[must_use]
pub fn get_skills_dir() -> PathBuf {
    boxxy_sys_utils::get_config_dir()
        .join("boxxyclaw")
        .join("skills")
}

/// Returns `true` if a skill is marked disabled in `disabled_skills` (matching either its
/// on-disk `slug` or its frontmatter `name`, ignoring surrounding whitespace).
#[must_use]
pub fn is_skill_disabled(disabled_skills: &[String], slug: &str, name: &str) -> bool {
    let trimmed_slug = slug.trim();
    let trimmed_name = name.trim();
    disabled_skills.iter().any(|d| {
        let dt = d.trim();
        dt == trimmed_slug || (!trimmed_name.is_empty() && dt == trimmed_name)
    })
}

fn resolve_skill_with_kind(
    path: &Path,
    is_file: bool,
    is_dir: bool,
) -> Option<(String, PathBuf, bool)> {
    let file_name = path.file_name()?.to_str()?;
    if file_name.starts_with('.') || (is_file && file_name.eq_ignore_ascii_case("README.md")) {
        return None;
    }

    if is_file
        && path
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
    {
        let slug = path.file_stem()?.to_str()?.trim().to_string();
        if slug.is_empty() {
            return None;
        }
        Some((slug, path.to_path_buf(), false))
    } else if is_dir {
        let slug = file_name.trim().to_string();
        if slug.is_empty() {
            return None;
        }
        let skill_md = path.join("SKILL.md");
        skill_md.is_file().then_some((slug, skill_md, true))
    } else {
        None
    }
}

/// Resolves a `DirEntry` using `d_type` (`entry.file_type()`) on Linux filesystems so
/// regular files and directories require zero extra `stat()` syscalls.
fn resolve_skill_dir_entry(entry: &DirEntry) -> Option<(String, PathBuf, bool)> {
    let path = entry.path();
    let (is_file, is_dir) = match entry.file_type() {
        Ok(ft) if ft.is_symlink() => (path.is_file(), path.is_dir()),
        Ok(ft) => (ft.is_file(), ft.is_dir()),
        Err(_) => (path.is_file(), path.is_dir()),
    };
    resolve_skill_with_kind(&path, is_file, is_dir)
}

/// Resolves a directory entry inside `skills_dir` to `(slug, markdown_file_path)`
/// without reading the file contents. Hidden entries starting with `.` and top-level
/// `README.md` documentation files are ignored.
#[must_use]
pub fn resolve_skill_entry(path: &Path) -> Option<(String, PathBuf)> {
    let meta = std::fs::metadata(path).ok()?;
    resolve_skill_with_kind(path, meta.is_file(), meta.is_dir()).map(|(slug, md, _)| (slug, md))
}

/// Splits a markdown document into `(yaml_frontmatter_slice, remaining_body_slice)` when a
/// valid opening `---` line and matching closing `---` line exist.
pub(super) fn split_frontmatter(raw_content: &str) -> Option<(&str, &str)> {
    let content = raw_content.strip_prefix('\u{feff}').unwrap_or(raw_content);
    let first_nl = content.find('\n')?;
    let first_line = content[..first_nl].trim_end_matches(['\r', ' ', '\t']);
    if first_line != "---" {
        return None;
    }

    let fm_start = first_nl + 1;
    let mut line_start = fm_start;
    while line_start <= content.len() {
        let (line_end, next_start) = content[line_start..]
            .find('\n')
            .map_or((content.len(), content.len() + 1), |rel| {
                (line_start + rel, line_start + rel + 1)
            });

        let line = content[line_start..line_end].trim_end_matches(['\r', ' ', '\t']);
        if line == "---" {
            let yaml_str = &content[fm_start..line_start];
            let body = if line_end < content.len() {
                &content[line_end + 1..]
            } else {
                ""
            };
            return Some((yaml_str, body));
        }

        line_start = next_start;
    }

    None
}

/// Parses frontmatter from the start of a markdown document, returning `(frontmatter, body)`
/// if a valid YAML frontmatter block is present.
#[must_use]
pub fn parse_frontmatter_block(content: &str) -> Option<(SkillFrontmatter, &str)> {
    let (frontmatter_str, body) = split_frontmatter(content)?;
    if frontmatter_str.trim().is_empty() {
        return Some((SkillFrontmatter::default(), body));
    }

    let parsed = serde_yml::from_str::<SkillFrontmatter>(frontmatter_str).ok()?;
    Some((parsed, body))
}

fn normalize_name_and_description(slug: &str, name: &str, description: &str) -> (String, String) {
    let fallback_slug = if slug.trim().is_empty() {
        "legacy-skill"
    } else {
        slug.trim()
    };
    let resolved_name = {
        let trimmed = name.trim();
        if trimmed.is_empty() {
            fallback_slug.to_string()
        } else {
            trimmed.to_string()
        }
    };
    let resolved_desc = {
        let trimmed = description.trim();
        if trimmed.is_empty() {
            "Custom skill".to_string()
        } else {
            trimmed.to_string()
        }
    };
    (resolved_name, resolved_desc)
}

/// Parses a full skill document into `(SkillFrontmatter, body_markdown)`, falling back
/// to `slug` and `"Custom skill"` when frontmatter is absent or fields are blank.
///
/// If a `--- ... ---` block is present with invalid YAML syntax, logs a warning and still
/// strips the broken frontmatter header so malformed metadata is not injected into prompts.
#[must_use]
pub fn parse_skill_document(slug: &str, content: &str) -> (SkillFrontmatter, String) {
    if let Some((frontmatter_str, body)) = split_frontmatter(content) {
        let fm_opt = if frontmatter_str.trim().is_empty() {
            Some(SkillFrontmatter::default())
        } else {
            match serde_yml::from_str::<SkillFrontmatter>(frontmatter_str) {
                Ok(parsed) => Some(parsed),
                Err(err) => {
                    log::warn!("Failed to parse YAML frontmatter for skill '{slug}': {err}");
                    None
                }
            }
        };

        let mut fm = fm_opt.unwrap_or_default();
        let (name, description) = normalize_name_and_description(slug, &fm.name, &fm.description);
        fm.name = name;
        fm.description = description;
        return (fm, body.trim_start().to_string());
    }

    let (name, description) = normalize_name_and_description(slug, "", "");
    let stripped = content.strip_prefix('\u{feff}').unwrap_or(content);
    (
        SkillFrontmatter {
            name,
            description,
            triggers: Vec::new(),
            pinned: false,
        },
        stripped.to_string(),
    )
}

/// Reads at most `buf.len()` bytes from `file`, retrying on `ErrorKind::Interrupted`.
fn read_bounded_prefix(mut file: File, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut total = 0;
    while total < buf.len() {
        match file.read(&mut buf[total..]) {
            Ok(0) => break,
            Ok(n) => total += n,
            Err(e) if e.kind() == ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(total)
}

fn enrich_folder_summary(summary: &mut SkillSummary, pkg_dir: &Path) {
    if summary.source != SkillSource::Bundled && pkg_dir.join(".store-receipt.json").is_file() {
        summary.source = SkillSource::Store;
    }
    if let Some(manifest) = read_optional_skill_manifest(pkg_dir) {
        summary.is_v2_package = manifest.schema_version >= SKILL_SCHEMA_VERSION_V2;
        let ver = manifest.package.version.trim();
        if !ver.is_empty() {
            summary.version = Some(ver.to_string());
        }
        summary.authors = manifest
            .package
            .authors
            .into_iter()
            .map(|a| a.trim().to_string())
            .filter(|a| !a.is_empty())
            .collect();
        summary.category = manifest
            .package
            .category
            .map(|c| c.trim().to_string())
            .filter(|c| !c.is_empty());
    }
}

fn read_skill_summary_with_layout(
    slug: &str,
    md_path: &Path,
    is_dir_layout: bool,
) -> Option<SkillSummary> {
    let file = File::open(md_path).ok()?;
    let mut buf = [0u8; MAX_FRONTMATTER_SCAN_BYTES];
    let n = read_bounded_prefix(file, &mut buf).ok()?;
    let slice = &buf[..n];

    // If the 4 KiB boundary cut through the middle of a multi-byte UTF-8 codepoint in the
    // markdown body, slice cleanly up to `valid_up_to()` instead of dropping the skill.
    let head_str = match std::str::from_utf8(slice) {
        Ok(s) => s,
        Err(err) => std::str::from_utf8(&slice[..err.valid_up_to()]).ok()?,
    };

    let (name, description) = if let Some((fm, _)) = parse_frontmatter_block(head_str) {
        normalize_name_and_description(slug, &fm.name, &fm.description)
    } else {
        normalize_name_and_description(slug, "", "")
    };

    let source = if is_reserved_skill_slug(slug) {
        SkillSource::Bundled
    } else {
        SkillSource::Local
    };

    let mut summary = SkillSummary {
        slug: slug.to_string(),
        name,
        description,
        version: None,
        authors: Vec::new(),
        category: None,
        source,
        is_v2_package: false,
    };

    if is_dir_layout && let Some(pkg_dir) = md_path.parent() {
        enrich_folder_summary(&mut summary, pkg_dir);
    }

    Some(summary)
}

/// Reads only the frontmatter header (capped at 4 KiB on the stack) so listing skills
/// in Preferences never loads full markdown bodies into heap memory.
#[must_use]
pub fn read_skill_summary(slug: &str, md_path: &Path) -> Option<SkillSummary> {
    let is_dir_layout = md_path
        .file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|n| n == "SKILL.md");
    read_skill_summary_with_layout(slug, md_path, is_dir_layout)
}

/// Discovers all skills in the active config's `skills` directory using lightweight header reads.
#[must_use]
pub fn discover_skill_summaries() -> Vec<SkillSummary> {
    discover_skill_summaries_in(&get_skills_dir())
}

/// Discovers all skills in `skills_dir` using lightweight header reads.
///
/// Deduplicates colliding slugs (preferring `<slug>/SKILL.md` over legacy `<slug>.md`)
/// and sorts case-insensitively by display name without per-comparison allocations.
#[must_use]
pub fn discover_skill_summaries_in(skills_dir: &Path) -> Vec<SkillSummary> {
    let Ok(entries) = std::fs::read_dir(skills_dir) else {
        return Vec::new();
    };

    // Track `(is_dir_layout, summary)` by slug so `<slug>/SKILL.md` wins deterministically
    // if both `<slug>/SKILL.md` and `<slug>.md` exist on disk.
    let mut by_slug: HashMap<String, (bool, SkillSummary)> = HashMap::new();

    for entry in entries.flatten() {
        if let Some((slug, md_path, is_dir)) = resolve_skill_dir_entry(&entry) {
            if let Some((existing_is_dir, _)) = by_slug.get(&slug)
                && (*existing_is_dir || !is_dir)
            {
                continue;
            }
            if let Some(summary) = read_skill_summary_with_layout(&slug, &md_path, is_dir) {
                by_slug.insert(slug, (is_dir, summary));
            }
        }
    }

    let mut summaries: Vec<SkillSummary> = by_slug.into_values().map(|(_, s)| s).collect();
    summaries
        .sort_by(|a, b| cmp_case_insensitive(&a.name, &b.name).then_with(|| a.slug.cmp(&b.slug)));
    summaries
}

/// Removes a non-built-in skill (`<slug>/` package folder or legacy `<slug>.md` file)
/// from the active config's `skills` directory.
///
/// # Errors
/// Returns an error if `slug` is empty, unsafe, refers to a built-in skill, or removal fails.
pub fn remove_skill(slug: &str) -> Result<(), String> {
    remove_skill_in(&get_skills_dir(), slug)
}

/// Directory-parameterized variant of [`remove_skill`].
///
/// Unlinks symlinks directly (`std::fs::remove_file`) rather than calling `remove_dir_all`
/// so symlinked skill folders neither fail with `ENOTDIR` nor delete external targets.
///
/// # Errors
/// Returns an error if `slug` is empty, unsafe, refers to a built-in skill, or removal fails.
pub fn remove_skill_in(skills_dir: &Path, slug: &str) -> Result<(), String> {
    let trimmed = slug.trim();
    if trimmed.is_empty()
        || trimmed.starts_with('.')
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains('\0')
    {
        return Err(format!("Invalid skill slug '{trimmed}'"));
    }
    if is_reserved_skill_slug(trimmed) {
        return Err(format!("Built-in skill '{trimmed}' cannot be removed"));
    }

    let entries = match std::fs::read_dir(skills_dir) {
        Ok(rd) => rd,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(format!("Failed to read skills directory: {e}")),
    };

    for entry in entries.flatten() {
        let name_os = entry.file_name();
        let Some(name_str) = name_os.to_str() else {
            continue;
        };
        if name_str.starts_with('.') {
            continue;
        }
        let path = entry.path();
        let Ok(sym_meta) = std::fs::symlink_metadata(&path) else {
            continue;
        };

        let dir_match = (sym_meta.file_type().is_dir() || sym_meta.file_type().is_symlink())
            && name_str.trim() == trimmed;
        let md_match = (sym_meta.file_type().is_file() || sym_meta.file_type().is_symlink())
            && path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
            && path
                .file_stem()
                .and_then(|s| s.to_str())
                .is_some_and(|stem| stem.trim() == trimmed);

        if dir_match || md_match {
            if sym_meta.file_type().is_symlink() || sym_meta.file_type().is_file() {
                std::fs::remove_file(&path)
                    .map_err(|e| format!("Failed to remove '{}': {e}", path.display()))?;
            } else {
                std::fs::remove_dir_all(&path)
                    .map_err(|e| format!("Failed to remove '{}': {e}", path.display()))?;
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_valid_v2_skill(dir: &Path, uuid_str: &str, version: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(
            dir.join("manifest.toml"),
            format!(
                "schema_version = 2\n\
                 [package]\n\
                 id = \"{uuid_str}\"\n\
                 version = \"{version}\"\n\
                 authors = [\"synthetic-author\"]\n\
                 description = \"Concise git commit review guidance.\"\n\
                 license = \"MIT\"\n\
                 category = \"development\"\n\
                 tags = [\"git\", \"commits\"]\n\
                 homepage = \"https://example.com/skill\"\n\
                 min_boxxy_version = \"0.1.0\"\n"
            ),
        )
        .unwrap();
        std::fs::write(
            dir.join("SKILL.md"),
            "---\n\
             name: Git Commit Coach\n\
             description: Guides conventional commit messages and atomic staging.\n\
             triggers:\n  - git commit\n  - commit message\n\
             pinned: false\n\
             ---\n\
             # Git Commit Coach\n\
             Always inspect `git status` and craft clear, atomic conventional commits.\n",
        )
        .unwrap();
    }

    #[test]
    fn discover_summaries_reads_v2_v1_bundled_and_ignores_readme_and_dotfiles() {
        let dir = tempfile::tempdir().unwrap();
        let skills_dir = dir.path();

        // 1. Skills v2 Store package
        let store_dir = skills_dir.join("git-commit-coach");
        write_valid_v2_skill(&store_dir, "550e8400-e29b-41d4-a716-446655440000", "1.2.0");
        std::fs::write(store_dir.join(".store-receipt.json"), "{}").unwrap();

        // 2. Bundled reserved skill
        let bundled_dir = skills_dir.join("boxxy-theme-creator");
        std::fs::create_dir_all(&bundled_dir).unwrap();
        std::fs::write(
            bundled_dir.join("SKILL.md"),
            "---\nname: Boxxy Theme Creator\ndescription: Author Themes v2 packages.\n---\n# Theme Creator\n",
        )
        .unwrap();

        // 3. Local folder skill + shadowed legacy flat `.md` file
        let rust_dir = skills_dir.join("rust-helper");
        std::fs::create_dir_all(&rust_dir).unwrap();
        std::fs::write(
            rust_dir.join("SKILL.md"),
            "---\nname: Rust Helper\ndescription: Ownership and async tips\ntriggers:\n  - cargo\n---\n# Huge Body\nLots of instructions...",
        )
        .unwrap();
        std::fs::write(
            skills_dir.join("rust-helper.md"),
            "---\nname: Legacy Flat Rust\ndescription: Old\n---\n",
        )
        .unwrap();

        // 4. Plain markdown skill without frontmatter
        std::fs::write(
            skills_dir.join("alpha-note.MD"),
            "# Plain Markdown Skill\nNo YAML frontmatter here.",
        )
        .unwrap();

        // 5. Hidden files and top-level README.md must be ignored
        std::fs::write(
            skills_dir.join(".hidden-swap.md"),
            "---\nname: Hidden\n---\n",
        )
        .unwrap();
        std::fs::write(skills_dir.join("README.md"), "# Skills Quickstart\n").unwrap();

        let summaries = discover_skill_summaries_in(skills_dir);
        assert_eq!(summaries.len(), 4);

        assert_eq!(summaries[0].slug, "alpha-note");
        assert_eq!(summaries[0].source, SkillSource::Local);
        assert!(!summaries[0].is_v2_package);

        assert_eq!(summaries[1].slug, "boxxy-theme-creator");
        assert_eq!(summaries[1].source, SkillSource::Bundled);

        assert_eq!(summaries[2].slug, "git-commit-coach");
        assert_eq!(summaries[2].name, "Git Commit Coach");
        assert_eq!(summaries[2].version.as_deref(), Some("1.2.0"));
        assert_eq!(summaries[2].authors, vec!["synthetic-author"]);
        assert_eq!(summaries[2].category.as_deref(), Some("development"));
        assert_eq!(summaries[2].source, SkillSource::Store);
        assert!(summaries[2].is_v2_package);

        assert_eq!(summaries[3].slug, "rust-helper");
        assert_eq!(summaries[3].name, "Rust Helper");
        assert_eq!(summaries[3].source, SkillSource::Local);
    }

    #[test]
    fn validate_skill_package_dir_enforces_v2_schema_allowlist_and_4kib_boundary() {
        let tmp = tempfile::tempdir().unwrap();
        let pkg_dir = tmp.path().join("git-commit-coach");
        write_valid_v2_skill(&pkg_dir, "550e8400-e29b-41d4-a716-446655440000", "1.0.0");
        std::fs::write(pkg_dir.join("LICENSE"), "MIT License\n").unwrap();
        std::fs::write(pkg_dir.join(".store-receipt.json"), "{}").unwrap();

        let valid = validate_skill_package_dir(&pkg_dir).expect("valid v2 skill");
        assert_eq!(valid.id, "550e8400-e29b-41d4-a716-446655440000");
        assert_eq!(valid.manifest.package.version, "1.0.0");
        assert_eq!(valid.warnings, Vec::<String>::new());

        // Disallowed executable script or extra file must fail validation
        std::fs::write(pkg_dir.join("run.sh"), "#!/bin/sh\necho nope\n").unwrap();
        let err = validate_skill_package_dir(&pkg_dir).unwrap_err();
        assert!(err.contains("unexpected file"), "got: {err}");
        std::fs::remove_file(pkg_dir.join("run.sh")).unwrap();

        // Frontmatter exceeding 4096 bytes must fail so `read_skill_summary` never truncates metadata
        let huge_trigger_pad = "a".repeat(MAX_FRONTMATTER_SCAN_BYTES);
        std::fs::write(
            pkg_dir.join("SKILL.md"),
            format!(
                "---\nname: Oversized Header\ndescription: Test\n# {huge_trigger_pad}\n---\n# Body with enough instructions to pass length check.\n"
            ),
        )
        .unwrap();
        let fm_err = validate_skill_package_dir(&pkg_dir).unwrap_err();
        assert!(fm_err.contains("exceeds 4096 bytes"), "got: {fm_err}");
    }

    #[test]
    fn diagnose_skills_dir_reports_v2_bundled_shadowed_and_duplicate_uuids() {
        let tmp = tempfile::tempdir().unwrap();
        let skills_dir = tmp.path();

        let shared_uuid = "550e8400-e29b-41d4-a716-446655440000";
        write_valid_v2_skill(&skills_dir.join("alpha-skill"), shared_uuid, "1.0.0");
        write_valid_v2_skill(&skills_dir.join("beta-skill"), shared_uuid, "1.0.0");

        // Bundled default-off skill without manifest.toml is valid (Ok, zero warnings)
        let bundled = skills_dir.join("boxxy-self-dev");
        std::fs::create_dir_all(&bundled).unwrap();
        std::fs::write(
            bundled.join("SKILL.md"),
            "---\nname: Self Dev\ndescription: Build and verify Boxxy in dev mode.\n---\n# Instructions\nRun cargo test.\n",
        )
        .unwrap();

        // Shadowed flat file `<slug>.md`
        std::fs::write(
            skills_dir.join("alpha-skill.md"),
            "---\nname: Shadowed\ndescription: Old flat file\n---\n# Old\n",
        )
        .unwrap();

        let diags = diagnose_skills_dir(skills_dir);
        assert_eq!(diags.len(), 4);

        let alpha = diags
            .iter()
            .find(|d| d.slug == "alpha-skill" && !d.is_flat_file)
            .unwrap();
        assert!(alpha.error.is_none());
        assert_eq!(alpha.schema_version, 2);

        let beta = diags.iter().find(|d| d.slug == "beta-skill").unwrap();
        assert!(
            beta.error
                .as_deref()
                .unwrap()
                .contains("duplicate [package].id")
        );

        let bundled_diag = diags.iter().find(|d| d.slug == "boxxy-self-dev").unwrap();
        assert!(bundled_diag.error.is_none());
        assert_eq!(bundled_diag.warnings, Vec::<String>::new());
        assert_eq!(bundled_diag.source, SkillSource::Bundled);

        let shadowed = diags
            .iter()
            .find(|d| d.slug == "alpha-skill" && d.is_flat_file)
            .unwrap();
        assert!(shadowed.error.is_none());
        assert!(shadowed.warnings[0].contains("shadowed by folder skill"));
    }

    #[test]
    fn frontmatter_parser_handles_bom_empty_malformed_and_embedded_triple_dashes() {
        // 1. UTF-8 BOM + embedded `---flag` line inside YAML description must NOT terminate early
        let doc = "\u{feff}---\nname: \"  CLI Flag Guide  \"\ndescription: |\n  Explains flags like:\n  ---verbose\n---\n# Actual Body\n";
        let (fm, body) = parse_skill_document("cli-guide", doc);
        assert_eq!(fm.name, "CLI Flag Guide");
        assert!(fm.description.contains("---verbose"));
        assert_eq!(body, "# Actual Body\n");

        // 2. Empty frontmatter `---\n---\n` strips delimiters cleanly and falls back to slug
        let (empty_fm, empty_body) = parse_skill_document("my-slug", "---\n---\n# Heading");
        assert_eq!(empty_fm.name, "my-slug");
        assert_eq!(empty_fm.description, "Custom skill");
        assert_eq!(empty_body, "# Heading");

        // 3. Malformed YAML inside `--- ... ---` strips the broken header instead of leaking YAML into body
        let malformed = "---\nname: Broken\ndescription: unquoted: colon: error\n---\n# Clean Body";
        let (bad_fm, bad_body) = parse_skill_document("broken-slug", malformed);
        assert_eq!(bad_fm.name, "broken-slug");
        assert_eq!(bad_fm.description, "Custom skill");
        assert_eq!(bad_body, "# Clean Body");

        // 4. Truncated mid-UTF8 codepoint at byte 4096 in `read_skill_summary` still succeeds
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("unicode-boundary.md");
        let mut payload = String::from("---\nunclosed_frontmatter: |\n  ");
        while payload.len() < MAX_FRONTMATTER_SCAN_BYTES - 1 {
            payload.push('a');
        }
        payload.push('•');
        std::fs::write(&path, payload).unwrap();

        let summary = read_skill_summary("unicode-boundary", &path).expect("must not drop skill");
        assert_eq!(summary.slug, "unicode-boundary");
        assert_eq!(summary.name, "unicode-boundary");
    }

    #[test]
    fn is_skill_disabled_matches_slug_or_trimmed_name() {
        let disabled = vec!["  rust-helper  ".to_string(), "Docker Admin".to_string()];
        assert!(is_skill_disabled(&disabled, "rust-helper", "Rust Helper"));
        assert!(is_skill_disabled(
            &disabled,
            "docker-folder",
            "  Docker Admin  "
        ));
        assert!(!is_skill_disabled(&disabled, "git-flow", "Git Flow"));
    }

    #[test]
    fn remove_skill_in_deletes_folder_and_flat_md_and_guards_reserved_and_invalid() {
        let dir = tempfile::tempdir().unwrap();
        let skills_dir = dir.path();

        // 1. Folder skill `<slug>/SKILL.md`
        let folder_skill = skills_dir.join("sample-folder-skill");
        std::fs::create_dir_all(&folder_skill).unwrap();
        std::fs::write(
            folder_skill.join("SKILL.md"),
            "---\nname: Sample\n---\nBody\n",
        )
        .unwrap();
        remove_skill_in(skills_dir, "sample-folder-skill").unwrap();
        assert!(!folder_skill.exists());

        // 2. Flat file skill `<slug>.md`
        let flat_skill = skills_dir.join("sample-flat-skill.md");
        std::fs::write(&flat_skill, "---\nname: Flat\n---\nBody\n").unwrap();
        remove_skill_in(skills_dir, "sample-flat-skill").unwrap();
        assert!(!flat_skill.exists());

        // 3. Reject reserved built-in skills and unsafe traversal slugs
        assert!(remove_skill_in(skills_dir, "boxxy-self-dev").is_err());
        assert!(remove_skill_in(skills_dir, "").is_err());
        assert!(remove_skill_in(skills_dir, ".hidden").is_err());
        assert!(remove_skill_in(skills_dir, "../escape").is_err());
        assert!(remove_skill_in(skills_dir, "a/b").is_err());

        // 4. Symlinked skill folder unlinks symlink without deleting target
        #[cfg(unix)]
        {
            let target_dir = tempfile::tempdir().unwrap();
            let marker = target_dir.path().join("SKILL.md");
            std::fs::write(&marker, "---\nname: Linked\n---\nBody\n").unwrap();
            let link_path = skills_dir.join("linked-skill");
            std::os::unix::fs::symlink(target_dir.path(), &link_path).unwrap();
            remove_skill_in(skills_dir, "linked-skill").unwrap();
            assert!(!link_path.exists());
            assert!(marker.exists());
        }
    }
}
