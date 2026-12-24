//! Fast Frame-1 startup hydration, deferred `App::on_ready` background initialization,
//! and Rune 3-tier rest/memory discipline (`TrimUnused` 30s, `GiveBackUnused` 10s idle +
//! `malloc_trim(0)`, `GiveBackAll` hidden windows).

#![forbid(unsafe_code)]

use boxxy_settings::Settings;
use boxxy_sys_utils::env::PROVIDER_ENV_KEY_MAP;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// 3-tier rest/memory discipline intervals aligned with Rune's rest lifecycle.
pub(crate) const TIER2_GIVE_BACK_UNUSED_DELAY: Duration = Duration::from_secs(10);

static ON_READY_HYDRATED: AtomicBool = AtomicBool::new(false);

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
    let theme_label = boxxy_telemetry::resolve_theme_telemetry(&settings.app_theme_id);
    let pkg_type = boxxy_sys_utils::detect_package_type();
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();

    boxxy_sys_utils::runtime().spawn(async move {
        let ((), distro, shell) = tokio::join!(
            boxxy_telemetry::init_db(),
            tokio::task::spawn_blocking(boxxy_sys_utils::detect_distro_name),
            preferred_shell(),
        );
        let distro = distro.ok().flatten().unwrap_or_default();
        boxxy_telemetry::track_launch(
            &distro,
            std::env::consts::ARCH,
            pkg_type,
            env!("CARGO_PKG_VERSION"),
            &shell,
            &desktop,
            theme_label,
        )
        .await;
    });

    boxxy_sys_utils::memory::schedule_idle_memory_trim(TIER2_GIVE_BACK_UNUSED_DELAY);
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
