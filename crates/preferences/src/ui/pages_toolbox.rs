//! Preferences Page 10: Toolbox & Permissions. Agents always have their tools; this page sets
//! when they have to ask, where Vibe Mode may act, and what goes into their prompts.

use crate::ui::allowed_commands::allowed_commands_group;
use crate::ui::controls::{
    pref_action_row, pref_group, pref_group_with_desc, pref_info_row, pref_row_container,
    pref_stepper_row, pref_switch_row,
};
use crate::ui::page::{PrefPage, PrefRow};
use crate::ui::{
    PreferencesAction, PreferencesHostSignal, PreferencesLiveControls, PreferencesUiState,
};
use boxxy_core_widgets::{BoxedEntryRow, TactileButton, TactileTone};
use boxxy_settings::validate_vibe_trusted_dir;
use boxxy_themes::{boxxy_tokens, type_scale};
use rune::{TextEdit, row, text};
use rune_kit::Kit;

#[must_use]
#[allow(clippy::too_many_lines)]
pub fn toolbox_page<S, L>(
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
    let send = |action: PreferencesAction| {
        let on_action = on_action.clone();
        move |st: &mut S| on_action(st, action.clone())
    };

    PrefPage::new(14.0)
        .child(pref_group(
            "Permissions",
            vec![
                pref_switch_row(
                    "pref-ask-before-shell",
                    "Ask Before Running Commands Outside the Terminal",
                    Some("Agents run builds, tests and other commands behind the scenes. Commands that only read, such as git status or df, never ask. This does not affect file edits, stopping processes or the clipboard."),
                    s.ask_before_shell,
                    kit,
                    send(PreferencesAction::ToggleAskBeforeShell),
                )
                .keywords("shell bash approval approve allow auto dangerous tools sys_shell_exec background"),
                pref_action_row(
                    "pref-open-blacklist",
                    "Protected Paths (BLACKLIST.md)",
                    Some("Files and folders that the file tools never touch"),
                    "Open BLACKLIST.md",
                    TactileTone::Default,
                    kit,
                    send(PreferencesAction::HostSignal(
                        PreferencesHostSignal::OpenBlacklist,
                    )),
                )
                .keywords("blocked permissions"),
                pref_stepper_row(
                    "pref-roundtable-turns",
                    "Character Chat Turn Limit",
                    Some("Maximum number of autonomous turns when characters chat or debate with each other."),
                    s.max_roundtable_turns.to_string(),
                    kit,
                    send(PreferencesAction::StepMaxRoundtableTurns(-1)),
                    send(PreferencesAction::StepMaxRoundtableTurns(1)),
                )
                .keywords("max roundtable rounds drama"),
            ],
        ))
        .child(pref_group_with_desc(
            "Vibe Mode Locations",
            Some("Folders where Vibe Mode can automatically run safe commands and apply file edits (including subfolders)."),
            vibe_rows(state, controls, kit, get_controls_opt, &on_action),
        ))
        .child(allowed_commands_group(state, kit, &on_action))
        .child(pref_group(
            "Web Search",
            vec![
                pref_switch_row(
                    "pref-web-search",
                    "Enable Web Search",
                    Some("Allows agents to search the web using native model search or providers like Tavily."),
                    s.enable_web_search,
                    kit,
                    send(PreferencesAction::ToggleWebSearch),
                )
                .keywords("tavily internet"),
                pref_switch_row(
                    "pref-web-search-default",
                    "Web Search On by Default",
                    Some("Start every new terminal with web search enabled (if allowed)."),
                    s.web_search_on_by_default,
                    kit,
                    send(PreferencesAction::ToggleWebSearchDefault),
                )
                .keywords("tavily internet"),
                pref_switch_row(
                    "pref-native-search",
                    "Prefer Native Provider Search",
                    Some("Use built-in search from Gemini, GPT, Claude, OpenRouter, or OpenCode. OpenRouter and OpenCode charge for each search and are only used without a Tavily key."),
                    s.use_native_search,
                    kit,
                    send(PreferencesAction::ToggleNativeSearch),
                )
                .keywords("gemini gpt claude engines cost"),
            ],
        ))
        .child(pref_group(
            "Memory & Context",
            vec![
                pref_switch_row(
                    "pref-project-instructions",
                    "Follow Project Rules (AGENTS.md)",
                    Some("Characters read the AGENTS.md files of the project you are in. Turn this off for projects you do not trust."),
                    s.use_project_instructions,
                    kit,
                    send(PreferencesAction::ToggleProjectInstructions),
                )
                .keywords("instructions repository guidelines sidebar"),
                pref_switch_row(
                    "pref-auto-dreaming",
                    "Enable Auto-Dreaming",
                    Some("Automatically run a delayed background dream cycle on startup."),
                    s.enable_auto_dreaming,
                    kit,
                    send(PreferencesAction::ToggleAutoDreaming),
                )
                .keywords("memory consolidation durable facts"),
                pref_switch_row(
                    "pref-os-context",
                    "Enable Location and Time Context",
                    Some("Inject location and local time into agent prompts."),
                    s.enable_os_context,
                    kit,
                    send(PreferencesAction::ToggleOsContext),
                )
                .keywords("os environment"),
            ],
        ))
}

fn vibe_rows<S, L>(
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
    const TITLE: &str = "Add Trusted Folder (e.g. ~/Projects, ~/test)";
    const WORDS: &str = "vibe mode directories permissions auto run";
    let tok = boxxy_tokens(kit);
    let mut rows = Vec::new();
    if let Some(lens) = get_controls_opt {
        let edit = &controls.vibe_dir_edit;
        let on_add = on_action.clone();
        let read = lens.clone();
        // A refused folder stays in the field to be corrected.
        let add = move |st: &mut S| {
            let typed = read(st).vibe_dir_edit.text.trim().to_string();
            if typed.is_empty() {
                return;
            }
            if validate_vibe_trusted_dir(&typed).is_ok() {
                let focused = read(st).vibe_dir_edit.focused;
                let mut empty = TextEdit::new("");
                empty.focused = focused;
                read(st).vibe_dir_edit = empty;
            }
            on_add(st, PreferencesAction::AddVibeTrustedDir(typed));
        };
        let on_browse = on_action.clone();
        let on_change = on_action.clone();
        let mut buttons = row().items_center().gap(6.0);
        if !edit.text.trim().is_empty() {
            buttons = buttons.child(
                TactileButton::new("pref-vibe-add", "Add")
                    .tone(TactileTone::Suggested)
                    .build(kit)
                    .on_press(add.clone()),
            );
        }
        buttons = buttons.child(
            TactileButton::new("pref-vibe-browse", "")
                .icon("boxxy-folder-open-symbolic")
                .a11y_label("Browse Folder")
                .build(kit)
                .on_press(move |st: &mut S| {
                    on_browse(
                        st,
                        PreferencesAction::HostSignal(PreferencesHostSignal::BrowseVibeFolder),
                    );
                }),
        );
        rows.push(
            PrefRow::new(
                BoxedEntryRow::new("pref-vibe-dir", TITLE, edit, move |st: &mut S| {
                    &mut lens(st).vibe_dir_edit
                })
                .show_edit_button(false)
                .invalid(state.vibe_dir_error.is_some())
                .on_change(move |st: &mut S, _| {
                    on_change(st, PreferencesAction::ClearVibeDirError);
                })
                .on_commit(move |st: &mut S, _| add(st))
                .trailing(buttons)
                .build(kit),
                TITLE,
            )
            .keywords(WORDS),
        );
    } else {
        rows.push(pref_info_row(TITLE, None, "", kit).keywords(WORDS));
    }
    if let Some(err) = &state.vibe_dir_error {
        rows.push(
            PrefRow::new(
                pref_row_container(
                    text(err.clone())
                        .key("pref-vibe-dir-error")
                        .font(type_scale::em(0.82, 600.0))
                        .color(tok.destructive_text)
                        .shrink()
                        .wrap_anywhere(),
                ),
                err.clone(),
            )
            .keywords(WORDS),
        );
    }
    for (idx, dir) in state.settings.vibe_trusted_dirs.iter().enumerate() {
        let on_remove = on_action.clone();
        rows.push(
            pref_action_row(
                &format!("pref-vibe-rem-{idx}"),
                dir,
                None,
                "Remove",
                TactileTone::Destructive,
                kit,
                move |st: &mut S| on_remove(st, PreferencesAction::RemoveVibeTrustedDir(idx)),
            )
            .keywords("vibe mode trusted folders locations directories"),
        );
    }
    rows
}
