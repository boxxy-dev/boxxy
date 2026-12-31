//! Which toast is on show, how long it stays, and which updates open What's New.

use boxxy_claw_protocol::{DaemonNotification, DaemonNotificationLevel};

use crate::whats_new::{WHATS_NEW_PENDING_FILENAME, WhatsNewRange, take_update_in};
use crate::{CharacterAlert, ToastKind, ToastRegionState};

fn shown(toasts: &ToastRegionState) -> Option<&str> {
    toasts.shown().map(|t| match &t.kind {
        ToastKind::Update(offer) => offer.info.new_commit.as_str(),
        ToastKind::Info { title, .. }
        | ToastKind::News { title, .. }
        | ToastKind::Deleted { title, .. } => title.as_str(),
        ToastKind::Daemon { body, .. } => body.as_str(),
        ToastKind::Character(alert) => alert.message.as_str(),
    })
}

fn info(toasts: &mut ToastRegionState, title: &str) {
    toasts.push_info(title.to_string(), None, None);
}

fn alert(is_reminder: bool, in_view: bool) -> CharacterAlert {
    CharacterAlert {
        character_id: "niko-una".to_string(),
        name: "Niko".to_string(),
        color: "#7ec868".to_string(),
        message: "Stretch".to_string(),
        tab_id: "tab-1".to_string(),
        pane_id: "pane-1".to_string(),
        is_reminder,
        in_view,
    }
}

#[test]
fn toasts_take_turns_and_news_waits_for_all_others() {
    let mut toasts = ToastRegionState::new();
    toasts.show_news(Some(("a", "News")));
    assert_eq!(shown(&toasts), Some("News"));
    info(&mut toasts, "one");
    info(&mut toasts, "two");
    assert_eq!(shown(&toasts), Some("one"));
    assert!(!toasts.tick(0.0));
    assert!(!toasts.tick(2.9));
    assert!(toasts.tick(3.0));
    assert_eq!(shown(&toasts), Some("two"));
    assert_eq!(toasts.due(), Some(6.0), "each has its full time");
    assert!(toasts.tick(6.0));
    assert_eq!(shown(&toasts), Some("News"));
    assert_eq!(toasts.due(), None);
    assert!(!toasts.tick(1000.0), "news stay");
}

#[test]
fn time_stands_still_under_the_pointer_and_behind_a_dialog() {
    let mut toasts = ToastRegionState::new();
    info(&mut toasts, "one");
    toasts.tick(0.0);
    let id = toasts.queue[0].id.clone();
    toasts.hover(id.clone(), true);
    assert!(!toasts.tick(50.0));
    toasts.hover(id, false);
    assert!(!toasts.tick(50.0));
    assert!(toasts.tick(53.0));

    toasts.set_modal_open(true);
    info(&mut toasts, "two");
    assert_eq!(shown(&toasts), None);
    assert!(!toasts.tick(90.0));
    toasts.set_modal_open(false);
    assert_eq!(shown(&toasts), Some("two"));
    assert!(!toasts.tick(100.0));
    assert!(toasts.tick(103.0));
}

#[test]
fn a_newer_message_takes_the_place_of_its_older_one() {
    let mut toasts = ToastRegionState::new();
    let notif = |message: &str| {
        let level = DaemonNotificationLevel::Warning;
        DaemonNotification::new("mcp", level, "MCP", message)
    };
    toasts.push_daemon_notification(notif("old"));
    toasts.push_daemon_notification(notif("new"));
    assert_eq!((toasts.queue.len(), shown(&toasts)), (1, Some("new")));
    assert!(toasts.withdraw("mcp") && !toasts.withdraw("mcp"));

    assert!(toasts.show_news(Some(("a", "A"))));
    assert!(!toasts.show_news(Some(("a", "A"))));
    assert!(toasts.show_news(Some(("b", "B"))));
    assert_eq!(toasts.news(), Some("b"));
    assert!(toasts.show_news(None));
    assert!(toasts.queue.is_empty());
}

#[test]
fn a_task_in_view_needs_no_toast_but_a_reminder_does() {
    let mut toasts = ToastRegionState::new();
    toasts.push_character_alert(alert(false, true));
    assert!(toasts.queue.is_empty());
    toasts.push_character_alert(alert(true, true));
    toasts.push_character_alert(alert(false, false));
    assert_eq!(toasts.queue.len(), 2);
}

#[test]
fn each_update_is_taken_once() {
    let dir = tempfile::tempdir().expect("dir");
    let (dir, install) = (dir.path().join("config"), dir.path().join("install"));
    std::fs::create_dir_all(&dir).expect("config");
    std::fs::create_dir_all(&install).expect("install");
    let take = |running| take_update_in(&dir, &install, running);
    assert_eq!(take("unknown"), None);
    assert!(!crate::whats_new::has_run_before(&dir));
    assert_eq!(take("aaaaaaa1111"), None, "the first start ever");
    assert!(crate::whats_new::has_run_before(&dir));
    assert_eq!(take("aaaaaaa1111"), None);
    assert_eq!(
        take("bbbbbbb2222"),
        Some(WhatsNewRange::new("aaaaaaa", "bbbbbbb"))
    );
    assert_eq!(take("bbbbbbb2222"), None);

    // As the GTK version writes it.
    let marker = install.join(WHATS_NEW_PENDING_FILENAME);
    std::fs::write(
        &marker,
        r#"{"from_commit":"bbbbbbb","to_commit":"nightly"}"#,
    )
    .expect("marker");
    assert_eq!(
        take("ccccccc3333"),
        Some(WhatsNewRange::new("bbbbbbb", "ccccccc"))
    );
    assert!(!marker.exists());
    assert_eq!(take("ccccccc3333"), None);
}
