//! Fast Frame-1 startup hydration, deferred `App::on_ready` background initialization,
//! and Rune 3-tier rest/memory discipline (`TrimUnused` 30s, `GiveBackUnused` 10s idle +
//! `malloc_trim(0)`, `GiveBackAll` hidden windows).

#![forbid(unsafe_code)]

use boxxy_settings::{InterfaceStyle, Settings};
use boxxy_sys_utils::env::PROVIDER_ENV_KEY_MAP;
use boxxy_telemetry::{LaunchInfo, LaunchTheme};
use boxxy_themes::ThemeStyle;
use boxxy_themes::app_theme::{AppThemeDefinition, resolve_effective_app_theme};
use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// 3-tier rest/memory discipline intervals aligned with Rune's rest lifecycle.
pub(crate) const TIER2_GIVE_BACK_UNUSED_DELAY: Duration = Duration::from_secs(10);

static ON_READY_HYDRATED: AtomicBool = AtomicBool::new(false);

/// Whether the desktop was dark when the first view was built. Only a view can ask for it.
static SYSTEM_DARK_AT_START: OnceLock<bool> = OnceLock::new();

pub(crate) fn note_system_dark(system_dark: bool) {
    let _ = SYSTEM_DARK_AT_START.set(system_dark);
}

/// Synchronously hydrates local environment API keys (`ENV_API_KEYS`) BEFORE Frame 1
/// so initial model readiness checks never flash false broken-model warnings.
pub(crate) fn hydrate_env_api_keys_sync() -> usize {
    let mut keys = HashMap::new();
    for (provider, env_var) in PROVIDER_ENV_KEY_MAP {
        if let Ok(val) = std::env::var(env_var) {
            let trimmed = val.trim();
            if !trimmed.is_empty() {
                keys.insert((*provider).to_string(), trimmed.to_string());
            }
        }
    }
    let count = keys.len();
    Settings::set_env_api_keys(keys);
    count
}

/// Deferred post-Frame-1 hydration invoked inside `App::on_ready`:
/// - Switches SQLite to the compact UI pool profile (`<= 4 MiB` cache)
/// - Starts unified `AssetUpdateService` background poller (`25s` startup / `6h` cooldown / `12h` interval)
/// - Starts `boxxy-broadcast` Boxxy News background poller
/// - Writes the bundled skills, `BLACKLIST.md` and the Nautilus extension where they are missing
/// - Records `app.launch` telemetry event when opted in
/// - Schedules Tier-2 idle `malloc_trim(0)` arena trim
pub(crate) fn spawn_on_ready_hydration() {
    if ON_READY_HYDRATED.swap(true, Ordering::AcqRel) {
        return;
    }

    boxxy_db::set_ui_pool_profile();
    let _ = boxxy_window::init_global_asset_updates();
    boxxy_broadcast::start_background_poller();
    boxxy_telemetry::init();

    boxxy_sys_utils::runtime().spawn_blocking(Settings::ensure_claw_skills);

    let settings = Settings::load();
    let pkg_type = boxxy_sys_utils::detect_package_type();
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();

    boxxy_sys_utils::runtime().spawn(async move {
        let ((), distro, shell, theme) = tokio::join!(
            boxxy_telemetry::init_db(),
            tokio::task::spawn_blocking(boxxy_sys_utils::detect_distro_name),
            preferred_shell(),
            tokio::task::spawn_blocking(move || theme_on_screen(&settings)),
        );
        let distro = distro.ok().flatten().unwrap_or_default();
        boxxy_telemetry::track_launch(LaunchInfo {
            os: &distro,
            arch: std::env::consts::ARCH,
            pkg_type,
            version: env!("CARGO_PKG_VERSION"),
            shell: &shell,
            desktop: &desktop,
            theme: theme.ok().flatten(),
        })
        .await;
    });

    boxxy_sys_utils::memory::schedule_idle_memory_trim(TIER2_GIVE_BACK_UNUSED_DELAY);
}

/// Looks at the themes folder. `None` while following a desktop that has not been asked yet.
fn theme_on_screen(settings: &Settings) -> Option<LaunchTheme> {
    let follow = settings.follow_system_scheme;
    let system_dark = match SYSTEM_DARK_AT_START.get() {
        Some(dark) => *dark,
        None if follow => return None,
        None => false,
    };
    let theme = resolve_effective_app_theme(&settings.app_theme_id, follow, system_dark);
    let from_store = !theme.is_builtin && boxxy_store::is_store_theme(&theme.id);
    Some(launch_theme(&theme, settings.interface_style, from_store))
}

pub(crate) fn launch_theme(
    theme: &AppThemeDefinition,
    interface_style: InterfaceStyle,
    from_store: bool,
) -> LaunchTheme {
    let style = interface_style
        .style_name()
        .and_then(ThemeStyle::from_name)
        .unwrap_or(theme.style);
    LaunchTheme {
        style: style.name(),
        source: match (theme.is_builtin, from_store) {
            (true, _) => "boxxy",
            (false, true) => "store",
            (false, false) => "custom",
        },
        mode: if theme.is_dark { "dark" } else { "light" },
    }
}

/// The user's login shell as the agent sees it on the host. `$SHELL` only stands in for it outside
/// a Flatpak, where it names the sandbox's shell.
async fn preferred_shell() -> String {
    let from_agent = match boxxy_terminal::try_get_agent().await {
        Ok(agent) => agent.get_preferred_shell().await.ok(),
        Err(_) => None,
    };
    let from_env = || {
        (!boxxy_sys_utils::is_flatpak())
            .then(|| std::env::var("SHELL").ok())
            .flatten()
    };
    from_agent
        .filter(|shell| !shell.trim().is_empty())
        .or_else(from_env)
        .unwrap_or_default()
}

/// Takes over the launches of later Boxxy processes.
pub(crate) fn take_launches(replace: bool) {
    boxxy_sys_utils::runtime().spawn(async move {
        if let Err(err) = crate::single_instance::serve(replace).await {
            log::warn!("Later launches will open another Boxxy: {err}");
        }
    });
}

/// Tier-3 memory release invoked when all windows are hidden or minimized:
/// clears cached Rune theme kits and trims glibc arenas immediately.
pub(crate) fn give_back_all_hidden_caches() {
    boxxy_themes::clear_kit_cache();
    let _ = boxxy_sys_utils::memory::release_free_memory();
}
