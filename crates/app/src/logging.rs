//! Process-wide logging initialization respecting `--debug-context` and `BOXXY_DEBUG_CONTEXT=1`.

#![forbid(unsafe_code)]

use std::sync::Once;

static LOG_INIT: Once = Once::new();

/// Initializes `env_logger` once per process, elevating `boxxy_claw` / `boxxy_app` to `debug`
/// when `--debug-context` or `BOXXY_DEBUG_CONTEXT=1` is active.
pub(crate) fn init(debug_context: bool) {
    LOG_INIT.call_once(|| {
        let mut builder = env_logger::Builder::from_env(
            env_logger::Env::default()
                .default_filter_or("warn,boxxy_app=info,boxxy_window=info,boxxy_spotlight=info"),
        );
        if debug_context || boxxy_sys_utils::env::debug_context() {
            builder.filter_module("boxxy_app", log::LevelFilter::Debug);
            builder.filter_module("boxxy_claw", log::LevelFilter::Debug);
            builder.filter_module("boxxy_window", log::LevelFilter::Debug);
        }
        let _ = builder.try_init();
    });
}
