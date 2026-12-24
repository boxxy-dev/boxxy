use std::time::Duration;

use boxxy_claw_protocol::character_loader::{ensure_default_character, get_characters_dir};
use boxxy_keybindings::{ShortcutId, keymap};
use boxxy_preferences::PreferencesHostSignal;
use boxxy_settings::Settings;
use rune::{Env, Key, KeyEvent, Mods, Runtime};

use crate::BootstrapState;
use crate::startup_tests::LIVE_GLOBAL_STATE_LOCK;

pub(crate) fn open_preferences(name: &str) -> Runtime<BootstrapState> {
    boxxy_sys_utils::configure_dev_options(boxxy_sys_utils::CliDevOverrides {
        dev: true,
        ephemeral: true,
        instance: Some(name.to_string()),
        ..Default::default()
    });
    // These tests delete the config folder.
    assert!(boxxy_sys_utils::is_ephemeral_mode());
    assert_ne!(
        boxxy_sys_utils::get_config_dir(),
        boxxy_sys_utils::get_stable_config_dir()
    );
    let _ = std::fs::create_dir_all(boxxy_sys_utils::get_config_dir());
    let mut rt = crate::build_app(None).headless_runtime((1100.0, 700.0), Env::new(true, 1.0));
    rt.update(|s, _| {
        *s.live.waker.borrow_mut() = Some(std::sync::Arc::new(|| {}));
        s.live
            .open_preferences_category(Some("advanced"), &mut s.live_prefs_controls, true);
    });
    rt.frame(0.0);
    rt
}

fn signal(rt: &mut Runtime<BootstrapState>, signal: PreferencesHostSignal) {
    rt.update(|s, _| {
        let live = s.live.clone();
        live.handle_preferences_signal(signal, &mut s.live_model_selector);
    });
}

/// Runs `poll` until `done`.
pub(crate) fn wait_until(rt: &mut Runtime<BootstrapState>, done: impl Fn(&BootstrapState) -> bool) {
    for _ in 0..300 {
        rt.step_headless(1.0 / 60.0);
        if done(&rt.state) {
            return;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("nothing happened");
}

fn toast(s: &BootstrapState) -> Option<String> {
    let prefs = s.live.prefs.borrow();
    let toast = prefs.inner.as_ref()?.toast.as_ref()?;
    Some(toast.text.clone())
}

#[test]
fn resetting_characters_restores_them_and_says_so_over_the_dialog() {
    let _guard = LIVE_GLOBAL_STATE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut rt = open_preferences("reset-characters-test");
    ensure_default_character().unwrap();
    let dir = get_characters_dir().unwrap();
    let count = || std::fs::read_dir(&dir).unwrap().count();
    let all = count();
    let one = std::fs::read_dir(&dir)
        .unwrap()
        .flatten()
        .find(|e| e.path().is_dir())
        .unwrap();
    std::fs::remove_dir_all(one.path()).unwrap();

    signal(&mut rt, PreferencesHostSignal::ResetCharactersToDefaults);
    wait_until(&mut rt, |s| toast(s).is_some());
    assert_eq!(
        toast(&rt.state).as_deref(),
        Some("Characters reset to defaults.")
    );
    assert_eq!(count(), all);
    assert!(rt.find("pref-toast").is_some());
    for _ in 0..240 {
        rt.step_headless(1.0 / 60.0);
    }
    assert_eq!(toast(&rt.state), None);
}

#[test]
fn reset_everything_starts_over_with_the_default_files() {
    let _guard = LIVE_GLOBAL_STATE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut rt = open_preferences("reset-everything-test");
    let config = boxxy_sys_utils::get_config_dir();
    std::fs::write(config.join("mine.txt"), "x").unwrap();
    let _ = Settings::update(|s| {
        s.install_id = Some("old".to_string());
        s.font_size = 31;
    });

    signal(&mut rt, PreferencesHostSignal::ResetEverything);
    assert!(!rt.state.live.prefs.borrow().is_open());
    wait_until(&mut rt, |s| {
        let win = s.live.window.borrow();
        win.toast_region.queue.iter().any(
            |t| matches!(&t.kind, boxxy_window::ToastKind::Info { title, .. } if title.contains("reset")),
        )
    });
    let settings = Settings::load();
    assert_eq!(settings.font_size, Settings::default().font_size);
    assert!(settings.install_id.as_deref().is_some_and(|id| id != "old"));
    assert!(!config.join("mine.txt").exists());
    assert!(config.join("settings.json").is_file());
    assert!(config.join("boxxyclaw/BLACKLIST.md").is_file());
    assert!(
        config
            .join("boxxyclaw/skills/boxxy-self-dev/SKILL.md")
            .is_file()
    );
}

#[test]
fn recorded_keys_become_the_shortcut_and_do_not_run_the_old_one() {
    let _serial = LIVE_GLOBAL_STATE_LOCK
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let mut rt = open_preferences("record-shortcut");
    boxxy_keybindings::reset_all();
    let press = |rt: &mut Runtime<BootstrapState>, key: Key, mods: Mods| {
        rt.key(KeyEvent { key, mods });
        rt.frame(1.0 / 60.0);
        rt.frame(0.5);
    };
    let click = |rt: &mut Runtime<BootstrapState>, key: &str| {
        let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no {key}"));
        rt.pointer_down(x, y);
        rt.pointer_up(x, y);
        rt.frame(1.0 / 60.0);
        rt.frame(0.5);
    };
    let ctrl_shift = Mods {
        ctrl: true,
        shift: true,
        ..Mods::NONE
    };
    let label = |id| keymap().primary_human_label(id);

    // The shortcut that closes Preferences can be recorded like any other.
    click(&mut rt, "pref-cat-shortcuts");
    click(&mut rt, "pref-sc-new-window");
    press(&mut rt, Key::Text("a".into()), Mods::NONE);
    press(&mut rt, Key::Command(','), Mods::CTRL);
    press(&mut rt, Key::Command('Y'), ctrl_shift);
    assert!(rt.state.live.prefs.borrow().is_open());
    press(&mut rt, Key::Enter, Mods::NONE);
    assert_eq!(
        label(ShortcutId::NewWindow).as_deref(),
        Some("Ctrl+Shift+Y")
    );

    // Tab goes to the buttons, where Enter presses them.
    click(&mut rt, "pref-sc-new-window");
    press(&mut rt, Key::Tab, Mods::NONE);
    press(&mut rt, Key::Enter, Mods::NONE);
    assert_eq!(label(ShortcutId::NewWindow), None);

    // Escape goes back to the list first, then empties the filter, then closes.
    press(&mut rt, Key::Escape, Mods::NONE);
    assert!(rt.find("pref-shortcut-recorder").is_none());
    click(&mut rt, "pref-shortcut-search");
    press(&mut rt, Key::Text("z".into()), Mods::NONE);
    assert_eq!(rt.state.live_prefs_controls.shortcut_search.text, "z");
    press(&mut rt, Key::Escape, Mods::NONE);
    assert_eq!(rt.state.live_prefs_controls.shortcut_search.text, "");
    assert!(rt.state.live.prefs.borrow().is_open());
    press(&mut rt, Key::Escape, Mods::NONE);
    assert!(!rt.state.live.prefs.borrow().is_open());
    boxxy_keybindings::reset_all();
}
