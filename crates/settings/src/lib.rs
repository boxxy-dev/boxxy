mod app_state;
mod model_state;
mod seed;
mod settings;
mod store;
#[cfg(test)]
mod tests;
mod types;
mod vibe;
mod web_search;

pub use app_state::AppState;
pub use seed::{
    BOXXY_CHARACTER_CREATOR_SKILL, BOXXY_CHARACTER_CREATOR_SLUG, BOXXY_SELF_DEV_SKILL,
    BOXXY_SELF_DEV_SLUG, BOXXY_SHADER_CREATOR_SKILL, BOXXY_SHADER_CREATOR_SLUG,
    BOXXY_THEME_CREATOR_SKILL, BOXXY_THEME_CREATOR_SLUG, NAUTILUS_EXTENSION_SCRIPT,
    ensure_blacklist_file,
};
pub use settings::{BUNDLED_SHADER_IDS, DEFAULT_FILE_REGEX, Settings};
pub use store::{SETTINGS_EVENT_BUS, take_first_boot_pending};
pub use tokio::sync::broadcast::error::RecvError as BroadcastRecvError;
pub use types::{
    ColorScheme, Currency, CursorShape, ImagePreviewTrigger, InterfaceStyle, ModelConfigState,
    PaneMoveHandleMode, PerShaderConfig, ProjectPermissions, UserProfile,
};
pub use vibe::{is_home_dir, normalize_vibe_dir_path, validate_vibe_trusted_dir};
pub use web_search::WebSearchEngine;
