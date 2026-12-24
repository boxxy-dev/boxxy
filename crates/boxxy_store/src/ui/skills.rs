//! **Skills** tab for [`BoxxyStoreDialog`](crate::ui::BoxxyStoreDialog): a filter toolbar, the
//! list of the catalog, and the selected skill with its actions and instructions.

#![forbid(unsafe_code)]

use std::rc::Rc;

use crate::schema::SkillCatalogItem;
use crate::ui::character_state::CatalogLoad;
use crate::ui::parts::{
    LIST_WIDTH, THIN_BORDER, TabParts, card, failed_card, loading_card, notice_banner, row_badge,
    search_bar, status_filter,
};
use crate::ui::skill_detail::skill_detail;
use crate::ui::skill_state::SkillsState;
use crate::ui::{StatusFilter, StoreAction, StoreDialogState};
use boxxy_core_widgets::{BoxxySelect, EditField};
use boxxy_themes::{BoxxyChrome, BoxxyTokens, boxxy_tokens, type_scale};
use rune::{Anim, Color, El, Key, ScrollSpec, Tx, col, row, text};
use rune_kit::{Kit, Placement, SelectOption};

/// The option for every category. Slugs never start with an underscore.
const ALL_CATEGORIES: &str = "_all";

const PARTS: TabParts = TabParts {
    key: "store-skills",
    item_key: "store-skill",
    loading: "Loading Boxxy Store skills…",
    failed: "Could Not Load Boxxy Skills",
    search_hint: "Search skills, triggers, categories, authors, or tags…",
    search_label: "Search skills",
    status_help: [
        "Show all community skills",
        "Show installed store skills",
        "Show installed skills with updates available",
    ],
    set_status: StoreAction::SetSkillStatus,
    set_search: StoreAction::SetSkillSearch,
};

/// Renders the Skills tab and pushes its open drop-down into `layer`.
#[must_use]
pub fn skills_tab_view<S: 'static>(
    state: &StoreDialogState,
    search: Option<&EditField<'_, S>>,
    kit: &Kit,
    layer: &mut Vec<El>,
    on_action: impl Fn(&mut S, StoreAction) + Clone + 'static,
) -> El {
    let tok = boxxy_tokens(kit);
    let skills = &state.skills;
    let mut tab = col()
        .key("store-tab-skills")
        .grow(1.0)
        .min_h(0.0)
        .w_full()
        .gap(10.0);
    if let Some(notice) = &skills.notice {
        tab = tab.child(notice_banner(&PARTS, notice, kit, on_action.clone()));
    }
    let body = match &skills.load {
        CatalogLoad::Failed(reason) => failed_card(&PARTS, reason, kit, on_action.clone()),
        _ if skills.items.is_empty() && skills.load == CatalogLoad::Loading => {
            loading_card(&PARTS, &tok)
        }
        _ => row()
            .grow(1.0)
            .min_h(0.0)
            .w_full()
            .gap(12.0)
            .child(skill_list(skills, &tok, on_action.clone()))
            .child(skill_detail(skills, kit, on_action.clone())),
    };
    let mut toolbar = row()
        .key("store-skills-toolbar")
        .w_full()
        .gap(10.0)
        .items_center()
        .child(status_filter(&PARTS, skills.status, &tok, &on_action))
        .child(search_bar(
            &PARTS,
            &skills.search,
            &state.skill_search_edit,
            search,
            kit,
            &on_action,
        ));
    if !skills.categories.is_empty() {
        toolbar = toolbar.child(category_select(skills, kit, layer, on_action));
    }
    tab.child(toolbar).child(body)
}

fn category_select<S: 'static>(
    skills: &SkillsState,
    kit: &Kit,
    layer: &mut Vec<El>,
    on_action: impl Fn(&mut S, StoreAction) + Clone + 'static,
) -> El {
    let all = SelectOption::new(
        ALL_CATEGORIES,
        format!("All Categories ({})", skills.items.len()),
    );
    let options = std::iter::once(all).chain(
        skills
            .categories
            .iter()
            .map(|c| SelectOption::new(c.slug.clone(), format!("{} ({})", c.name, c.count))),
    );
    let (on_toggle, on_close) = (on_action.clone(), on_action.clone());
    BoxxySelect::options("store-skill-category", options)
        .label("Filter by category")
        .current(Some(skills.category.as_deref().unwrap_or(ALL_CATEGORIES)))
        .open(skills.category_open)
        .placement(Placement::BottomEnd)
        .on_toggle(move |s: &mut S| on_toggle(s, StoreAction::ToggleSkillCategoryDropdown))
        .on_close(move |s: &mut S| on_close(s, StoreAction::CloseSkillCategoryDropdown))
        .on_choose(move |s: &mut S, id, _| {
            let category = (id != ALL_CATEGORIES).then(|| id.to_string());
            on_action(s, StoreAction::SetSkillCategory(category));
        })
        .build(kit, layer)
}

pub(super) fn category_icon(category: &str) -> &'static str {
    match category.trim() {
        "development" => "boxxy-git-branch-symbolic",
        "devops" => "boxxy-build-circle-symbolic",
        "linux" => "boxxy-tui-symbolic",
        "workflow" => "boxxy-running-symbolic",
        "productivity" => "boxxy-user-bookmarks-symbolic",
        "security" => "boxxy-lock-symbolic",
        "creative" => "boxxy-appearance-symbolic",
        _ => "boxxy-brain-symbolic",
    }
}

fn row_key(slug: &str) -> String {
    format!("store-skill-row-{slug}")
}

fn skill_list<S: 'static>(
    skills: &SkillsState,
    tok: &BoxxyTokens,
    on_action: impl Fn(&mut S, StoreAction) + Clone + 'static,
) -> El {
    let matches = skills.filtered();
    let frame = card(tok).w(LIST_WIDTH).h_full();
    if matches.is_empty() {
        let hint = match skills.status {
            StatusFilter::Installed if skills.search.trim().is_empty() => {
                "No Boxxy Store skills installed yet."
            }
            StatusFilter::Updates if skills.search.trim().is_empty() => {
                "All installed skills are up to date."
            }
            _ => "No skills match your current filter.",
        };
        return frame.center().px(16.0).child(
            text(hint)
                .key("store-skills-empty")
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
        .map(|(index, item)| skill_row(skills, item, index, slugs.clone(), tok, on_action.clone()));
    frame.child(
        col()
            .key("store-skills-list")
            .role("listbox")
            .label("Skills")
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

fn skill_row<S: 'static>(
    skills: &SkillsState,
    item: &SkillCatalogItem,
    index: usize,
    slugs: Rc<[String]>,
    tok: &BoxxyTokens,
    on_action: impl Fn(&mut S, StoreAction) + Clone + 'static,
) -> El {
    let selected = skills.selected_slug.as_deref() == Some(item.slug.as_str());
    let on_arrow = on_action.clone();
    let slug = item.slug.clone();
    let category = item.effective_category_name();
    let subtitle = if item.authors.is_empty() {
        format!("{category} · v{}", item.version.trim_start_matches('v'))
    } else {
        format!("{category} · by {}", item.authors.join(", "))
    };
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
        .on_press(move |s: &mut S| on_action(s, StoreAction::SelectSkill(slug.clone())))
        .on_key(move |s: &mut S, ev, tx: &mut Tx| {
            let next = match ev.key {
                Key::Up => index.checked_sub(1),
                Key::Down => Some(index + 1),
                _ => return false,
            };
            if let Some(slug) = next.and_then(|i| slugs.get(i)) {
                on_arrow(s, StoreAction::SelectSkill(slug.clone()));
                tx.focus(row_key(slug), true);
            }
            true
        })
        .child(boxxy_gpa::icon_el(
            category_icon(&item.category),
            22.0,
            tok.popover_fg,
        ))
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
    let enabled = skills.is_enabled(&item.slug);
    let word = if enabled { "Enabled" } else { "Disabled" };
    let busy = skills.busy.contains(&item.slug);
    match row_badge(skills.install_state(&item.slug), busy, word, enabled, tok) {
        Some(badge) => line.child(badge),
        None => line,
    }
}
