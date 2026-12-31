#![allow(clippy::redundant_pub_crate)]

//! Minimal, leaf-level utility crate for system environment detection,
//! isolated dev/ephemeral configuration routing, and global async runtime management.
//!
//! Contains no AI, GTK, or workspace-internal dependencies. Provides the *mechanism*
//! for system checks and ambient data fetching; all *policy* (such as privacy toggles)
//! lives in callers.

mod account;
mod config_dir;
pub mod dev_mode;
pub mod env;
mod http_body;
pub mod memory;
mod platform;
mod project;
mod remote;
mod runtime;
mod tool_output;

#[cfg(test)]
pub(crate) mod test_support;

pub use account::account_name;
pub use config_dir::{get_config_dir, get_stable_config_dir};
pub use dev_mode::{
    CliDevOverrides, DEVEL_AGENT_BUS_NAME, DEVEL_APP_ID, STABLE_AGENT_BUS_NAME, STABLE_APP_ID,
    agent_bus_name, app_id, configure_dev_options, dev_header_tag, instance_id, is_dev_instance,
    is_ephemeral_mode, prepare_dev_environment, sanitize_instance_slug, seed_config_tree_from,
    should_sync_settings, spotlight_app_id,
};
pub use http_body::{ReadBodyError, read_body};
pub use memory::{
    DEFAULT_IDLE_TRIM_DELAY, release_free_memory, schedule_idle_memory_trim, tune_allocator,
};
pub use platform::{
    ProcessFootprint, can_self_update, classify_package_type, detect_distro_name,
    detect_package_type, is_flatpak, is_system_managed_path, is_user_managed_path,
    read_process_footprint, set_process_name,
};
pub use project::find_project_root;
pub use remote::{
    LocationContext, fetch_exchange_rates, fetch_location_context, get_exchange_rate,
    get_location_context,
};
pub use runtime::{current_worker_index, runtime, runtime_builder, set_max_runtime_workers};
pub use tool_output::{
    MAX_TOOL_OUTPUT_FILE_BYTES, create_tool_output_file, is_tool_output, tool_output_dir,
};
