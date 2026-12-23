//! The composer's `+` menu, attachments and the Vibe Mode question.

use std::path::PathBuf;

use boxxy_claw_widget::MsgBarState;
use boxxy_settings::Settings;
use rune::{ClipboardContent, ClipboardImage};

use super::*;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\nrest";

impl Harness {
    pub(super) fn msgbar<R>(&self, f: impl FnOnce(&MsgBarState) -> R) -> R {
        let win = self.rt.state.live.window.borrow();
        let pane = win.pane(&self.pane_id()).expect("pane");
        f(&pane.aux.as_ref().expect("aux").claw_overlay.msgbar)
    }

    pub(super) fn set_cwd(&mut self, cwd: &std::path::Path) {
        let id = self.pane_id();
        let mut win = self.rt.state.live.window.borrow_mut();
        win.pane_mut(&id).expect("pane").working_dir = Some(cwd.to_string_lossy().into_owned());
    }

    /// Runs frames until the composer's text satisfies `done`.
    fn wait_for_text(&mut self, done: impl Fn(&str) -> bool) {
        for _ in 0..200 {
            self.frame();
            if done(&self.text()) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        panic!("composer still says {:?}", self.text());
    }

    /// Answers the last session request, and returns what the app sends to the session.
    pub(super) fn connect(&mut self) -> async_channel::Receiver<Outgoing> {
        let request = self.opened.borrow().last().expect("request").clone();
        let (outbox, sent) = async_channel::unbounded();
        self.send(ClawUpdate::Opened {
            pane_id: request.pane_id,
            attempt: request.attempt,
            result: Ok((
                OpenOutcome::Ready {
                    session_id: "s1".into(),
                    guard: SubscriptionGuard::new(|| {}),
                },
                outbox,
            )),
        });
        sent
    }
}

pub(super) fn messages(sent: &async_channel::Receiver<Outgoing>) -> Vec<ClawMessage> {
    std::iter::from_fn(|| sent.try_recv().ok())
        .map(|out| boxxy_sys_utils::runtime().block_on(out.into_message()))
        .collect()
}

#[test]
fn plus_menu_switches_send_their_messages() {
    let _serial = serial();
    let mut h = Harness::new("claw-plus");
    h.open_drawer();
    h.click("msgbar-attach");
    assert!(h.shows("Add photos & files"));
    assert!(h.shows("Images, text & code · Max 10 MB"));

    // Sleep and Pin need a session.
    h.click("msgbar-sleep");
    h.click("msgbar-pin");
    assert!(!h.msgbar(|m| m.is_sleep || m.is_pinned));
    let web = h.msgbar(|m| m.is_web_search);
    h.click("msgbar-web");
    assert_ne!(h.msgbar(|m| m.is_web_search), web);

    // Typing goes on in the composer, and Escape closes only the menu.
    h.type_str("hi");
    assert_eq!(h.text(), "hi");
    h.key(Key::Escape, PLAIN);
    h.wait(0.3);
    assert!(!h.shows("Add photos & files"));
    h.assert_drawer_open(true);
    h.key(Key::Enter, PLAIN);
    assert_eq!(h.opened.borrow()[0].web_search, !web);
    let sent = h.connect();
    let _ = messages(&sent);

    h.click("msgbar-attach");
    h.click("msgbar-sleep");
    h.click("msgbar-pin");
    h.click("msgbar-web");
    assert!(matches!(
        messages(&sent)[..],
        [
            ClawMessage::SleepToggle(true),
            ClawMessage::TogglePin(true),
            ClawMessage::ToggleWebSearch(_)
        ]
    ));
    assert!(h.rt.find("msgbar-sleep-icon").is_some());

    // The engine has the last word.
    let (pane_id, attempt) = {
        let opened = h.opened.borrow();
        (opened[0].pane_id.clone(), opened[0].attempt)
    };
    h.send(ClawUpdate::Event {
        pane_id,
        attempt,
        event: ClawEngineEvent::PinStatusChanged(false),
    });
    assert!(!h.msgbar(|m| m.is_pinned));

    // A click elsewhere closes the menu.
    h.rt.pointer_down(700.0, 200.0);
    h.rt.pointer_up(700.0, 200.0);
    h.frame();
    assert!(!h.msgbar(|m| m.plus_open));
    h.assert_pty_silent();
}

#[test]
fn vibe_asks_to_trust_the_folder_first() {
    let _serial = serial();
    let mut h = Harness::new("claw-vibe");
    let dir = tempfile::tempdir().expect("tempdir");
    h.set_cwd(dir.path());
    h.open_drawer();
    h.click("msgbar-attach");
    h.click("msgbar-vibe");
    assert!(h.shows("Trust Folder for Vibe Mode?"));
    assert!(h.shows(&dir.path().to_string_lossy()));
    // Keys reach neither the shell nor the message behind the question.
    h.type_str("x");
    assert_eq!(h.text(), "");
    h.key(Key::Escape, PLAIN);
    h.wait(0.3);
    assert!(!h.shows("Trust Folder"));
    assert!(!h.msgbar(|m| m.is_vibe));
    h.assert_drawer_open(true);

    h.click("msgbar-attach");
    h.click("msgbar-vibe");
    h.key(Key::Enter, PLAIN);
    h.frame();
    assert!(h.msgbar(|m| m.is_vibe));
    assert!(h.rt.find("msgbar-vibe-icon").is_some());
    let trusted = Settings::load().is_dir_vibe_trusted(&dir.path().to_string_lossy());
    assert!(trusted);

    h.type_str("go");
    h.key(Key::Enter, PLAIN);
    assert!(h.opened.borrow()[0].vibe);
    h.assert_pty_silent();
}

#[test]
fn picked_files_are_attached_and_a_waiting_message_is_sent() {
    let _serial = serial();
    let mut h = Harness::new("claw-pick");
    let dir = tempfile::tempdir().expect("tempdir");
    let (photo, code) = (dir.path().join("a.png"), dir.path().join("main.rs"));
    std::fs::write(&photo, PNG).expect("write");
    std::fs::write(&code, "fn main() {}").expect("write");
    h.open_drawer();
    h.type_str("look");
    h.click("msgbar-attach");
    h.click("msgbar-add-files");
    assert!(h.rt.file_dialog_multiple());
    h.rt.resolve_file_dialog_files(Some(vec![photo.clone(), code]))
        .expect("dialog");
    // Enter before the files are read waits for them.
    h.key(Key::Enter, PLAIN);
    h.wait_for_text(str::is_empty);
    let sent = h.connect();
    let [
        ClawMessage::ClawQuery {
            query,
            image_attachments,
            image_attachment_meta,
            ..
        },
    ] = &messages(&sent)[..]
    else {
        panic!("one query");
    };
    assert_eq!(
        query,
        "look [Image 1 · a.png] [File 1 · main.rs] \n\n--- ATTACHMENTS ---\n\n**[File 1 · main.rs]**\n```text\nfn main() {}\n```"
    );
    assert_eq!(image_attachments.len(), 1);
    assert_eq!(image_attachment_meta[0].token, "[Image 1 · a.png]");

    // Cancelling leaves everything alone and the picker can open again.
    for _ in 0..2 {
        h.click("msgbar-attach");
        h.click("msgbar-add-files");
        h.rt.resolve_file_dialog_files(None).expect("dialog");
        h.frame();
    }
    // A file that is gone is reported.
    std::fs::remove_file(&photo).expect("remove");
    h.click("msgbar-attach");
    h.click("msgbar-add-files");
    h.rt.resolve_file_dialog_files(Some(vec![photo]))
        .expect("dialog");
    for _ in 0..200 {
        h.frame();
        if h.shows("Failed to read 'a.png'.") {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("no message");
}

#[test]
fn drops_and_pastes_reach_the_composer_and_pills_explain_themselves() {
    let _serial = serial();
    let mut h = Harness::new("claw-drop");
    let dir = tempfile::tempdir().expect("tempdir");
    std::fs::write(dir.path().join("lib.rs"), "x").expect("write");
    std::fs::write(dir.path().join("a.png"), PNG).expect("write");
    h.set_cwd(dir.path());
    h.open_drawer();
    let files: Vec<PathBuf> = ["lib.rs", "a.png"].map(|f| dir.path().join(f)).into();

    let over = Some((400.0, 200.0));
    h.rt.drag_files(files.clone(), over);
    h.frame();
    h.frame();
    assert!(h.msgbar(|m| m.drop_hover));
    h.rt.drag_files_leave();
    h.frame();
    assert!(!h.msgbar(|m| m.drop_hover));
    h.rt.drag_files(files.clone(), over);
    h.rt.drop_files(files, over);
    h.wait_for_text(|t| t == "@lib.rs [Image 1 · a.png] ");
    assert!(!h.msgbar(|m| m.drop_hover));

    let picture = ClipboardImage::from_rgba(1, 1, &[1, 2, 3, 255]).expect("image");
    h.rt.paste_content(ClipboardContent::default().with_image(picture));
    h.frame();
    assert_eq!(h.text(), "@lib.rs [Image 1 · a.png] [Image 2] ");
    h.rt.paste("one\ntwo");
    h.frame();
    assert!(h.text().ends_with("[Image 2] [Pasted ~2 lines] "));

    // Hovering the paste shows what it holds.
    let help = |h: &Harness| {
        h.rt.elements()
            .iter()
            .find(|e| e.key.as_deref() == Some("msgbar-input-box"))
            .and_then(|e| e.help.clone())
    };
    assert_eq!(help(&h), None);
    let rect = {
        let elements = h.rt.elements();
        let found = elements
            .iter()
            .find(|e| e.key.as_deref() == Some("msgbar-input-box"));
        found.expect("composer").rect
    };
    let mut seen = Vec::new();
    for x in (0..(rect[2] as i32)).step_by(12) {
        h.rt.pointer_move(rect[0] + x as f32, rect[1] + rect[3] / 2.0);
        h.frame();
        if let Some(help) = help(&h)
            && seen.last() != Some(&help)
        {
            seen.push(help);
        }
    }
    assert_eq!(
        seen,
        [
            "[Image 1 · a.png] — a.png (Backspace to remove)",
            "[Image 2] (Backspace to remove)",
            "[Pasted ~2 lines]\n\none\ntwo",
        ]
    );
    h.assert_pty_silent();
}
