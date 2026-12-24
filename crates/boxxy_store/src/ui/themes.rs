//! **Themes** tab for [`BoxxyStoreDialog`](crate::ui::BoxxyStoreDialog): a filter toolbar, the
//! list of the catalog, and the selected theme with its preview and actions.

#![forbid(unsafe_code)]

use std::rc::Rc;

use crate::schema::ThemeCatalogItem;
use crate::ui::character_state::CatalogLoad;
use crate::ui::parts::{
    LIST_WIDTH, THIN_BORDER, TabParts, card, failed_card, loading_card, notice_banner, row_badge,
    search_bar, status_filter,
};
use crate::ui::theme_detail::theme_detail;
use crate::ui::theme_state::ThemesState;
use crate::ui::{StatusFilter, StoreAction, StoreDialogState, ThemeModeFilter};
use boxxy_core_widgets::{BoxxySelect, ColorDot, EditField};
use boxxy_themes::{BoxxyChrome, BoxxyTokens, boxxy_tokens, parse_rune_color, type_scale};
use rune::{Anim, Color, El, Key, ScrollSpec, Tx, col, row, text};
use rune_kit::{Kit, Placement, SelectOption};

const PARTS: TabParts = TabParts {
    key: "store-themes",
    item_key: "store-theme",
    loading: "Loading Boxxy Store themes…",
    failed: "Could Not Load Boxxy Themes",
    search_hint: "Search themes, modes, authors, palettes, or tags…",
    search_label: "Search themes",
    status_help: [
        "Show all community themes",
        "Show installed store themes",
        "Show installed themes with updates available",
    ],
    set_status: StoreAction::SetThemeStatus,
    set_search: StoreAction::SetThemeSearch,
};

/// Renders the Themes tab and pushes its open drop-down into `layer`.
#[must_use]
pub fn themes_tab_view<S: 'static>(
    state: &StoreDialogState,
    search: Option<&EditField<'_, S>>,
    kit: &Kit,
    layer: &mut Vec<El>,
    on_action: impl Fn(&mut S, StoreAction) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let themes = &state.themes;
    let mut tab = col()
        .key("store-tab-themes")
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .gap(10.0);
    if let Some(notice) = &themes.notice {
        tab = tab.child(notice_banner(&PARTS, notice, kit, on_action.clone()));
    }
    let body = match &themes.load {
        CatalogLoad::Failed(reason) => failed_card(&PARTS, reason, kit, on_action.clone()),
        _ if themes.items.is_empty() && themes.load == CatalogLoad::Loading => {
            loading_card(&PARTS, &tok)
        }
        _ => row()
            .grow(1.0)
            .min_h(0.0)
            .w_full()
            .gap(12.0)
            .child(theme_list(themes, kit, on_action.clone()))
            .child(theme_detail(themes, kit, on_action.clone())),
    };
    let toolbar = row()
        .key("store-themes-toolbar")
        .w_full()
        .gap(10.0)
        .items_center()
        .child(status_filter(&PARTS, themes.status, &tok, &on_action))
        .child(search_bar(
            &PARTS,
            &themes.search,
            &state.theme_search_edit,
            search,
            kit,
            &on_action,
        ))
        .child(mode_select(themes, kit, layer, on_action));
    tab.child(toolbar).child(body)
}

fn mode_select<S: 'static>(
    themes: &ThemesState,
    kit: &Kit,
    layer: &mut Vec<El>,
    on_action: impl Fn(&mut S, StoreAction) + Clone + 'static,
) -> El {
    let options = ThemeModeFilter::ALL.map(|mode| {
        let count = themes
            .items
            .iter()
            .filter(|item| mode.matches(item))
            .count();
        SelectOption::new(mode.id(), format!("{} ({count})", mode.label()))
    });
    let (on_toggle, on_close) = (on_action.clone(), on_action.clone());
    BoxxySelect::options("store-theme-mode-select", options)
        .label("Filter by dark or light appearance")
        .current(Some(themes.mode.id()))
        .open(themes.mode_open)
        .placement(Placement::BottomEnd)
        .on_toggle(move |s: &mut S| on_toggle(s, StoreAction::ToggleThemeModeDropdown))
        .on_close(move |s: &mut S| on_close(s, StoreAction::CloseThemeModeDropdown))
        .on_choose(move |s: &mut S, id, _| {
            let mode = ThemeModeFilter::ALL
                .into_iter()
                .find(|mode| mode.id() == id)
                .unwrap_or_default();
            on_action(s, StoreAction::SetThemeMode(mode));
        })
        .build(kit, layer)
}

fn row_key(slug: &str) -> String {
    format!("store-theme-row-{slug}")
}

fn theme_list<S: 'static>(
    themes: &ThemesState,
    kit: &Kit,
    on_action: impl Fn(&mut S, StoreAction) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let matches = themes.filtered();
    let frame = card(&tok).w(LIST_WIDTH).h_full();
    if matches.is_empty() {
        let hint = match themes.status {
            StatusFilter::Installed if themes.search.trim().is_empty() => {
                "No Boxxy Store themes installed yet."
            }
            StatusFilter::Updates if themes.search.trim().is_empty() => {
                "All installed themes are up to date."
            }
            _ => "No themes match your current filter.",
        };
        return frame.center().px(16.0).child(
            text(hint)
                .key("store-themes-empty")
                .shrink()
                .wrap()
                .font(type_scale::BODY)
                .color(tok.popover_fg.alpha(0.7)),
        );
    }
    let slugs: Rc<[String]> = matches.iter().map(|item| item.slug.clone()).collect();
    let rows = matches
        .iter()
        .enumerate()
        .map(|(index, item)| theme_row(themes, item, index, slugs.clone(), kit, on_action.clone()));
    frame.child(
        col()
            .key("store-themes-list")
            .role("listbox")
            .label("Themes")
            .grow(1.0)
            .min_h(0.0)
            .w_full()
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(col().w_full().px(8.0).py(8.0).gap(2.0).children(rows))
            .boxxy_scroll_bar(&tok),
    )
}

/// The window, accent, secondary and highlight colors of a theme as dots.
pub(super) fn dots(
    place: &str,
    item: &ThemeCatalogItem,
    size: f32,
    kit: &Kit,
    tok: &BoxxyTokens,
) -> [El; 4] {
    let colors = item.sanitized_colors();
    let hexes = colors.preview_dots();
    let names = ["bg", "acc", "sec", "hi"];
    std::array::from_fn(|i| {
        ColorDot::new(
            format!("store-{place}-{}-{}", names[i], item.slug),
            parse_rune_color(hexes[i], tok.window_bg),
        )
        .size(size)
        .build(kit)
    })
}

fn theme_row<S: 'static>(
    themes: &ThemesState,
    item: &ThemeCatalogItem,
    index: usize,
    slugs: Rc<[String]>,
    kit: &Kit,
    on_action: impl Fn(&mut S, StoreAction) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let selected = themes.selected_slug.as_deref() == Some(item.slug.as_str());
    let on_arrow = on_action.clone();
    let slug = item.slug.clone();
    let mode = if item.is_dark() { "Dark" } else { "Light" };
    let subtitle = if item.authors.is_empty() {
        format!("{mode} · v{}", item.version.trim_start_matches('v'))
    } else {
        format!("{mode} · by {}", item.authors.join(", "))
    };
    let [bg, accent, secondary, highlight] = dots("quad", item, 13.0, kit, &tok);
    let mut line = row()
        .key(row_key(&item.slug))
        .role("option")
        .label(item.effective_name())
        .a11y_selected(selected)
        .focusable(true)
        .focus_on_press()
        .press_on_return()
        .w_full()
        .px(12.0)
        .py(9.0)
        .gap(10.0)
        .items_center()
        .radius(9.0)
        .hover_motion(Anim::INSTANT, Anim::INSTANT)
        .on_press(move |s: &mut S| on_action(s, StoreAction::SelectTheme(slug.clone())))
        .on_key(move |s: &mut S, ev, tx: &mut Tx| {
            let next = match ev.key {
                Key::Up => index.checked_sub(1),
                Key::Down => Some(index + 1),
                _ => return false,
            };
            if let Some(slug) = next.and_then(|i| slugs.get(i)) {
                on_arrow(s, StoreAction::SelectTheme(slug.clone()));
                tx.focus(row_key(slug), true);
            }
            true
        })
        .child(
            col()
                .gap(3.0)
                .a11y_hidden()
                .child(row().gap(3.0).child(bg).child(accent))
                .child(row().gap(3.0).child(secondary).child(highlight)),
        )
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(
                    text(item.effective_name())
                        .shrink()
                        .truncate()
                        .font(type_scale::HEADING)
                        .color(tok.popover_fg),
                )
                .child(
                    text(subtitle)
                        .shrink()
                        .truncate()
                        .font(if selected {
                            type_scale::CAPTION_HEADING
                        } else {
                            type_scale::CAPTION
                        })
                        .color(tok.popover_fg.alpha(0.7)),
                ),
        );
    line = if selected {
        line.fill(tok.accent.alpha(0.14))
            .border(THIN_BORDER, tok.accent)
    } else {
        line.border(THIN_BORDER, Color::TRANSPARENT)
            .hover_fill(tok.card_bg)
    };
    let active = themes.is_active(&item.slug);
    let word = if active { "Active" } else { "Installed" };
    let busy = themes.busy.contains(&item.slug);
    match row_badge(themes.install_state(&item.slug), busy, word, active, &tok) {
        Some(badge) => line.child(badge),
        None => line,
    }
}
