//! Preferences Page 1: Terminal.

use crate::ui::controls::{
    color_well, pref_action_row, pref_color_switch_row, pref_combo_row, pref_control_row,
    pref_group, pref_group_with_desc, pref_row_container, pref_row_labels, pref_segmented_row,
    pref_slider_row, pref_stepper_row, pref_switch_row,
};
use crate::ui::page::{PrefPage, PrefRow};
use crate::ui::terminal_colors::terminal_colors_group;
use crate::ui::{
    PreferencesAction, PreferencesHostSignal, PreferencesLiveControls, PreferencesUiState,
};
use boxxy_core_widgets::{
    BoxxySelect, ColorSwatchPicker, Placement, SelectOption, TactileButton, TactileTone,
    labeled_row,
};
use boxxy_settings::{CursorShape, ImagePreviewTrigger, PaneMoveHandleMode};
use boxxy_themes::{boxxy_tokens, parse_rune_color};
use rune::{Anim, Color, El, el, row};
use rune_kit::Kit;

/// Page 1: Terminal (Appearance, Terminal Colors, Terminal, Cursor, Layout, Previews) — 1:1 parity with `preferences.ui`.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn terminal_page<S, L>(
    state: &PreferencesUiState,
    controls: &PreferencesLiveControls,
    kit: &Kit,
    layer: &mut Vec<El>,
    get_controls: Option<L>,
    on_action: impl Fn(&mut S, PreferencesAction) + Clone + 'static,
) -> PrefPage
where
    S: 'static,
    L: for<'a> Fn(&'a mut S) -> &'a mut PreferencesLiveControls + Clone + 'static,
{
    let tok = boxxy_tokens(kit);
    let s = &state.settings;

    // 1. Appearance Group
    let font_label = format!("{} {}", s.font_name, s.font_size);
    let on_font = on_action.clone();
    let font_row = pref_action_row(
        "pref-font-btn",
        "Font",
        Some("Family and size"),
        &font_label,
        TactileTone::Default,
        kit,
        move |st: &mut S| {
            on_font(st, PreferencesAction::OpenFontChooser);
        },
    )
    .keywords("typeface text monospace");

    let bg_subtitle = s
        .background_image_path
        .as_deref()
        .and_then(|p| std::path::Path::new(p).file_name().and_then(|f| f.to_str()))
        .unwrap_or("No background image selected");
    let has_bg = s.background_image_path.is_some();
    let on_clear_bg = on_action.clone();
    let on_browse_bg = on_action.clone();
    let mut clear_bg_btn = el()
        .key("pref-bg-image-clear")
        .role("button")
        .label("Clear Background Image")
        .focusable(has_bg)
        .size(28.0, 28.0)
        .items_center()
        .justify_center()
        .radius(9999.0)
        .fill(Color::TRANSPARENT)
        .hover_motion(Anim::INSTANT, Anim::INSTANT)
        .child(boxxy_gpa::icon_el(
            "boxxy-edit-clear-symbolic",
            14.0,
            tok.card_fg.alpha(if has_bg { 0.80 } else { 0.30 }),
        ));
    if has_bg {
        clear_bg_btn = clear_bg_btn
            .hover_fill(tok.window_bg)
            .on_press(move |st: &mut S| on_clear_bg(st, PreferencesAction::ClearBackgroundImage));
    }

    let bg_image_row = PrefRow::labeled(
        pref_row_container(labeled_row(
            pref_row_labels("Background Image", Some(bg_subtitle), kit),
            row().items_center().gap(6.0).child(clear_bg_btn).child(
                TactileButton::new("pref-bg-image-browse", "Browse...")
                    .build(kit)
                    .on_press(move |st: &mut S| {
                        on_browse_bg(
                            st,
                            PreferencesAction::HostSignal(
                                PreferencesHostSignal::BrowseBackgroundImage,
                            ),
                        );
                    }),
            ),
        )),
        "Background Image",
        Some("wallpaper picture photo"),
    );

    let on_tint = on_action.clone();
    let tint_row = pref_slider_row(
        "pref-opacity",
        "Background Tint",
        Some("Mix theme color over the background"),
        s.opacity,
        kit,
        move |st: &mut S, pct, done| {
            on_tint(
                st,
                if done {
                    PreferencesAction::SetOpacityPct(pct)
                } else {
                    PreferencesAction::PreviewOpacityPct(pct)
                },
            );
        },
    )
    .keywords("opacity transparency transparent translucent");

    let on_glass = on_action.clone();
    let frosted_row = pref_switch_row(
        "pref-frosted-glass",
        "Frosted Glass",
        Some("Blur content behind translucent terminal (requires GNOME 51+ or Wayland blur)"),
        s.frosted_glass,
        kit,
        move |st: &mut S| on_glass(st, PreferencesAction::ToggleFrostedGlass),
    )
    .keywords("transparency translucency");

    let on_colored_tabs = on_action.clone();
    let colored_tabs_row = pref_switch_row(
        "pref-colored-tabs",
        "New Tab in Random Color",
        Some("Assign a random color to new terminal tabs automatically"),
        s.colored_tabs,
        kit,
        move |st: &mut S| on_colored_tabs(st, PreferencesAction::ToggleColoredTabs),
    )
    .keywords("colored tabs auto colour");

    let appearance = pref_group(
        "Appearance",
        vec![
            font_row,
            bg_image_row,
            tint_row,
            frosted_row,
            colored_tabs_row,
        ],
    );

    // 2. Terminal Colors Group
    let colors = terminal_colors_group(&s.theme, kit, on_action.clone());

    // 3. Terminal Group
    let on_pad_d = on_action.clone();
    let on_pad_i = on_action.clone();
    let on_ls_d = on_action.clone();
    let on_ls_i = on_action.clone();
    let on_cs_d = on_action.clone();
    let on_cs_i = on_action.clone();
    let on_cwd = on_action.clone();
    let terminal_group = pref_group(
        "Terminal",
        vec![
            pref_stepper_row(
                "pref-padding",
                "Padding",
                Some("px"),
                format!("{}", s.padding),
                kit,
                move |st: &mut S| on_pad_d(st, PreferencesAction::StepPadding(-2)),
                move |st: &mut S| on_pad_i(st, PreferencesAction::StepPadding(2)),
            )
            .keywords("margin inset"),
            pref_stepper_row(
                "pref-line-spacing",
                "Line Spacing",
                None,
                format!("{:.2}", s.cell_height_scale),
                kit,
                move |st: &mut S| on_ls_d(st, PreferencesAction::StepLineSpacing(-10)),
                move |st: &mut S| on_ls_i(st, PreferencesAction::StepLineSpacing(10)),
            )
            .keywords("cell height row"),
            pref_stepper_row(
                "pref-col-spacing",
                "Column Spacing",
                None,
                format!("{:.2}", s.cell_width_scale),
                kit,
                move |st: &mut S| on_cs_d(st, PreferencesAction::StepColumnSpacing(-10)),
                move |st: &mut S| on_cs_i(st, PreferencesAction::StepColumnSpacing(10)),
            )
            .keywords("cell width letter"),
            pref_switch_row(
                "pref-preserve-cwd",
                "Preserve Working Directory",
                Some("New tabs open in the active tab's directory"),
                s.preserve_working_dir,
                kit,
                move |st: &mut S| on_cwd(st, PreferencesAction::TogglePreserveWorkingDir),
            )
            .keywords("cwd folder path"),
        ],
    );

    // 4. Cursor Group
    let on_cursor_shape = on_action.clone();
    let on_cursor_color = on_action.clone();
    let on_blink = on_action.clone();
    let on_mouse = on_action.clone();
    let cursor_swatch = if let Some(lens) = get_controls.clone() {
        let (on_drag, on_set) = (on_action.clone(), on_action.clone());
        ColorSwatchPicker::new(
            "pref-cursor-color-picker",
            &controls.cursor_picker,
            move |st: &mut S| &mut lens(st).cursor_picker,
        )
        .label("Cursor Color")
        .placement(Placement::BottomStart)
        .disabled(!s.cursor_color_override)
        .on_change(move |st: &mut S, hex, _| {
            on_drag(st, PreferencesAction::PreviewCursorColor(hex));
        })
        .on_commit(move |st: &mut S, hex, _| on_set(st, PreferencesAction::SetCursorColor(hex)))
        .build(kit, layer)
    } else {
        color_well(parse_rune_color(&s.cursor_color, tok.accent), kit)
    };
    let shape_label = s.cursor_shape.to_string();
    let shape_row = if let Some(lens) = get_controls.clone() {
        let shapes = [
            CursorShape::Block,
            CursorShape::IBeam,
            CursorShape::Underline,
        ];
        let select = BoxxySelect::options(
            "pref-cursor-shape",
            shapes.map(|shape| SelectOption::new(shape.to_string(), shape.to_string())),
        )
        .label("Cursor Shape")
        .flat()
        .current(Some(&shape_label))
        .placement(Placement::BottomEnd)
        .open_state(&controls.cursor_shape_select, move |st: &mut S| {
            &mut lens(st).cursor_shape_select
        })
        .on_choose(move |st: &mut S, id, _| {
            if let Some(shape) = shapes.into_iter().find(|shape| shape.to_string() == id) {
                on_cursor_shape(st, PreferencesAction::SetCursorShape(shape));
            }
        })
        .build(kit, layer);
        pref_control_row("Shape", None, select, kit)
    } else {
        pref_combo_row(
            "pref-cursor-shape",
            "Shape",
            None,
            &shape_label,
            kit,
            move |st: &mut S| on_cursor_shape(st, PreferencesAction::CycleCursorShape),
        )
    };
    let cursor = pref_group(
        "Cursor",
        vec![
            shape_row.keywords("cursor block beam underline caret"),
            pref_color_switch_row(
                "pref-cursor-color",
                "Custom Color",
                cursor_swatch,
                s.cursor_color_override,
                kit,
                move |st: &mut S| on_cursor_color(st, PreferencesAction::ToggleCursorColorOverride),
            )
            .keywords("cursor color colour caret"),
            pref_switch_row(
                "pref-cursor-blink",
                "Blinking Cursor",
                Some("Cursor fades in and out when focused."),
                s.cursor_blinking,
                kit,
                move |st: &mut S| on_blink(st, PreferencesAction::ToggleCursorBlinking),
            )
            .keywords("caret flashing"),
            pref_switch_row(
                "pref-mouse-autohide",
                "Hide Mouse When Typing",
                Some("Hide the mouse pointer while typing and restore it on movement"),
                s.mouse_autohide,
                kit,
                move |st: &mut S| on_mouse(st, PreferencesAction::ToggleMouseAutohide),
            )
            .keywords("cursor pointer autohide"),
        ],
    );

    // 5. Layout Group
    let on_prog = on_action.clone();
    let on_sb = on_action.clone();
    let on_inv = on_action.clone();
    let on_dim = on_action.clone();
    let on_handle = on_action.clone();
    let on_smart = on_action.clone();
    let on_hide_hb = on_action.clone();
    let layout = pref_group(
        "Layout",
        vec![
            pref_switch_row(
                "pref-progress-bar",
                "Show Progress Bars",
                Some("Show a visual progress bar for OSC 9;4 sequences (e.g. flatpak, cargo)"),
                s.enable_progress_bar,
                kit,
                move |st: &mut S| on_prog(st, PreferencesAction::ToggleProgressBar),
            )
.keywords("osc 9 4"),
            pref_switch_row(
                "pref-hide-scrollbars",
                "Hide Scrollbars",
                Some("Do not show vertical scrollbars in terminal panes"),
                s.hide_scrollbars,
                kit,
                move |st: &mut S| on_sb(st, PreferencesAction::ToggleHideScrollbars),
            )
.keywords("scroll bar"),
            pref_switch_row(
                "pref-invert-scroll",
                "Invert Scroll Direction",
                Some("Reverse the direction of mouse wheel scrolling"),
                s.invert_scroll,
                kit,
                move |st: &mut S| on_inv(st, PreferencesAction::ToggleInvertScroll),
            )
.keywords("natural scrolling wheel"),
            pref_switch_row(
                "pref-dim-inactive",
                "Dim Inactive Panes",
                Some("Dim inactive terminal splits slightly"),
                s.dim_inactive_panes,
                kit,
                move |st: &mut S| on_dim(st, PreferencesAction::ToggleDimInactivePanes),
            )
.keywords("splits unfocused tint fade"),
            pref_segmented_row(
                "pref-pane-handle",
                "Display Move Handle",
                Some(
                    "Always shows the top drag handle on hover, Split Panes shows it only when split, Never hides it.",
                ),
                &[
                    ("Always", s.pane_move_handle == PaneMoveHandleMode::Always),
                    (
                        "Split Panes",
                        s.pane_move_handle == PaneMoveHandleMode::SplitPanesOnly,
                    ),
                    ("Never", s.pane_move_handle == PaneMoveHandleMode::Never),
                ],
                kit,
                move |st: &mut S, idx| {
                    let mode = match idx {
                        0 => PaneMoveHandleMode::Always,
                        2 => PaneMoveHandleMode::Never,
                        _ => PaneMoveHandleMode::SplitPanesOnly,
                    };
                    on_handle(st, PreferencesAction::SetPaneMoveHandle(mode));
                },
            )
.keywords("handler drag bar rearrange move splits"),
            pref_switch_row(
                "pref-smart-tab",
                "Smart Tab Naming",
                Some("Show concise directory or command names in tabs and the full path on hover"),
                s.smart_tab_naming,
                kit,
                move |st: &mut S| on_smart(st, PreferencesAction::ToggleSmartTabNaming),
            )
.keywords("basename title rename"),
            pref_switch_row(
                "pref-hide-headerbar",
                "Hide Header Bar",
                Some(
                    "Maximize terminal space; reach tabs and the sidebar from the right-click menu or with shortcuts",
                ),
                s.hide_headerbar,
                kit,
                move |st: &mut S| on_hide_hb(st, PreferencesAction::ToggleHideHeaderbar),
            )
.keywords("headerbar headerbarless headerless chromeless titlebar minimal zen"),
        ]);

    // 6. Previews Group
    let on_prev = on_action.clone();
    let on_pw_d = on_action.clone();
    let on_pw_i = on_action.clone();
    let on_ph_d = on_action.clone();
    let on_ph_i = on_action;
    let preview_sub = Some("When to display a small preview popup for image hyperlinks.");
    let preview_label = s.image_preview_trigger.to_string();
    let preview_row = if let Some(lens) = get_controls {
        let triggers = [
            ImagePreviewTrigger::None,
            ImagePreviewTrigger::Click,
            ImagePreviewTrigger::Hover,
        ];
        let select = BoxxySelect::options(
            "pref-img-preview",
            triggers.map(|trigger| SelectOption::new(trigger.to_string(), trigger.to_string())),
        )
        .label("Image Previews")
        .flat()
        .current(Some(&preview_label))
        .placement(Placement::BottomEnd)
        .open_state(&controls.image_preview_select, move |st: &mut S| {
            &mut lens(st).image_preview_select
        })
        .on_choose(move |st: &mut S, id, _| {
            if let Some(trigger) = triggers.into_iter().find(|t| t.to_string() == id) {
                on_prev(st, PreferencesAction::SetImagePreviewTrigger(trigger));
            }
        })
        .build(kit, layer);
        pref_control_row("Image Previews", preview_sub, select, kit)
    } else {
        pref_combo_row(
            "pref-img-preview",
            "Image Previews",
            preview_sub,
            &preview_label,
            kit,
            move |st: &mut S| on_prev(st, PreferencesAction::CycleImagePreviewTrigger),
        )
    };
    let previews = pref_group_with_desc(
        "Previews",
        Some(
            "Ensure your CLI tools (like eza or ls) use --hyperlink=auto for the best experience with path copying and image previews.",
        ),
        vec![
            preview_row.keywords("picture thumbnail popup osc 8"),
            pref_stepper_row(
                "pref-preview-max-width",
                "Maximum Width",
                Some("px"),
                format!("{}", s.preview_max_width),
                kit,
                move |st: &mut S| on_pw_d(st, PreferencesAction::StepPreviewMaxWidth(-10)),
                move |st: &mut S| on_pw_i(st, PreferencesAction::StepPreviewMaxWidth(10)),
            )
            .keywords("image preview popup size"),
            pref_stepper_row(
                "pref-preview-max-height",
                "Maximum Height",
                Some("px"),
                format!("{}", s.preview_max_height),
                kit,
                move |st: &mut S| on_ph_d(st, PreferencesAction::StepPreviewMaxHeight(-10)),
                move |st: &mut S| on_ph_i(st, PreferencesAction::StepPreviewMaxHeight(10)),
            )
            .keywords("image preview popup size"),
        ],
    );

    PrefPage::new(22.0)
        .child(appearance)
        .child(colors)
        .child(terminal_group)
        .child(cursor)
        .child(layout)
        .child(previews)
}
