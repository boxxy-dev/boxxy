//! Shared `.tar.gz` stream extractor, per-file SHA-256 verifier, user-override preserver,
//! and atomic Linux `renameat2(RENAME_EXCHANGE)` directory swapper.

use crate::client::StoreError;
use crate::receipt::{atomic_write_bytes, is_ignored_local_file, is_valid_sha256_hex};
use crate::schema::PackageDownloadSpec;
use flate2::read::GzDecoder;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};

pub(crate) const STAGING_DIR_NAME: &str = ".store-staging";

/// RAII cleanup guard ensuring `<parent_dir>/.store-staging/<op-uuid>/` is always deleted.
pub(super) struct StagingDirGuard(pub(super) PathBuf);

impl Drop for StagingDirGuard {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[allow(clippy::too_many_lines)]
pub(super) fn extract_and_verify_tar_gz(
    expected_slug: &str,
    download: &PackageDownloadSpec,
    tar_gz_bytes: &[u8],
    staged_pkg_dir: &Path,
    max_uncompressed_ceiling: u64,
    strict_allowed_filenames: Option<&[&str]>,
) -> Result<(), StoreError> {
    if download.file_sha256.is_empty() {
        return Err(StoreError::InvalidPackage(
            "Catalog entry has an empty file_sha256 manifest".to_string(),
        ));
    }
    for (fname, fsha) in &download.file_sha256 {
        if !is_valid_sha256_hex(fsha) {
            return Err(StoreError::InvalidPackage(format!(
                "Invalid SHA-256 for declared file '{fname}'"
            )));
        }
        if let Some(allowlist) = strict_allowed_filenames
            && !allowlist.contains(&fname.as_str())
        {
            return Err(StoreError::InvalidPackage(format!(
                "Disallowed file '{fname}' declared in package manifest"
            )));
        }
    }

    let max_uncompressed = if download.uncompressed_size > 0 {
        download
            .uncompressed_size
            .saturating_add(4096)
            .min(max_uncompressed_ceiling)
    } else {
        max_uncompressed_ceiling
    };

    let decoder = GzDecoder::new(tar_gz_bytes);
    let mut archive = tar::Archive::new(decoder);
    archive.set_preserve_permissions(false);
    archive.set_preserve_mtime(false);

    let entries = archive
        .entries()
        .map_err(|e| StoreError::InvalidPackage(format!("Corrupt tar stream: {e}")))?;

    let mut total_uncompressed: u64 = 0;
    let mut extracted_files: BTreeMap<String, String> = BTreeMap::new();

    for entry_res in entries {
        let mut entry =
            entry_res.map_err(|e| StoreError::InvalidPackage(format!("Corrupt tar entry: {e}")))?;
        let entry_type = entry.header().entry_type();

        if entry_type.is_pax_global_extensions() || entry_type.is_pax_local_extensions() {
            if entry.size() > 4096 {
                return Err(StoreError::InvalidPackage(
                    "Oversized PAX header in archive".to_string(),
                ));
            }
            continue;
        }

        let raw_path = entry
            .path()
            .map_err(|e| StoreError::InvalidPackage(format!("Invalid UTF-8 path in tar: {e}")))?
            .into_owned();

        let mut normal_parts = Vec::with_capacity(2);
        for comp in raw_path.components() {
            match comp {
                Component::Normal(os) => {
                    let Some(s) = os.to_str() else {
                        return Err(StoreError::InvalidPackage(
                            "Non-UTF-8 filename in tar archive".to_string(),
                        ));
                    };
                    normal_parts.push(s);
                }
                _ => {
                    return Err(StoreError::InvalidPackage(format!(
                        "Unsafe path component in tar entry '{}'",
                        raw_path.display()
                    )));
                }
            }
        }

        if entry_type == tar::EntryType::Directory {
            if normal_parts.as_slice() == [expected_slug] {
                continue;
            }
            return Err(StoreError::InvalidPackage(format!(
                "Unexpected directory '{}' in archive",
                raw_path.display()
            )));
        }

        if entry_type != tar::EntryType::Regular {
            return Err(StoreError::InvalidPackage(format!(
                "Unsupported non-regular tar entry '{}' ({entry_type:?})",
                raw_path.display()
            )));
        }

        let [prefix_slug, file_name] = normal_parts.as_slice() else {
            return Err(StoreError::InvalidPackage(format!(
                "Archive entry '{}' must sit directly under '{expected_slug}/'",
                raw_path.display()
            )));
        };
        if *prefix_slug != expected_slug {
            return Err(StoreError::InvalidPackage(format!(
                "Archive entry root '{prefix_slug}' does not match expected slug '{expected_slug}'"
            )));
        }
        if is_ignored_local_file(file_name) {
            return Err(StoreError::InvalidPackage(format!(
                "Forbidden hidden or user-override file '{file_name}' inside store archive"
            )));
        }
        if let Some(allowlist) = strict_allowed_filenames
            && !allowlist.contains(file_name)
        {
            return Err(StoreError::InvalidPackage(format!(
                "Forbidden file '{file_name}' inside package archive"
            )));
        }
        let Some(expected_file_sha) = download.file_sha256.get(*file_name) else {
            return Err(StoreError::InvalidPackage(format!(
                "Undeclared file '{file_name}' in archive"
            )));
        };
        if extracted_files.contains_key(*file_name) {
            return Err(StoreError::InvalidPackage(format!(
                "Duplicate file '{file_name}' in archive"
            )));
        }

        let remaining_budget = max_uncompressed
            .checked_sub(total_uncompressed)
            .ok_or_else(|| {
                StoreError::InvalidPackage("Archive exceeded uncompressed size limit".to_string())
            })?;
        if entry.size() > remaining_budget {
            return Err(StoreError::InvalidPackage(format!(
                "Entry '{file_name}' ({} B) exceeds uncompressed safety budget",
                entry.size()
            )));
        }

        let out_path = staged_pkg_dir.join(file_name);
        let mut out_file = File::create(&out_path)
            .map_err(|e| StoreError::Io(format!("Failed creating {}: {e}", out_path.display())))?;
        let mut hasher = Sha256::new();
        let mut limited = (&mut entry).take(remaining_budget + 1);
        let mut chunk = [0u8; 16 * 1024];
        let mut written_for_entry: u64 = 0;

        loop {
            let n = limited
                .read(&mut chunk)
                .map_err(|e| StoreError::InvalidPackage(format!("Decompression error: {e}")))?;
            if n == 0 {
                break;
            }
            written_for_entry += n as u64;
            if written_for_entry > remaining_budget {
                return Err(StoreError::InvalidPackage(
                    "Archive exceeded uncompressed size budget during stream".to_string(),
                ));
            }
            hasher.update(&chunk[..n]);
            out_file
                .write_all(&chunk[..n])
                .map_err(|e| StoreError::Io(e.to_string()))?;
        }
        out_file
            .sync_data()
            .map_err(|e| StoreError::Io(e.to_string()))?;

        total_uncompressed += written_for_entry;
        let digest = hasher.finalize();
        let mut hex = String::with_capacity(64);
        for b in digest {
            let _ = write!(&mut hex, "{b:02x}");
        }
        if !hex.eq_ignore_ascii_case(expected_file_sha) {
            return Err(StoreError::ChecksumMismatch {
                label: format!("{expected_slug}/{file_name}"),
                expected: expected_file_sha.clone(),
                actual: hex,
            });
        }

        extracted_files.insert((*file_name).to_string(), hex);
    }

    for expected_name in download.file_sha256.keys() {
        if !extracted_files.contains_key(expected_name) {
            return Err(StoreError::InvalidPackage(format!(
                "Archive is missing declared file '{expected_name}'"
            )));
        }
    }

    for listed_name in &download.files {
        if !extracted_files.contains_key(listed_name) {
            return Err(StoreError::InvalidPackage(format!(
                "Archive is missing listed file '{listed_name}'"
            )));
        }
    }

    Ok(())
}

pub(super) fn copy_preserved_user_overrides(
    existing_dir: &Path,
    staged_dir: &Path,
    override_files: &[&str],
    max_file_bytes: u64,
) -> Result<(), StoreError> {
    for override_name in override_files {
        let src = existing_dir.join(override_name);
        let Ok(sym_meta) = fs::symlink_metadata(&src) else {
            continue;
        };
        if !sym_meta.file_type().is_file() || sym_meta.len() > max_file_bytes {
            continue;
        }
        let bytes = fs::read(&src)
            .map_err(|e| StoreError::Io(format!("Failed preserving {}: {e}", src.display())))?;
        atomic_write_bytes(&staged_dir.join(override_name), &bytes).map_err(|e| {
            StoreError::Io(format!("Failed writing preserved {override_name}: {e}"))
        })?;
    }
    Ok(())
}

/// Atomically swaps `staged_dir` and existing `target_dir` using Linux `renameat2(RENAME_EXCHANGE)`
/// so `target_dir` is never absent on disk for even a single syscall. Falls back to a
/// `.store-backup-*` swap with rollback on filesystems that do not support `RENAME_EXCHANGE`.
pub(super) fn atomic_replace_existing_dir(
    staged_dir: &Path,
    target_dir: &Path,
    parent_dir: &Path,
) -> Result<(), StoreError> {
    #[cfg(target_os = "linux")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt as _;

        if let (Ok(old_c), Ok(new_c)) = (
            CString::new(staged_dir.as_os_str().as_bytes()),
            CString::new(target_dir.as_os_str().as_bytes()),
        ) {
            // SAFETY: Both paths are valid NUL-terminated CStrings; `AT_FDCWD` resolves paths
            // normally and `RENAME_EXCHANGE` atomically swaps two existing directories on the
            // same mount without deleting either.
            let rc = unsafe {
                libc::renameat2(
                    libc::AT_FDCWD,
                    old_c.as_ptr(),
                    libc::AT_FDCWD,
                    new_c.as_ptr(),
                    libc::RENAME_EXCHANGE,
                )
            };
            if rc == 0 {
                return Ok(());
            }
            let err = std::io::Error::last_os_error();
            if !matches!(
                err.raw_os_error(),
                Some(libc::EINVAL | libc::ENOSYS | libc::EOPNOTSUPP)
            ) {
                return Err(StoreError::Io(format!(
                    "Atomic directory swap failed for {}: {err}",
                    target_dir.display()
                )));
            }
        }
    }

    let backup_dir = parent_dir.join(format!(".store-backup-{}", uuid::Uuid::new_v4()));
    fs::rename(target_dir, &backup_dir).map_err(|e| {
        StoreError::Io(format!(
            "Failed backing up existing package {}: {e}",
            target_dir.display()
        ))
    })?;
    if let Err(err) = fs::rename(staged_dir, target_dir) {
        let _ = fs::rename(&backup_dir, target_dir);
        return Err(StoreError::Io(format!(
            "Failed activating updated package {}: {err}",
            target_dir.display()
        )));
    }
    let _ = fs::remove_dir_all(&backup_dir);
    Ok(())
}

pub(super) fn sync_dir_best_effort(dir: &Path) {
    if let Ok(f) = File::open(dir) {
        let _ = f.sync_all();
    }
}
