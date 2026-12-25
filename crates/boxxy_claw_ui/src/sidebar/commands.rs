//! The commands the character left running in the background, and how the last ones ended.

use boxxy_claw_protocol::{CommandInfo, CommandState};
use boxxy_themes::{BoxxyTokens, type_scale};
use chrono::{DateTime, TimeDelta, Utc};
use rune::{El, Tx, col, row, text};

use super::tasks::{card_button, card_frame};
use super::{SidebarAction, heading, link, section};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CommandAction {
    Stop(String),
    Dismiss(String),
}

/// Whether a running time is on screen that changes every second.
#[must_use]
pub fn has_running_command(commands: &[CommandInfo]) -> bool {
    commands.iter().any(CommandInfo::is_running)
}

pub(super) fn commands_view<S: 'static>(
    commands: &[CommandInfo],
    now: DateTime<Utc>,
    tok: &BoxxyTokens,
    on_action: impl Fn(&mut S, SidebarAction, &mut Tx) + Clone + 'static,
) -> El {
    let title = if has_running_command(commands) {
        "Running Commands"
    } else {
        "Finished Commands"
    };
    // What still runs comes first, then the latest result.
    let (running, ended): (Vec<_>, Vec<_>) = commands.iter().partition(|c| c.is_running());
    let list =
        col()
            .w_full()
            .gap(6.0)
            .children(running.into_iter().chain(ended.into_iter().rev()).map(|c| {
                let on_action = on_action.clone();
                command_card(c, now, tok, move |s: &mut S, a, tx: &mut Tx| {
                    on_action(s, SidebarAction::Command(a), tx);
                })
            }));
    section(title)
        .key("sb-commands-panel")
        .child(heading(title, tok))
        .child(list)
}

fn command_card<S: 'static>(
    command: &CommandInfo,
    now: DateTime<Utc>,
    tok: &BoxxyTokens,
    on_action: impl Fn(&mut S, CommandAction, &mut Tx) + 'static,
) -> El {
    let id = &command.id;
    let quiet = tok.card_fg.alpha(0.55);
    let status = command.result_label();
    let is_running = status.is_none();
    let color = if is_running {
        tok.accent
    } else if command.failed() {
        tok.destructive_text
    } else if command.state == CommandState::Stopped {
        quiet
    } else {
        tok.success_text
    };
    let status = status.unwrap_or_else(|| command.run_time(now));
    let caption = |content: &str| text(content).font(type_scale::CAPTION);

    let mut meta = row().w_full().gap(5.0).items_center();
    meta = if is_running {
        meta.child(caption(&status).color(color))
    } else {
        meta.child(caption(&status).shrink().truncate().color(color))
    };
    if is_running && !command.last_line.is_empty() {
        meta = meta.child(caption("•").color(quiet)).child(
            caption(&command.last_line)
                .grow(1.0)
                .min_w(0.0)
                .shrink()
                .truncate()
                .color(quiet),
        );
    }

    let action = if is_running {
        CommandAction::Stop(id.clone())
    } else {
        CommandAction::Dismiss(id.clone())
    };
    let button = if is_running {
        link(&format!("sb-command-stop-{id}"), "Stop", tok)
            .mr(0.0)
            .help("Stop this command and everything it started")
    } else {
        card_button(
            format!("sb-command-x-{id}"),
            "boxxy-cross-small-symbolic",
            "Dismiss",
            tok,
        )
    };
    let line = command.command.trim().lines().next().unwrap_or_default();
    card_frame(row().key(format!("sb-command-{id}")), tok)
        .pl(10.0)
        .pr(6.0)
        .py(6.0)
        .gap(6.0)
        .items_center()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .help(command.command.trim().to_string())
                .child(
                    text(line)
                        .shrink()
                        .truncate()
                        .font(type_scale::em(0.86, 600.0).mono())
                        .color(tok.card_fg),
                )
                .child(meta),
        )
        .child(button.on_press(move |s: &mut S, tx: &mut Tx| on_action(s, action.clone(), tx)))
}

/// Two running commands, one with a long line, and a failed one.
#[must_use]
pub fn demo_commands(now: DateTime<Utc>) -> Vec<CommandInfo> {
    let command = |n: usize, command: &str, last_line: &str, secs, exit_code: Option<i32>| {
        let started_at = now - TimeDelta::seconds(secs);
        CommandInfo {
            id: format!("cmd-{n}"),
            session_id: "demo".to_string(),
            command: command.to_string(),
            cwd: "/home/demo/projects/boxxy".to_string(),
            state: if exit_code.is_some() {
                CommandState::Exited
            } else {
                CommandState::Running
            },
            exit_code,
            started_at,
            finished_at: exit_code.map(|_| started_at + TimeDelta::seconds(95)),
            log_path: "/tmp/demo.log".to_string(),
            last_line: last_line.to_string(),
            background: true,
            reported: false,
            hidden: false,
        }
    };
    vec![
        command(
            1,
            "cargo clippy --all-targets",
            "error: could not compile",
            900,
            Some(101),
        ),
        command(2, "npm run dev", "GET /index.html 200 in 14ms", 4_210, None),
        command(
            3,
            "cargo test --workspace --locked -- --test-threads=4 --include-ignored",
            "test workflows::long_commands::a_queued_message_takes_the_result_along ... ok",
            200,
            None,
        ),
    ]
}
