//! Task-aware Close Protection: what a close request covers ([`CloseScope`]), when it needs an
//! answer ([`decide_close`]) and the `Cancel` / `Terminate` / `Run in Background` dialog.

#![forbid(unsafe_code)]

use boxxy_core_widgets::{BoxedList, TactileButton, TactileTone};
use boxxy_terminal::CloseFate;
use boxxy_themes::{BoxxyChrome, boxxy_tokens, type_scale};
use rune::{Align, El, ScrollSpec, Tx, col, el, row, text};
use rune_kit::Kit;

/// Granularity of a guarded close operation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CloseScope {
    Pane {
        tab_id: String,
        pane_id: String,
    },
    Tab {
        tab_id: String,
    },
    /// Every tab except this one.
    OtherTabs {
        keep_id: String,
    },
    Window,
}

const ONE_SESSION: &str = "Put this session in the background to continue it later without needing to resume, or terminate it.";
const MANY_SESSIONS: &str = "Put active sessions in the background to continue them later without needing to resume, or terminate them.";

impl CloseScope {
    /// Heading, body and the label of the button that ends everything.
    #[must_use]
    pub const fn dialog_copy(&self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Pane { .. } => ("Close Pane?", ONE_SESSION, "Terminate"),
            Self::Tab { .. } => ("Close Tab?", ONE_SESSION, "Terminate"),
            Self::OtherTabs { .. } => ("Close Other Tabs?", MANY_SESSIONS, "Terminate All"),
            Self::Window => ("Close Window?", MANY_SESSIONS, "Terminate All"),
        }
    }
}

/// User choice inside the Close Protection alert dialog.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CloseDecision {
    Cancel,
    RunInBackground,
    Terminate,
}

impl CloseDecision {
    /// What to do with the shells, or none when they stay open.
    #[must_use]
    pub const fn fate(self) -> Option<CloseFate> {
        match self {
            Self::Cancel => None,
            Self::RunInBackground => Some(CloseFate::Background),
            Self::Terminate => Some(CloseFate::Terminate),
        }
    }
}

/// What still runs in the panes that are about to close.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CloseWork {
    /// Without the daemon nothing can go to the background.
    pub daemon_alive: bool,
    pub items: Vec<CloseItem>,
}

/// A program, scheduled task or conversation that closing would end.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloseItem {
    pub title: String,
    pub detail: String,
}

/// What to do without asking, or none when the user has to choose.
#[must_use]
pub const fn decide_close(work: &CloseWork, pty_persistence: bool) -> Option<CloseFate> {
    if !work.daemon_alive || work.items.is_empty() {
        Some(CloseFate::Terminate)
    } else if pty_persistence {
        Some(CloseFate::Background)
    } else {
        None
    }
}

/// Re-entrancy guard preventing overlapping close confirmation prompts for the same window.
#[derive(Clone, Debug, Default)]
pub struct CloseFlowGuard {
    in_progress: bool,
}

impl CloseFlowGuard {
    pub fn try_begin(&mut self) -> bool {
        !std::mem::replace(&mut self.in_progress, true)
    }

    pub const fn finish(&mut self) {
        self.in_progress = false;
    }

    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.in_progress
    }
}

/// Active Close Protection dialog state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CloseDialogState {
    pub scope: CloseScope,
    pub items: Vec<CloseItem>,
}

/// Work for headless verification of the dialog.
#[must_use]
pub fn demo_close_work() -> CloseWork {
    let item = |title: &str, detail: &str| CloseItem {
        title: title.to_string(),
        detail: detail.to_string(),
    };
    CloseWork {
        daemon_alive: true,
        items: vec![
            item("nvim", "Process 4711"),
            item("Kuro", "Active AI Agent Session"),
        ],
    }
}

/// Height at which the list of running work starts to scroll.
const LIST_MAX_HEIGHT: f32 = 250.0;

/// Renders the neo-brutalist Close Protection modal dialog.
pub fn close_dialog_view<S, F>(state: &CloseDialogState, kit: &Kit, on_decision: F) -> El
where
    S: 'static,
    F: Fn(&mut S, CloseDecision, &mut Tx) + Clone + 'static,
{
    let tok = boxxy_tokens(kit);
    let press = |decision: CloseDecision| {
        let on_decision = on_decision.clone();
        move |s: &mut S, tx: &mut Tx| on_decision(s, decision, tx)
    };
    let (heading, body, terminate) = state.scope.dialog_copy();

    let mut list = BoxedList::new("close-dialog-items").below(tok.popover_bg);
    for (idx, item) in state.items.iter().enumerate() {
        list = list.row(
            col()
                .key(format!("close-item-{idx}"))
                .w_full()
                .px(12.0)
                .py(9.0)
                .gap(2.0)
                .child(
                    text(item.title.as_str())
                        .shrink()
                        .truncate()
                        .font(type_scale::BODY)
                        .color(tok.card_fg),
                )
                .child(
                    text(item.detail.as_str())
                        .shrink()
                        .truncate()
                        .font(type_scale::SUBTITLE)
                        .color(tok.card_fg.alpha(0.7)),
                ),
        );
    }

    let actions = row()
        .key("close-dialog-actions")
        .w_full()
        .gap(10.0)
        .child(
            dialog_button("close-cancel", "Cancel", TactileTone::Default, kit)
                .on_press(press(CloseDecision::Cancel)),
        )
        .child(
            dialog_button("close-terminate", terminate, TactileTone::Destructive, kit)
                .on_press(press(CloseDecision::Terminate)),
        )
        .child(
            dialog_button(
                "close-background",
                "Run in Background",
                TactileTone::Suggested,
                kit,
            )
            .on_press(press(CloseDecision::RunInBackground)),
        );

    let card = dialog_card("close-dialog-card", heading, body, 548.0, kit)
        .role("alertdialog")
        .modal_tx(false, press(CloseDecision::Cancel))
        .child(dialog_list(
            "close-dialog-scroll",
            LIST_MAX_HEIGHT,
            list,
            kit,
        ))
        .child(actions);
    dialog_backdrop("close-dialog-backdrop", card, kit)
}

/// A centered dialog card with a centered heading and body.
pub(crate) fn dialog_card(
    key: &'static str,
    heading: &str,
    body: &str,
    width: f32,
    kit: &Kit,
) -> El {
    let tok = boxxy_tokens(kit);
    col()
        .key(key)
        .w(width)
        .px(24.0)
        .py(22.0)
        .gap(16.0)
        .radius(12.0)
        .fill(tok.popover_bg)
        .border(tok.border_width, tok.ink_border)
        .box_shadow(tok.shadow_popover)
        .label(heading)
        .child(
            text(heading)
                .w_full()
                .align(Align::Center)
                .font(type_scale::TITLE_2)
                .color(tok.popover_fg),
        )
        .child(
            text(body)
                .w_full()
                .shrink()
                .wrap()
                .align(Align::Center)
                .font(type_scale::BODY)
                .color(tok.popover_fg.alpha(0.9)),
        )
}

/// One of the equally wide buttons at the bottom of a dialog.
pub(crate) fn dialog_button(
    key: &'static str,
    label: &'static str,
    tone: TactileTone,
    kit: &Kit,
) -> El {
    TactileButton::new(key, label)
        .tone(tone)
        .build(kit)
        .min_h(38.0)
        .grow(1.0)
}

/// Rows that scroll once they are taller than `max_h`.
pub(crate) fn dialog_list(key: &'static str, max_h: f32, list: BoxedList, kit: &Kit) -> El {
    let tok = boxxy_tokens(kit);
    // The list's hard shadow would be cut off without the padding.
    col()
        .key(key)
        .w_full()
        .max_h(max_h)
        .min_h(0.0)
        .shrink()
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(col().w_full().pr(3.0).pb(4.0).child(list.build(kit)))
        .boxxy_scroll_bar(&tok)
}

/// Dims the window behind `card`.
pub(crate) fn dialog_backdrop(key: &'static str, card: El, kit: &Kit) -> El {
    el().key(key)
        .absolute(0.0, 0.0)
        .w_full()
        .h_full()
        .dialog_layer(&boxxy_tokens(kit))
        .items_center()
        .justify_center()
        .child(card)
}
