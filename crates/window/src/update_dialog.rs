//! The dialog about a new version of Boxxy: first what it is, with a button that downloads it, and
//! then the question whether to restart.

#![forbid(unsafe_code)]

use boxxy_core_widgets::{BoxedList, TactileTone};
use boxxy_themes::{boxxy_tokens, type_scale};
use rune::{El, Tx, row, text};
use rune_kit::Kit;

use crate::close_protection::{dialog_backdrop, dialog_button, dialog_card};
use crate::self_updater::UpdateInfo;

/// A new version, and how far it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateOffer {
    pub info: UpdateInfo,
    /// It is downloaded, so that only a restart is left to do.
    pub ready: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateAction {
    /// The button of the toast.
    Open(UpdateOffer),
    /// Not now.
    Later,
    SeeChanges,
    Download,
    Restart,
}

/// What a restart ends. Shells in the background are easily forgotten.
fn restart_warning(background_shells: usize) -> String {
    let background = match background_shells {
        0 => String::new(),
        n => format!(" and {n} in the background"),
    };
    format!("All open shells{background} will end, along with the programs in them.")
}

fn release_day(date: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(date).map_or_else(
        |_| date.to_string(),
        |date| {
            let date = date.with_timezone(&chrono::Local);
            date.format("%B %-d, %Y").to_string()
        },
    )
}

/// Draws the dialog. It is modal unless `covered` by another modal.
pub fn update_dialog_view<S, F>(
    offer: &UpdateOffer,
    covered: bool,
    background_shells: usize,
    kit: &Kit,
    on_action: F,
) -> El
where
    S: 'static,
    F: Fn(&mut S, UpdateAction, &mut Tx) + Clone + 'static,
{
    let tok = boxxy_tokens(kit);
    let press = |action: UpdateAction| {
        let on_action = on_action.clone();
        move |s: &mut S, tx: &mut Tx| on_action(s, action.clone(), tx)
    };
    let warning = restart_warning(background_shells);
    let (heading, body, label, action) = if offer.ready {
        let body = warning.as_str();
        ("Restart Boxxy?", body, "Restart", UpdateAction::Restart)
    } else {
        let body = "A new version of Boxxy is available.";
        ("Update Boxxy?", body, "Download", UpdateAction::Download)
    };

    let info = &offer.info;
    let mut list = BoxedList::new("update-details").below(tok.popover_bg);
    for (name, value) in [
        ("Current version", info.current_commit.clone()),
        ("New version", info.new_commit.clone()),
        ("Released", release_day(&info.date)),
    ] {
        list = list.row(
            row()
                .key(format!("update-{name}"))
                .w_full()
                .px(12.0)
                .py(9.0)
                .gap(12.0)
                .justify_between()
                .child(text(name).font(type_scale::BODY).color(tok.card_fg))
                .child(
                    text(value)
                        .shrink()
                        .truncate()
                        .font(type_scale::BODY)
                        .color(tok.card_fg.alpha(0.7)),
                ),
        );
    }

    let mut actions = row().key("update-actions").w_full().gap(10.0).child(
        dialog_button("update-later", "Later", TactileTone::Default, kit)
            .on_press(press(UpdateAction::Later)),
    );
    if info.compare_url().is_some() {
        actions = actions.child(
            dialog_button("update-changes", "See Changes", TactileTone::Default, kit)
                .on_press(press(UpdateAction::SeeChanges)),
        );
    }
    let actions = actions.child(
        dialog_button("update-go", label, TactileTone::Suggested, kit).on_press(press(action)),
    );

    let mut card = dialog_card("update-dialog-card", heading, body, 460.0, kit)
        .role("alertdialog")
        .child(list.build(kit))
        .child(actions);
    if !covered {
        card = card.modal_tx(false, press(UpdateAction::Later));
    }
    dialog_backdrop("update-dialog-backdrop", card, kit)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_warning_counts_background_shells() {
        assert!(restart_warning(0).starts_with("All open shells will end"));
        assert!(restart_warning(1).contains("shells and 1 in the background will end"));
        assert!(restart_warning(3).contains("and 3 in the background"));
    }
}
