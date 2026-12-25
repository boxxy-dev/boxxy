//! The **What's New** dialog: a banner with the commit range, five tiles of statistics, and the
//! commits of the update, each with a page for its full message.

#![forbid(unsafe_code)]

use std::f32::consts::FRAC_PI_2;

use boxxy_core_widgets::{EditField, PillCtaButton, TactileButton, TactileTone, boxxy_spinner};
use boxxy_themes::{BoxxyTokens, boxxy_tokens, type_scale};
use chrono::Utc;
use rune::{Color, El, Pixels, SurfaceFit, col, el, row, text};
use rune_kit::{Kit, TextInput};

use crate::dialog_parts::{
    dialog_art, dialog_frame, dialog_scroll, divider, flat_button, hero_badge, max_dialog_height,
    page_button, relative_date,
};
use crate::whats_new::{
    ChangelogSummary, CommitEntry, ContributorInfo, commit_url, contributors_url, sponsor_url,
};
use crate::whats_new_dialog::{ClawReader, WhatsNewAction, WhatsNewDialogState};

const DIALOG_WIDTH: f32 = 700.0;
const HERO_HEIGHT: f32 = 200.0;
/// The body's height while it loads, so that the dialog barely changes size afterwards.
const LOADING_HEIGHT: f32 = 340.0;
const COMMITS_MAX_HEIGHT: f32 = 252.0;
/// Pictures that fit beside the number of contributors.
const SHOWN_AVATARS: usize = 3;
const AVATAR_SIZE: f32 = 22.0;
/// Readable on the cards of dark and of light themes.
const ADDED: [u32; 2] = [0x4a_de80, 0x15_803d];
const REMOVED: [u32; 2] = [0xf8_7171, 0xb9_1c1c];
const HEART: u32 = 0xf4_72b6;

/// The fields for the two ends of the range.
pub struct RangeFields<'a, S> {
    pub from: EditField<'a, S>,
    pub to: EditField<'a, S>,
}

/// Renders the **What's New** dialog. Without `fields` the range cannot be changed.
#[must_use]
pub fn whats_new_dialog_view<S: 'static>(
    state: &WhatsNewDialogState,
    fields: Option<&RangeFields<'_, S>>,
    window_w: f32,
    window_h: f32,
    kit: &Kit,
    on_action: impl Fn(&mut S, WhatsNewAction) + Clone + 'static,
) -> Option<El> {
    if !state.open {
        return None;
    }
    let content = match state
        .selected
        .and_then(|row| Some((row, state.commit(row)?)))
    {
        Some((row, commit)) => commit_page(state, row, commit, window_h, kit, &on_action),
        None => overview(state, fields, kit, &on_action),
    };
    Some(dialog_frame(
        "whats-new-dialog",
        DIALOG_WIDTH,
        (window_w, window_h),
        content,
        kit,
        move |s: &mut S| on_action(s, WhatsNewAction::Close),
    ))
}

fn overview<S: 'static>(
    state: &WhatsNewDialogState,
    fields: Option<&RangeFields<'_, S>>,
    kit: &Kit,
    on_action: &(impl Fn(&mut S, WhatsNewAction) + Clone + 'static),
) -> El {
    let tok = boxxy_tokens(kit);
    let body = match &state.summary {
        Some(summary) if !state.loading => col()
            .w_full()
            .min_h(0.0)
            .shrink()
            .gap(14.0)
            .child(stats_row(state, summary, &tok, on_action))
            .child(commits_list(state, &tok, on_action)),
        _ => waiting(state, &tok),
    };
    col()
        .key("whats-new-overview")
        .child(hero(state, fields, kit, on_action))
        .child(divider(&tok))
        .child(
            col()
                .w_full()
                .min_h(0.0)
                .shrink()
                .px(20.0)
                .pt(16.0)
                .pb(20.0)
                .gap(14.0)
                .child(body)
                .child(footer(state, kit, on_action)),
        )
}

fn hero<S: 'static>(
    state: &WhatsNewDialogState,
    fields: Option<&RangeFields<'_, S>>,
    kit: &Kit,
    on_action: &(impl Fn(&mut S, WhatsNewAction) + Clone + 'static),
) -> El {
    let tok = boxxy_tokens(kit);
    let banner = dialog_art().and_then(|art| art.banner.as_ref());
    let mut hero = el().w_full().h(HERO_HEIGHT).fill(tok.card_bg);
    if let Some(banner) = banner {
        hero = hero.child(
            el().absolute(0.0, 0.0)
                .w_full()
                .h_full()
                .pixels_fit(banner, SurfaceFit::Fill),
        );
    }
    let range = match (&state.draft, fields) {
        (Some(_), Some(fields)) => range_fields(fields, kit, on_action),
        _ => range_pill(state, fields.is_some(), &tok, on_action),
    };
    let subtitle = if state.claw == ClawReader::NoModel {
        "Hot out of the compiler! Copy the prompt below."
    } else {
        "Hot out of the compiler! Take the tour."
    };
    hero.child(el().absolute(0.0, 0.0).w_full().h_full().linear_gradient(
        FRAC_PI_2,
        [
            (0.0, tok.window_bg.alpha(0.72)),
            (0.36, tok.window_bg.alpha(0.40)),
            (0.60, tok.window_bg.alpha(0.0)),
        ],
    ))
    .child(
        col()
            .absolute(0.0, 0.0)
            .h_full()
            .pl(24.0)
            .justify_center()
            .items_start()
            .gap(10.0)
            .child(hero_badge("FRESH UPDATE", &tok))
            .child(
                text("Boxxy Leveled Up!")
                    .font(type_scale::TITLE_1)
                    .color(tok.window_fg)
                    .text_shadow(0.0, 1.0, 3.0, tok.window_bg.alpha(0.55)),
            )
            .child(range)
            .child(
                el().px(8.0)
                    .py(3.0)
                    .radius(6.0)
                    .fill(tok.window_bg.alpha(0.66))
                    .child(
                        text(subtitle)
                            .font(type_scale::CAPTION)
                            .color(tok.window_fg.alpha(0.88)),
                    ),
            ),
    )
}

fn range_pill<S: 'static>(
    state: &WhatsNewDialogState,
    editable: bool,
    tok: &BoxxyTokens,
    on_action: &(impl Fn(&mut S, WhatsNewAction) + Clone + 'static),
) -> El {
    let label = if state.range.is_valid() {
        state.range.label()
    } else {
        "…".to_string()
    };
    let pill = row()
        .key("whats-new-range")
        .items_center()
        .gap(8.0)
        .min_h(28.0)
        .px(10.0)
        .radius(8.0)
        .fill(tok.control_bg)
        .border(tok.border_width, tok.control_border)
        .box_shadow(tok.shadow_control)
        .child(
            text(label)
                .font(type_scale::em(0.85, 700.0).mono())
                .color(tok.card_fg),
        );
    if !editable || state.loading {
        return pill;
    }
    let on_action = on_action.clone();
    pill.child(boxxy_gpa::icon_el(
        "boxxy-document-edit-symbolic",
        13.0,
        tok.card_fg.alpha(0.65),
    ))
    .role("button")
    .label("Customize commit range")
    .help("Customize commit range")
    .focusable(true)
    .press_on_return()
    .hover_fill(tok.surface_hover)
    .hover_border(tok.accent)
    .press_offset(tok.press_shift, tok.press_shift)
    .on_press(move |s: &mut S| on_action(s, WhatsNewAction::EditRange))
}

fn range_fields<S: 'static>(
    fields: &RangeFields<'_, S>,
    kit: &Kit,
    on_action: &(impl Fn(&mut S, WhatsNewAction) + Clone + 'static),
) -> El {
    let tok = boxxy_tokens(kit);
    let field = |key: &'static str,
                 label: &'static str,
                 field: &EditField<'_, S>,
                 typed: fn(String) -> WhatsNewAction| {
        let (access, read) = (field.access.clone(), field.access.clone());
        let (on_change, on_submit) = (on_action.clone(), on_action.clone());
        let input = TextInput::new(field.edit)
            .plain()
            .width(None)
            .height(20.0)
            .text_style(type_scale::em(0.85, 500.0).mono().lh(18.0))
            .label(label)
            .on_edit(move |s: &mut S| access(s))
            .on_change(move |s: &mut S, _| {
                let value = read(s).text.clone();
                on_change(s, typed(value));
            })
            .on_submit(move |s: &mut S, _| on_submit(s, WhatsNewAction::FetchRange))
            .build(kit)
            .key(key)
            .w_full();
        let border = tok.field_border(field.edit.focused);
        row()
            .w(112.0)
            .min_h(28.0)
            .px(8.0)
            .items_center()
            .radius(7.0)
            .fill(tok.field(tok.card_bg, tok.popover_bg))
            .border(tok.border_width, border)
            .child(input)
    };
    let on_fetch = on_action.clone();
    row()
        .key("whats-new-range-fields")
        .items_center()
        .gap(6.0)
        .child(field(
            "whats-new-range-from",
            "From commit",
            &fields.from,
            WhatsNewAction::TypeFrom,
        ))
        .child(
            text("→")
                .font(type_scale::BODY)
                .color(tok.window_fg.alpha(0.7)),
        )
        .child(field(
            "whats-new-range-to",
            "To commit",
            &fields.to,
            WhatsNewAction::TypeTo,
        ))
        .child(
            TactileButton::header_icon(
                "whats-new-range-fetch",
                "boxxy-view-refresh-symbolic",
                "Fetch commits for this range",
            )
            .tone(TactileTone::Suggested)
            .build(kit)
            .size(32.0, 28.0)
            .help("Fetch commits for this range")
            .on_press(move |s: &mut S| on_fetch(s, WhatsNewAction::FetchRange)),
        )
}

/// What stands in for the statistics and commits while there are none.
fn waiting(state: &WhatsNewDialogState, tok: &BoxxyTokens) -> El {
    let page = col()
        .key("whats-new-waiting")
        .w_full()
        .h(LOADING_HEIGHT)
        .shrink()
        .items_center()
        .justify_center()
        .gap(14.0);
    let line = |line: &str| {
        text(line)
            .font(type_scale::BODY)
            .color(tok.popover_fg.alpha(0.7))
    };
    if state.loading {
        return page
            .child(boxxy_spinner(32.0))
            .child(line("Fetching update details from GitHub…"));
    }
    page.child(boxxy_gpa::icon_el(
        "boxxy-globe-symbolic",
        42.0,
        tok.popover_fg.alpha(0.5),
    ))
    .child(
        text("Could Not Load This Update")
            .font(type_scale::TITLE_4)
            .color(tok.popover_fg),
    )
    .children(state.notice.as_deref().map(line))
}

fn plural(count: usize, one: &'static str, many: &'static str) -> &'static str {
    if count == 1 { one } else { many }
}

fn stats_row<S: 'static>(
    state: &WhatsNewDialogState,
    summary: &ChangelogSummary,
    tok: &BoxxyTokens,
    on_action: &(impl Fn(&mut S, WhatsNewAction) + Clone + 'static),
) -> El {
    let big = |value: String, color: Color| {
        text(value)
            .font(type_scale::em(1.15, 800.0))
            .color(color)
            .shrink()
            .truncate()
    };
    let tile = |key: &str, value: El, caption: &str, is_link: bool| {
        let faint = tok.card_fg.alpha(0.65);
        let link_icon = || boxxy_gpa::icon_el("boxxy-external-link-symbolic", 11.0, faint);
        let caption = row()
            .items_center()
            .gap(4.0)
            .child(
                text(caption)
                    .font(type_scale::em(0.76, 600.0))
                    .color(faint)
                    .shrink()
                    .truncate(),
            )
            .children(is_link.then(link_icon));
        col()
            .key(key.to_string())
            .grow(1.0)
            .flex_basis(0.0)
            .min_w(0.0)
            .items_center()
            .justify_center()
            .px(6.0)
            .py(10.0)
            .gap(6.0)
            .radius(10.0)
            .fill(tok.panel(tok.card_bg, tok.popover_bg))
            .border(tok.border_width, tok.panel_border)
            .box_shadow(tok.shadow_control)
            .child(row().h(24.0).items_center().child(value))
            .child(caption)
    };
    let link = |tile: El, help: &str, url: String| {
        let on_action = on_action.clone();
        tile.role("button")
            .label(help)
            .help(help)
            .focusable(true)
            .press_on_return()
            .hover_fill(tok.surface_hover)
            .press_offset(tok.press_shift, tok.press_shift)
            .on_press(move |s: &mut S| on_action(s, WhatsNewAction::OpenUrl(url.clone())))
    };

    let shade = usize::from(!tok.card_is_dark);
    let lines_font = type_scale::em(0.92, 800.0).mono();
    let lines = row()
        .items_center()
        .gap(5.0)
        .child(
            text(format!("+{}", summary.additions))
                .font(lines_font)
                .color(Color::srgb(ADDED[shade])),
        )
        .child(
            text(format!("-{}", summary.deletions))
                .font(lines_font)
                .color(Color::srgb(REMOVED[shade])),
        );

    let people = summary.contributors.len();
    let mut avatars = row().items_center().gap(3.0);
    for person in summary.contributors.iter().take(SHOWN_AVATARS) {
        avatars = avatars.child(avatar(person, state.avatars.get(&person.login), tok));
    }
    let avatars = row()
        .items_center()
        .gap(6.0)
        .child(avatars)
        .child(big(people.to_string(), tok.card_fg));

    row()
        .key("whats-new-stats")
        .w_full()
        .gap(10.0)
        .child(link(
            tile(
                "whats-new-stat-commits",
                big(summary.total_commits.to_string(), tok.card_fg),
                plural(summary.total_commits, "Commit Diff", "Commits Diff"),
                true,
            ),
            "View commit diff on GitHub",
            state.range.compare_url(),
        ))
        .child(tile(
            "whats-new-stat-files",
            big(summary.files_changed.to_string(), tok.card_fg),
            plural(summary.files_changed, "File Touched", "Files Touched"),
            false,
        ))
        .child(tile("whats-new-stat-lines", lines, "Lines of Code", false))
        .child(link(
            tile(
                "whats-new-stat-contributors",
                avatars,
                plural(people, "Contributor", "Contributors"),
                true,
            ),
            "View contributors on GitHub",
            contributors_url(),
        ))
        .child(link(
            tile(
                "whats-new-stat-support",
                row()
                    .items_center()
                    .gap(5.0)
                    .child(
                        text("♥")
                            .font(type_scale::em(1.15, 800.0))
                            .color(Color::srgb(HEART)),
                    )
                    .child(big("Support".to_string(), tok.card_fg)),
                "Sponsor Boxxy",
                true,
            ),
            "Sponsor Boxxy development on GitHub",
            sponsor_url(),
        ))
}

fn avatar(person: &ContributorInfo, picture: Option<&Pixels>, tok: &BoxxyTokens) -> El {
    let round = el()
        .size(AVATAR_SIZE, AVATAR_SIZE)
        .radius(AVATAR_SIZE * 0.5)
        .help(format!("@{}", person.login));
    if let Some(picture) = picture {
        return round.pixels_fit(picture, SurfaceFit::Fill);
    }
    let initial = person.login.chars().next().unwrap_or('?').to_uppercase();
    round.fill(tok.secondary).center().child(
        text(initial.to_string())
            .font(rune::TextStyle::new(AVATAR_SIZE * 0.5, 700.0))
            .color(tok.secondary_fg),
    )
}

fn commits_list<S: 'static>(
    state: &WhatsNewDialogState,
    tok: &BoxxyTokens,
    on_action: &(impl Fn(&mut S, WhatsNewAction) + Clone + 'static),
) -> El {
    let now = Utc::now();
    let mut rows = col().w_full().pr(10.0).gap(4.0);
    for (index, commit) in state.commits().iter().rev().enumerate() {
        let date = commit.date.as_deref().map(|d| relative_date(d, now));
        let mut meta = commit.short_sha.clone();
        for part in [commit.author.clone(), date].into_iter().flatten() {
            if !part.is_empty() {
                meta.push_str("  ·  ");
                meta.push_str(&part);
            }
        }
        let on_action = on_action.clone();
        rows = rows.child(
            row()
                .key(format!("whats-new-commit-{}", commit.short_sha))
                .role("button")
                .label(commit.title())
                .focusable(true)
                .press_on_return()
                .hover_group()
                .w_full()
                .items_center()
                .gap(12.0)
                .px(10.0)
                .py(6.0)
                .radius(8.0)
                .border(1.5, Color::TRANSPARENT)
                .hover_fill(tok.window_bg)
                .hover_border(tok.ink_border)
                .on_press(move |s: &mut S| on_action(s, WhatsNewAction::SelectCommit(index)))
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .shrink()
                        .gap(3.0)
                        .child(
                            text(commit.title())
                                .font(type_scale::em(0.93, 500.0))
                                .color(tok.popover_fg.alpha(0.94))
                                .shrink()
                                .truncate(),
                        )
                        .child(
                            text(meta)
                                .font(type_scale::em(0.76, 500.0))
                                .color(tok.popover_fg.alpha(0.6)),
                        ),
                )
                .child(
                    boxxy_gpa::icon_el("boxxy-right-symbolic", 14.0, tok.popover_fg)
                        .group_opacity(0.0, 0.85),
                ),
        );
    }
    let notice = state.notice.as_deref().map(|notice| {
        text(notice)
            .font(type_scale::CAPTION)
            .color(tok.warning_text)
            .shrink()
            .truncate()
    });
    col()
        .w_full()
        .min_h(0.0)
        .shrink()
        .gap(8.0)
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .gap(12.0)
                .child(
                    text("COMMITS IN THIS UPDATE")
                        .font(type_scale::em(0.72, 800.0).tracking(0.8))
                        .color(tok.popover_fg.alpha(0.65)),
                )
                .children(notice),
        )
        .child(dialog_scroll(
            "whats-new-commits".to_string(),
            COMMITS_MAX_HEIGHT,
            rows,
            tok,
        ))
}

fn footer<S: 'static>(
    state: &WhatsNewDialogState,
    kit: &Kit,
    on_action: &(impl Fn(&mut S, WhatsNewAction) + Clone + 'static),
) -> El {
    let (copy_icon, copy_label) = if state.copied {
        ("boxxy-object-select-symbolic", "Prompt Copied")
    } else {
        ("boxxy-edit-copy-symbolic", "Ask Another AI")
    };
    let mut copy = flat_button("whats-new-ask-ai", copy_label, Some(copy_icon), kit);
    if state.loading {
        copy = copy.opacity(0.48).focusable(false);
    } else {
        let on_copy = on_action.clone();
        copy = copy
            .help("Copy the changelog as a prompt for any AI chat")
            .on_press(move |s: &mut S| on_copy(s, WhatsNewAction::AskAnotherAi));
    }

    let (label, help) = match state.claw {
        _ if state.loading => ("Read What's New", Some("Fetching update details…")),
        ClawReader::Ready => ("Read What's New", None),
        ClawReader::NoModel => (
            "Read What's New",
            Some("Choose a Claw model in Preferences to let Boxxy read what's new"),
        ),
        ClawReader::NoCharacter => (
            "No Characters Free",
            Some("All characters are busy in other sessions"),
        ),
    };
    let mut read = PillCtaButton::new("whats-new-read", label)
        .icon("boxxy-boxxyclaw-symbolic")
        .disabled(help.is_some())
        .build(kit);
    if let Some(help) = help {
        read = read.help(help);
    } else {
        let on_read = on_action.clone();
        read = read.on_press(move |s: &mut S| on_read(s, WhatsNewAction::ReadWithClaw));
    }

    let on_close = on_action.clone();
    row()
        .w_full()
        .pr(3.0)
        .pb(2.0)
        .items_center()
        .justify_between()
        .child(copy)
        .child(
            row()
                .items_center()
                .gap(10.0)
                .child(
                    PillCtaButton::new("whats-new-close", "Close")
                        .tone(TactileTone::Default)
                        .build(kit)
                        .on_press(move |s: &mut S| on_close(s, WhatsNewAction::Close)),
                )
                .child(read),
        )
}

fn commit_page<S: 'static>(
    state: &WhatsNewDialogState,
    index: usize,
    commit: &CommitEntry,
    window_h: f32,
    kit: &Kit,
    on_action: &(impl Fn(&mut S, WhatsNewAction) + Clone + 'static),
) -> El {
    let tok = boxxy_tokens(kit);
    let turn = |key, step: i8, label, target: Option<usize>| {
        let button = page_button(key, step, label, target.is_some(), kit);
        let Some(target) = target else { return button };
        let on_action = on_action.clone();
        button.on_press(move |s: &mut S| on_action(s, WhatsNewAction::SelectCommit(target)))
    };
    let next = Some(index + 1).filter(|next| *next < state.commits().len());
    let (on_back, on_sha) = (on_action.clone(), on_action.clone());
    let url = commit_url(&commit.short_sha);
    let bar = row()
        .w_full()
        .px(20.0)
        .pt(14.0)
        .pb(12.0)
        .items_center()
        .justify_between()
        .child(
            flat_button("whats-new-back", "← Back", None, kit)
                .on_press(move |s: &mut S| on_back(s, WhatsNewAction::BackToList)),
        )
        .child(
            row()
                .items_center()
                .gap(4.0)
                .child(turn(
                    "whats-new-prev",
                    -1,
                    "Previous commit",
                    index.checked_sub(1),
                ))
                .child(
                    text(commit.short_sha.as_str())
                        .key("whats-new-sha")
                        .role("link")
                        .label(format!("View commit {} on GitHub", commit.short_sha))
                        .help("View this commit on GitHub")
                        .focusable(true)
                        .press_on_return()
                        .px(6.0)
                        .py(3.0)
                        .radius(6.0)
                        .hover_fill(tok.surface_hover)
                        .font(type_scale::em(0.8, 600.0).mono())
                        .color(tok.secondary_readable)
                        .on_press(move |s: &mut S| {
                            on_sha(s, WhatsNewAction::OpenUrl(url.clone()));
                        }),
                )
                .child(turn("whats-new-next", 1, "Next commit", next)),
        );
    let mut message = col().w_full().px(24.0).pt(18.0).pb(24.0).gap(14.0).child(
        text(commit.title())
            .font(type_scale::em(1.05, 700.0).lh(24.0))
            .color(tok.popover_fg)
            .w_full()
            .wrap()
            .selectable(true),
    );
    if !commit.body().is_empty() {
        message = message.child(
            text(commit.body())
                .font(type_scale::em(0.96, 400.0).lh(21.0))
                .color(tok.popover_fg.alpha(0.85))
                .w_full()
                .wrap()
                .selectable(true),
        );
    }
    col()
        .key("whats-new-commit-page")
        .child(bar)
        .child(divider(&tok))
        .child(
            dialog_scroll(
                format!("whats-new-message-{}", commit.short_sha),
                f32::MAX,
                message,
                &tok,
            )
            .h((max_dialog_height(window_h) - 60.0).min(500.0)),
        )
}
