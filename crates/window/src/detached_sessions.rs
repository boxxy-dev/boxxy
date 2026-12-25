//! Background shells: the count pill in the header bar and tab overview, and the dialog that
//! brings detached shells back or ends them.

#![forbid(unsafe_code)]

use boxxy_agent::ipc::pty::DetachedSessionInfo;
use boxxy_core_widgets::{BoxedList, TactileButton, TactileTone};
use boxxy_themes::{boxxy_tokens, type_scale};
use rune::{Anim, El, col, el, row, text};
use rune_kit::Kit;

use crate::close_protection::{dialog_backdrop, dialog_button, dialog_card, dialog_list};

/// Actions emitted by [`background_shells_dialog_view`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackgroundShellsAction {
    Reattach { pid: u32, cwd: String },
    Terminate(u32),
    RestoreAll,
    TerminateAll,
    Dismiss,
}

/// State for the Background Shells dialog.
#[derive(Clone, Debug, Default)]
pub struct BackgroundShellsDialogState {
    pub open: bool,
    pub sessions: Vec<DetachedSessionInfo>,
}

impl BackgroundShellsDialogState {
    #[must_use]
    pub const fn count(&self) -> usize {
        self.sessions.len()
    }

    /// Takes the daemon's list. The dialog closes when nothing is left in it.
    pub fn set_sessions(&mut self, sessions: Vec<DetachedSessionInfo>) {
        self.sessions = sessions;
        self.open &= !self.sessions.is_empty();
    }

    /// Shows the result of `action` at once; the daemon's next list confirms it.
    pub fn apply(&mut self, action: &BackgroundShellsAction) {
        match action {
            BackgroundShellsAction::Dismiss => self.open = false,
            BackgroundShellsAction::Reattach { pid, .. }
            | BackgroundShellsAction::Terminate(pid) => {
                self.sessions.retain(|s| s.pid != *pid);
                self.open &= !self.sessions.is_empty();
            }
            BackgroundShellsAction::RestoreAll | BackgroundShellsAction::TerminateAll => {
                self.set_sessions(Vec::new());
            }
        }
    }
}

/// Title and subtitle of a shell's row.
#[must_use]
pub fn background_shell_text(shell: &DetachedSessionInfo) -> (String, String) {
    let mut title = if shell.foreground_process.is_empty() {
        "Background Process".to_string()
    } else {
        shell.foreground_process.clone()
    };
    if shell.waiting_for_input {
        title.push_str(" — Waiting for input");
    }

    let cwd = if shell.cwd.is_empty() {
        "~"
    } else {
        &shell.cwd
    };
    let idle = match shell.idle_secs {
        secs @ 0..60 => format!("{secs}s idle"),
        secs @ 60..3600 => format!("{}m idle", secs / 60),
        secs => format!("{}h idle", secs / 3600),
    };
    let mut subtitle = format!("{cwd} • {idle}");
    let name = &shell.character_name;
    if !name.is_empty() && !title.to_lowercase().starts_with(&name.to_lowercase()) {
        subtitle.push_str(&format!(" • {name}"));
    }
    match shell.pending_task_count {
        0 => {}
        1 => subtitle.push_str(" • 1 reminder"),
        count => subtitle.push_str(&format!(" • {count} reminders")),
    }
    (title, subtitle)
}

/// Capsule with the number of background shells, or none without any. It changes color when one
/// of them waits for input.
#[must_use]
pub fn background_shells_pill(
    key: &'static str,
    state: &BackgroundShellsDialogState,
    kit: &Kit,
) -> Option<El> {
    let count = state.count();
    if count == 0 {
        return None;
    }
    let tok = boxxy_tokens(kit);
    let waiting = state.sessions.iter().any(|s| s.waiting_for_input);
    let (fill, fg) = if waiting {
        (tok.highlight, tok.highlight_fg)
    } else {
        (tok.secondary, tok.secondary_fg)
    };
    let hover = fill.mix(rune::Color::WHITE, 0.16);
    let label = match (count, waiting) {
        (1, false) => "1 background shell".to_string(),
        (_, false) => format!("{count} background shells"),
        (1, true) => "1 background shell, waiting for input".to_string(),
        (_, true) => format!("{count} background shells, waiting for input"),
    };
    Some(
        el().key(key)
            .role("button")
            .label(label)
            .focusable(true)
            .keyboard_focus_only()
            .center()
            .min_h(24.0)
            .px(9.0)
            .radius(12.0)
            .fill(fill)
            .hover_fill(hover)
            .press_fill(hover)
            .hover_motion(Anim::INSTANT, Anim::INSTANT)
            .press_motion(Anim::INSTANT, Anim::INSTANT)
            .border(tok.thin_border, tok.control_border)
            .child(
                row()
                    .gap(5.0)
                    .items_center()
                    .child(boxxy_gpa::icon_el(
                        "boxxy-utilities-terminal-symbolic",
                        13.0,
                        fg,
                    ))
                    .child(
                        text(count.to_string())
                            .font(type_scale::CAPTION_HEADING)
                            .color(fg),
                    ),
            ),
    )
}

/// Renders the neo-brutalist Background Shells dialog when open. It is modal unless `covered` by
/// another modal.
pub fn background_shells_dialog_view<S, F>(
    state: &BackgroundShellsDialogState,
    covered: bool,
    kit: &Kit,
    on_action: F,
) -> Option<El>
where
    S: 'static,
    F: Fn(&mut S, BackgroundShellsAction) + Clone + 'static,
{
    if !state.open {
        return None;
    }

    let tok = boxxy_tokens(kit);
    let press = |action: BackgroundShellsAction| {
        let on_action = on_action.clone();
        move |s: &mut S| on_action(s, action.clone())
    };
    let flat = |key: String, label: &str, color| {
        TactileButton::new(key, "")
            .a11y_label(label)
            .tone(TactileTone::Flat)
            .build(kit)
            .child(text(label).font(type_scale::HEADING).color(color))
    };

    let mut list = BoxedList::new("bg-shells-list").below(tok.popover_bg);
    for shell in &state.sessions {
        let pid = shell.pid;
        let (title, subtitle) = background_shell_text(shell);
        let reattach = BackgroundShellsAction::Reattach {
            pid,
            cwd: shell.cwd.clone(),
        };
        list = list.row(
            row()
                .key(format!("bg-shell-row-{pid}"))
                .w_full()
                .px(12.0)
                .py(9.0)
                .gap(6.0)
                .items_center()
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .gap(2.0)
                        .child(
                            text(title)
                                .shrink()
                                .truncate()
                                .font(type_scale::BODY)
                                .color(tok.card_fg),
                        )
                        .child(
                            text(subtitle)
                                .shrink()
                                .wrap()
                                .font(type_scale::SUBTITLE)
                                .color(tok.card_fg.alpha(0.7)),
                        ),
                )
                .child(
                    flat(format!("bg-reattach-{pid}"), "Reattach", tok.accent)
                        .on_press(press(reattach)),
                )
                .child(
                    flat(format!("bg-term-{pid}"), "Terminate", tok.destructive_text)
                        .on_press(press(BackgroundShellsAction::Terminate(pid))),
                ),
        );
    }

    let actions = row()
        .key("bg-shells-actions")
        .w_full()
        .gap(10.0)
        .child(
            dialog_button("bg-close", "Close", TactileTone::Default, kit)
                .on_press(press(BackgroundShellsAction::Dismiss)),
        )
        .child(
            dialog_button(
                "bg-terminate-all",
                "Terminate All",
                TactileTone::Destructive,
                kit,
            )
            .on_press(press(BackgroundShellsAction::TerminateAll)),
        )
        .child(
            dialog_button("bg-restore-all", "Restore All", TactileTone::Suggested, kit)
                .on_press(press(BackgroundShellsAction::RestoreAll)),
        );

    let mut card = dialog_card(
        "bg-shells-card",
        "Background Shells",
        "Detached terminal sessions kept alive by the Boxxy daemon.",
        500.0,
        kit,
    )
    .role("dialog")
    .child(dialog_list("bg-shells-scroll", 280.0, list, kit))
    .child(actions);
    if !covered {
        card = card.modal(false, press(BackgroundShellsAction::Dismiss));
    }
    Some(dialog_backdrop("bg-shells-backdrop", card, kit))
}
