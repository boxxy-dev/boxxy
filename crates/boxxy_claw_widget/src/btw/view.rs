//! The BTW button of the action row, and the dialog over the window.

use boxxy_claw_protocol::characters::is_incognito_character;
use boxxy_claw_ui::character_style::{Speaker, resolve_speaker, round_avatar};
use boxxy_core_widgets::{AutocompletePopover, TactileButton, TactileTone, boxxy_spinner};
use boxxy_themes::{BoxxyChrome, BoxxyTokens, Surface, boxxy_tokens, type_scale};
use boxxy_viewer::structured_viewer_view;
use rune::{El, KeyEvent, ScrollSpec, Side, Tx, auto_grow, col, el, row, text, text_input};
use rune_kit::Kit;

use super::{BtwAction, BtwAgent, BtwExchange, BtwPage, BtwState, BtwStatus};
use crate::msgbar::composer::{AskEvent, ComposerBinding, ComposerEvent};
use crate::msgbar::view::with_mentions;

const DIALOG_WIDTH: f32 = 680.0;
/// Space kept between the dialog and the window's edges.
const WINDOW_MARGIN: f32 = 16.0;
const SIDE_PADDING: f32 = 18.0;
const CARD_PADDING: f32 = 16.0;
const MAX_ANSWER_HEIGHT: f32 = 460.0;
/// The dialog without its answer: padding, header, question and buttons.
const ANSWER_CHROME: f32 = 230.0;
const MAX_QUESTION_HEIGHT: f32 = 90.0;
const ASK_LINES: (usize, usize) = (4, 10);

/// Key of a pane's question field.
#[must_use]
pub fn ask_field_key(pane_id: &str) -> String {
    format!("btw-field-{pane_id}")
}

/// Key of the file suggestions for a pane's question field.
#[must_use]
pub fn ask_completions_key(pane_id: &str) -> String {
    format!("btw-completions-{pane_id}")
}

pub(super) fn single_line_preview(s: &str, max_chars: usize) -> String {
    let joined = s.split_whitespace().collect::<Vec<_>>().join(" ");
    match joined.char_indices().nth(max_chars) {
        Some((end, _)) => format!("{}…", &joined[..end]),
        None => joined,
    }
}

/// The model and how long it took, as far as they are known.
pub(super) fn answer_meta(model_label: &str, duration_ms: u64) -> String {
    let model = model_label.trim();
    let secs = (duration_ms + 500) / 1000;
    let time = match duration_ms {
        0 => String::new(),
        ms if ms < 10_000 => format!("{}.{}s", ms / 1000, ms % 1000 / 100),
        _ if secs < 60 => format!("{secs}s"),
        _ => format!("{}m {}s", secs / 60, secs % 60),
    };
    match (model.is_empty(), time.is_empty()) {
        (true, true) => "Side question".to_string(),
        (false, true) => model.to_string(),
        (true, false) => time,
        (false, false) => format!("{model} · {time}"),
    }
}

/// The button: "BTW", "BTW…" while a question runs, or "BTW Ready".
#[must_use]
pub fn btw_button_view<S: 'static>(
    state: &BtwState,
    kit: &Kit,
    on_action: impl Fn(&mut S, BtwAction, &mut Tx) + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let (label, help, lead) = match &state.status {
        BtwStatus::Idle => (
            "BTW",
            "Ask a quick side question without interrupting (/btw)".to_string(),
            None,
        ),
        BtwStatus::Loading(request) => (
            "BTW…",
            format!(
                "Asking: {}\n{} (Click to peek or cancel)",
                single_line_preview(&request.question, 72),
                request.status
            ),
            Some(boxxy_spinner(16.0)),
        ),
        BtwStatus::UnreadReady => (
            "BTW Ready",
            "Side question answered — click to read".to_string(),
            Some(el().size(8.0, 8.0).radius(4.0).fill(tok.secondary_readable)),
        ),
    };
    let content = row().gap(6.0).items_center().children(lead).child(
        text(label)
            .font(type_scale::em(0.86, 800.0))
            .color(tok.card_fg),
    );
    TactileButton::new("claw-btw-pill", "")
        .a11y_label(label)
        .build(kit)
        .child(content)
        .help(help)
        .press_on_return()
        .on_press(move |s: &mut S, tx: &mut Tx| on_action(s, BtwAction::Open, tx))
}

/// The dialog over a window of size `[w, h]`, or `None` while it is closed.
#[must_use]
pub fn btw_dialog_view<S: 'static>(
    state: &BtwState,
    binding: &ComposerBinding<'_, S>,
    [w, h]: [f32; 2],
    kit: &Kit,
    on_action: impl Fn(&mut S, BtwAction, &mut Tx) + Clone + 'static,
) -> Option<El> {
    let page = state.page?;
    let tok = boxxy_tokens(kit);
    let width = DIALOG_WIDTH.min(w - 2.0 * WINDOW_MARGIN).max(0.0);
    let cx = DialogCx {
        state,
        kit,
        tok: &tok,
        inner_width: width - 2.0 * (SIDE_PADDING + tok.border_width),
        on_action: on_action.clone(),
    };
    let body = match page {
        BtwPage::Ask => cx.ask_page(binding),
        BtwPage::Answer => cx.answer_page((h - ANSWER_CHROME).clamp(60.0, MAX_ANSWER_HEIGHT)),
    };
    let card = col()
        .key("btw-dialog")
        .role("dialog")
        .label("Side Question")
        .w(width)
        .max_h((h - 2.0 * WINDOW_MARGIN).max(0.0))
        .px(SIDE_PADDING)
        .pt(16.0)
        .pb(14.0)
        .gap(12.0)
        .radius(12.0)
        .surface(&tok, Surface::Dialog)
        .border_layout()
        .child(cx.header(page))
        .child(body);
    Some(
        el().key("btw-backdrop")
            .absolute(0.0, 0.0)
            .size(w, h)
            .dialog_layer(&tok)
            .center()
            .modal_tx(false, move |s: &mut S, tx: &mut Tx| {
                on_action(s, BtwAction::Close, tx);
            })
            .child(card),
    )
}

struct DialogCx<'a, F> {
    state: &'a BtwState,
    kit: &'a Kit,
    tok: &'a BoxxyTokens,
    inner_width: f32,
    on_action: F,
}

impl<F> DialogCx<'_, F> {
    fn button<S: 'static>(&self, button: TactileButton, action: BtwAction) -> El
    where
        F: Fn(&mut S, BtwAction, &mut Tx) + Clone + 'static,
    {
        let on_action = self.on_action.clone();
        button
            .build(self.kit)
            .press_on_return()
            .on_press(move |s: &mut S, tx: &mut Tx| on_action(s, action.clone(), tx))
    }

    fn dim(&self, label: impl Into<String>) -> El {
        text(label.into())
            .shrink()
            .truncate()
            .font(type_scale::CAPTION)
            .color(self.tok.popover_fg.alpha(0.6))
    }

    /// Who answers, and with what.
    fn header<S: 'static>(&self, page: BtwPage) -> El
    where
        F: Fn(&mut S, BtwAction, &mut Tx) + Clone + 'static,
    {
        let state = self.state;
        let last = state.last.as_ref();
        let (agent, meta) = match page {
            BtwPage::Ask => (&state.agent, "Side question".to_string()),
            BtwPage::Answer => match last.filter(|_| !state.is_loading()) {
                Some(last) => (
                    &last.agent,
                    answer_meta(&last.model_label, last.duration_ms),
                ),
                None => (&state.agent, "Working…".to_string()),
            },
        };
        let speaker = speaker(agent);
        let tint = speaker.tint(self.tok);
        let badge = el()
            .px(6.0)
            .py(2.0)
            .radius(5.0)
            .fill(self.tok.secondary)
            .border(self.tok.thin_border, self.tok.ink_border)
            .child(
                text("BTW")
                    .font(type_scale::CAPTION_HEADING)
                    .color(self.tok.secondary_fg),
            );
        let mut header = row()
            .key("btw-header")
            .w_full()
            .gap(10.0)
            .items_center()
            .child(round_avatar(
                speaker.avatar.as_ref(),
                &speaker.name,
                tint,
                34.0,
            ))
            .child(
                text(speaker.name)
                    .shrink()
                    .truncate()
                    .font(type_scale::TITLE_4)
                    .color(self.tok.popover_fg),
            )
            .child(badge)
            .child(
                row()
                    .grow(1.0)
                    .min_w(0.0)
                    .child(self.dim(meta).key("btw-meta")),
            );
        if page == BtwPage::Ask && last.is_some() {
            header = header.child(
                self.button(
                    TactileButton::new("btw-last", "Last answer").tone(TactileTone::Flat),
                    BtwAction::ShowLast,
                )
                .help("View the most recent /btw answer from this session"),
            );
        }
        header
    }

    fn ask_page<S: 'static>(&self, binding: &ComposerBinding<'_, S>) -> El
    where
        F: Fn(&mut S, BtwAction, &mut Tx) + Clone + 'static,
    {
        let tok = self.tok;
        let pane_id = binding.pane_id();
        let edit = binding.ask;
        let mut page = col().key("btw-ask").w_full().gap(12.0);
        if let Some((question, _)) = &self.state.follow_up {
            let drop = TactileButton::new("btw-drop-follow-up", "")
                .icon("boxxy-cross-small-symbolic")
                .a11y_label("Start a fresh question instead")
                .tone(TactileTone::Flat)
                .compact_btn();
            page = page.child(
                row()
                    .key("btw-follow-up-bar")
                    .w_full()
                    .pl(10.0)
                    .pr(6.0)
                    .py(4.0)
                    .gap(8.0)
                    .items_center()
                    .radius(8.0)
                    .fill(tok.accent.alpha(0.10))
                    .border(1.0, tok.accent.alpha(0.24))
                    .child(row().grow(1.0).min_w(0.0).child(self.dim(format!(
                        "Following up on: {}",
                        single_line_preview(question, 64)
                    ))))
                    .child(
                        self.button(drop, BtwAction::DropFollowUp)
                            .preserve_focus_on_press(true)
                            .help("Start a fresh question instead"),
                    ),
            );
        }

        let send = |event: fn() -> AskEvent<'static>| {
            let sender = binding.sender();
            move |s: &mut S, tx: &mut Tx| {
                sender(s, ComposerEvent::Ask(event()), tx);
            }
        };
        let on_key = binding.sender();
        let field = text_input(edit, type_scale::BODY)
            .key(ask_field_key(pane_id))
            .label("Side question")
            .w_full()
            .color(tok.popover_fg)
            .placeholder(
                "Ask anything about this session… (@file to attach context)",
                tok.popover_fg.alpha(0.5),
            )
            .private_input(is_incognito_character(&self.state.agent.character_id))
            .on_edit_opt(binding.ask_lens())
            .on_input_change(send(|| AskEvent::Edited))
            .on_input_selection(send(|| AskEvent::CaretMoved))
            .on_key_preview(move |s: &mut S, ev: &KeyEvent, tx: &mut Tx| {
                on_key(s, ComposerEvent::Ask(AskEvent::Key(ev)), tx)
            })
            .on_submit(send(|| AskEvent::Submit));
        let field = with_mentions(field, edit, tok);
        let frame_key = format!("btw-frame-{pane_id}");
        let border = tok.field_border(edit.focused);
        page = page.child(
            el().key(frame_key.clone())
                .w_full()
                .px(14.0)
                .py(12.0)
                .radius(12.0)
                .fill(tok.field(tok.window_bg, tok.popover_bg))
                .border(tok.border_width, border)
                .child(auto_grow(field, ASK_LINES.0, ASK_LINES.1)),
        );
        if self.state.ask.list.open && edit.focused {
            let on_pick = binding.sender();
            page = page.child(
                AutocompletePopover::new(ask_completions_key(pane_id), &self.state.ask.list)
                    .width(self.inner_width.min(540.0))
                    .anchored_to(frame_key, Side::Bottom)
                    .build(self.kit, move |s: &mut S, index, tx| {
                        on_pick(s, ComposerEvent::Ask(AskEvent::AcceptCompletion(index)), tx);
                    }),
            );
        }

        let empty = edit.text.trim().is_empty();
        let mut submit = TactileButton::new("btw-submit", "Ask")
            .tone(TactileTone::Suggested)
            .disabled(empty)
            .build(self.kit);
        if !empty {
            submit = submit.press_on_return().on_press(send(|| AskEvent::Submit));
        }
        let hint = "Enter to ask · Shift+Enter for new line · Won't interrupt or save";
        page.child(
            row()
                .w_full()
                .gap(10.0)
                .items_center()
                .child(row().grow(1.0).min_w(0.0).child(self.dim(hint)))
                .child(self.button(TactileButton::new("btw-close", "Close"), BtwAction::Close))
                .child(submit),
        )
    }

    fn answer_page<S: 'static>(&self, max_height: f32) -> El
    where
        F: Fn(&mut S, BtwAction, &mut Tx) + Clone + 'static,
    {
        let (state, tok) = (self.state, self.tok);
        let request = state.request();
        let last = state.last.as_ref().filter(|_| request.is_none());
        let question = request
            .map(|r| r.question.as_str())
            .or_else(|| last.map(|l| l.question.as_str()))
            .unwrap_or_default();

        let mut card = col()
            .key("btw-card")
            .w_full()
            .min_h(0.0)
            .shrink()
            .px(CARD_PADDING)
            .py(14.0)
            .gap(10.0)
            .radius(12.0)
            .fill(tok.panel(tok.window_bg, tok.popover_bg))
            .border(tok.border_width, tok.panel_border)
            .child(
                col()
                    .key("btw-question")
                    .w_full()
                    .max_h(MAX_QUESTION_HEIGHT)
                    .scroll(ScrollSpec::default())
                    .child(
                        text(question)
                            .w_full()
                            .wrap()
                            .selectable(true)
                            .font(type_scale::HEADING)
                            .color(tok.window_fg),
                    )
                    .boxxy_scroll_bar(tok),
            )
            .child(el().w_full().h(1.0).fill(tok.window_fg.alpha(0.15)));
        if let Some(request) = request {
            card = card.child(
                row()
                    .key("btw-progress")
                    .role("status")
                    .w_full()
                    .gap(8.0)
                    .items_center()
                    .child(boxxy_spinner(18.0))
                    .child(self.dim(request.status.as_str())),
            );
        }
        if !state.viewer.blocks.is_empty() {
            let on_viewer = self.on_action.clone();
            let width = self.inner_width - 2.0 * (CARD_PADDING + tok.border_width) - 4.0;
            card = card.child(
                col()
                    .key("btw-answer-scroll")
                    .w_full()
                    .max_h(max_height)
                    .min_h(0.0)
                    .shrink()
                    .scroll(ScrollSpec::default())
                    .child(structured_viewer_view(
                        &state.viewer,
                        width.max(0.0),
                        self.kit,
                        move |s: &mut S, action, tx| on_viewer(s, BtwAction::Viewer(action), tx),
                    ))
                    .boxxy_scroll_bar(tok),
            );
        }
        col()
            .key("btw-answer")
            .w_full()
            .min_h(0.0)
            .shrink()
            .gap(12.0)
            .child(card)
            .child(self.answer_buttons(last))
    }

    /// Buttons for `last`, or for the question in flight without one.
    fn answer_buttons<S: 'static>(&self, last: Option<&BtwExchange>) -> El
    where
        F: Fn(&mut S, BtwAction, &mut Tx) + Clone + 'static,
    {
        let flat = |key, label| TactileButton::new(key, label).tone(TactileTone::Flat);
        let mut left = row().grow(1.0).gap(10.0).items_center();
        let mut right = row().gap(10.0).items_center();
        let failed = last.is_some_and(|l| l.error.is_some());
        if last.is_none() {
            left = left.child(self.button(
                TactileButton::new("btw-cancel", "Cancel Question").tone(TactileTone::Destructive),
                BtwAction::Cancel,
            ));
        } else {
            if !failed {
                left = left.child(
                    self.button(flat("btw-follow-up", "Ask Follow-up"), BtwAction::FollowUp)
                        .help("Ask a follow-up side question with this answer in context"),
                );
            }
            left = left.child(self.button(flat("btw-new", "New Question"), BtwAction::NewQuestion));
            right = right.child(if failed {
                self.button(TactileButton::new("btw-retry", "Retry"), BtwAction::Retry)
                    .autofocus()
            } else {
                let (icon, label) = if self.state.is_copied() {
                    ("boxxy-object-select-symbolic", "Copied")
                } else {
                    ("boxxy-edit-copy-symbolic", "Copy")
                };
                self.button(
                    TactileButton::new("btw-copy", label).icon(icon),
                    BtwAction::Copy,
                )
                .help("Copy response (c)")
            });
        }
        let done = TactileButton::new("btw-done", if last.is_none() { "Hide" } else { "Close" })
            .tone(TactileTone::Suggested);
        let mut done = self.button(done, BtwAction::Close);
        if !failed {
            done = done.autofocus();
        }
        row()
            .key("btw-answer-buttons")
            .w_full()
            .gap(10.0)
            .items_center()
            .child(left)
            .child(right.child(done))
    }
}

fn speaker(agent: &BtwAgent) -> Speaker {
    let id = Some(agent.character_id.as_str());
    if is_incognito_character(&agent.character_id) {
        return resolve_speaker(id, None).unwrap_or_default();
    }
    resolve_speaker(id, Some(&agent.name)).unwrap_or_else(|| Speaker {
        name: "Boxxy-Claw".to_string(),
        ..Speaker::default()
    })
}
