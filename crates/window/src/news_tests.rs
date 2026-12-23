//! What's New and Boxxy News: what a click does, and what the host is asked for.

use boxxy_themes::build_boxxy_kit;
use rune::{Cx, El, Env, Runtime};

use crate::boxxy_news::{
    BoxxyNewsAction, BoxxyNewsDialogState, BoxxyNewsEffect, boxxy_news_dialog_view,
    demo_boxxy_news_state,
};
use crate::whats_new::WhatsNewRange;
use crate::whats_new_dialog::{
    WhatsNewAction, WhatsNewDialogState, WhatsNewEffect, demo_whats_new_state,
};
use crate::whats_new_view::whats_new_dialog_view;

const SIZE: (f32, f32) = (920.0, 700.0);

struct Shown<D> {
    dialog: D,
    last: Option<String>,
}

fn show<D: 'static>(dialog: D, view: fn(&Shown<D>, &mut Cx<Shown<D>>) -> El) -> Runtime<Shown<D>> {
    let state = Shown { dialog, last: None };
    let env = Env {
        system_dark: true,
        scale: 1.0,
    };
    let mut rt = Runtime::new(state, view, SIZE, env);
    settle(&mut rt);
    rt
}

fn settle<S: 'static>(rt: &mut Runtime<S>) {
    for frame in 0..60 {
        rt.frame(f64::from(frame) / 60.0);
    }
}

fn click<S: 'static>(rt: &mut Runtime<S>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

fn whats_new() -> Runtime<Shown<WhatsNewDialogState>> {
    show(demo_whats_new_state(), |s, _cx| {
        let kit = build_boxxy_kit("boxxy-dark", false, None, true);
        let act = |s: &mut Shown<WhatsNewDialogState>, act| {
            s.last = s.dialog.apply(act).map(|effect| format!("{effect:?}"));
        };
        whats_new_dialog_view(&s.dialog, None, SIZE.0, SIZE.1, &kit, act).unwrap_or_else(rune::el)
    })
}

fn news() -> Runtime<Shown<BoxxyNewsDialogState>> {
    show(demo_boxxy_news_state(), |s, _cx| {
        let kit = build_boxxy_kit("boxxy-dark", false, None, true);
        let act = |s: &mut Shown<BoxxyNewsDialogState>, act| {
            s.last = s.dialog.apply(act).map(|effect| format!("{effect:?}"));
        };
        boxxy_news_dialog_view(&s.dialog, SIZE.0, SIZE.1, &kit, act).unwrap_or_else(rune::el)
    })
}

#[test]
fn whats_new_opens_commits_and_links() {
    let mut rt = whats_new();
    click(&mut rt, "whats-new-stat-commits");
    let last = rt.state.last.clone().expect("link");
    assert!(last.contains("boxxy-dev/boxxy/compare/90a1b2c...a1b2c3d"));

    // The newest commit is on top.
    click(&mut rt, "whats-new-commit-a1b2c3d");
    assert_eq!(rt.state.dialog.selected, Some(0));
    click(&mut rt, "whats-new-next");
    assert_eq!(rt.state.dialog.selected, Some(1));
    click(&mut rt, "whats-new-back");
    assert_eq!(rt.state.dialog.selected, None);

    click(&mut rt, "whats-new-ask-ai");
    assert!(
        rt.state
            .last
            .as_ref()
            .is_some_and(|l| l.starts_with("Copy"))
    );
    assert!(rt.state.dialog.copied);
    click(&mut rt, "whats-new-read");
    let last = rt.state.last.clone().expect("prompt");
    assert!(last.starts_with("AskClaw") && last.contains("UPDATE CHANGELOG CONTEXT"));
    assert!(!rt.state.dialog.open);
}

#[test]
fn clicks_on_the_card_keep_a_dialog_open_and_clicks_beside_it_close_it() {
    let mut rt = whats_new();
    click(&mut rt, "whats-new-stat-files");
    assert!(rt.state.dialog.open);
    rt.pointer_down(60.0, 350.0);
    rt.pointer_up(60.0, 350.0);
    settle(&mut rt);
    assert!(!rt.state.dialog.open);
}

#[test]
fn a_failed_range_leaves_the_last_one_in_place() {
    let mut dialog = demo_whats_new_state();
    let shown = dialog.range.clone();
    dialog.apply(WhatsNewAction::EditRange);
    dialog.apply(WhatsNewAction::TypeFrom("HEAD~500".into()));
    dialog.apply(WhatsNewAction::TypeTo("HEAD".into()));
    let asked = WhatsNewRange::new("HEAD~100", "HEAD");
    assert_eq!(
        dialog.apply(WhatsNewAction::FetchRange),
        Some(WhatsNewEffect::Fetch(asked.clone()))
    );
    assert!(dialog.loading && dialog.notice.is_some());

    // An answer about another range comes too late.
    dialog.fetched(&shown, Err("late".into()));
    assert!(dialog.loading);
    dialog.fetched(&asked, Err("no such commit".into()));
    assert_eq!(dialog.range, shown);
    assert!(!dialog.loading && dialog.summary.is_some());

    dialog.apply(WhatsNewAction::EditRange);
    dialog.apply(WhatsNewAction::TypeTo("  ".into()));
    assert_eq!(dialog.apply(WhatsNewAction::FetchRange), None);
    dialog.press_escape();
    assert!(dialog.open && dialog.draft.is_none());
    dialog.press_escape();
    assert!(!dialog.open);
}

#[test]
fn news_are_read_once_and_turned_through() {
    let mut rt = news();
    assert!(rt.find("boxxy-news-item-boxxy-store").is_some());
    click(&mut rt, "boxxy-news-item-boxxy-store");
    assert!(
        rt.state
            .last
            .as_ref()
            .is_some_and(|l| l.starts_with("MarkRead"))
    );
    click(&mut rt, "boxxy-news-older");
    assert_eq!(rt.state.last, None, "read before");
    click(&mut rt, "boxxy-news-newer");
    assert_eq!(rt.state.last, None, "read by now");
    click(&mut rt, "boxxy-news-web-article");
    let last = rt.state.last.clone().expect("link");
    assert!(last.contains("https://boxxy.dev/news/#boxxy-store"));
    rt.state.dialog.press_escape();
    assert!(rt.state.dialog.open);
    rt.state.dialog.press_escape();
    assert!(!rt.state.dialog.open);
}

#[test]
fn an_article_opens_once_it_arrives() {
    let articles = demo_boxxy_news_state().articles;
    let id = articles[0].id.clone();
    let mut dialog = BoxxyNewsDialogState::new();
    dialog.open(Some(id.clone()));
    assert_eq!(
        dialog.apply(BoxxyNewsAction::Refresh),
        Some(BoxxyNewsEffect::Refresh)
    );
    assert_eq!(dialog.apply(BoxxyNewsAction::Refresh), None);
    assert_eq!(
        dialog.set_articles(articles),
        Some(BoxxyNewsEffect::MarkRead(id.clone()))
    );
    dialog.refreshed(false);
    assert_eq!(dialog.selected_article_id, Some(id));
    assert!(dialog.viewer.raw_markdown.contains("inside Boxxy"));

    // It is withdrawn while it is open.
    dialog.set_articles(Vec::new());
    dialog.refreshed(false);
    assert_eq!(dialog.selected_article_id, None);
    assert_eq!(
        dialog.apply(BoxxyNewsAction::OpenExternalUrl(
            "file:///etc/passwd".into()
        )),
        None
    );
}
