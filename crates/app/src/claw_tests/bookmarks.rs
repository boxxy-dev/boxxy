//! The Bookmarks page of the sidebar.

use boxxy_bookmarks::BookmarksManager;
use boxxy_models::{ModelProvider, OpenAiCompatibleEndpoint};
use boxxy_settings::Settings;
use scenario_runner::{MockLlmServer, MockStep, TurnGate};
use uuid::Uuid;

use super::*;

/// Deletes the bookmarks of a test, which share one cache with the other tests.
pub(super) struct Saved(Vec<Uuid>);

impl Drop for Saved {
    fn drop(&mut self) {
        for id in &self.0 {
            let _ = BookmarksManager::delete(*id);
        }
    }
}

fn script_file(id: Uuid) -> std::path::PathBuf {
    let bookmark = BookmarksManager::list().into_iter().find(|b| b.id == id);
    boxxy_sys_utils::get_config_dir()
        .join("bookmarks")
        .join(bookmark.expect("bookmark").filename)
}

fn order() -> Vec<Uuid> {
    BookmarksManager::list().iter().map(|b| b.id).collect()
}

/// The page with these bookmarks on it.
pub(super) fn page(instance: &str, bookmarks: &[(&str, &str)]) -> (Harness, Saved) {
    let mut h = Harness::new(instance);
    h.clear_pty();
    let ids = bookmarks
        .iter()
        .map(|(name, script)| BookmarksManager::add((*name).into(), (*script).into()))
        .map(|b| b.expect("saved").id)
        .collect();
    let saved = Saved(ids);
    {
        let mut win = h.rt.state.live.window.borrow_mut();
        win.sidebar_open = true;
        win.sidebar_tab = SidebarTab::Bookmarks;
    }
    h.rt.state.live.watch_bookmarks();
    let last = format!("bm-row-{}", saved.0[saved.0.len() - 1]);
    h.wait_until("bookmarks are listed", |h| h.has(&last));
    (h, saved)
}

impl Harness {
    fn choose(&mut self, id: Uuid, item: &str) {
        self.press(&format!("bm-menu-{id}"));
        self.press(item);
    }

    /// Drags a bookmark's handle by this far and lets go.
    fn drag(&mut self, id: Uuid, dx: f32, dy: f32) {
        self.wait(0.4);
        let (x, y) = self.rt.find(&format!("bm-drag-{id}")).expect("handle");
        self.rt.pointer_down(x, y);
        for step in 1..=4 {
            let part = step as f32 / 4.0;
            self.rt.pointer_move(x + dx * part, y + dy * part);
            self.frame();
        }
        self.rt.pointer_up(x + dx, y + dy);
        self.frame();
    }
}

#[test]
fn a_click_asks_before_running_and_the_search_filters() {
    let _serial = serial();
    let (mut h, saved) = page(
        "bm-run",
        &[("Ship It", "echo {{{env}}}\n"), ("Tail", "journalctl -f\n")],
    );
    let (ship, tail) = (saved.0[0], saved.0[1]);
    assert!(h.has(&format!("bm-badge-{ship}")) && !h.has(&format!("bm-badge-{tail}")));

    // By the text of the script. The shell hears none of it.
    h.press("bookmarks-search");
    h.type_str("JOURNAL");
    assert!(h.has(&format!("bm-row-{tail}")) && !h.has(&format!("bm-row-{ship}")));
    h.type_str("zz");
    assert!(h.shows("No matching bookmarks"));
    h.key(Key::Escape, PLAIN);
    h.frame();
    assert!(h.has(&format!("bm-row-{ship}")));
    h.assert_pty_silent();

    h.press(&format!("bm-run-{ship}"));
    assert!(h.overlay_is_bookmark());
    h.assert_pty_silent();
}

#[test]
fn the_menu_renames_copies_and_deletes() {
    let _serial = serial();
    let (mut h, saved) = page("bm-menu", &[("Old.py", "print(1)\n"), ("Other", "true\n")]);
    let id = saved.0[0];

    h.choose(id, "bm-menu-rename");
    h.type_str("New Name");
    h.key(Key::Enter, PLAIN);
    h.wait_until("the name shows", |h| h.shows("New Name"));
    assert!(!h.has("bm-menu"));
    let file = script_file(id);
    assert!(file.ends_with("New_Name.py"), "{file:?}");
    assert_eq!(
        std::fs::read_to_string(&file).expect("script"),
        "print(1)\n"
    );
    assert!(!file.with_file_name("Old.py").exists());

    h.choose(id, "bm-menu-copy");
    assert_eq!(
        h.rt.take_copy_request().expect("copy").content().text(),
        "print(1)\n"
    );
    assert!(h.shows("Script copied"));

    // Escape closes the menu, also over an open drawer.
    h.open_drawer();
    h.press(&format!("bm-menu-{id}"));
    h.key(Key::Escape, PLAIN);
    h.wait(0.3);
    assert!(!h.has("bm-menu"));
    h.assert_drawer_open(true);

    h.choose(id, "bm-menu-delete");
    h.key(Key::Text("x".into()), PLAIN);
    h.key(Key::Escape, PLAIN);
    h.wait(0.3);
    assert!(!h.has("bm-delete-card") && file.exists());
    h.choose(id, "bm-menu-delete");
    h.press("bm-delete-cancel");
    assert!(file.exists());
    h.choose(id, "bm-menu-delete");
    h.press("bm-delete-confirm");
    h.wait_until("it is gone", |h| !h.has(&format!("bm-row-{id}")));
    assert!(!file.exists());
    h.assert_pty_silent();
}

#[test]
fn dragging_saves_the_order_unless_it_ends_outside() {
    let _serial = serial();
    let (mut h, saved) = page("bm-drag", &[("A", "a"), ("B", "b"), ("C", "c")]);
    let [a, b, c] = saved.0[..] else { panic!() };

    h.drag(a, 0.0, 84.0);
    h.wait_until("the order is saved", |_| order() == [b, c, a]);
    let index = script_file(a).with_file_name("bookmarks.json");
    let index: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(index).expect("index")).expect("json");
    assert_eq!(index["order"], serde_json::json!([b, c, a]));
    let top = |h: &Harness, id| h.rt.find(&format!("bm-row-{id}")).expect("row").1;
    h.wait_until("the rows moved", |h| {
        top(h, b) < top(h, c) && top(h, c) < top(h, a)
    });

    h.drag(b, 600.0, 84.0);
    h.drag(b, 0.0, 400.0);
    std::thread::sleep(std::time::Duration::from_millis(50));
    h.wait(0.3);
    assert_eq!(order(), [b, c, a]);
    assert!(
        h.rt.state
            .live
            .window
            .borrow()
            .bookmarks_sidebar
            .drag
            .is_none()
    );

    // At rest the page draws nothing.
    h.wait(2.0);
    assert!(!h.rt.animating());
}

#[test]
fn a_new_tab_asks_once_its_shell_runs() {
    let _serial = serial();
    let (mut h, saved) = page("bm-tab", &[("Ship It", "echo {{{env}}}\n")]);
    let first = h.pane_id();
    h.choose(saved.0[0], "bm-menu-new-tab");
    let second = h.pane_id();
    assert_ne!(first, second);
    let live = h.rt.state.live.clone();
    let waits = |h: &Harness| h.rt.state.live.waiting_bookmarks.borrow().len();
    assert_eq!(waits(&h), 1);
    live.offer_waiting_bookmark(&first);
    assert_eq!(waits(&h), 1, "another pane's shell does not count");
    live.offer_waiting_bookmark(&second);
    h.frame();
    assert_eq!(waits(&h), 0);
    assert!(h.overlay_is_bookmark());
}

#[test]
fn a_missing_script_cannot_run_and_failed_saves_are_reported() {
    let _serial = serial();
    let (mut h, saved) = page("bm-missing", &[("Lost", "true\n"), ("Kept", "true\n")]);
    let id = saved.0[1];

    // The index cannot be written while a folder is in the way.
    let file = script_file(id);
    let blocker = file.with_file_name("bookmarks.json.tmp");
    std::fs::create_dir(&blocker).expect("blocker");
    h.choose(id, "bm-menu-rename");
    h.type_str("Changed");
    h.key(Key::Enter, PLAIN);
    h.wait_until("the failure shows", |h| {
        h.shows("Could not rename the bookmark")
    });
    std::fs::remove_dir(&blocker).expect("unblock");
    assert!(file.exists(), "the script is back under its name");
    h.wait(0.4);
    assert!(h.shows("Kept") && !h.shows("Changed"));

    // The list as it loads when the file is gone.
    {
        let mut win = h.rt.state.live.window.borrow_mut();
        let page = &mut win.bookmarks_sidebar;
        let mut entries = page.entries().to_vec();
        entries[0].script = None;
        page.set_entries(entries);
    }
    let lost = saved.0[0];
    h.press(&format!("bm-run-{lost}"));
    assert!(!h.has("terminal-overlay"));
    h.choose(lost, "bm-menu-copy");
    assert!(h.rt.take_copy_request().is_none());
}

#[test]
fn a_long_list_scrolls() {
    let _serial = serial();
    let names: Vec<String> = (0..30).map(|i| format!("Job {i}")).collect();
    let list: Vec<_> = names.iter().map(|n| (n.as_str(), "true\n")).collect();
    let (mut h, saved) = page("bm-long", &list);
    let y = |h: &Harness| {
        h.rt.find(&format!("bm-row-{}", saved.0[29]))
            .expect("row")
            .1
    };
    assert!(y(&h) > 600.0);
    h.rt.wheel(150.0, 300.0, -4000.0);
    h.wait(1.0);
    assert!(y(&h) < 560.0, "{}", y(&h));
}

impl Harness {
    fn editor(&self) -> &boxxy_bookmarks::BookmarkEditorState {
        self.rt.state.live_bookmark_editor.as_ref().expect("editor")
    }

    fn editor_open(&self) -> bool {
        let open = self.rt.state.live_bookmark_editor.is_some();
        assert_eq!(
            open,
            self.rt.state.live.window.borrow().bookmark_editor_open
        );
        open
    }

    fn select_all(&mut self) {
        self.key(
            Key::Text("a".into()),
            Mods {
                ctrl: true,
                ..PLAIN
            },
        );
    }
}

#[test]
fn a_bookmark_is_created_and_edited() {
    let _serial = serial();
    let (mut h, mut saved) = page("bm-edit", &[("Old.py", "print(1)\nprint(2)\n")]);
    let old = saved.0[0];

    // A new one starts in its name field, and needs only a name.
    h.press("bookmarks-new");
    h.wait_until("the editor opens", |h| h.editor_open());
    h.wait(0.3);
    h.press("bm-editor-save");
    assert!(h.editor_open());
    h.type_str("Fresh");
    assert_eq!(h.editor().name.text, "Fresh");
    h.press("bm-editor-script");
    h.type_str("ls");
    h.key(Key::Enter, PLAIN);
    h.type_str("pwd");
    h.press("bm-editor-save");
    h.wait_until("it is saved", |h| !h.editor_open());
    h.wait_until("it is listed", |h| h.shows("Fresh"));
    let new = *order().last().expect("bookmark");
    saved.0.push(new);
    assert_eq!(
        std::fs::read_to_string(script_file(new)).expect("script"),
        "ls\npwd"
    );

    // Edits go where the caret is.
    h.choose(old, "bm-menu-edit");
    h.wait_until("the editor opens", |h| h.editor_open());
    h.wait(0.3);
    h.type_str("# ");
    h.key(Key::Down, PLAIN);
    h.type_str("xy");
    h.key(Key::Backspace, PLAIN);
    let text = h.editor().script.text.to_string();
    assert_eq!(text, "# print(1)\nprxint(2)\n");
    h.press("bm-editor-name");
    h.select_all();
    h.type_str("Newer");
    h.press("bm-editor-save");
    h.wait_until("it is saved", |h| !h.editor_open());
    h.wait_until("it is listed", |h| h.shows("Newer"));
    let file = script_file(old);
    assert!(file.ends_with("Newer.py"), "{file:?}");
    assert_eq!(std::fs::read_to_string(file).expect("script"), text);
    h.assert_pty_silent();
}

#[test]
fn unsaved_edits_survive_escape_closing_and_failed_saves() {
    let _serial = serial();
    let (mut h, saved) = page("bm-unsaved", &[("Kept", "true\n")]);
    let id = saved.0[0];
    h.open_drawer();
    h.choose(id, "bm-menu-edit");
    h.wait_until("the editor opens", |h| h.editor_open());
    h.wait(0.3);
    h.type_str("x");

    h.key(Key::Escape, PLAIN);
    h.wait(0.3);
    assert!(h.editor().is_asking_discard());
    h.key(Key::Escape, PLAIN);
    h.wait(0.3);
    assert!(h.editor_open() && !h.editor().is_asking_discard());
    assert_eq!(h.editor().script.text, "xtrue\n");

    let _ = h.rt.take_shell_request();
    h.rt.update(|s, tx| {
        assert!(
            s.live
                .keeps_window_for_bookmark(&mut s.live_bookmark_editor, tx)
        );
    });
    h.wait(0.3);
    assert!(h.editor().is_asking_discard());
    h.press("bm-discard-keep");
    h.wait(0.3);

    // The user's zoom shortcuts change the script's size, not the terminal's.
    let size = h.editor().font_pt();
    let ctrl = Mods {
        ctrl: true,
        ..PLAIN
    };
    h.key(Key::Text("-".into()), ctrl);
    h.wait_until("it is smaller", |h| h.editor().font_pt() == size - 1.0);
    h.key(Key::Text("0".into()), ctrl);
    h.wait_until("it is reset", |h| h.editor().font_pt() == size);

    let blocker = script_file(id).with_file_name("bookmarks.json.tmp");
    std::fs::create_dir(&blocker).expect("blocker");
    h.press("bm-editor-save");
    h.wait_until("the failure shows", |h| h.has("bm-editor-error"));
    assert_eq!(h.editor().script.text, "xtrue\n");
    std::fs::remove_dir(&blocker).expect("unblock");
    let on_disk = std::fs::read_to_string(script_file(id)).expect("script");
    assert_eq!(on_disk, "true\n", "the old script is back");

    h.press("bm-editor-cancel");
    h.press("bm-discard-confirm");
    assert!(!h.editor_open());
    h.assert_drawer_open(true);
    h.assert_pty_silent();

    // At rest the editor draws nothing but its caret.
    h.choose(id, "bm-menu-edit");
    h.wait_until("the editor opens", |h| h.editor_open());
    h.wait(2.0);
    assert!(!h.rt.animating());
    h.key(Key::Escape, PLAIN);
    h.wait(0.3);
    assert!(!h.editor_open(), "nothing to ask about");
}

/// A model that answers with these steps, set as the Claw model until dropped.
struct Model(MockLlmServer);

impl Model {
    fn new(steps: impl IntoIterator<Item = MockStep>) -> Self {
        let server = boxxy_sys_utils::runtime()
            .block_on(MockLlmServer::start())
            .expect("server");
        server.push_steps(steps);
        let mut endpoint = OpenAiCompatibleEndpoint::preset_local_server();
        endpoint.name = "Mock".into();
        endpoint.base_url = server.base_url();
        let _ = Settings::update(|s| {
            s.openai_compatible_endpoints = vec![endpoint.clone()];
            s.claw_model = Some(ModelProvider::OpenAiCompatible {
                provider_name: "Mock".into(),
                model_id: "mock-claw-model".into(),
                thinking: None,
            });
        });
        Self(server)
    }
}

impl Drop for Model {
    fn drop(&mut self) {
        let _ = Settings::update(|s| {
            s.openai_compatible_endpoints.clear();
            s.claw_model = None;
        });
    }
}

impl Harness {
    fn open_new_editor(&mut self) {
        self.press("bookmarks-new");
        self.wait_until("the editor opens", |h| h.editor_open());
        self.wait(0.3);
    }

    fn generate(&mut self, prompt: &str) {
        if !self.has("bm-ai-popover") {
            self.press("bm-editor-ai");
            self.wait(0.3);
        }
        self.type_str(prompt);
        self.press("bm-ai-submit");
    }
}

#[test]
fn a_script_is_generated_and_errors_can_be_retried() {
    let _serial = serial();
    let (mut h, _saved) = page("bm-generate", &[("A", "a")]);
    let model = Model::new([
        MockStep::http_error(400, "quota used up"),
        MockStep::text("```python\n#!/usr/bin/env python3\nprint(\"{{{who}}}\")\n```"),
    ]);
    h.open_new_editor();
    h.press("bm-editor-script");
    h.type_str("mine");

    h.generate("greet");
    h.wait_until("the error shows", |h| h.has("bm-ai-error"));
    assert_eq!(h.editor().script.text, "mine");

    h.press("bm-ai-submit");
    h.wait_until("the script arrives", |h| !h.editor().is_generating());
    h.wait(0.3);
    assert!(!h.has("bm-ai-popover"));
    let script = "#!/usr/bin/env python3\nprint(\"{{{who}}}\")";
    assert_eq!(h.editor().script.text, script);
    assert_eq!(h.editor().name.text, "custom_script.py");
    assert_eq!(h.editor().placeholders(), ["who"]);
    let requests = model.0.main_requests();
    assert!(requests[0].system_prompt_text().contains("new bookmark"));
    assert!(requests[1].conversation_text().contains("greet"));

    // Undo brings back what was there.
    h.press("bm-editor-script");
    h.key(
        Key::Text("z".into()),
        Mods {
            ctrl: true,
            ..PLAIN
        },
    );
    assert_eq!(h.editor().script.text, "mine");
    h.wait(2.0);
    assert!(!h.rt.animating());
    h.assert_pty_silent();
}

#[test]
fn a_late_script_does_not_reach_another_editor() {
    let _serial = serial();
    let (mut h, _saved) = page("bm-late", &[("A", "a")]);
    let gate = TurnGate::new();
    let model = Model::new([MockStep::gated(gate.clone(), MockStep::text("late"))]);
    h.open_new_editor();
    h.generate("x");
    boxxy_sys_utils::runtime().block_on(gate.wait_entered());
    h.key(Key::Escape, PLAIN);
    h.wait(0.3);
    assert!(!h.has("bm-ai-popover") && h.editor_open());
    h.key(Key::Escape, PLAIN);
    h.wait(0.3);
    assert!(!h.editor_open());

    h.open_new_editor();
    gate.release();
    for _ in 0..20 {
        std::thread::sleep(std::time::Duration::from_millis(10));
        h.frame();
    }
    assert_eq!(model.0.main_requests().len(), 1);
    assert_eq!(h.editor().script.text, "");
    assert!(!h.editor().is_generating());
}
