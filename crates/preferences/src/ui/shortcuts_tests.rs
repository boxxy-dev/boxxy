use super::tests::{click, dialog_of_height, type_text};
use super::*;
use boxxy_keybindings::{Chord, ShortcutId, keymap};
use rune::Runtime;
use serial_test::serial;

/// The Shortcuts page with default shortcuts, away from the user's own `keybindings.toml`.
fn shortcuts() -> Runtime<PreferencesDialogHost> {
    boxxy_sys_utils::configure_dev_options(boxxy_sys_utils::CliDevOverrides {
        dev: true,
        ephemeral: true,
        instance: Some("shortcuts-test".to_string()),
        ..Default::default()
    });
    assert_ne!(
        boxxy_sys_utils::get_config_dir(),
        boxxy_sys_utils::get_stable_config_dir()
    );
    boxxy_keybindings::reset_all();
    let mut host = PreferencesDialogHost::new();
    host.open(Settings::default(), Some("shortcuts"), Vec::new());
    dialog_of_height(host, 4000.0)
}

fn press(rt: &mut Runtime<PreferencesDialogHost>, keys: &str) {
    let chord = Chord::parse(keys).unwrap();
    rt.update(|h, _| {
        let state = h.inner.as_deref_mut().unwrap();
        state.record_shortcut_key(chord.key, chord.modifiers);
        h.controls.sync_from_state(state, true);
    });
    rt.frame(1.0 / 60.0);
    rt.frame(0.5);
}

fn state(rt: &Runtime<PreferencesDialogHost>) -> &PreferencesUiState {
    rt.state.inner.as_deref().unwrap()
}

fn keys(id: ShortcutId) -> Vec<String> {
    let km = keymap();
    km.chords_for(id).iter().map(ToString::to_string).collect()
}

fn shows(rt: &Runtime<PreferencesDialogHost>, words: &str) -> bool {
    rt.elements()
        .iter()
        .any(|e| !e.exiting && e.text.as_deref().is_some_and(|t| t.contains(words)))
}

#[test]
#[serial]
fn a_shortcut_can_be_replaced_added_removed_and_reset() {
    let mut rt = shortcuts();
    click(&mut rt, "pref-sc-new-tab", 1.0);
    press(&mut rt, "Ctrl+Shift+N");
    assert!(shows(&rt, "Already used by “New Window”"));
    click(&mut rt, "pref-shortcut-save", 2.0);
    assert_eq!(state(&rt).subpage, PreferencesSubpage::None);
    assert_eq!(keys(ShortcutId::NewTab), ["Ctrl+Shift+N"]);
    assert!(keys(ShortcutId::NewWindow).is_empty());

    click(&mut rt, "pref-sc-new-tab", 3.0);
    press(&mut rt, "F6");
    click(&mut rt, "pref-shortcut-add", 4.0);
    assert_eq!(keys(ShortcutId::NewTab), ["Ctrl+Shift+N", "F6"]);

    click(&mut rt, "pref-sc-new-tab", 5.0);
    click(&mut rt, "pref-shortcut-remove-0", 6.0);
    assert_eq!(keys(ShortcutId::NewTab), ["F6"]);
    click(&mut rt, "pref-shortcut-reset", 7.0);
    assert_eq!(keys(ShortcutId::NewTab), ["Ctrl+Shift+T"]);

    // Backspace first clears what was pressed, then disables the shortcut.
    click(&mut rt, "pref-sc-new-tab", 8.0);
    press(&mut rt, "Ctrl+Y");
    press(&mut rt, "Backspace");
    assert_eq!(state(&rt).shortcut_recorder, ShortcutRecorder::default());
    assert_eq!(keys(ShortcutId::NewTab), ["Ctrl+Shift+T"]);
    press(&mut rt, "Backspace");
    assert!(keys(ShortcutId::NewTab).is_empty());

    click(&mut rt, "pref-reset-all-shortcuts", 9.0);
    assert!(keys(ShortcutId::NewTab).is_empty(), "it asks first");
    click(&mut rt, "pref-confirm-reset-shortcuts-confirm", 10.0);
    assert_eq!(keys(ShortcutId::NewWindow), ["Ctrl+Shift+N"]);
    assert_eq!(keys(ShortcutId::NewTab), ["Ctrl+Shift+T"]);
}

#[test]
#[serial]
fn the_recorder_explains_reserved_keys() {
    let mut rt = shortcuts();
    click(&mut rt, "pref-sc-copy", 1.0);
    press(&mut rt, "x");
    assert_eq!(state(&rt).shortcut_recorder.pending, None);
    assert!(shows(&rt, "needed for typing"));
    press(&mut rt, "Shift+PageUp");
    assert!(shows(&rt, "scroll and select"));
    press(&mut rt, "Super+C");
    assert!(shows(&rt, "Your desktop usually keeps these keys"));

    press(&mut rt, "Ctrl+C");
    assert!(shows(&rt, "SIGINT"));
    click(&mut rt, "pref-shortcut-smart", 2.0);
    assert!(!shows(&rt, "SIGINT"));
    press(&mut rt, "Enter");
    assert_eq!(keys(ShortcutId::Copy), ["performable:Ctrl+C"]);

    // An action that loses its keys to another one leads there.
    click(&mut rt, "pref-sc-prev-prompt", 3.0);
    click(&mut rt, "pref-shortcut-go-swap-up", 4.0);
    assert_eq!(state(&rt).recorded_shortcut(), Some(ShortcutId::SwapUp));
    press(&mut rt, "Esc");
    assert_eq!(state(&rt).subpage, PreferencesSubpage::None);
    boxxy_keybindings::reset_all();
}

#[test]
#[serial]
fn the_filter_finds_shortcuts_by_name_and_keys() {
    let mut rt = shortcuts();
    click(&mut rt, "pref-shortcut-search", 1.0);
    type_text(&mut rt, "ctrl+shift+n");
    assert!(rt.find("pref-sc-new-window").is_some());
    assert!(rt.find("pref-sc-copy").is_none());
    assert!(rt.find("pref-edit-keybindings-toml").is_none());

    // It stays while a shortcut is set, and goes with the page.
    click(&mut rt, "pref-sc-new-window", 2.0);
    click(&mut rt, "pref-shortcut-cancel", 3.0);
    assert!(rt.find("pref-sc-copy").is_none());
    click(&mut rt, "pref-shortcut-search-clear", 4.0);
    assert!(rt.find("pref-sc-copy").is_some());

    click(&mut rt, "pref-shortcut-search", 5.0);
    type_text(&mut rt, "split conflict zzz");
    assert!(shows(&rt, "No shortcuts match"));
    click(&mut rt, "pref-cat-skills", 6.0);
    click(&mut rt, "pref-cat-shortcuts", 7.0);
    assert!(rt.find("pref-sc-copy").is_some());

    // The search of the dialog works alone.
    rt.update(|h, _| {
        let _ = h.apply_action(PreferencesAction::SearchChanged("vi mode".to_string()));
    });
    rt.frame(1.0);
    assert!(rt.find("pref-sc-toggle-vi-mode").is_some());
    assert!(rt.find("pref-sc-new-window").is_none());
    assert!(rt.find("pref-shortcut-search").is_none());
}
