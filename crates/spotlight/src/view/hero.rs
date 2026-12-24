//! The picture on top. What lies on it keeps its own colours in every theme, since the picture
//! does not change with it.

use std::f32::consts::PI;

use boxxy_claw_ui::character_style::{cached_portrait, round_avatar};
use boxxy_claw_ui::sidebar::tasks::format_task_countdown;
use rune::SurfaceFit;

use super::{
    Card, Color, El, SIDE_PADDING, ScrollSpec, Spotlight, TactileButton, TactileTone, Tx,
    cached_avatar, col, el, resolve_character_display_name, row, surface, text, tint_of,
    type_scale,
};
use crate::state::Activity;

const SWITCHER_LEN: usize = 5;
const SWITCHER_AVATAR: f32 = 34.0;
const AVATAR: f32 = 44.0;
const GLASS: u32 = 0x10_1016;
const WORKING: u32 = 0xf8_e45c;
const HAS_TASKS: u32 = 0xff_a348;
const LIVE: u32 = 0x33_d17a;
const EXIT: u32 = 0xff_aba3;

/// The dot on a character's picture.
pub(super) fn activity_color(activity: &Activity, tint: Color) -> Option<Color> {
    if activity.thinking {
        Some(Color::srgb(WORKING))
    } else if activity.tasks > 0 {
        Some(Color::srgb(HAS_TASKS))
    } else if activity.in_terminal {
        Some(Color::srgb(LIVE))
    } else {
        (activity.in_spotlight && !activity.current).then_some(tint)
    }
}

pub(super) fn dot(color: Color, size: f32) -> El {
    el().size(size, size).radius(size / 2.0).fill(color)
}

fn glass(key: &str, label: &str) -> El {
    row()
        .key(key.to_string())
        .label(label.to_string())
        .radius(999.0)
        .fill(Color::srgb(GLASS).alpha(0.76))
        .border(1.0, Color::WHITE.alpha(0.2))
        .items_center()
        .justify_center()
}

fn button(key: &str, label: &str, on_press: impl Fn(&mut Spotlight, &mut Tx) + 'static) -> El {
    glass(key, label)
        .role("button")
        .focusable(true)
        .press_on_return()
        .hover_fill(Color::srgb(0x2c_2c38))
        .on_press(on_press)
}

fn pill(content: El) -> El {
    content.h(24.0).px(10.0)
}

fn label(text_label: impl Into<String>, color: Color) -> El {
    text(text_label.into())
        .shrink()
        .truncate()
        .font(type_scale::em(0.78, 700.0))
        .color(color)
}

impl Card<'_> {
    pub(super) fn hero(&self, height: f32) -> El {
        let layer = |layer: El| layer.absolute(0.0, 0.0).w_full().h_full();
        let shade = Color::srgb(0x0e_0e13);
        let picture = self.s.character().and_then(cached_portrait);
        let art = match &picture {
            Some(picture) => el().pixels_fit(picture, SurfaceFit::Fill),
            None => el().linear_gradient(PI, [(0.0, self.tint.mix(shade, 0.35)), (1.0, shade)]),
        };
        // Runs into the card where that is dark enough for the white text.
        let bottom = if self.tok.card_is_dark {
            self.tok.card_bg
        } else {
            shade.alpha(0.88)
        };
        let scrim = el().linear_gradient(
            PI,
            [
                (0.0, shade.alpha(0.3)),
                (0.45, shade.alpha(0.12)),
                (1.0, bottom),
            ],
        );
        el().key("spotlight-hero")
            .w_full()
            .h(height)
            .fill(bottom)
            // Ends early, so that its edge does not shine through between two pixels.
            .child(layer(art).h(height - 1.0))
            .child(layer(scrim))
            .child(
                layer(col())
                    .px(SIDE_PADDING)
                    .pt(14.0)
                    .pb(12.0)
                    .justify_between()
                    .child(self.top_bar())
                    .child(self.identity()),
            )
    }

    fn top_bar(&self) -> El {
        let s = self.s;
        let mut bar = row()
            .w_full()
            .gap(8.0)
            .items_center()
            .child(self.switcher().grow(1.0));
        let action = |key, name, title: &str, color, on_press: fn(&mut Spotlight, &mut Tx)| {
            button(key, name, on_press)
                .h(30.0)
                .px(12.0)
                .child(label(title, color))
        };
        if s.can_start_new() {
            bar = bar.child(action(
                "spotlight-new",
                "Start New Conversation (Ctrl+N)",
                "+ New",
                Color::WHITE,
                |s, _| s.start_new(),
            ));
        }
        if let Some(session) = &s.session {
            bar = bar.child(action(
                "spotlight-continue",
                "Continue in Boxxy (Ctrl+Enter)",
                if session.pane_id.is_some() {
                    "Focus in Boxxy ↗"
                } else {
                    "Continue in Boxxy ↗"
                },
                Color::WHITE,
                |s, _| s.continue_in_terminal(),
            ));
        }
        if s.can_exit() {
            bar = bar.child(action(
                "spotlight-exit",
                "Exit Session (Ctrl+W)",
                "Exit",
                Color::srgb(EXIT),
                |s, _| s.exit(),
            ));
        }
        bar.child(
            button(
                "spotlight-close",
                "Hide Character Spotlight (Esc)",
                |_, _| {
                    surface::hide();
                },
            )
            .size(30.0, 30.0)
            .child(boxxy_gpa::icon_el(
                "boxxy-window-close-symbolic",
                14.0,
                Color::WHITE,
            )),
        )
    }

    fn switcher(&self) -> El {
        let s = self.s;
        let current = s.character().map(|c| c.config.id.as_str());
        let mut shown: Vec<_> = s.catalog.iter().take(SWITCHER_LEN).collect();
        if let Some(info) = s.character()
            && !shown.iter().any(|c| c.config.id == info.config.id)
        {
            shown.truncate(SWITCHER_LEN - 1);
            shown.push(info);
        }
        let more = s.catalog.len() - shown.len();
        let mut switcher = row().gap(6.0).items_center();
        for info in shown {
            let id = info.config.id.clone();
            let selected = current == Some(id.as_str());
            let tint = tint_of(info);
            let name = resolve_character_display_name(info);
            let ring = if selected {
                tint
            } else {
                Color::WHITE.alpha(0.25)
            };
            let mut picture = el()
                .size(SWITCHER_AVATAR, SWITCHER_AVATAR)
                .child(round_avatar(
                    cached_avatar(info).as_ref(),
                    &name,
                    tint,
                    SWITCHER_AVATAR,
                ));
            if let Some(color) = activity_color(&s.activity(info), tint) {
                let at = SWITCHER_AVATAR - 10.0;
                picture = picture.child(
                    dot(color, 11.0)
                        .absolute(at, at)
                        .border(2.0, Color::srgb(GLASS)),
                );
            }
            switcher = switcher.child(
                button(
                    &format!("spotlight-switch-{id}"),
                    &format!("Switch to {name}"),
                    move |s, _| s.open_character(&id),
                )
                .size(SWITCHER_AVATAR + 6.0, SWITCHER_AVATAR + 6.0)
                .border(2.0, ring)
                .help(name)
                .child(picture),
            );
        }
        if s.catalog.len() > 1 {
            let content = if more > 0 {
                label(format!("+{more}"), Color::WHITE)
            } else {
                boxxy_gpa::icon_el("boxxy-tab-overview-symbolic", 15.0, Color::WHITE)
            };
            let mut open = button(
                "spotlight-more",
                "Browse All Characters (Ctrl+K)",
                |s, _| s.toggle_picker(),
            )
            .h(34.0)
            .min_w(34.0)
            .px(9.0)
            .child(content);
            if s.picked.is_some() {
                open = open.border(1.0, Color::WHITE.alpha(0.6));
            }
            switcher = switcher.child(open);
        }
        switcher
    }

    fn identity(&self) -> El {
        let s = self.s;
        let info = s.character();
        let duty = match info {
            Some(info) if !info.config.duties.trim().is_empty() => info.config.duties.trim(),
            Some(_) => "Boxxy AI Companion",
            None => "Talk to any Boxxy character from anywhere",
        };
        let names = col()
            .min_w(0.0)
            .shrink()
            .gap(2.0)
            .child(
                row()
                    .gap(8.0)
                    .items_center()
                    .child(
                        text(self.name.as_str())
                            .shrink()
                            .truncate()
                            .font(type_scale::TITLE_2)
                            .color(Color::WHITE),
                    )
                    .child(dot(self.tint, 8.0)),
            )
            .child(
                text(duty)
                    .shrink()
                    .truncate()
                    .font(type_scale::em(0.86, 400.0))
                    .color(Color::WHITE.alpha(0.8)),
            );
        let who = row()
            .key("spotlight-identity")
            .role("button")
            .label("Switch Character (Ctrl+K)")
            .min_w(0.0)
            .grow(1.0)
            .shrink()
            .gap(13.0)
            .padding(4.0)
            .radius(12.0)
            .items_center()
            .hover_fill(Color::WHITE.alpha(0.08))
            .on_press(|s: &mut Spotlight, _: &mut Tx| s.toggle_picker())
            .child(
                el().radius(AVATAR / 2.0)
                    .fill(Color::srgb(GLASS))
                    .child(round_avatar(
                        info.and_then(cached_avatar).as_ref(),
                        &self.name,
                        self.tint,
                        AVATAR,
                    )),
            )
            .child(names);
        let mut badges = row().gap(6.0).items_center();
        if let Some(info) = info {
            let tasks = s.tasks_of(&info.config.id).count();
            if tasks > 0 {
                let noun = if tasks == 1 { "Task" } else { "Tasks" };
                let arrow = if s.tasks_open { '▴' } else { '▾' };
                badges = badges.child(
                    pill(button("spotlight-tasks", "View Pending Tasks", |s, tx| {
                        s.toggle_tasks(tx);
                    }))
                    .gap(5.0)
                    .border(1.0, self.tint)
                    .child(boxxy_gpa::icon_el(
                        "boxxy-timer-symbolic",
                        13.0,
                        Color::WHITE,
                    ))
                    .child(label(format!("{tasks} {noun} {arrow}"), Color::WHITE)),
                );
            }
            if let Some(model) = info.model_label.as_deref().filter(|m| !m.trim().is_empty()) {
                badges = badges.child(
                    pill(glass("spotlight-model", model))
                        .max_w(180.0)
                        .child(label(model.trim(), Color::WHITE.alpha(0.86))),
                );
            }
        }
        let (status, live) = self.status();
        let color = if live {
            Color::srgb(LIVE)
        } else {
            Color::WHITE
        };
        badges = badges.child(
            pill(glass("spotlight-status", &status))
                .role("status")
                .max_w(220.0)
                .child(label(status, color)),
        );
        row()
            .w_full()
            .gap(12.0)
            .items_center()
            .child(who)
            .child(badges)
    }

    /// The words, and whether a terminal pane has the character.
    fn status(&self) -> (String, bool) {
        if !self.s.online {
            return ("Agent Offline".to_string(), false);
        }
        let Some(session) = &self.s.session else {
            return ("Ready".to_string(), false);
        };
        if session.pane_id.is_some() {
            let status = if session.thinking {
                session.status.clone()
            } else {
                "● Live in Terminal".to_string()
            };
            return (status, true);
        }
        let status = match session.ready {
            false if !session.error.is_empty() => "Unavailable",
            false => "Connecting…",
            true if session.thinking => "Working…",
            true if !session.items.is_empty() => "Active Session",
            true => "Ready",
        };
        (status.to_string(), false)
    }

    /// The reminders of the character, once opened.
    pub(super) fn tasks(&self) -> Option<El> {
        let id = &self.s.character()?.config.id;
        let mut tasks = self.s.tasks_of(id).filter(|_| self.s.tasks_open).peekable();
        tasks.peek()?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs().cast_signed());
        let mut list = col()
            .key("spotlight-task-list")
            .w_full()
            .max_h(140.0)
            .px(10.0)
            .py(6.0)
            .gap(2.0)
            .radius(10.0)
            .fill(self.tok.card_fg.alpha(0.06))
            .border(1.0, self.tint.alpha(0.5))
            .scroll(ScrollSpec::default());
        for task in tasks {
            let (pane, task_id) = (task.pane_id.clone(), task.id.to_string());
            list = list.child(
                row()
                    .key(format!("spotlight-task-{task_id}"))
                    .w_full()
                    .gap(9.0)
                    .py(3.0)
                    .items_center()
                    .child(
                        text(task.payload.as_str())
                            .grow(1.0)
                            .shrink()
                            .truncate()
                            .font(type_scale::em(0.86, 600.0))
                            .color(self.tok.card_fg),
                    )
                    .child(self.dim(format_task_countdown(task.due_at_unix - now)))
                    .child(
                        TactileButton::new(format!("spotlight-task-cancel-{task_id}"), "")
                            .icon("boxxy-window-close-symbolic")
                            .a11y_label("Cancel Task")
                            .tone(TactileTone::Flat)
                            .compact_btn()
                            .build(self.kit)
                            .on_press(move |s: &mut Spotlight, _: &mut Tx| {
                                s.cancel_task(pane.clone(), task_id.clone());
                            }),
                    ),
            );
        }
        Some(list)
    }
}
