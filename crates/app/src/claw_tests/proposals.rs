//! Proposals answered with the mouse and the keyboard.

use std::path::{Path, PathBuf};

use boxxy_claw::engine::permissions::{CommandRequest, Place, decide_command};
use boxxy_claw_protocol::CommandRule;
use boxxy_settings::Settings;

use super::*;

impl Harness {
    fn open_session(&mut self) -> (u64, async_channel::Receiver<Outgoing>) {
        self.open_drawer();
        self.type_str("go");
        self.key(Key::Enter, PLAIN);
        let request = self.opened.borrow()[0].clone();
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
        while sent.try_recv().is_ok() {}
        (request.attempt, sent)
    }

    fn propose(&mut self, attempt: u64, target: Option<&str>) {
        self.propose_in(attempt, target, "echo hi", None);
    }

    /// Proposes `command` in the project `cwd`, with the rule the engine would suggest.
    fn propose_in(
        &mut self,
        attempt: u64,
        target: Option<&str>,
        command: &str,
        cwd: Option<&Path>,
    ) {
        let cwd = cwd.map(|dir| dir.to_str().expect("path").to_string());
        let rule = cwd.as_deref().and_then(|cwd| {
            let request = CommandRequest {
                command,
                cwd,
                cwd_is_known: true,
                place: Place::Terminal,
                vibe: false,
            };
            decide_command(&Settings::load(), request).into_rule()
        });
        self.send(ClawUpdate::Event {
            pane_id: self.pane_id(),
            attempt,
            event: ClawEngineEvent::ProposeTerminalCommand {
                agent_name: "Levi".into(),
                character_id: "levi".into(),
                command: command.into(),
                explanation: String::new(),
                rule,
                trust_folder: None,
                cwd,
                target_pane_id: target.map(str::to_string),
                target_pane_label: target.map(|_| "Build".to_string()),
                auto_approve: false,
                usage: None,
            },
        });
        self.wait(0.6);
    }

    pub(super) fn pty_text(&mut self) -> String {
        std::thread::sleep(std::time::Duration::from_millis(50));
        let mut buf = [0u8; 1024];
        let n = self.pty.read(&mut buf).unwrap_or(0);
        String::from_utf8_lossy(&buf[..n]).into_owned()
    }
}

fn messages(sent: &async_channel::Receiver<Outgoing>) -> Vec<ClawMessage> {
    std::iter::from_fn(|| sent.try_recv().ok())
        .filter_map(|out| match out {
            Outgoing::Message(m) => Some(m),
            _ => None,
        })
        .collect()
}

#[test]
fn a_command_runs_as_edited_and_only_once() {
    let _serial = serial();
    let mut h = Harness::new("claw-proposal-edit");
    let (attempt, sent) = h.open_session();
    h.pty_text();
    h.propose(attempt, None);
    assert!(h.shows("Accept & Run"));
    let field = boxxy_claw_widget::proposal_field_key(&h.pane_id());
    h.click(&field);
    h.key(Key::End, PLAIN);
    h.type_str("!");
    let (x, y) = h.rt.find("overlay-accept").expect("button");
    for _ in 0..2 {
        h.rt.pointer_down(x, y);
        h.rt.pointer_up(x, y);
        h.frame();
    }
    assert_eq!(h.pty_text(), "echo hi!\r");
    assert!(matches!(
        messages(&sent)[..],
        [ClawMessage::TerminalCommandAccepted {
            target_pane_id: None
        }]
    ));
    h.assert_drawer_open(false);
}

#[test]
fn a_double_click_on_reject_leaves_the_drawer_open() {
    let _serial = serial();
    let mut h = Harness::new("claw-proposal-double");
    let (attempt, sent) = h.open_session();
    h.pty_text();
    h.propose(attempt, None);
    h.click("overlay-reject");
    h.type_str("why");
    assert_eq!(h.text(), "why", "the composer has the keys");
    h.click("overlay-ok");
    h.assert_drawer_open(true);
    assert!(matches!(messages(&sent)[..], [ClawMessage::CancelPending]));
    h.wait(0.6);
    h.click("overlay-ok");
    h.assert_drawer_open(false);
    h.assert_pty_silent();
}

#[test]
fn a_command_for_a_closed_pane_never_runs_here() {
    let _serial = serial();
    let mut h = Harness::new("claw-proposal-gone");
    let (attempt, sent) = h.open_session();
    h.pty_text();
    h.propose(attempt, Some("no-such-pane"));
    assert!(h.shows("Accept & Run in Build"));
    h.click("overlay-accept");
    assert!(h.shows("did not run"));
    assert!(matches!(messages(&sent)[..], [ClawMessage::CancelPending]));
    assert_eq!(h.overlay_state(), OverlayState::Idle);
    h.assert_pty_silent();
}

#[test]
fn a_bookmark_asks_for_values_and_runs_from_a_file() {
    let _serial = serial();
    let mut h = Harness::new("claw-bookmark");
    h.pty_text();
    let id = h.pane_id();
    h.rt.update(|s, _| {
        let mut win = s.live.window.borrow_mut();
        let pane = win.pane_mut(&id).expect("pane");
        assert!(pane.offer_bookmark(
            "deploy.sh".into(),
            "echo {{{env}}}\n".into(),
            vec!["env".into()],
        ));
    });
    h.wait(0.3);
    h.type_str("prod");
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
    assert!(
        typed.starts_with(" '") && path.contains("/runs/deploy-"),
        "{typed:?}"
    );
    assert_eq!(
        std::fs::read_to_string(&path).expect("script"),
        "echo prod\n"
    );
    let _ = std::fs::remove_file(path);
    h.assert_drawer_open(false);
}

/// An empty project. Forgets every rule first.
fn project() -> (tempfile::TempDir, PathBuf) {
    let _ = Settings::update(|s| s.project_permissions.clear());
    let tmp = tempfile::tempdir().expect("tempdir");
    let dir = tmp.path().canonicalize().expect("path");
    std::fs::create_dir(dir.join(".git")).expect("project");
    (tmp, dir)
}

fn allowed_in(dir: &Path) -> Vec<String> {
    let settings = Settings::load();
    settings.allowed_commands(dir).map(str::to_string).collect()
}

#[test]
fn always_allow_saves_the_rule_before_the_answer() {
    let _serial = serial();
    let mut h = Harness::new("claw-always-allow");
    let (_tmp, dir) = project();
    let (attempt, sent) = h.open_session();
    h.pty_text();
    h.propose_in(attempt, None, "cargo test --workspace", Some(&dir));
    assert!(h.shows("Always allow cargo test here"));
    assert!(h.shows("It runs the project's own code"));
    let (x, y) = h.rt.find("overlay-always-allow").expect("button");
    for _ in 0..2 {
        h.rt.pointer_down(x, y);
        h.rt.pointer_up(x, y);
        h.frame();
    }
    assert_eq!(h.pty_text(), "cargo test --workspace\r");
    // Clearing the old rules is announced too, some time later.
    let is_news =
        |out: &Outgoing| matches!(out, Outgoing::Message(ClawMessage::SettingsInvalidated));
    let sent: Vec<Outgoing> = std::iter::from_fn(|| sent.try_recv().ok())
        .filter(|out| !is_news(out))
        .collect();
    assert!(
        matches!(
            sent[..],
            [
                Outgoing::NewSettings,
                Outgoing::Message(ClawMessage::TerminalCommandAccepted { .. })
            ]
        ),
        "{sent:?}"
    );
    assert_eq!(allowed_in(&dir), ["cargo test"]);
    let path = boxxy_sys_utils::get_config_dir().join("settings.json");
    let saved = std::fs::read_to_string(path).expect("settings");
    assert!(saved.contains("cargo test"), "{saved}");
    h.assert_drawer_open(false);
}

#[test]
fn always_allow_works_from_the_keyboard() {
    let _serial = serial();
    let mut h = Harness::new("claw-always-allow-keys");
    let (_tmp, dir) = project();
    let (attempt, _sent) = h.open_session();
    h.pty_text();
    h.propose_in(attempt, None, "make check", Some(&dir));
    let focused = |h: &Harness| {
        let focused = h.rt.elements().into_iter().find(|e| e.focused);
        focused.and_then(|e| e.key)
    };
    for _ in 0..30 {
        if focused(&h).as_deref() == Some("overlay-always-allow") {
            break;
        }
        h.key(Key::Tab, PLAIN);
    }
    assert_eq!(focused(&h).as_deref(), Some("overlay-always-allow"));
    h.key(Key::Enter, PLAIN);
    assert_eq!(h.pty_text(), "make check\r");
    assert_eq!(allowed_in(&dir), ["make check"]);
}

#[test]
fn always_allow_follows_the_edited_command() {
    let _serial = serial();
    let mut h = Harness::new("claw-always-allow-edit");
    let (_tmp, dir) = project();
    let (attempt, _sent) = h.open_session();
    h.pty_text();
    h.propose_in(attempt, None, "cargo test", Some(&dir));
    let field = boxxy_claw_widget::proposal_field_key(&h.pane_id());
    h.click(&field);
    h.key(Key::End, PLAIN);
    h.type_str(" && rm x");
    assert!(h.rt.find("overlay-always-allow").is_none());
    for _ in 0.." test && rm x".len() {
        h.key(Key::Backspace, PLAIN);
    }
    h.type_str(" build");
    assert!(h.shows("Always allow cargo build here"));
    h.click("overlay-always-allow");
    assert_eq!(h.pty_text(), "cargo build\r");
    assert_eq!(allowed_in(&dir), ["cargo build"]);
}

#[test]
fn a_rule_that_cannot_be_saved_still_runs_the_command_once() {
    let _serial = serial();
    let mut h = Harness::new("claw-always-allow-unsaved");
    let (_tmp, dir) = project();
    let (attempt, sent) = h.open_session();
    h.pty_text();
    h.propose_in(attempt, None, "cargo test", Some(&dir));
    // A folder in its place cannot be replaced by a file.
    let path = boxxy_sys_utils::get_config_dir().join("settings.json");
    let _ = std::fs::remove_file(&path);
    std::fs::create_dir_all(path.join("x")).expect("blocker");
    h.click("overlay-always-allow");
    let shown = h.shows("Could not save");
    let typed = h.pty_text();
    std::fs::remove_dir_all(&path).expect("blocker");
    assert!(shown);
    assert_eq!(typed, "cargo test\r");
    assert!(allowed_in(&dir).is_empty());
    assert!(matches!(
        messages(&sent)[..],
        [ClawMessage::TerminalCommandAccepted { .. }]
    ));
}

/// Preferences saves its own copy of the settings with every change.
#[test]
fn open_preferences_do_not_undo_always_allow() {
    let _serial = serial();
    let mut h = Harness::new("claw-always-allow-prefs");
    let (_tmp, dir) = project();
    let id = h.pane_id();
    let rule = CommandRule {
        project: dir.to_str().expect("path").into(),
        command: "cargo test".into(),
    };
    h.rt.update(|s, _| {
        let settings = (*Settings::load()).clone();
        let mut prefs = s.live.prefs.borrow_mut();
        prefs.open(settings, Some("toolbox"), Vec::new());
        drop(prefs);
        s.live.allow_command(&id, &rule);
        let prefs = s.live.prefs.borrow();
        let shown = &prefs.inner.as_ref().expect("open").settings;
        assert_eq!(
            shown.allowed_commands(&dir).collect::<Vec<_>>(),
            ["cargo test"]
        );
    });
}

#[test]
fn trust_this_folder_saves_it_before_the_answer() {
    let _serial = serial();
    let mut h = Harness::new("claw-trust-folder");
    let _ = Settings::update(|s| s.vibe_trusted_dirs.clear());
    let tmp = tempfile::tempdir().expect("tempdir");
    let folder = tmp.path().to_str().expect("path").to_string();
    let (attempt, sent) = h.open_session();
    let path = format!("{folder}/a.conf");
    for offered in [None, Some(folder.clone())] {
        let pane_id = h.pane_id();
        h.send(ClawUpdate::Event {
            pane_id,
            attempt,
            event: ClawEngineEvent::ProposeFileWrite {
                agent_name: "Levi".into(),
                character_id: "levi".into(),
                path: path.clone(),
                content: "x\n".into(),
                diff: None,
                trust_folder: offered.clone(),
                auto_approve: false,
                usage: None,
            },
        });
        h.wait(0.6);
        assert_eq!(h.shows("Trust this folder"), offered.is_some());
    }
    assert!(h.shows(&format!("safe commands in {folder}")));
    while sent.try_recv().is_ok() {}
    h.click("overlay-trust-folder");
    let sent: Vec<Outgoing> = std::iter::from_fn(|| sent.try_recv().ok())
        .filter(|out| !matches!(out, Outgoing::Message(ClawMessage::SettingsInvalidated)))
        .collect();
    // Vibe Mode is off in this pane, and trusting a folder does not turn it on.
    assert!(
        matches!(
            sent[..],
            [
                Outgoing::NewSettings,
                Outgoing::Message(ClawMessage::FileWriteReply { approved: true })
            ]
        ),
        "{sent:?}"
    );
    assert_eq!(Settings::load().vibe_trusted_dirs, [folder]);
    let _ = Settings::update(|s| s.vibe_trusted_dirs.clear());
}

/// The answers stay inside a narrow drawer, at every text size.
#[test]
fn three_answers_fit_a_narrow_drawer() {
    let _serial = serial();
    for (width, zoom) in [(920.0, 1.0), (420.0, 1.0), (420.0, 1.6), (320.0, 1.6)] {
        let mut h = Harness::with_size("claw-always-allow-narrow", (width, 700.0));
        let (_tmp, dir) = project();
        let (attempt, _sent) = h.open_session();
        let id = h.pane_id();
        h.rt.update(|s, _| {
            let mut win = s.live.window.borrow_mut();
            let aux = win.pane_mut(&id).expect("pane").aux_mut();
            aux.claw_overlay.set_font_scale(zoom);
        });
        let command = "npm run test:integration-with-a-long-name";
        h.propose_in(attempt, None, command, Some(&dir));
        let rects: Vec<[f32; 4]> = ["overlay-reject", "overlay-accept", "overlay-always-allow"]
            .map(|key| {
                let elements = h.rt.elements();
                let button = elements.iter().find(|e| e.key.as_deref() == Some(key));
                button.expect(key).rect
            })
            .to_vec();
        for rect in &rects {
            let inside = rect[0] >= 0.0 && rect[0] + rect[2] <= width && rect[1] + rect[3] <= 700.0;
            assert!(inside, "{width} at {zoom}: {rects:?}");
        }
    }
}
