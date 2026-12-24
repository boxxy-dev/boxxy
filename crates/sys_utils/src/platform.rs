//! Sandbox, installation channel, and self-update capability detection.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

static HAS_FLATPAK_INFO_FILE: OnceLock<bool> = OnceLock::new();
static CANONICAL_EXE_PATH: OnceLock<Option<PathBuf>> = OnceLock::new();

const SYSTEM_MANAGED_PREFIXES: &[&str] = &[
    "/nix/store",
    "/usr",
    "/opt",
    "/snap",
    "/bin",
    "/sbin",
    "/app",
];

/// Returns `true` if the application is running inside a Flatpak sandbox.
///
/// Deliberately checks `/.flatpak-info` and `FLATPAK_ID` directly rather than
/// `ashpd::is_sandboxed()`, which also returns `true` when `GTK_USE_PORTAL=1`
/// is set on native desktops or inside Snap packages (where `flatpak-spawn`
/// does not exist).
#[must_use]
pub fn is_flatpak() -> bool {
    let has_info = *HAS_FLATPAK_INFO_FILE.get_or_init(|| Path::new("/.flatpak-info").exists());
    has_info || std::env::var_os("FLATPAK_ID").is_some()
}

fn is_system_managed_exe_path(path: &Path) -> bool {
    SYSTEM_MANAGED_PREFIXES
        .iter()
        .any(|prefix| path.starts_with(prefix))
}

/// Returns `true` if `path` (or its canonical symlink target when resolvable) resides under
/// a system-managed prefix (`/nix/store`, `/usr`, `/opt`, `/snap`, `/bin`, `/sbin`, `/app`).
///
/// Checking `canonicalize` in addition to the raw path ensures NixOS `home-manager` symlinks
/// (such as `~/.local/bin/...` -> `/nix/store/...`) are recognized as system-managed.
#[must_use]
pub fn is_system_managed_path(path: &Path) -> bool {
    if is_system_managed_exe_path(path) {
        return true;
    }
    std::fs::canonicalize(path).is_ok_and(|canon| is_system_managed_exe_path(&canon))
}

/// Returns `true` if `path` is an absolute user-managed path outside system package prefixes
/// (and does not symlink into `/nix/store`, `/usr`, etc.).
#[must_use]
pub fn is_user_managed_path(path: &Path) -> bool {
    path.is_absolute() && !is_system_managed_path(path)
}

fn canonical_current_exe() -> Option<&'static Path> {
    CANONICAL_EXE_PATH
        .get_or_init(|| {
            std::env::current_exe()
                .ok()
                .map(|p| std::fs::canonicalize(&p).unwrap_or(p))
        })
        .as_deref()
}

/// Classifies the installation channel into one of the three telemetry-safe package buckets:
/// - `"flatpak"` — Flatpak sandboxed build
/// - `"distro"` — Nix, Arch AUR, Fedora/RPM, Debian/APT, Gentoo, or any system-packaged build
/// - `"native"` — Official standalone install (`~/.local/boxxy-terminal`) or local cargo build
#[must_use]
pub fn classify_package_type(
    flatpak: bool,
    self_update_compiled_in: bool,
    exe_path: Option<&Path>,
) -> &'static str {
    if flatpak {
        return "flatpak";
    }
    if !self_update_compiled_in {
        return "distro";
    }
    if exe_path.is_some_and(is_system_managed_exe_path) {
        return "distro";
    }
    "native"
}

/// Detects the active runtime installation channel (`"flatpak"`, `"distro"`, or `"native"`).
#[must_use]
pub fn detect_package_type() -> &'static str {
    let self_update_compiled_in = cfg!(all(
        feature = "self-update",
        not(feature = "disable-self-update")
    ));
    classify_package_type(
        is_flatpak(),
        self_update_compiled_in,
        canonical_current_exe(),
    )
}

const HOST_OS_RELEASE_PATHS: &[&str] = &[
    "/run/host/os-release",
    "/run/host/etc/os-release",
    "/run/host/usr/lib/os-release",
];

const OS_RELEASE_PATHS: &[&str] = &["/etc/os-release", "/usr/lib/os-release"];

/// Reads the distribution name (`"Fedora Linux"`, `"Arch Linux"`, …) from `os-release`.
///
/// In a Flatpak only the host's files count, since the sandbox's own file names the runtime.
/// Returns `None` if no file names a distribution. Reads files, so call it off the UI thread.
#[must_use]
pub fn detect_distro_name() -> Option<String> {
    distro_name_from(if is_flatpak() {
        HOST_OS_RELEASE_PATHS
    } else {
        OS_RELEASE_PATHS
    })
}

fn distro_name_from<P: AsRef<Path>>(paths: &[P]) -> Option<String> {
    paths.iter().find_map(|path| {
        let content = std::fs::read_to_string(path).ok()?;
        parse_os_release_name(&content)
    })
}

/// Returns `NAME`, or `ID` if there is no name.
fn parse_os_release_name(content: &str) -> Option<String> {
    let value_of = |key: &str| {
        content.lines().find_map(|line| {
            let raw = line.trim().strip_prefix(key)?.strip_prefix('=')?;
            let value = unquote_os_release_value(raw);
            (!value.is_empty()).then_some(value)
        })
    };
    value_of("NAME").or_else(|| value_of("ID"))
}

fn unquote_os_release_value(raw: &str) -> String {
    let trimmed = raw.trim();
    let unquoted = ['"', '\'']
        .into_iter()
        .find_map(|quote| trimmed.strip_prefix(quote)?.strip_suffix(quote))
        .unwrap_or(trimmed);
    unquoted
        .replace("\\\"", "\"")
        .replace("\\\\", "\\")
        .trim()
        .to_string()
}

#[must_use]
const fn can_self_update_for(
    self_update_compiled_in: bool,
    dev_instance: bool,
    package_type: &str,
) -> bool {
    self_update_compiled_in && !dev_instance && matches!(package_type.as_bytes(), b"native")
}

/// Returns `true` if the internal self-updater is allowed to run.
///
/// Disabled in Flatpak, in system-managed package paths (`/usr`, `/nix/store`, etc.),
/// in isolated dev instances, or when compiled with `disable-self-update`.
#[must_use]
pub fn can_self_update() -> bool {
    let self_update_compiled_in = cfg!(all(
        feature = "self-update",
        not(feature = "disable-self-update")
    ));
    if !self_update_compiled_in {
        return false;
    }
    can_self_update_for(
        self_update_compiled_in,
        crate::is_dev_instance(),
        detect_package_type(),
    )
}

/// Sets the name that system monitors show for this process. Linux keeps the first 15 bytes.
///
/// No-op on other platforms.
pub fn set_process_name(name: &str) {
    #[cfg(target_os = "linux")]
    if let Err(err) = std::fs::write("/proc/self/comm", name) {
        log::debug!("Could not name the process {name}: {err}");
    }
    #[cfg(not(target_os = "linux"))]
    let _ = name;
}

/// Lightweight Linux `/proc/<pid>/smaps_rollup` + thread/FD footprint snapshot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct ProcessFootprint {
    pub rss_kib: u64,
    pub pss_kib: u64,
    pub anonymous_kib: u64,
    pub private_dirty_kib: u64,
    pub thread_count: usize,
    pub open_fds: usize,
}

impl ProcessFootprint {
    #[must_use]
    #[allow(clippy::cast_precision_loss)]
    pub fn format_human(&self) -> String {
        let to_mib = |kib: u64| kib as f64 / 1024.0;
        format!(
            "RSS {:.1} MiB, PSS {:.1} MiB, Anon {:.1} MiB, PrivDirty {:.1} MiB, {} threads, {} FDs",
            to_mib(self.rss_kib),
            to_mib(self.pss_kib),
            to_mib(self.anonymous_kib),
            to_mib(self.private_dirty_kib),
            self.thread_count,
            self.open_fds
        )
    }
}

#[must_use]
pub(crate) fn parse_smaps_rollup_kib(content: &str) -> Option<(u64, u64, u64, u64)> {
    let mut rss = None;
    let mut pss = None;
    let mut anon = 0u64;
    let mut priv_dirty = 0u64;

    for line in content.lines() {
        let Some((key, rest)) = line.split_once(':') else {
            continue;
        };
        let val = rest
            .split_whitespace()
            .next()
            .and_then(|v| v.parse::<u64>().ok());
        let Some(kib) = val else {
            continue;
        };
        match key.trim() {
            "Rss" => rss = Some(kib),
            "Pss" => pss = Some(kib),
            "Anonymous" => anon = kib,
            "Private_Dirty" => priv_dirty = kib,
            _ => {}
        }
    }
    Some((rss?, pss.unwrap_or(0), anon, priv_dirty))
}

/// Reads memory, thread, and open file-descriptor counts for `pid` from `/proc/<pid>`.
///
/// Returns `None` on non-Linux platforms or if `/proc/<pid>` is unreadable.
#[must_use]
pub fn read_process_footprint(pid: u32) -> Option<ProcessFootprint> {
    #[cfg(target_os = "linux")]
    {
        let proc_root = PathBuf::from(format!("/proc/{pid}"));
        let rollup_raw = std::fs::read_to_string(proc_root.join("smaps_rollup")).ok()?;
        let (rss_kib, pss_kib, anonymous_kib, private_dirty_kib) =
            parse_smaps_rollup_kib(&rollup_raw)?;
        let thread_count =
            std::fs::read_dir(proc_root.join("task")).map_or(0, std::iter::Iterator::count);
        let open_fds =
            std::fs::read_dir(proc_root.join("fd")).map_or(0, std::iter::Iterator::count);
        Some(ProcessFootprint {
            rss_kib,
            pss_kib,
            anonymous_kib,
            private_dirty_kib,
            thread_count,
            open_fds,
        })
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = pid;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::EnvStateGuard;
    use crate::{CliDevOverrides, configure_dev_options};
    use serial_test::serial;

    #[test]
    fn test_classify_package_type() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let standalone_bin = tmp.path().join("boxxy-terminal/bin/boxxy-terminal");

        assert_eq!(
            classify_package_type(true, true, Some(&standalone_bin)),
            "flatpak"
        );
        assert_eq!(
            classify_package_type(false, false, Some(&standalone_bin)),
            "distro"
        );
        assert_eq!(
            classify_package_type(
                false,
                true,
                Some(Path::new(
                    "/nix/store/00000000000000000000000000000000-boxxy/bin/boxxy-terminal"
                ))
            ),
            "distro"
        );
        assert_eq!(
            classify_package_type(false, true, Some(Path::new("/usr/bin/boxxy-terminal"))),
            "distro"
        );
        assert_eq!(
            classify_package_type(false, true, Some(Path::new("/app/bin/boxxy-terminal"))),
            "distro"
        );
        // Component-aware matching must not misclassify sibling directory names like `/usr_local_custom`.
        assert_eq!(
            classify_package_type(
                false,
                true,
                Some(Path::new("/usr_custom/boxxy-terminal/bin/boxxy-terminal"))
            ),
            "native"
        );
        assert_eq!(
            classify_package_type(false, true, Some(&standalone_bin)),
            "native"
        );
    }

    #[test]
    fn os_release_name_is_parsed_with_id_as_fallback() {
        let sample = "\
# Synthetic OS release fixture
PRETTY_NAME=\"Synthetic Linux 42 (Workstation)\"
ID=synthetic
NAME=\"Synthetic Linux\"
";
        assert_eq!(
            parse_os_release_name(sample).as_deref(),
            Some("Synthetic Linux")
        );
        assert_eq!(
            parse_os_release_name("NAME='Minimal Distro'\nID=minimal\n").as_deref(),
            Some("Minimal Distro")
        );
        assert_eq!(
            parse_os_release_name("PRETTY_NAME=\"Unnamed\"\nNAME=\"\"\nID=arch\n").as_deref(),
            Some("arch")
        );
        assert_eq!(parse_os_release_name("# comment only\n\n"), None);
    }

    #[test]
    fn distro_name_comes_from_the_first_file_that_has_one() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let missing = tmp.path().join("missing");
        let nameless = tmp.path().join("nameless");
        let named = tmp.path().join("named");
        std::fs::write(&nameless, "VERSION_ID=1\n").unwrap();
        std::fs::write(&named, "NAME=\"Synthetic Linux\"\n").unwrap();

        assert_eq!(
            distro_name_from(&[&missing, &nameless, &named]).as_deref(),
            Some("Synthetic Linux")
        );
        assert_eq!(distro_name_from(&[&missing, &nameless]), None);
    }

    #[test]
    fn test_can_self_update_for_matrix() {
        assert!(can_self_update_for(true, false, "native"));
        assert!(!can_self_update_for(false, false, "native"));
        assert!(!can_self_update_for(true, true, "native"));
        assert!(!can_self_update_for(true, false, "flatpak"));
        assert!(!can_self_update_for(true, false, "distro"));
    }

    #[test]
    #[serial(config_dir)]
    fn test_gtk_use_portal_does_not_trigger_flatpak_detection() {
        let mut guard = EnvStateGuard::new(None);
        guard.remove_extra_var("FLATPAK_ID");
        guard.set_extra_var("GTK_USE_PORTAL", "1");

        if !Path::new("/.flatpak-info").exists() {
            assert!(
                !is_flatpak(),
                "GTK_USE_PORTAL=1 on a native host must never report is_flatpak() == true"
            );
        }

        guard.set_extra_var("FLATPAK_ID", "dev.boxxy.BoxxyTerminal");
        assert!(is_flatpak());
    }

    #[test]
    #[serial(config_dir)]
    fn test_can_self_update_logic() {
        let _guard = EnvStateGuard::new(None);
        let pkg_type = detect_package_type();
        let can_update = can_self_update();

        if cfg!(feature = "disable-self-update") || pkg_type != "native" {
            assert!(
                !can_update,
                "Self-update must be disabled for non-native or disable-self-update builds"
            );
        } else {
            assert!(
                can_update,
                "Self-update should be enabled for standalone native builds"
            );
        }

        // Dev instances must always disable self-update
        configure_dev_options(CliDevOverrides {
            dev: true,
            ..Default::default()
        });
        assert!(
            !can_self_update(),
            "Self-update must be disabled in dev mode"
        );
    }

    #[test]
    fn test_system_and_user_managed_path_classification() {
        let tmp = tempfile::tempdir().expect("tempdir");
        let user_bin = tmp.path().join(".local/bin/gnome-mcp-server");
        std::fs::create_dir_all(user_bin.parent().unwrap()).unwrap();
        std::fs::write(&user_bin, b"#!/bin/sh\n").unwrap();

        assert!(is_user_managed_path(&user_bin));
        assert!(!is_system_managed_path(&user_bin));

        assert!(is_system_managed_path(Path::new(
            "/usr/bin/gnome-mcp-server"
        )));
        assert!(!is_user_managed_path(Path::new(
            "/usr/bin/gnome-mcp-server"
        )));
        assert!(is_system_managed_path(Path::new(
            "/nix/store/00000000000000000000000000000000-ext/share/gnome-shell/extensions/boxxy@boxxy.dev"
        )));
        assert!(!is_user_managed_path(Path::new("relative/bin/tool")));

        #[cfg(unix)]
        if Path::new("/bin/sh").exists() {
            // Symlink inside a user directory pointing into `/bin/sh` (simulating NixOS home-manager)
            let symlink_path = tmp.path().join(".local/bin/managed-link");
            std::os::unix::fs::symlink("/bin/sh", &symlink_path).unwrap();
            assert!(
                is_system_managed_path(&symlink_path),
                "Symlink into system prefix must be recognized as system-managed"
            );
            assert!(!is_user_managed_path(&symlink_path));
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn process_name_is_set_in_full() {
        set_process_name("boxxy-spotlight");
        let name = std::fs::read_to_string("/proc/self/comm").unwrap();
        assert_eq!(name.trim_end(), "boxxy-spotlight");
    }

    #[test]
    fn smaps_rollup_parser_extracts_rss_pss_anon_and_private_dirty() {
        let sample = "\
55a000000000-7ffd00000000 ---p 00000000 00:00 0                          [rollup]
Rss:              184320 kB
Pss:              152400 kB
Anonymous:         61440 kB
Private_Clean:      4096 kB
Private_Dirty:     65536 kB
";
        assert_eq!(
            parse_smaps_rollup_kib(sample),
            Some((184_320, 152_400, 61_440, 65_536))
        );
    }
}
