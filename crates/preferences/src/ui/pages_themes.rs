//! Preferences Page 2: **Themes** (`Boxxy Official Themes`, `Accent Color` with canonical
//! `ACCENT_PRESETS` + `ColorSwatchPicker` + `Default` reset, `Community Themes` v2 & legacy
//! `.toml` with `🗑` confirmation removal, and a link to the terminal's color scheme). Zero GTK /
//! Adwaita chrome options.

use crate::ui::controls::{
    confirm_modal, pref_card, pref_group_with_desc, pref_group_with_header, pref_icon_button,
    pref_nav_row, pref_row_container, pref_row_labels, pref_segmented_row, pref_switch_row,
};
use crate::ui::page::{PrefPage, PrefRow};
use crate::ui::{
    PendingThemeRemoval, PreferencesAction, PreferencesCategory, PreferencesHostSignal,
    PreferencesLiveControls, PreferencesUiState,
};
use boxxy_core_widgets::{ColorDot, ColorSwatchPicker, TactileButton, TactileTone, labeled_row};
use boxxy_settings::InterfaceStyle;
use boxxy_themes::app_theme::{
    ACCENT_PRESETS, AppThemeColors, builtin_app_themes, system_theme_pair,
};
use boxxy_themes::{BoxxyTokens, boxxy_tokens, parse_rune_color, type_scale};
use rune::{Anim, Color, El, col, el, row, text};
use rune_kit::Kit;

fn build_four_theme_dots(
    key_prefix: &str,
    colors: &AppThemeColors,
    kit: &Kit,
    tok: &BoxxyTokens,
) -> El {
    let [bg, acc, sec, hi] = colors.preview_dots();
    row()
        .items_center()
        .gap(4.0)
        .a11y_hidden()
        .child(
            ColorDot::new(
                format!("{key_prefix}-dot-bg"),
                parse_rune_color(bg, tok.window_bg),
            )
            .size(14.0)
            .build(kit),
        )
        .child(
            ColorDot::new(
                format!("{key_prefix}-dot-acc"),
                parse_rune_color(acc, tok.accent),
            )
            .size(14.0)
            .build(kit),
        )
        .child(
            ColorDot::new(
                format!("{key_prefix}-dot-sec"),
                parse_rune_color(sec, tok.secondary),
            )
            .size(14.0)
            .build(kit),
        )
        .child(
            ColorDot::new(
                format!("{key_prefix}-dot-hi"),
                parse_rune_color(hi, tok.highlight),
            )
            .size(14.0)
            .build(kit),
        )
}

pub(super) fn build_badge_pill(label: &str, secondary_tone: bool, tok: &BoxxyTokens) -> El {
    let (fill, fg) = if secondary_tone {
        (tok.secondary, tok.secondary_fg)
    } else {
        (tok.trough, tok.card_fg)
    };
    el().px(7.0)
        .py(1.5)
        .radius(5.0)
        .fill(fill)
        .border(tok.thin_border, tok.control_border)
        .center()
        .child(
            text(label)
                .shrink()
                .font(type_scale::em(0.78, 700.0))
                .color(fg),
        )
}

#[allow(clippy::too_many_arguments)]
fn build_selectable_theme_row<S: 'static>(
    key: String,
    title: &str,
    badge: (&str, bool),
    subtitle: &str,
    colors: &AppThemeColors,
    is_selected: bool,
    trailing_delete: Option<El>,
    kit: &Kit,
    tok: &BoxxyTokens,
    on_select: impl Fn(&mut S) + 'static,
) -> PrefRow {
    let title_row = row()
        .items_center()
        .gap(8.0)
        .child(
            text(title)
                .shrink()
                .truncate()
                .font(type_scale::BODY)
                .color(tok.card_fg),
        )
        .child(build_badge_pill(badge.0, badge.1, tok));

    let mut text_col = col().grow(1.0).min_w(0.0).gap(3.0).child(title_row);
    if !subtitle.trim().is_empty() {
        text_col = text_col.child(
            text(subtitle)
                .shrink()
                .wrap()
                .font(type_scale::SUBTITLE)
                .color(tok.card_fg.alpha(0.68)),
        );
    }

    let check_el = el().size(18.0, 18.0).center().a11y_hidden().child(
        boxxy_gpa::icon_el("boxxy-object-select-symbolic", 15.0, tok.accent)
            .opacity(if is_selected { 1.0 } else { 0.0 }),
    );

    let dots = build_four_theme_dots(&key, colors, kit, tok);

    let select_hit = row()
        .key(key)
        .role("button")
        .label(title.to_string())
        .focusable(true)
        .grow(1.0)
        .min_w(0.0)
        .min_h(56.0)
        .pl(14.0)
        .pr(if trailing_delete.is_some() { 6.0 } else { 14.0 })
        .py(10.0)
        .gap(12.0)
        .items_center()
        .justify_between()
        .fill(Color::TRANSPARENT)
        .hover_fill(tok.window_bg)
        .hover_motion(Anim::INSTANT, Anim::INSTANT)
        .on_press(on_select)
        .child(text_col)
        .child(row().items_center().gap(8.0).child(dots).child(check_el));

    let el = if let Some(del_btn) = trailing_delete {
        row()
            .w_full()
            .items_center()
            .pr(10.0)
            .gap(4.0)
            .child(select_hit)
            .child(del_btn)
    } else {
        select_hit.w_full()
    };
    PrefRow::labeled(el, title, Some(subtitle)).keywords(badge.0)
}

/// Renders Page 2: **Themes** and pushes open anchored color-picker popovers into `layer`.
#[must_use]
pub fn themes_page_with_controls<S: 'static>(
    state: &PreferencesUiState,
    controls: &PreferencesLiveControls,
    kit: &Kit,
    layer: &mut Vec<El>,
    get_controls_mut: impl for<'a> Fn(&'a mut S) -> &'a mut PreferencesLiveControls + Clone + 'static,
    on_action: impl Fn(&mut S, PreferencesAction) + Clone + 'static,
) -> PrefPage {
    themes_page_inner(
        state,
        controls,
        kit,
        layer,
        Some(get_controls_mut),
        on_action,
    )
}

#[must_use]
pub(super) fn themes_page_readonly_controls<S: 'static>(
    state: &PreferencesUiState,
    controls: &PreferencesLiveControls,
    kit: &Kit,
    layer: &mut Vec<El>,
    on_action: impl Fn(&mut S, PreferencesAction) + Clone + 'static,
) -> PrefPage {
    type NoLens<S> = fn(&mut S) -> &mut PreferencesLiveControls;
    themes_page_inner::<S, NoLens<S>>(state, controls, kit, layer, None, on_action)
}

#[allow(clippy::too_many_lines)]
fn themes_page_inner<S, L>(
    state: &PreferencesUiState,
    controls: &PreferencesLiveControls,
    kit: &Kit,
    layer: &mut Vec<El>,
    get_controls_opt: Option<L>,
    on_action: impl Fn(&mut S, PreferencesAction) + Clone + 'static,
) -> PrefPage
where
    S: 'static,
    L: for<'a> Fn(&'a mut S) -> &'a mut PreferencesLiveControls + Clone + 'static,
{
    let tok = boxxy_tokens(kit);
    let s = &state.settings;

    // ── 1. Boxxy Official Themes Group ────────────────────────────────────────
    let mut official_rows = Vec::new();
    for theme in builtin_app_themes() {
        let is_selected = !s.follow_system_scheme && s.app_theme_id.eq_ignore_ascii_case(&theme.id);
        let mode_badge = if theme.is_dark { "Dark" } else { "Light" };
        let theme_id = theme.id.clone();
        let row_key = format!("pref-theme-{}", theme.id);
        let on_sel = on_action.clone();

        official_rows.push(build_selectable_theme_row(
            row_key,
            &theme.name,
            (mode_badge, false),
            &theme.description,
            &theme.colors,
            is_selected,
            None,
            kit,
            &tok,
            move |st: &mut S| {
                on_sel(st, PreferencesAction::SelectAppTheme(theme_id.clone()));
            },
        ));
    }

    let (dark, light) = system_theme_pair(&s.app_theme_id, &state.community_themes)
        .map_or(("Boxxy Dark", "Boxxy Light"), |[dark, light]| {
            (&dark.name, &light.name)
        });
    let follow_subtitle = format!("Automatically switch between {dark} and {light}");
    let on_follow = on_action.clone();
    official_rows.push(
        pref_switch_row(
            "pref-follow-system-scheme",
            "Follow System Dark/Light",
            Some(&follow_subtitle),
            s.follow_system_scheme,
            kit,
            move |st: &mut S| on_follow(st, PreferencesAction::ToggleFollowSystemScheme),
        )
        .keywords("automatic light dark mode"),
    );

    let official = pref_group_with_desc(
        "Boxxy Official Themes",
        Some("Boxxy's own playful themes, with tactile, soft or glass controls."),
        official_rows,
    );

    // ── Controls style, for every theme ───────────────────────────────────────
    let styles = [
        ("From Theme", InterfaceStyle::Theme),
        ("Tactile", InterfaceStyle::Tactile),
        ("Soft", InterfaceStyle::Soft),
        ("Glass", InterfaceStyle::Glass),
    ];
    let on_style = on_action.clone();
    let style = pref_card(
        "pref-boxed-interface-style",
        vec![
            pref_segmented_row(
                "pref-interface-style",
                "Style",
                Some(
                    "Tactile has ink outlines and hard shadows. Soft has thin outlines and gentle shadows. Glass lets what is behind shine through.",
                ),
                &styles.map(|(label, style)| (label, s.interface_style == style)),
                kit,
                move |st: &mut S, idx| {
                    on_style(st, PreferencesAction::SetInterfaceStyle(styles[idx].1));
                },
            )
            .keywords("borders shadows flat look appearance blur transparent translucent"),
        ],
    );

    // ── 2. Accent Color Group ─────────────────────────────────────────────────
    let active_base_theme = state.resolve_active_base_theme(tok.is_dark);
    let accent_subtitle = match s.custom_accent_color {
        Some(ref custom_hex) => format!("Custom ({custom_hex})"),
        None => format!(
            "{} default ({})",
            active_base_theme.name, active_base_theme.colors.accent
        ),
    };

    let mut accent_controls = row().items_center().gap(6.0);
    for (idx, &(preset_name, preset_hex)) in ACCENT_PRESETS.iter().enumerate() {
        let selected = s
            .custom_accent_color
            .as_deref()
            .is_some_and(|c| c.eq_ignore_ascii_case(preset_hex));
        let hex_owned = preset_hex.to_string();
        let on_pick = on_action.clone();
        let color = parse_rune_color(preset_hex, tok.accent);
        accent_controls = accent_controls.child(
            ColorDot::new(format!("pref-accent-preset-{idx}"), color)
                .size(18.0)
                .selected(selected)
                .a11y_label(preset_name)
                .build(kit)
                .on_press(move |st: &mut S| {
                    on_pick(
                        st,
                        PreferencesAction::SetCustomAccent(Some(hex_owned.clone())),
                    );
                }),
        );
    }

    if let Some(ref get_controls_mut) = get_controls_opt {
        let get_picker_mut = get_controls_mut.clone();
        let on_live_accent = on_action.clone();
        let on_commit_accent = on_action.clone();
        let custom_picker = ColorSwatchPicker::new(
            "pref-accent-custom-picker",
            &controls.accent_picker,
            move |st: &mut S| &mut get_picker_mut(st).accent_picker,
        )
        .label("Pick a custom accent color")
        .preset_pairs(ACCENT_PRESETS)
        .active(s.custom_accent_color.is_some())
        .on_change(move |st: &mut S, hex_code, _| {
            on_live_accent(st, PreferencesAction::SetCustomAccent(Some(hex_code)));
        })
        .on_commit(move |st: &mut S, hex_code, _| {
            on_commit_accent(st, PreferencesAction::SetCustomAccent(Some(hex_code)));
        })
        .build(kit, layer);
        accent_controls = accent_controls.child(custom_picker);
    }

    let on_reset_acc = on_action.clone();
    let is_default_accent = s.custom_accent_color.is_none();
    accent_controls = accent_controls.child(
        TactileButton::new("pref-accent-reset", "Default")
            .disabled(is_default_accent)
            .a11y_label("Use the active theme's built-in accent color")
            .build(kit)
            .on_press(move |st: &mut S| {
                on_reset_acc(st, PreferencesAction::SetCustomAccent(None));
            }),
    );

    let accent_row = PrefRow::labeled(
        pref_row_container(
            labeled_row(
                pref_row_labels("Accent Color", Some(&accent_subtitle), kit),
                accent_controls,
            )
            .key("pref-accent-row"),
        ),
        "Accent Color",
        Some(&accent_subtitle),
    );
    let accent = pref_group_with_desc(
        "Accent Color",
        Some("Override the highlight color for active buttons, switches, and sidebar pills."),
        vec![accent_row],
    );

    // ── 3. Community Themes Group ─────────────────────────────────────────────
    let on_open_themes_hdr = on_action.clone();
    let on_browse_themes_hdr = on_action.clone();
    let community_header_actions = row()
        .items_center()
        .gap(6.0)
        .child(
            TactileButton::new("pref-open-themes-folder", "")
                .icon("boxxy-folder-open-symbolic")
                .a11y_label("Open Themes Folder")
                .build(kit)
                .on_press(move |st: &mut S| {
                    on_open_themes_hdr(
                        st,
                        PreferencesAction::HostSignal(PreferencesHostSignal::OpenThemesFolder),
                    );
                }),
        )
        .child(
            TactileButton::new("pref-browse-themes-store", "Browse Store…")
                .icon("boxxy-up-arrow-in-a-star-symbolic")
                .tone(TactileTone::Highlight)
                .build(kit)
                .on_press(move |st: &mut S| {
                    on_browse_themes_hdr(
                        st,
                        PreferencesAction::HostSignal(PreferencesHostSignal::OpenStoreThemes),
                    );
                }),
        );

    let mut community_rows = Vec::new();
    if state.community_themes.is_empty() {
        let on_empty_open = on_action.clone();
        community_rows.push(
            PrefRow::new(el().key("pref-community-themes-empty")
                .role("button")
                .label("No community themes installed")
                .focusable(true)
                .w_full()
                .min_h(56.0)
                .px(14.0)
                .py(10.0)
                .items_center()
                .fill(Color::TRANSPARENT)
                .hover_fill(tok.window_bg)
                .hover_motion(Anim::INSTANT, Anim::INSTANT)
                .on_press(move |st: &mut S| {
                    on_empty_open(
                        st,
                        PreferencesAction::HostSignal(PreferencesHostSignal::OpenThemesFolder),
                    );
                })
                .child(
                    labeled_row(pref_row_labels(
                            "No community themes installed",
                            Some("No community themes installed — Browse Boxxy Store or open themes folder"),
                            kit,
                        ), boxxy_gpa::icon_el(
                            "boxxy-plus-symbolic",
                            14.0,
                            tok.card_fg.alpha(0.70),
                        )),
                ), "No community themes installed Browse Boxxy Store or open themes folder"),
        );
    } else {
        for def in &state.community_themes {
            let is_selected = state.is_theme_in_use(&def.id);
            let (badge_label, is_secondary_pill) = def.version.as_deref().map_or_else(
                || ("Local".to_string(), false),
                |ver| (format!("v{}", ver.trim_start_matches('v')), true),
            );
            let by_author = format!("by {}", def.author);
            let subtitle = if def.description.trim().is_empty() {
                by_author
            } else {
                format!("{} · {by_author}", def.description.trim())
            };

            let slug_del = def.id.clone();
            let name_del = def.name.clone();
            let was_dark = def.is_dark;
            let on_del = on_action.clone();
            let delete_btn = pref_icon_button(
                &format!("pref-remove-community-theme-{}", def.id),
                "boxxy-user-trash-symbolic",
                &format!("Remove {}", def.name),
                true,
                kit,
            )
            .on_press(move |st: &mut S| {
                on_del(
                    st,
                    PreferencesAction::PromptRemoveCommunityTheme {
                        slug: slug_del.clone(),
                        name: name_del.clone(),
                        was_dark,
                    },
                );
            });

            let slug_sel = def.id.clone();
            let on_sel = on_action.clone();
            community_rows.push(build_selectable_theme_row(
                format!("pref-community-theme-{}", def.id),
                &def.name,
                (&badge_label, is_secondary_pill),
                &subtitle,
                &def.colors,
                is_selected,
                Some(delete_btn),
                kit,
                &tok,
                move |st: &mut S| {
                    on_sel(st, PreferencesAction::SelectAppTheme(slug_sel.clone()));
                },
            ));
        }
    }

    let community = pref_group_with_header(
        "Community Themes",
        Some(
            "Themes v2 packages installed from Boxxy Store or custom TOML themes in your configuration directory.",
        ),
        Some(community_header_actions),
        community_rows,
    );

    // ── 4. Link to the terminal's own colors ─────────────────────────────────
    let on_terminal = on_action;
    let terminal_colors_link = pref_card(
        "pref-boxed-terminal-colors-link",
        vec![
            pref_nav_row(
                "pref-themes-terminal-colors-link",
                "Terminal Color Scheme",
                Some("Terminal panes have their own colors. Pick them in Terminal preferences."),
                kit,
                move |st: &mut S| {
                    on_terminal(
                        st,
                        PreferencesAction::SelectCategory(PreferencesCategory::Terminal),
                    );
                },
            )
            .keywords("ansi palette"),
        ],
    );

    PrefPage::new(22.0)
        .child(official)
        .child(style)
        .child(accent)
        .child(community)
        .child(terminal_colors_link)
}

/// Renders the neo-brutalist confirmation modal when removing a community theme.
#[must_use]
pub fn remove_community_theme_modal_view<S: 'static>(
    pending: &PendingThemeRemoval,
    is_active_theme: bool,
    kit: &Kit,
    on_action: impl Fn(&mut S, PreferencesAction) + Clone + 'static,
) -> El {
    let fallback_name = if pending.was_dark {
        "Boxxy Dark"
    } else {
        "Boxxy Light"
    };
    let body = if is_active_theme {
        format!(
            "{} is currently your active Boxxy theme. Removing it will delete the theme package from your themes folder and switch back to {fallback_name}.",
            pending.name
        )
    } else {
        format!("Remove {} from your local themes folder?", pending.name)
    };

    confirm_modal(
        "pref-confirm-remove-theme",
        &format!("Remove {}?", pending.name),
        &body,
        "Remove",
        PreferencesAction::CancelRemoveCommunityTheme,
        PreferencesAction::ConfirmRemoveCommunityTheme,
        kit,
        on_action,
    )
}
