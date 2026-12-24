use std::time::Duration;

use boxxy_preferences::ui::{ShaderAction, ShaderSlot};
use rune::{Env, Runtime};

use super::*;
use crate::startup_tests::LIVE_GLOBAL_STATE_LOCK;

fn open_page(name: &str) -> Runtime<BootstrapState> {
    boxxy_sys_utils::configure_dev_options(boxxy_sys_utils::CliDevOverrides {
        dev: true,
        ephemeral: true,
        instance: Some(name.to_string()),
        ..Default::default()
    });
    let _ = std::fs::create_dir_all(boxxy_sys_utils::get_config_dir());
    let _ = Settings::update(|s| {
        s.enable_shaders = false;
        s.screen_shader = None;
        s.cursor_shader = None;
        s.shader_configs.clear();
    });
    let app = crate::build_app(None);
    let mut rt = app.headless_runtime((1200.0, 800.0), Env::new(true, 1.0));
    rt.update(|s, _| *s.live.waker.borrow_mut() = Some(Arc::new(|| {})));
    rt.update(|s, _| {
        s.live
            .open_preferences_category(Some("shaders"), &mut s.live_prefs_controls, true);
    });
    rt.frame(0.0);
    for _ in 0..200 {
        rt.update(|s, _| {
            while let Ok(event) = s.live.rx.try_recv() {
                if let LiveEvent::Shaders(update) = event {
                    s.live.handle_shaders_update(update);
                }
            }
        });
        rt.frame(1.0);
        if rt.find("pref-shader-open-bundled:crt_classic").is_some() {
            return rt;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("the catalog did not arrive");
}

fn press(rt: &mut Runtime<BootstrapState>, key: &str, t: f64) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("missing {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(t);
}

fn with_preview<R>(rt: &Runtime<BootstrapState>, f: impl FnOnce(&ShaderPreview) -> R) -> R {
    f(rt.state
        .live
        .shader_preview
        .borrow()
        .as_ref()
        .expect("a preview"))
}

#[test]
fn effects_open_their_settings_and_switch_from_the_list() {
    let _guard = LIVE_GLOBAL_STATE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut rt = open_page("shader-page-test");
    let screen = || Settings::load().screen_shader.clone();
    let subpage = |rt: &Runtime<BootstrapState>| {
        let prefs = rt.state.live.prefs.borrow();
        prefs.inner.as_ref().expect("open").subpage.clone()
    };

    // The switch of a row uses the effect without opening it, and there is one at a time.
    press(&mut rt, "pref-shader-use-bundled:bg_starfield", 1.1);
    assert!(Settings::load().enable_shaders);
    assert_eq!(screen().as_deref(), Some("bundled:bg_starfield"));
    press(&mut rt, "pref-shader-use-bundled:crt_classic", 1.2);
    assert_eq!(screen().as_deref(), Some("bundled:crt_classic"));
    press(&mut rt, "pref-shader-use-bundled:crt_classic", 1.3);
    assert_eq!(screen(), None);
    assert_eq!(subpage(&rt), PreferencesSubpage::None);
    assert!(rt.state.live.shader_preview.borrow().is_none());

    // The row itself opens the settings, whose preview shows an effect that is not in use.
    press(&mut rt, "pref-shader-open-bundled:cursor_blaze", 1.4);
    rt.frame(3.0);
    assert!(rt.find("pref-shader-preview").is_some());
    assert_eq!(Settings::load().cursor_shader, None);
    let (None, None, Some(mark)) = with_preview(&rt, |p| p.pane.active_shader_marks()) else {
        panic!("only the opened effect is on show");
    };

    // Its cursor moves on its own.
    let due = with_preview(&rt, |p| p.next_event.unwrap_or_default());
    let first = with_preview(&rt, |p| p.stop);
    rt.update(|s, tx| {
        s.live.tick_shader_preview(due, tx);
        s.live.tick_shader_preview(due + 0.5, tx);
    });
    assert_ne!(with_preview(&rt, |p| p.stop), first);
    rt.frame(3.1);
    let slot = rt.state.live.shader_slot_for_mark(mark).expect("slot");
    assert_ne!(
        slot.globals.i_current_cursor,
        slot.globals.i_previous_cursor
    );
    assert!(slot.should_animate());

    press(&mut rt, "pref-shader-use", 3.2);
    assert_eq!(
        Settings::load().cursor_shader.as_deref(),
        Some("bundled:cursor_blaze")
    );
    {
        let win = rt.state.live.window.borrow();
        let pane = win.tabs[0].terminal.panes.values().next().expect("pane");
        assert!(pane.shaders.cursor.is_some(), "the terminal has it too");
    }

    // The preview outlives its page only while that slides away.
    press(&mut rt, "pref-subpage-back", 3.3);
    assert_eq!(subpage(&rt), PreferencesSubpage::None);
    assert!(rt.state.live.shader_preview.borrow().is_some());
    rt.update(|s, tx| {
        s.live.tick_shader_preview(100.0, tx);
        s.live.tick_shader_preview(101.0, tx);
        assert!(s.live.shader_preview.borrow().is_none());
    });
}

#[test]
fn the_glitch_preview_plays_a_failed_command() {
    let _guard = LIVE_GLOBAL_STATE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut rt = open_page("shader-glitch-test");
    press(&mut rt, "pref-shader-open-bundled:command_glitch", 1.1);
    rt.frame(2.0);
    rt.update(|s, tx| {
        s.live.tick_shader_preview(50.0, tx);
        s.live.tick_shader_preview(51.0, tx);
    });
    let (_, Some(mark), None) = with_preview(&rt, |p| p.pane.active_shader_marks()) else {
        panic!("the glitch covers the terminal");
    };
    let slot = rt.state.live.shader_slot_for_mark(mark).expect("slot");
    assert_eq!(slot.boxxy_ext.i_command[0], 3.0);
    assert!(slot.should_animate());
}

#[test]
fn a_changed_file_reaches_open_panes_and_the_dialog() {
    let _guard = LIVE_GLOBAL_STATE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let rt = open_page("shader-reload-test");
    let dir = get_shaders_dir();
    std::fs::create_dir_all(&dir).unwrap();
    let source = |blue: &str| {
        format!("void mainImage(out vec4 c, in vec2 p) {{ c = vec4(0.0, 0.0, {blue}, 1.0); }}")
    };
    std::fs::write(dir.join("mine.glsl"), source("0.25")).unwrap();
    let live = &rt.state.live;
    let _ = live
        .prefs
        .borrow_mut()
        .apply_action(PreferencesAction::Shaders(ShaderAction::Pick {
            slot: ShaderSlot::Screen,
            id: Some("mine.glsl".to_string()),
        }));
    let _ = Settings::update(|s| {
        s.enable_shaders = true;
        s.screen_shader = Some("mine.glsl".to_string());
    });
    let hash = || {
        live.shaders_changed();
        let win = live.window.borrow();
        let pane = win.tabs[0].terminal.panes.values().next().expect("pane");
        pane.shaders
            .screen
            .as_ref()
            .expect("loaded")
            .shader
            .source_sha256
    };
    let before = hash();
    std::fs::write(dir.join("mine.glsl"), source("0.75")).unwrap();
    assert_eq!(hash(), before, "compiled once");
    clear_shader_cache();
    assert_ne!(hash(), before);
}
