//! The **Boxxy News** dialog (`win.boxxy-news`): the list of articles that `boxxy-broadcast` keeps
//! for reading offline, and a reader built on [`StructuredViewerState::new_remote_safe`].

#![forbid(unsafe_code)]

use std::f32::consts::FRAC_PI_4;

use boxxy_broadcast::StoredBroadcastArticle;
use boxxy_core_widgets::{PillCtaButton, TactileButton, TactileTone, boxxy_spinner};
use boxxy_themes::{BoxxyTokens, boxxy_tokens, type_scale};
use boxxy_viewer::{StructuredViewerState, ViewerAction, structured_viewer_view};
use chrono::Utc;
use rune::{Color, El, SurfaceFit, col, el, row, text};
use rune_kit::Kit;

use crate::dialog_parts::{
    dialog_art, dialog_frame, dialog_scroll, divider, flat_button, full_date, hero_badge,
    load_dialog_art, max_dialog_height, page_button, relative_date,
};

const NEWS_URL: &str = "https://boxxy.dev/news/";
const DIALOG_WIDTH: f32 = 680.0;
const HERO_HEIGHT: f32 = 136.0;
const MASCOT_SIZE: f32 = 116.0;
const LIST_MAX_HEIGHT: f32 = 480.0;
const READER_PADDING: f32 = 28.0;

/// Actions emitted by [`boxxy_news_dialog_view`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BoxxyNewsAction {
    Close,
    Refresh,
    SelectArticle(String),
    BackToList,
    OpenExternalUrl(String),
    Viewer(ViewerAction),
}

/// What the host has to do after [`BoxxyNewsDialogState::apply`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BoxxyNewsEffect {
    Refresh,
    MarkRead(String),
    OpenUrl(String),
}

/// State for the **Boxxy News** dialog.
#[derive(Clone, Debug)]
pub struct BoxxyNewsDialogState {
    pub open: bool,
    /// Newest first.
    pub articles: Vec<StoredBroadcastArticle>,
    /// The article being read. It may still have to arrive.
    pub selected_article_id: Option<String>,
    pub viewer: StructuredViewerState,
    /// The service is being asked for new articles.
    pub refreshing: bool,
    /// The service could not be reached the last time.
    pub offline: bool,
}

impl Default for BoxxyNewsDialogState {
    fn default() -> Self {
        Self::new()
    }
}

impl BoxxyNewsDialogState {
    #[must_use]
    pub fn new() -> Self {
        Self {
            open: false,
            articles: Vec::new(),
            selected_article_id: None,
            viewer: StructuredViewerState::new_remote_safe(),
            refreshing: false,
            offline: false,
        }
    }

    /// Opens the list, or an article.
    pub fn open(&mut self, article_id: Option<String>) {
        self.open = true;
        self.selected_article_id = article_id;
        if let Some(article) = self.selected() {
            let body = article.body_md.clone();
            self.viewer.set_markdown(&body);
        }
    }

    /// Takes a new list. An open article stays open, or is replaced by its new revision.
    pub fn set_articles(
        &mut self,
        articles: Vec<StoredBroadcastArticle>,
    ) -> Option<BoxxyNewsEffect> {
        self.articles = articles;
        let body = self.selected()?.body_md.clone();
        if self.viewer.raw_markdown != body {
            self.viewer.set_markdown(&body);
        }
        self.mark_selected_read()
    }

    /// Notes how a refresh ended. An article that has not arrived by now does not exist.
    pub fn refreshed(&mut self, offline: bool) {
        self.refreshing = false;
        self.offline = offline;
        if self.selected().is_none() {
            self.selected_article_id = None;
        }
    }

    fn selected_index(&self) -> Option<usize> {
        let id = self.selected_article_id.as_deref()?;
        self.articles.iter().position(|a| a.id == id)
    }

    fn selected(&self) -> Option<&StoredBroadcastArticle> {
        self.articles.get(self.selected_index()?)
    }

    fn mark_selected_read(&mut self) -> Option<BoxxyNewsEffect> {
        let index = self.selected_index()?;
        let article = &mut self.articles[index];
        if article.disposition == "read" {
            return None;
        }
        article.disposition = "read".to_string();
        Some(BoxxyNewsEffect::MarkRead(article.id.clone()))
    }

    /// Goes back one step: to the list, then out of the dialog.
    pub fn press_escape(&mut self) {
        if self.selected_article_id.take().is_none() {
            self.open = false;
        }
    }

    pub fn apply(&mut self, action: BoxxyNewsAction) -> Option<BoxxyNewsEffect> {
        match action {
            BoxxyNewsAction::Close => self.open = false,
            BoxxyNewsAction::Refresh if self.refreshing => {}
            BoxxyNewsAction::Refresh => {
                self.refreshing = true;
                return Some(BoxxyNewsEffect::Refresh);
            }
            BoxxyNewsAction::SelectArticle(id) => {
                self.open(Some(id));
                return self.mark_selected_read();
            }
            BoxxyNewsAction::BackToList => self.selected_article_id = None,
            BoxxyNewsAction::OpenExternalUrl(url) => {
                return url
                    .starts_with("https://")
                    .then_some(BoxxyNewsEffect::OpenUrl(url));
            }
            BoxxyNewsAction::Viewer(action) => {
                self.viewer.apply_action(action);
            }
        }
        None
    }

    /// The line under the title.
    fn greeting(&self) -> String {
        let unread = self.articles.iter().filter(|a| a.is_unread()).count();
        match (self.articles.len(), unread) {
            (0, _) if self.refreshing => "Looking for fresh stories…".to_string(),
            (0, _) => "Little updates from our box to yours.".to_string(),
            _ if self.offline => "You're offline, so here are the stories we saved for you.".into(),
            (_, 0) => "You're all caught up. Thanks for being here!".to_string(),
            (_, 1) => "A new story is waiting for you.".to_string(),
            (_, unread) => format!("{unread} new stories are waiting for you."),
        }
    }
}

/// The picture and colors of an article's category.
struct Category {
    label: String,
    icon: &'static str,
    fill: Color,
    fg: Color,
}

impl Category {
    fn new(category: &str, tok: &BoxxyTokens) -> Self {
        let name = category.trim().to_ascii_lowercase();
        let (icon, fill, fg) = match name.as_str() {
            "feature" => (
                "boxxy-up-arrow-in-a-star-symbolic",
                tok.secondary,
                tok.secondary_fg,
            ),
            "community" => ("boxxy-chat-symbolic", tok.highlight, tok.highlight_fg),
            "security" => (
                "boxxy-lock-symbolic",
                tok.destructive_bg,
                tok.destructive_fg,
            ),
            "maintenance" => ("boxxy-build-circle-symbolic", tok.window_bg, tok.window_fg),
            _ => ("boxxy-comic-bubble-symbolic", tok.accent, tok.accent_fg),
        };
        let label = if name.is_empty() { "news" } else { &name };
        Self {
            label: label.to_ascii_uppercase(),
            icon,
            fill,
            fg,
        }
    }

    fn pill(&self, tok: &BoxxyTokens) -> El {
        sticker(&self.label, self.fill, self.fg, tok)
    }

    fn tile(&self, tok: &BoxxyTokens) -> El {
        el().size(42.0, 42.0)
            .radius(12.0)
            .center()
            .fill(self.fill)
            .border(tok.border_width, tok.control_border)
            .child(boxxy_gpa::icon_el(self.icon, 20.0, self.fg))
    }
}

fn sticker(label: &str, fill: Color, fg: Color, tok: &BoxxyTokens) -> El {
    el().px(8.0)
        .py(2.0)
        .radius(9999.0)
        .fill(fill)
        .border(tok.thin_border, tok.control_border)
        .child(
            text(label)
                .font(type_scale::em(0.68, 800.0).tracking(0.5))
                .color(fg),
        )
}

/// Renders the **Boxxy News** dialog.
#[must_use]
pub fn boxxy_news_dialog_view<S: 'static>(
    state: &BoxxyNewsDialogState,
    window_w: f32,
    window_h: f32,
    kit: &Kit,
    on_action: impl Fn(&mut S, BoxxyNewsAction) + Clone + 'static,
) -> Option<El> {
    if !state.open {
        return None;
    }
    let content = match state.selected_index() {
        Some(index) => reader(state, index, (window_w, window_h), kit, &on_action),
        None => list_page(state, kit, &on_action),
    };
    Some(dialog_frame(
        "boxxy-news-dialog",
        DIALOG_WIDTH,
        (window_w, window_h),
        content,
        kit,
        move |s: &mut S| on_action(s, BoxxyNewsAction::Close),
    ))
}

fn list_page<S: 'static>(
    state: &BoxxyNewsDialogState,
    kit: &Kit,
    on_action: &(impl Fn(&mut S, BoxxyNewsAction) + Clone + 'static),
) -> El {
    let tok = boxxy_tokens(kit);
    let body = if state.articles.is_empty() {
        nothing_yet(state, &tok)
    } else {
        article_list(state, &tok, on_action)
    };
    col()
        .key("boxxy-news-list-page")
        .child(hero(state, kit, on_action))
        .child(divider(&tok))
        .child(
            col()
                .w_full()
                .min_h(0.0)
                .shrink()
                .px(20.0)
                .pt(16.0)
                .pb(18.0)
                .gap(14.0)
                .child(body)
                .child(footer(
                    "boxxy-news-web",
                    "View all news on boxxy.dev",
                    NEWS_URL.to_string(),
                    kit,
                    on_action,
                )),
        )
}

fn hero<S: 'static>(
    state: &BoxxyNewsDialogState,
    kit: &Kit,
    on_action: &(impl Fn(&mut S, BoxxyNewsAction) + Clone + 'static),
) -> El {
    let tok = boxxy_tokens(kit);
    let mut refresh = TactileButton::header_icon(
        "boxxy-news-refresh",
        "boxxy-view-refresh-symbolic",
        "Look for new stories",
    )
    .disabled(state.refreshing)
    .build(kit)
    .help("Look for new stories");
    if !state.refreshing {
        let on_action = on_action.clone();
        refresh = refresh.on_press(move |s: &mut S| on_action(s, BoxxyNewsAction::Refresh));
    }
    let mascot = dialog_art().and_then(|art| art.mascot.as_ref());
    let mascot = mascot.map(|mascot| {
        el().size(MASCOT_SIZE, MASCOT_SIZE)
            .pin(None, None, Some(78.0), Some(8.0))
            .pixels_fit(mascot, SurfaceFit::Fit)
    });
    row()
        .w_full()
        .h(HERO_HEIGHT)
        .pl(24.0)
        .pr(20.0)
        .items_center()
        .justify_between()
        .linear_gradient(
            FRAC_PI_4 * 3.0,
            [
                (0.0, tok.accent.alpha(0.34)),
                (0.55, tok.secondary.alpha(0.24)),
                (1.0, tok.highlight.alpha(0.34)),
            ],
        )
        .children(mascot)
        .child(
            col()
                .items_start()
                .gap(8.0)
                .child(hero_badge("BOXXY BROADCASTS", &tok))
                .child(
                    text("Boxxy News")
                        .font(type_scale::TITLE_1)
                        .color(tok.popover_fg),
                )
                .child(
                    text(state.greeting())
                        .key("boxxy-news-greeting")
                        .font(type_scale::em(0.92, 500.0))
                        .color(tok.popover_fg.alpha(0.82)),
                ),
        )
        .child(refresh)
}

fn nothing_yet(state: &BoxxyNewsDialogState, tok: &BoxxyTokens) -> El {
    let page = col()
        .key("boxxy-news-empty")
        .w_full()
        .h(220.0)
        .shrink()
        .items_center()
        .justify_center()
        .gap(10.0);
    if state.refreshing {
        return page.child(boxxy_spinner(32.0));
    }
    let (icon, title, line) = if state.offline {
        (
            "boxxy-globe-symbolic",
            "We Can't Reach the News Desk",
            "Check your connection, then try again with the button above.",
        )
    } else {
        (
            "boxxy-comic-bubble-symbolic",
            "It's Quiet in Here",
            "New features and community stories will show up in this spot.",
        )
    };
    page.child(boxxy_gpa::icon_el(icon, 42.0, tok.popover_fg.alpha(0.5)))
        .child(text(title).font(type_scale::TITLE_4).color(tok.popover_fg))
        .child(
            text(line)
                .font(type_scale::SUBTITLE)
                .color(tok.popover_fg.alpha(0.7)),
        )
}

fn article_list<S: 'static>(
    state: &BoxxyNewsDialogState,
    tok: &BoxxyTokens,
    on_action: &(impl Fn(&mut S, BoxxyNewsAction) + Clone + 'static),
) -> El {
    let now = Utc::now();
    // The cards' hard shadows would be cut off without the padding.
    let mut list = col().w_full().pr(3.0).pb(4.0).gap(10.0);
    for article in &state.articles {
        list = list.child(article_card(article, now, tok, on_action));
    }
    list = list.child(
        text("That's all for now. Have a lovely day ♥")
            .font(type_scale::CAPTION)
            .color(tok.popover_fg.alpha(0.6))
            .w_full()
            .pt(6.0)
            .align(rune::Align::Center),
    );
    dialog_scroll("boxxy-news-list".to_string(), LIST_MAX_HEIGHT, list, tok)
}

fn article_card<S: 'static>(
    article: &StoredBroadcastArticle,
    now: chrono::DateTime<Utc>,
    tok: &BoxxyTokens,
    on_action: &(impl Fn(&mut S, BoxxyNewsAction) + Clone + 'static),
) -> El {
    let category = Category::new(&article.category, tok);
    let unread = article.is_unread();
    let meta = row()
        .items_center()
        .gap(8.0)
        .child(category.pill(tok))
        .child(
            text(relative_date(&article.published_at, now))
                .font(type_scale::CAPTION)
                .color(tok.card_fg.alpha(0.65)),
        )
        .children(unread.then(|| {
            row()
                .items_center()
                .gap(5.0)
                .child(el().size(8.0, 8.0).radius(4.0).fill(tok.accent))
                .child(
                    text("New")
                        .font(type_scale::CAPTION_HEADING)
                        .color(tok.card_fg),
                )
        }));
    let label = if unread {
        format!("{}, new", article.title)
    } else {
        article.title.clone()
    };
    let (on_action, id) = (on_action.clone(), article.id.clone());
    let panel = tok.panel(tok.card_bg, tok.popover_bg);
    row()
        .key(format!("boxxy-news-item-{}", article.slug))
        .role("button")
        .label(label)
        .focusable(true)
        .press_on_return()
        .hover_group()
        .w_full()
        .items_center()
        .gap(14.0)
        .px(14.0)
        .py(13.0)
        .radius(12.0)
        .fill(panel)
        .hover_fill(tok.hover_on(panel, tok.card_fg))
        .border(tok.border_width, tok.panel_border)
        .box_shadow(tok.shadow_control)
        .press_offset(tok.press_shift, tok.press_shift)
        .on_press(move |s: &mut S| on_action(s, BoxxyNewsAction::SelectArticle(id.clone())))
        .child(category.tile(tok))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .shrink()
                .gap(6.0)
                .child(meta)
                .child(
                    text(article.title.as_str())
                        .font(type_scale::em(1.02, if unread { 700.0 } else { 600.0 }).lh(20.0))
                        .color(tok.card_fg)
                        .shrink()
                        .max_lines(2),
                ),
        )
        .child(
            boxxy_gpa::icon_el("boxxy-right-symbolic", 14.0, tok.card_fg).group_opacity(0.45, 0.9),
        )
}

fn footer<S: 'static>(
    key: &str,
    label: &str,
    url: String,
    kit: &Kit,
    on_action: &(impl Fn(&mut S, BoxxyNewsAction) + Clone + 'static),
) -> El {
    let (on_web, on_close) = (on_action.clone(), on_action.clone());
    row()
        .w_full()
        .pr(3.0)
        .pb(2.0)
        .items_center()
        .justify_between()
        .child(
            flat_button(key, label, Some("boxxy-external-link-symbolic"), kit).on_press(
                move |s: &mut S| on_web(s, BoxxyNewsAction::OpenExternalUrl(url.clone())),
            ),
        )
        .child(
            PillCtaButton::new("boxxy-news-close", "Close")
                .tone(TactileTone::Default)
                .build(kit)
                .on_press(move |s: &mut S| on_close(s, BoxxyNewsAction::Close)),
        )
}

fn reader<S: 'static>(
    state: &BoxxyNewsDialogState,
    index: usize,
    window: (f32, f32),
    kit: &Kit,
    on_action: &(impl Fn(&mut S, BoxxyNewsAction) + Clone + 'static),
) -> El {
    let tok = boxxy_tokens(kit);
    let article = &state.articles[index];
    let turn = |key, step, label, target: Option<&StoredBroadcastArticle>| {
        let button = page_button(key, step, label, target.is_some(), kit);
        let Some(target) = target else { return button };
        let (on_action, id) = (on_action.clone(), target.id.clone());
        button.on_press(move |s: &mut S| on_action(s, BoxxyNewsAction::SelectArticle(id.clone())))
    };
    let newer = index.checked_sub(1).and_then(|i| state.articles.get(i));
    let older = state.articles.get(index + 1);
    let on_back = on_action.clone();
    let bar = row()
        .w_full()
        .px(20.0)
        .pt(14.0)
        .pb(12.0)
        .items_center()
        .justify_between()
        .child(
            flat_button("boxxy-news-back", "← Latest News", None, kit)
                .on_press(move |s: &mut S| on_back(s, BoxxyNewsAction::BackToList)),
        )
        .child(
            row()
                .items_center()
                .gap(4.0)
                .child(turn("boxxy-news-newer", -1, "Newer story", newer))
                .child(turn("boxxy-news-older", 1, "Older story", older)),
        );

    let category = Category::new(&article.category, &tok);
    let on_viewer = on_action.clone();
    let width = DIALOG_WIDTH.min(window.0 - 48.0) - 2.0 * (READER_PADDING + tok.border_width);
    let mut story = col()
        .w_full()
        .px(READER_PADDING)
        .pt(20.0)
        .pb(24.0)
        .gap(14.0)
        .child(
            row()
                .items_center()
                .gap(10.0)
                .child(category.pill(&tok))
                .child(
                    text(full_date(&article.published_at))
                        .font(type_scale::CAPTION)
                        .color(tok.popover_fg.alpha(0.65)),
                ),
        )
        .child(
            text(article.title.as_str())
                .font(type_scale::TITLE_2.lh(28.0))
                .color(tok.popover_fg)
                .w_full()
                .wrap()
                .selectable(true),
        )
        .child(structured_viewer_view(
            &state.viewer,
            width.max(280.0),
            kit,
            move |s: &mut S, action, _| on_viewer(s, BoxxyNewsAction::Viewer(action)),
        ));
    if let (Some(label), Some(url)) = (&article.action_label, &article.action_url) {
        let (on_link, url) = (on_action.clone(), url.clone());
        story = story.child(
            row().w_full().pt(4.0).child(
                TactileButton::new("boxxy-news-cta", label.as_str())
                    .icon("boxxy-external-link-symbolic")
                    .tone(TactileTone::Suggested)
                    .build(kit)
                    .help(url.as_str())
                    .on_press(move |s: &mut S| {
                        on_link(s, BoxxyNewsAction::OpenExternalUrl(url.clone()));
                    }),
            ),
        );
    }
    story = story.child(
        text("Thanks for reading ♥")
            .font(type_scale::CAPTION)
            .color(tok.popover_fg.alpha(0.6))
            .pt(4.0),
    );

    col()
        .key("boxxy-news-reader")
        .child(bar)
        .child(divider(&tok))
        .child(dialog_scroll(
            format!("boxxy-news-story-{}", article.id),
            (max_dialog_height(window.1) - 130.0).min(560.0),
            story,
            &tok,
        ))
        .child(divider(&tok))
        .child(row().w_full().px(20.0).py(14.0).child(footer(
            "boxxy-news-web-article",
            "Read on boxxy.dev",
            format!("{NEWS_URL}#{}", article.slug),
            kit,
            on_action,
        )))
}

/// A [`BoxxyNewsDialogState`] for headless `--snap` scenes.
#[must_use]
pub fn demo_boxxy_news_state() -> BoxxyNewsDialogState {
    load_dialog_art();
    let article = |n: u8, slug: &str, title: &str, category: &str, day: &str, body: &str| {
        StoredBroadcastArticle {
            id: format!("00000000-0000-4000-8000-0000000000{n:02}"),
            slug: slug.to_string(),
            title: title.to_string(),
            summary: String::new(),
            body_md: body.to_string(),
            category: category.to_string(),
            status: "published".to_string(),
            notify: false,
            action_label: None,
            action_url: None,
            published_at: format!("{day}T12:00:00Z"),
            updated_at: format!("{day}T12:00:00Z"),
            revision: 1,
            cached_at_ms: 1_797_552_000_000,
            disposition: "read".to_string(),
        }
    };
    let mut newest = article(
        42,
        "boxxy-store",
        "The Boxxy Store is open!",
        "feature",
        "2026-11-18",
        "Characters, themes and skills from the community now live **inside Boxxy**.\n\n### What you can do\n\n- Meet new characters and let them move in\n- Try a theme before you keep it\n- Teach Claw new skills\n\nEvery package is checked before it is installed. To look around, open the Command Palette and type `Store`.\n",
    );
    newest.disposition = "pending".to_string();
    newest.action_label = Some("Visit the Store".to_string());
    newest.action_url = Some("https://boxxy.dev/store/".to_string());

    let mut state = BoxxyNewsDialogState::new();
    let _ = state.set_articles(vec![
        newest,
        article(
            41,
            "community-themes",
            "Twelve community themes that we can't stop looking at",
            "community",
            "2026-11-10",
            "You made these, and they are wonderful.\n",
        ),
        article(
            40,
            "hello",
            "Hello from Boxxy News",
            "news",
            "2026-11-02",
            "This is where we tell you what's going on.\n",
        ),
    ]);
    state.open(None);
    state
}
