//! Top-level [`store_dialog_view`] composing the single-instance **Boxxy Store** modal shell:
//! centered tabs (`Characters`, `Themes`, `Skills`, `Asset Updates` with live badge count) beside
//! the refresh button, the active tab, and the footer with its links and `Done`.

#![forbid(unsafe_code)]

use crate::schema::{
    CANONICAL_CHARACTERS_WEB_URL, CANONICAL_SKILLS_WEB_URL, CANONICAL_THEMES_WEB_URL,
};
use crate::ui::character_detail::character_question_view;
use crate::ui::character_state::CatalogLoad;
use crate::ui::characters::characters_tab_view;
use crate::ui::skill_detail::skill_question_view;
use crate::ui::skills::skills_tab_view;
use crate::ui::theme_detail::theme_question_view;
use crate::ui::themes::themes_tab_view;
use crate::ui::updates::{batch_button, footer_hint, update_question_view, updates_tab_view};
use crate::ui::{StoreAction, StoreDialogState, StoreTab};
use boxxy_core_widgets::{EditField, PillCtaButton, TactileButton, TactileTone, kit_root};
use boxxy_themes::{BoxxyTokens, boxxy_tokens, type_scale};
use rune::{Anim, El, col, el, row, text};
use rune_kit::Kit;

/// Renders the dialog with a search field that only shows its text.
#[must_use]
pub fn store_dialog_view<S: 'static>(
    state: &StoreDialogState,
    kit: &Kit,
    on_action: impl Fn(&mut S, StoreAction) + Clone + 'static,
) -> El {
    store_dialog_view_with_search(state, None, kit, on_action)
}

/// Renders the native Rune **Boxxy Store** & **Asset Updates** dialog. `search` is the
/// search field, whose text the host keeps in step with [`StoreDialogState::search_text`].
#[must_use]
pub fn store_dialog_view_with_search<S: 'static>(
    state: &StoreDialogState,
    search: Option<&EditField<'_, S>>,
    kit: &Kit,
    on_action: impl Fn(&mut S, StoreAction) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let body = col()
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .px(18.0)
        .pt(4.0)
        .pb(6.0)
        .gap(10.0);

    let mut layer: Vec<El> = Vec::new();
    let tab = match state.active_tab {
        StoreTab::Characters => {
            characters_tab_view(state, search, kit, &mut layer, on_action.clone())
        }
        StoreTab::Themes => themes_tab_view(state, search, kit, &mut layer, on_action.clone()),
        StoreTab::Skills => skills_tab_view(state, search, kit, &mut layer, on_action.clone()),
        StoreTab::Updates => updates_tab_view(state, kit, on_action.clone()),
    };

    let inner_r = (12.0 - tok.border_width).max(0.0);
    let dialog = col()
        .key("boxxy-store-dialog")
        .role("dialog")
        .label("Boxxy Store")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(tok.popover_bg)
        .border(tok.border_width, tok.ink_border)
        .border_layout()
        .radius(12.0)
        .box_shadow(tok.shadow_popover)
        .child(
            col()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .clip_rounded(inner_r)
                .child(header(state, kit, on_action.clone()))
                .child(body.child(tab))
                .child(footer(state, kit, on_action))
                .children(state.toast.as_ref().map(|t| t.view("store-toast", &tok))),
        );

    kit_root(dialog, layer)
}

const fn tab_icon(tab: StoreTab) -> &'static str {
    match tab {
        StoreTab::Characters => "boxxy-boxxyclaw-symbolic",
        StoreTab::Themes => "boxxy-appearance-symbolic",
        StoreTab::Skills => "boxxy-brain-symbolic",
        StoreTab::Updates => "boxxy-up-arrow-in-a-star-symbolic",
    }
}

fn header<S: 'static>(
    state: &StoreDialogState,
    kit: &Kit,
    on_action: impl Fn(&mut S, StoreAction) + Clone + 'static,
) -> El {
    let updates_count = state.updates.pending();
    let mut tabs = row().gap(8.0).items_center();
    for tab in StoreTab::ALL {
        let active = state.active_tab == tab;
        let has_updates = tab == StoreTab::Updates && updates_count > 0;
        let label = if has_updates {
            format!("{} ({updates_count})", tab.title())
        } else {
            tab.title().to_string()
        };
        let on_action = on_action.clone();
        tabs = tabs.child(
            TactileButton::new(format!("store-tab-btn-{}", tab.key_suffix()), label)
                .icon(tab_icon(tab))
                .tone(if has_updates && !active {
                    TactileTone::Highlight
                } else {
                    TactileTone::Default
                })
                .selected(active)
                .build(kit)
                .on_press(move |s: &mut S| on_action(s, StoreAction::SelectTab(tab))),
        );
    }

    let (busy, help) = match state.active_tab {
        StoreTab::Characters => (
            state.characters.load == CatalogLoad::Loading,
            "Refresh characters catalog from Boxxy Store",
        ),
        StoreTab::Themes => (
            state.themes.load == CatalogLoad::Loading,
            "Refresh themes catalog from Boxxy Store",
        ),
        StoreTab::Skills => (
            state.skills.load == CatalogLoad::Loading,
            "Refresh skills catalog from Boxxy Store",
        ),
        StoreTab::Updates => (state.updates.checking, "Check again for asset updates"),
    };
    let mut refresh =
        TactileButton::header_icon("store-refresh-btn", "boxxy-view-refresh-symbolic", help)
            .tone(TactileTone::Flat)
            .disabled(busy)
            .build(kit)
            .help(help);
    if !busy {
        refresh = refresh.on_press(move |s: &mut S| on_action(s, StoreAction::RefreshActiveTab));
    }

    row()
        .key("store-dialog-header")
        .w_full()
        .px(12.0)
        .pt(10.0)
        .pb(8.0)
        .items_center()
        // As wide as the refresh button, which keeps the tabs centered.
        .child(el().w(40.0).shrink())
        .child(row().grow(1.0).min_w(0.0).justify_center().child(tabs))
        .child(refresh)
}

fn footer<S: 'static>(
    state: &StoreDialogState,
    kit: &Kit,
    on_action: impl Fn(&mut S, StoreAction) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let tab = state.active_tab;
    let press = |action: StoreAction| {
        let on_action = on_action.clone();
        move |s: &mut S| on_action(s, action.clone())
    };
    let links = match tab {
        StoreTab::Characters => Some((
            "Browse boxxy.dev/store ↗",
            CANONICAL_CHARACTERS_WEB_URL,
            "Open Characters Folder",
        )),
        StoreTab::Themes => Some((
            "Browse boxxy.dev/store/themes ↗",
            CANONICAL_THEMES_WEB_URL,
            "Open Themes Folder",
        )),
        StoreTab::Skills => Some((
            "Browse boxxy.dev/store/skills ↗",
            CANONICAL_SKILLS_WEB_URL,
            "Open Skills Folder",
        )),
        StoreTab::Updates => None,
    };
    let mut left = row().grow(1.0).min_w(0.0).gap(6.0).items_center();
    if let Some((web, url, folder)) = links {
        left = left
            .child(
                link("store-web-link", web, &tok)
                    .help("Open the Boxxy Store website in your browser")
                    .on_press(press(StoreAction::OpenUrl(url.to_string()))),
            )
            .child(
                text("•")
                    .font(type_scale::CAPTION)
                    .color(tok.popover_fg.alpha(0.7)),
            )
            .child(
                link("store-folder-link", folder, &tok)
                    .help("Open this folder in your file manager")
                    .on_press(press(StoreAction::OpenFolder(tab))),
            );
    }
    let counts = state.updates.counts();
    let batch = (tab == StoreTab::Updates)
        .then(|| batch_button(counts))
        .flatten();
    if tab == StoreTab::Updates {
        left = left.child(
            text(footer_hint(counts))
                .key("store-updates-hint")
                .shrink()
                .truncate()
                .font(type_scale::CAPTION)
                .color(tok.popover_fg.alpha(0.7)),
        );
    }

    let mut bar = row()
        .key("store-dialog-footer")
        .w_full()
        .px(18.0)
        .pt(6.0)
        .pb(14.0)
        .gap(10.0)
        .items_center()
        .child(left);
    let (updatable, key, update_all) = match tab {
        StoreTab::Characters => (
            state.characters.auto_updatable().len(),
            "store-char-update-all",
            StoreAction::UpdateAllCharacters,
        ),
        StoreTab::Themes => (
            state.themes.auto_updatable().len(),
            "store-theme-update-all",
            StoreAction::UpdateAllThemes,
        ),
        StoreTab::Skills => (
            state.skills.auto_updatable().len(),
            "store-skill-update-all",
            StoreAction::UpdateAllSkills,
        ),
        StoreTab::Updates => (0, "", StoreAction::Close),
    };
    if updatable >= 2 {
        bar = bar.child(
            TactileButton::new(key, format!("Update All ({updatable})"))
                .build(kit)
                .on_press(press(update_all)),
        );
    }
    // Only one of the two buttons stands out.
    bar = bar.child(
        PillCtaButton::new("store-done-btn", "Done")
            .tone(if batch.is_some() {
                TactileTone::Default
            } else {
                TactileTone::Suggested
            })
            .build(kit)
            .on_press(press(StoreAction::Close)),
    );
    if let Some((label, enabled)) = batch {
        let mut button = PillCtaButton::new("store-updates-apply-btn", label)
            .disabled(!enabled)
            .build(kit);
        if enabled {
            button = button.on_press(press(StoreAction::ApplyCheckedUpdates));
        }
        bar = bar.child(button);
    }
    bar
}

/// The question a tab asks before a package is removed or local edits are replaced. It covers the
/// window, so the host mounts it above the dialog.
#[must_use]
pub fn store_question_view<S: 'static>(
    state: &StoreDialogState,
    kit: &Kit,
    on_action: impl Fn(&mut S, StoreAction) + Clone + 'static,
) -> Option<El> {
    character_question_view(state, kit, on_action.clone())
        .or_else(|| theme_question_view(state, kit, on_action.clone()))
        .or_else(|| skill_question_view(state, kit, on_action.clone()))
        .or_else(|| update_question_view(state, kit, on_action))
}

fn link(key: &str, label: &str, tok: &BoxxyTokens) -> El {
    el().key(key.to_string())
        .role("link")
        .label(label)
        .focusable(true)
        .press_on_return()
        .shrink()
        .px(6.0)
        .py(2.0)
        .radius(6.0)
        .hover_motion(Anim::INSTANT, Anim::INSTANT)
        .hover_fill(tok.accent.alpha(0.16))
        .child(
            text(label)
                .shrink()
                .truncate()
                .font(type_scale::CAPTION)
                .color(tok.accent),
        )
}
