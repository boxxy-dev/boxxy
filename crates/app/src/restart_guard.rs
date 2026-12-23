//! After an update, the old Boxxy starts the new one with `--gapplication-replace` and exits. The
//! new one waits for that here.

#![forbid(unsafe_code)]

use std::time::{Duration, Instant};

/// How long the old process may take to exit.
pub(crate) const MAX_REPLACE_WAIT: Duration = Duration::from_secs(5);

/// The process name of every Boxxy app, GTK or Rune.
const APP_PROCESS: &str = "boxxy-terminal";

/// When `replace` is `true`, waits while `is_busy()` reports that the previous instance still
/// runs, but no longer than `max_wait`. Returns `false` if it was still busy then.
pub(crate) fn wait_for_restarting_parent_with(
    replace: bool,
    max_wait: Duration,
    mut is_busy: impl FnMut() -> bool,
) -> bool {
    if !replace {
        return true;
    }
    let deadline = Instant::now() + max_wait;
    while is_busy() {
        if Instant::now() >= deadline {
            return false;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    true
}

/// Waits for the Boxxy that started this process with `--gapplication-replace` to exit. Any other
/// parent, such as a shell, stays.
pub(crate) fn wait_for_restarting_parent(replace: bool) {
    let parent = std::os::unix::process::parent_id();
    let is_boxxy = || {
        std::fs::read_to_string(format!("/proc/{parent}/comm"))
            .is_ok_and(|name| name.trim() == APP_PROCESS)
    };
    if !replace || !is_boxxy() {
        return;
    }
    log::info!("Waiting for the old Boxxy (process {parent}) to exit");
    let is_busy = || std::os::unix::process::parent_id() == parent && is_running(parent);
    if !wait_for_restarting_parent_with(replace, MAX_REPLACE_WAIT, is_busy) {
        log::warn!("The old Boxxy (process {parent}) still runs");
    }
}

fn is_running(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .and_then(|stat| process_state(&stat))
        .is_some_and(|state| !matches!(state, 'Z' | 'X' | 'x'))
}

/// The state in a line of `/proc/<pid>/stat`. It follows the name in parentheses, which may have
/// parentheses of its own.
pub(crate) fn process_state(stat: &str) -> Option<char> {
    stat.rsplit_once(')')?.1.trim_start().chars().next()
}
