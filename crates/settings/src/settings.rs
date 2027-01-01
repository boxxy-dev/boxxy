use crate::seed::{
    BOXXY_CHARACTER_CREATOR_SLUG, BOXXY_SELF_DEV_SLUG, BOXXY_SHADER_CREATOR_SLUG,
    BOXXY_THEME_CREATOR_SLUG,
};
use crate::types::{
    ColorScheme, Currency, CursorShape, ImagePreviewTrigger, InterfaceStyle, PaneMoveHandleMode,
    PerShaderConfig, ProjectPermissions, UserProfile,
};
use crate::vibe::{
    VibeValidationContext, normalize_vibe_dir_path, validate_normalized_vibe_dir,
    validate_vibe_trusted_dir,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

pub const DEFAULT_FILE_REGEX: &str =
    r#"https?://[^\s"'<>]+|/[\w.@:/-]+|~[\w.@:/-]+|\.{1,2}/[\w.@:/-]+"#;

const DEFAULT_FILE_REGEX_LEGACY_COMPAT: &str =
    r#"(?:https?://[^\s"'<>]+|/[\w.@:/-]+|~[\w.@:/-]+|\.{1,2}/[\w.@:/-]+)"#;

const BUNDLED_SHADER_PREFIX: &str = "bundled:";

/// Ids of the built-in shaders. The settings must not depend on the shader crate, so a test in
/// `boxxy-preferences` compares this list with its `BUNDLED_SHADERS`.
pub const BUNDLED_SHADER_IDS: &[&str] = &[
    "bundled:bg_boxxy_aurora",
    "bundled:bg_starfield",
    "bundled:crt_classic",
    "bundled:command_glitch",
    "bundled:cursor_blaze",
    "bundled:cursor_sparks",
];

/// Whether `id` can still be used: files always can, built-in shaders while they are included.
fn is_available_shader(id: &str) -> bool {
    !id.trim().is_empty()
        && (!id.starts_with(BUNDLED_SHADER_PREFIX) || BUNDLED_SHADER_IDS.contains(&id))
}

const fn default_smart_tab_naming() -> bool {
    true
}

const fn default_max_roundtable_turns() -> u32 {
    20
}

const fn default_overlay_font_scale() -> u32 {
    100
}

const fn default_enable_broadcasts() -> bool {
    true
}

const fn default_enable_asset_update_checks() -> bool {
    true
}

const fn default_pause_shaders_on_battery() -> bool {
    true
}

fn default_app_theme_id() -> String {
    "boxxy-dark".to_string()
}

fn default_disabled_skills() -> Vec<String> {
    vec![
        BOXXY_THEME_CREATOR_SLUG.to_string(),
        BOXXY_SHADER_CREATOR_SLUG.to_string(),
        BOXXY_CHARACTER_CREATOR_SLUG.to_string(),
        BOXXY_SELF_DEV_SLUG.to_string(),
    ]
}

// --- User Configurable Settings ---
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Serialize, Deserialize, Clone, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub font_name: String,
    pub font_size: u16,
    /// Terminal ANSI palette name (from the 889 compiled palettes).
    pub theme: String,
    pub color_scheme: ColorScheme,
    /// Active Boxxy app theme ID (`"boxxy-dark"`, `"boxxy-light"`, or community slug).
    #[serde(default = "default_app_theme_id")]
    pub app_theme_id: String,
    /// When `true`, automatically switches between `boxxy-dark` and `boxxy-light`
    /// based on OS dark/light preference (`cx.system_dark()`).
    #[serde(default)]
    pub follow_system_scheme: bool,
    #[serde(default)]
    pub custom_accent_color: Option<String>,
    #[serde(default)]
    pub interface_style: InterfaceStyle,
    pub opacity: f64,
    pub frosted_glass: bool,
    pub background_image_path: Option<String>,
    pub padding: i32,
    pub ai_chat_width: i32,
    pub preserve_working_dir: bool,
    pub use_custom_command: bool,
    pub custom_command: String,
    pub cell_height_scale: f64,
    pub cell_width_scale: f64,
    pub user_profile: UserProfile,
    pub cursor_shape: CursorShape,
    pub cursor_color_override: bool,
    pub cursor_color: String,
    pub cursor_blinking: bool,
    #[serde(default)]
    pub mouse_autohide: bool,
    pub hide_scrollbars: bool,
    pub dim_inactive_panes: bool,
    #[serde(default)]
    pub pane_move_handle: PaneMoveHandleMode,
    #[serde(default = "default_smart_tab_naming")]
    pub smart_tab_naming: bool,
    #[serde(default)]
    pub hide_headerbar: bool,
    pub api_keys: HashMap<String, String>,
    pub ollama_base_url: String,
    #[serde(default)]
    pub llama_cpp_base_url: String,
    pub login_shell: bool,
    #[serde(default)]
    pub pty_persistence: bool,
    pub nautilus_integration: bool,
    pub show_vte_grid: bool,
    pub custom_regex: String,
    pub image_preview_trigger: ImagePreviewTrigger,
    pub preview_max_width: i32,
    pub preview_max_height: i32,
    #[serde(default)]
    pub claw_model: Option<boxxy_models::ModelProvider>,
    #[serde(default)]
    pub character_models: HashMap<String, boxxy_models::ModelProvider>,
    #[serde(default)]
    pub memory_model: Option<boxxy_models::ModelProvider>,
    pub enable_auto_dreaming: bool,
    pub invert_scroll: bool,
    pub hide_character_badge: bool,
    pub web_search_on_by_default: bool,
    #[serde(default = "default_max_roundtable_turns")]
    pub max_roundtable_turns: u32,
    #[serde(default)]
    pub vibe_trusted_dirs: Vec<String>,
    /// Commands the user always allows, by project. Never read from the project itself.
    pub project_permissions: Vec<ProjectPermissions>,
    /// Ask before an agent runs a command outside the terminal, unless it only reads.
    pub ask_before_shell: bool,
    pub enable_web_search: bool,
    pub use_native_search: bool,
    pub enable_os_context: bool,
    /// Give characters the `AGENTS.md` files of the project they work in.
    pub use_project_instructions: bool,
    pub enable_progress_bar: bool,
    pub enable_timer_sounds: bool,
    pub enable_task_sounds: bool,
    pub colored_tabs: bool,
    #[serde(default)]
    pub overlay_bottom_gap: bool,
    #[serde(default)]
    pub always_show_code_blocks: bool,
    pub enable_tips: bool,
    #[serde(default = "default_overlay_font_scale")]
    pub overlay_font_scale: u32,
    #[serde(default)]
    pub currency: Currency,
    pub claw_msgbar_shortcut: String,
    #[serde(default = "default_enable_broadcasts")]
    pub enable_broadcasts: bool,
    #[serde(default = "default_enable_asset_update_checks")]
    pub enable_asset_update_checks: bool,
    pub enable_telemetry: bool,
    pub install_id: Option<String>,
    #[serde(default)]
    pub mcp_servers: Vec<boxxy_mcp::config::McpServerConfig>,
    #[serde(default = "default_disabled_skills")]
    pub disabled_skills: Vec<String>,
    #[serde(default)]
    pub openai_compatible_endpoints: Vec<boxxy_models::OpenAiCompatibleEndpoint>,
    #[serde(default)]
    pub enable_shaders: bool,
    /// The background or full-screen shader: `bundled:<slug>` or a file in the shaders folder.
    #[serde(default)]
    pub screen_shader: Option<String>,
    #[serde(default)]
    pub cursor_shader: Option<String>,
    #[serde(default = "default_pause_shaders_on_battery")]
    pub pause_shaders_on_battery: bool,
    #[serde(default)]
    pub shader_configs: HashMap<String, PerShaderConfig>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            font_name: "Monospace".to_string(),
            font_size: 12,
            theme: "Adwaita Dark".to_string(),
            color_scheme: ColorScheme::Default,
            app_theme_id: default_app_theme_id(),
            follow_system_scheme: false,
            custom_accent_color: None,
            interface_style: InterfaceStyle::Theme,
            opacity: 1.0,
            frosted_glass: false,
            background_image_path: None,
            padding: 10,
            ai_chat_width: 400,
            preserve_working_dir: true,
            use_custom_command: false,
            custom_command: String::new(),
            cell_height_scale: 1.0,
            cell_width_scale: 1.0,
            user_profile: UserProfile::default(),
            cursor_shape: CursorShape::Block,
            cursor_color_override: false,
            cursor_color: "rgb(255,255,255)".to_string(),
            cursor_blinking: true,
            mouse_autohide: false,
            hide_scrollbars: true,
            dim_inactive_panes: true,
            pane_move_handle: PaneMoveHandleMode::SplitPanesOnly,
            smart_tab_naming: default_smart_tab_naming(),
            hide_headerbar: false,
            api_keys: HashMap::new(),
            ollama_base_url: "http://localhost:11434".to_string(),
            llama_cpp_base_url: String::new(),
            login_shell: true,
            pty_persistence: false,
            nautilus_integration: true,
            show_vte_grid: false,
            custom_regex: DEFAULT_FILE_REGEX_LEGACY_COMPAT.to_string(),
            image_preview_trigger: ImagePreviewTrigger::Click,
            preview_max_width: 300,
            preview_max_height: 200,
            claw_model: None,
            character_models: HashMap::new(),
            memory_model: None,
            enable_auto_dreaming: true,
            invert_scroll: false,
            hide_character_badge: false,
            web_search_on_by_default: true,
            max_roundtable_turns: default_max_roundtable_turns(),
            vibe_trusted_dirs: Vec::new(),
            project_permissions: Vec::new(),
            ask_before_shell: true,
            enable_web_search: true,
            use_native_search: true,
            enable_os_context: true,
            use_project_instructions: true,
            enable_progress_bar: true,
            enable_timer_sounds: true,
            enable_task_sounds: true,
            colored_tabs: false,
            overlay_bottom_gap: false,
            always_show_code_blocks: false,
            enable_tips: true,
            overlay_font_scale: default_overlay_font_scale(),
            currency: Currency::Usd,
            claw_msgbar_shortcut: "<Ctrl>slash".to_string(),
            enable_broadcasts: default_enable_broadcasts(),
            enable_asset_update_checks: default_enable_asset_update_checks(),
            enable_telemetry: true,
            install_id: None,
            mcp_servers: Vec::new(),
            disabled_skills: default_disabled_skills(),
            openai_compatible_endpoints: Vec::new(),
            enable_shaders: false,
            screen_shader: None,
            cursor_shader: None,
            pause_shaders_on_battery: default_pause_shaders_on_battery(),
            shader_configs: HashMap::new(),
        }
    }
}

impl Settings {
    /// Lowers a fully opaque tint so that Frosted Glass or a background image shows through.
    pub fn make_translucent_if_opaque(&mut self) {
        if self.opacity >= 0.999 {
            self.opacity = 0.80;
        }
    }

    /// Parses `settings.json` and transparently migrates legacy GTK / Libadwaita theme settings
    /// (`"app_theme_mode": "default_gtk" | "DefaultGtk"` or `"app_theme_id": "system-*"`)
    /// onto Boxxy's native Rune themes (`"boxxy-dark"` / `"boxxy-light"` + `follow_system_scheme`).
    ///
    /// # Errors
    /// Returns a JSON parse error if `raw` is not valid JSON.
    pub fn from_json_migrated(raw: &str) -> Result<Self, serde_json::Error> {
        let val: serde_json::Value = serde_json::from_str(raw)?;
        let legacy_default_gtk = val
            .get("app_theme_mode")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|m| {
                m.eq_ignore_ascii_case("default_gtk") || m.eq_ignore_ascii_case("defaultgtk")
            });

        // Older versions could chain several shaders.
        let old_background_shaders: Vec<String> = val
            .get("background_shaders")
            .and_then(|list| serde_json::from_value(list.clone()).ok())
            .unwrap_or_default();

        let mut settings: Self = serde_json::from_value(val)?;

        if settings.screen_shader.is_none() {
            settings.screen_shader = old_background_shaders
                .into_iter()
                .find(|id| is_available_shader(id));
        }
        settings.cursor_shader = settings.cursor_shader.filter(|id| is_available_shader(id));

        let id_lower = settings.app_theme_id.trim().to_ascii_lowercase();
        if id_lower == "system-follow" {
            settings.app_theme_id = "boxxy-dark".to_string();
            settings.follow_system_scheme = true;
        } else if id_lower == "system-light" {
            settings.app_theme_id = "boxxy-light".to_string();
            settings.follow_system_scheme = false;
        } else if id_lower == "system-dark" {
            settings.app_theme_id = "boxxy-dark".to_string();
            settings.follow_system_scheme = false;
        } else if legacy_default_gtk {
            match settings.color_scheme {
                ColorScheme::Default => {
                    settings.app_theme_id = "boxxy-dark".to_string();
                    settings.follow_system_scheme = true;
                }
                ColorScheme::Light => {
                    settings.app_theme_id = "boxxy-light".to_string();
                    settings.follow_system_scheme = false;
                }
                ColorScheme::Dark => {
                    settings.app_theme_id = "boxxy-dark".to_string();
                    settings.follow_system_scheme = false;
                }
            }
        } else if settings.app_theme_id.trim().is_empty() {
            settings.app_theme_id = default_app_theme_id();
        }

        settings.overlay_font_scale = settings.overlay_font_scale.clamp(60, 220);
        settings.max_roundtable_turns = settings.max_roundtable_turns.clamp(1, 100);
        Ok(settings)
    }

    /// The user's own pattern for paths in the terminal, or `None` while it is the default one.
    #[must_use]
    pub fn own_path_regex(&self) -> Option<&str> {
        let pattern = self.custom_regex.trim();
        let default = ["", DEFAULT_FILE_REGEX, DEFAULT_FILE_REGEX_LEGACY_COMPAT].contains(&pattern);
        (!default).then_some(pattern)
    }

    /// Whether `next` differs in anything but the look of the window, which the daemon and its
    /// sessions do not care about.
    #[must_use]
    pub fn differs_for_agent(&self, next: &Self) -> bool {
        let mut probe = self.clone();
        probe.ai_chat_width = next.ai_chat_width;
        probe.font_size = next.font_size;
        probe.overlay_font_scale = next.overlay_font_scale;
        probe.always_show_code_blocks = next.always_show_code_blocks;
        probe.opacity = next.opacity;
        probe.frosted_glass = next.frosted_glass;
        probe.theme.clone_from(&next.theme);
        probe.app_theme_id.clone_from(&next.app_theme_id);
        probe
            .custom_accent_color
            .clone_from(&next.custom_accent_color);
        probe.interface_style = next.interface_style;
        probe.color_scheme = next.color_scheme;
        probe.smart_tab_naming = next.smart_tab_naming;
        probe.hide_headerbar = next.hide_headerbar;
        probe.colored_tabs = next.colored_tabs;
        probe.dim_inactive_panes = next.dim_inactive_panes;
        probe.pane_move_handle = next.pane_move_handle;
        probe.enable_shaders = next.enable_shaders;
        probe.screen_shader.clone_from(&next.screen_shader);
        probe.cursor_shader.clone_from(&next.cursor_shader);
        probe.pause_shaders_on_battery = next.pause_shaders_on_battery;
        probe.shader_configs.clone_from(&next.shader_configs);
        probe.enable_broadcasts = next.enable_broadcasts;
        probe.enable_asset_update_checks = next.enable_asset_update_checks;
        probe != *next
    }

    /// The commands that are always allowed in the project at `dir`, and only there.
    pub fn allowed_commands(&self, dir: &Path) -> impl Iterator<Item = &str> {
        self.project_permissions
            .iter()
            .filter(move |project| {
                validate_vibe_trusted_dir(&project.dir).is_ok_and(|valid| Path::new(&valid) == dir)
            })
            .flat_map(|project| project.commands.iter().map(String::as_str))
    }

    /// Allows `command` in the project at `dir` from now on.
    ///
    /// # Errors
    /// Returns a message for the user when `dir` can never be trusted.
    pub fn allow_command(&mut self, dir: &str, command: &str) -> Result<(), &'static str> {
        let dir = validate_vibe_trusted_dir(dir)?;
        let known = self.project_permissions.iter().position(|p| p.dir == dir);
        let project = if let Some(idx) = known {
            &mut self.project_permissions[idx]
        } else {
            self.project_permissions.push(ProjectPermissions {
                dir,
                commands: Vec::new(),
            });
            let last = self.project_permissions.len() - 1;
            &mut self.project_permissions[last]
        };
        if !project.commands.iter().any(|c| c == command) {
            project.commands.push(command.to_string());
        }
        Ok(())
    }

    /// Whether Vibe Mode may be on in `cwd`. The home folder is never trusted itself, but from
    /// there Vibe Mode can still work in the trusted folders.
    #[must_use]
    pub fn may_vibe_in(&self, cwd: &str) -> bool {
        self.is_dir_vibe_trusted(cwd) || crate::vibe::is_home_dir(cwd)
    }

    /// Returns `true` if `cwd` is inside (or equal to) at least one valid directory
    /// in `self.vibe_trusted_dirs`.
    #[must_use]
    pub fn is_dir_vibe_trusted(&self, cwd: &str) -> bool {
        let Some(cwd_norm) = normalize_vibe_dir_path(cwd) else {
            return false;
        };
        let ctx = VibeValidationContext::current();
        if validate_normalized_vibe_dir(&cwd_norm, &ctx).is_err() {
            return false;
        }
        self.vibe_trusted_dirs.iter().any(|trusted| {
            normalize_vibe_dir_path(trusted)
                .filter(|root| validate_normalized_vibe_dir(root, &ctx).is_ok())
                .is_some_and(|valid_root| cwd_norm.starts_with(&valid_root))
        })
    }
}
