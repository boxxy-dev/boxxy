//! Local character package inventory (`package_sha256` / `file_sha256`) and dot-prefixed
//! `.store-receipt.json` provenance persistence.
//!
//! Keeping the receipt filename dot-prefixed (`.store-receipt.json`) guarantees both
//! `boxxy_claw_protocol::character_loader` and `boxxy_agent::character_watcher` ignore it,
//! while user override files (`custom.toml`, `custom_avatar.*`, `custom_portrait.*`) are
//! excluded from `package_sha256` so local theme/avatar tweaks never trigger false updates.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

/// Hidden provenance file stored inside `<characters_dir>/<slug>/.store-receipt.json`.
pub const STORE_RECEIPT_FILENAME: &str = ".store-receipt.json";

/// Local user customization files preserved across Store updates and ignored by `package_sha256`.
pub const USER_OVERRIDE_FILES: &[&str] = &[
    "custom.toml",
    "custom_avatar.png",
    "custom_avatar.webp",
    "custom_portrait.webp",
    "custom_portrait.png",
];

static RECEIPT_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Provenance record written when a package is installed or updated from Boxxy Store.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoreReceipt {
    #[serde(default = "default_receipt_source")]
    pub source: String,
    pub slug: String,
    pub id: String,
    pub installed_version: String,
    pub installed_package_sha256: String,
    #[serde(default)]
    pub installed_file_sha256: BTreeMap<String, String>,
    #[serde(default)]
    pub installed_at: String,
}

fn default_receipt_source() -> String {
    "boxxy-store".to_string()
}

/// Computed local package inventory matching `boxxy-store/scripts/lib/characters.py`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalPackageInventory {
    pub file_sha256: BTreeMap<String, String>,
    pub package_sha256: String,
    pub receipt: Option<StoreReceipt>,
}

/// Computes the lowercase 64-character SHA-256 hex digest of `bytes`.
#[must_use]
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    encode_hex(&digest)
}

/// Computes the lowercase 64-character SHA-256 hex digest of a file on disk.
///
/// # Errors
/// Returns an error if the file cannot be opened or read.
pub fn sha256_file(path: &Path) -> Result<String> {
    let mut file =
        File::open(path).with_context(|| format!("Failed to open {}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 16 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .with_context(|| format!("Failed reading {}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(encode_hex(&hasher.finalize()))
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        let _ = write!(&mut out, "{b:02x}");
    }
    out
}

/// Returns `true` if `raw` is a valid 64-character ASCII hex SHA-256 digest.
#[must_use]
pub fn is_valid_sha256_hex(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed.len() == 64 && trimmed.chars().all(|c| c.is_ascii_hexdigit())
}

/// Returns `true` for user override files (`custom.toml`, `custom_avatar.*`, `custom_portrait.*`),
/// hidden dotfiles (`.store-receipt.json`, `.DS_Store`), and editor temp/swap files.
#[must_use]
pub fn is_ignored_local_file(file_name: &str) -> bool {
    if file_name.is_empty() || file_name.starts_with('.') || file_name.ends_with('~') {
        return true;
    }
    if USER_OVERRIDE_FILES
        .iter()
        .any(|ov| file_name.eq_ignore_ascii_case(ov))
    {
        return true;
    }
    Path::new(file_name)
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("tmp")
                || ext.eq_ignore_ascii_case("swp")
                || ext.eq_ignore_ascii_case("swo")
                || ext.eq_ignore_ascii_case("bak")
        })
}

/// Atomically writes `contents` to `path` via a hidden `.tmp` sibling + `sync_data()` + `rename()`.
pub(crate) fn atomic_write_bytes(path: &Path, contents: &[u8]) -> Result<()> {
    let parent = path
        .parent()
        .with_context(|| format!("Target path has no parent: {}", path.display()))?;
    fs::create_dir_all(parent)
        .with_context(|| format!("Failed to create directory {}", parent.display()))?;

    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("store_file");
    let seq = RECEIPT_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
    let tmp_path = parent.join(format!(".{name}.{}.{seq}.tmp", std::process::id()));

    let write_res = (|| -> std::io::Result<()> {
        let mut f = File::create(&tmp_path)?;
        f.write_all(contents)?;
        f.sync_data()
    })();

    if let Err(err) = write_res {
        let _ = fs::remove_file(&tmp_path);
        return Err(err).with_context(|| format!("Failed writing {}", tmp_path.display()));
    }

    if let Err(err) = fs::rename(&tmp_path, path) {
        let _ = fs::remove_file(&tmp_path);
        return Err(err).with_context(|| {
            format!(
                "Failed renaming {} to {}",
                tmp_path.display(),
                path.display()
            )
        });
    }
    Ok(())
}

/// Reads `<char_dir>/.store-receipt.json` if present and valid.
#[must_use]
pub fn read_store_receipt(char_dir: &Path) -> Option<StoreReceipt> {
    let raw = fs::read_to_string(char_dir.join(STORE_RECEIPT_FILENAME)).ok()?;
    serde_json::from_str::<StoreReceipt>(&raw).ok()
}

/// Writes `<char_dir>/.store-receipt.json` atomically.
///
/// # Errors
/// Returns an error if serializing or writing the receipt fails.
pub fn write_store_receipt(char_dir: &Path, receipt: &StoreReceipt) -> Result<()> {
    let mut json = serde_json::to_vec_pretty(receipt).context("Failed to serialize receipt")?;
    json.push(b'\n');
    atomic_write_bytes(&char_dir.join(STORE_RECEIPT_FILENAME), &json)
}

/// Computes the deterministic `package_sha256` and per-file SHA-256 map for `char_dir`.
///
/// Matches `boxxy-store/scripts/lib/characters.py` (`"{name}\0{sha256}\n"` sorted
/// lexicographically by filename), while excluding user overrides and hidden/temp files.
///
/// # Errors
/// Returns an error if `char_dir` cannot be read or a regular package file cannot be hashed.
pub fn compute_local_package_inventory(char_dir: &Path) -> Result<LocalPackageInventory> {
    let mut file_sha256 = BTreeMap::new();
    for entry_res in
        fs::read_dir(char_dir).with_context(|| format!("Failed reading {}", char_dir.display()))?
    {
        let entry = entry_res?;
        let file_name_os = entry.file_name();
        let Some(file_name) = file_name_os.to_str() else {
            continue;
        };
        if is_ignored_local_file(file_name) {
            continue;
        }
        let ft = entry.file_type()?;
        if !ft.is_file() {
            continue;
        }
        let digest = sha256_file(&entry.path())?;
        file_sha256.insert(file_name.to_string(), digest);
    }

    let mut pkg_hasher = Sha256::new();
    for (name, digest) in &file_sha256 {
        pkg_hasher.update(name.as_bytes());
        pkg_hasher.update(b"\0");
        pkg_hasher.update(digest.as_bytes());
        pkg_hasher.update(b"\n");
    }

    Ok(LocalPackageInventory {
        file_sha256,
        package_sha256: encode_hex(&pkg_hasher.finalize()),
        receipt: read_store_receipt(char_dir),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_package_inventory_matches_python_algorithm_and_ignores_custom_overrides() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let char_dir = tmp.path().join("alpha-mentor");
        fs::create_dir_all(&char_dir).expect("mkdir");

        fs::write(
            char_dir.join("CHARACTER.toml"),
            b"display_name = \"Alpha\"\n",
        )
        .unwrap();
        fs::write(char_dir.join("manifest.toml"), b"schema_version = 2\n").unwrap();
        fs::write(char_dir.join("AVATAR.png"), b"png-bytes").unwrap();
        fs::write(char_dir.join("portrait.webp"), b"webp-bytes").unwrap();

        let baseline = compute_local_package_inventory(&char_dir).unwrap();
        assert_eq!(baseline.file_sha256.len(), 4);

        // Adding local user overrides, receipt, and editor swap files must NOT alter `package_sha256`!
        fs::write(char_dir.join("custom.toml"), b"color = \"#123456\"\n").unwrap();
        fs::write(char_dir.join("custom_avatar.png"), b"user-avatar").unwrap();
        fs::write(char_dir.join("custom_portrait.webp"), b"user-portrait").unwrap();
        fs::write(char_dir.join(".CHARACTER.toml.swp"), b"vim-swap").unwrap();
        fs::write(char_dir.join("CHARACTER.toml~"), b"backup").unwrap();

        let receipt = StoreReceipt {
            source: "boxxy-store".to_string(),
            slug: "alpha-mentor".to_string(),
            id: "11111111-2222-4333-8444-555555555555".to_string(),
            installed_version: "1.0.0".to_string(),
            installed_package_sha256: baseline.package_sha256.clone(),
            installed_file_sha256: baseline.file_sha256.clone(),
            installed_at: "2026-12-10T00:00:00Z".to_string(),
        };
        write_store_receipt(&char_dir, &receipt).unwrap();

        let with_overrides = compute_local_package_inventory(&char_dir).unwrap();
        assert_eq!(with_overrides.package_sha256, baseline.package_sha256);
        assert_eq!(with_overrides.file_sha256, baseline.file_sha256);
        assert_eq!(with_overrides.receipt.as_ref(), Some(&receipt));
    }
}
