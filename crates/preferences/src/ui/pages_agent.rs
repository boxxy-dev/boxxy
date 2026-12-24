//! Preferences Pages 5, 6, 8 and 9: Characters, Desktop Integrations, Skills and Claw UI & Sounds.

use crate::integrations::{Integration, IntegrationRow};
use crate::ui::controls::{
    pref_action_row, pref_control_row, pref_group, pref_info_row, pref_segmented_row,
    pref_stepper_row, pref_switch_row,
};
use crate::ui::page::{PrefPage, PrefRow};
use crate::ui::{PreferencesAction, PreferencesHostSignal, PreferencesUiState};
use boxxy_core_widgets::{TactileButton, TactileTone, boxxy_spinner};
use boxxy_keybindings::ShortcutId;
use boxxy_settings::{
    BOXXY_CHARACTER_CREATOR_SLUG, BOXXY_SELF_DEV_SLUG, BOXXY_SHADER_CREATOR_SLUG,
    BOXXY_THEME_CREATOR_SLUG, Currency,
};
use rune::row;
use rune_kit::Kit;

const BUNDLED_SKILLS: &[(&str, &str)] = &[
    (
        BOXXY_CHARACTER_CREATOR_SLUG,
        "Guide for authoring Characters v2 personas",
    ),
    (
        BOXXY_SHADER_CREATOR_SLUG,
        "Guide for authoring Ghostty/Boxxy GLSL/WGSL shaders",
    ),
    (
        BOXXY_THEME_CREATOR_SLUG,
        "Guide for authoring Themes v2 packages",
    ),
    (
        BOXXY_SELF_DEV_SLUG,
        "Boxxy-Rune self-development architecture skill",
    ),
];

/// Page 5: Characters ("You" profile + Available Characters + Reset to Defaults double-confirm).
#[must_use]
pub fn characters_page<S: 'static>(
    state: &PreferencesUiState,
    kit: &Kit,
    on_action: impl Fn(&mut S, PreferencesAction) + Clone + 'static,
) -> PrefPage {
    let s = &state.settings;
    let display_name = if s.user_profile.display_name.trim().is_empty() {
        "You"
    } else {
        s.user_profile.display_name.as_str()
    };

    let on_store = on_action.clone();
    let on_folder = on_action.clone();
    let on_reset = on_action;

    PrefPage::new(14.0)
        .child(pref_group(
            "You",
            vec![
                pref_info_row(
                    "Display Name",
                    Some("Shown on your Claw messages"),
                    display_name,
                    kit,
                ),
                pref_info_row(
                    "Profile Accent",
                    Some("Custom user message tint"),
                    s.user_profile.color.as_deref().unwrap_or("Theme Default"),
                    kit,
                ),
            ],
        ))
        .child(pref_group(
            "Available Characters",
            vec![
                pref_action_row(
                    "pref-chars-browse-store",
                    "Community Characters",
                    Some("Install Characters v2 packages with portraits & greetings"),
                    "Browse Store…",
                    TactileTone::Highlight,
                    kit,
                    move |st: &mut S| {
                        on_store(
                            st,
                            PreferencesAction::HostSignal(PreferencesHostSignal::OpenStore),
                        );
                    },
                )
                .keywords("personas agents avatar"),
                pref_action_row(
                    "pref-chars-open-folder",
                    "Characters Folder",
                    Some("Changes in the characters folder apply automatically."),
                    "Open Folder",
                    TactileTone::Default,
                    kit,
                    move |st: &mut S| {
                        on_folder(
                            st,
                            PreferencesAction::HostSignal(
                                PreferencesHostSignal::OpenCharactersFolder,
                            ),
                        );
                    },
                )
                .keywords("personas directory"),
                pref_action_row(
                    "pref-chars-reset-defaults",
                    "Reset Bundled Characters",
                    Some("Restores built-in character prompts & assets"),
                    if state.reset_chars_armed {
                        "Confirm Reset"
                    } else {
                        "Reset to Defaults"
                    },
                    TactileTone::Destructive,
                    kit,
                    move |st: &mut S| on_reset(st, PreferencesAction::ArmOrConfirmResetCharacters),
                )
                .keywords("personas restore"),
            ],
        ))
}

/// Page 6: Desktop Integrations (Nautilus, GNOME MCP Server, GNOME Shell Companion).
#[must_use]
pub fn integrations_page<S: 'static>(
    state: &PreferencesUiState,
    kit: &Kit,
    on_action: impl Fn(&mut S, PreferencesAction) + Clone + 'static,
) -> PrefPage {
    let on_naut = on_action.clone();

    PrefPage::new(14.0)
        .child(pref_group(
            "File Manager",
            vec![
                pref_switch_row(
                    "pref-nautilus-ext",
                    "Nautilus \"Open in Boxxy\" Extension",
                    Some("Add \"Open With Boxxy\" to the right-click context menu in Files (requires nautilus-python)."),
                    state.settings.nautilus_integration,
                    kit,
                    move |st: &mut S| on_naut(st, PreferencesAction::ToggleNautilusIntegration),
                )
                .keywords("context menu open with boxxy"),
            ],
        ))
        .child(pref_group(
            "GNOME Desktop Extensions (SHA-256 Verified)",
            Integration::ALL
                .into_iter()
                .map(|which| integration_row(which, state.integration(which), kit, &on_action))
                .collect(),
        ))
}

fn integration_row<S: 'static>(
    which: Integration,
    state: &IntegrationRow,
    kit: &Kit,
    on_action: &(impl Fn(&mut S, PreferencesAction) + Clone + 'static),
) -> PrefRow {
    let (key, keywords) = match which {
        Integration::GnomeMcp => (
            "pref-install-gnome-mcp",
            "shell extension bridge windows workspaces install update",
        ),
        Integration::GnomeCompanion => (
            "pref-install-gnome-companion",
            "shell extension top bar indicator background shells reminders shortcuts install update",
        ),
    };
    let mut buttons = row().gap(8.0).items_center();
    if state.is_busy() {
        buttons = buttons.child(boxxy_spinner(16.0));
    }
    if state.can_enable() {
        let on_enable = on_action.clone();
        buttons = buttons.child(
            TactileButton::new(format!("{key}-enable"), "Enable")
                .tone(TactileTone::Suggested)
                .build(kit)
                .on_press(move |st: &mut S| {
                    on_enable(st, PreferencesAction::EnableIntegration(which));
                }),
        );
    }
    let on_use = on_action.clone();
    buttons = buttons.child(
        TactileButton::new(key, state.button_label())
            .tone(if state.offers_install() {
                TactileTone::Suggested
            } else {
                TactileTone::Default
            })
            .disabled(state.is_busy())
            .build(kit)
            .on_press(move |st: &mut S| on_use(st, PreferencesAction::UseIntegration(which))),
    );
    pref_control_row(which.title(), Some(&state.subtitle(which)), buttons, kit).keywords(keywords)
}

/// Page 8: Skills (Bundled & Store Skills v2 toggles + Browse Store / Open Folder).
#[must_use]
pub fn skills_page<S: 'static>(
    state: &PreferencesUiState,
    kit: &Kit,
    on_action: impl Fn(&mut S, PreferencesAction) + Clone + 'static,
) -> PrefPage {
    let mut rows = Vec::new();
    for (slug, desc) in BUNDLED_SKILLS {
        let enabled = !state.settings.disabled_skills.iter().any(|s| s == slug);
        let slug_owned = (*slug).to_string();
        let on_tog = on_action.clone();
        rows.push(pref_switch_row(
            &format!("pref-skill-{slug}"),
            slug,
            Some(desc),
            enabled,
            kit,
            move |st: &mut S| {
                on_tog(
                    st,
                    PreferencesAction::ToggleSkillEnabled(slug_owned.clone()),
                );
            },
        ));
    }

    let on_store = on_action.clone();
    let on_folder = on_action;
    PrefPage::new(14.0)
        .child(pref_group("Bundled Skills v2", rows))
        .child(pref_group(
            "Community & Custom Skills",
            vec![
                pref_action_row(
                    "pref-skills-browse-store",
                    "Boxxy Store Skills",
                    Some("Discover and install Skills v2 packages"),
                    "Browse Store…",
                    TactileTone::Highlight,
                    kit,
                    move |st: &mut S| {
                        on_store(
                            st,
                            PreferencesAction::HostSignal(PreferencesHostSignal::OpenStoreSkills),
                        );
                    },
                )
                .keywords("community install"),
                pref_action_row(
                    "pref-skills-open-folder",
                    "Skills Folder",
                    Some("Changes in the skills folder apply automatically."),
                    "Open Folder",
                    TactileTone::Default,
                    kit,
                    move |st: &mut S| {
                        on_folder(
                            st,
                            PreferencesAction::HostSignal(PreferencesHostSignal::OpenSkillsFolder),
                        );
                    },
                )
                .keywords("directory custom"),
            ],
        ))
}

/// Page 9: Claw UI & Sounds (gap, code blocks, tips, font scale 60..220%, currency, sounds, live Ask Claw shortcut).
#[must_use]
pub fn claw_ui_page<S: 'static>(
    state: &PreferencesUiState,
    kit: &Kit,
    on_action: impl Fn(&mut S, PreferencesAction) + Clone + 'static,
) -> PrefPage {
    let s = &state.settings;
    let ask_shortcut = boxxy_keybindings::keymap()
        .primary_human_label(ShortcutId::AskClaw)
        .unwrap_or_else(|| "Unbound".to_string());

    let on_gap = on_action.clone();
    let on_code = on_action.clone();
    let on_tips = on_action.clone();
    let on_sd = on_action.clone();
    let on_si = on_action.clone();
    let on_curr = on_action.clone();
    let on_timer = on_action.clone();
    let on_task = on_action.clone();
    let on_badge = on_action;

    PrefPage::new(14.0)
        .child(pref_group(
            "Claw Overlay & Typography",
            vec![
                pref_switch_row(
                    "pref-overlay-gap",
                    "Overlay Bottom Gap",
                    Some("Leave a gap below the Claw drawer so the terminal remains visible behind it."),
                    s.overlay_bottom_gap,
                    kit,
                    move |st: &mut S| on_gap(st, PreferencesAction::ToggleOverlayBottomGap),
                )
                .keywords("bottom space drawer margin"),
                pref_switch_row(
                    "pref-always-code",
                    "Always Expand Code & Diff Blocks",
                    Some("Expand file edit diffs and long code blocks inline by default instead of tucking them into the turn trace (Ctrl+Shift+D)."),
                    s.always_show_code_blocks,
                    kit,
                    move |st: &mut S| on_code(st, PreferencesAction::ToggleAlwaysShowCodeBlocks),
                )
                .keywords("collapse trace"),
                pref_switch_row(
                    "pref-enable-tips",
                    "Show Rotating Drawer Tips",
                    Some("Display rotating usage hints in the Claw drawer while the agent is thinking."),
                    s.enable_tips,
                    kit,
                    move |st: &mut S| on_tips(st, PreferencesAction::ToggleEnableTips),
                )
                .keywords("hints usage help"),
                pref_stepper_row(
                    "pref-overlay-scale",
                    "Overlay Font Scale",
                    Some("Scale all text in the Claw overlay. You can also press Ctrl++ or Ctrl+- while the overlay is open."),
                    format!("{}%", s.overlay_font_scale),
                    kit,
                    move |st: &mut S| on_sd(st, PreferencesAction::StepOverlayFontScale(-10)),
                    move |st: &mut S| on_si(st, PreferencesAction::StepOverlayFontScale(10)),
                )
                .keywords("zoom text size percentage"),
                pref_info_row(
                    "Ask Boxxy-Claw Shortcut",
                    Some("Reveal and focus the Claw message bar"),
                    &ask_shortcut,
                    kit,
                ),
            ],
        ))
        .child(pref_group(
            "Currency & Audio Cues",
            vec![
                pref_segmented_row(
                    "pref-currency",
                    "Display Currency",
                    Some("Currency used to display session spend in the Claw sidebar."),
                    &[
                        ("USD", s.currency == Currency::Usd),
                        ("EUR", s.currency == Currency::Eur),
                        ("CNY", s.currency == Currency::Cny),
                        ("INR", s.currency == Currency::Inr),
                        ("BRL", s.currency == Currency::Brl),
                    ],
                    kit,
                    move |st: &mut S, idx| {
                        let c = Currency::all().get(idx).copied().unwrap_or(Currency::Usd);
                        on_curr(st, PreferencesAction::SetCurrency(c));
                    },
                )
                .keywords("cost spend price dollar euro yuan rupee real"),
                pref_switch_row(
                    "pref-timer-sounds",
                    "Timer & Interval Sounds",
                    Some("Play a sound when a scheduled reminder or timer finishes."),
                    s.enable_timer_sounds,
                    kit,
                    move |st: &mut S| on_timer(st, PreferencesAction::ToggleTimerSounds),
                )
                .keywords("reminder audio"),
                pref_switch_row(
                    "pref-task-sounds",
                    "Background Task Completion Sounds",
                    Some("Play a sound when an agent finishes a long-running task."),
                    s.enable_task_sounds,
                    kit,
                    move |st: &mut S| on_task(st, PreferencesAction::ToggleTaskSounds),
                )
                .keywords("finishing audio"),
                pref_switch_row(
                    "pref-hide-char-badge",
                    "Hide Corner Character Badge",
                    Some("Hide the character identity badge in the top right corner."),
                    s.hide_character_badge,
                    kit,
                    move |st: &mut S| on_badge(st, PreferencesAction::ToggleHideCharacterBadge),
                )
                .keywords("identity"),
            ],
        ))
}
