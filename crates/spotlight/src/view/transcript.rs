//! The conversation, or the character's greeting before there is one.

use boxxy_claw_protocol::CompanionArtifactChip;
use boxxy_core_widgets::boxxy_spinner;
use boxxy_viewer::{StructuredViewerState, ViewerAction, ViewerEffect, structured_viewer_view};

use super::{
    BoxxyChrome, BoxxyTokens, Card, El, GUTTER, ScrollSpec, Spotlight, TactileButton, TactileTone,
    Tx, col, el, row, surface, text, type_scale,
};
use crate::session::{Body, Item, Session};
use crate::state::TRANSCRIPT_KEY;

const MAX_HEIGHT: f32 = 360.0;
const MAX_CHIPS: usize = 3;

fn link(key: &str, label: String, tok: &BoxxyTokens) -> El {
    text(label)
        .key(key.to_string())
        .role("button")
        .font(type_scale::CAPTION_HEADING)
        .color(tok.accent)
        .on_press(|s: &mut Spotlight, _: &mut Tx| s.continue_in_terminal())
}

fn run_effect(effect: ViewerEffect, tx: &mut Tx) {
    let url = match effect {
        ViewerEffect::Copy(copied) => return tx.copy(copied),
        ViewerEffect::OpenLink(url) | ViewerEffect::OpenMedia(url) => url,
        ViewerEffect::OpenImages { items, index, .. } => match items.into_iter().nth(index) {
            Some(item) => item.url,
            None => return,
        },
        ViewerEffect::OpenMediaMenu { .. } => return,
    };
    match tx.open_url(&url) {
        Ok(()) => surface::hide(),
        Err(err) => log::warn!("Could not open {url}: {err}"),
    }
}

fn chip_icon(kind: &str) -> &'static str {
    match kind {
        "diff" => "boxxy-document-edit-symbolic",
        "command" => "boxxy-utilities-terminal-symbolic",
        "image" => "boxxy-image-symbolic",
        _ => "boxxy-build-circle-symbolic",
    }
}

impl Card<'_> {
    pub(super) fn transcript(&self, width: f32) -> El {
        let Some(session) = &self.s.session else {
            return self.greeting(0);
        };
        if session.items.is_empty() && !session.thinking && session.error.is_empty() {
            return self.greeting(session.epoch);
        }
        let mut list = col()
            .key(TRANSCRIPT_KEY)
            .w_full()
            .max_h(MAX_HEIGHT)
            .min_h(0.0)
            .shrink()
            .gap(14.0)
            .pr(GUTTER)
            .pb(4.0)
            .scroll(ScrollSpec::stick_bottom());
        let earlier = session.total - session.items.len();
        if earlier > 0 {
            let noun = if earlier == 1 { "message" } else { "messages" };
            list = list.child(row().w_full().justify_center().child(link(
                "spotlight-earlier",
                format!("↑ {earlier} earlier {noun} in Boxxy ↗"),
                self.tok,
            )));
        }
        let width = width - GUTTER;
        for item in &session.items {
            list = list.child(self.item(session.epoch, item, width));
        }
        if let Some(live) = &session.live {
            list = list.child(self.prose(None, live, width).key("spotlight-live"));
        }
        if !session.error.is_empty() {
            list = list.child(
                text(session.error.as_str())
                    .key("spotlight-error")
                    .role("alert")
                    .w_full()
                    .wrap()
                    .selectable(true)
                    .font(type_scale::BODY)
                    .color(self.tok.destructive_text),
            );
        }
        if session.thinking {
            list = list.child(self.progress(session));
        }
        list.boxxy_scroll_bar(self.tok)
    }

    /// One of the character's greetings, the same for as long as it is on screen.
    fn greeting(&self, seed: u64) -> El {
        let info = self.s.character();
        let greetings: Vec<&str> = info
            .iter()
            .flat_map(|c| &c.config.greetings)
            .map(|g| g.trim())
            .filter(|g| !g.is_empty())
            .collect();
        let at = usize::try_from(seed).unwrap_or(0) % greetings.len().max(1);
        let greeting = match greetings.get(at) {
            Some(greeting) => format!("“{greeting}”"),
            None => format!(
                "Ask {} anything. You can go on with the conversation in Boxxy at any time.",
                self.name
            ),
        };
        row()
            .key("spotlight-greeting")
            .w_full()
            .gap(12.0)
            .child(el().w(3.0).radius(1.5).fill(self.tint))
            .child(
                text(greeting)
                    .grow(1.0)
                    .shrink()
                    .wrap()
                    .py(9.0)
                    .font(type_scale::BODY.italic())
                    .color(self.tok.card_fg.alpha(0.85)),
            )
    }

    fn progress(&self, session: &Session) -> El {
        row()
            .key("spotlight-progress")
            .role("status")
            .w_full()
            .gap(9.0)
            .items_center()
            .child(boxxy_spinner(18.0))
            .child(
                self.dim(session.status.as_str())
                    .grow(1.0)
                    .shrink()
                    .truncate(),
            )
            .child(
                TactileButton::new("spotlight-stop", "Stop")
                    .tone(TactileTone::Destructive)
                    .compact_btn()
                    .build(self.kit)
                    .on_press(|s: &mut Spotlight, _: &mut Tx| s.stop_turn()),
            )
    }

    fn item(&self, epoch: u64, item: &Item, width: f32) -> El {
        let content = match &item.body {
            Body::User { text, attachments } => self.question(text, attachments, width),
            Body::Assistant {
                viewer,
                chips,
                has_command,
            } => {
                let mut answer = col().w_full().gap(9.0);
                if !chips.is_empty() {
                    answer = answer.child(self.chips(item.id, chips));
                }
                answer = answer.child(self.prose(Some(item.id), viewer, width));
                if *has_command {
                    answer = answer.child(link(
                        &format!("spotlight-run-{}", item.id),
                        "Run in Boxxy Terminal ↗".to_string(),
                        self.tok,
                    ));
                }
                answer
            }
        };
        content.key(format!("spotlight-item-{epoch}-{}", item.id))
    }

    fn question(&self, question: &str, attachments: &[String], width: f32) -> El {
        let mut bubble = col()
            .max_w(width - 72.0)
            .px(12.0)
            .py(8.0)
            .gap(3.0)
            .radius(12.0)
            .fill(self.tint.alpha(0.2))
            .border(1.0, self.tint.alpha(0.5));
        if !attachments.is_empty() {
            bubble = bubble.child(
                self.dim(format!("📎 {}", attachments.join(" · ")))
                    .shrink()
                    .truncate(),
            );
        }
        if !question.is_empty() {
            bubble = bubble.child(
                text(question)
                    .shrink()
                    .wrap()
                    .selectable(true)
                    .font(type_scale::BODY)
                    .color(self.tok.card_fg),
            );
        }
        row().w_full().justify_end().child(bubble)
    }

    fn chips(&self, id: u64, chips: &[CompanionArtifactChip]) -> El {
        let mut line = row().w_full().flex_wrap().gap(6.0);
        for (at, chip) in chips.iter().take(MAX_CHIPS).enumerate() {
            // The terminal can show these.
            let opens = matches!(chip.kind.as_str(), "image" | "diff");
            let label = if opens {
                format!("{} ↗", chip.label)
            } else {
                chip.label.clone()
            };
            let color = self.tok.card_fg.alpha(0.8);
            let mut view = row()
                .key(format!("spotlight-chip-{id}-{at}"))
                .shrink()
                .px(8.0)
                .py(3.0)
                .gap(5.0)
                .radius(8.0)
                .fill(self.tok.card_fg.alpha(0.09))
                .items_center()
                .child(boxxy_gpa::icon_el(chip_icon(&chip.kind), 12.0, color))
                .child(
                    text(label)
                        .shrink()
                        .truncate()
                        .font(type_scale::CAPTION_HEADING)
                        .color(color),
                );
            if opens {
                view = view
                    .role("button")
                    .hover_fill(self.tok.card_fg.alpha(0.18))
                    .on_press(|s: &mut Spotlight, _: &mut Tx| s.continue_in_terminal());
            }
            line = line.child(view);
        }
        line
    }

    /// `id` names the item, or nothing the answer that is still being written.
    fn prose(&self, id: Option<u64>, viewer: &StructuredViewerState, width: f32) -> El {
        let on_action = move |s: &mut Spotlight, action: ViewerAction, tx: &mut Tx| {
            let viewer = s.session.as_mut().and_then(|session| match id {
                Some(id) => session.viewer_mut(id),
                None => session.live.as_mut(),
            });
            if let Some(effect) = viewer.and_then(|v| v.apply_action(action)) {
                run_effect(effect, tx);
            }
            s.poll(tx.clock(), tx);
        };
        el().w_full()
            .child(structured_viewer_view(viewer, width, self.kit, on_action))
    }
}
