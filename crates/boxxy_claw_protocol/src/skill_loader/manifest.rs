//! Skills v2 `manifest.toml` schema, strict package validator (shared by `boxxy-store` and
//! `boxxy-cli`), and `+doctor` directory diagnostics.

use super::{MAX_FRONTMATTER_SCAN_BYTES, SkillFrontmatter, split_frontmatter};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

/// Canonical `manifest.toml` schema version for Skills v2 packages.
pub const SKILL_SCHEMA_VERSION_V2: u32 = 2;

/// Maximum allowed size of `<slug>/manifest.toml` (16 KiB).
pub const MAX_SKILL_MANIFEST_BYTES: u64 = 16 * 1024;
/// Maximum allowed size of `<slug>/SKILL.md` (128 KiB).
pub const MAX_SKILL_MD_BYTES: u64 = 128 * 1024;
/// Maximum allowed size of `<slug>/LICENSE` (64 KiB).
pub const MAX_SKILL_LICENSE_BYTES: u64 = 64 * 1024;

/// Maximum allowed lowercase kebab-case slug length.
pub const MAX_SKILL_SLUG_LEN: usize = 48;
/// Maximum character length for `[package].description` in `manifest.toml`.
pub const MAX_SKILL_PACKAGE_DESCRIPTION_CHARS: usize = 160;
/// Maximum character length for `name` in `SKILL.md` YAML frontmatter.
pub const MAX_SKILL_NAME_CHARS: usize = 80;
/// Maximum character length for `description` in `SKILL.md` YAML frontmatter.
pub const MAX_SKILL_DESCRIPTION_CHARS: usize = 280;
/// Maximum number of tags in `[package].tags`.
pub const MAX_SKILL_TAGS: usize = 6;
/// Maximum number of trigger phrases in `SKILL.md` frontmatter.
pub const MAX_SKILL_TRIGGERS: usize = 24;
/// Maximum character length of a single trigger phrase.
pub const MAX_SKILL_TRIGGER_CHARS: usize = 64;
/// Minimum non-whitespace character count in the `SKILL.md` instructions body.
pub const MIN_SKILL_BODY_NON_WS_CHARS: usize = 20;

/// Built-in bundled skill slugs reserved by Boxxy Terminal (cannot be overwritten by Store packages).
pub const RESERVED_SKILL_SLUGS: &[&str] = &[
    "boxxy-theme-creator",
    "boxxy-shader-creator",
    "boxxy-character-creator",
    "boxxy-self-dev",
];

/// Canonical Skills v2 `[package].category` slugs and display titles (kept in sync with `boxxy-store`).
pub const VALID_SKILL_CATEGORIES: &[(&str, &str)] = &[
    ("development", "Development"),
    ("devops", "DevOps"),
    ("linux", "Linux"),
    ("workflow", "Workflow"),
    ("productivity", "Productivity"),
    ("security", "Security"),
    ("creative", "Creative"),
];

/// Strict file allowlist for Skills v2 / Store skill directories.
pub const ALLOWED_SKILL_PACKAGE_FILES: &[&str] = &["manifest.toml", "SKILL.md", "LICENSE"];

const STORE_RECEIPT_FILENAME: &str = ".store-receipt.json";
const KNOWN_FRONTMATTER_KEYS: &[&str] = &["name", "description", "triggers", "pinned"];

/// Provenance of a skill discovered in `<config_dir>/boxxyclaw/skills/`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SkillSource {
    /// Built-in default-off skill seeded by Boxxy Terminal (`RESERVED_SKILL_SLUGS`).
    Bundled,
    /// Installed from Boxxy Store (`.store-receipt.json` present).
    Store,
    /// User-authored local folder or `.md` skill.
    #[default]
    Local,
}

/// Skills v2 `manifest.toml` document.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillManifest {
    pub schema_version: u32,
    #[serde(default)]
    pub package: SkillPackageMeta,
}

/// `[package]` metadata table inside a Skills v2 `manifest.toml`.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SkillPackageMeta {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub authors: Vec<String>,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub category: Option<String>,
    #[serde(default)]
    pub tags: Vec<String>,
    #[serde(default)]
    pub homepage: Option<String>,
    #[serde(default)]
    pub min_boxxy_version: Option<String>,
}

/// Validated Skills v2 package metadata returned by [`validate_skill_package_dir`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidatedSkillPackage {
    pub slug: String,
    pub id: String,
    pub manifest: SkillManifest,
    pub frontmatter: SkillFrontmatter,
    pub instructions_lines: usize,
    pub instructions_bytes: usize,
    pub warnings: Vec<String>,
}

/// Diagnostic report for a single skill folder or flat `.md` file (`boxxy-terminal +doctor`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkillDirDiagnostic {
    pub slug: String,
    pub uuid: Option<String>,
    pub schema_version: u32,
    pub source: SkillSource,
    pub is_flat_file: bool,
    pub warnings: Vec<String>,
    pub error: Option<String>,
}

/// Returns `true` if `slug` matches one of Boxxy's built-in bundled skills (`RESERVED_SKILL_SLUGS`).
#[must_use]
pub fn is_reserved_skill_slug(slug: &str) -> bool {
    let trimmed = slug.trim();
    RESERVED_SKILL_SLUGS
        .iter()
        .any(|reserved| trimmed.eq_ignore_ascii_case(reserved))
}

/// Looks up the human-readable category label for a valid `[package].category` slug.
#[must_use]
pub fn skill_category_display_name(category_slug: &str) -> Option<&'static str> {
    let trimmed = category_slug.trim();
    VALID_SKILL_CATEGORIES
        .iter()
        .find(|(slug, _)| *slug == trimmed)
        .map(|(_, label)| *label)
}

/// Parses a `UUIDv4` string, returning its canonical lowercase hyphenated form.
#[must_use]
pub fn parse_skill_uuid_v4(raw: &str) -> Option<String> {
    let parsed = uuid::Uuid::parse_str(raw.trim()).ok()?;
    (parsed.get_version_num() == 4).then(|| parsed.to_string())
}

/// Returns `true` if `raw` is lowercase ASCII kebab-case (`^[a-z0-9]+(-[a-z0-9]+)*$`).
#[must_use]
pub fn is_kebab_case_token(raw: &str) -> bool {
    !raw.is_empty()
        && raw.split('-').all(|seg| {
            !seg.is_empty()
                && seg
                    .chars()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit())
        })
}

/// Validates a strict `SemVer` 2.0 version string (`MAJOR.MINOR.PATCH[-prerelease][+build]`,
/// without a leading `v` prefix), matching `boxxy-store/scripts/lib/skills.py`.
#[must_use]
pub fn is_valid_strict_semver(raw: &str) -> bool {
    let (without_build, build_opt) = match raw.split_once('+') {
        Some((left, build)) => (left, Some(build)),
        None => (raw, None),
    };
    let (core, pre_opt) = match without_build.split_once('-') {
        Some((left, pre)) => (left, Some(pre)),
        None => (without_build, None),
    };

    let mut nums = core.split('.');
    for _ in 0..3 {
        let Some(part) = nums.next() else {
            return false;
        };
        if part.is_empty()
            || !part.bytes().all(|b| b.is_ascii_digit())
            || (part.len() > 1 && part.starts_with('0'))
        {
            return false;
        }
    }
    if nums.next().is_some() {
        return false;
    }

    let valid_dot_idents = |s: &str| {
        !s.is_empty()
            && s.split('.').all(|ident| {
                !ident.is_empty()
                    && ident
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'-')
            })
    };

    if let Some(pre) = pre_opt
        && !valid_dot_idents(pre)
    {
        return false;
    }
    if let Some(build) = build_opt
        && !valid_dot_idents(build)
    {
        return false;
    }
    true
}

/// Best-effort lightweight `manifest.toml` reader used by `discover_skill_summaries_in`
/// for UI display without failing discovery when an optional field is omitted.
pub(super) fn read_optional_skill_manifest(dir: &Path) -> Option<SkillManifest> {
    let manifest_path = dir.join("manifest.toml");
    let meta = fs::symlink_metadata(&manifest_path).ok()?;
    if !meta.file_type().is_file() || meta.len() > MAX_SKILL_MANIFEST_BYTES {
        return None;
    }
    let raw = fs::read_to_string(&manifest_path).ok()?;
    let parsed: SkillManifest = toml::from_str(&raw).ok()?;
    (parsed.schema_version > 0).then_some(parsed)
}

/// Strictly validates a Skills v2 package directory (`manifest.toml` + `SKILL.md` + optional
/// `LICENSE`) for `boxxy-store` staged installs and `boxxy-terminal +doctor`.
///
/// # Errors
/// Returns a descriptive validation error if any file violates the Skills v2 contract,
/// exceeds byte/character bounds, contains symlinks/subdirectories/disallowed files, or
/// places its closing YAML frontmatter `---` delimiter beyond the 4 KiB header boundary.
#[allow(clippy::too_many_lines)]
pub fn validate_skill_package_dir(dir: &Path) -> Result<ValidatedSkillPackage, String> {
    let slug = dir
        .file_name()
        .and_then(|n| n.to_str())
        .map(str::to_string)
        .ok_or_else(|| format!("{}: skill directory name is not valid UTF-8", dir.display()))?;

    let dir_meta = fs::symlink_metadata(dir)
        .map_err(|e| format!("{}: cannot stat skill directory ({e})", dir.display()))?;
    if dir_meta.file_type().is_symlink() {
        return Err(format!(
            "{slug}: symlinks are not allowed for skill directories"
        ));
    }
    if !dir_meta.is_dir() {
        return Err(format!("{}: not a directory", dir.display()));
    }

    // 1. Strict file allowlist & symlink/subdirectory rejection
    let entries =
        fs::read_dir(dir).map_err(|e| format!("{slug}: failed reading directory ({e})"))?;
    for entry_res in entries {
        let entry =
            entry_res.map_err(|e| format!("{slug}: failed reading directory entry ({e})"))?;
        let name_os = entry.file_name();
        let Some(name) = name_os.to_str() else {
            return Err(format!("{slug}: non-UTF-8 filename in skill package"));
        };
        let entry_path = entry.path();
        let meta = fs::symlink_metadata(&entry_path)
            .map_err(|e| format!("{slug}/{name}: stat error ({e})"))?;
        if meta.file_type().is_symlink() {
            return Err(format!("{slug}/{name}: symlinks are not allowed"));
        }
        if meta.is_dir() {
            return Err(format!(
                "{slug}/{name}/: unexpected subdirectory in skill package"
            ));
        }
        if !meta.is_file() {
            return Err(format!("{slug}/{name}: unsupported non-regular file"));
        }
        if name == STORE_RECEIPT_FILENAME {
            continue;
        }
        if !ALLOWED_SKILL_PACKAGE_FILES.contains(&name) {
            return Err(format!(
                "{slug}/{name}: unexpected file (only manifest.toml, SKILL.md, and optional LICENSE are allowed)"
            ));
        }
        if name == "LICENSE" && meta.len() > MAX_SKILL_LICENSE_BYTES {
            return Err(format!(
                "{slug}/LICENSE: exceeds max size {MAX_SKILL_LICENSE_BYTES} bytes ({})",
                meta.len()
            ));
        }
    }

    // 2. Validate `manifest.toml`
    let manifest_path = dir.join("manifest.toml");
    let manifest_meta = fs::symlink_metadata(&manifest_path)
        .map_err(|_| format!("{slug}: missing required manifest.toml"))?;
    if !manifest_meta.file_type().is_file() {
        return Err(format!("{slug}/manifest.toml: not a regular file"));
    }
    if manifest_meta.len() > MAX_SKILL_MANIFEST_BYTES {
        return Err(format!(
            "{slug}/manifest.toml: exceeds max size {MAX_SKILL_MANIFEST_BYTES} bytes ({})",
            manifest_meta.len()
        ));
    }
    let raw_manifest = fs::read_to_string(&manifest_path)
        .map_err(|e| format!("{slug}/manifest.toml: read error ({e})"))?;
    let mut manifest: SkillManifest = toml::from_str(&raw_manifest)
        .map_err(|e| format!("{slug}/manifest.toml: invalid TOML ({e})"))?;

    if manifest.schema_version != SKILL_SCHEMA_VERSION_V2 {
        return Err(format!(
            "{slug}/manifest.toml: schema_version must be {SKILL_SCHEMA_VERSION_V2} (got {})",
            manifest.schema_version
        ));
    }

    let raw_id = manifest
        .package
        .id
        .as_deref()
        .ok_or_else(|| format!("{slug}/manifest.toml: [package].id (UUIDv4) is required"))?;
    let clean_id = parse_skill_uuid_v4(raw_id).ok_or_else(|| {
        format!("{slug}/manifest.toml: [package].id '{raw_id}' must be a valid UUIDv4")
    })?;
    manifest.package.id = Some(clean_id.clone());

    let clean_version = manifest.package.version.trim().to_string();
    if !is_valid_strict_semver(&clean_version) {
        return Err(format!(
            "{slug}/manifest.toml: [package].version '{}' must be valid SemVer (MAJOR.MINOR.PATCH)",
            manifest.package.version
        ));
    }
    manifest.package.version = clean_version;

    if manifest.package.authors.is_empty()
        || manifest.package.authors.iter().any(|a| a.trim().is_empty())
    {
        return Err(format!(
            "{slug}/manifest.toml: [package].authors must be a non-empty list of strings"
        ));
    }
    manifest.package.authors = manifest
        .package
        .authors
        .iter()
        .map(|a| a.trim().to_string())
        .collect();

    let pkg_desc = manifest.package.description.trim().to_string();
    if pkg_desc.is_empty() {
        return Err(format!(
            "{slug}/manifest.toml: [package].description must be a non-empty string"
        ));
    }
    let pkg_desc_chars = pkg_desc.chars().count();
    if pkg_desc_chars > MAX_SKILL_PACKAGE_DESCRIPTION_CHARS {
        return Err(format!(
            "{slug}/manifest.toml: [package].description exceeds {MAX_SKILL_PACKAGE_DESCRIPTION_CHARS} chars ({pkg_desc_chars})"
        ));
    }
    manifest.package.description = pkg_desc;

    let clean_license = manifest.package.license.trim().to_string();
    if clean_license.is_empty() {
        return Err(format!(
            "{slug}/manifest.toml: [package].license is required"
        ));
    }
    manifest.package.license = clean_license;

    let cat = manifest
        .package
        .category
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("{slug}/manifest.toml: [package].category is required"))?;
    if skill_category_display_name(cat).is_none() {
        let valid_list: Vec<&str> = VALID_SKILL_CATEGORIES.iter().map(|(s, _)| *s).collect();
        return Err(format!(
            "{slug}/manifest.toml: [package].category '{cat}' must be one of [{}]",
            valid_list.join(", ")
        ));
    }
    manifest.package.category = Some(cat.to_string());

    if manifest.package.tags.is_empty()
        || manifest.package.tags.len() > MAX_SKILL_TAGS
        || manifest
            .package
            .tags
            .iter()
            .any(|t| !is_kebab_case_token(t))
    {
        return Err(format!(
            "{slug}/manifest.toml: [package].tags must contain 1..={MAX_SKILL_TAGS} lowercase kebab-case strings"
        ));
    }

    if let Some(ref hp) = manifest.package.homepage {
        let trimmed = hp.trim();
        if !trimmed.starts_with("https://") {
            return Err(format!(
                "{slug}/manifest.toml: [package].homepage must start with 'https://'"
            ));
        }
        manifest.package.homepage = Some(trimmed.to_string());
    }

    if let Some(ref min_ver) = manifest.package.min_boxxy_version {
        let trimmed = min_ver.trim();
        if !is_valid_strict_semver(trimmed) {
            return Err(format!(
                "{slug}/manifest.toml: [package].min_boxxy_version '{trimmed}' must be valid SemVer"
            ));
        }
        manifest.package.min_boxxy_version = Some(trimmed.to_string());
    }

    // 3. Validate `SKILL.md`
    let skill_md_path = dir.join("SKILL.md");
    let md_meta = fs::symlink_metadata(&skill_md_path)
        .map_err(|_| format!("{slug}: missing required SKILL.md"))?;
    if !md_meta.file_type().is_file() {
        return Err(format!("{slug}/SKILL.md: not a regular file"));
    }
    if md_meta.len() > MAX_SKILL_MD_BYTES {
        return Err(format!(
            "{slug}/SKILL.md: exceeds max size {MAX_SKILL_MD_BYTES} bytes ({})",
            md_meta.len()
        ));
    }
    let md_bytes =
        fs::read(&skill_md_path).map_err(|e| format!("{slug}/SKILL.md: read error ({e})"))?;
    let markdown_text = std::str::from_utf8(&md_bytes)
        .map_err(|e| format!("{slug}/SKILL.md: not valid UTF-8 ({e})"))?;

    let mut warnings = Vec::new();
    let (frontmatter, trimmed_body) =
        validate_strict_skill_markdown(&format!("{slug}/SKILL.md"), markdown_text, &mut warnings)?;

    let instructions_lines = trimmed_body.lines().count();
    let instructions_bytes = trimmed_body.len();

    Ok(ValidatedSkillPackage {
        slug,
        id: clean_id,
        manifest,
        frontmatter,
        instructions_lines,
        instructions_bytes,
        warnings,
    })
}

fn validate_strict_skill_markdown<'a>(
    ctx_label: &str,
    raw_md: &'a str,
    warnings: &mut Vec<String>,
) -> Result<(SkillFrontmatter, &'a str), String> {
    let without_bom = raw_md.strip_prefix('\u{feff}').unwrap_or(raw_md);
    let Some((yaml_str, body)) = split_frontmatter(without_bom) else {
        return Err(format!(
            "{ctx_label}: missing valid YAML frontmatter ('--- ... ---') at top of file"
        ));
    };

    // Enforce the exact 4 KiB header boundary (`read_skill_summary` reads 4096 bytes).
    // `body` starts immediately after the closing `---` newline (or at EOF if no trailing newline).
    let frontmatter_end_offset = without_bom.len() - body.len();
    if frontmatter_end_offset > MAX_FRONTMATTER_SCAN_BYTES {
        return Err(format!(
            "{ctx_label}: YAML frontmatter exceeds {MAX_FRONTMATTER_SCAN_BYTES} bytes ({frontmatter_end_offset} bytes)"
        ));
    }

    if yaml_str.trim().is_empty() {
        return Err(format!(
            "{ctx_label}: YAML frontmatter cannot be empty (requires 'name' and 'description')"
        ));
    }

    let raw_map: std::collections::BTreeMap<String, serde_yml::Value> =
        serde_yml::from_str(yaml_str)
            .map_err(|e| format!("{ctx_label}: invalid YAML frontmatter ({e})"))?;

    let mut unknown_keys: Vec<String> = raw_map
        .keys()
        .filter(|k| !KNOWN_FRONTMATTER_KEYS.contains(&k.as_str()))
        .cloned()
        .collect();
    if !unknown_keys.is_empty() {
        unknown_keys.sort();
        warnings.push(format!(
            "{ctx_label}: unrecognized frontmatter key(s): {}",
            unknown_keys.join(", ")
        ));
    }

    let mut fm: SkillFrontmatter = serde_yml::from_str(yaml_str)
        .map_err(|e| format!("{ctx_label}: invalid frontmatter field types ({e})"))?;

    let clean_name = fm.name.trim().to_string();
    if clean_name.is_empty() {
        return Err(format!(
            "{ctx_label}: frontmatter 'name' must be a non-empty string"
        ));
    }
    if clean_name.chars().count() > MAX_SKILL_NAME_CHARS {
        return Err(format!(
            "{ctx_label}: frontmatter 'name' exceeds {MAX_SKILL_NAME_CHARS} chars"
        ));
    }
    fm.name = clean_name;

    let clean_desc = fm.description.trim().to_string();
    if clean_desc.is_empty() {
        return Err(format!(
            "{ctx_label}: frontmatter 'description' must be a non-empty string"
        ));
    }
    if clean_desc.chars().count() > MAX_SKILL_DESCRIPTION_CHARS {
        return Err(format!(
            "{ctx_label}: frontmatter 'description' exceeds {MAX_SKILL_DESCRIPTION_CHARS} chars"
        ));
    }
    fm.description = clean_desc;

    if fm.triggers.len() > MAX_SKILL_TRIGGERS {
        return Err(format!(
            "{ctx_label}: frontmatter 'triggers' exceeds max {MAX_SKILL_TRIGGERS} entries"
        ));
    }
    let mut clean_triggers = Vec::with_capacity(fm.triggers.len());
    for trig in &fm.triggers {
        let t = trig.trim();
        if t.is_empty() {
            return Err(format!(
                "{ctx_label}: frontmatter 'triggers' cannot contain empty strings"
            ));
        }
        if t.chars().count() > MAX_SKILL_TRIGGER_CHARS {
            return Err(format!(
                "{ctx_label}: trigger phrase exceeds {MAX_SKILL_TRIGGER_CHARS} chars"
            ));
        }
        clean_triggers.push(t.to_string());
    }
    fm.triggers = clean_triggers;

    if fm.pinned {
        warnings.push(format!(
            "{ctx_label}: pinned=true injects this skill on every turn; prefer triggers unless strictly necessary"
        ));
    }

    let trimmed_body = body.trim_start();
    let non_ws_chars = trimmed_body.chars().filter(|c| !c.is_whitespace()).count();
    if non_ws_chars < MIN_SKILL_BODY_NON_WS_CHARS {
        return Err(format!(
            "{ctx_label}: markdown instructions body is too short (min {MIN_SKILL_BODY_NON_WS_CHARS} non-whitespace chars)"
        ));
    }

    Ok((fm, trimmed_body))
}

fn validate_local_v1_markdown(
    ctx_label: &str,
    md_path: &Path,
    warnings: &mut Vec<String>,
) -> Result<(), String> {
    let meta = fs::metadata(md_path).map_err(|e| format!("{ctx_label}: cannot stat file ({e})"))?;
    if !meta.is_file() {
        return Err(format!("{ctx_label}: not a regular file"));
    }
    if meta.len() > MAX_SKILL_MD_BYTES {
        warnings.push(format!(
            "{ctx_label}: large skill file ({} bytes; Skills v2 limit is {MAX_SKILL_MD_BYTES} bytes)",
            meta.len()
        ));
    }
    let bytes = fs::read(md_path).map_err(|e| format!("{ctx_label}: read error ({e})"))?;
    let raw =
        std::str::from_utf8(&bytes).map_err(|e| format!("{ctx_label}: not valid UTF-8 ({e})"))?;
    let without_bom = raw.strip_prefix('\u{feff}').unwrap_or(raw);

    if let Some((yaml_str, body)) = split_frontmatter(without_bom) {
        let fm_end = without_bom.len() - body.len();
        if fm_end > MAX_FRONTMATTER_SCAN_BYTES {
            warnings.push(format!(
                "{ctx_label}: YAML frontmatter exceeds {MAX_FRONTMATTER_SCAN_BYTES} bytes ({fm_end} bytes); Preferences summary scanner only reads the first 4 KiB"
            ));
        }
        if !yaml_str.trim().is_empty()
            && let Err(e) = serde_yml::from_str::<SkillFrontmatter>(yaml_str)
        {
            return Err(format!("{ctx_label}: malformed YAML frontmatter ({e})"));
        }
        if body.trim().is_empty() {
            warnings.push(format!("{ctx_label}: skill markdown body is empty"));
        }
    } else if without_bom.trim().is_empty() {
        warnings.push(format!("{ctx_label}: skill file is empty"));
    }

    Ok(())
}

/// Inspects `<config_dir>/boxxyclaw/skills/` for `boxxy-terminal +doctor`.
///
/// Validates Skills v2 packages (`manifest.toml` + `SKILL.md`), bundled skills, local v1
/// `<slug>/SKILL.md` folders, and legacy `<slug>.md` flat files (flagging shadowed `.md`
/// files, duplicate package UUIDs, and malformed YAML frontmatter or TOML manifests).
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn diagnose_skills_dir(skills_dir: &Path) -> Vec<SkillDirDiagnostic> {
    let Ok(entries) = fs::read_dir(skills_dir) else {
        return Vec::new();
    };

    let mut folder_paths = Vec::new();
    let mut flat_md_paths = Vec::new();
    let mut diagnostics = Vec::new();

    for entry in entries.filter_map(Result::ok) {
        let name_os = entry.file_name();
        let name_lossy = name_os.to_string_lossy();
        if name_lossy.starts_with('.') || name_lossy.eq_ignore_ascii_case("README.md") {
            continue;
        }
        let path = entry.path();
        let Ok(sym_meta) = fs::symlink_metadata(&path) else {
            continue;
        };

        if sym_meta.file_type().is_dir() {
            folder_paths.push(path);
        } else if sym_meta.file_type().is_file()
            && path
                .extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
        {
            flat_md_paths.push(path);
        } else if sym_meta.file_type().is_symlink() {
            // Local symlinked skill folder or file: follow metadata for local v1 use,
            // while `validate_skill_package_dir` still rejects symlinks for Store v2 packages.
            if path.is_dir() {
                folder_paths.push(path);
            } else if path.is_file()
                && path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
            {
                flat_md_paths.push(path);
            }
        }
    }

    folder_paths.sort();
    flat_md_paths.sort();

    let mut folder_slugs = HashSet::new();
    let mut seen_uuids: HashMap<String, String> = HashMap::new();

    for dir_path in folder_paths {
        let slug = dir_path.file_name().map_or_else(
            || "unknown".to_string(),
            |n| n.to_string_lossy().trim().to_string(),
        );
        let is_bundled = is_reserved_skill_slug(&slug);
        let has_receipt = dir_path.join(STORE_RECEIPT_FILENAME).is_file();
        let has_manifest = dir_path.join("manifest.toml").exists();
        let has_skill_md = dir_path.join("SKILL.md").is_file();

        if has_skill_md {
            folder_slugs.insert(slug.clone());
        }

        let source = if is_bundled {
            SkillSource::Bundled
        } else if has_receipt {
            SkillSource::Store
        } else {
            SkillSource::Local
        };

        if is_bundled && has_receipt {
            diagnostics.push(SkillDirDiagnostic {
                slug: slug.clone(),
                uuid: None,
                schema_version: SKILL_SCHEMA_VERSION_V2,
                source: SkillSource::Store,
                is_flat_file: false,
                warnings: Vec::new(),
                error: Some(format!(
                    "{slug}: reserved built-in skill cannot carry a Store package receipt"
                )),
            });
            continue;
        }

        if has_manifest || has_receipt {
            if !is_kebab_case_token(&slug) || slug.len() > MAX_SKILL_SLUG_LEN {
                diagnostics.push(SkillDirDiagnostic {
                    slug: slug.clone(),
                    uuid: None,
                    schema_version: SKILL_SCHEMA_VERSION_V2,
                    source,
                    is_flat_file: false,
                    warnings: Vec::new(),
                    error: Some(format!(
                        "{slug}: Skills v2 directory name must be lowercase kebab-case (max {MAX_SKILL_SLUG_LEN} chars)"
                    )),
                });
                continue;
            }

            match validate_skill_package_dir(&dir_path) {
                Ok(validated) => {
                    let error = if let Some(prev_slug) = seen_uuids.get(&validated.id) {
                        Some(format!(
                            "{slug}/manifest.toml: duplicate [package].id '{}' (already used by '{prev_slug}')",
                            validated.id
                        ))
                    } else {
                        seen_uuids.insert(validated.id.clone(), slug.clone());
                        None
                    };

                    diagnostics.push(SkillDirDiagnostic {
                        slug,
                        uuid: Some(validated.id),
                        schema_version: validated.manifest.schema_version,
                        source,
                        is_flat_file: false,
                        warnings: validated.warnings,
                        error,
                    });
                }
                Err(err) => {
                    diagnostics.push(SkillDirDiagnostic {
                        slug,
                        uuid: None,
                        schema_version: SKILL_SCHEMA_VERSION_V2,
                        source,
                        is_flat_file: false,
                        warnings: Vec::new(),
                        error: Some(err),
                    });
                }
            }
        } else {
            // Bundled or local v1 folder skill (`<slug>/SKILL.md` without `manifest.toml`)
            let skill_md = dir_path.join("SKILL.md");
            if !skill_md.exists() {
                diagnostics.push(SkillDirDiagnostic {
                    slug: slug.clone(),
                    uuid: None,
                    schema_version: 1,
                    source,
                    is_flat_file: false,
                    warnings: vec![format!(
                        "{slug}/: directory has no SKILL.md and is ignored by the skill loader"
                    )],
                    error: None,
                });
                continue;
            }

            let mut warnings = Vec::new();
            let err =
                validate_local_v1_markdown(&format!("{slug}/SKILL.md"), &skill_md, &mut warnings)
                    .err();
            diagnostics.push(SkillDirDiagnostic {
                slug,
                uuid: None,
                schema_version: 1,
                source,
                is_flat_file: false,
                warnings,
                error: err,
            });
        }
    }

    for file_path in flat_md_paths {
        let slug = file_path
            .file_stem()
            .and_then(|s| s.to_str())
            .map_or_else(|| "unknown".to_string(), |s| s.trim().to_string());
        let file_label = file_path.file_name().map_or_else(
            || format!("{slug}.md"),
            |n| n.to_string_lossy().into_owned(),
        );

        let mut warnings = Vec::new();
        if folder_slugs.contains(&slug) {
            warnings.push(format!(
                "{file_label}: shadowed by folder skill '{slug}/SKILL.md' (folder skills take precedence)"
            ));
        }

        let err = validate_local_v1_markdown(&file_label, &file_path, &mut warnings).err();
        diagnostics.push(SkillDirDiagnostic {
            slug,
            uuid: None,
            schema_version: 1,
            source: SkillSource::Local,
            is_flat_file: true,
            warnings,
            error: err,
        });
    }

    diagnostics
}
