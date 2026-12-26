//! The "Allowed Commands" group of the Toolbox page: what the user always allows, by project.

use std::path::Path;

use boxxy_core_widgets::TactileTone;
use boxxy_settings::Settings;
use rune_kit::Kit;

use crate::ui::controls::{pref_action_row, pref_group_with_desc, pref_info_row};
use crate::ui::page::PrefGroup;
use crate::ui::{PreferencesAction, PreferencesUiState};

const WORDS: &str = "always allow allowed permissions projects approve revoke forget";

/// The projects whose folder is gone. Looks at the disk, so never call it in `view`.
pub(super) fn missing_projects(settings: &Settings) -> Vec<String> {
    settings
        .project_permissions
        .iter()
        .filter(|project| !Path::new(&project.dir).is_dir())
        .map(|project| project.dir.clone())
        .collect()
}

pub(super) fn allowed_commands_group<S: 'static>(
    state: &PreferencesUiState,
    kit: &Kit,
    on_action: &(impl Fn(&mut S, PreferencesAction) + Clone + 'static),
) -> PrefGroup {
    let send = |action: PreferencesAction| {
        let on_action = on_action.clone();
        move |st: &mut S| on_action(st, action.clone())
    };
    let mut rows = Vec::new();
    for (idx, project) in state.settings.project_permissions.iter().enumerate() {
        let is_missing = state.missing_projects.contains(&project.dir);
        rows.push(
            pref_action_row(
                &format!("pref-allowed-project-{idx}"),
                &project.dir,
                Some(if is_missing {
                    "This folder no longer exists"
                } else {
                    "Project"
                }),
                "Remove All",
                TactileTone::Destructive,
                kit,
                send(PreferencesAction::RemoveProjectPermissions(idx)),
            )
            .keywords(&format!("{WORDS} {}", project.commands.join(" "))),
        );
        for (nth, command) in project.commands.iter().enumerate() {
            rows.push(
                pref_action_row(
                    &format!("pref-allowed-{idx}-{nth}"),
                    command,
                    None,
                    "Remove",
                    TactileTone::Default,
                    kit,
                    send(PreferencesAction::RemoveAllowedCommand {
                        project: idx,
                        command: nth,
                    }),
                )
                .keywords(&format!("{WORDS} {}", project.dir)),
            );
        }
    }
    if rows.is_empty() {
        rows.push(
            pref_info_row(
                "No Commands Yet",
                Some("When a character asks to run a command such as cargo test, choose “Always allow”."),
                "Empty",
                kit,
            )
            .keywords(WORDS),
        );
    }
    pref_group_with_desc(
        "Allowed Commands",
        Some(
            "Characters run these without asking, each only in its own project. They run the project's own code.",
        ),
        rows,
    )
}

impl PreferencesUiState {
    pub(super) fn remove_allowed_command(&mut self, project: usize, command: usize) {
        let projects = &mut self.settings.project_permissions;
        let Some(commands) = projects.get_mut(project).map(|p| &mut p.commands) else {
            return;
        };
        if command < commands.len() {
            commands.remove(command);
        }
        if commands.is_empty() {
            projects.remove(project);
        }
    }

    pub(super) fn remove_project_permissions(&mut self, project: usize) {
        if project < self.settings.project_permissions.len() {
            self.settings.project_permissions.remove(project);
        }
    }
}
