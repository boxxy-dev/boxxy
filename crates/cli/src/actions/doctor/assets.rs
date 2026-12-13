//! Cache & asset hygiene for `+doctor`: finds files Boxxy wrote that nothing references
//! anymore (generated images, Store artwork, interrupted Store installs, and terminal
//! backgrounds) and, with `+doctor --clean`, deletes them permanently.
//!
//! Safety rule: when in doubt, keep. A category whose reference source cannot be read
//! (database, Store catalog, `settings.json`) is skipped entirely, recently modified entries
//! are kept, and symbolic links are never followed or removed.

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

    fn dir(self, config_dir: &Path) -> PathBuf {
        match self {
            Self::GeneratedImages => config_dir.join("boxxyclaw").join("generated"),
            Self::StoreArtwork => config_dir.join("cache").join("store").join("assets"),
            Self::StoreStaging => config_dir
                .join("boxxyclaw")
                .join("characters")
                .join(".store-staging"),
            Self::Backgrounds => config_dir.join("backgrounds"),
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

/// Lists the direct children of `dir`, never following symbolic links. A missing directory
/// simply yields no entries.
fn list_entries(dir: &Path, allow_dirs: bool) -> Vec<AssetEntry> {
    let Ok(read_dir) = std::fs::read_dir(dir) else {
        return Vec::new();
    };

    let mut entries = Vec::new();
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
    entries.sort_by(|a, b| a.name.cmp(&b.name));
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

/// Collects every SHA-256 digest mentioned in the cached Store catalogs. Any 64-character hex
/// string counts, so artwork referenced from any field of either catalog is kept.
fn load_store_hashes(config_dir: &Path) -> Result<HashSet<String>, String> {
    let cache_dir = config_dir.join("cache").join("store");
    let characters_path = cache_dir.join("characters.json");
    let raw = std::fs::read_to_string(&characters_path)
        .map_err(|e| format!("Store catalog cache unavailable ({e})"))?;
    let catalog: serde_json::Value = serde_json::from_str(&raw)
        .map_err(|e| format!("Store catalog cache is not valid JSON ({e})"))?;

    let mut hashes = HashSet::new();
    collect_sha256_strings(&catalog, &mut hashes);
    if let Ok(store_raw) = std::fs::read_to_string(cache_dir.join("store.json"))
        && let Ok(store) = serde_json::from_str::<serde_json::Value>(&store_raw)
    {
        collect_sha256_strings(&store, &mut hashes);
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

    let is_orphan: Box<dyn Fn(&AssetEntry) -> bool + '_> = match category {
        AssetCategory::GeneratedImages => {
            let in_use = refs.generated_names.as_ref().map_err(Clone::clone)?;
            Box::new(move |e| !in_use.contains(&e.name))
        }
        AssetCategory::StoreArtwork => {
            let in_use = refs.store_hashes.as_ref().map_err(Clone::clone)?;
            // Cached artwork is named `<sha256>.<ext>`.
            Box::new(move |e| {
                let stem = e.name.split('.').next().unwrap_or_default();
                !in_use.contains(&stem.to_ascii_lowercase())
            })
        }
        AssetCategory::StoreStaging => Box::new(|_| true),
        AssetCategory::Backgrounds => {
            let active = refs.active_background.as_ref().map_err(Clone::clone)?;
            Box::new(move |e| active.as_deref() != Some(e.name.as_str()))
        }
    };

    let grace = category.grace();
    Ok(entries
        .into_iter()
        .filter(|e| {
            let old_enough = e
                .modified
                .and_then(|m| now.duration_since(m).ok())
                .is_some_and(|age| age >= grace);
            old_enough && is_orphan(e)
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
        .map(|c| (c, list_entries(&c.dir(config_dir), c.allows_dirs())))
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
/// non-symlink direct child of its category directory.
pub(super) fn clean_assets(config_dir: &Path, scan: &AssetScan) -> CleanReport {
    let mut report = CleanReport::default();
    for (category, entry) in &scan.orphans {
        match remove_entry(&category.dir(config_dir), entry) {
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

fn remove_entry(category_dir: &Path, entry: &AssetEntry) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(&entry.path)?;
    if meta.file_type().is_symlink() {
        return Err(std::io::Error::other("refusing to remove a symbolic link"));
    }
    let parent = entry
        .path
        .parent()
        .ok_or_else(|| std::io::Error::other("entry has no parent directory"))?;
    if parent.canonicalize()? != category_dir.canonicalize()? {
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

/// Builds the "Cache & Assets" check, either as a report (`clean = None`) or as the result
/// of `+doctor --clean`.
pub(super) fn check_assets(scan: &AssetScan, clean: Option<&CleanReport>) -> DiagnosticCheck {
    let mut details: Vec<String> = Vec::new();
    let (level, summary) = if let Some(report) = clean {
        details.extend(report.failures.iter().cloned());
        let level = if report.failures.is_empty() {
            CheckLevel::Ok
        } else {
            CheckLevel::Warn
        };
        let summary = if scan.orphans.is_empty() {
            "No orphaned files to remove".to_string()
        } else {
            let freed = format!(
                "Removed {} item(s), freed {}",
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
        (CheckLevel::Ok, "No orphaned files".to_string())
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
                "{} orphaned item(s), {} (run +doctor --clean to remove)",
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
    const SHA_STALE: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";

    fn write(path: &Path, bytes: usize) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, vec![0u8; bytes]).unwrap();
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
        let gen_dir = AssetCategory::GeneratedImages.dir(dir.path());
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
    fn generated_images_are_skipped_when_the_database_is_unavailable() {
        let dir = tempfile::tempdir().unwrap();
        write(
            &AssetCategory::GeneratedImages.dir(dir.path()).join("a.png"),
            10,
        );

        let unavailable = |_: &[String]| Err("database not found".to_string());
        let scan = scan_assets(dir.path(), later(), unavailable, Ok(None));
        assert!(scan.orphans.is_empty());
        assert_eq!(scan.skipped.len(), 1);
        assert_eq!(scan.skipped[0].0, AssetCategory::GeneratedImages);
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
    fn store_artwork_keeps_hashes_listed_in_the_cached_catalog() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join("cache").join("store");
        let catalog = serde_json::json!({
            "characters": [{ "assets": { "avatar_sha256": SHA_IN_USE.to_uppercase() } }]
        });
        write(&cache.join("characters.json"), 0);
        std::fs::write(cache.join("characters.json"), catalog.to_string()).unwrap();

        let assets = AssetCategory::StoreArtwork.dir(dir.path());
        write(&assets.join(format!("{SHA_IN_USE}.png")), 10);
        write(&assets.join(format!("{SHA_STALE}.webp")), 10);

        let scan = scan_assets(dir.path(), later(), no_generated, Ok(None));
        assert_eq!(
            orphan_names(&scan, AssetCategory::StoreArtwork),
            [format!("{SHA_STALE}.webp")]
        );
    }

    #[test]
    fn store_artwork_is_skipped_without_a_cached_catalog() {
        let dir = tempfile::tempdir().unwrap();
        write(
            &AssetCategory::StoreArtwork
                .dir(dir.path())
                .join(format!("{SHA_STALE}.png")),
            10,
        );

        let scan = scan_assets(dir.path(), later(), no_generated, Ok(None));
        assert!(scan.orphans.is_empty());
        assert_eq!(scan.skipped[0].0, AssetCategory::StoreArtwork);
    }

    #[test]
    fn store_staging_flags_old_install_directories_with_their_full_size() {
        let dir = tempfile::tempdir().unwrap();
        let staging = AssetCategory::StoreStaging.dir(dir.path());
        write(&staging.join("op-1").join("nested").join("AVATAR.png"), 30);
        write(&staging.join("op-1").join("CHARACTER.toml"), 12);

        let scan = scan_assets(dir.path(), later(), no_generated, Ok(None));
        let staged: Vec<_> = scan
            .orphans
            .iter()
            .filter(|(c, _)| *c == AssetCategory::StoreStaging)
            .collect();
        assert_eq!(staged.len(), 1);
        assert!(staged[0].1.is_dir);
        assert_eq!(staged[0].1.bytes, 42);

        // An install that is still in progress (fresh) is kept.
        let scan = scan_assets(dir.path(), SystemTime::now(), no_generated, Ok(None));
        assert!(orphan_names(&scan, AssetCategory::StoreStaging).is_empty());
    }

    #[test]
    fn backgrounds_keep_only_the_active_image() {
        let dir = tempfile::tempdir().unwrap();
        let bg = AssetCategory::Backgrounds.dir(dir.path());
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

        let gen_dir = AssetCategory::GeneratedImages.dir(dir.path());
        std::fs::create_dir_all(gen_dir.join("subdir")).unwrap();
        std::os::unix::fs::symlink(&outside, gen_dir.join("link.png")).unwrap();

        let scan = scan_assets(dir.path(), later(), no_generated, Ok(None));
        assert!(scan.orphans.is_empty());
        assert!(outside.exists());
    }

    #[test]
    fn clean_removes_only_orphans_and_reports_freed_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let gen_dir = AssetCategory::GeneratedImages.dir(dir.path());
        write(&gen_dir.join("used.png"), 10);
        write(&gen_dir.join("orphan.png"), 2048);
        let staging = AssetCategory::StoreStaging.dir(dir.path());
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
            &AssetCategory::Backgrounds
                .dir(dir.path())
                .join("bg_old.png"),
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
