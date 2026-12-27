//! Pure-Rust Rune view shell for the lazy 2-pane `SplitView` 13-category Preferences dialog.

use crate::ui::controls::confirm_modal;
use crate::ui::font_chooser::font_chooser_view;
use crate::ui::page::{PrefPage, SearchQuery};
use crate::ui::{
    PreferencesAction, PreferencesCategory, PreferencesDialogHost, PreferencesHostSignal,
    PreferencesLiveControls, PreferencesSubpage, PreferencesUiState, ShortcutAction, pages_about,
    pages_agent, pages_apis, pages_characters, pages_core, pages_mcp, pages_shaders,
    pages_shortcuts, pages_system, pages_themes, pages_toolbox,
};
use boxxy_core_widgets::{PillCtaButton, TactileButton, TactileTone, kit_root};
use boxxy_themes::{BoxxyChrome, BoxxyTokens, Surface, boxxy_tokens, build_boxxy_kit, type_scale};
use rune::{
    Anim, Color, Curve, Easing, Edge, El, ScrollSpec, TextEdit, Transition, col, el, row, text,
    text_input,
};
use rune_kit::{Kit, TextInput};

/// `GtkStack`'s `slide-left-right`, which takes 200 ms on an ease-out-cubic curve.
const SUBPAGE_SLIDE: Curve = Curve::tween(0.2, Easing::cubic(0.215, 0.61, 0.355, 1.0));

/// Renders the lazy 2-pane `SplitView` 13-category Preferences dialog when `host.inner` is `Some`,
/// binding interactive `TextInput` and `ColorSwatchPicker` controls via
/// `get_host_mut`.
#[must_use]
pub fn preferences_dialog_view_with_lens<S: 'static>(
    host: &PreferencesDialogHost,
    kit: &Kit,
    get_host_mut: impl for<'a> Fn(&'a mut S) -> &'a mut PreferencesDialogHost + Clone + 'static,
    on_action: impl Fn(&mut S, PreferencesAction) + Clone + 'static,
) -> Option<El> {
    preferences_dialog_view_with_controls(
        host,
        &host.controls,
        None,
        kit,
        move |s: &mut S| &mut get_host_mut(s).controls,
        on_action,
    )
}

/// Renders the Preferences dialog using an externally stored [`PreferencesLiveControls`] lens
/// (used by `LiveSession` where `PreferencesDialogHost` lives behind an `Rc<RefCell<...>>`).
/// `shader_preview` is the host's picture of the effect whose settings are open.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn preferences_dialog_view_with_controls<S: 'static>(
    host: &PreferencesDialogHost,
    controls: &PreferencesLiveControls,
    shader_preview: Option<El>,
    kit: &Kit,
    get_controls_mut: impl for<'a> Fn(&'a mut S) -> &'a mut PreferencesLiveControls + Clone + 'static,
    on_action: impl Fn(&mut S, PreferencesAction) + Clone + 'static,
) -> Option<El> {
    preferences_dialog_view_inner(
        host,
        Some(controls),
        shader_preview,
        kit,
        Some(get_controls_mut),
        on_action,
    )
}

/// Renders the lazy 2-pane `SplitView` 13-category Preferences dialog when `host.inner` is `Some`.
#[must_use]
pub fn preferences_dialog_view<S: 'static>(
    host: &PreferencesDialogHost,
    kit: &Kit,
    on_action: impl Fn(&mut S, PreferencesAction) + Clone + 'static,
) -> Option<El> {
    type NoLens<S> = fn(&mut S) -> &mut PreferencesLiveControls;
    preferences_dialog_view_inner::<S, NoLens<S>>(host, None, None, kit, None, on_action)
}

#[allow(clippy::too_many_lines)]
fn preferences_dialog_view_inner<S, L>(
    host: &PreferencesDialogHost,
    controls_opt: Option<&PreferencesLiveControls>,
    shader_preview: Option<El>,
    kit: &Kit,
    get_controls_opt: Option<L>,
    on_action: impl Fn(&mut S, PreferencesAction) + Clone + 'static,
) -> Option<El>
where
    S: 'static,
    L: for<'a> Fn(&'a mut S) -> &'a mut PreferencesLiveControls + Clone + 'static,
{
    let state = host.inner.as_deref()?;
    let controls = controls_opt.unwrap_or(&host.controls);
    let tok = boxxy_tokens(kit);
    let query = SearchQuery::new(&state.search_query);
    let visible_cats = state.matching_categories();
    let mut layer: Vec<El> = Vec::new();

    // Left Sidebar Top Bar: Search Entry
    let on_clear_search = on_action.clone();
    let search_field = if let Some(ref lens) = get_controls_opt {
        let search_lens = lens.clone();
        let search_read = lens.clone();
        let on_search_act = on_action.clone();
        TextInput::new(&controls.search_edit)
            .plain()
            .width(None)
            .height(24.0)
            .placeholder("Search preferences...")
            .label("Search preferences")
            .on_edit(move |s: &mut S| &mut search_lens(s).search_edit)
            .on_change(move |s: &mut S, _| {
                let q = search_read(s).search_edit.text.clone();
                on_search_act(s, PreferencesAction::SearchChanged(q));
            })
            .build(kit)
            .key("pref-global-search")
            .grow(1.0)
            .min_w(0.0)
    } else {
        text_input(&state.search_edit, type_scale::BODY)
            .key("pref-global-search")
            .grow(1.0)
            .min_w(0.0)
            .color(tok.card_fg)
            .placeholder("Search preferences...", tok.card_fg.alpha(0.50))
    };

    let mut search_inner = row()
        .w_full()
        .items_center()
        .gap(6.0)
        .child(boxxy_gpa::icon_el(
            "boxxy-edit-find-symbolic",
            14.0,
            tok.card_fg.alpha(0.65),
        ))
        .child(search_field);
    if !state.search_query.is_empty() {
        let clear_lens = get_controls_opt.clone();
        search_inner = search_inner.child(
            el().key("pref-global-search-clear")
                .role("button")
                .label("Clear search")
                .focusable(true)
                .size(20.0, 20.0)
                .hit_slop(4.0)
                .items_center()
                .justify_center()
                .radius(9999.0)
                .hover_fill(tok.card_bg)
                .on_press(move |s: &mut S| {
                    if let Some(ref lens) = clear_lens {
                        lens(s).search_edit = TextEdit::new("");
                    }
                    on_clear_search(s, PreferencesAction::SearchChanged(String::new()));
                })
                .child(boxxy_gpa::icon_el(
                    "boxxy-entry-clear-symbolic",
                    12.0,
                    tok.card_fg.alpha(0.70),
                )),
        );
    }

    let search_box = el()
        .w_full()
        .min_h(32.0)
        .px(10.0)
        .py(4.0)
        .items_center()
        .radius(9.0)
        .fill(tok.field(tok.window_bg, tok.sidebar_bg))
        .border(
            tok.thin_border,
            tok.field_border_or(tok.accent, controls.search_edit.focused),
        )
        .box_shadow(tok.shadow_entry)
        .child(search_inner);

    let sidebar_top = el()
        .w_full()
        .h(44.0)
        .px(10.0)
        .items_center()
        .justify_center()
        .child(search_box);

    // Navigation Sidebar category rows (`boxxy/sidebar.css` `.navigation-sidebar > row`)
    let mut cat_list = col().w_full().px(10.0).py(4.0).gap(2.0);
    for cat in visible_cats {
        let active = *cat == state.active_category;
        let on_sel = on_action.clone();
        let c = *cat;
        let mut nav_row = el()
            .key(format!("pref-cat-{}", cat.page_name()))
            .role("button")
            .label(cat.title())
            .focusable(true)
            .w_full()
            .min_h(36.0)
            .px(12.0)
            .py(8.0)
            .radius(kit.radius.lg)
            .items_center()
            .hover_motion(Anim::INSTANT, Anim::INSTANT)
            .on_press(move |s: &mut S| on_sel(s, PreferencesAction::SelectCategory(c)));

        if active {
            nav_row = nav_row
                .fill(tok.accent)
                .border(tok.border_width, tok.control_border)
                .box_shadow(tok.shadow_control)
                .child(
                    text(cat.title())
                        .font(type_scale::HEADING)
                        .color(tok.accent_fg)
                        .shrink(),
                );
        } else {
            nav_row = nav_row
                .fill(Color::TRANSPARENT)
                .border(tok.border_width, Color::TRANSPARENT)
                .hover_group()
                .hover_fill(tok.surface_hover)
                .hover_border(tok.control_border)
                .child(
                    text(cat.title())
                        .font(type_scale::BODY)
                        .color(tok.sidebar_fg)
                        .group_color(tok.hover_fg)
                        .shrink(),
                );
        }

        cat_list = cat_list.child(nav_row);
    }

    // Pinned bottom Boxxy Store highlight CTA (`boxxy-up-arrow-in-a-star-symbolic`)
    let on_store = on_action.clone();
    let store_btn = el().w_full().px(12.0).pt(8.0).pb(14.0).child(
        PillCtaButton::new("pref-boxxy-store-cta", "Boxxy Store")
            .icon("boxxy-up-arrow-in-a-star-symbolic")
            .tone(TactileTone::Highlight)
            .build(kit)
            .w_full()
            .on_press(move |s: &mut S| {
                on_store(
                    s,
                    PreferencesAction::HostSignal(PreferencesHostSignal::OpenStore),
                );
            }),
    );

    let sidebar = col()
        .key("pref-sidebar")
        .w(236.0)
        .h_full()
        .min_h(0.0)
        .surface(&tok, Surface::DialogSidebar)
        .child(sidebar_top)
        .child(
            col()
                .key("pref-sidebar-scroll")
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .scroll(ScrollSpec {
                    stick_bottom: false,
                })
                .child(cat_list)
                .boxxy_scroll_bar(&tok),
        )
        .child(store_btn);

    // Right Content Pane HeaderBar (`boxxy/chrome.css`: `@headerbar_bg_color` + 2px bottom border)
    let (header_title, back_label): (&str, Option<&str>) = match &state.subpage {
        PreferencesSubpage::None if visible_cats.is_empty() => ("No Results", None),
        PreferencesSubpage::None => (state.active_category.title(), None),
        PreferencesSubpage::AddProvider => ("Add AI Provider", Some("APIs")),
        PreferencesSubpage::CustomEndpointEditor => ("Add Endpoint", Some("APIs")),
        PreferencesSubpage::McpEditor { index } => (
            if index.is_some() {
                "Edit MCP Server"
            } else {
                "Add MCP Server"
            },
            Some("MCP"),
        ),
        PreferencesSubpage::ShortcutCapture { .. } => ("Set Shortcut", Some("Shortcuts")),
        PreferencesSubpage::Shader { .. } => (
            state.shown_shader().map_or("Shader", |shader| &shader.name),
            Some("Shaders"),
        ),
    };

    let on_back = on_action.clone();
    // Equal slots keep the title centered.
    let slot_width = if back_label.is_some() { 140.0 } else { 48.0 };
    let left_slot = if let Some(bl) = back_label {
        row().w(slot_width).items_center().justify_start().child(
            TactileButton::new("pref-subpage-back", bl)
                .icon("boxxy-left-symbolic")
                .a11y_label(format!("Back to {bl}"))
                .in_header(tok.headerbar_fg)
                .build(kit)
                .on_press(move |s: &mut S| {
                    on_back(s, PreferencesAction::SetSubpage(PreferencesSubpage::None));
                }),
        )
    } else {
        row().w(slot_width)
    };

    let on_close = on_action.clone();
    let right_slot = row().w(slot_width).items_center().justify_end().child(
        TactileButton::header_icon("pref-close-btn", "boxxy-window-close-symbolic", "Close")
            .in_header(tok.headerbar_fg)
            .build(kit)
            .on_press(move |s: &mut S| on_close(s, PreferencesAction::Close)),
    );

    let content_header = row()
        .key("pref-content-header")
        .instant_changes()
        .w_full()
        .h(44.0)
        .px(10.0)
        .items_center()
        .surface(&tok, Surface::Header)
        .child(left_slot)
        .child(
            el().grow(1.0)
                .min_w(0.0)
                .items_center()
                .justify_center()
                .child(
                    text(header_title)
                        .font(type_scale::HEADING)
                        .color(tok.headerbar_fg)
                        .shrink()
                        .truncate(),
                ),
        )
        .child(right_slot);

    let on_modal_action = on_action.clone();
    let modal_controls = get_controls_opt.clone();
    let title = state.active_category.title();
    let mut page = category_page(
        state.active_category,
        state,
        controls,
        shader_preview,
        kit,
        &mut layer,
        get_controls_opt,
        on_action,
    );
    if state.subpage == PreferencesSubpage::None {
        page = page.filter(title, &query);
    }
    let page_content = if page.is_empty() {
        text(format!("No settings match “{}”", state.search_query.trim()))
            .key("pref-search-empty")
            .font(type_scale::BODY)
            .color(tok.window_fg.alpha(0.66))
            .shrink()
            .wrap_anywhere()
    } else {
        page.build(kit)
    };

    let clamped_body = col()
        .w_full()
        .items_center()
        .px(24.0)
        .py(20.0)
        .child(el().w_full().max_w(640.0).child(page_content));

    let content_pane = col()
        .key("pref-content-pane")
        .grow(1.0)
        .min_w(0.0)
        .h_full()
        .min_h(0.0)
        .surface(&tok, Surface::DialogContent)
        .child(content_header)
        .child(el().w_full().h(tok.chrome_border).fill(tok.ink_border))
        .child(subpage_slider(
            state,
            clamped_body,
            modal_controls.clone(),
            &tok,
        ));

    let split_inner = row()
        .w_full()
        .h_full()
        .min_h(0.0)
        .clip_rounded(10.0)
        .child(sidebar)
        .child(el().w(tok.chrome_border).h_full().fill(tok.ink_border))
        .child(content_pane);

    let dialog = el()
        .key("pref-dialog-card")
        .role("dialog")
        .label("Preferences")
        .w_full()
        .max_w(980.0)
        .h_full()
        .min_h(0.0)
        .radius(12.0)
        .surface(&tok, Surface::DialogFrame)
        .border_layout()
        .child(split_inner)
        .children(state.toast.as_ref().map(|t| t.view("pref-toast", &tok)));

    if let (Some(chooser), Some(lens)) = (&state.font_chooser, modal_controls) {
        layer.push(font_chooser_view(
            chooser,
            controls,
            kit,
            lens,
            on_modal_action.clone(),
        ));
    }

    if let Some(ref pending) = state.pending_theme_removal {
        let is_active = state.is_theme_in_use(&pending.slug);
        layer.push(pages_themes::remove_community_theme_modal_view(
            pending,
            is_active,
            kit,
            on_modal_action.clone(),
        ));
    }
    layer.extend(pages_characters::character_modals(
        state,
        kit,
        &on_modal_action,
    ));
    if state.confirm_reset_shortcuts {
        layer.push(confirm_modal(
            "pref-confirm-reset-shortcuts",
            "Reset All Shortcuts?",
            "This will restore every customized or disabled shortcut back to Boxxy's defaults.",
            "Reset All",
            PreferencesAction::Shortcuts(ShortcutAction::CancelResetAll),
            PreferencesAction::Shortcuts(ShortcutAction::ConfirmResetAll),
            kit,
            on_modal_action.clone(),
        ));
    }
    if state.confirm_reset_everything {
        layer.push(confirm_modal(
            "pref-confirm-reset-everything",
            "Reset Everything?",
            "This will delete all settings and configuration. This action cannot be undone.",
            "Reset",
            PreferencesAction::CancelResetEverything,
            PreferencesAction::ConfirmResetEverything,
            kit,
            on_modal_action,
        ));
    }

    let overlay = col()
        .key("pref-dialog-overlay")
        .w_full()
        .h_full()
        .min_h(0.0)
        .px(24.0)
        .pt(68.0)
        .pb(44.0)
        .items_center()
        .justify_center()
        .dialog_scrim(&tok)
        .child(dialog);

    Some(
        kit_root(overlay, layer)
            .key("pref-dialog-layer")
            // Keeps the mouse away from the window behind. The host closes the dialog on Escape.
            .modal_trap()
            .dialog_motion(&tok),
    )
}

/// Slides between the page of a category, on the left, and its subpage, on the right. Another
/// category still fades in.
fn subpage_slider<S, L>(
    state: &PreferencesUiState,
    content: El,
    get_controls_opt: Option<L>,
    tok: &BoxxyTokens,
) -> El
where
    S: 'static,
    L: for<'a> Fn(&'a mut S) -> &'a mut PreferencesLiveControls + Clone + 'static,
{
    let name = state.active_category.page_name();
    let (kind, side) = if state.subpage == PreferencesSubpage::None {
        ("page", Edge::Leading)
    } else {
        ("subpage", Edge::Trailing)
    };
    let fill = |e: El| e.w_full().grow(1.0).min_h(0.0);
    let key = format!("pref-{kind}-{name}");
    let mut viewport = fill(col())
        .key(key.clone())
        .scroll(ScrollSpec {
            stick_bottom: false,
        })
        .child(content);
    if let (PreferencesSubpage::None, Some(lens)) = (&state.subpage, get_controls_opt) {
        viewport = viewport.on_scroll_offset_state(move |s: &mut S, at, tx| {
            tx.live_only();
            if let Some(y) = lens(s).page_scrolled(at.offset[1]) {
                tx.scroll_to_instant(key.clone(), 0.0, y);
            }
        });
    }
    fill(col())
        .key(format!("pref-slider-{name}"))
        .clip_soft(0.0)
        .child(
            // The first page comes with the category and does not slide.
            fill(col()).key("pages").mount_whole().child(
                fill(col())
                    .key(format!("pref-slide-{kind}"))
                    .transition(Transition::move_edge(side).fade_last(0.01))
                    .transition_motion(SUBPAGE_SLIDE, SUBPAGE_SLIDE)
                    .child(viewport.boxxy_scroll_bar(tok)),
            ),
        )
}

#[allow(clippy::too_many_arguments)]
fn category_page<S, L>(
    category: PreferencesCategory,
    state: &PreferencesUiState,
    controls: &PreferencesLiveControls,
    shader_preview: Option<El>,
    kit: &Kit,
    layer: &mut Vec<El>,
    get_controls_opt: Option<L>,
    on_action: impl Fn(&mut S, PreferencesAction) + Clone + 'static,
) -> PrefPage
where
    S: 'static,
    L: for<'a> Fn(&'a mut S) -> &'a mut PreferencesLiveControls + Clone + 'static,
{
    match category {
        PreferencesCategory::Terminal => {
            pages_core::terminal_page(state, controls, kit, layer, get_controls_opt, on_action)
        }
        PreferencesCategory::Themes => {
            if let Some(lens) = get_controls_opt {
                pages_themes::themes_page_with_controls(
                    state, controls, kit, layer, lens, on_action,
                )
            } else {
                pages_themes::themes_page_readonly_controls(state, controls, kit, layer, on_action)
            }
        }
        PreferencesCategory::Shaders => pages_shaders::shaders_page(
            state,
            controls,
            shader_preview,
            kit,
            layer,
            get_controls_opt,
            on_action,
        ),
        PreferencesCategory::Apis => {
            if let Some(lens) = get_controls_opt {
                pages_apis::apis_page_with_controls(state, controls, kit, lens, on_action)
            } else {
                pages_apis::apis_page_readonly_controls(state, controls, kit, on_action)
            }
        }
        PreferencesCategory::Characters => pages_characters::characters_page(
            state,
            controls,
            kit,
            layer,
            get_controls_opt,
            on_action,
        ),
        PreferencesCategory::DesktopIntegrations => {
            pages_agent::integrations_page(state, kit, on_action)
        }
        PreferencesCategory::Mcp => {
            pages_mcp::mcp_page(state, controls, kit, layer, get_controls_opt, on_action)
        }
        PreferencesCategory::Skills => pages_agent::skills_page(state, kit, on_action),
        PreferencesCategory::ClawUi => pages_agent::claw_ui_page(state, kit, on_action),
        PreferencesCategory::Toolbox => {
            pages_toolbox::toolbox_page(state, controls, kit, get_controls_opt, on_action)
        }
        PreferencesCategory::Shortcuts => {
            pages_shortcuts::shortcuts_page(state, controls, kit, get_controls_opt, on_action)
        }
        PreferencesCategory::Advanced => {
            pages_system::advanced_page(state, controls, kit, get_controls_opt, on_action)
        }
        PreferencesCategory::About => pages_about::about_page(state, kit, on_action),
    }
}

/// The categories with at least one row for `query`. Builds every page, so call it when the
/// search changes, not while rendering.
pub(super) fn categories_matching(
    state: &PreferencesUiState,
    query: &SearchQuery,
) -> Vec<PreferencesCategory> {
    type NoLens = fn(&mut ()) -> &mut PreferencesLiveControls;
    let mut state = state.clone();
    state.subpage = PreferencesSubpage::None;
    let kit = build_boxxy_kit("boxxy-dark", false, None, true);
    let controls = PreferencesLiveControls::default();
    PreferencesCategory::ALL
        .into_iter()
        .filter(|&category| {
            let ignore = |(): &mut (), _| {};
            let mut layer = Vec::new();
            let page = category_page::<(), NoLens>(
                category, &state, &controls, None, &kit, &mut layer, None, ignore,
            );
            !page.filter(category.title(), query).is_empty()
        })
        .collect()
}
