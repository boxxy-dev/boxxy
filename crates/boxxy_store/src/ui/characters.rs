//! **Characters** tab for [`BoxxyStoreDialog`](crate::ui::BoxxyStoreDialog): a filter toolbar, the
//! list of the catalog, and the selected character with its Install / Update / Remove actions.

#![forbid(unsafe_code)]

use std::rc::Rc;

use crate::schema::CharacterCatalogItem;
use crate::ui::character_detail::character_detail;
use crate::ui::character_state::{CatalogLoad, CharactersState, STANDALONE_UNIVERSE};
use crate::ui::parts::{
    LIST_WIDTH, THIN_BORDER, TabParts, card, failed_card, loading_card, notice_banner, row_badge,
    search_bar, status_filter,
};
use crate::ui::{StatusFilter, StoreAction, StoreDialogState};
use boxxy_core_widgets::{BoxxySelect, EditField};
use boxxy_themes::{BoxxyChrome, BoxxyTokens, boxxy_tokens, parse_rune_color, type_scale};
use rune::{Anim, Color, El, Key, ScrollSpec, SurfaceFit, TextStyle, Tx, col, el, row, text};
use rune_kit::{Kit, Placement, SelectOption};

const PARTS: TabParts = TabParts {
    key: "store-characters",
    item_key: "store-char",
    loading: "Loading Boxxy Store catalog…",
    failed: "Could Not Load Boxxy Store",
    search_hint: "Search characters, roles, authors, or tags…",
    search_label: "Search characters",
    status_help: [
        "Show all community characters",
        "Show installed store characters",
        "Show installed characters with updates available",
    ],
    set_status: StoreAction::SetCharacterStatus,
    set_search: StoreAction::SetCharacterSearch,
};
/// The id of All Universes in the drop-down.
const ALL_UNIVERSES: &str = "all";

/// Renders the Characters tab and pushes its open drop-down into `layer`.
#[must_use]
pub fn characters_tab_view<S: 'static>(
    state: &StoreDialogState,
    search: Option<&EditField<'_, S>>,
    kit: &Kit,
    layer: &mut Vec<El>,
    on_action: impl Fn(&mut S, StoreAction) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let chars = &state.characters;
    let mut tab = col()
        .key("store-tab-characters")
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .gap(10.0);
    if let Some(notice) = &chars.notice {
        tab = tab.child(notice_banner(&PARTS, notice, kit, on_action.clone()));
    }
    let body = match &chars.load {
        CatalogLoad::Failed(reason) => failed_card(&PARTS, reason, kit, on_action.clone()),
        _ if chars.items.is_empty() && chars.load == CatalogLoad::Loading => {
            loading_card(&PARTS, &tok)
        }
        _ => row()
            .grow(1.0)
            .min_h(0.0)
            .w_full()
            .gap(12.0)
            .child(character_list(chars, &tok, on_action.clone()))
            .child(character_detail(chars, kit, on_action.clone())),
    };
    tab.child(toolbar(state, search, kit, layer, on_action))
        .child(body)
}

fn toolbar<S: 'static>(
    state: &StoreDialogState,
    search: Option<&EditField<'_, S>>,
    kit: &Kit,
    layer: &mut Vec<El>,
    on_action: impl Fn(&mut S, StoreAction) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let mut bar = row()
        .key("store-characters-toolbar")
        .w_full()
        .gap(10.0)
        .items_center()
        .child(status_filter(
            &PARTS,
            state.characters.status,
            &tok,
            &on_action,
        ))
        .child(search_bar(
            &PARTS,
            &state.characters.search,
            &state.character_search_edit,
            search,
            kit,
            &on_action,
        ));
    if !state.characters.universes.is_empty() {
        bar = bar.child(universe_select(&state.characters, kit, layer, on_action));
    }
    bar
}

fn universe_select<S: 'static>(
    chars: &CharactersState,
    kit: &Kit,
    layer: &mut Vec<El>,
    on_action: impl Fn(&mut S, StoreAction) + Clone + 'static,
) -> El {
    let mut options = vec![SelectOption::new(
        ALL_UNIVERSES,
        format!("All Universes ({})", chars.items.len()),
    )];
    options.extend(
        chars
            .universes
            .iter()
            .map(|u| SelectOption::new(u.slug.as_str(), format!("{} ({})", u.name, u.count))),
    );
    let standalone = chars
        .items
        .iter()
        .filter(|i| i.universe_slug.is_none())
        .count();
    if standalone > 0 {
        options.push(SelectOption::new(
            STANDALONE_UNIVERSE,
            format!("Standalone ({standalone})"),
        ));
    }
    let (on_toggle, on_close) = (on_action.clone(), on_action.clone());
    BoxxySelect::options("store-char-universe", options)
        .label("Filter by universe")
        .current(Some(chars.universe.as_deref().unwrap_or(ALL_UNIVERSES)))
        .open(chars.universe_open)
        .placement(Placement::BottomEnd)
        .on_toggle(move |s: &mut S| on_toggle(s, StoreAction::ToggleUniverseDropdown))
        .on_close(move |s: &mut S| on_close(s, StoreAction::CloseUniverseDropdown))
        .on_choose(move |s: &mut S, id, _| {
            let universe = (id != ALL_UNIVERSES).then(|| id.to_string());
            on_action(s, StoreAction::SetCharacterUniverse(universe));
        })
        .build(kit, layer)
}

fn row_key(slug: &str) -> String {
    format!("store-char-row-{slug}")
}

fn character_list<S: 'static>(
    chars: &CharactersState,
    tok: &BoxxyTokens,
    on_action: impl Fn(&mut S, StoreAction) + Clone + 'static,
) -> El {
    let matches = chars.filtered();
    let frame = card(tok).w(LIST_WIDTH).h_full();
    if matches.is_empty() {
        let hint = match chars.status {
            StatusFilter::Installed if chars.search.trim().is_empty() => {
                "No Boxxy Store characters installed yet."
            }
            StatusFilter::Updates if chars.search.trim().is_empty() => {
                "All installed characters are up to date."
            }
            _ => "No characters match your current filter.",
        };
        return frame.center().px(16.0).child(
            text(hint)
                .key("store-characters-empty")
                .shrink()
                .wrap()
                .font(type_scale::BODY)
                .color(tok.popover_fg.alpha(0.7)),
        );
    }
    let slugs: Rc<[String]> = matches.iter().map(|item| item.slug.clone()).collect();
    let rows = matches.iter().enumerate().map(|(index, item)| {
        character_row(chars, item, index, slugs.clone(), tok, on_action.clone())
    });
    frame.child(
        col()
            .key("store-characters-list")
            .role("listbox")
            .label("Characters")
            .grow(1.0)
            .min_h(0.0)
            .w_full()
            .scroll(ScrollSpec {
                stick_bottom: false,
            })
            .child(col().w_full().px(8.0).py(8.0).gap(2.0).children(rows))
            .boxxy_scroll_bar(tok),
    )
}

fn character_row<S: 'static>(
    chars: &CharactersState,
    item: &CharacterCatalogItem,
    index: usize,
    slugs: Rc<[String]>,
    tok: &BoxxyTokens,
    on_action: impl Fn(&mut S, StoreAction) + Clone + 'static,
) -> El {
    let selected = chars.selected_slug.as_deref() == Some(item.slug.as_str());
    let universe = item.universe.as_deref().filter(|u| !u.trim().is_empty());
    let on_arrow = on_action.clone();
    let slug = item.slug.clone();
    let mut line = row()
        .key(row_key(&item.slug))
        .role("option")
        .label(item.display_name.as_str())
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
        .on_press(move |s: &mut S| on_action(s, StoreAction::SelectCharacter(slug.clone())))
        .on_key(move |s: &mut S, ev, tx: &mut Tx| {
            let next = match ev.key {
                Key::Up => index.checked_sub(1),
                Key::Down => Some(index + 1),
                _ => return false,
            };
            if let Some(slug) = next.and_then(|i| slugs.get(i)) {
                on_arrow(s, StoreAction::SelectCharacter(slug.clone()));
                tx.focus(row_key(slug), true);
            }
            true
        })
        .child(avatar(chars, item, 36.0, tok))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(
                    text(item.display_name.as_str())
                        .shrink()
                        .truncate()
                        .font(type_scale::HEADING)
                        .color(tok.popover_fg),
                )
                .child(
                    text(universe.unwrap_or(&item.duties))
                        .shrink()
                        .truncate()
                        .font(if selected {
                            type_scale::CAPTION_HEADING
                        } else {
                            type_scale::CAPTION
                        })
                        .color(tok.popover_fg.alpha(0.85)),
                ),
        );
    line = if selected {
        line.fill(tok.accent.alpha(0.14))
            .border(THIN_BORDER, tok.accent)
    } else {
        line.border(THIN_BORDER, Color::TRANSPARENT)
            .hover_fill(tok.card_bg)
    };
    let busy = chars.busy.contains(&item.slug);
    match row_badge(
        chars.install_state(&item.slug),
        busy,
        "Installed",
        false,
        tok,
    ) {
        Some(badge) => line.child(badge),
        None => line,
    }
}

/// The round picture, or initials until it is here.
pub(super) fn avatar(
    chars: &CharactersState,
    item: &CharacterCatalogItem,
    size: f32,
    tok: &BoxxyTokens,
) -> El {
    let frame = el().size(size, size).radius(size * 0.5).a11y_hidden();
    if let Some(pixels) = chars.image(&item.assets.avatar_sha256) {
        return frame.pixels_fit(pixels, SurfaceFit::Fill);
    }
    let color = parse_rune_color(&item.accent_color, tok.accent);
    let mut words = item.display_name.split_whitespace();
    let initials: String = [words.next(), words.next_back()]
        .into_iter()
        .flatten()
        .filter_map(|word| word.chars().next())
        .flat_map(char::to_uppercase)
        .collect();
    frame.fill(color.alpha(0.22)).center().child(
        text(initials)
            .font(TextStyle::new((size * 0.38).round(), 700.0))
            .color(color),
    )
}
