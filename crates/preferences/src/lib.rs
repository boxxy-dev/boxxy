pub mod about;
pub mod advanced;
pub mod apis;
pub mod appearance;
pub mod characters;
pub mod claw_ui;
pub mod config;
pub mod integrations;
pub mod mcp;
pub mod previews;
pub mod shaders_page;
pub mod shortcuts;
pub mod skills;
pub mod themes_page;
pub mod toolbox;
mod ui_utils;
pub mod user_profile;

pub mod component;
pub use boxxy_ai_core::{
    is_chatgpt_oauth_signed_in, is_copilot_oauth_signed_in, refresh_chatgpt_account_models,
    refresh_copilot_account_models,
};
pub use component::{PREFERENCE_CATEGORIES, PreferencesComponent};
pub use config::{
    AppState, AppThemeMode, CursorShape, ImagePreviewTrigger, PaneMoveHandleMode, PerShaderConfig,
    SETTINGS_EVENT_BUS, Settings, ShaderAnimationMode, ShaderExecutionMode,
    take_first_boot_pending,
};
pub use integrations::{
    GNOME_COMPANION_PROVIDER_ID, GNOME_MCP_PROVIDER_ID, GnomeCompanionProvider, GnomeMcpProvider,
};
