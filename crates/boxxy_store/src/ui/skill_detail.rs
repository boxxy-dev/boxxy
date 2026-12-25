//! The selected skill of the **Skills** tab with its actions, triggers and instructions, and the
//! questions its actions ask.

#![forbid(unsafe_code)]

use crate::installer::format_byte_size;
use crate::schema::{LocalInstallState, SkillCatalogItem, format_changed_aspects};
use crate::ui::parts::{Question, card, question_view, tag_pill};
use crate::ui::skill_state::{SkillQuestion, SkillsState};
use crate::ui::skills::category_icon;
use crate::ui::{StoreAction, StoreDialogState};
use boxxy_core_widgets::{PillCtaButton, TactileButton, TactileTone};
use boxxy_themes::{BoxxyChrome, BoxxyTokens, boxxy_tokens, type_scale};
use rune::{El, ScrollSpec, col, el, row, text};
use rune_kit::Kit;

pub(super) fn skill_detail<S: 'static>(
    skills: &SkillsState,
    kit: &Kit,
    on_action: impl Fn(&mut S, StoreAction) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let frame = card(&tok)
        .key("store-skill-detail")
        .grow(1.0)
        .min_w(0.0)
        .h_full();
    let Some(item) = skills.selected_slug.as_deref().and_then(|s| skills.item(s)) else {
        return frame;
    };
    let content = col()
        .w_full()
        .pl(16.0)
        .pr(20.0)
        .py(14.0)
        .gap(12.0)
        .child(identity(item, &tok))
        .child(action_bar(skills, item, kit, on_action))
        .children(about(item, &tok));
    // Keyed by skill, so that each starts at the top.
    let page = col()
        .key(format!("store-skill-page-{}", item.slug))
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(content)
        .boxxy_scroll_bar(&tok);
    if skills.filtered().is_empty() {
        frame.child(page.opacity(0.5).inert())
    } else {
        frame.child(page)
    }
}

fn line_count(lines: usize) -> String {
    format!("{lines} {}", if lines == 1 { "line" } else { "lines" })
}

fn identity(item: &SkillCatalogItem, tok: &BoxxyTokens) -> El {
    let mut meta = Vec::with_capacity(4);
    if !item.authors.is_empty() {
        meta.push(format!("by {}", item.authors.join(", ")));
    }
    meta.push(format!("v{}", item.version.trim_start_matches('v')));
    if !item.license.trim().is_empty() {
        meta.push(item.license.trim().to_string());
    }
    if item.instructions_lines > 0 {
        meta.push(line_count(item.instructions_lines));
    }
    let mut title = row()
        .w_full()
        .gap(8.0)
        .items_center()
        .child(
            text(item.effective_name())
                .key("store-skill-name")
                .shrink()
                .truncate()
                .font(type_scale::TITLE_3)
                .color(tok.popover_fg),
        )
        .child(tag_pill(item.effective_category_name(), tok));
    if item.pinned {
        title = title.child(
            el().key("store-skill-pinned")
                .px(9.0)
                .py(2.0)
                .radius(9999.0)
                .fill(tok.highlight)
                .border(tok.thin_border, tok.control_border)
                .help("Injects on every agent turn while enabled")
                .child(
                    text("Pinned")
                        .font(type_scale::em(0.76, 800.0))
                        .color(tok.highlight_fg),
                ),
        );
    }
    row()
        .w_full()
        .gap(12.0)
        .items_center()
        .child(boxxy_gpa::icon_el(
            category_icon(&item.category),
            32.0,
            tok.popover_fg,
        ))
        .child(
            col().grow(1.0).min_w(0.0).gap(3.0).child(title).child(
                text(meta.join("  ·  "))
                    .shrink()
                    .wrap()
                    .font(type_scale::CAPTION)
                    .color(tok.popover_fg.alpha(0.7)),
            ),
        )
}

/// What the action bar offers for a skill.
struct Actions {
    label: String,
    /// What the main button does, unless it only states something.
    press: Option<StoreAction>,
    suggested: bool,
    /// The second button that turns the skill on or off, while the first one updates it.
    toggle: Option<&'static str>,
    installed: bool,
    hint: String,
}

impl Actions {
    fn of(skills: &SkillsState, item: &SkillCatalogItem) -> Self {
        let state = skills.install_state(&item.slug);
        let enabled = skills.is_enabled(&item.slug);
        let install = StoreAction::InstallSkill(item.slug.clone());
        if skills.busy.contains(&item.slug) {
            return Self {
                label: if state.has_update() {
                    "Updating…"
                } else {
                    "Installing…"
                }
                .to_string(),
                press: None,
                suggested: true,
                toggle: None,
                installed: false,
                hint: "Verifying SHA-256 and installing skill…".to_string(),
            };
        }
        match state {
            LocalInstallState::NotInstalled => {
                let size = format_byte_size(item.download.tar_gz_size);
                Self {
                    label: if size.is_empty() {
                        "Install".to_string()
                    } else {
                        format!("Install ({size})")
                    },
                    press: Some(install),
                    suggested: true,
                    toggle: None,
                    installed: false,
                    hint: "Hot-loads into Boxxy Claw and Preferences → Skills.".to_string(),
                }
            }
            LocalInstallState::Incompatible { required_version } => Self {
                label: format!("Requires Boxxy v{required_version}+"),
                press: None,
                suggested: false,
                toggle: None,
                installed: false,
                hint: "Update Boxxy Terminal to install this skill.".to_string(),
            },
            LocalInstallState::Installed {
                modified_locally, ..
            } => Self {
                label: if enabled {
                    "Disable Skill"
                } else {
                    "Enable Skill"
                }
                .to_string(),
                press: Some(StoreAction::ToggleSkillEnabled(item.slug.clone())),
                suggested: !enabled,
                toggle: None,
                installed: true,
                hint: match (enabled, *modified_locally) {
                    (true, true) => "Enabled · Contains local edits in SKILL.md",
                    (false, true) => "Disabled · Contains local edits in SKILL.md",
                    (true, false) => "Enabled · Ready for Claw agents when relevant.",
                    (false, false) => "Disabled · Ignored by Claw agents until enabled.",
                }
                .to_string(),
            },
            LocalInstallState::UpdateAvailable {
                installed_version,
                new_version,
                changed_aspects,
                modified_locally,
                ..
            } => {
                let summary = format_changed_aspects(changed_aspects);
                Self {
                    label: if installed_version == new_version {
                        "Update".to_string()
                    } else {
                        format!(
                            "Update (v{} → v{})",
                            installed_version.trim_start_matches('v'),
                            new_version.trim_start_matches('v')
                        )
                    },
                    press: Some(install),
                    suggested: true,
                    toggle: Some(if enabled { "Disable" } else { "Enable" }),
                    installed: true,
                    hint: if *modified_locally {
                        format!("{summary} · Local edits detected")
                    } else {
                        summary
                    },
                }
            }
        }
    }
}

fn action_bar<S: 'static>(
    skills: &SkillsState,
    item: &SkillCatalogItem,
    kit: &Kit,
    on_action: impl Fn(&mut S, StoreAction) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let actions = Actions::of(skills, item);
    let press = |action: StoreAction| {
        let on_action = on_action.clone();
        move |s: &mut S| on_action(s, action.clone())
    };
    let icon = |key: &str, icon: &str, help: &str, action: StoreAction| {
        TactileButton::header_icon(key, icon, help)
            .tone(TactileTone::Flat)
            .build(kit)
            .help(help)
            .on_press(press(action))
    };
    let mut primary = PillCtaButton::new("store-skill-primary-btn", actions.label)
        .tone(if actions.suggested {
            TactileTone::Suggested
        } else {
            TactileTone::Default
        })
        .disabled(actions.press.is_none())
        .build(kit);
    if let Some(action) = actions.press {
        primary = primary.on_press(press(action));
    }
    let mut bar = row()
        .key("store-skill-actions")
        .w_full()
        .px(10.0)
        .py(8.0)
        .gap(8.0)
        .items_center()
        .radius(8.0)
        .fill(tok.panel(tok.window_bg, tok.window_bg))
        .border(tok.thin_border, tok.panel_border)
        .child(primary);
    if let Some(label) = actions.toggle {
        bar = bar.child(
            TactileButton::new("store-skill-toggle-btn", label)
                .build(kit)
                .on_press(press(StoreAction::ToggleSkillEnabled(item.slug.clone()))),
        );
    }
    if actions.installed {
        bar = bar.child(
            TactileButton::new("store-skill-remove-btn", "Remove")
                .tone(TactileTone::Destructive)
                .build(kit)
                .on_press(press(StoreAction::RemoveSkill(item.slug.clone()))),
        );
    }
    bar = bar.child(
        text(actions.hint)
            .grow(1.0)
            .min_w(0.0)
            .shrink()
            .wrap()
            .font(type_scale::CAPTION)
            .color(tok.popover_fg.alpha(0.7)),
    );
    if actions.installed {
        bar = bar.child(icon(
            "store-skill-folder-btn",
            "boxxy-folder-open-symbolic",
            "Open installed skill folder in file manager",
            StoreAction::OpenSkillFolder(item.slug.clone()),
        ));
    }
    bar.child(icon(
        "store-skill-web-btn",
        "boxxy-external-link-symbolic",
        "Open skill page on boxxy.dev/store/skills",
        StoreAction::OpenUrl(item.web_detail_url()),
    ))
}

/// The descriptions, tags, triggers and instructions.
fn about(item: &SkillCatalogItem, tok: &BoxxyTokens) -> Vec<El> {
    let paragraph = |key: &str, words: &str| {
        text(words)
            .key(key.to_string())
            .w_full()
            .shrink()
            .wrap()
            .selectable(true)
            .color(tok.popover_fg)
    };
    let heading = |title: &str| {
        text(title)
            .shrink()
            .font(type_scale::HEADING)
            .color(tok.popover_fg)
    };
    let chips = || row().w_full().flex_wrap().gap(6.0).items_center();
    let mut parts = Vec::with_capacity(5);
    let description = item.effective_description();
    if !description.is_empty() {
        parts.push(paragraph("store-skill-description", description).font(type_scale::BODY));
    }
    let for_agents = item.skill_description.trim();
    if !for_agents.is_empty() && for_agents != description {
        parts.push(agent_description(
            paragraph("store-skill-agent-text", for_agents).font(type_scale::em(0.92, 400.0)),
            tok,
        ));
    }
    if !item.tags.is_empty() {
        parts.push(
            chips().children(
                item.tags
                    .iter()
                    .map(|tag| tag_pill(&format!("#{tag}"), tok)),
            ),
        );
    }
    if !item.triggers.is_empty() {
        parts.push(
            col()
                .key("store-skill-triggers")
                .w_full()
                .gap(6.0)
                .child(heading("Activation Triggers"))
                .child(chips().children(item.triggers.iter().map(|t| trigger_chip(t, tok)))),
        );
    }
    let title = if item.instructions_lines > 0 {
        let lines = line_count(item.instructions_lines);
        format!("SKILL.md Instructions ({lines})")
    } else {
        "SKILL.md Instructions".to_string()
    };
    let preview = match item.instructions_preview.trim() {
        "" => "No instructions preview provided.",
        preview => preview,
    };
    parts.push(
        col().w_full().gap(6.0).child(heading(&title)).child(
            el().w_full()
                .px(12.0)
                .py(10.0)
                .radius(8.0)
                .fill(tok.panel(tok.window_bg, tok.window_bg))
                .border(tok.thin_border, tok.panel_border)
                .child(
                    paragraph("store-skill-instructions", preview).font(
                        type_scale::em(0.86, 400.0)
                            .mono()
                            .lh(type_scale::BASE_PX * 0.86 * 1.45),
                    ),
                ),
        ),
    );
    parts
}

fn agent_description(words: El, tok: &BoxxyTokens) -> El {
    col()
        .key("store-skill-agent-description")
        .w_full()
        .px(13.0)
        .py(7.0)
        .gap(2.0)
        .radius(9.0)
        .clip_rounded(9.0)
        .fill(tok.panel(tok.window_bg, tok.window_bg))
        .border(tok.thin_border, tok.panel_border)
        .child(
            el().pin(Some(0.0), Some(0.0), None, Some(0.0))
                .w(4.0)
                .fill(tok.accent),
        )
        .child(
            text("Agent Toolbox Description")
                .shrink()
                .font(type_scale::CAPTION)
                .color(tok.popover_fg.alpha(0.7)),
        )
        .child(words)
}

fn trigger_chip(trigger: &str, tok: &BoxxyTokens) -> El {
    el().px(9.0)
        .py(3.0)
        .radius(7.0)
        .fill(tok.window_bg)
        .border(tok.thin_border, tok.ink_border.alpha(0.72))
        .child(
            text(trigger)
                .shrink()
                .font(type_scale::em(0.82, 600.0))
                .color(tok.card_fg),
        )
}

pub(super) fn skill_question_view<S: 'static>(
    state: &StoreDialogState,
    kit: &Kit,
    on_action: impl Fn(&mut S, StoreAction) + Clone + 'static,
) -> Option<El> {
    let skills = &state.skills;
    let question = skills.question.as_ref()?;
    let (SkillQuestion::Remove { slug } | SkillQuestion::Overwrite { slug }) = question;
    let name = skills.item(slug)?.effective_name();
    let (title, body, confirm, tone) = match question {
        SkillQuestion::Remove { .. } => (
            format!("Remove {name}?"),
            format!("Remove {name} from your local skills folder?"),
            "Remove",
            TactileTone::Destructive,
        ),
        SkillQuestion::Overwrite { .. } => (
            format!("Overwrite Local Edits to {name}?"),
            "You have local modifications in SKILL.md or manifest.toml. Updating will replace those files with the new Store version."
                .to_string(),
            "Update Skill",
            TactileTone::Suggested,
        ),
    };
    Some(question_view(
        &Question {
            title,
            body,
            confirm,
            tone,
            on_confirm: StoreAction::ConfirmSkillQuestion,
            on_cancel: StoreAction::CancelSkillQuestion,
        },
        kit,
        on_action,
    ))
}
