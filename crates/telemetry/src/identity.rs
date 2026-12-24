use arc_swap::{ArcSwap, ArcSwapOption};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, LazyLock};
use uuid::Uuid;

static SESSION_ID: LazyLock<ArcSwap<String>> =
    LazyLock::new(|| ArcSwap::from_pointee(Uuid::new_v4().to_string()));

static TELEMETRY_ENABLED: AtomicBool = AtomicBool::new(true);
/// `cargo test` and `cargo run` set this variable. Tests use a new `install_id` each time, so they
/// would count as new users.
static RUN_BY_CARGO: LazyLock<bool> =
    LazyLock::new(|| std::env::var_os("CARGO_MANIFEST_DIR").is_some());

static INSTALL_ID: LazyLock<ArcSwapOption<String>> = LazyLock::new(ArcSwapOption::empty);

/// Configures telemetry opt-in state and `install_id` from user preferences without coupling
/// `boxxy-telemetry` directly to `boxxy-settings`.
pub fn configure_identity(enable_telemetry: bool, install_id: Option<&str>) {
    TELEMETRY_ENABLED.store(enable_telemetry, Ordering::Relaxed);
    let canonical = install_id.and_then(parse_canonical_uuid).map(Arc::new);
    INSTALL_ID.store(canonical);
}

#[cfg(test)]
pub(crate) static TEST_TELEMETRY_OVERRIDE: std::sync::atomic::AtomicU8 =
    std::sync::atomic::AtomicU8::new(0);

#[cfg(test)]
const SYNTHETIC_TEST_INSTALL_ID: &str = "00000000-0000-4000-8000-000000000001";

/// Fast lock-free check of whether telemetry is currently enabled in user preferences.
#[inline]
#[must_use]
pub(crate) fn is_telemetry_enabled() -> bool {
    #[cfg(test)]
    {
        match TEST_TELEMETRY_OVERRIDE.load(Ordering::Relaxed) {
            1 => return true,
            2 => return false,
            _ => {}
        }
    }
    if (*RUN_BY_CARGO || boxxy_sys_utils::is_dev_instance())
        && boxxy_sys_utils::env::telemetry_endpoint().is_none()
    {
        return false;
    }
    TELEMETRY_ENABLED.load(Ordering::Relaxed)
}

/// Validates and canonicalizes a UUID string (lowercase hyphenated).
#[inline]
#[must_use]
pub(crate) fn parse_canonical_uuid(raw: &str) -> Option<String> {
    Uuid::parse_str(raw.trim()).ok().map(|u| u.to_string())
}

/// Reads the current `install_id` lock-free and validates that it is a well-formed UUID so
/// malformed or missing IDs are never written into `telemetry_journal`.
#[must_use]
pub(crate) fn valid_install_id() -> Option<String> {
    if let Some(id) = INSTALL_ID.load_full() {
        return Some((*id).clone());
    }

    #[cfg(test)]
    if TEST_TELEMETRY_OVERRIDE.load(Ordering::Relaxed) == 1 {
        return Some(SYNTHETIC_TEST_INSTALL_ID.to_string());
    }

    None
}

/// Returns the active telemetry `session_id` (always a valid canonical `UUIDv4`).
#[must_use]
pub fn session_id() -> String {
    (**SESSION_ID.load()).clone()
}

/// Synchronizes the active telemetry `session_id` with `boxxy-agent`.
/// Non-UUID inputs are ignored so `SESSION_ID` can never be corrupted.
pub fn set_session_id(id: &str) {
    if let Some(canonical) = parse_canonical_uuid(id) {
        SESSION_ID.store(Arc::new(canonical));
    }
}

/// Rotates to a fresh `session_id` (called by `boxxy-agent` when a fresh UI session attaches)
/// and returns the new `UUIDv4` string.
#[must_use]
pub fn rotate_session_id() -> String {
    let fresh = Uuid::new_v4().to_string();
    SESSION_ID.store(Arc::new(fresh.clone()));
    fresh
}
