//! The selected character of the **Characters** tab with its Install / Update / Remove actions, and
//! the questions they ask.

#![forbid(unsafe_code)]

use crate::installer::format_byte_size;
use crate::schema::{CharacterCatalogItem, LocalInstallState, format_changed_aspects};
use crate::ui::character_state::{CharacterQuestion, CharactersState};
use crate::ui::characters::avatar;
use crate::ui::parts::{Question, card, question_view, tag_pill};
use crate::ui::{StoreAction, StoreDialogState};
use boxxy_core_widgets::{ColorDot, PillCtaButton, TactileButton, TactileTone};
use boxxy_themes::{BoxxyChrome, BoxxyTokens, boxxy_tokens, parse_rune_color, type_scale};
use rune::{El, Pixels, ScrollSpec, SurfaceFit, col, el, row, text};
use rune_kit::Kit;

/// Pictures are 768 × 432, so faces are never cropped.
const BANNER_RATIO: f32 = 16.0 / 9.0;
const BANNER_MAX_HEIGHT: f32 = 432.0;

pub(super) fn character_detail<S: 'static>(
    chars: &CharactersState,
    kit: &Kit,
    on_action: impl Fn(&mut S, StoreAction) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let frame = card(&tok)
        .key("store-character-detail")
        .grow(1.0)
        .min_w(0.0)
        .h_full();
    let Some(item) = chars.selected_slug.as_deref().and_then(|s| chars.item(s)) else {
        return frame;
    };
    let content = col()
        .w_full()
        .pl(16.0)
        .pr(20.0)
        .py(14.0)
        .gap(12.0)
        .child(banner(chars.image(&item.assets.portrait_sha256), &tok))
        .child(identity(chars, item, kit))
        .child(action_bar(chars, item, kit, on_action))
        .children(about(item, &tok));
    // Keyed by character, so that each starts at the top.
    let page = col()
        .key(format!("store-character-page-{}", item.slug))
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(content)
        .boxxy_scroll_bar(&tok);
    if chars.filtered().is_empty() {
        frame.child(page.opacity(0.5).inert())
    } else {
        frame.child(page)
    }
}

fn banner(portrait: Option<&Pixels>, tok: &BoxxyTokens) -> El {
    let stage = el()
        .key("store-character-banner")
        .aspect_fit(BANNER_RATIO)
        .max_h(BANNER_MAX_HEIGHT)
        .radius(10.0)
        .fill(tok.window_bg)
        .border(tok.border_width, tok.ink_border)
        .border_layout()
        .box_shadow(tok.shadow_control);
    match portrait {
        // Inside the border, which pixels would cover.
        Some(pixels) => stage.child(
            el().w_full()
                .h_full()
                .radius(10.0 - tok.border_width)
                .pixels_fit(pixels, SurfaceFit::Fill),
        ),
        None => stage,
    }
}

fn identity(chars: &CharactersState, item: &CharacterCatalogItem, kit: &Kit) -> El {
    let tok = boxxy_tokens(kit);
    let mut meta = Vec::with_capacity(4);
    if let Some(universe) = item.universe.as_deref().map(str::trim)
        && !universe.is_empty()
    {
        meta.push(universe.to_string());
    }
    if !item.authors.is_empty() {
        meta.push(format!("by {}", item.authors.join(", ")));
    }
    meta.push(format!("v{}", item.version.trim_start_matches('v')));
    if !item.license.trim().is_empty() {
        meta.push(item.license.trim().to_string());
    }
    row()
        .w_full()
        .gap(12.0)
        .items_center()
        .child(avatar(chars, item, 48.0, &tok))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(item.display_name.as_str())
                        .key("store-character-name")
                        .shrink()
                        .truncate()
                        .font(type_scale::TITLE_3)
                        .color(tok.popover_fg),
                )
                .child(
                    text(item.duties.as_str())
                        .shrink()
                        .truncate()
                        .font(type_scale::CAPTION)
                        .color(tok.popover_fg),
                )
                .child(
                    text(meta.join("  ·  "))
                        .shrink()
                        .wrap()
                        .font(type_scale::CAPTION)
                        .color(tok.popover_fg.alpha(0.85)),
                ),
        )
        .child(
            ColorDot::new(
                "store-character-color",
                parse_rune_color(&item.accent_color, tok.accent),
            )
            .size(18.0)
            .build(kit)
            .help(format!("Default accent color: {}", item.accent_color)),
        )
}

/// What the action bar offers for a character.
struct Actions {
    label: String,
    enabled: bool,
    suggested: bool,
    removable: bool,
    hint: String,
}

impl Actions {
    fn of(item: &CharacterCatalogItem, state: &LocalInstallState, busy: bool) -> Self {
        if busy {
            return Self {
                label: if state.is_installed() {
                    "Updating…"
                } else {
                    "Installing…"
                }
                .to_string(),
                enabled: false,
                suggested: true,
                removable: false,
                hint: "Verifying SHA-256 and unpacking package…".to_string(),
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
                    enabled: true,
                    suggested: true,
                    removable: false,
                    hint: "Available immediately in Character Picker after install.".to_string(),
                }
            }
            LocalInstallState::Incompatible { required_version } => Self {
                label: format!("Requires Boxxy v{required_version}+"),
                enabled: false,
                suggested: false,
                removable: false,
                hint: "Update Boxxy Terminal to install this character.".to_string(),
            },
            LocalInstallState::Installed {
                modified_locally, ..
            } => Self {
                label: "Installed".to_string(),
                enabled: false,
                suggested: false,
                removable: true,
                hint: if *modified_locally {
                    "Up to date · Contains local edits in CHARACTER.toml"
                } else {
                    "Installed and up to date."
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
                    enabled: true,
                    suggested: true,
                    removable: true,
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
    chars: &CharactersState,
    item: &CharacterCatalogItem,
    kit: &Kit,
    on_action: impl Fn(&mut S, StoreAction) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let busy = chars.busy.contains(&item.slug);
    let actions = Actions::of(item, chars.install_state(&item.slug), busy);
    let press = |action: StoreAction| {
        let on_action = on_action.clone();
        move |s: &mut S| on_action(s, action.clone())
    };

    let mut primary = PillCtaButton::new("store-char-install-btn", actions.label)
        .tone(if actions.suggested {
            TactileTone::Suggested
        } else {
            TactileTone::Default
        })
        .disabled(!actions.enabled)
        .build(kit);
    if actions.enabled {
        primary = primary.on_press(press(StoreAction::InstallCharacter(item.slug.clone())));
    }
    let mut bar = row()
        .key("store-character-actions")
        .w_full()
        .px(10.0)
        .py(8.0)
        .gap(8.0)
        .items_center()
        .radius(8.0)
        .fill(tok.panel(tok.window_bg, tok.window_bg))
        .border(tok.thin_border, tok.panel_border)
        .child(primary);
    if actions.removable {
        bar = bar.child(
            TactileButton::new("store-char-remove-btn", "Remove")
                .tone(TactileTone::Destructive)
                .build(kit)
                .on_press(press(StoreAction::RemoveCharacter(item.slug.clone()))),
        );
    }
    bar.child(
        text(actions.hint)
            .grow(1.0)
            .min_w(0.0)
            .shrink()
            .wrap()
            .font(type_scale::CAPTION)
            .color(tok.popover_fg.alpha(0.85)),
    )
    .child(
        TactileButton::header_icon(
            "store-char-web-btn",
            "boxxy-external-link-symbolic",
            "Open character page on boxxy.dev/store",
        )
        .tone(TactileTone::Flat)
        .build(kit)
        .help("Open character page on boxxy.dev/store")
        .on_press(press(StoreAction::OpenUrl(item.web_detail_url()))),
    )
}

/// The description, tags, greetings and personality.
fn about(item: &CharacterCatalogItem, tok: &BoxxyTokens) -> Vec<El> {
    let heading = |title: &str| {
        text(title)
            .shrink()
            .font(type_scale::HEADING)
            .color(tok.popover_fg)
    };
    let mut parts = Vec::with_capacity(4);
    if !item.description.trim().is_empty() {
        parts.push(
            text(item.description.as_str())
                .key("store-character-description")
                .w_full()
                .shrink()
                .wrap()
                .selectable(true)
                .font(type_scale::BODY)
                .color(tok.popover_fg),
        );
    }
    if !item.tags.is_empty() {
        parts.push(
            row().w_full().flex_wrap().gap(6.0).items_center().children(
                item.tags
                    .iter()
                    .map(|tag| tag_pill(&format!("#{tag}"), tok)),
            ),
        );
    }
    let greetings = item.greetings.iter().map(|g| g.trim());
    let quotes: Vec<El> = greetings
        .filter(|greeting| !greeting.is_empty())
        .enumerate()
        .map(|(index, greeting)| {
            el().w_full()
                .px(13.0)
                .py(7.0)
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
                    text(format!("“{greeting}”"))
                        .key(format!("store-character-greeting-{index}"))
                        .w_full()
                        .shrink()
                        .wrap()
                        .selectable(true)
                        .font(type_scale::em(0.92, 400.0))
                        .color(tok.popover_fg),
                )
        })
        .collect();
    if !quotes.is_empty() {
        parts.push(
            col()
                .w_full()
                .gap(6.0)
                .child(heading("Sample Greetings"))
                .children(quotes),
        );
    }
    parts.push(
        col()
            .w_full()
            .gap(6.0)
            .child(heading("Personality Prompt"))
            .child(
                el().w_full()
                    .px(12.0)
                    .py(10.0)
                    .radius(8.0)
                    .fill(tok.panel(tok.window_bg, tok.window_bg))
                    .border(tok.thin_border, tok.panel_border)
                    .child(
                        text(item.personality.as_str())
                            .key("store-character-personality")
                            .w_full()
                            .shrink()
                            .wrap()
                            .selectable(true)
                            .font(
                                type_scale::em(0.86, 400.0)
                                    .mono()
                                    .lh(type_scale::BASE_PX * 0.86 * 1.45),
                            )
                            .color(tok.popover_fg),
                    ),
            ),
    );
    parts
}

pub(super) fn character_question_view<S: 'static>(
    state: &StoreDialogState,
    kit: &Kit,
    on_action: impl Fn(&mut S, StoreAction) + Clone + 'static,
) -> Option<El> {
    let chars = &state.characters;
    let question = chars.question.as_ref()?;
    let (CharacterQuestion::Remove { slug, .. } | CharacterQuestion::Overwrite { slug }) = question;
    let name = &chars.item(slug)?.display_name;
    let (title, body, confirm, tone) = match question {
        CharacterQuestion::Remove { in_use: true, .. } => (
            format!("Remove {name}?"),
            format!(
                "{name} is currently active in an open session. Removing this character will delete the package from your characters folder and reassign active or past sessions to another available character."
            ),
            "Remove",
            TactileTone::Destructive,
        ),
        CharacterQuestion::Remove { in_use: false, .. } => (
            format!("Remove {name}?"),
            format!(
                "Remove {name} from your local characters folder? Any past conversations with this character will be reassigned to your first available character."
            ),
            "Remove",
            TactileTone::Destructive,
        ),
        CharacterQuestion::Overwrite { .. } => (
            format!("Overwrite Local Edits to {name}?"),
            "You have local modifications in CHARACTER.toml. Updating will replace CHARACTER.toml with the new Store version while preserving your custom color and custom avatar overrides."
                .to_string(),
            "Update Character",
            TactileTone::Suggested,
        ),
    };
    Some(question_view(
        &Question {
            title,
            body,
            confirm,
            tone,
            on_confirm: StoreAction::ConfirmCharacterQuestion,
            on_cancel: StoreAction::CancelCharacterQuestion,
        },
        kit,
        on_action,
    ))
}
