//! Proposals answered with the mouse and the keyboard.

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
        self.send(ClawUpdate::Event {
            pane_id: self.pane_id(),
            attempt,
            event: ClawEngineEvent::ProposeTerminalCommand {
                agent_name: "Levi".into(),
                character_id: "levi".into(),
                command: "echo hi".into(),
                explanation: String::new(),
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
