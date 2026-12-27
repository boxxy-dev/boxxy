//! **Asset Updates** tab for [`BoxxyStoreDialog`](crate::ui::BoxxyStoreDialog): updates of Store
//! packages and desktop integrations in groups, with the progress of each.

#![forbid(unsafe_code)]

use crate::installer::format_byte_size;
use crate::ui::parts::{Question, card, question_view};
use crate::ui::themes::dots;
use crate::ui::update_state::{UpdateCounts, UpdatePicture, UpdateRow, UpdateStage, UpdatesState};
use crate::ui::{StoreAction, StoreDialogState};
use boxxy_asset_updater::AssetCategory;
use boxxy_core_widgets::{TactileButton, TactileTone, boxxy_spinner};
use boxxy_themes::{BoxxyChrome, BoxxyTokens, boxxy_tokens, type_scale};
use rune::{Anim, Color, El, ScrollSpec, SurfaceFit, col, el, row, text};
use rune_kit::Kit;

#[must_use]
pub fn updates_tab_view<S: 'static>(
    state: &StoreDialogState,
    kit: &Kit,
    on_action: impl Fn(&mut S, StoreAction) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let updates = &state.updates;
    let counts = updates.counts();
    let mut tab = col()
        .key("store-tab-updates")
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .gap(10.0)
        .child(
            text(status_line(updates, counts))
                .key("store-updates-status")
                .role("status")
                .shrink()
                .wrap()
                .font(type_scale::CAPTION)
                .color(tok.popover_fg.alpha(0.7)),
        );
    if let Some(reason) = &updates.relogin {
        tab = tab.child(relogin_banner(reason, &tok));
    }
    if updates.checking && counts.applying == 0 {
        return tab.child(checking_card(&tok));
    }
    if updates.rows.is_empty() {
        return tab.child(up_to_date_card(&tok));
    }
    let groups = AssetCategory::ALL.iter().filter_map(|&category| {
        let mut rows = updates
            .rows
            .iter()
            .filter(|row| row.update.category == category)
            .peekable();
        rows.peek()?;
        let rows = rows.map(|row| update_row(updates, row, kit, on_action.clone()));
        Some(group(category, rows, &tok))
    });
    tab.child(
        col()
            .key("store-updates-scroll")
            .grow(1.0)
            .min_h(0.0)
            .w_full()
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(
                // Room for the shadows of the groups.
                col()
                    .w_full()
                    .pt(2.0)
                    .pb(8.0)
                    .pr(6.0)
                    .gap(16.0)
                    .children(groups),
            )
            .boxxy_scroll_bar(&tok),
    )
}

fn status_line(updates: &UpdatesState, counts: UpdateCounts) -> String {
    let UpdateCounts { open, applying, .. } = counts;
    if applying > 0 {
        let assets = if applying == 1 { "asset" } else { "assets" };
        format!("Updating {applying} {assets}…")
    } else if updates.checking {
        "Checking installed Store packages and desktop integrations…".to_string()
    } else if updates.rows.is_empty() {
        "All installed Store packages and desktop integrations are up to date.".to_string()
    } else {
        match open {
            0 => "All updates installed successfully.".to_string(),
            1 => "1 asset update available.".to_string(),
            _ => format!("{open} asset updates available."),
        }
    }
}

/// What the footer says next to its buttons.
pub(super) fn footer_hint(counts: UpdateCounts) -> String {
    let UpdateCounts {
        open,
        applied,
        checked,
        ..
    } = counts;
    match (applied, open) {
        (1.., 1..) => format!("{applied} updated · {open} remaining"),
        (1.., 0) => format!("{applied} updated"),
        _ if checked < open => format!("{checked} of {open} selected"),
        _ => String::new(),
    }
}

/// The label of the footer's batch button and whether it can be pressed. `None` hides it.
pub(super) fn batch_button(counts: UpdateCounts) -> Option<(String, bool)> {
    let UpdateCounts {
        open,
        applying,
        checked,
        ..
    } = counts;
    match (applying, open, checked) {
        (0, 0, _) => None,
        (1.., _, _) => Some(("Updating…".to_string(), false)),
        (_, _, 0) => Some(("Update Selected".to_string(), false)),
        (_, _, 2..) if checked == open => Some((format!("Update All ({checked})"), true)),
        _ => Some((format!("Update Selected ({checked})"), true)),
    }
}

fn relogin_banner(reason: &str, tok: &BoxxyTokens) -> El {
    row()
        .key("store-updates-relogin")
        .w_full()
        .px(10.0)
        .py(6.0)
        .gap(8.0)
        .items_center()
        .radius(8.0)
        .fill(tok.warning_bg.alpha(0.18))
        .border(1.0, tok.warning_bg.alpha(0.42))
        .child(boxxy_gpa::icon_el(
            "boxxy-dialog-warning-symbolic",
            15.0,
            tok.warning_text,
        ))
        .child(
            text(reason)
                .grow(1.0)
                .min_w(0.0)
                .shrink()
                .wrap()
                .font(type_scale::em(0.86, 600.0))
                .color(tok.warning_text),
        )
}

fn checking_card(tok: &BoxxyTokens) -> El {
    card(tok)
        .key("store-updates-checking")
        .grow(1.0)
        .w_full()
        .center()
        .gap(12.0)
        .child(boxxy_spinner(28.0))
        .child(
            text("Checking installed assets for updates…")
                .shrink()
                .font(type_scale::BODY)
                .color(tok.popover_fg.alpha(0.7)),
        )
}

fn up_to_date_card(tok: &BoxxyTokens) -> El {
    card(tok)
        .key("store-updates-empty")
        .grow(1.0)
        .w_full()
        .center()
        .px(32.0)
        .gap(10.0)
        .child(boxxy_gpa::icon_el(
            "boxxy-check-round-symbolic",
            42.0,
            tok.popover_fg.alpha(0.7),
        ))
        .child(
            text("Everything is Up to Date")
                .shrink()
                .font(type_scale::TITLE_3)
                .color(tok.popover_fg),
        )
        .child(
            text("All installed Boxxy Store packages and user-space desktop integrations are current.")
                .shrink()
                .wrap()
                .font(type_scale::CAPTION)
                .color(tok.popover_fg.alpha(0.7)),
        )
}

fn group(category: AssetCategory, rows: impl Iterator<Item = El>, tok: &BoxxyTokens) -> El {
    let mut list = col()
        .w_full()
        .radius(10.0)
        .fill(tok.panel(tok.card_bg, tok.popover_bg))
        .border(tok.border_width, tok.panel_border)
        .box_shadow(tok.shadow_control);
    for (index, row) in rows.enumerate() {
        if index > 0 {
            list = list.child(el().w_full().h(1.0).fill(tok.ink_border));
        }
        list = list.child(row);
    }
    col()
        .key(format!("store-updates-group-{}", category.title()))
        .w_full()
        .gap(10.0)
        .child(
            text(category.title())
                .shrink()
                .font(type_scale::HEADING)
                .color(tok.popover_fg),
        )
        .child(list)
}

fn subtitle(row: &UpdateRow) -> String {
    match &row.stage {
        UpdateStage::Applying(message) => return message.clone(),
        UpdateStage::Applied(version) => return format!("Updated to {version}"),
        UpdateStage::Failed(error) => return format!("Update failed — {error}"),
        UpdateStage::Pending => {}
    }
    let update = &row.update;
    let mut parts = vec![format!(
        "{} → {}",
        update.current_version, update.target_version
    )];
    let summary = update.change_summary.as_deref().map(str::trim);
    parts.extend(summary.map(str::to_string));
    parts.extend(update.download_size_bytes.map(format_byte_size));
    parts.retain(|part| !part.is_empty());
    parts.join(" · ")
}

/// The avatar, colors or icon of an asset.
fn picture(updates: &UpdatesState, row_state: &UpdateRow, kit: &Kit) -> El {
    let tok = boxxy_tokens(kit);
    let icon = |name: &str| boxxy_gpa::icon_el(name, 24.0, tok.card_fg);
    match &row_state.picture {
        UpdatePicture::Avatar(path) => match updates.icons.get(path) {
            Some(pixels) => el()
                .size(32.0, 32.0)
                .radius(16.0)
                .a11y_hidden()
                .pixels_fit(pixels, SurfaceFit::Fill),
            None => icon(row_state.update.category.default_icon_name()),
        },
        UpdatePicture::Theme(theme) => {
            let [bg, accent, secondary, highlight] = dots("update", theme, 13.0, kit, &tok);
            col()
                .gap(3.0)
                .a11y_hidden()
                .child(row().gap(3.0).child(bg).child(accent))
                .child(row().gap(3.0).child(secondary).child(highlight))
        }
        UpdatePicture::Icon(name) => icon(name),
    }
}

fn check_box<S: 'static>(
    row: &UpdateRow,
    id: &str,
    tok: &BoxxyTokens,
    on_action: impl Fn(&mut S, StoreAction) + 'static,
) -> El {
    let help = if row.update.has_local_modifications {
        "Unchecked by default to protect your local package edits"
    } else {
        "Include in batch update"
    };
    let mut check = el()
        .key(format!("store-update-check-{id}"))
        .role("checkbox")
        .label(format!("Update {}", row.update.display_name))
        .checked(row.checked)
        .size(20.0, 20.0)
        .hit_slop(4.0)
        .center()
        .radius(5.0)
        .border(tok.border_width, tok.ink_border)
        .fill(if row.checked {
            tok.accent
        } else {
            tok.window_bg
        });
    if row.checked {
        check = check.child(boxxy_gpa::icon_el(
            "boxxy-object-select-symbolic",
            13.0,
            tok.accent_fg,
        ));
    }
    if !row.is_open() {
        return check.opacity(0.48);
    }
    let key = row.update.key.clone();
    check
        .focusable(true)
        .press_on_return()
        .hover_motion(Anim::INSTANT, Anim::INSTANT)
        .help(help)
        .on_press(move |s: &mut S| on_action(s, StoreAction::ToggleUpdateSelection(key.clone())))
}

fn badge(label: &str, weight: f32, fill: Color, fg: Color) -> El {
    el().px(9.0)
        .py(2.0)
        .radius(9999.0)
        .fill(fill)
        .child(text(label).font(type_scale::em(0.74, weight)).color(fg))
}

fn update_row<S: 'static>(
    updates: &UpdatesState,
    row_state: &UpdateRow,
    kit: &Kit,
    on_action: impl Fn(&mut S, StoreAction) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let update = &row_state.update;
    let id = update.key.storage_key();
    let press = |action: StoreAction| {
        let on_action = on_action.clone();
        move |s: &mut S| on_action(s, action.clone())
    };
    let mut line = row()
        .key(format!("store-update-row-{id}"))
        .w_full()
        .min_h(56.0)
        .px(14.0)
        .py(9.0)
        .gap(12.0)
        .items_center()
        .child(check_box(row_state, &id, &tok, on_action.clone()))
        .child(picture(updates, row_state, kit))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(update.display_name.as_str())
                        .shrink()
                        .wrap()
                        .font(type_scale::BODY)
                        .color(tok.card_fg),
                )
                .child(
                    text(subtitle(row_state))
                        .key(format!("store-update-subtitle-{id}"))
                        .shrink()
                        .wrap()
                        .font(type_scale::SUBTITLE)
                        .color(tok.card_fg.alpha(0.7)),
                ),
        );
    if update.has_local_modifications {
        let help = if update.category == AssetCategory::StoreSkills {
            "Local skill files were edited. Updating replaces SKILL.md and manifest.toml with the new Store version."
        } else {
            "Local package files were edited. Updating replaces package files while preserving custom color and custom avatar overrides."
        };
        line = line.child(
            badge("Locally modified", 800.0, tok.warning_bg, tok.warning_fg)
                .key(format!("store-update-local-edit-{id}"))
                .border(tok.thin_border, tok.control_border)
                .help(help),
        );
    }
    if let Some(url) = &update.details_url {
        let help = "View changes in browser";
        line = line.child(
            TactileButton::header_icon(
                format!("store-update-details-{id}"),
                "boxxy-external-link-symbolic",
                help,
            )
            .tone(TactileTone::Flat)
            .build(kit)
            .help(help)
            .on_press(press(StoreAction::OpenUrl(url.clone()))),
        );
    }
    line = line.child(
        TactileButton::new(format!("store-update-manage-{id}"), "Manage")
            .tone(TactileTone::Flat)
            .build(kit)
            .help("Open manual management view")
            .on_press(press(StoreAction::ManageUpdate(
                update.manage_target.clone(),
            ))),
    );
    line.child(match &row_state.stage {
        UpdateStage::Applying(_) => boxxy_spinner(18.0),
        UpdateStage::Applied(_) => badge(
            "Updated",
            700.0,
            tok.card_fg.alpha(0.1),
            tok.card_fg.alpha(0.9),
        )
        .border(1.0, tok.outline(tok.ink_border.alpha(0.6))),
        stage => {
            let label = if matches!(stage, UpdateStage::Failed(_)) {
                "Retry"
            } else {
                "Update"
            };
            TactileButton::new(format!("store-update-apply-{id}"), label)
                .build(kit)
                .on_press(press(StoreAction::ApplyUpdate(update.key.clone())))
        }
    })
}

pub(super) fn update_question_view<S: 'static>(
    state: &StoreDialogState,
    kit: &Kit,
    on_action: impl Fn(&mut S, StoreAction) + Clone + 'static,
) -> Option<El> {
    let updates = &state.updates;
    let update = &updates.row(updates.question.as_ref()?)?.update;
    let body = if update.category == AssetCategory::StoreSkills {
        "Local skill files were modified. Updating will replace SKILL.md and manifest.toml with the new Store version."
    } else {
        "Local package files were modified. Updating will replace package files with the new version while preserving custom color and custom avatar overrides."
    };
    Some(question_view(
        &Question {
            title: format!("Overwrite Local Edits to {}?", update.display_name),
            body: body.to_string(),
            confirm: "Update Anyway",
            tone: TactileTone::Suggested,
            on_confirm: StoreAction::ConfirmUpdateQuestion,
            on_cancel: StoreAction::CancelUpdateQuestion,
        },
        kit,
        on_action,
    ))
}
