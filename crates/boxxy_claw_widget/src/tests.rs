use super::*;
use boxxy_themes::build_boxxy_kit;
use rune::{Env, Key, KeyEvent, Mods, Runtime, TextEdit};

fn png(tail: &str) -> AttachmentContent {
    AttachmentContent::Image([b"\x89PNG\r\n\x1a\n", tail.as_bytes()].concat().into())
}

#[test]
fn headless_runtime_verifies_picker_proposal_and_btw() {
    let env = Env {
        system_dark: true,
        scale: 1.0,
    };

    // 1. Ctrl+/ empty state shows CharacterPicker
    let mut rt_picker = Runtime::new(
        demo_overlay_state(true),
        |s: &TerminalOverlayState, cx| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, cx.system_dark());
            terminal_overlay_view(
                s,
                780.0,
                &kit,
                None,
                None,
                |st: &mut TerminalOverlayState, act, _| {
                    st.apply_action(act);
                },
            )
        },
        (820.0, 560.0),
        env,
    );
    rt_picker.frame(0.0);
    assert!(rt_picker.find("character-picker").is_some());
    assert!(rt_picker.find("char-card-niko-una").is_some());

    // 2. A proposal can be accepted, and the BTW button opens the side question
    let mut rt_prop = Runtime::new(
        demo_overlay_state(false),
        |s: &TerminalOverlayState, cx| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, cx.system_dark());
            terminal_overlay_view(
                s,
                780.0,
                &kit,
                None,
                None,
                |st: &mut TerminalOverlayState, act, _| {
                    st.apply_action(act);
                },
            )
        },
        (820.0, 560.0),
        env,
    );
    rt_prop.frame(0.0);
    assert!(rt_prop.find("overlay-proposal-card").is_some());
    assert!(rt_prop.find("overlay-accept").is_some());
    assert!(rt_prop.find("claw-btw-pill").is_some());

    let (bx, by) = rt_prop.find("claw-btw-pill").expect("btw pill");
    rt_prop.pointer_down(bx, by);
    rt_prop.pointer_up(bx, by);
    rt_prop.frame(1.0 / 60.0);
    assert!(rt_prop.state.btw.is_asking());

    // Click Accept -> transitions immediately to OverlayState::Thinking
    let (ax, ay) = rt_prop.find("overlay-accept").expect("accept btn");
    rt_prop.pointer_down(ax, ay);
    rt_prop.pointer_up(ax, ay);
    rt_prop.frame(1.0 / 60.0);
    assert!(matches!(
        rt_prop.state.overlay_state,
        OverlayState::Thinking
    ));
    assert!(rt_prop.find("claw-thinking-pill").is_some());

    // 3. Autocomplete key handling
    let mut msg = MsgBarState::new();
    msg.completion_ctx.characters = vec![character("niko-una", "Niko Una")];
    let mut edit = TextEdit::new("ask :nik now");
    edit.set_caret(8);
    msg.refresh_autocomplete(&edit);
    assert!(msg.autocomplete.open);
    assert_eq!(press(&mut msg, &mut edit, Key::Tab), KeyOutcome::Handled);
    assert_eq!(edit.text, "ask :niko-una now");
    edit.undo();
    assert_eq!(edit.text, "ask :nik now");
}

pub(crate) fn character(slug: &str, name: &str) -> CompletionCharacter {
    CompletionCharacter {
        slug: slug.into(),
        name: name.into(),
        role: "Rust".into(),
        color_hex: "#7ec868".into(),
        avatar: None,
        in_use: false,
    }
}

pub(crate) fn press(msg: &mut MsgBarState, edit: &mut TextEdit, key: Key) -> KeyOutcome {
    msg.handle_key(edit, &plain(key), |_| true)
}

fn plain(key: Key) -> KeyEvent {
    KeyEvent {
        key,
        mods: Mods::NONE,
    }
}

#[test]
fn completion_and_history_edits_keep_pills_and_undo() {
    let mut msg = MsgBarState::new();
    msg.completion_ctx.characters = vec![character("niko-una", "Niko Una")];
    let mut edit = TextEdit::new("");
    msg.attachments
        .attach(&mut edit, "", png("AAAA"))
        .expect("attach");
    edit.insert(":nik");
    msg.refresh_autocomplete(&edit);
    msg.accept_completion(&mut edit, Some(0));
    assert_eq!(edit.text, "[Image 1] :niko-una ");
    assert_eq!(edit.pills().count(), 2);
    assert_eq!(msg.attachments.build_payload(&edit).images.len(), 1);

    let mut edit = TextEdit::new("");
    msg.history.push("previous".into(), Vec::new());
    edit.insert("draft");
    assert_eq!(press(&mut msg, &mut edit, Key::Up), KeyOutcome::Handled);
    assert_eq!(edit.text, "previous");
    edit.undo();
    assert_eq!(edit.text, "draft");
}

#[test]
fn restored_draft_keeps_newer_text_and_images() {
    let mut msg = MsgBarState::new();
    let mut edit = TextEdit::new("");
    edit.focused = true;
    edit.insert("look at ");
    msg.attachments
        .attach(&mut edit, "", png("AAAA"))
        .expect("attach");
    let sent = msg.take_submission(&mut edit, false).expect("submission");
    assert!(edit.text.is_empty() && edit.focused);

    msg.queue(ComposerOp::Restore(Box::new(sent.draft.clone())));
    assert!(msg.apply_pending(&mut edit));
    assert_eq!(edit.text, "look at [Image 1] ");
    assert_eq!(msg.attachments.build_payload(&edit).images.len(), 1);
    assert!(edit.focused);

    let _ = msg.take_submission(&mut edit, false);
    edit.insert("newer");
    msg.queue(ComposerOp::Restore(Box::new(sent.draft)));
    msg.apply_pending(&mut edit);
    assert!(edit.text.starts_with("look at [Image 1"));
    assert!(edit.text.ends_with("newer"));
    assert_eq!(msg.attachments.build_payload(&edit).images.len(), 1);
    assert_eq!(edit.focus, edit.text.len());
}

#[test]
fn escape_closes_popup_then_arms_then_interrupts() {
    let mut s = TerminalOverlayState::new();
    s.enter_waiting_state(None);
    s.msgbar.plus_open = true;
    assert_eq!(s.press_escape(10.0, false), EscapeOutcome::ClosedPopup);
    assert_eq!(s.press_escape(10.0, false), EscapeOutcome::Armed);
    assert_eq!(s.next_due(), Some(13.0));
    // Holding the key is not a second press.
    assert_eq!(s.press_escape(10.1, true), EscapeOutcome::Armed);
    assert_eq!(s.press_escape(10.5, false), EscapeOutcome::Interrupt);
    assert!(!s.is_escape_armed());

    // Too late, so it only asks again.
    assert_eq!(s.press_escape(20.0, false), EscapeOutcome::Armed);
    assert!(!s.tick(22.9));
    assert!(s.tick(23.0));
    assert!(!s.is_escape_armed());
    assert_eq!(s.press_escape(23.1, false), EscapeOutcome::Armed);

    s.show_proposal(Proposal::GetClipboard);
    assert!(!s.is_escape_armed());
    assert_eq!(s.press_escape(24.0, false), EscapeOutcome::Reject);
    s.set_pending();
    assert_eq!(s.press_escape(24.0, false), EscapeOutcome::CloseDrawer);
    s.set_idle();
    assert_eq!(s.press_escape(24.0, false), EscapeOutcome::CloseDrawer);
}

#[test]
fn tips_follow_their_schedule_and_rest_when_idle() {
    let mut s = TerminalOverlayState::new();
    s.revealed = true;
    assert!(!s.tick(0.0));
    assert_eq!(s.next_due(), None);

    s.set_thinking(None);
    assert!(!s.tick(100.0));
    assert_eq!(s.next_due(), Some(101.0));
    assert!(s.tick(101.0));
    let first = s.tips.current_tip().expect("tip");
    // Tool progress does not restart the cycle.
    s.set_thinking(Some("Reading files".into()));
    assert!(!s.tick(115.9));
    assert!(s.tick(116.0));
    assert_ne!(s.tips.current_tip(), Some(first));

    s.set_idle();
    assert!(!s.tick(117.0));
    assert!(s.tips.current_tip().is_some());
    assert!(s.tick(122.0));
    assert_eq!((s.tips.current_tip(), s.next_due()), (None, None));

    // Closing stops everything; reopening mid-turn starts again.
    s.set_thinking(None);
    s.tick(130.0);
    s.close();
    assert_eq!(s.next_due(), None);
    s.revealed = true;
    s.tick(140.0);
    assert_eq!(s.next_due(), Some(141.0));

    s.apply_prefs(OverlayPrefs {
        enable_tips: false,
        ..OverlayPrefs::default()
    });
    assert!(!s.tick(142.0));
    assert_eq!(s.next_due(), None);
}

#[test]
fn placeholder_names_the_character_while_it_works() {
    let mut s = TerminalOverlayState::new();
    s.show_input_only(Some("some-one".into()));
    s.has_session = true;
    assert_eq!(s.placeholder(), "Message Some One...");
    s.set_thinking(None);
    assert_eq!(
        s.placeholder(),
        "Message Some One… (Enter to queue · Esc Esc to interrupt)"
    );
}

#[test]
fn the_model_on_a_portrait_stays_put_when_the_character_is_selected() {
    let mut state = demo_overlay_state(true);
    state.picker.recent = vec![RecentConversation::default()];
    let mut rt = Runtime::new(
        state,
        |s: &TerminalOverlayState, cx| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, cx.system_dark());
            let on_action = |st: &mut TerminalOverlayState, act, _: &mut rune::Tx| {
                st.apply_action(act);
            };
            terminal_overlay_view(s, 780.0, &kit, None, None, on_action)
        },
        (820.0, 800.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    let badges = |rt: &Runtime<TerminalOverlayState>| -> Vec<_> {
        let elements = rt.elements().into_iter();
        elements
            .filter(|e| e.path.contains("/char-card-model-"))
            .map(|e| (e.path, e.rect))
            .collect()
    };
    let before = badges(&rt);
    assert!(!before.is_empty());

    let (x, y) = rt.find("char-card-levi-kujo").expect("card");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.016);
    assert!(rt.find("char-card-check-levi-kujo").is_some());
    // With another path it would be a new one that fades in.
    assert_eq!(badges(&rt), before);
}
