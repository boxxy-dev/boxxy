//! `@`, `:` and `/` completion, the commands, and recalling sent messages.

use boxxy_settings::Settings;

use super::composer::messages;
use super::*;

impl Harness {
    fn suggestions(&self) -> Vec<String> {
        self.msgbar(|m| {
            let list = &m.autocomplete;
            let items = list.items.iter().filter(|_| list.open);
            items.map(|i| i.label.clone()).collect()
        })
    }

    /// Runs frames until the suggestions satisfy `done`.
    fn wait_for_suggestions(&mut self, done: impl Fn(&[String]) -> bool) {
        for _ in 0..400 {
            self.frame();
            if done(&self.suggestions()) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("suggestions are {:?}", self.suggestions());
    }

    fn run(&mut self, command: &str) {
        self.type_str(command);
        // With the suggestions open, Enter accepts the command and runs it.
        self.key(Key::Enter, PLAIN);
        self.frame();
        assert_eq!(self.text(), "", "{command}");
    }
}

#[test]
fn files_of_the_folder_are_suggested_and_sent_as_text() {
    let _serial = serial();
    let mut h = Harness::new("claw-at-files");
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::create_dir(dir.path().join("src")).expect("mkdir");
    for n in 0..20 {
        std::fs::write(dir.path().join(format!("src/file{n:02}.rs")), "x").expect("write");
    }
    h.set_cwd(dir.path());
    h.open_drawer();
    h.type_str("read @file");
    h.wait_for_suggestions(|s| s.len() == 20);
    let key = boxxy_claw_widget::completions_key(&h.pane_id());
    h.frame();
    assert!(h.rt.find(&key).is_some(), "the list shows");

    // The highlighted row scrolls into view.
    let visible = |h: &Harness, index| {
        let scroll = boxxy_core_widgets::autocomplete_scroll_key(&key);
        let row = boxxy_core_widgets::autocomplete_row_key(&key, index);
        let elements = h.rt.elements();
        let rect = |key: &str| {
            let found = elements.iter().find(|e| e.key.as_deref() == Some(key));
            found.map(|e| e.rect)
        };
        let (Some(list), Some(row)) = (rect(&scroll), rect(&row)) else {
            return false;
        };
        row[1] >= list[1] - 1.0 && row[1] + row[3] <= list[1] + list[3] + 1.0
    };
    assert!(visible(&h, 0) && !visible(&h, 19));
    h.key(Key::Up, PLAIN);
    h.wait(0.5);
    assert!(visible(&h, 19));
    h.key(Key::Down, PLAIN);
    h.wait(0.5);
    assert!(visible(&h, 0));

    h.key(Key::Enter, PLAIN);
    assert_eq!(h.text(), "read @src/file00.rs ");
    h.type_str("please");
    h.key(Key::Enter, PLAIN);
    let sent = h.connect();
    let [ClawMessage::ClawQuery { query, .. }] = &messages(&sent)[..] else {
        panic!("one query");
    };
    assert_eq!(query, "read @src/file00.rs please");
    h.assert_pty_silent();
}

#[test]
fn a_click_accepts_a_suggestion_and_escape_closes_only_the_list() {
    let _serial = serial();
    let mut h = Harness::new("claw-click-suggestion");
    let (catalog, claims) = demo_characters();
    update_caches(catalog, claims, 1);
    h.open_drawer();
    h.type_str("ask :");
    assert!(!h.suggestions().is_empty());
    h.key(Key::Escape, PLAIN);
    assert!(h.suggestions().is_empty());
    h.assert_drawer_open(true);
    h.type_str("l");
    assert!(!h.suggestions().is_empty());
    h.frame();
    let key = boxxy_claw_widget::completions_key(&h.pane_id());
    h.click(&boxxy_core_widgets::autocomplete_row_key(&key, 0));
    assert!(h.text().starts_with("ask :") && h.text().ends_with(' '));
    assert!(h.suggestions().is_empty());
    // Typing goes on in the composer.
    h.type_str("hi");
    assert!(h.text().ends_with(" hi"));
    update_caches(Vec::new(), Vec::new(), 2);
    h.assert_pty_silent();
}

#[test]
fn commands_run_from_the_composer() {
    let _serial = serial();
    let mut h = Harness::new("claw-commands");
    h.open_drawer();
    for command in ["/stop", "/undo", "/sleep", "/pin", "/clear", "/exit"] {
        // Disabled in the list, so Enter sends what was typed.
        h.run(command);
        assert!(h.opened.borrow().is_empty(), "{command}");
    }
    h.assert_drawer_open(true);

    let code = Settings::load().always_show_code_blocks;
    h.run("/code");
    assert_ne!(Settings::load().always_show_code_blocks, code);
    assert_ne!(boxxy_viewer::always_expand_code_blocks(), code);
    h.run("/code");
    assert_eq!(boxxy_viewer::always_expand_code_blocks(), code);

    let web = h.msgbar(|m| m.is_web_search);
    h.run("/web");
    assert_ne!(h.msgbar(|m| m.is_web_search), web);

    h.type_str("/debate tabs or spaces");
    h.key(Key::Enter, PLAIN);
    assert_eq!(h.opened.borrow().len(), 1);
    let sent = h.connect();
    let _ = messages(&sent);
    h.run("/sleep");
    h.run("/pin");
    h.run("/undo");
    let sent = messages(&sent);
    assert!(matches!(
        sent[..],
        [
            ClawMessage::SleepToggle(true),
            ClawMessage::TogglePin(true),
            ClawMessage::ClawQuery { .. }
        ]
    ));

    h.type_str("/etc/hosts");
    assert!(h.suggestions().is_empty());
    for _ in 0.."/etc/hosts".len() {
        h.key(Key::Backspace, PLAIN);
    }
    h.run("/exit");
    h.assert_drawer_open(false);
    h.assert_pty_silent();
}

#[test]
fn models_and_store_open_their_dialogs() {
    let _serial = serial();
    let mut h = Harness::new("claw-command-dialogs");
    h.open_drawer();
    h.run("/models");
    assert!(h.rt.state.live_model_selector.is_open());
    h.rt.update(|s, _| s.live_model_selector.close());
    h.wait(0.3);
    h.run("/store");
    assert!(h.rt.state.live.window.borrow().store_dialog.is_open());
}

#[test]
fn up_and_down_recall_messages_from_the_edges_only() {
    let _serial = serial();
    let mut h = Harness::new("claw-history");
    h.open_drawer();
    h.rt.paste("one\ntwo");
    h.type_str("look");
    h.key(Key::Enter, PLAIN);
    let _sent = h.connect();
    h.type_str("draft");
    h.key(Key::Enter, SHIFT);
    h.type_str("more");
    // From the last line Up only moves the caret.
    h.key(Key::Up, PLAIN);
    assert_eq!(h.text(), "draft\nmore");
    h.key(Key::Up, PLAIN);
    assert_eq!(h.text(), "[Pasted ~2 lines] look");
    let id = h.pane_id();
    let pills =
        h.rt.state
            .live_claw
            .get(&id)
            .expect("composer")
            .composer
            .pills()
            .count();
    assert_eq!(pills, 1);
    h.key(Key::Down, PLAIN);
    assert_eq!(h.text(), "draft\nmore");
}
