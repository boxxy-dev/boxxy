//! Preferences Page 12: Advanced.

use crate::ui::controls::{
    boxxy_switch, pref_action_row, pref_control_row, pref_group, pref_group_with_desc,
    pref_info_row, pref_switch_row,
};
use crate::ui::page::{PrefPage, PrefRow};
use crate::ui::{
    PreferencesAction, PreferencesHostSignal, PreferencesLiveControls, PreferencesUiState,
};
use boxxy_core_widgets::{BoxedEntryRow, TactileTone};
use boxxy_settings::Settings;
use rune_kit::Kit;

/// Page 12: Advanced (shell, daemon, file path pattern, debug flags, config folder).
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn advanced_page<S, L>(
    state: &PreferencesUiState,
    controls: &PreferencesLiveControls,
    kit: &Kit,
    get_controls_opt: Option<L>,
    on_action: impl Fn(&mut S, PreferencesAction) + Clone + 'static,
) -> PrefPage
where
    S: 'static,
    L: for<'a> Fn(&'a mut S) -> &'a mut PreferencesLiveControls + Clone + 'static,
{
    let s = &state.settings;
    let on_login = on_action.clone();
    let on_keep = on_action.clone();
    let on_config = on_action.clone();
    let on_reset = on_action.clone();
    let command_row = custom_command_row(s, controls, kit, get_controls_opt.clone(), &on_action);
    let regex_rows = regex_rows(state, controls, kit, get_controls_opt, &on_action);
    let on_restart = on_action.clone();
    let on_grid = on_action.clone();
    let on_prog = on_action;

    PrefPage::new(14.0)
        .child(pref_group(
            "Shell",
            vec![
                pref_switch_row(
                    "pref-login-shell",
                    "Login Shell",
                    Some("Spawn terminal as a login shell."),
                    s.login_shell,
                    kit,
                    move |st: &mut S| on_login(st, PreferencesAction::ToggleLoginShell),
                ),
                command_row,
                pref_switch_row(
                    "pref-pty-persistence",
                    "Always Keep Running Processes in Background",
                    Some("Automatically move running processes to the background when closing a tab or window without showing the confirmation dialog."),
                    s.pty_persistence,
                    kit,
                    move |st: &mut S| on_keep(st, PreferencesAction::TogglePtyPersistence),
                )
                .keywords("persistent shells detach buffer"),
            ],
        ))
        .child(pref_group(
            "Host Daemon",
            vec![
                pref_action_row(
                    "pref-restart-agent",
                    "Host Daemon (boxxy-agent)",
                    Some("Open terminals keep running. Claw sessions end and background shells close."),
                    "Restart Agent",
                    TactileTone::Destructive,
                    kit,
                    move |st: &mut S| {
                        on_restart(
                            st,
                            PreferencesAction::HostSignal(PreferencesHostSignal::RestartAgent),
                        );
                    },
                )
                .keywords("process d-bus ptys claw sessions"),
            ],
        ))
        .child(pref_group(
            "Diagnostics",
            vec![
                pref_switch_row(
                    "pref-show-vte-grid",
                    "Show Terminal Cell Grid Overlay",
                    Some("Draw grid lines representing terminal cells."),
                    s.show_vte_grid,
                    kit,
                    move |st: &mut S| on_grid(st, PreferencesAction::ToggleShowVteGrid),
                )
                .keywords("vte lines"),
                pref_switch_row(
                    "pref-osc-progress",
                    "OSC 9;4 Progress Bar",
                    Some("Show a visual progress bar for OSC 9;4 sequences (e.g. flatpak, cargo)"),
                    s.enable_progress_bar,
                    kit,
                    move |st: &mut S| on_prog(st, PreferencesAction::ToggleProgressBar),
                )
                .keywords("taskbar"),
            ],
        ))
        .child(pref_group_with_desc(
            "Terminal Interaction",
            Some("What counts as a file path for Ctrl+Click."),
            regex_rows,
        ))
        .child(pref_group(
            "Config",
            vec![
                pref_action_row(
                    "pref-open-config-folder",
                    "Open Config Folder",
                    Some("Manage settings and configuration directly"),
                    "Open Folder",
                    TactileTone::Default,
                    kit,
                    move |st: &mut S| {
                        on_config(
                            st,
                            PreferencesAction::HostSignal(PreferencesHostSignal::OpenConfigFolder),
                        );
                    },
                )
                .keywords("directory"),
                pref_action_row(
                    "pref-reset-everything",
                    "Reset Everything",
                    Some("Deletes all settings and configuration."),
                    "Reset",
                    TactileTone::Destructive,
                    kit,
                    move |st: &mut S| on_reset(st, PreferencesAction::AskResetEverything),
                )
                .keywords("destructive"),
            ],
        ))
}

fn custom_command_row<S, L>(
    s: &Settings,
    controls: &PreferencesLiveControls,
    kit: &Kit,
    get_controls_opt: Option<L>,
    on_action: &(impl Fn(&mut S, PreferencesAction) + Clone + 'static),
) -> PrefRow
where
    S: 'static,
    L: for<'a> Fn(&'a mut S) -> &'a mut PreferencesLiveControls + Clone + 'static,
{
    const TITLE: &str = "Run a custom command";
    let on_toggle = on_action.clone();
    let toggle = boxxy_switch(
        "pref-use-custom-command",
        s.use_custom_command,
        TITLE,
        kit,
        move |st: &mut S| on_toggle(st, PreferencesAction::ToggleCustomCommand),
    );
    let Some(lens) = get_controls_opt else {
        return pref_control_row(TITLE, Some(&s.custom_command), toggle, kit).keywords("shell");
    };
    let read = lens.clone();
    let on_change = on_action.clone();
    PrefRow::labeled(
        BoxedEntryRow::new(
            "pref-custom-command",
            TITLE,
            &controls.custom_command_edit,
            move |st: &mut S| &mut lens(st).custom_command_edit,
        )
        .placeholder("e.g. fish --private")
        .mono(true)
        .on_change(move |st: &mut S, _| {
            let command = read(st).custom_command_edit.text.clone();
            on_change(st, PreferencesAction::SetCustomCommand(command));
        })
        .trailing(toggle)
        .build(kit),
        TITLE,
        None,
    )
    .keywords("shell")
}

fn regex_rows<S, L>(
    state: &PreferencesUiState,
    controls: &PreferencesLiveControls,
    kit: &Kit,
    get_controls_opt: Option<L>,
    on_action: &(impl Fn(&mut S, PreferencesAction) + Clone + 'static),
) -> Vec<PrefRow>
where
    S: 'static,
    L: for<'a> Fn(&'a mut S) -> &'a mut PreferencesLiveControls + Clone + 'static,
{
    const TITLE: &str = "File Path Regex";
    let pattern = &state.settings.custom_regex;
    let entry = if let Some(lens) = get_controls_opt.clone() {
        let read = lens.clone();
        let on_change = on_action.clone();
        let edit = &controls.custom_regex_edit;
        PrefRow::new(
            BoxedEntryRow::new("pref-custom-regex", TITLE, edit, move |st: &mut S| {
                &mut lens(st).custom_regex_edit
            })
            .mono(true)
            .invalid(state.custom_regex_invalid && edit.focused)
            .on_change(move |st: &mut S, _| {
                let pattern = read(st).custom_regex_edit.text.clone();
                on_change(st, PreferencesAction::SetCustomRegex(pattern));
            })
            .build(kit),
            TITLE,
        )
    } else {
        pref_info_row(TITLE, None, pattern, kit)
    };
    let on_reset = on_action.clone();
    vec![
        entry.keywords("ctrl+click pattern"),
        pref_action_row(
            "pref-reset-regex",
            "Reset to Default",
            None,
            "Reset",
            TactileTone::Default,
            kit,
            move |st: &mut S| {
                // An edited field keeps its text, so it has to change here.
                if let Some(lens) = &get_controls_opt {
                    lens(st).custom_regex_edit.focused = false;
                }
                on_reset(st, PreferencesAction::ResetCustomRegex);
            },
        )
        .keywords("regex pattern"),
    ]
}
