use base64::Engine;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;

use super::{Action, Transmission};

/// Uniform KGP file/SHM failure string mandated by the Kitty Graphics Protocol spec so
/// untrusted escape sequences cannot probe host path existence, file types, or permissions.
pub(super) const EBADF_READ_FAILED: &str = "EBADF:Failed to read image file";

#[inline]
pub(crate) fn decode_kitty_base64(input: &[u8]) -> Result<Vec<u8>, base64::DecodeError> {
    #[cfg(any(
        target_arch = "x86_64",
        all(target_arch = "aarch64", target_feature = "neon")
    ))]
    {
        static ENGINE: OnceLock<base64::engine::Simd> = OnceLock::new();
        ENGINE
            .get_or_init(|| {
                base64::engine::Simd::standard(base64::engine::general_purpose::PAD_INDIFFERENT)
            })
            .decode(input)
    }
    #[cfg(not(any(
        target_arch = "x86_64",
        all(target_arch = "aarch64", target_feature = "neon")
    )))]
    {
        base64::engine::general_purpose::STANDARD_PAD_INDIFFERENT.decode(input)
    }
}

/// Returns `true` if `path` resides inside a sensitive virtual or device filesystem
/// where merely opening a node can block indefinitely or trigger kernel side effects.
#[inline]
fn is_sensitive_path(path: &Path) -> bool {
    if !path.is_absolute() {
        return true;
    }
    if path.starts_with("/proc") || path.starts_with("/sys") {
        return true;
    }
    if path.starts_with("/dev") && !path.starts_with("/dev/shm") {
        return true;
    }
    false
}

/// Returns `true` if `path` satisfies Kitty's security requirements for `t=t` auto-deletion:
/// 1. Full path string contains `"tty-graphics-protocol"`, and
/// 2. Path resolves inside a known temporary directory (`/tmp`, `/dev/shm`, `/var/tmp`, or
///    `std::env::temp_dir()`) without `..` parent traversal segments.
pub(super) fn is_safe_kitty_temp_file(path: &Path) -> bool {
    let Some(path_str) = path.to_str() else {
        return false;
    };
    if !path_str.contains("tty-graphics-protocol") {
        return false;
    }
    if path
        .components()
        .any(|c| matches!(c, Component::ParentDir))
    {
        return false;
    }

    let env_tmp = std::env::temp_dir();
    let in_known_tmp = |p: &Path| {
        p.starts_with("/tmp")
            || p.starts_with("/dev/shm")
            || p.starts_with("/var/tmp")
            || p.starts_with(&env_tmp)
    };

    if !in_known_tmp(path) {
        return false;
    }
    // Also verify canonical parent if resolvable so a symlink inside `/tmp` cannot redirect
    // deletion outside the temporary directory tree.
    if let Some(parent) = path.parent()
        && let Ok(canon_parent) = std::fs::canonicalize(parent)
    {
        let canon_env_tmp = std::fs::canonicalize(&env_tmp).unwrap_or(env_tmp);
        return canon_parent.starts_with("/tmp")
            || canon_parent.starts_with("/dev/shm")
            || canon_parent.starts_with("/var/tmp")
            || canon_parent.starts_with(&canon_env_tmp);
    }
    true
}

/// Resolves a POSIX shared-memory object name to a safe `/dev/shm/<entry>` path,
/// accepting names with or without a leading `/` while rejecting path traversal.
fn resolve_shm_path(raw_name: &str) -> Option<PathBuf> {
    let trimmed = raw_name.strip_prefix('/').unwrap_or(raw_name);
    if trimmed.is_empty()
        || trimmed == "."
        || trimmed == ".."
        || trimmed.contains('/')
        || trimmed.contains('\0')
    {
        return None;
    }
    Some(PathBuf::from("/dev/shm").join(trimmed))
}

/// Reads a bounded byte slice from a regular file (`offset`, `size`, capped at `max_bytes`).
fn read_regular_file_slice(
    path: &Path,
    offset: Option<u32>,
    size: Option<u32>,
    max_bytes: usize,
) -> Result<Vec<u8>, std::io::Error> {
    if is_sensitive_path(path) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            "refusing sensitive path",
        ));
    }

    // `std::fs::metadata` follows symlinks (and fails on symlink loops) as required by KGP.
    let meta = std::fs::metadata(path)?;
    if !meta.file_type().is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "not a regular file",
        ));
    }

    let file_len = meta.len();
    let start = u64::from(offset.unwrap_or(0));
    if start > file_len {
        return Err(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "offset exceeds file size",
        ));
    }

    let available = file_len - start;
    let to_read_u64 = match size.filter(|&s| s > 0) {
        Some(req) => {
            let req = u64::from(req);
            if req > available {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::UnexpectedEof,
                    "file smaller than requested S size",
                ));
            }
            req
        }
        None => available,
    };

    if to_read_u64 > max_bytes as u64 {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "image file exceeds maximum quota",
        ));
    }

    let to_read = to_read_u64 as usize;
    let mut file = File::open(path)?;
    if !file.metadata()?.file_type().is_file() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            "opened descriptor is not a regular file",
        ));
    }
    if start > 0 {
        file.seek(SeekFrom::Start(start))?;
    }

    let mut buf = Vec::with_capacity(to_read);
    file.take(to_read_u64).read_to_end(&mut buf)?;
    if buf.len() < to_read {
        return Err(std::io::Error::new(
            std::io::ErrorKind::UnexpectedEof,
            "short read from image file",
        ));
    }
    Ok(buf)
}

/// Loads local image bytes for `Transmission::File`, `TempFile`, or `SharedMemory`,
/// applying `O=`/`S=` bounds, security checks, and spec-mandated cleanup & uniform errors.
pub(super) fn load_local_transmission(
    transmission: Transmission,
    action: Action,
    raw_payload: &[u8],
    offset: Option<u32>,
    size: Option<u32>,
    max_bytes: usize,
) -> Result<Vec<u8>, String> {
    let Ok(raw_str) = std::str::from_utf8(raw_payload) else {
        log::debug!("KittyGraphics: Non-UTF8 path/shm payload");
        return Err(EBADF_READ_FAILED.to_string());
    };
    if raw_str.is_empty() || raw_str.contains('\0') {
        return Err(EBADF_READ_FAILED.to_string());
    }

    match transmission {
        Transmission::Direct => unreachable!(),
        Transmission::File | Transmission::TempFile => {
            let path = Path::new(raw_str);
            let res = read_regular_file_slice(path, offset, size, max_bytes);
            if transmission == Transmission::TempFile && is_safe_kitty_temp_file(path) {
                let _ = std::fs::remove_file(path);
            }
            match res {
                Ok(data) => Ok(data),
                Err(e) => {
                    if action == Action::Query {
                        log::debug!("KittyGraphics: Query file probe failed {:?}: {}", path, e);
                    } else {
                        log::warn!("KittyGraphics: Failed to read image file {:?}: {}", path, e);
                    }
                    Err(EBADF_READ_FAILED.to_string())
                }
            }
        }
        Transmission::SharedMemory => {
            let Some(shm_path) = resolve_shm_path(raw_str) else {
                log::warn!("KittyGraphics: Rejected invalid SHM name {:?}", raw_str);
                return Err(EBADF_READ_FAILED.to_string());
            };
            let res = read_regular_file_slice(&shm_path, offset, size, max_bytes);
            // POSIX KGP spec: always unlink the SHM object after attempting to read it.
            if let Ok(meta) = std::fs::symlink_metadata(&shm_path)
                && meta.file_type().is_file()
            {
                let _ = std::fs::remove_file(&shm_path);
            }
            match res {
                Ok(data) => Ok(data),
                Err(e) => {
                    if action == Action::Query {
                        log::debug!(
                            "KittyGraphics: Query shm probe failed {:?}: {}",
                            shm_path,
                            e
                        );
                    } else {
                        log::warn!(
                            "KittyGraphics: Failed to read shm {:?}: {}",
                            shm_path,
                            e
                        );
                    }
                    Err(EBADF_READ_FAILED.to_string())
                }
            }
        }
    }
}

#[inline]
fn is_positive_u32(val: &[u8]) -> bool {
    std::str::from_utf8(val)
        .ok()
        .and_then(|s| s.parse::<u32>().ok())
        .is_some_and(|n| n > 0)
}

#[inline]
fn is_nonzero_i32(val: &[u8]) -> bool {
    std::str::from_utf8(val)
        .ok()
        .and_then(|s| s.parse::<i32>().ok())
        .is_some_and(|n| n != 0)
}

/// Returns `true` if `(key, val)` is a supported, non-default parameter for `target_action`
/// in a Kitty 0.50 feature query (`a=q,e=<target_action>,...`).
fn is_supported_nondefault_feature_key(target_action: u8, key: &[u8], val: &[u8]) -> bool {
    let is_transmit = matches!(target_action, b't' | b'T' | b'q');
    let is_display = matches!(target_action, b'T' | b'p');
    let is_delete = target_action == b'd';

    match key {
        // Transmission parameters (defaults: f=32, t=d, o=null, s/v/S/O/N=0)
        b"f" if is_transmit => matches!(val, b"8" | b"16" | b"24" | b"100"),
        b"t" if is_transmit => matches!(val, b"f" | b"t" | b"s"),
        b"o" if is_transmit => val == b"z",
        b"s" | b"v" | b"S" | b"O" if is_transmit => is_positive_u32(val),
        b"N" if is_transmit => val == b"1",

        // Display / layout parameters (defaults: p/x/y/w/h/X/Y/c/r/C/U/z=0)
        b"p" if is_display || is_delete => is_positive_u32(val),
        b"x" | b"y" if is_display || is_delete => is_positive_u32(val),
        b"w" | b"h" | b"X" | b"Y" | b"c" | b"r" if is_display => is_positive_u32(val),
        b"C" | b"U" if is_display => val == b"1",
        b"z" if is_display || is_delete => is_nonzero_i32(val),

        // Delete selector (default: d=a; animation frame deletes f/F are unsupported)
        b"d" if is_delete => matches!(
            val,
            b"A" | b"c"
                | b"C"
                | b"n"
                | b"N"
                | b"i"
                | b"I"
                | b"p"
                | b"P"
                | b"q"
                | b"Q"
                | b"r"
                | b"R"
                | b"x"
                | b"X"
                | b"y"
                | b"Y"
                | b"z"
                | b"Z"
        ),
        _ => false,
    }
}

/// Evaluates a Kitty 0.50 protocol feature query (`e=<action>`) without mutating
/// stored images or any in-flight multi-chunk upload.
pub(super) fn evaluate_feature_query(
    control: &[u8],
    action: Action,
    e_val: &[u8],
    image_id: Option<u32>,
    image_number: Option<u32>,
    quiet: u8,
) -> Option<String> {
    if image_id.is_some() && image_number.is_some() {
        return (quiet != 2).then(|| {
            format!(
                "\x1b_Gi={};EINVAL:cannot specify both i and I\x1b\\",
                image_id.unwrap()
            )
        });
    }

    if action != Action::Query {
        if quiet == 2 {
            return None;
        }
        if let Some(id) = image_id {
            return Some(format!(
                "\x1b_Gi={id};EINVAL:e key only allowed in query action\x1b\\"
            ));
        }
        return image_number.map(|num| {
            format!("\x1b_GI={num};EINVAL:e key only allowed in query action\x1b\\")
        });
    }

    let Some(id) = image_id else {
        if quiet != 2
            && let Some(num) = image_number
        {
            return Some(format!(
                "\x1b_GI={num};EINVAL:feature query requires i key\x1b\\"
            ));
        }
        return None;
    };

    if quiet == 1 || quiet == 2 {
        return None;
    }

    // Supported actions in Boxxy: t, T, p, d, q.
    // Unsupported actions (such as f, a, c for animations) omit `e=` from the reply.
    let Some(&target_action) = e_val
        .first()
        .filter(|&&b| e_val.len() == 1 && matches!(b, b't' | b'T' | b'p' | b'd' | b'q'))
    else {
        return Some(format!("\x1b_Gi={id};OK\x1b\\"));
    };

    let mut out = format!("\x1b_Gi={id},e={}", target_action as char);
    let mut seen_keys: Vec<&[u8]> = Vec::new();

    for param in control.split(|&b| b == b',') {
        if param.is_empty() {
            continue;
        }
        let mut kv = param.splitn(2, |&b| b == b'=');
        let key = kv.next().unwrap_or(&[]);
        let val = kv.next().unwrap_or(&[]);
        if matches!(key, b"a" | b"i" | b"I" | b"m" | b"q" | b"e") || seen_keys.contains(&key) {
            continue;
        }
        if is_supported_nondefault_feature_key(target_action, key, val)
            && let (Ok(k_str), Ok(v_str)) = (std::str::from_utf8(key), std::str::from_utf8(val))
        {
            seen_keys.push(key);
            out.push(',');
            out.push_str(k_str);
            out.push('=');
            out.push_str(v_str);
        }
    }

    out.push_str(";OK\x1b\\");
    Some(out)
}
