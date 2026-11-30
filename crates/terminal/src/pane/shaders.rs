use super::PaneInner;
use boxxy_claw_protocol::AgentStatus;
use boxxy_claw_protocol::characters::CHARACTER_CACHE;
use boxxy_preferences::{AppThemeMode, PerShaderConfig, Settings};
use boxxy_shaders::gpu::{
    ShaderCompositor, ShaderFrameTelemetry, ShaderPassConfig, ShaderRuntimeConfig,
};
use boxxy_shaders::{ShaderWatcherGuard, get_shaders_dir, parse_hex_rgba, spawn_shader_watcher};
use boxxy_vte::terminal::TerminalWidget;
use gtk4::glib;
use gtk4::prelude::*;
use std::cell::RefCell;
use std::hash::Hasher;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

static ON_BATTERY_CACHED: AtomicBool = AtomicBool::new(false);
static BATTERY_POLLER_STARTED: AtomicBool = AtomicBool::new(false);

thread_local! {
    static GLOBAL_SHADER_WATCHER: RefCell<Option<ShaderWatcherGuard>> = const { RefCell::new(None) };
}

pub(super) fn wire_pane_shaders(
    terminal: &TerminalWidget,
    shader_compositor: &ShaderCompositor,
    inner: &Rc<RefCell<PaneInner>>,
    initial_settings: &Settings,
    agent_name: &Rc<RefCell<String>>,
    session_status: &Rc<RefCell<AgentStatus>>,
) {
    let term_for_tel = terminal.downgrade();
    shader_compositor.set_telemetry_provider(move || {
        let Some(term) = term_for_tel.upgrade() else {
            return empty_telemetry();
        };
        let t = term.shader_telemetry();
        let key = term.shader_capture_key();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        std::hash::Hash::hash(&key, &mut h);

        let window_active = term
            .root()
            .and_downcast::<gtk4::Window>()
            .is_none_or(|w| w.is_active());

        ShaderFrameTelemetry {
            capture_token: h.finish(),
            logical_width: t.logical_width,
            logical_height: t.logical_height,
            scale: t.scale,
            current_cursor_rect: t.current_cursor_rect,
            previous_cursor_rect: t.previous_cursor_rect,
            current_cursor_color: t.current_cursor_color,
            previous_cursor_color: t.previous_cursor_color,
            current_cursor_style: t.current_cursor_style,
            previous_cursor_style: t.previous_cursor_style,
            cursor_visible: t.cursor_visible,
            last_cursor_change: t.last_cursor_change,
            last_keystroke: t.last_keystroke,
            last_focus_change: t.last_focus_change,
            pane_focused: t.has_focus && window_active,
            background_color: t.background_color,
            foreground_color: t.foreground_color,
            configured_cursor_color: t.configured_cursor_color,
            cursor_text_color: t.cursor_text_color,
            selection_fg_color: t.selection_fg_color,
            selection_bg_color: t.selection_bg_color,
            palette_epoch: (t.palette_generation, t.colors_generation),
            mouse_pos: t.mouse_pos,
            mouse_click_pos: t.mouse_click_pos,
            mouse_pressed: t.mouse_pressed,
            scroll_metrics: t.scroll_metrics,
            osc133_command: t.osc133_command,
            osc9_progress: t.osc9_progress,
            is_alt_screen: t.is_alt_screen,
        }
    });

    let term_for_pal = terminal.downgrade();
    shader_compositor.set_palette_provider(move |out| {
        if let Some(term) = term_for_pal.upgrade() {
            term.write_resolved_palette(out);
        }
    });

    let term_for_sync = terminal.downgrade();
    let inner_for_sync = Rc::downgrade(inner);
    shader_compositor.set_terminal_state_sync(move |transparent_bg, hide_cursor| {
        if let Some(term) = term_for_sync.upgrade() {
            let frosted = inner_for_sync
                .upgrade()
                .and_then(|rc| rc.borrow().current_settings.clone())
                .is_some_and(|s| s.frosted_glass && s.opacity < 1.0);
            term.set_draw_background(!transparent_bg && !frosted);
            term.set_cursor_hidden_by_shader(hide_cursor);
        }
    });

    let comp_for_wake = shader_compositor.downgrade();
    terminal.on_shader_event_wake(Some(move || {
        if let Some(comp) = comp_for_wake.upgrade() {
            comp.notify_event_activity();
        }
    }));

    sync_global_shader_services(initial_settings);
    let initial_cfg = build_runtime_config(
        initial_settings,
        &agent_name.borrow(),
        &session_status.borrow(),
    );
    shader_compositor.set_runtime_config(initial_cfg);
}

pub(crate) fn refresh_pane_shader_config(pane_rc: &Rc<RefCell<PaneInner>>) {
    let (comp, settings, aname, status) = {
        let p = pane_rc.borrow();
        let s = p
            .current_settings
            .clone()
            .unwrap_or_else(|| (*Settings::load()).clone());
        (
            p.shader_compositor.clone(),
            s,
            p.shader_agent_name.borrow().clone(),
            p.shader_session_status.borrow().clone(),
        )
    };
    comp.set_runtime_config(build_runtime_config(&settings, &aname, &status));
}

pub(super) fn apply_settings_to_pane_shaders(
    shader_compositor: &ShaderCompositor,
    settings: &Settings,
    agent_name: &str,
    status: &AgentStatus,
) {
    sync_global_shader_services(settings);
    let cfg = build_runtime_config(settings, agent_name, status);
    shader_compositor.set_runtime_config(cfg);
}

fn sync_global_shader_services(settings: &Settings) {
    let want_watcher = settings.enable_shaders && settings.shader_hot_reload;
    GLOBAL_SHADER_WATCHER.with(|slot| {
        if !want_watcher {
            *slot.borrow_mut() = None;
            return;
        }
        if slot.borrow().is_some() {
            return;
        }
        if let Some((guard, mut rx)) = spawn_shader_watcher(&get_shaders_dir()) {
            *slot.borrow_mut() = Some(guard);
            glib::spawn_future_local(async move {
                while rx.recv().await.is_some() {
                    crate::reload_all_live_pane_shaders();
                    Settings::notify_changed();
                }
            });
        }
    });

    if settings.enable_shaders
        && settings.pause_shaders_on_battery
        && !BATTERY_POLLER_STARTED.swap(true, Ordering::AcqRel)
    {
        glib::spawn_future_local(async move {
            loop {
                let agent = crate::get_agent().await;
                if let Ok((_, on_bat)) = agent.get_maintenance_status().await {
                    let prev = ON_BATTERY_CACHED.swap(on_bat, Ordering::AcqRel);
                    if prev != on_bat {
                        crate::refresh_all_live_pane_shader_configs();
                    }
                }
                glib::timeout_future(Duration::from_secs(15)).await;
            }
        });
    }
}

fn build_runtime_config(
    settings: &Settings,
    agent_name: &str,
    status: &AgentStatus,
) -> ShaderRuntimeConfig {
    let (accent, secondary, highlight) = resolve_theme_triad(settings);
    let character_color = resolve_character_rgba(agent_name).unwrap_or(accent);
    let claw_state = match status {
        AgentStatus::Off => 0,
        AgentStatus::Waiting => 1,
        AgentStatus::Working | AgentStatus::Locking { .. } => 2,
        AgentStatus::Faulted { .. } => 3,
        AgentStatus::Sleep => 4,
    };

    let background_chain: Vec<ShaderPassConfig> = settings
        .background_shaders
        .iter()
        .filter(|id| !id.trim().is_empty())
        .take(4)
        .map(|id| map_pass_config(id, settings.shader_configs.get(id)))
        .collect();

    let cursor_shader = settings
        .cursor_shader
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(|id| map_pass_config(id, settings.shader_configs.get(id)));

    let paused_on_battery =
        settings.pause_shaders_on_battery && ON_BATTERY_CACHED.load(Ordering::Acquire);

    ShaderRuntimeConfig {
        enabled: settings.enable_shaders,
        background_chain,
        cursor_shader,
        cursor_hides_native: settings.cursor_shader_hides_cursor,
        cursor_disable_in_alt_screen: settings.cursor_shader_disable_in_alt_screen,
        animation_mode: settings.shader_animation_mode,
        global_brightness: settings.shader_brightness,
        global_animation_speed: settings.shader_animation_speed,
        paused_on_battery,
        readability_mode: settings.shader_readability_mode,
        window_opacity: settings.opacity as f32,
        theme_accent: accent,
        theme_secondary: secondary,
        theme_highlight: highlight,
        character_color,
        claw_state,
    }
}

fn map_pass_config(id: &str, per: Option<&PerShaderConfig>) -> ShaderPassConfig {
    if let Some(p) = per {
        ShaderPassConfig {
            id: id.to_string(),
            mode_override: p.mode_override.unwrap_or_default(),
            brightness: p.brightness,
            animation_speed: p.animation_speed,
            text_opacity: p.text_opacity,
            auto_dim_under_text: p.auto_dim_under_text,
            auto_dim_strength: p.auto_dim_strength,
            channels: p.channels.clone(),
            uniforms: p.uniforms.clone(),
        }
    } else {
        ShaderPassConfig {
            id: id.to_string(),
            ..ShaderPassConfig::default()
        }
    }
}

fn resolve_theme_triad(settings: &Settings) -> ([f32; 4], [f32; 4], [f32; 4]) {
    let default_accent = [0.486, 0.361, 1.0, 1.0];
    let default_secondary = [0.235, 0.784, 0.706, 1.0];
    let default_highlight = [1.0, 0.549, 0.412, 1.0];

    let (mut accent, secondary, highlight) = match settings.app_theme_mode {
        AppThemeMode::Boxxy => {
            let def = boxxy_themes::app_theme::resolve_app_theme(&settings.app_theme_id);
            (
                parse_hex_rgba(&def.colors.accent).unwrap_or(default_accent),
                parse_hex_rgba(&def.colors.secondary).unwrap_or(default_secondary),
                parse_hex_rgba(&def.colors.highlight).unwrap_or(default_highlight),
            )
        }
        AppThemeMode::DefaultGtk => {
            let is_dark = libadwaita::StyleManager::default().is_dark();
            let (sec, _, hi, _) = boxxy_themes::app_theme::adwaita_extra_colors(is_dark);
            (
                default_accent,
                parse_hex_rgba(sec).unwrap_or(default_secondary),
                parse_hex_rgba(hi).unwrap_or(default_highlight),
            )
        }
    };

    if let Some(ref custom_hex) = settings.custom_accent_color
        && let Some(parsed) = parse_hex_rgba(custom_hex)
    {
        accent = parsed;
    }

    (accent, secondary, highlight)
}

fn resolve_character_rgba(agent_name: &str) -> Option<[f32; 4]> {
    let trimmed = agent_name.trim();
    if trimmed.is_empty() {
        return None;
    }
    let catalog = CHARACTER_CACHE.load();
    let found = catalog.iter().find(|c| {
        c.config.id == trimmed
            || c.config.name.eq_ignore_ascii_case(trimmed)
            || c.config.display_name.eq_ignore_ascii_case(trimmed)
    })?;
    parse_hex_rgba(&found.config.color)
}

const fn empty_telemetry() -> ShaderFrameTelemetry {
    ShaderFrameTelemetry {
        capture_token: 0,
        logical_width: 1.0,
        logical_height: 1.0,
        scale: 1.0,
        current_cursor_rect: [0.0; 4],
        previous_cursor_rect: [0.0; 4],
        current_cursor_color: [0.85, 0.85, 0.85, 1.0],
        previous_cursor_color: [0.85, 0.85, 0.85, 1.0],
        current_cursor_style: 0,
        previous_cursor_style: 0,
        cursor_visible: false,
        last_cursor_change: None,
        last_keystroke: None,
        last_focus_change: None,
        pane_focused: false,
        background_color: [0.05, 0.05, 0.06, 1.0],
        foreground_color: [0.85, 0.85, 0.85, 1.0],
        configured_cursor_color: [0.85, 0.85, 0.85, 1.0],
        cursor_text_color: [0.05, 0.05, 0.06, 1.0],
        selection_fg_color: [1.0, 1.0, 1.0, 1.0],
        selection_bg_color: [0.2, 0.4, 0.6, 0.5],
        palette_epoch: (0, 0),
        mouse_pos: None,
        mouse_click_pos: None,
        mouse_pressed: false,
        scroll_metrics: [0.0, 24.0, 0.0, 0.0],
        osc133_command: (0, 0, None),
        osc9_progress: (0, 0),
        is_alt_screen: false,
    }
}
