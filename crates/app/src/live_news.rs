//! Loads what the What's New and Boxxy News dialogs show, and carries out what is pressed in them.
//! Files, the database and the network are only used away from the UI thread.

#![forbid(unsafe_code)]

use std::rc::Rc;
use std::sync::Arc;

use boxxy_broadcast::{BroadcastEvent, StoredBroadcastArticle, SyncTrigger};
use boxxy_claw_protocol::characters::has_available_character;
use boxxy_claw_protocol::{
    DaemonNotification, DaemonNotificationAction, DaemonNotificationLevel, DaemonNotificationTarget,
};
use boxxy_settings::{InterfaceStyle, ModelConfigState, Settings, take_first_boot_pending};
use boxxy_themes::ThemeStyle;
use boxxy_themes::app_theme::resolve_effective_app_theme;
use boxxy_viewer::ViewerEffect;
use boxxy_window::{
    BoxxyNewsAction, BoxxyNewsEffect, ChangelogSummary, ClawReader, CompareError, ContributorInfo,
    TabBarAction, ToastAction, ToastExitReason, ToastKind, WelcomeAction, WhatsNewEffect,
    WhatsNewRange, WindowAction, fetch_changelog_summary, fetch_contributor_avatars,
    has_run_before, load_cached_summary, load_dialog_art, load_last_range, save_last_summary,
    take_pending_range,
};
use rune::{Pixels, Tx};
use tokio::sync::broadcast::error::RecvError;

use crate::live::{LiveEvent, LiveSession};
use crate::windows;

pub(crate) enum NewsUpdate {
    /// The dialogs' pictures are decoded.
    ArtLoaded,
    Articles(Vec<StoredBroadcastArticle>),
    Refreshed {
        offline: bool,
    },
    /// The range to begin with, and what is known about it.
    WhatsNewOpened {
        range: WhatsNewRange,
        cached: Option<ChangelogSummary>,
    },
    /// Boxxy starts for the first time.
    FirstStart,
    /// Boxxy was updated since its last start.
    Updated {
        range: WhatsNewRange,
        cached: Option<ChangelogSummary>,
    },
    WhatsNewFetched {
        asked: WhatsNewRange,
        result: Result<(WhatsNewRange, ChangelogSummary), String>,
    },
    Avatars(Vec<(String, Pixels)>),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum NewsJob {
    LoadArt,
    /// Shows the saved articles, then asks for new ones.
    LoadArticles,
    RefreshArticles,
    MarkRead(String),
    /// The toast about this article was closed.
    MarkDismissed(String),
    /// Finds out whether this is the first start, or Boxxy was updated since the last one.
    FindUpdate,
    OpenWhatsNew,
    /// `fallback` allows other commits when GitHub does not know these.
    FetchWhatsNew {
        range: WhatsNewRange,
        fallback: bool,
    },
    FetchAvatars(Vec<ContributorInfo>),
}

/// Runs a [`NewsJob`]. Replaced in tests, which must not depend on the network.
pub(crate) type NewsRunner = Rc<dyn Fn(&LiveSession, NewsJob)>;

async fn fetch_whats_new(
    range: WhatsNewRange,
    fallback: bool,
) -> Result<(WhatsNewRange, ChangelogSummary), String> {
    let mut range = range;
    let mut result = fetch_changelog_summary(&range).await;
    // A build of one's own has commits that GitHub has never seen.
    if fallback && matches!(result, Err(CompareError::UnknownCommit)) {
        range = WhatsNewRange::latest();
        result = fetch_changelog_summary(&range).await;
    }
    let summary = result.map_err(|err| {
        log::warn!("Failed to fetch What's New for {}: {err}", range.label());
        match err {
            CompareError::UnknownCommit => format!("GitHub has no commits for {}", range.label()),
            CompareError::RateLimited => {
                "GitHub is taking a break from us. Try again in an hour.".to_string()
            }
            _ => "Could not reach GitHub. Check your connection.".to_string(),
        }
    })?;
    if summary.commits.is_empty() {
        return Err(format!("There are no commits in {}", range.label()));
    }
    let (kept_range, kept) = (range.clone(), summary.clone());
    let save = move || save_last_summary(&boxxy_sys_utils::get_config_dir(), &kept_range, &kept);
    let _ = tokio::task::spawn_blocking(save).await;
    Ok((range, summary))
}

impl LiveSession {
    /// Follows changes to the saved articles, which the background poller makes too.
    pub(crate) fn watch_news(&self) {
        let mut events = boxxy_broadcast::subscribe_events();
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn(async move {
            loop {
                match events.recv().await {
                    Ok(BroadcastEvent::Updated { .. }) | Err(RecvError::Lagged(_)) => {}
                    Err(RecvError::Closed) => return,
                }
                if updates.is_closed() {
                    return;
                }
                if let Ok(articles) = boxxy_broadcast::list_cached_articles().await {
                    updates.send(LiveEvent::News(NewsUpdate::Articles(articles)));
                }
            }
        });
    }

    fn run_news_job(&self, job: NewsJob) {
        let run = self.news_runner.borrow().clone();
        run(self, job);
    }

    /// The [`NewsRunner`] outside of tests.
    pub(crate) fn run_news(&self, job: NewsJob) {
        let updates = self.updates();
        let send = move |update| updates.send(LiveEvent::News(update));
        let runtime = boxxy_sys_utils::runtime();
        match job {
            NewsJob::LoadArt => {
                runtime.spawn_blocking(move || {
                    load_dialog_art();
                    send(NewsUpdate::ArtLoaded);
                });
            }
            NewsJob::LoadArticles => {
                runtime.spawn(async move {
                    if let Ok(articles) = boxxy_broadcast::list_cached_articles().await {
                        send(NewsUpdate::Articles(articles));
                    }
                    let fresh = boxxy_broadcast::sync_if_stale().await;
                    let offline = fresh.is_err();
                    if let Ok(articles) = fresh {
                        send(NewsUpdate::Articles(articles));
                    }
                    send(NewsUpdate::Refreshed { offline });
                });
            }
            NewsJob::RefreshArticles => {
                runtime.spawn(async move {
                    let fresh = boxxy_broadcast::sync_now(SyncTrigger::ManualRefresh).await;
                    let offline = fresh.is_err();
                    if let Ok(articles) = fresh {
                        send(NewsUpdate::Articles(articles));
                    }
                    send(NewsUpdate::Refreshed { offline });
                });
            }
            NewsJob::MarkRead(id) => {
                runtime.spawn(async move {
                    if let Err(err) = boxxy_broadcast::mark_article_read(&id).await {
                        log::warn!("Failed to mark the article {id} as read: {err}");
                    }
                });
            }
            NewsJob::MarkDismissed(id) => {
                runtime.spawn(async move {
                    if let Err(err) = boxxy_broadcast::mark_article_dismissed(&id).await {
                        log::warn!("Failed to mark the article {id} as dismissed: {err}");
                    }
                });
            }
            NewsJob::FindUpdate => {
                runtime.spawn_blocking(move || {
                    let config_dir = boxxy_sys_utils::get_config_dir();
                    let running = boxxy_cli::actions::version::git_hash();
                    // Older versions left the note about the first start behind.
                    let ran_before = has_run_before(&config_dir);
                    let first_start = take_first_boot_pending() && !ran_before;
                    let updated = take_pending_range(&config_dir, running);
                    if first_start {
                        // Scenes and tests show only what they are about.
                        if !cfg!(test) && !crate::harness::is_harness_run() {
                            send(NewsUpdate::FirstStart);
                        }
                    } else if let Some(range) = updated {
                        let cached = load_cached_summary(&config_dir, &range);
                        send(NewsUpdate::Updated { range, cached });
                    }
                });
            }
            NewsJob::OpenWhatsNew => {
                runtime.spawn_blocking(move || {
                    let config_dir = boxxy_sys_utils::get_config_dir();
                    let range =
                        load_last_range(&config_dir, boxxy_cli::actions::version::git_hash());
                    let cached = load_cached_summary(&config_dir, &range);
                    send(NewsUpdate::WhatsNewOpened { range, cached });
                });
            }
            NewsJob::FetchWhatsNew { range, fallback } => {
                runtime.spawn(async move {
                    let result = fetch_whats_new(range.clone(), fallback).await;
                    let asked = range;
                    send(NewsUpdate::WhatsNewFetched { asked, result });
                });
            }
            NewsJob::FetchAvatars(contributors) => {
                runtime.spawn(async move {
                    let avatars = fetch_contributor_avatars(&contributors).await;
                    if !avatars.is_empty() {
                        send(NewsUpdate::Avatars(avatars));
                    }
                });
            }
        }
    }

    /// Opens the Welcome dialog on the first start, and What's New after an update.
    pub(crate) fn show_update(&self) {
        if self.is_main {
            self.run_news_job(NewsJob::FindUpdate);
        }
    }

    /// Keeps the toast about the newest unseen article up to date. Returns `true` when it changed.
    pub(crate) fn sync_news_toast(&self) -> bool {
        let unseen = self.unseen_news.borrow();
        let article = unseen
            .as_ref()
            .filter(|_| self.news_allowed.get()() && windows::is_first(self))
            .map(|(id, title)| (id.as_str(), title.as_str()));
        self.window.borrow_mut().toast_region.show_news(article)
    }

    /// Warns when the default model stops working. Returns `true` when the toast changed.
    pub(crate) fn check_default_model(&self) -> bool {
        const KEY: &str = "broken-default-model";
        let settings = Settings::load();
        let (checked, known) = &mut *self.checked_model.borrow_mut();
        if checked.as_ref().is_some_and(|s| Arc::ptr_eq(s, &settings)) || !windows::is_first(self) {
            return false;
        }
        let reason = settings.default_model_broken_reason();
        *checked = Some(settings);
        if *known == reason {
            return false;
        }
        known.clone_from(&reason);
        let toasts = &mut self.window.borrow_mut().toast_region;
        let Some(reason) = reason else {
            return toasts.withdraw(KEY);
        };
        let level = DaemonNotificationLevel::Warning;
        let title = "Default AI model is broken";
        let mut notif = DaemonNotification::new(KEY, level, title, reason);
        notif.action = Some(DaemonNotificationAction {
            label: "Select Models".to_string(),
            target: DaemonNotificationTarget::OpenModelSelection {
                character_id: None,
                open_dreams: false,
            },
        });
        toasts.push_daemon_notification(notif);
        true
    }

    /// Uses `style` from now on. If the theme has it anyway, the setting keeps following the theme,
    /// so that other themes can still bring their own.
    fn pick_style(&self, style: ThemeStyle) {
        let dark = self.is_dark();
        let _ = Settings::update(|s| {
            let theme = resolve_effective_app_theme(&s.app_theme_id, s.follow_system_scheme, dark);
            s.interface_style = if theme.style == style {
                InterfaceStyle::Theme
            } else {
                match style {
                    ThemeStyle::Tactile => InterfaceStyle::Tactile,
                    ThemeStyle::Soft => InterfaceStyle::Soft,
                    ThemeStyle::Glass => InterfaceStyle::Glass,
                }
            };
        });
    }

    /// Takes the actions of both dialogs. Gives back any other action.
    pub(crate) fn take_news_action(&self, action: WindowAction) -> Option<WindowAction> {
        match action {
            WindowAction::Toast(ToastAction::Dismiss {
                ref id,
                reason: ToastExitReason::UserDismissed,
            }) => {
                let closed = self.window.borrow_mut().toast_region.dismiss(id);
                match closed.map(|t| t.kind) {
                    Some(ToastKind::News { article_id, .. }) => {
                        self.unseen_news.take();
                        self.run_news_job(NewsJob::MarkDismissed(article_id));
                    }
                    Some(ToastKind::Update(offer)) => Self::put_off_update(&offer.info),
                    _ => {}
                }
            }
            WindowAction::Welcome(WelcomeAction::PickStyle(style)) => self.pick_style(style),
            WindowAction::OpenBoxxyNews
            | WindowAction::Toast(ToastAction::OpenNewsArticle { .. }) => {
                if !matches!(action, WindowAction::OpenBoxxyNews) {
                    self.unseen_news.take();
                }
                self.window.borrow_mut().apply_action(action);
                self.run_news_job(NewsJob::LoadArt);
                self.window.borrow_mut().boxxy_news_dialog.refreshing = true;
                self.run_news_job(NewsJob::LoadArticles);
            }
            WindowAction::BoxxyNews(action @ BoxxyNewsAction::Viewer(_)) => {
                return Some(WindowAction::BoxxyNews(action));
            }
            WindowAction::BoxxyNews(action) => {
                let effect = {
                    let mut win = self.window.borrow_mut();
                    let effect = win.boxxy_news_dialog.apply(action);
                    win.sync_modal_toast_deferral();
                    effect
                };
                self.run_news_effect(effect);
            }
            WindowAction::OpenWhatsNew => {
                self.window.borrow_mut().apply_action(action);
                self.sync_claw_reader();
                self.run_news_job(NewsJob::LoadArt);
                self.run_news_job(NewsJob::OpenWhatsNew);
            }
            WindowAction::WhatsNew(action) => {
                let effect = {
                    let mut win = self.window.borrow_mut();
                    let effect = win.whats_new_dialog.apply(action);
                    win.sync_modal_toast_deferral();
                    effect
                };
                match effect {
                    Some(WhatsNewEffect::Fetch(range)) => {
                        let fallback = false;
                        self.run_news_job(NewsJob::FetchWhatsNew { range, fallback });
                    }
                    Some(WhatsNewEffect::OpenUrl(url)) => {
                        self.run_dialog_effect(ViewerEffect::OpenLink(url));
                    }
                    Some(WhatsNewEffect::Copy(text)) => {
                        self.run_dialog_effect(ViewerEffect::Copy(text));
                    }
                    Some(WhatsNewEffect::AskClaw(prompt)) => {
                        self.updates().send(LiveEvent::ReadWhatsNew(prompt));
                    }
                    None => {}
                }
            }
            other => return Some(other),
        }
        None
    }

    /// Only `poll` can reach the clipboard and open links.
    pub(crate) fn run_dialog_effect(&self, effect: ViewerEffect) {
        self.updates().send(LiveEvent::Viewer { effect, cwd: None });
    }

    fn run_news_effect(&self, effect: Option<BoxxyNewsEffect>) {
        match effect {
            Some(BoxxyNewsEffect::Refresh) => self.run_news_job(NewsJob::RefreshArticles),
            Some(BoxxyNewsEffect::MarkRead(id)) => self.run_news_job(NewsJob::MarkRead(id)),
            Some(BoxxyNewsEffect::OpenUrl(url)) => {
                self.run_dialog_effect(ViewerEffect::OpenLink(url));
            }
            None => {}
        }
    }

    pub(crate) fn handle_news_update(&self, update: NewsUpdate) {
        match update {
            NewsUpdate::ArtLoaded => {}
            NewsUpdate::Articles(articles) => {
                let unseen = articles
                    .iter()
                    .find(|a| a.disposition == "pending" && a.status == "published")
                    .map(|a| (a.id.clone(), a.title.clone()));
                self.unseen_news.replace(unseen);
                let effect = {
                    let news = &mut self.window.borrow_mut().boxxy_news_dialog;
                    if !news.open {
                        return;
                    }
                    news.set_articles(articles)
                };
                self.run_news_effect(effect);
            }
            NewsUpdate::Refreshed { offline } => {
                let news = &mut self.window.borrow_mut().boxxy_news_dialog;
                news.refreshed(offline);
            }
            NewsUpdate::FirstStart => {
                self.window
                    .borrow_mut()
                    .apply_action(WindowAction::OpenWelcome);
            }
            NewsUpdate::Updated { range, cached } => {
                self.window
                    .borrow_mut()
                    .apply_action(WindowAction::OpenWhatsNew);
                self.sync_claw_reader();
                self.run_news_job(NewsJob::LoadArt);
                self.handle_news_update(NewsUpdate::WhatsNewOpened { range, cached });
            }
            NewsUpdate::WhatsNewOpened { range, cached } => {
                // Other commits may be the latest ones by now.
                let fetch = cached.is_none() || !range.is_fixed();
                {
                    let dialog = &mut self.window.borrow_mut().whats_new_dialog;
                    if !dialog.open {
                        return;
                    }
                    let loading = cached.is_none();
                    dialog.show_range(range.clone(), cached, loading);
                }
                self.load_avatars();
                if fetch {
                    let fallback = true;
                    self.run_news_job(NewsJob::FetchWhatsNew { range, fallback });
                }
            }
            NewsUpdate::WhatsNewFetched { asked, result } => {
                self.window
                    .borrow_mut()
                    .whats_new_dialog
                    .fetched(&asked, result);
                self.load_avatars();
            }
            NewsUpdate::Avatars(avatars) => {
                let dialog = &mut self.window.borrow_mut().whats_new_dialog;
                dialog.avatars.extend(avatars);
            }
        }
    }

    /// Fetches the pictures that are not there yet.
    fn load_avatars(&self) {
        let missing: Vec<_> = {
            let win = self.window.borrow();
            let dialog = &win.whats_new_dialog;
            let people = dialog.summary.iter().flat_map(|s| &s.contributors);
            people
                .filter(|p| p.avatar_url.is_some() && !dialog.avatars.contains_key(&p.login))
                .cloned()
                .collect()
        };
        if !missing.is_empty() {
            self.run_news_job(NewsJob::FetchAvatars(missing));
        }
    }

    /// Tells What's New whether Claw could read it out. Returns `true` when that changed.
    pub(crate) fn sync_claw_reader(&self) -> bool {
        let dialog = &mut self.window.borrow_mut().whats_new_dialog;
        if !dialog.open {
            return false;
        }
        let settings = Settings::load();
        let model = settings.resolve_model_state(&settings.claw_model);
        let reader = if !matches!(model, ModelConfigState::Ready(_)) {
            ClawReader::NoModel
        } else if has_available_character(None) {
            ClawReader::Ready
        } else {
            ClawReader::NoCharacter
        };
        std::mem::replace(&mut dialog.claw, reader) != reader
    }

    /// Has the first free character read the news out, in the active pane if it is idle there and
    /// otherwise in a new tab.
    pub(crate) fn read_whats_new(&self, prompt: String, tx: &mut Tx) {
        let idle_pane = |live: &Self| {
            let win = live.window.borrow();
            let pane = win.active_tab()?.terminal.active_pane()?;
            (!pane.is_claw_active).then(|| (pane.id.clone(), pane.backend.is_some()))
        };
        let target = idle_pane(self).or_else(|| {
            self.handle_window_action(WindowAction::TabBar(TabBarAction::NewTab));
            idle_pane(self)
        });
        let Some((pane_id, has_shell)) = target else {
            return;
        };
        if let Some(pane) = self.window.borrow_mut().pane_mut(&pane_id) {
            pane.set_claw_intent(prompt);
            pane.reveal_claw_drawer();
        }
        // A new tab starts it with its shell.
        if has_shell {
            self.start_claw_intent(&pane_id, tx);
        }
    }

    /// Escape in one of the dialogs. Returns `true` when one was open.
    pub(crate) fn escape_news_dialogs(&self) -> bool {
        let mut win = self.window.borrow_mut();
        // News is drawn above What's New.
        if win.boxxy_news_dialog.open {
            win.boxxy_news_dialog.press_escape();
        } else if win.whats_new_dialog.open {
            win.whats_new_dialog.press_escape();
        } else if win.welcome_dialog.open {
            win.welcome_dialog.close();
        } else {
            return false;
        }
        win.sync_modal_toast_deferral();
        true
    }
}
