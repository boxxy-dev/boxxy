//! The Command Palette in the live app.

use boxxy_bookmarks::BookmarksManager;
use boxxy_command_palette::{PREFERENCES_CATEGORIES, builtin_commands};
use boxxy_preferences::PreferencesCategory;
use boxxy_settings::Settings;
use boxxy_window::ToastKind;
use rune::ClipboardContent;

use super::*;
use crate::live_palette::PaletteRoute;

const CTRL_SHIFT: Mods = Mods {
    ctrl: true,
    shift: true,
    ..Mods::NONE
};

impl Harness {
    fn open_palette(&mut self) {
        self.key(Key::Text("p".into()), CTRL_SHIFT);
        self.frame();
        assert!(self.rt.state.live_palette.open);
    }

    fn query(&self) -> &str {
        &self.rt.state.live_palette.query_edit.text
    }

    fn choice(&self) -> String {
        let item = self.rt.state.live_palette.selected_item();
        item.map_or_default(|i| i.title.clone())
    }

    fn is_on_screen(&self, title: &str) -> bool {
        let elements = self.rt.elements();
        let list = elements
            .iter()
            .find(|e| e.key.as_deref() == Some("cmd-palette-scroll"))
            .expect("list")
            .rect;
        elements.iter().any(|e| {
            e.text.as_deref() == Some(title)
                && e.rect[1] >= list[1]
                && e.rect[1] + e.rect[3] <= list[1] + list[3]
        })
    }

    /// Picks a command in the palette with a click.
    pub(super) fn run_command(&mut self, action: &str, parameter: Option<&str>) {
        let item = builtin_commands()
            .into_iter()
            .find(|c| c.action == action && c.parameter.as_deref() == parameter)
            .expect("command");
        self.open_palette();
        self.type_str(&item.title);
        self.wait(0.4);
        let (x, y) = self.rt.find(&item.row_key()).expect("row");
        self.rt.pointer_down(x, y);
        self.rt.pointer_up(x, y);
        self.frame();
        self.frame();
        assert!(!self.rt.state.live_palette.open, "{action} closes it");
    }

    /// Runs frames until `done`, for work that finishes on another thread.
    fn until(&mut self, done: impl Fn(&Self) -> bool) -> bool {
        for _ in 0..200 {
            self.frame();
            if done(self) {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        false
    }

    /// Whether the open palette gets to list (or drop) a command with this title.
    fn lists(&mut self, title: &str, listed: bool) -> bool {
        self.until(|h| {
            let palette = &h.rt.state.live_palette;
            let mut shown = (0..palette.visible_count()).filter_map(|i| palette.visible_item(i));
            shown.any(|item| item.title == title) == listed
        })
    }

    pub(super) fn overlay_is_bookmark(&self) -> bool {
        matches!(
            self.overlay_state(),
            OverlayState::Action(boxxy_claw_widget::Proposal::Bookmark { .. })
        )
    }

    fn switch_toasts(&self) -> Vec<String> {
        let win = self.rt.state.live.window.borrow();
        let toasts = win.toast_region.queue.iter();
        toasts
            .filter_map(|t| match &t.kind {
                ToastKind::Info { title, .. } if t.dedup_key.as_deref() == Some("switch") => {
                    Some(title.clone())
                }
                _ => None,
            })
            .collect()
    }

    pub(super) fn clear_pty(&mut self) {
        std::thread::sleep(std::time::Duration::from_millis(30));
        let _ = self.pty.read(&mut [0u8; 4096]);
    }

    fn sidebar(&self) -> (bool, SidebarTab) {
        let win = self.rt.state.live.window.borrow();
        (win.sidebar_open, win.sidebar_tab)
    }
}

#[test]
fn typing_and_arrow_keys_drive_the_palette() {
    let _serial = serial();
    let mut h = Harness::new("palette-keys");
    h.clear_pty();
    h.open_palette();
    assert_eq!(h.choice(), "New Window");

    // Editing in the middle of the query.
    h.type_str("prefernces");
    for _ in 0..4 {
        h.key(Key::Left, PLAIN);
    }
    h.type_str("e");
    assert_eq!(h.query(), "preferences");
    assert_eq!(h.choice(), "Preferences");
    h.key(Key::Down, PLAIN);
    assert_ne!(h.choice(), "Preferences");
    assert_eq!(h.query(), "preferences");

    // A new query starts at the first result again.
    h.key(Key::Text("a".into()), CTRL);
    h.key(Key::Backspace, PLAIN);
    assert_eq!(h.query(), "");
    assert_eq!(h.choice(), "New Window");

    // Up wraps to the end, which scrolls into view.
    let last = {
        let palette = &h.rt.state.live_palette;
        let item = palette.visible_item(palette.visible_count() - 1);
        item.expect("command").title.clone()
    };
    let last = last.as_str();
    assert!(!h.is_on_screen(last));
    h.key(Key::Up, PLAIN);
    h.wait(1.0);
    assert_eq!(h.choice(), last);
    assert!(h.is_on_screen(last));
    h.key(Key::Down, PLAIN);
    h.wait(1.0);
    assert!(h.is_on_screen("New Window"));
    h.key(Key::PageUp, PLAIN);
    assert_eq!(h.choice(), "New Window");
    h.key(Key::PageDown, PLAIN);
    assert_eq!(h.choice(), "Previous Tab");

    // Typing after scrolling goes back to the top.
    h.key(Key::Up, PLAIN);
    for _ in 0..6 {
        h.key(Key::PageDown, PLAIN);
    }
    h.wait(1.0);
    h.type_str("w");
    h.wait(1.0);
    let first = h.choice();
    assert!(h.is_on_screen(&first));
    h.key(Key::Backspace, PLAIN);

    h.type_str("claw sidebar");
    h.key(Key::Enter, PLAIN);
    assert!(!h.rt.state.live_palette.open);
    assert_eq!(h.sidebar(), (true, SidebarTab::Claw));
    h.assert_pty_silent();

    // The next keys are the terminal's.
    h.type_str("x");
    std::thread::sleep(std::time::Duration::from_millis(30));
    let mut buf = [0u8; 16];
    let n = h.pty.read(&mut buf).expect("PTY input");
    assert_eq!(&buf[..n], b"x");
}

#[test]
fn it_closes_with_escape_its_shortcut_and_a_click_outside() {
    let _serial = serial();
    let mut h = Harness::new("palette-close");
    h.clear_pty();
    h.open_palette();
    h.type_str("zzzzqq");
    h.key(Key::Enter, PLAIN);
    assert!(h.rt.state.live_palette.open, "nothing to run");
    h.key(Key::Escape, PLAIN);
    assert!(!h.rt.state.live_palette.open);

    h.open_palette();
    assert_eq!(h.query(), "", "it opens empty");
    h.key(Key::Text("p".into()), CTRL_SHIFT);
    assert!(!h.rt.state.live_palette.open);

    h.open_palette();
    h.wait(0.4);
    h.rt.pointer_down(20.0, 580.0);
    h.rt.pointer_up(20.0, 580.0);
    h.frame();
    assert!(!h.rt.state.live_palette.open);
    h.assert_pty_silent();

    // An open drawer gets the keyboard back.
    h.wait(0.4);
    h.open_drawer();
    h.type_str("a");
    h.open_palette();
    h.type_str("zz");
    assert_eq!(h.text(), "a");
    h.key(Key::Escape, PLAIN);
    h.frame();
    h.type_str("b");
    assert_eq!(h.text(), "ab");
    h.assert_pty_silent();
}

#[test]
fn it_opens_and_closes_at_once() {
    let _serial = serial();
    let mut h = Harness::new("palette-instant");
    // The card too: inside a layer without a transition it would play its own.
    let opacity = |h: &Harness| {
        let elements = h.rt.elements();
        ["cmd-palette-overlay", "cmd-palette-card"].map(|key| {
            elements
                .iter()
                .find(|e| e.key.as_deref() == Some(key))
                .map(|e| e.opacity)
        })
    };
    h.key(Key::Text("p".into()), CTRL_SHIFT);
    assert_eq!(opacity(&h), [Some(1.0); 2]);
    h.wait(0.5);
    h.key(Key::Escape, PLAIN);
    assert_eq!(opacity(&h), [None; 2]);
}

#[test]
fn every_builtin_command_leads_somewhere() {
    for command in builtin_commands() {
        let route = PaletteRoute::resolve(&command.action, command.parameter.as_deref());
        assert!(route.is_some(), "'{}' does nothing", command.title);
    }
}

#[test]
fn preferences_pages_open_from_the_palette() {
    let _serial = serial();
    let mut h = Harness::new("palette-prefs");
    for page in ["apis", "claw_ui", "about"] {
        h.run_command("win.open-preferences-page", Some(page));
        let category = {
            let prefs = h.rt.state.live.prefs.borrow();
            prefs.inner.as_ref().expect("open").active_category
        };
        assert_eq!(PreferencesCategory::page_name(category), page);
        h.key(Key::Escape, PLAIN);
        assert!(!h.rt.state.live.prefs.borrow().is_open());
    }
}

#[test]
fn switches_are_saved_and_say_what_they_did() {
    let _serial = serial();
    let mut h = Harness::new("palette-switches");
    let before = Settings::load();

    h.run_command("win.toggle-headerbar", None);
    let hidden = !before.hide_headerbar;
    assert_eq!(Settings::load().hide_headerbar, hidden);
    assert!(h.switch_toasts()[0].starts_with("Header bar"));
    h.run_command("win.toggle-shaders", None);
    assert_ne!(Settings::load().enable_shaders, before.enable_shaders);
    assert_eq!(
        h.rt.state.live.window.borrow().hide_headerbar,
        hidden,
        "still switched"
    );
    assert_eq!(h.switch_toasts().len(), 1, "one toast at a time");
    assert!(h.switch_toasts()[0].starts_with("Terminal Shaders"));

    h.run_command("win.toggle-claw-code-blocks", None);
    assert_ne!(
        Settings::load().always_show_code_blocks,
        before.always_show_code_blocks
    );
    h.run_command("win.reload-shaders", None);
    assert_eq!(h.switch_toasts(), ["Reloaded custom shaders"]);
    let _ = Settings::update(|s| *s = (*before).clone());
}

#[test]
fn preferences_lead_to_the_terminal_colors_sidebar() {
    let _serial = serial();
    let mut h = Harness::new("prefs-colors");
    h.run_command("win.open-preferences-page", Some("appearance"));
    h.wait(0.5);
    h.click("pref-terminal-colors-row");
    assert!(!h.rt.state.live.prefs.borrow().is_open());
    assert_eq!(h.sidebar(), (true, SidebarTab::Colors));
}

#[test]
fn sidebars_and_dialogs_open_from_the_palette() {
    let _serial = serial();
    let mut h = Harness::new("palette-dialogs");
    h.run_command("win.claw", None);
    assert_eq!(h.sidebar(), (true, SidebarTab::Claw));
    h.run_command("win.terminal-colors", None);
    h.run_command("win.terminal-colors", None);
    assert_eq!(h.sidebar(), (true, SidebarTab::Colors));
    h.run_command("win.claw", None);
    assert_eq!(h.sidebar(), (true, SidebarTab::Claw));
    h.run_command("win.claw", None);
    assert!(!h.sidebar().0);

    h.run_command("win.asset-updates", None);
    {
        let win = h.rt.state.live.window.borrow();
        let store = win.store_dialog.state().expect("store");
        assert_eq!(store.active_tab, boxxy_store::StoreTab::Updates);
    }
    for _ in 0..50 {
        std::thread::sleep(std::time::Duration::from_millis(10));
        h.frame();
    }
    {
        let win = h.rt.state.live.window.borrow();
        assert!(!win.store_dialog.state().expect("store").updates.checking);
    }
    h.rt.state.live.window.borrow_mut().store_dialog.close();
    h.frame();

    h.run_command("win.welcome", None);
    std::mem::take(&mut h.rt.state.live.window.borrow_mut().welcome_dialog.open)
        .then_some(())
        .expect("welcome");
    h.frame();
    h.run_command("win.whats-new", None);
    std::mem::take(&mut h.rt.state.live.window.borrow_mut().whats_new_dialog.open)
        .then_some(())
        .expect("what's new");
    h.frame();
    h.run_command("win.boxxy-news", None);
    assert!(h.rt.state.live.window.borrow().boxxy_news_dialog.open);
}

#[test]
fn clipboard_files_and_close_requests_reach_the_system() {
    let _serial = serial();
    let mut h = Harness::new("palette-tx");
    h.clear_pty();
    h.run_command("win.paste", None);
    let reads = h.rt.take_clipboard_read_requests();
    assert_eq!(reads.len(), 1);
    assert!(h.rt.complete_clipboard_read(reads[0].id, ClipboardContent::new("pasted")));
    h.frame();
    std::thread::sleep(std::time::Duration::from_millis(30));
    let mut buf = [0u8; 64];
    let n = h.pty.read(&mut buf).expect("PTY input");
    assert!(String::from_utf8_lossy(&buf[..n]).contains("pasted"));

    {
        let mut win = h.rt.state.live.window.borrow_mut();
        let pane = win
            .active_tab_mut()
            .and_then(|t| t.terminal.active_pane_mut())
            .expect("pane");
        pane.view.pointer.last_osc52_text = Some("copied".into());
    }
    h.run_command("win.copy", None);
    assert_eq!(
        h.rt.take_copy_request().expect("copy").content().text(),
        "copied"
    );

    let dir = tempfile::tempdir().expect("tempdir");
    let id = h.pane_id();
    h.rt.state
        .live
        .window
        .borrow_mut()
        .pane_mut(&id)
        .expect("pane")
        .working_dir = Some(dir.path().to_string_lossy().into_owned());
    h.run_command("win.open-in-files", None);
    assert_eq!(h.rt.take_path_requests().len(), 1);

    // The only pane of the only tab takes the window with it.
    let _ = h.rt.take_shell_request();
    h.run_command("win.close-split", None);
    h.close_idle_window();
    assert_eq!(h.rt.take_shell_request(), Some(rune::Shell::Close));
}

#[test]
fn bookmarks_follow_changes_and_ask_before_running() {
    let _serial = serial();
    let mut h = Harness::new("palette-bookmarks");
    h.clear_pty();
    h.rt.state.live.watch_bookmarks();
    h.open_palette();
    let bookmark =
        BookmarksManager::add("Ship It".into(), "echo {{{env}}}\n".into()).expect("saved");
    assert!(h.lists("Bookmark: Ship It", true));

    // The selection survives a reload.
    h.key(Key::Down, PLAIN);
    assert_eq!(h.choice(), "New Tab");
    BookmarksManager::update(bookmark.id, "Ship Now".into(), "echo {{{env}}}\n".into())
        .expect("saved");
    assert!(h.lists("Bookmark: Ship Now", true));
    assert!(h.lists("Bookmark: Ship It", false));
    assert_eq!(h.choice(), "New Tab");

    // It asks for the value and runs nothing by itself.
    h.type_str("ship now");
    assert_eq!(h.choice(), "Bookmark: Ship Now");
    h.key(Key::Enter, PLAIN);
    assert!(h.until(super::Harness::overlay_is_bookmark));
    h.assert_pty_silent();
    h.wait(0.3);
    h.type_str("prod");
    h.assert_pty_silent();
    h.key(Key::Enter, PLAIN);
    let mut typed = String::new();
    for _ in 0..40 {
        h.frame();
        typed += &h.pty_text();
        if typed.ends_with('\r') {
            break;
        }
    }
    let path = typed.trim().trim_matches('\'').to_string();
    assert_eq!(
        std::fs::read_to_string(&path).expect("script"),
        "echo prod\n"
    );
    let _ = std::fs::remove_file(path);

    // A pane that closed while the script was read is left alone.
    let live = h.rt.state.live.clone();
    live.offer_bookmark("no-such-pane", bookmark.id);
    h.frame();
    assert!(!h.overlay_is_bookmark());

    // Deleted between listing and running.
    h.open_palette();
    h.type_str("ship now");
    let command =
        h.rt.state
            .live_palette
            .activate_selected()
            .expect("bookmark");
    BookmarksManager::delete(bookmark.id).expect("deleted");
    assert!(h.lists("Bookmark: Ship Now", false));
    let route = PaletteRoute::resolve(&command.action, command.parameter.as_deref());
    assert_eq!(route, Some(PaletteRoute::Bookmark(bookmark.id)));
    h.rt.state.live.run_bookmark(bookmark.id);
    assert!(h.until(|h| h.shows("script is gone")));
}

#[test]
fn preferences_pages_match_the_dialog() {
    let listed = PREFERENCES_CATEGORIES.map(|c| (c.page_name, c.title));
    let pages = PreferencesCategory::ALL.map(|c| (c.page_name(), c.title()));
    assert_eq!(listed, pages);
}

#[test]
fn an_open_palette_rests() {
    let _serial = serial();
    let mut h = Harness::new("palette-rest");
    h.open_palette();
    h.wait(2.0);
    assert!(!h.rt.animating(), "at rest");
}
