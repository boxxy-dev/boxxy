//! Cache & asset hygiene for `+doctor`: finds files Boxxy wrote that nothing references
//! anymore (generated images, Store artwork, interrupted Store installs across characters,
//! themes & skills, and terminal backgrounds) and, with `+doctor --clean`, deletes them permanently.
//!
//! Safety rule: when in doubt, keep. A category whose reference source cannot be read
//! (database, Store catalog JSONs, `settings.json`) is skipped entirely, recently modified
//! entries are kept, and symbolic links are never followed or removed.

use super::{CheckLevel, DiagnosticCheck};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Generated images get a full day so Character Creator previews still awaiting approval
/// (and images from a turn that is still running) are never treated as orphans.
const GENERATED_GRACE: Duration = Duration::from_hours(24);
/// Covers in-flight Store installs and the window between copying a new background and
/// saving it to `settings.json`.
const DEFAULT_GRACE: Duration = Duration::from_hours(1);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AssetCategory {
    GeneratedImages,
    StoreArtwork,
    StoreStaging,
    Backgrounds,
}

impl AssetCategory {
    const ALL: [Self; 4] = [
        Self::GeneratedImages,
        Self::StoreArtwork,
        Self::StoreStaging,
        Self::Backgrounds,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::GeneratedImages => "Generated images",
            Self::StoreArtwork => "Store artwork cache",
            Self::StoreStaging => "Interrupted Store installs",
            Self::Backgrounds => "Terminal backgrounds",
        }
    }

    fn dirs(self, config_dir: &Path) -> Vec<PathBuf> {
        match self {
            Self::GeneratedImages => vec![config_dir.join("boxxyclaw").join("generated")],
            Self::StoreArtwork => vec![config_dir.join("cache").join("store").join("assets")],
            Self::StoreStaging => vec![
                config_dir
                    .join("boxxyclaw")
                    .join("characters")
                    .join(".store-staging"),
                config_dir.join("themes").join(".store-staging"),
                config_dir
                    .join("boxxyclaw")
                    .join("skills")
                    .join(".store-staging"),
            ],
            Self::Backgrounds => vec![config_dir.join("backgrounds")],
        }
    }

    const fn grace(self) -> Duration {
        match self {
            Self::GeneratedImages => GENERATED_GRACE,
            _ => DEFAULT_GRACE,
        }
    }

    /// Only Store staging holds per-install directories; everywhere else Boxxy writes plain
    /// files, so unexpected subdirectories are left alone.
    const fn allows_dirs(self) -> bool {
        matches!(self, Self::StoreStaging)
    }
}

#[derive(Clone, Debug)]
struct AssetEntry {
    path: PathBuf,
    name: String,
    bytes: u64,
    modified: Option<SystemTime>,
    is_dir: bool,
}

/// What each category's "in use" set is built from. `Err` carries a human-readable reason
/// and makes the category be skipped instead of cleaned.
struct AssetReferences {
    generated_names: Result<HashSet<String>, String>,
    store_hashes: Result<HashSet<String>, String>,
    /// File name of the active background (`Ok(None)` = no background configured).
    active_background: Result<Option<String>, String>,
}

enum OrphanMatcher<'a> {
    Generated(&'a HashSet<String>),
    StoreArtwork(&'a HashSet<String>),
    AlwaysOrphan,
    Background(Option<&'a str>),
}

impl OrphanMatcher<'_> {
    fn is_orphan(&self, entry: &AssetEntry) -> bool {
        match self {
            Self::Generated(in_use) => !in_use.contains(&entry.name),
            Self::StoreArtwork(in_use) => {
                // Cached artwork is named `<sha256>.<ext>`.
                let stem = entry.name.split('.').next().unwrap_or_default();
                !in_use.contains(&stem.to_ascii_lowercase())
            }
            Self::AlwaysOrphan => true,
            Self::Background(active) => *active != Some(entry.name.as_str()),
        }
    }
}

#[derive(Default)]
pub(super) struct AssetScan {
    orphans: Vec<(AssetCategory, AssetEntry)>,
    skipped: Vec<(AssetCategory, String)>,
}

#[derive(Default)]
pub(super) struct CleanReport {
    removed: usize,
    freed: u64,
    failures: Vec<String>,
}

/// Lists the direct children of every directory in `dirs`, never following symbolic links.
/// Missing directories simply yield no entries.
fn list_entries_across_dirs(dirs: &[PathBuf], allow_dirs: bool) -> Vec<AssetEntry> {
    let mut entries = Vec::new();
    for dir in dirs {
        let Ok(read_dir) = std::fs::read_dir(dir) else {
            continue;
        };

        for entry in read_dir.flatten() {
            let path = entry.path();
            let Ok(meta) = std::fs::symlink_metadata(&path) else {
                continue;
            };
            // Non-UTF-8 names cannot match references stored as text, so keep them.
            let Some(name) = path.file_name().and_then(|n| n.to_str()).map(str::to_owned) else {
                continue;
            };

            let file_type = meta.file_type();
            let (is_dir, bytes) = if file_type.is_file() {
                (false, meta.len())
            } else if file_type.is_dir() && allow_dirs {
                (true, dir_size(&path))
            } else {
                // Symlinks, sockets, and unexpected subdirectories are never touched.
                continue;
            };

            entries.push(AssetEntry {
                path,
                name,
                bytes,
                modified: meta.modified().ok(),
                is_dir,
            });
        }
    }
    entries.sort_by(|a, b| a.path.cmp(&b.path));
    entries
}

fn dir_size(dir: &Path) -> u64 {
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return 0;
    };
    read_dir
        .flatten()
        .filter_map(|entry| {
            let meta = std::fs::symlink_metadata(entry.path()).ok()?;
            if meta.file_type().is_dir() {
                Some(dir_size(&entry.path()))
            } else if meta.file_type().is_file() {
                Some(meta.len())
            } else {
                None
            }
        })
        .sum()
}

/// Collects every SHA-256 digest mentioned across all cached `*.json` Store catalogs
/// (`store.json`, `characters.json`, `themes.json`, and future categories).
///
/// Requires at least one catalog JSON file to exist and aborts with `Err` if any `.json` file
/// cannot be read or parsed so partial/corrupt caches never cause live artwork deletion.
fn load_store_hashes(config_dir: &Path) -> Result<HashSet<String>, String> {
    let cache_dir = config_dir.join("cache").join("store");
    let read_dir = std::fs::read_dir(&cache_dir)
        .map_err(|e| format!("Store catalog cache unavailable ({e})"))?;

    let mut hashes = HashSet::new();
    let mut json_files_loaded = 0usize;

    for entry_res in read_dir {
        let entry = entry_res.map_err(|e| format!("Store catalog cache unreadable ({e})"))?;
        let path = entry.path();
        let meta = std::fs::symlink_metadata(&path)
            .map_err(|e| format!("Store catalog cache unreadable ({e})"))?;
        if !meta.file_type().is_file() {
            continue;
        }
        let is_json = path
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("json"));
        if !is_json {
            continue;
        }

        let file_label = entry.file_name().to_string_lossy().into_owned();
        let raw = std::fs::read_to_string(&path)
            .map_err(|e| format!("Store catalog '{file_label}' unreadable ({e})"))?;
        let parsed: serde_json::Value = serde_json::from_str(&raw)
            .map_err(|e| format!("Store catalog '{file_label}' is not valid JSON ({e})"))?;
        collect_sha256_strings(&parsed, &mut hashes);
        json_files_loaded += 1;
    }

    if json_files_loaded == 0 {
        return Err("Store catalog cache unavailable (no cached catalog JSON found)".to_string());
    }

    Ok(hashes)
}

fn collect_sha256_strings(value: &serde_json::Value, out: &mut HashSet<String>) {
    match value {
        serde_json::Value::String(s) => {
            let trimmed = s.trim();
            if trimmed.len() == 64 && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
                out.insert(trimmed.to_ascii_lowercase());
            }
        }
        serde_json::Value::Array(items) => {
            for item in items {
                collect_sha256_strings(item, out);
            }
        }
        serde_json::Value::Object(map) => {
            for item in map.values() {
                collect_sha256_strings(item, out);
            }
        }
        _ => {}
    }
}

/// Splits one category's entries into orphans, or returns why the category was skipped.
/// Entries younger than the category's grace period (or with an unknown or future
/// modification time) are always kept.
fn classify(
    category: AssetCategory,
    entries: Vec<AssetEntry>,
    refs: &AssetReferences,
    now: SystemTime,
) -> Result<Vec<AssetEntry>, String> {
    if entries.is_empty() {
        return Ok(Vec::new());
    }

    let matcher = match category {
        AssetCategory::GeneratedImages => {
            OrphanMatcher::Generated(refs.generated_names.as_ref().map_err(Clone::clone)?)
        }
        AssetCategory::StoreArtwork => {
            OrphanMatcher::StoreArtwork(refs.store_hashes.as_ref().map_err(Clone::clone)?)
        }
        AssetCategory::StoreStaging => OrphanMatcher::AlwaysOrphan,
        AssetCategory::Backgrounds => OrphanMatcher::Background(
            refs.active_background
                .as_ref()
                .map_err(Clone::clone)?
                .as_deref(),
        ),
    };

    let grace = category.grace();
    Ok(entries
        .into_iter()
        .filter(|e| {
            let old_enough = e
                .modified
                .and_then(|m| now.duration_since(m).ok())
                .is_some_and(|age| age >= grace);
            old_enough && matcher.is_orphan(e)
        })
        .collect())
}

/// Scans every category under `config_dir`. `load_generated` is only called when generated
/// images exist, receiving their file names, so the database is never opened needlessly.
pub(super) fn scan_assets(
    config_dir: &Path,
    now: SystemTime,
    load_generated: impl FnOnce(&[String]) -> Result<HashSet<String>, String>,
    active_background: Result<Option<String>, String>,
) -> AssetScan {
    let listed: Vec<(AssetCategory, Vec<AssetEntry>)> = AssetCategory::ALL
        .into_iter()
        .map(|c| {
            let dirs = c.dirs(config_dir);
            (c, list_entries_across_dirs(&dirs, c.allows_dirs()))
        })
        .collect();

    let entries_of = |category: AssetCategory| {
        listed
            .iter()
            .find(|(c, _)| *c == category)
            .map_or(&[][..], |(_, e)| e.as_slice())
    };

    let generated = entries_of(AssetCategory::GeneratedImages);
    let generated_names = if generated.is_empty() {
        Ok(HashSet::new())
    } else {
        let names: Vec<String> = generated.iter().map(|e| e.name.clone()).collect();
        load_generated(&names)
    };
    let store_hashes = if entries_of(AssetCategory::StoreArtwork).is_empty() {
        Ok(HashSet::new())
    } else {
        load_store_hashes(config_dir)
    };

    let refs = AssetReferences {
        generated_names,
        store_hashes,
        active_background,
    };

    let mut scan = AssetScan::default();
    for (category, entries) in listed {
        match classify(category, entries, &refs, now) {
            Ok(orphans) => scan
                .orphans
                .extend(orphans.into_iter().map(|e| (category, e))),
            Err(reason) => scan.skipped.push((category, reason)),
        }
    }
    scan
}

/// Deletes every orphan in `scan`, re-checking right before removal that the entry is still a
/// non-symlink direct child of one of its category's allowed directories.
pub(super) fn clean_assets(config_dir: &Path, scan: &AssetScan) -> CleanReport {
    let mut report = CleanReport::default();
    for (category, entry) in &scan.orphans {
        let allowed_dirs = category.dirs(config_dir);
        match remove_entry(&allowed_dirs, entry) {
            Ok(()) => {
                report.removed += 1;
                report.freed += entry.bytes;
            }
            Err(e) => report
                .failures
                .push(format!("{}: {e}", entry.path.display())),
        }
    }
    report
}

fn remove_entry(allowed_dirs: &[PathBuf], entry: &AssetEntry) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(&entry.path)?;
    if meta.file_type().is_symlink() {
        return Err(std::io::Error::other("refusing to remove a symbolic link"));
    }
    let parent = entry
        .path
        .parent()
        .ok_or_else(|| std::io::Error::other("entry has no parent directory"))?;
    let canonical_parent = parent.canonicalize()?;
    let inside_allowed = allowed_dirs
        .iter()
        .filter_map(|d| d.canonicalize().ok())
        .any(|d| d == canonical_parent);
    if !inside_allowed {
        return Err(std::io::Error::other(
            "entry is outside its asset directory",
        ));
    }

    if entry.is_dir && meta.is_dir() {
        std::fs::remove_dir_all(&entry.path)
    } else if !entry.is_dir && meta.is_file() {
        std::fs::remove_file(&entry.path)
    } else {
        Err(std::io::Error::other("entry type changed since the scan"))
    }
}

fn format_skipped_suffix(skipped_count: usize) -> String {
    match skipped_count {
        0 => String::new(),
        1 => " (1 category skipped)".to_string(),
        n => format!(" ({n} categories skipped)"),
    }
}

/// Builds the "Cache & Assets" check, either as a report (`clean = None`) or as the result
/// of `+doctor --clean`.
pub(super) fn check_assets(scan: &AssetScan, clean: Option<&CleanReport>) -> DiagnosticCheck {
    let mut details: Vec<String> = Vec::new();
    let skipped_suffix = format_skipped_suffix(scan.skipped.len());

    let (level, summary) = if let Some(report) = clean {
        details.extend(report.failures.iter().cloned());
        let level = if report.failures.is_empty() {
            CheckLevel::Ok
        } else {
            CheckLevel::Warn
        };
        let summary = if scan.orphans.is_empty() {
            format!("No orphaned files to remove{skipped_suffix}")
        } else {
            let freed = format!(
                "Removed {} item(s), freed {}{skipped_suffix}",
                report.removed,
                format_bytes(report.freed)
            );
            if report.failures.is_empty() {
                freed
            } else {
                format!("{freed}; {} could not be removed", report.failures.len())
            }
        };
        (level, summary)
    } else if scan.orphans.is_empty() {
        let headline = if scan.skipped.is_empty() {
            "No orphaned files".to_string()
        } else {
            format!("No orphaned files found{skipped_suffix}")
        };
        (CheckLevel::Ok, headline)
    } else {
        for category in AssetCategory::ALL {
            let (count, bytes) = scan
                .orphans
                .iter()
                .filter(|(c, _)| *c == category)
                .fold((0usize, 0u64), |(n, b), (_, e)| (n + 1, b + e.bytes));
            if count > 0 {
                details.push(format!(
                    "{}: {count} item(s), {}",
                    category.label(),
                    format_bytes(bytes)
                ));
            }
        }
        let total: u64 = scan.orphans.iter().map(|(_, e)| e.bytes).sum();
        (
            CheckLevel::Warn,
            format!(
                "{} orphaned item(s), {}{skipped_suffix} (run +doctor --clean to remove)",
                scan.orphans.len(),
                format_bytes(total)
            ),
        )
    };

    for (category, reason) in &scan.skipped {
        details.push(format!("{}: skipped, {reason}", category.label()));
    }

    DiagnosticCheck {
        id: "assets",
        label: "Cache & Assets",
        level,
        summary,
        details,
    }
}

#[allow(clippy::cast_precision_loss)]
fn format_bytes(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KiB", "MiB", "GiB", "TiB"];
    if bytes < 1024 {
        return format!("{bytes} B");
    }
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    format!("{value:.1} {}", UNITS[unit])
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: Duration = Duration::from_hours(24);
    const SHA_IN_USE: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
    const SHA_THEME_USE: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
    const SHA_STALE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn write(path: &Path, bytes: usize) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, vec![0u8; bytes]).unwrap();
    }

    fn first_dir(cat: AssetCategory, root: &Path) -> PathBuf {
        cat.dirs(root).into_iter().next().unwrap()
    }

    /// "Now" far enough ahead that every freshly written fixture is past its grace period.
    fn later() -> SystemTime {
        SystemTime::now() + 2 * DAY
    }

    fn orphan_names(scan: &AssetScan, category: AssetCategory) -> Vec<String> {
        scan.orphans
            .iter()
            .filter(|(c, _)| *c == category)
            .map(|(_, e)| e.name.clone())
            .collect()
    }

    // Must match the `load_generated` loader signature expected by `scan_assets`.
    #[allow(clippy::unnecessary_wraps)]
    fn no_generated(_: &[String]) -> Result<HashSet<String>, String> {
        Ok(HashSet::new())
    }

    #[test]
    fn generated_images_keep_referenced_and_recent_files() {
        let dir = tempfile::tempdir().unwrap();
        let gen_dir = first_dir(AssetCategory::GeneratedImages, dir.path());
        write(&gen_dir.join("used.png"), 10);
        write(&gen_dir.join("orphan.png"), 20);

        let referenced = |names: &[String]| {
            assert_eq!(names.len(), 2);
            Ok(HashSet::from(["used.png".to_string()]))
        };
        let scan = scan_assets(dir.path(), later(), referenced, Ok(None));
        assert_eq!(
            orphan_names(&scan, AssetCategory::GeneratedImages),
            ["orphan.png"]
        );

        // Within the 24h grace period nothing is an orphan yet.
        let scan = scan_assets(dir.path(), SystemTime::now(), no_generated, Ok(None));
        assert!(orphan_names(&scan, AssetCategory::GeneratedImages).is_empty());
    }

    #[test]
    fn generated_images_are_skipped_when_the_database_is_unavailable_and_summary_reflects_skip() {
        let dir = tempfile::tempdir().unwrap();
        write(
            &first_dir(AssetCategory::GeneratedImages, dir.path()).join("a.png"),
            10,
        );

        let unavailable = |_: &[String]| Err("database not found".to_string());
        let scan = scan_assets(dir.path(), later(), unavailable, Ok(None));
        assert!(scan.orphans.is_empty());
        assert_eq!(scan.skipped.len(), 1);
        assert_eq!(scan.skipped[0].0, AssetCategory::GeneratedImages);

        let check = check_assets(&scan, None);
        assert_eq!(check.level, CheckLevel::Ok);
        assert_eq!(
            check.summary,
            "No orphaned files found (1 category skipped)"
        );

        let clean_report = clean_assets(dir.path(), &scan);
        let clean_check = check_assets(&scan, Some(&clean_report));
        assert_eq!(
            clean_check.summary,
            "No orphaned files to remove (1 category skipped)"
        );
    }

    #[test]
    fn database_is_not_queried_without_generated_images() {
        let dir = tempfile::tempdir().unwrap();
        let must_not_run = |_: &[String]| -> Result<HashSet<String>, String> {
            panic!("database lookup without generated images")
        };
        let scan = scan_assets(dir.path(), later(), must_not_run, Ok(None));
        assert!(scan.orphans.is_empty() && scan.skipped.is_empty());
    }

    #[test]
    fn store_artwork_keeps_hashes_listed_in_any_cached_store_json_catalog() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache").join("store");
        let chars_catalog = serde_json::json!({
            "items": [{ "assets": { "avatar_sha256": SHA_IN_USE.to_uppercase() } }]
        });
        let themes_catalog = serde_json::json!({
            "items": [{ "package_sha256": SHA_THEME_USE }]
        });
        write(&cache.join("characters.json"), 0);
        std::fs::write(cache.join("characters.json"), chars_catalog.to_string()).unwrap();
        std::fs::write(cache.join("themes.json"), themes_catalog.to_string()).unwrap();

        let assets = first_dir(AssetCategory::StoreArtwork, dir.path());
        write(&assets.join(format!("{SHA_IN_USE}.png")), 10);
        write(&assets.join(format!("{SHA_THEME_USE}.webp")), 10);
        write(&assets.join(format!("{SHA_STALE}.webp")), 10);

        let scan = scan_assets(dir.path(), later(), no_generated, Ok(None));
        assert_eq!(
            orphan_names(&scan, AssetCategory::StoreArtwork),
            [format!("{SHA_STALE}.webp")]
        );

        // If any catalog JSON is corrupted, StoreArtwork is safely skipped entirely.
        std::fs::write(cache.join("themes.json"), b"{corrupt").unwrap();
        let scan_corrupt = scan_assets(dir.path(), later(), no_generated, Ok(None));
        assert!(orphan_names(&scan_corrupt, AssetCategory::StoreArtwork).is_empty());
        assert_eq!(scan_corrupt.skipped[0].0, AssetCategory::StoreArtwork);
    }

    #[test]
    fn store_artwork_is_skipped_without_a_cached_catalog() {
        let dir = tempfile::tempdir().unwrap();
        write(
            &first_dir(AssetCategory::StoreArtwork, dir.path()).join(format!("{SHA_STALE}.png")),
            10,
        );

        let scan = scan_assets(dir.path(), later(), no_generated, Ok(None));
        assert!(scan.orphans.is_empty());
        assert_eq!(scan.skipped[0].0, AssetCategory::StoreArtwork);
    }

    #[test]
    fn store_staging_flags_and_cleans_old_install_directories_across_characters_themes_and_skills()
    {
        let dir = tempfile::tempdir().unwrap();
        let staging_dirs = AssetCategory::StoreStaging.dirs(dir.path());
        let chars_staging = &staging_dirs[0];
        let themes_staging = &staging_dirs[1];
        let skills_staging = &staging_dirs[2];

        write(
            &chars_staging.join("op-1").join("nested").join("AVATAR.png"),
            30,
        );
        write(&chars_staging.join("op-1").join("CHARACTER.toml"), 12);
        write(
            &themes_staging
                .join("op-2")
                .join("yaru-dark")
                .join("THEME.toml"),
            18,
        );
        write(
            &skills_staging
                .join("op-3")
                .join("git-coach")
                .join("SKILL.md"),
            24,
        );

        let scan = scan_assets(dir.path(), later(), no_generated, Ok(None));
        let staged: Vec<_> = scan
            .orphans
            .iter()
            .filter(|(c, _)| *c == AssetCategory::StoreStaging)
            .collect();
        assert_eq!(staged.len(), 3);
        assert!(staged.iter().all(|(_, e)| e.is_dir));
        let total_bytes: u64 = staged.iter().map(|(_, e)| e.bytes).sum();
        assert_eq!(total_bytes, 84);

        // An install that is still in progress (fresh) is kept.
        let fresh_scan = scan_assets(dir.path(), SystemTime::now(), no_generated, Ok(None));
        assert!(orphan_names(&fresh_scan, AssetCategory::StoreStaging).is_empty());

        // Cleaning removes all three staging trees safely.
        let report = clean_assets(dir.path(), &scan);
        assert_eq!(report.removed, 3);
        assert_eq!(report.freed, 84);
        assert!(report.failures.is_empty());
        assert!(!chars_staging.join("op-1").exists());
        assert!(!themes_staging.join("op-2").exists());
        assert!(!skills_staging.join("op-3").exists());
    }

    #[test]
    fn backgrounds_keep_only_the_active_image() {
        let dir = tempfile::tempdir().unwrap();
        let bg = first_dir(AssetCategory::Backgrounds, dir.path());
        write(&bg.join("bg_active.png"), 10);
        write(&bg.join("bg_old.png"), 10);

        let scan = scan_assets(
            dir.path(),
            later(),
            no_generated,
            Ok(Some("bg_active.png".to_string())),
        );
        assert_eq!(
            orphan_names(&scan, AssetCategory::Backgrounds),
            ["bg_old.png"]
        );

        // No background configured: every stored background is unused.
        let scan = scan_assets(dir.path(), later(), no_generated, Ok(None));
        assert_eq!(orphan_names(&scan, AssetCategory::Backgrounds).len(), 2);

        // Unreadable settings must never delete the active background.
        let scan = scan_assets(
            dir.path(),
            later(),
            no_generated,
            Err("settings.json could not be read".to_string()),
        );
        assert!(orphan_names(&scan, AssetCategory::Backgrounds).is_empty());
        assert_eq!(scan.skipped[0].0, AssetCategory::Backgrounds);
    }

    #[cfg(unix)]
    #[test]
    fn symlinks_and_unexpected_directories_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let outside = dir.path().join("outside.png");
        write(&outside, 10);

        let gen_dir = first_dir(AssetCategory::GeneratedImages, dir.path());
        std::fs::create_dir_all(gen_dir.join("subdir")).unwrap();
        std::os::unix::fs::symlink(&outside, gen_dir.join("link.png")).unwrap();

        let scan = scan_assets(dir.path(), later(), no_generated, Ok(None));
        assert!(scan.orphans.is_empty());
        assert!(outside.exists());
    }

    #[test]
    fn clean_removes_only_orphans_and_reports_freed_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let gen_dir = first_dir(AssetCategory::GeneratedImages, dir.path());
        write(&gen_dir.join("used.png"), 10);
        write(&gen_dir.join("orphan.png"), 2048);
        let staging = first_dir(AssetCategory::StoreStaging, dir.path());
        write(&staging.join("op-1").join("file.bin"), 100);

        let referenced = |_: &[String]| Ok(HashSet::from(["used.png".to_string()]));
        let scan = scan_assets(dir.path(), later(), referenced, Ok(None));
        let report = clean_assets(dir.path(), &scan);

        assert_eq!(report.removed, 2);
        assert_eq!(report.freed, 2148);
        assert!(report.failures.is_empty());
        assert!(gen_dir.join("used.png").exists());
        assert!(!gen_dir.join("orphan.png").exists());
        assert!(!staging.join("op-1").exists());
    }

    #[test]
    fn check_reports_warn_with_per_category_details_then_ok_after_clean() {
        let dir = tempfile::tempdir().unwrap();
        write(
            &first_dir(AssetCategory::Backgrounds, dir.path()).join("bg_old.png"),
            3 * 1024 * 1024,
        );

        let scan = scan_assets(dir.path(), later(), no_generated, Ok(None));
        let check = check_assets(&scan, None);
        assert_eq!(check.level, CheckLevel::Warn);
        assert!(check.summary.contains("1 orphaned item(s), 3.0 MiB"));
        assert_eq!(check.details, ["Terminal backgrounds: 1 item(s), 3.0 MiB"]);

        let report = clean_assets(dir.path(), &scan);
        let check = check_assets(&scan, Some(&report));
        assert_eq!(check.level, CheckLevel::Ok);
        assert_eq!(check.summary, "Removed 1 item(s), freed 3.0 MiB");
    }

    #[test]
    fn format_bytes_uses_binary_units() {
        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(1536), "1.5 KiB");
        assert_eq!(format_bytes(5 * 1024 * 1024 * 1024), "5.0 GiB");
    }
}
