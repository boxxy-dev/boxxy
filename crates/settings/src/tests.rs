use crate::app_state::APP_STATE_CACHE;
use crate::{AppState, InterfaceStyle, Settings, validate_vibe_trusted_dir};
use serial_test::serial;
use std::fs;
use std::path::Path;
use std::sync::Arc;

#[test]
fn old_shader_lists_become_one_screen_shader() {
    let old = r#"{
        "enable_shaders": true,
        "background_shaders": ["bundled:bg_removed", "bundled:bg_starfield"],
        "cursor_shader": "bundled:cursor_glow",
        "shader_animation_mode": "static",
        "shader_configs": { "bundled:bg_starfield": {
            "brightness": 0.4, "uniforms": { "uSpeed": 1.0 }
        } }
    }"#;
    let s = Settings::from_json_migrated(old).unwrap();
    assert!(s.enable_shaders);
    assert_eq!(s.screen_shader.as_deref(), Some("bundled:bg_starfield"));
    assert_eq!(s.cursor_shader, None);
    assert_eq!(
        s.shader_configs["bundled:bg_starfield"].uniforms["uSpeed"],
        1.0
    );

    let own = r#"{ "background_shaders": ["mine.glsl"], "cursor_shader": "trail.glsl" }"#;
    let s = Settings::from_json_migrated(own).unwrap();
    assert_eq!(s.screen_shader.as_deref(), Some("mine.glsl"));
    assert_eq!(s.cursor_shader.as_deref(), Some("trail.glsl"));
}

#[test]
fn migrates_legacy_default_gtk_and_system_theme_ids() {
    let legacy_follow = r#"{
        "app_theme_mode": "default_gtk",
        "color_scheme": "default",
        "app_theme_id": "boxxy-dark"
    }"#;
    let s = Settings::from_json_migrated(legacy_follow).unwrap();
    assert!(s.follow_system_scheme);
    assert_eq!(s.app_theme_id, "boxxy-dark");

    let legacy_light = r#"{
        "app_theme_mode": "DefaultGtk",
        "color_scheme": "light"
    }"#;
    let s_light = Settings::from_json_migrated(legacy_light).unwrap();
    assert!(!s_light.follow_system_scheme);
    assert_eq!(s_light.app_theme_id, "boxxy-light");

    let legacy_sys_follow = r#"{ "app_theme_id": "system-follow" }"#;
    let s_sys = Settings::from_json_migrated(legacy_sys_follow).unwrap();
    assert!(s_sys.follow_system_scheme);

    let community = r#"{ "app_theme_mode": "boxxy", "app_theme_id": "catppuccin-mocha" }"#;
    let s_comm = Settings::from_json_migrated(community).unwrap();
    assert!(!s_comm.follow_system_scheme);
    assert_eq!(s_comm.app_theme_id, "catppuccin-mocha");
}

#[test]
fn vibe_may_be_on_in_home_without_trusting_it() {
    let mut settings = Settings::default();
    assert!(settings.may_vibe_in("~"));
    settings.vibe_trusted_dirs = vec!["/tmp/example-workspace".into()];
    assert!(settings.may_vibe_in("~"));
    assert!(settings.may_vibe_in("/tmp/example-workspace/project"));
    assert!(!settings.may_vibe_in("~/Downloads"));
    assert!(!settings.may_vibe_in("/etc"));
    assert!(!settings.may_vibe_in(""));
    assert!(!settings.is_dir_vibe_trusted("~"));
}

#[test]
fn vibe_trusted_dir_rejects_root_system_and_sensitive_dirs() {
    assert!(validate_vibe_trusted_dir("/").is_err());
    assert!(validate_vibe_trusted_dir("/etc/ssh").is_err());
    assert!(validate_vibe_trusted_dir("/usr/local").is_err());
    assert!(validate_vibe_trusted_dir("~").is_err());
    assert!(validate_vibe_trusted_dir("~/.ssh").is_err());
    assert!(validate_vibe_trusted_dir("relative/path").is_err());

    let valid = validate_vibe_trusted_dir("/tmp/example-workspace/project").unwrap();
    assert_eq!(valid, "/tmp/example-workspace/project");
}

#[test]
#[serial]
fn settings_roundtrip_and_syncs_atomic_persistence() {
    let dir = tempfile::tempdir().unwrap();
    boxxy_sys_utils::configure_dev_options(boxxy_sys_utils::CliDevOverrides {
        config_dir: Some(dir.path().to_path_buf()),
        ..Default::default()
    });

    Settings::init();
    let updated = Settings::update(|s| {
        s.app_theme_id = "boxxy-light".to_string();
        s.custom_accent_color = Some("#ff7eb6".to_string());
        s.enable_broadcasts = false;
    });
    assert_eq!(updated.app_theme_id, "boxxy-light");
    assert!(!boxxy_broadcast::is_auto_broadcast_enabled());

    let on_disk = fs::read_to_string(dir.path().join("settings.json")).unwrap();
    let reparsed = Settings::from_json_migrated(&on_disk).unwrap();
    assert_eq!(reparsed.app_theme_id, "boxxy-light");
    assert_eq!(reparsed.custom_accent_color.as_deref(), Some("#ff7eb6"));

    // First launch uses the defaults; an update survives a restart.
    AppState::init();
    assert_eq!(AppState::load(), AppState::default());
    AppState::update(|s| {
        s.window_width = 1410;
        s.window_height = 905;
        s.interface_font = Some("Lexend 11".to_string());
    });
    APP_STATE_CACHE.store(Arc::new(AppState::default()));
    AppState::init();
    let restored = AppState::load();
    assert_eq!((restored.window_width, restored.window_height), (1410, 905));
    assert_eq!(restored.interface_font.as_deref(), Some("Lexend 11"));

    // Restore clean state
    APP_STATE_CACHE.store(Arc::new(AppState::default()));
    boxxy_sys_utils::configure_dev_options(boxxy_sys_utils::CliDevOverrides::default());
    boxxy_broadcast::set_auto_broadcast_enabled(true);
}

#[test]
fn a_new_install_id_is_saved_and_shared() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");

    let read = || Settings::read_from(&path).install_id;
    let (first, second) = std::thread::scope(|scope| {
        let (app, agent) = (scope.spawn(read), scope.spawn(read));
        (app.join().unwrap(), agent.join().unwrap())
    });
    assert!(first.is_some());
    assert_eq!(first, second);
    assert_eq!(read(), first);
    assert!(dir.path().join(".first_boot_pending").is_file());
}

#[test]
fn a_file_without_install_id_gets_one_and_keeps_its_settings() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    fs::write(&path, r#"{"app_theme_id": "boxxy-light"}"#).unwrap();

    let first = Settings::read_from(&path);
    let second = Settings::read_from(&path);
    assert_eq!(first.app_theme_id, "boxxy-light");
    assert!(first.install_id.is_some());
    assert_eq!(first, second);
    assert!(!dir.path().join(".first_boot_pending").exists());
}

#[test]
fn an_unreadable_file_is_left_alone() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("settings.json");
    fs::write(&path, "{ \"app_theme_id\": ").unwrap();

    assert_eq!(Settings::read_from(&path).install_id, None);
    assert_eq!(fs::read_to_string(&path).unwrap(), "{ \"app_theme_id\": ");
}

#[test]
fn an_unknown_interface_style_follows_the_theme() {
    let style = |json: &str| Settings::from_json_migrated(json).unwrap().interface_style;
    assert_eq!(style("{}"), InterfaceStyle::Theme);
    assert_eq!(
        style(r#"{ "interface_style": "soft" }"#),
        InterfaceStyle::Soft
    );
    assert_eq!(
        style(r#"{ "interface_style": "glass" }"#),
        InterfaceStyle::Glass
    );
    assert_eq!(
        style(r#"{ "interface_style": "paper" }"#),
        InterfaceStyle::Theme
    );

    let saved = Settings {
        interface_style: InterfaceStyle::Theme,
        ..Settings::default()
    };
    let json = serde_json::to_string(&saved).unwrap();
    assert!(json.contains(r#""interface_style":"theme""#));
}

#[test]
fn allowed_commands_belong_to_one_project() {
    let mut s = Settings::from_json_migrated("{}").unwrap();
    assert!(s.project_permissions.is_empty());
    let of = |s: &Settings, dir: &str| {
        s.allowed_commands(Path::new(dir))
            .map(ToString::to_string)
            .collect::<Vec<_>>()
    };

    for command in ["cargo test", "cargo test", "make check"] {
        s.allow_command("/tmp/example/a/", command).unwrap();
    }
    s.allow_command("/tmp/example/b", "pytest").unwrap();
    assert_eq!(of(&s, "/tmp/example/a"), ["cargo test", "make check"]);
    assert_eq!(of(&s, "/tmp/example/b"), ["pytest"]);
    assert!(of(&s, "/tmp/example").is_empty());
    assert!(of(&s, "/tmp/example/a/sub").is_empty());

    for dir in ["/", "~", "~/.ssh", "/etc", "relative"] {
        assert!(s.allow_command(dir, "cargo test").is_err(), "{dir}");
    }
    let json = serde_json::to_string(&s).unwrap();
    assert_eq!(Settings::from_json_migrated(&json).unwrap(), s);

    // Someone edited the file by hand.
    let by_hand = r#"{ "project_permissions": [{ "dir": "/etc", "commands": ["make"] }, {}] }"#;
    let s = Settings::from_json_migrated(by_hand).unwrap();
    assert!(of(&s, "/etc").is_empty());
}
