use std::time::Duration;

use boxxy_preferences::{FontFamily, PreferencesAction};
use boxxy_settings::Settings;
use boxxy_window::{TabColor, WindowTab, demo_window_state};
use rune::{Env, Key, KeyEvent, Mods, Runtime};

use super::{AppearanceUpdate, random_tab_color};
use crate::BootstrapState;
use crate::live::{LiveEvent, LiveSession};
use crate::startup_tests::LIVE_GLOBAL_STATE_LOCK;

fn use_config(name: &str) {
    boxxy_sys_utils::configure_dev_options(boxxy_sys_utils::CliDevOverrides {
        dev: true,
        ephemeral: true,
        instance: Some(name.to_string()),
        ..Default::default()
    });
    let _ = std::fs::create_dir_all(boxxy_sys_utils::get_config_dir());
}

/// Applies updates from worker threads until `done`.
fn wait_until(rt: &mut Runtime<BootstrapState>, done: impl Fn(&BootstrapState) -> bool) {
    for _ in 0..200 {
        rt.update(|s, tx| {
            while let Ok(event) = s.live.rx.try_recv() {
                if let LiveEvent::Appearance(update) = event {
                    s.live.handle_appearance_update(update, tx);
                }
            }
        });
        if done(&rt.state) {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    panic!("the update did not arrive");
}

#[test]
fn new_tabs_use_the_least_used_colors() {
    let mut win = demo_window_state();
    win.tabs.truncate(1);
    win.tabs[0].meta.color = Some(TabColor::Blue);
    for _ in 1..TabColor::ALL.len() {
        let color = random_tab_color(&win);
        assert!(win.tabs.iter().all(|t| t.meta.color != Some(color)));
        let pane = boxxy_terminal::PaneState::new_blank(boxxy_terminal::new_pane_id());
        let mut tab = WindowTab::new("", pane);
        tab.meta.color = Some(color);
        win.add_tab(tab);
    }
}

#[test]
fn background_image_is_copied_shown_and_removed() {
    let _guard = LIVE_GLOBAL_STATE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    use_config("background-image-test");
    let _ = Settings::update(|s| {
        s.opacity = 1.0;
        s.frosted_glass = false;
        s.background_image_path = None;
    });

    let app = crate::build_app(None);
    let mut rt = app.headless_runtime((1100.0, 700.0), Env::new(true, 1.0));
    rt.update(|s, _| *s.live.waker.borrow_mut() = Some(std::sync::Arc::new(|| {})));
    rt.update(|s, _| {
        s.live
            .open_preferences_category(Some("appearance"), &mut s.live_prefs_controls, true);
    });
    rt.frame(0.0);

    let picked = boxxy_sys_utils::get_config_dir().join("picked.png");
    let png = boxxy_assets::image::encode_rgba_to_png(&[200; 4 * 8 * 4], 8, 4).unwrap();
    std::fs::write(&picked, png).unwrap();
    rt.state.live.copy_background(picked.clone());
    wait_until(&mut rt, |_| {
        Settings::load().background_image_path.is_some()
    });
    rt.frame(0.1);
    wait_until(&mut rt, |s| {
        s.live.window.borrow().background_image.is_some()
    });

    let settings = Settings::load();
    let copy = settings.background_image_path.clone().expect("path saved");
    assert_ne!(copy, picked.to_string_lossy());
    assert_eq!(settings.opacity, 0.80, "an opaque tint would hide it");

    // Preferences was open: its next change must not bring the old values back.
    rt.frame(4.0);
    let (x, y) = rt.find("pref-bg-image-clear").expect("clear button");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(4.1);
    assert_eq!(Settings::load().background_image_path, None);
    assert_eq!(Settings::load().opacity, 1.0);
    assert!(rt.state.live.window.borrow().background_image.is_none());
    wait_until(&mut rt, |_| !std::path::Path::new(&copy).exists());
    assert!(picked.exists(), "the user's own file stays");
}

#[test]
fn escape_closes_the_font_chooser_before_preferences() {
    let _guard = LIVE_GLOBAL_STATE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    use_config("font-chooser-test");
    let app = crate::build_app(None);
    let mut rt = app.headless_runtime((1100.0, 700.0), Env::new(true, 1.0));
    rt.update(|s, tx| {
        s.live
            .open_preferences_category(Some("appearance"), &mut s.live_prefs_controls, true);
        let _ = s
            .live
            .prefs
            .borrow_mut()
            .apply_action(PreferencesAction::OpenFontChooser);
        s.live.handle_appearance_update(
            AppearanceUpdate::FontsLoaded(vec![FontFamily {
                name: "Alpha Mono".into(),
                monospace: true,
            }]),
            tx,
        );
    });
    rt.frame(0.0);
    assert!(rt.find("pref-font-Alpha Mono").is_some());

    let escape = |rt: &mut Runtime<BootstrapState>, t: f64| {
        rt.key(KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        });
        rt.frame(t);
    };
    escape(&mut rt, 0.1);
    assert!(rt.find("pref-font-chooser").is_none());
    assert!(rt.state.live.prefs.borrow().is_open());
    escape(&mut rt, 0.2);
    assert!(!rt.state.live.prefs.borrow().is_open());
}

#[test]
fn frosted_glass_tints_the_window_only_while_translucent() {
    let live = LiveSession::new();
    let mut settings = (*Settings::load()).clone();
    for (frosted_glass, opacity, tinted) in
        [(true, 0.8, true), (true, 1.0, false), (false, 0.8, false)]
    {
        settings.frosted_glass = frosted_glass;
        settings.opacity = opacity;
        live.sync_settings_if_changed(&std::sync::Arc::new(settings.clone()), true);
        assert_eq!(live.window.borrow().glass_tint.is_some(), tinted);
    }
}
