//! The selected theme of the **Themes** tab with its preview, actions, terminal palette and color
//! tokens, and the questions its actions ask.

#![forbid(unsafe_code)]

use crate::installer::format_byte_size;
use crate::schema::{LocalInstallState, ThemeCatalogItem, format_changed_aspects};
use crate::ui::parts::{Question, card, question_view, tag_pill};
use crate::ui::theme_preview::{ThemeMiniPreview, theme_token_swatch_grid};
use crate::ui::theme_state::{ThemeQuestion, ThemesState};
use crate::ui::themes::dots;
use crate::ui::{StoreAction, StoreDialogState};
use boxxy_core_widgets::{PillCtaButton, TactileButton, TactileTone};
use boxxy_themes::{BoxxyChrome, BoxxyTokens, boxxy_tokens, type_scale};
use rune::{El, ScrollSpec, col, el, row, text};
use rune_kit::Kit;

const PREVIEW_HEIGHT: f32 = 196.0;

pub(super) fn theme_detail<S: 'static>(
    themes: &ThemesState,
    kit: &Kit,
    on_action: impl Fn(&mut S, StoreAction) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let frame = card(&tok)
        .key("store-theme-detail")
        .grow(1.0)
        .min_w(0.0)
        .h_full();
    let Some(item) = themes.selected_slug.as_deref().and_then(|s| themes.item(s)) else {
        return frame;
    };
    let colors = item.sanitized_colors();
    let mut content = col()
        .w_full()
        .pl(16.0)
        .pr(20.0)
        .py(14.0)
        .gap(12.0)
        .child(
            ThemeMiniPreview::new(format!("store-theme-hero-{}", item.slug), &colors)
                .style(item.theme_style())
                .height(PREVIEW_HEIGHT)
                .build(),
        )
        .child(identity(item, kit))
        .child(action_bar(themes, item, kit, on_action.clone()));
    if !item.description.trim().is_empty() {
        content = content.child(
            text(item.description.as_str())
                .key("store-theme-description")
                .w_full()
                .shrink()
                .wrap()
                .selectable(true)
                .font(type_scale::BODY)
                .color(tok.popover_fg),
        );
    }
    content = content
        .children(partner(themes, item, kit, on_action.clone()))
        .children(pairing(themes, item, kit, on_action.clone()));
    if !item.tags.is_empty() {
        content = content.child(
            row()
                .key(format!("store-theme-tags-{}", item.slug))
                .w_full()
                .flex_wrap()
                .gap(6.0)
                .items_center()
                .children(
                    item.tags
                        .iter()
                        .map(|tag| tag_pill(&format!("#{tag}"), &tok)),
                ),
        );
    }
    content = content.child(
        col()
            .w_full()
            .gap(6.0)
            .child(
                text("Color Tokens (click to copy hex)")
                    .shrink()
                    .font(type_scale::HEADING)
                    .color(tok.popover_fg),
            )
            .child(theme_token_swatch_grid(
                &item.slug,
                &colors,
                kit,
                move |s: &mut S, role, hex| {
                    on_action(s, StoreAction::ThemeHexCopied { role, hex });
                },
            )),
    );
    // Keyed by theme, so that each starts at the top.
    let page = col()
        .key(format!("store-theme-page-{}", item.slug))
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(content)
        .boxxy_scroll_bar(&tok);
    if themes.filtered().is_empty() {
        frame.child(page.opacity(0.5).inert())
    } else {
        frame.child(page)
    }
}

fn identity(item: &ThemeCatalogItem, kit: &Kit) -> El {
    let tok = boxxy_tokens(kit);
    let mut meta = Vec::with_capacity(3);
    if !item.authors.is_empty() {
        meta.push(format!("by {}", item.authors.join(", ")));
    }
    meta.push(format!("v{}", item.version.trim_start_matches('v')));
    if !item.license.trim().is_empty() {
        meta.push(item.license.trim().to_string());
    }
    row()
        .w_full()
        .gap(10.0)
        .items_center()
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(3.0)
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .items_center()
                        .child(
                            text(item.effective_name())
                                .key("store-theme-name")
                                .shrink()
                                .truncate()
                                .font(type_scale::TITLE_3)
                                .color(tok.popover_fg),
                        )
                        .child(tag_pill(
                            if item.is_dark() { "Dark" } else { "Light" },
                            &tok,
                        )),
                )
                .child(
                    text(meta.join("  ·  "))
                        .shrink()
                        .wrap()
                        .font(type_scale::CAPTION)
                        .color(tok.popover_fg.alpha(0.7)),
                ),
        )
        .child(
            row()
                .gap(4.0)
                .a11y_hidden()
                .children(dots("detail-dot", item, 16.0, kit, &tok)),
        )
}

/// What the action bar offers for a theme.
struct Actions {
    label: String,
    /// What the main button does, unless it only states something.
    press: Option<StoreAction>,
    suggested: bool,
    install_only: bool,
    removable: bool,
    hint: String,
}

impl Actions {
    fn of(themes: &ThemesState, item: &ThemeCatalogItem) -> Self {
        let state = themes.install_state(&item.slug);
        let install = |apply_after| StoreAction::InstallTheme {
            slug: item.slug.clone(),
            apply_after,
        };
        if themes.busy.contains(&item.slug) {
            return Self {
                label: if state.has_update() {
                    "Updating…"
                } else {
                    "Installing…"
                }
                .to_string(),
                press: None,
                suggested: true,
                install_only: false,
                removable: false,
                hint: "Verifying SHA-256 and installing theme…".to_string(),
            };
        }
        match state {
            LocalInstallState::NotInstalled => {
                let size = format_byte_size(item.download.tar_gz_size);
                Self {
                    label: if size.is_empty() {
                        "Install and Apply".to_string()
                    } else {
                        format!("Install and Apply ({size})")
                    },
                    press: Some(install(true)),
                    suggested: true,
                    install_only: true,
                    removable: false,
                    hint: "Applies immediately across all open Boxxy windows.".to_string(),
                }
            }
            LocalInstallState::Incompatible { required_version } => Self {
                label: format!("Requires Boxxy v{required_version}+"),
                press: None,
                suggested: false,
                install_only: false,
                removable: false,
                hint: "Update Boxxy Terminal to install this theme.".to_string(),
            },
            LocalInstallState::Installed {
                modified_locally, ..
            } => {
                let active = themes.is_active(&item.slug);
                Self {
                    label: if active {
                        "Active Theme"
                    } else {
                        "Apply Theme"
                    }
                    .to_string(),
                    press: (!active).then(|| StoreAction::ApplyTheme(item.slug.clone())),
                    suggested: !active,
                    install_only: false,
                    removable: true,
                    hint: if *modified_locally {
                        "Up to date · Contains local edits in THEME.toml"
                    } else if active {
                        "Currently active Boxxy app theme."
                    } else {
                        "Installed and ready to apply."
                    }
                    .to_string(),
                }
            }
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
                    press: Some(install(false)),
                    suggested: true,
                    install_only: false,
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
    themes: &ThemesState,
    item: &ThemeCatalogItem,
    kit: &Kit,
    on_action: impl Fn(&mut S, StoreAction) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let actions = Actions::of(themes, item);
    let press = |action: StoreAction| {
        let on_action = on_action.clone();
        move |s: &mut S| on_action(s, action.clone())
    };
    let mut primary = PillCtaButton::new("store-theme-primary-btn", actions.label)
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
        .key("store-theme-actions")
        .w_full()
        .px(10.0)
        .py(8.0)
        .gap(8.0)
        .items_center()
        .radius(8.0)
        .fill(tok.panel(tok.window_bg, tok.window_bg))
        .border(tok.thin_border, tok.panel_border)
        .child(primary);
    if actions.install_only {
        bar = bar.child(
            TactileButton::new("store-theme-install-btn", "Install Only")
                .build(kit)
                .on_press(press(StoreAction::InstallTheme {
                    slug: item.slug.clone(),
                    apply_after: false,
                })),
        );
    }
    if actions.removable {
        bar = bar.child(
            TactileButton::new("store-theme-remove-btn", "Remove")
                .tone(TactileTone::Destructive)
                .build(kit)
                .on_press(press(StoreAction::RemoveTheme(item.slug.clone()))),
        );
    }
    let web = "Open theme page on boxxy.dev/store/themes";
    bar.child(
        text(actions.hint)
            .grow(1.0)
            .min_w(0.0)
            .shrink()
            .wrap()
            .font(type_scale::CAPTION)
            .color(tok.popover_fg.alpha(0.7)),
    )
    .child(
        TactileButton::header_icon("store-theme-web-btn", "boxxy-external-link-symbolic", web)
            .tone(TactileTone::Flat)
            .build(kit)
            .help(web)
            .on_press(press(StoreAction::OpenUrl(item.web_detail_url()))),
    )
}

/// The terminal palette that goes with the theme.
fn pairing<S: 'static>(
    themes: &ThemesState,
    item: &ThemeCatalogItem,
    kit: &Kit,
    on_action: impl Fn(&mut S, StoreAction) + 'static,
) -> Option<El> {
    let tok = boxxy_tokens(kit);
    let wanted = item.recommended_palette.as_deref()?.trim();
    if wanted.is_empty() {
        return None;
    }
    let palette = boxxy_themes::load_palette(wanted);
    let name = palette.as_ref().map_or(wanted, |p| p.name);
    let active = themes.active_palette.trim().eq_ignore_ascii_case(name);
    let label = match (palette.is_some(), active) {
        (false, _) => "Palette Not Found",
        (true, true) => "Palette Active",
        (true, false) => "Apply Terminal Palette",
    };
    let enabled = palette.is_some() && !active;
    let mut button = TactileButton::new("store-theme-apply-palette-btn", label)
        .disabled(!enabled)
        .build(kit);
    if enabled {
        let name = name.to_string();
        button = button.on_press(move |s: &mut S| {
            on_action(s, StoreAction::ApplyRecommendedPalette(name.clone()));
        });
    }
    Some(companion_bar(
        "store-theme-palette-pairing",
        format!("Recommended Terminal Palette: {name}"),
        button,
        &tok,
    ))
}

/// The same theme in the other mode, which Follow System can switch to.
fn partner<S: 'static>(
    themes: &ThemesState,
    item: &ThemeCatalogItem,
    kit: &Kit,
    on_action: impl Fn(&mut S, StoreAction) + 'static,
) -> Option<El> {
    let partner = themes.partner(item)?;
    let installed = |slug: &str| themes.install_state(slug).is_installed();
    let mode = if partner.is_dark() { "Dark" } else { "Light" };
    let (label, action) = if themes.is_active(&item.slug) && themes.is_active(&partner.slug) {
        ("Following System", None)
    } else if installed(&item.slug) && installed(&partner.slug) {
        (
            "Follow System",
            Some(StoreAction::FollowSystem(item.slug.clone())),
        )
    } else {
        (
            "Show Theme",
            Some(StoreAction::ShowTheme(partner.slug.clone())),
        )
    };
    let mut button = TactileButton::new("store-theme-partner-btn", label)
        .disabled(action.is_none())
        .build(kit);
    if let Some(action) = action {
        button = button.on_press(move |s: &mut S| on_action(s, action.clone()));
    }
    Some(companion_bar(
        "store-theme-partner",
        format!("{mode} Version: {}", partner.effective_name()),
        button,
        &boxxy_tokens(kit),
    ))
}

/// Something that goes with the theme, and what to do with it.
fn companion_bar(key: &'static str, label: String, button: El, tok: &BoxxyTokens) -> El {
    row()
        .key(key)
        .w_full()
        .pl(14.0)
        .pr(11.0)
        .py(8.0)
        .gap(10.0)
        .items_center()
        .radius(8.0)
        .clip_rounded(8.0)
        .fill(tok.panel(tok.window_bg, tok.window_bg))
        .border(tok.thin_border, tok.panel_border)
        .child(
            el().pin(Some(0.0), Some(0.0), None, Some(0.0))
                .w(3.0)
                .fill(tok.secondary),
        )
        .child(
            text(label)
                .grow(1.0)
                .min_w(0.0)
                .shrink()
                .wrap()
                .font(type_scale::BODY)
                .color(tok.popover_fg),
        )
        .child(button)
}

pub(super) fn theme_question_view<S: 'static>(
    state: &StoreDialogState,
    kit: &Kit,
    on_action: impl Fn(&mut S, StoreAction) + Clone + 'static,
) -> Option<El> {
    let themes = &state.themes;
    let question = themes.question.as_ref()?;
    let (ThemeQuestion::Remove { slug } | ThemeQuestion::Overwrite { slug }) = question;
    let item = themes.item(slug)?;
    let name = item.effective_name();
    let (title, body, confirm, tone) = match question {
        ThemeQuestion::Remove { .. } => (
            format!("Remove {name}?"),
            if themes.is_active(slug) {
                let fallback = if item.is_dark() {
                    "Boxxy Dark"
                } else {
                    "Boxxy Light"
                };
                format!(
                    "{name} is currently your active Boxxy theme. Removing it will delete the theme package from your themes folder and switch back to {fallback}."
                )
            } else {
                format!("Remove {name} from your local themes folder?")
            },
            "Remove",
            TactileTone::Destructive,
        ),
        ThemeQuestion::Overwrite { .. } => (
            format!("Overwrite Local Edits to {name}?"),
            "You have local modifications in THEME.toml. Updating will replace THEME.toml with the new Store version while preserving any overrides in custom.toml."
                .to_string(),
            "Update Theme",
            TactileTone::Suggested,
        ),
    };
    Some(question_view(
        &Question {
            title,
            body,
            confirm,
            tone,
            on_confirm: StoreAction::ConfirmThemeQuestion,
            on_cancel: StoreAction::CancelThemeQuestion,
        },
        kit,
        on_action,
    ))
}
