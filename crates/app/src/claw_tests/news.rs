//! What's New and Boxxy News in a window: what is loaded, typed and handed on.

use boxxy_settings::InterfaceStyle;
use boxxy_window::{
    ClawReader, WhatsNewAction, WindowAction, demo_boxxy_news_state, demo_whats_new_state,
};
use rune::Key;

use super::*;
use crate::live::LiveEvent;
use crate::live_news::NewsUpdate;

impl Harness {
    fn news(&mut self, update: NewsUpdate) {
        let _ = self.rt.state.live.tx.try_send(LiveEvent::News(update));
        self.wait(0.5);
    }

    fn notice(&mut self, title: &str) {
        let (title, body) = (title.to_string(), None);
        let event = LiveEvent::Notice { title, body };
        let _ = self.rt.state.live.tx.try_send(event);
        self.wait(0.5);
    }

    fn take_news_jobs(&self) -> Vec<NewsJob> {
        std::mem::take(&mut *self.news_jobs.borrow_mut())
    }

    fn window_action(&mut self, action: WindowAction) {
        self.rt.state.live.handle_window_action(action);
        self.wait(0.5);
    }
}

#[test]
fn news_load_open_and_close() {
    let _serial = serial();
    let mut h = Harness::with_size("news-dialog", (1000.0, 720.0));
    h.window_action(WindowAction::OpenBoxxyNews);
    assert_eq!(
        h.take_news_jobs(),
        [NewsJob::LoadArt, NewsJob::LoadArticles]
    );
    assert!(h.shows("Looking for fresh stories…"));

    let articles = demo_boxxy_news_state().articles;
    let id = articles[0].id.clone();
    h.news(NewsUpdate::Articles(articles));
    h.news(NewsUpdate::Refreshed { offline: false });
    assert!(h.shows("A new story is waiting for you."));

    h.click("boxxy-news-item-boxxy-store");
    assert_eq!(h.take_news_jobs(), [NewsJob::MarkRead(id)]);
    h.wait(0.5);
    assert!(h.rt.find("boxxy-news-back").is_some());
    h.key(Key::Escape, PLAIN);
    h.wait(0.5);
    assert!(h.shows("You're all caught up. Thanks for being here!"));
    h.click("boxxy-news-refresh");
    assert_eq!(h.take_news_jobs(), [NewsJob::RefreshArticles]);
    h.news(NewsUpdate::Refreshed { offline: true });
    assert!(h.shows("You're offline, so here are the stories we saved for you."));
    h.key(Key::Escape, PLAIN);
    assert!(!h.rt.state.live.window.borrow().boxxy_news_dialog.open);
}

#[test]
fn whats_new_fetches_a_typed_range_and_hands_it_to_claw() {
    let _serial = serial();
    let mut h = picker_harness("whats-new-dialog");
    h.window_action(WindowAction::OpenWhatsNew);
    assert_eq!(
        h.take_news_jobs(),
        [NewsJob::LoadArt, NewsJob::OpenWhatsNew]
    );

    let demo = demo_whats_new_state();
    let summary = demo.summary.clone().expect("summary");
    h.news(NewsUpdate::WhatsNewOpened {
        range: demo.range.clone(),
        cached: None,
    });
    let asked = NewsJob::FetchWhatsNew {
        range: demo.range.clone(),
        fallback: true,
    };
    assert_eq!(h.take_news_jobs(), [asked]);
    h.news(NewsUpdate::WhatsNewFetched {
        asked: demo.range.clone(),
        result: Ok((demo.range, summary)),
    });
    assert!(h.shows("COMMITS IN THIS UPDATE"));

    // The cursor starts in the first field.
    h.click("whats-new-range");
    h.wait(0.3);
    h.key(Key::Text("a".into()), CTRL);
    h.type_str("HEAD~3");
    h.key(Key::Enter, PLAIN);
    let jobs = h.take_news_jobs();
    let [NewsJob::FetchWhatsNew { range, fallback }] = &jobs[..] else {
        panic!("{jobs:?}");
    };
    assert_eq!(
        (range.from.as_str(), range.to.as_str()),
        ("HEAD~3", "a1b2c3d")
    );
    assert!(!fallback);
    h.news(NewsUpdate::WhatsNewFetched {
        asked: range.clone(),
        result: Err("GitHub has no commits for this".into()),
    });
    assert!(h.shows("GitHub has no commits for this"));

    h.opened.borrow_mut().clear();
    h.rt.state.live.window.borrow_mut().whats_new_dialog.claw = ClawReader::Ready;
    h.window_action(WindowAction::WhatsNew(WhatsNewAction::ReadWithClaw));
    assert!(!h.rt.state.live.window.borrow().whats_new_dialog.open);
    assert_eq!(h.opened.borrow().len(), 1, "one conversation starts");
    let win = h.rt.state.live.window.borrow();
    let pane = win.pane(&h.pane_id()).expect("pane");
    assert!(pane.is_claw_active && pane.is_claw_drawer_visible());
}

#[test]
fn a_new_story_is_told_once_and_a_reminder_goes_first() {
    let _serial = serial();
    let mut h = Harness::with_size("news-toast", (1000.0, 720.0));
    let shown = |h: &Harness| {
        let win = h.rt.state.live.window.borrow();
        win.toast_region.shown().map(|t| t.id.clone())
    };
    let mut articles = demo_boxxy_news_state().articles;
    for article in &mut articles {
        article.disposition = "read".into();
    }
    articles[1].disposition = "pending".into();
    let (id, title) = (articles[1].id.clone(), articles[1].title.clone());

    h.news(NewsUpdate::Articles(articles.clone()));
    assert_eq!(shown(&h), None, "news are switched off");
    h.rt.state.live.news_allowed.set(|| true);
    h.news(NewsUpdate::Articles(articles.clone()));
    assert!(h.shows(&format!("Boxxy News: {title}")));

    h.notice("Saved");
    assert!(h.shows("Saved") && !h.shows("Boxxy News:"));
    h.wait(3.5);
    assert!(h.shows("Boxxy News:") && !h.shows("Saved"));

    let toast = shown(&h).expect("toast");
    h.click(&format!("toast-item-{toast}-close"));
    assert_eq!(h.take_news_jobs(), [NewsJob::MarkDismissed(id)]);
    h.wait(0.5);
    assert!(!h.shows("Boxxy News:"));

    h.news(NewsUpdate::Articles(articles));
    let toast = shown(&h).expect("toast");
    h.click(&format!("toast-action-{toast}"));
    let win = h.rt.state.live.window.borrow();
    assert!(win.boxxy_news_dialog.open && win.toast_region.news().is_none());
}

#[test]
fn a_toast_waits_under_the_pointer() {
    let _serial = serial();
    let mut h = Harness::new("toast-hover");
    h.notice("Saved");
    let id = {
        let win = h.rt.state.live.window.borrow();
        win.toast_region.queue[0].id.clone()
    };
    let (x, y) = h.rt.find(&format!("toast-item-{id}")).expect("toast");
    h.rt.pointer_move(x, y);
    h.wait(5.0);
    assert!(h.shows("Saved"));
    h.rt.pointer_move(5.0, 200.0);
    h.wait(2.5);
    assert!(h.shows("Saved"));
    h.wait(1.0);
    assert!(!h.shows("Saved"));
}

#[test]
fn an_update_opens_whats_new() {
    let _serial = serial();
    let mut h = Harness::with_size("update-opens-news", (1000.0, 720.0));
    let demo = demo_whats_new_state();
    h.news(NewsUpdate::Updated {
        range: demo.range,
        cached: demo.summary,
    });
    assert!(h.rt.state.live.window.borrow().whats_new_dialog.open);
    assert!(h.shows("COMMITS IN THIS UPDATE"));
    assert!(h.take_news_jobs().contains(&NewsJob::LoadArt));
}

#[test]
fn the_agent_and_a_broken_model_are_heard() {
    use boxxy_claw_protocol::{DaemonNotification, DaemonNotificationLevel};
    use boxxy_models::ModelProvider;
    let _serial = serial();
    let mut h = Harness::new("agent-toast");
    let level = DaemonNotificationLevel::Error;
    let notif = DaemonNotification::new("mcp", level, "MCP", "github-mcp has stopped.");
    let event = LiveEvent::DaemonNotification(Box::new(notif));
    let _ = h.rt.state.live.tx.try_send(event);
    h.wait(0.5);
    assert!(h.shows("github-mcp has stopped."));
    h.wait(7.0);
    assert!(!h.shows("github-mcp has stopped."));

    let before = boxxy_settings::Settings::load();
    let broken = boxxy_settings::Settings::update(|s| {
        s.claw_model = None;
        s.character_models
            .insert("levi-kujo".into(), ModelProvider::Ollama("llama3".into()));
    });
    h.wait(0.5);
    let reason = broken.default_model_broken_reason().expect("reason");
    assert!(h.shows(&reason) && h.shows("Select Models"));
    boxxy_settings::Settings::update(|s| *s = (*before).clone());
    h.wait(0.5);
    assert!(!h.shows(&reason));
}

#[test]
fn the_first_start_offers_the_styles_and_applies_the_picked_one() {
    let _serial = serial();
    let mut h = Harness::with_size("welcome-style", (1000.0, 720.0));
    let style = || boxxy_settings::Settings::load().interface_style;
    let welcome = |h: &Harness| h.rt.state.live.window.borrow().welcome_dialog.open;
    let _ = boxxy_settings::Settings::update(|s| s.interface_style = InterfaceStyle::Theme);
    h.news(NewsUpdate::FirstStart);
    assert!(welcome(&h));

    h.click("welcome-lets-go-btn");
    h.wait(0.5);
    assert!(h.shows("Pick Your Style"));
    assert!(h.rt.find("welcome-lets-go-btn").is_none(), "slid out");
    h.click("welcome-style-soft");
    assert_eq!(style(), InterfaceStyle::Soft);
    h.click("welcome-style-glass");
    assert_eq!(style(), InterfaceStyle::Glass);
    // Boxxy's own themes are tactile, and another theme may still bring its own style.
    h.click("welcome-style-tactile");
    assert_eq!(style(), InterfaceStyle::Theme);
    assert!(welcome(&h), "trying styles keeps it open");
    h.click("welcome-start-btn");
    assert!(!welcome(&h));

    h.window_action(WindowAction::OpenWelcome);
    assert!(h.rt.find("welcome-lets-go-btn").is_some(), "starts over");
    h.key(Key::Escape, PLAIN);
    assert!(!welcome(&h));
    h.assert_pty_silent();
}
