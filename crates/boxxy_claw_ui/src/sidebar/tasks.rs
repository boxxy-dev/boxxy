//! The sidebar's reminders: single tasks, and interval sessions with rounds and breaks.

use boxxy_claw_protocol::{IntervalPhase, IntervalSchedule, ScheduledTask, TaskStatus, TaskType};
use boxxy_themes::{BoxxyChrome, BoxxyTokens, SIDEBAR_PADDING, type_scale};
use chrono::{DateTime, Datelike, Duration, Local, TimeZone, Utc};
use rune::{Color, El, ScrollSpec, Tx, col, el, row, text};
use uuid::Uuid;

/// Rounds beyond this many are counted instead of drawn.
const MAX_PIPS: u32 = 12;
/// The countdown changes colour this close to the end.
const URGENT_SECS: i64 = 15;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskAction {
    TogglePause(Uuid),
    Dismiss(Uuid),
    DismissAll,
}

/// Pending tasks, soonest first. A paused task keeps its place.
#[must_use]
pub fn pending_tasks(tasks: &[ScheduledTask], now: DateTime<Utc>) -> Vec<&ScheduledTask> {
    let mut pending: Vec<_> = tasks
        .iter()
        .filter(|t| t.status == TaskStatus::Pending)
        .collect();
    pending.sort_by_key(|t| {
        let due = t
            .paused_remaining_ms
            .map_or(t.due_at, |ms| now + Duration::milliseconds(ms.max(0)));
        (due, t.id)
    });
    pending
}

/// Whether a countdown is on screen that changes every second.
#[must_use]
pub fn has_running_task(tasks: &[ScheduledTask]) -> bool {
    tasks
        .iter()
        .any(|t| t.status == TaskStatus::Pending && !t.is_paused())
}

/// The middle of the sidebar. `character_name` may be asked for reminders when there are none.
/// `above` scrolls together with the reminders, so that neither pushes the other away.
pub(super) fn tasks_section_view<S: 'static>(
    character_name: &str,
    tasks: &[ScheduledTask],
    above: Option<El>,
    now: DateTime<Utc>,
    tok: &BoxxyTokens,
    on_action: impl Fn(&mut S, TaskAction, &mut Tx) + Clone + 'static,
) -> El {
    let section = col()
        .key("tasks-section")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(6.0);
    let scrolled = |content: El| {
        col()
            .key("tasks-scroll")
            .grow(1.0)
            .min_h(0.0)
            .scroll(ScrollSpec::default())
            .child(content.pr(SIDEBAR_PADDING))
            .sidebar_scroll_bar(tok)
    };
    let pending = pending_tasks(tasks, now);
    if pending.is_empty() {
        let empty = empty_card(character_name, tok);
        return section.child(match above {
            Some(above) => scrolled(col().w_full().gap(8.0).pb(4.0).child(above).child(empty)),
            None => empty,
        });
    }

    let mut header = row()
        .w_full()
        .gap(6.0)
        .items_center()
        .child(
            text("Pending Tasks")
                .font(type_scale::CAPTION_HEADING)
                .color(tok.sidebar_fg),
        )
        .child(
            el().px(7.0)
                .radius(999.0)
                .fill(tok.accent)
                .border(tok.thin_border, tok.control_border)
                .child(
                    text(pending.len().to_string())
                        .font(type_scale::em(0.74, 700.0))
                        .color(tok.accent_fg),
                ),
        )
        .child(el().grow(1.0));
    if pending.len() >= 2 {
        let on_all = on_action.clone();
        header = header.child(
            super::link("tasks-dismiss-all", "Dismiss all", tok)
                .help("Dismiss all pending tasks")
                .on_press(move |s: &mut S, tx: &mut Tx| on_all(s, TaskAction::DismissAll, tx)),
        );
    }

    let list = col()
        .w_full()
        .gap(6.0)
        .pb(4.0)
        .children(pending.into_iter().map(|task| match &task.interval {
            Some(iv) => interval_card(task, iv, now, tok, on_action.clone()),
            None => single_card(task, now, tok, on_action.clone()),
        }));
    match above {
        Some(above) => section.child(scrolled(
            col()
                .w_full()
                .gap(12.0)
                .child(above)
                .child(col().w_full().gap(6.0).child(header).child(list)),
        )),
        None => section.child(header).child(scrolled(list)),
    }
}

pub(super) fn card_frame(el: El, tok: &BoxxyTokens) -> El {
    el.w_full()
        .radius(8.0)
        .fill(tok.panel(tok.card_bg, tok.sidebar_bg))
        .border(tok.border_width, tok.panel_border)
}

fn empty_card(character_name: &str, tok: &BoxxyTokens) -> El {
    card_frame(row().key("tasks-empty"), tok)
        .px(10.0)
        .py(8.0)
        .mt(4.0)
        .gap(10.0)
        .items_center()
        .child(boxxy_gpa::icon_el(
            "boxxy-clock",
            17.0,
            tok.card_fg.alpha(0.55),
        ))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(
                    text("No pending tasks")
                        .font(type_scale::CAPTION_HEADING)
                        .color(tok.card_fg),
                )
                .child(
                    text(format!("Ask {character_name} to set a reminder"))
                        .shrink()
                        .max_lines(2)
                        .font(type_scale::CAPTION)
                        .color(tok.card_fg.alpha(0.55)),
                ),
        )
}

fn caption(label: impl Into<String>, tok: &BoxxyTokens) -> El {
    text(label.into())
        .font(type_scale::CAPTION)
        .color(tok.card_fg.alpha(0.55))
}

/// A round button that only shows its circle under the pointer.
pub(super) fn card_button(key: String, icon: &str, label: &'static str, tok: &BoxxyTokens) -> El {
    el().key(key)
        .role("button")
        .label(label)
        .help(label)
        .focusable(true)
        .press_on_return()
        .size(24.0, 24.0)
        .radius(12.0)
        .center()
        .hover_group()
        .hover_fill(tok.window_bg)
        .child(boxxy_gpa::icon_el(icon, 14.0, tok.card_fg.alpha(0.75)).group_color(tok.window_fg))
}

fn pause_button<S: 'static>(
    key: String,
    task: &ScheduledTask,
    [pause, resume]: [&'static str; 2],
    tok: &BoxxyTokens,
    on_action: impl Fn(&mut S, TaskAction, &mut Tx) + 'static,
) -> El {
    let id = task.id;
    let (icon, label) = if task.is_paused() {
        ("boxxy-media-playback-start-symbolic", resume)
    } else {
        ("boxxy-media-playback-pause-symbolic", pause)
    };
    card_button(key, icon, label, tok)
        .on_press(move |s: &mut S, tx: &mut Tx| on_action(s, TaskAction::TogglePause(id), tx))
}

fn dismiss_button<S: 'static>(
    key: String,
    task: &ScheduledTask,
    label: &'static str,
    tok: &BoxxyTokens,
    on_action: impl Fn(&mut S, TaskAction, &mut Tx) + 'static,
) -> El {
    let id = task.id;
    card_button(key, "boxxy-cross-small-symbolic", label, tok)
        .on_press(move |s: &mut S, tx: &mut Tx| on_action(s, TaskAction::Dismiss(id), tx))
}

fn single_card<S: 'static>(
    task: &ScheduledTask,
    now: DateTime<Utc>,
    tok: &BoxxyTokens,
    on_action: impl Fn(&mut S, TaskAction, &mut Tx) + Clone + 'static,
) -> El {
    let id = task.id;
    let (icon, kind) = match task.task_type {
        TaskType::Notification => ("boxxy-bell", None),
        TaskType::Command => ("boxxy-tui-symbolic", Some("Command")),
        TaskType::Query => ("boxxy-chat-symbolic", Some("Query")),
    };
    let mut payload_font = type_scale::em(0.92, 600.0);
    if task.task_type == TaskType::Command {
        payload_font = payload_font.mono();
    }

    let mut meta = row().gap(5.0).items_center();
    if let Some(kind) = kind {
        meta = meta.child(
            el().px(6.0)
                .py(1.0)
                .radius(5.0)
                .fill(tok.secondary)
                .border(tok.thin_border, tok.control_border)
                .child(
                    text(kind)
                        .font(type_scale::em(0.72, 700.0))
                        .color(tok.secondary_fg),
                ),
        );
    }
    let remaining = remaining_secs(task, now);
    let (countdown, urgent) = if task.is_paused() {
        (format!("Paused ({})", format_clock(remaining)), false)
    } else {
        (format_task_countdown(remaining), remaining <= URGENT_SECS)
    };
    meta = meta.child(
        text(countdown)
            .font(type_scale::CAPTION_HEADING)
            .color(if urgent { tok.warning_text } else { tok.accent }),
    );
    if !task.is_paused() {
        meta = meta
            .child(caption("•", tok))
            .child(caption(format_due_clock(&task.due_at, &now, &Local), tok));
    }

    let mut card = card_frame(row().key(format!("task-card-{id}")), tok)
        .pl(10.0)
        .pr(8.0)
        .py(7.0)
        .gap(10.0)
        .items_center()
        .child(boxxy_gpa::icon_el(icon, 17.0, tok.card_fg))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(
                    text(&task.payload)
                        .shrink()
                        .max_lines(2)
                        .font(payload_font)
                        .color(tok.card_fg),
                )
                .child(meta),
        );
    if task.is_paused() {
        card = card.child(pause_button(
            format!("task-pause-{id}"),
            task,
            ["Pause task", "Resume task"],
            tok,
            on_action.clone(),
        ));
    }
    card.child(dismiss_button(
        format!("task-x-{id}"),
        task,
        "Dismiss task",
        tok,
        on_action,
    ))
}

fn interval_card<S: 'static>(
    task: &ScheduledTask,
    iv: &IntervalSchedule,
    now: DateTime<Utc>,
    tok: &BoxxyTokens,
    on_action: impl Fn(&mut S, TaskAction, &mut Tx) + Clone + 'static,
) -> El {
    let id = task.id;
    let paused = task.is_paused();
    let on_break = iv.phase == IntervalPhase::Break;
    let unit = match iv.round_label.trim() {
        "" => "Round",
        unit => unit,
    };

    let (icon, icon_color) = match (paused, on_break) {
        (true, _) => ("boxxy-clock", tok.card_fg.alpha(0.55)),
        (false, true) => ("boxxy-clock", tok.card_fg),
        (false, false) => ("boxxy-bell", tok.card_fg),
    };
    let (pill, pill_bg, pill_fg) = if paused {
        ("❚❚ PAUSED".to_string(), tok.window_bg, tok.card_fg)
    } else if on_break {
        ("● BREAK".to_string(), tok.warning_bg, tok.warning_fg)
    } else {
        (
            format!(
                "● {} {}/{}",
                unit.to_uppercase(),
                iv.current_round,
                iv.total_rounds
            ),
            tok.secondary,
            tok.secondary_fg,
        )
    };

    let title = row()
        .w_full()
        .gap(4.0)
        .items_center()
        .child(
            text(&task.payload)
                .grow(1.0)
                .min_w(0.0)
                .shrink()
                .truncate()
                .font(type_scale::em(0.92, 600.0))
                .color(tok.card_fg),
        )
        .child(
            el().px(9.0)
                .py(2.0)
                .mr(4.0)
                .radius(6.0)
                .fill(pill_bg)
                .border(tok.thin_border, tok.control_border)
                .child(text(pill).font(type_scale::em(0.72, 800.0)).color(pill_fg)),
        )
        .child(pause_button(
            format!("iv-pause-{id}"),
            task,
            ["Pause session", "Resume session"],
            tok,
            on_action.clone(),
        ))
        .child(dismiss_button(
            format!("iv-x-{id}"),
            task,
            "Dismiss session",
            tok,
            on_action,
        ));

    let mut progress_row = row().w_full().gap(8.0).items_center();
    progress_row = if iv.total_rounds <= MAX_PIPS {
        progress_row.child(round_pips(iv, paused, tok))
    } else {
        let done = if on_break {
            iv.current_round
        } else {
            iv.current_round.saturating_sub(1)
        };
        progress_row.child(caption(format!("{done} / {} done", iv.total_rounds), tok))
    };
    let remaining = remaining_secs(task, now);
    progress_row = progress_row.child(el().grow(1.0)).child(
        text(format!("{} left", format_clock(remaining)))
            .font(type_scale::em(0.88, 800.0))
            .color(if paused {
                tok.card_fg.alpha(0.55)
            } else {
                tok.accent
            }),
    );
    if !paused {
        progress_row = progress_row
            .child(caption("•", tok))
            .child(caption(format_due_clock(&task.due_at, &now, &Local), tok));
    }

    let bar_color = if paused {
        tok.card_fg.alpha(0.36)
    } else if on_break {
        tok.warning_bg
    } else {
        tok.accent
    };
    card_frame(col().key(format!("interval-card-{id}")), tok)
        .px(10.0)
        .pt(9.0)
        .pb(11.0)
        .gap(7.0)
        .child(
            row()
                .w_full()
                .gap(10.0)
                .child(
                    el().pt(4.0)
                        .child(boxxy_gpa::icon_el(icon, 17.0, icon_color)),
                )
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(1.0)
                        .child(title)
                        .child(caption(cadence(iv, unit, paused), tok).shrink().truncate()),
                ),
        )
        .child(progress_row)
        .child(progress_bar(phase_progress(task, iv, now), bar_color, tok))
}

/// What the current phase is, in words.
fn cadence(iv: &IntervalSchedule, unit: &str, paused: bool) -> String {
    let total = iv.total_rounds;
    let next = (iv.current_round + 1).min(total);
    match (iv.phase, paused) {
        (IntervalPhase::Work, true) => {
            format!("Paused on {unit} {} of {total}", iv.current_round)
        }
        (IntervalPhase::Break, true) => {
            format!("Paused on break  •  Next: {unit} {next} of {total}")
        }
        (IntervalPhase::Break, false) => format!("Rest  •  Up next: {unit} {next} of {total}"),
        (IntervalPhase::Work, false) => {
            let work = format_short_span(iv.work_secs);
            let unit = unit.to_lowercase();
            if iv.break_secs > 0 {
                let rest = format_short_span(iv.break_secs);
                format!("{work} {unit}  •  {rest} break")
            } else {
                format!("{work} per {unit}")
            }
        }
    }
}

/// The track of what fills up on a task's card.
fn track_bg(tok: &BoxxyTokens) -> Color {
    tok.panel(tok.trough, tok.panel(tok.card_bg, tok.sidebar_bg))
}

fn round_pips(iv: &IntervalSchedule, paused: bool, tok: &BoxxyTokens) -> El {
    // During a break the finished round counts as done and the next one is waiting.
    let (current, width, color) = match iv.phase {
        IntervalPhase::Work => (iv.current_round, 24.0, tok.highlight),
        IntervalPhase::Break => (iv.current_round + 1, 20.0, tok.warning_bg),
    };
    let current_look = if paused {
        (22.0, tok.card_fg.alpha(0.35))
    } else {
        (width, color)
    };
    row()
        .gap(5.0)
        .items_center()
        .children((1..=iv.total_rounds).map(|round| {
            let (width, fill) = match round.cmp(&current) {
                std::cmp::Ordering::Less => (9.0, tok.accent),
                std::cmp::Ordering::Equal => current_look,
                std::cmp::Ordering::Greater => (9.0, track_bg(tok)),
            };
            el().size(width, 9.0)
                .radius(4.5)
                .fill(fill)
                .border(tok.thin_border, tok.control_border)
        }))
}

fn progress_bar(fraction: f32, color: Color, tok: &BoxxyTokens) -> El {
    row()
        .role("progressbar")
        .label("Time in this phase")
        .range_value(f64::from(fraction), 0.0, 1.0)
        .w_full()
        .h(9.0)
        .radius(4.5)
        .clip_rounded(4.5)
        .fill(track_bg(tok))
        .border(tok.thin_border, tok.control_border)
        .child(el().w(0.0).grow(fraction).h_full().fill(color))
        .child(el().w(0.0).grow(1.0 - fraction))
}

fn remaining_ms(task: &ScheduledTask, now: DateTime<Utc>) -> i64 {
    task.paused_remaining_ms
        .unwrap_or_else(|| (task.due_at - now).num_milliseconds())
        .max(0)
}

/// Counts a started second as a whole one, so a new timer shows its full length.
fn remaining_secs(task: &ScheduledTask, now: DateTime<Utc>) -> i64 {
    remaining_ms(task, now).saturating_add(999) / 1_000
}

fn phase_progress(task: &ScheduledTask, iv: &IntervalSchedule, now: DateTime<Utc>) -> f32 {
    let phase_secs = match iv.phase {
        IntervalPhase::Work => iv.work_secs,
        IntervalPhase::Break => iv.break_secs,
    };
    let total = i64::from(phase_secs.max(1)) * 1_000;
    let elapsed = (total - remaining_ms(task, now)).clamp(0, total);
    #[allow(clippy::cast_precision_loss, clippy::cast_possible_truncation)]
    {
        (elapsed as f64 / total as f64) as f32
    }
}

fn format_short_span(secs: u32) -> String {
    match (secs / 60, secs % 60) {
        (0, secs) => format!("{secs}s"),
        (mins, 0) => format!("{mins}m"),
        (mins, secs) => format!("{mins}m {secs}s"),
    }
}

/// `MM:SS`, or `HH:MM:SS` from an hour up.
#[must_use]
pub fn format_clock(secs: i64) -> String {
    let secs = secs.max(0);
    let (h, m, s) = (secs / 3600, (secs % 3600) / 60, secs % 60);
    if h > 0 {
        format!("{h:02}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// The time left in words: `in 4m 12s`, `in 2h 05m`, `Due now`.
#[must_use]
pub fn format_task_countdown(secs: i64) -> String {
    let (d, h, m, s) = (
        secs / 86_400,
        (secs % 86_400) / 3600,
        (secs % 3600) / 60,
        secs % 60,
    );
    match (d, h, m, s) {
        _ if secs <= 0 => "Due now".to_string(),
        (0, 0, 0, s) => format!("in {s}s"),
        (0, 0, m, 0) => format!("in {m}m"),
        (0, 0, m, s) => format!("in {m}m {s:02}s"),
        (0, h, 0, _) => format!("in {h}h"),
        (0, h, m, _) => format!("in {h}h {m:02}m"),
        (d, 0, ..) => format!("in {d}d"),
        (d, h, ..) => format!("in {d}d {h}h"),
    }
}

/// When a task is due on the wall clock, with the day when that is not today.
fn format_due_clock<Tz: TimeZone>(due: &DateTime<Utc>, now: &DateTime<Utc>, tz: &Tz) -> String
where
    Tz::Offset: std::fmt::Display,
{
    let (due_at, today) = (due.with_timezone(tz), now.with_timezone(tz));
    let format = if due_at.date_naive() == today.date_naive() {
        if (*due - *now).num_seconds() < 120 {
            "%H:%M:%S"
        } else {
            "%H:%M"
        }
    } else if Some(due_at.date_naive()) == today.date_naive().succ_opt() {
        "Tomorrow %H:%M"
    } else if due_at.year() == today.year() {
        "%b %-d, %H:%M"
    } else {
        "%Y-%m-%d %H:%M"
    };
    due_at.format(format).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn times_read_well_at_every_length() {
        let cases = [
            (-5, "Due now"),
            (0, "Due now"),
            (42, "in 42s"),
            (180, "in 3m"),
            (252, "in 4m 12s"),
            (7_200, "in 2h"),
            (7_500, "in 2h 05m"),
            (86_400, "in 1d"),
            (93_600, "in 1d 2h"),
        ];
        for (secs, expected) in cases {
            assert_eq!(format_task_countdown(secs), expected);
        }
        assert_eq!(format_clock(-1), "00:00");
        assert_eq!(format_clock(125), "02:05");
        assert_eq!(format_clock(3661), "01:01:01");
        assert_eq!(format_short_span(80), "1m 20s");
    }

    #[test]
    fn due_clock_names_the_day_when_it_is_not_today() {
        let now = Utc.with_ymd_and_hms(2026, 6, 1, 12, 0, 0).unwrap();
        let due = |secs| format_due_clock(&(now + Duration::seconds(secs)), &now, &Utc);
        assert_eq!(due(60), "12:01:00");
        assert_eq!(due(600), "12:10");
        assert_eq!(due(86_400), "Tomorrow 12:00");
        assert_eq!(due(3 * 86_400), "Jun 4, 12:00");
        assert_eq!(due(365 * 86_400), "2027-06-01 12:00");
    }

    #[test]
    fn a_paused_task_keeps_its_place_and_finished_ones_leave() {
        let now = Utc::now();
        let task = |mins, status, paused| ScheduledTask {
            id: Uuid::new_v4(),
            task_type: TaskType::Notification,
            payload: String::new(),
            due_at: now + Duration::minutes(mins),
            status,
            interval: None,
            paused_remaining_ms: paused,
        };
        let tasks = [
            task(15, TaskStatus::Pending, None),
            // Long past due on the clock, but five minutes were left when it was paused.
            task(-10, TaskStatus::Pending, Some(300_000)),
            task(1, TaskStatus::Completed, None),
            task(3, TaskStatus::Pending, None),
        ];
        let ids: Vec<_> = pending_tasks(&tasks, now).iter().map(|t| t.id).collect();
        assert_eq!(ids, [tasks[3].id, tasks[1].id, tasks[0].id]);
    }
}
