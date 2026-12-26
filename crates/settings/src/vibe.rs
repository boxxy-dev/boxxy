use std::path::{Path, PathBuf};

/// Expands leading `~` and lexically resolves `.` and `..` components without disk I/O.
#[must_use]
pub fn normalize_vibe_dir_path(raw: &str) -> Option<PathBuf> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    let expanded = if trimmed == "~" || trimmed == "~/" {
        std::env::var_os("HOME").map(PathBuf::from)?
    } else if let Some(rest) = trimmed.strip_prefix("~/") {
        let home = std::env::var_os("HOME").map(PathBuf::from)?;
        home.join(rest)
    } else {
        PathBuf::from(trimmed)
    };

    if !expanded.is_absolute() {
        return None;
    }

    let mut clean = PathBuf::new();
    for comp in expanded.components() {
        match comp {
            std::path::Component::RootDir => clean.push(comp.as_os_str()),
            std::path::Component::Normal(c) => clean.push(c),
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                clean.pop();
                if clean.as_os_str().is_empty() {
                    clean = PathBuf::from("/");
                }
            }
            std::path::Component::Prefix(p) => clean.push(p.as_os_str()),
        }
    }
    Some(clean)
}

/// Whether `path` is the home folder itself.
#[must_use]
pub fn is_home_dir(path: &str) -> bool {
    normalize_vibe_dir_path(path).is_some_and(|path| normalize_vibe_dir_path("~") == Some(path))
}

pub(crate) struct VibeValidationContext {
    home: Option<PathBuf>,
    config_dir: PathBuf,
}

impl VibeValidationContext {
    pub(crate) fn current() -> Self {
        Self {
            home: std::env::var_os("HOME")
                .map(PathBuf::from)
                .and_then(|h| normalize_vibe_dir_path(&h.to_string_lossy())),
            config_dir: boxxy_sys_utils::get_config_dir(),
        }
    }
}

const FORBIDDEN_SYSTEM_PREFIXES: &[&str] = &[
    "/etc", "/usr", "/var", "/bin", "/sbin", "/lib", "/lib64", "/boot", "/proc", "/sys", "/dev",
    "/run", "/root",
];

const SENSITIVE_HOME_RELPATHS: &[&str] = &[
    ".ssh",
    ".gnupg",
    ".aws",
    ".kube",
    ".pki",
    ".local/share/keyrings",
];

pub(crate) fn validate_normalized_vibe_dir(
    norm: &Path,
    ctx: &VibeValidationContext,
) -> Result<(), &'static str> {
    if norm == Path::new("/") {
        return Err("Cannot trust the filesystem root (/).");
    }

    for sys in FORBIDDEN_SYSTEM_PREFIXES {
        if norm == Path::new(sys) || norm.starts_with(sys) {
            return Err("System directories cannot be trusted for Vibe Mode.");
        }
    }

    if let Some(ref home) = ctx.home {
        // Block bare $HOME as well as any ancestor of $HOME (such as /home).
        if home.starts_with(norm) {
            return Err(
                "Cannot trust your entire Home folder (~). Choose a subfolder like ~/Projects or ~/test.",
            );
        }
        for rel in SENSITIVE_HOME_RELPATHS {
            if norm.starts_with(home.join(rel)) {
                return Err(
                    "Sensitive credential folders (~/.ssh, ~/.gnupg, ~/.aws, ~/.kube, keyrings) cannot be trusted.",
                );
            }
        }
    }

    if norm.starts_with(&ctx.config_dir) || ctx.config_dir.starts_with(norm) {
        return Err("Boxxy's own configuration directory cannot be trusted for Vibe Mode.");
    }

    Ok(())
}

/// Validates whether a directory path can be added as a Trusted Vibe Location.
///
/// Rejects `/`, top-level system roots, bare `$HOME` (and its ancestors like `/home`),
/// sensitive credential directories, and Boxxy's config dir.
///
/// # Errors
/// Returns a static user-facing validation message when `raw` is not an allowed Vibe folder.
pub fn validate_vibe_trusted_dir(raw: &str) -> Result<String, &'static str> {
    let Some(norm) = normalize_vibe_dir_path(raw) else {
        return Err("Enter an absolute path or a ~/subfolder (e.g. ~/Projects).");
    };
    let ctx = VibeValidationContext::current();
    validate_normalized_vibe_dir(&norm, &ctx)?;
    Ok(norm.to_string_lossy().into_owned())
}
