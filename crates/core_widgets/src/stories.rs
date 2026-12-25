//! Distributed `rune-register` `--playground` story registry for Boxxy's core widgets plus a
//! unified dark/light [`widget_gallery_view`] for headless `--snap` verification.

#![deny(unsafe_code)]

use boxxy_themes::{
    ThemeStyle, boxxy_tokens, build_boxxy_kit, build_boxxy_kit_styled, parse_rune_color, type_scale,
};
use rune::{Cx, El, Playground, Story, TextEdit, col, row, text};
use rune_kit::{ComboboxOption, ComboboxState, SelectOption, SelectState, root};
use rune_register::{collect, register, slice};

use crate::autocomplete::{AutocompleteItem, AutocompletePopover, AutocompleteState};
use crate::avatar::EditableAvatar;
use crate::avatar_crop::{AvatarCropDialog, AvatarCropState};
use crate::color_picker::{ColorSwatchPicker, ColorSwatchPickerState};
use crate::dropdown::{BoxxyFilterDropdown, BoxxySelect};
use crate::entry_row::{BoxedEntryRow, BoxedPasswordRow, PasswordFieldState};
use crate::portrait::{PortraitBanner, SidebarPortraitFrame};
use crate::tactile::{
    BoxedList, BoxedRow, ColorDot, LinkedStrip, PillCtaButton, TactileButton, TactileTone,
};
use crate::theme_preview::ThemeMiniPreview;

/// A registered playground story installer contributed via [`rune_register::register!`].
#[derive(Clone, Copy)]
pub struct CoreStoryEntry {
    pub name: &'static str,
    pub install: fn(Playground<()>) -> Playground<()>,
}

slice!(pub CORE_STORIES: CoreStoryEntry);

struct SelectStoryState {
    select: SelectState,
    current: String,
}

impl Default for SelectStoryState {
    fn default() -> Self {
        Self {
            select: SelectState::default(),
            current: "high".to_string(),
        }
    }
}

struct FilterDropdownStoryState {
    combo: ComboboxState,
    current: String,
    options: Vec<ComboboxOption>,
}

impl Default for FilterDropdownStoryState {
    fn default() -> Self {
        let options = boxxy_themes::list_palettes()
            .into_iter()
            .map(|p| ComboboxOption::new(p.id, p.name))
            .collect();
        Self {
            combo: ComboboxState::default(),
            current: "dracula".to_string(),
            options,
        }
    }
}

struct EntryRowsStoryState {
    url: TextEdit,
    secret: PasswordFieldState,
}

impl Default for EntryRowsStoryState {
    fn default() -> Self {
        Self {
            url: TextEdit::new("http://127.0.0.1:11434"),
            secret: PasswordFieldState::new("sk-boxxy-live-secret-token"),
        }
    }
}

/// Registers all distributed core widget stories onto `playground` (for any app state `S`).
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn install_core_stories<S: 'static>(mut pg: Playground<S>) -> Playground<S> {
    pg = pg
        .story(Story::new(
            "Core/TactileButton",
            || false,
            |selected: &bool, _cx: &mut Cx<bool>| {
                let kit = build_boxxy_kit("boxxy-dark", false, None, true);
                row()
                    .gap(10.0)
                    .items_center()
                    .child(
                        TactileButton::new("btn-def", "Default")
                            .selected(*selected)
                            .build(&kit)
                            .on_press(|s: &mut bool| *s = !*s),
                    )
                    .child(
                        TactileButton::new("btn-sug", "Suggested")
                            .tone(TactileTone::Suggested)
                            .build(&kit),
                    )
                    .child(
                        TactileButton::new("btn-sec", "Secondary")
                            .tone(TactileTone::Secondary)
                            .build(&kit),
                    )
                    .child(
                        TactileButton::new("btn-hi", "Highlight")
                            .tone(TactileTone::Highlight)
                            .build(&kit),
                    )
                    .child(
                        TactileButton::new("btn-del", "Delete")
                            .tone(TactileTone::Destructive)
                            .compact_btn()
                            .build(&kit),
                    )
                    .child(
                        TactileButton::header_icon(
                            "btn-hdr",
                            "boxxy-settings-symbolic",
                            "Settings",
                        )
                        .build(&kit),
                    )
            },
        ))
        .story(Story::new(
            "Core/PillCtaButton",
            || (),
            |(): &(), _cx: &mut Cx<()>| {
                let kit = build_boxxy_kit("boxxy-dark", false, None, true);
                row()
                    .gap(12.0)
                    .items_center()
                    .child(
                        PillCtaButton::new("cta-done", "Done")
                            .tone(TactileTone::Suggested)
                            .build(&kit),
                    )
                    .child(
                        PillCtaButton::new("cta-store", "Boxxy Store")
                            .icon("boxxy-3d-box")
                            .tone(TactileTone::Highlight)
                            .build(&kit),
                    )
                    .child(
                        PillCtaButton::new("cta-cancel", "Cancel")
                            .tone(TactileTone::Default)
                            .build(&kit),
                    )
            },
        ))
        .story(Story::new(
            "Core/LinkedStrip",
            || 0usize,
            |active: &usize, _cx: &mut Cx<usize>| {
                let kit = build_boxxy_kit("boxxy-dark", false, None, true);
                LinkedStrip::new("strip")
                    .button_segment(
                        "seg-copy",
                        "Copy",
                        Some("boxxy-edit-copy-symbolic"),
                        *active == 0,
                        &kit,
                    )
                    .button_segment("seg-link", "Copy Link", None, *active == 1, &kit)
                    .button_segment(
                        "seg-split",
                        "Split",
                        Some("boxxy-split-horizontal-symbolic"),
                        *active == 2,
                        &kit,
                    )
                    .build(&kit)
            },
        ))
        .story(Story::new(
            "Core/BoxedList",
            || (),
            |(): &(), _cx: &mut Cx<()>| {
                let kit = build_boxxy_kit("boxxy-dark", false, None, true);
                col().w(380.0).child(
                    BoxedList::new("prefs-list")
                        .row(
                            BoxedRow::new("row-1", "Smart Tab Naming")
                                .subtitle("Disambiguate duplicate directories automatically")
                                .trailing(
                                    TactileButton::new("row-1-btn", "On")
                                        .tone(TactileTone::Suggested)
                                        .compact_btn()
                                        .build(&kit),
                                )
                                .build(&kit),
                        )
                        .row(
                            BoxedRow::new("row-2", "Open Themes Folder")
                                .subtitle("Load Themes v2 packages from disk")
                                .activatable(true)
                                .build(&kit),
                        )
                        .build(&kit),
                )
            },
        ))
        .story(Story::new(
            "Core/BoxxySelect",
            SelectStoryState::default,
            |st: &SelectStoryState, _cx: &mut Cx<SelectStoryState>| {
                let kit = build_boxxy_kit("boxxy-dark", false, None, true);
                let mut layer = Vec::new();
                let opts = [
                    SelectOption::new("low", "Low Thinking"),
                    SelectOption::new("medium", "Medium Thinking"),
                    SelectOption::new("high", "High Thinking"),
                ];
                let trigger = BoxxySelect::options("story-select", opts)
                    .label("Thinking Level")
                    .current(Some(&st.current))
                    .open_state(&st.select, |s: &mut SelectStoryState| &mut s.select)
                    .on_choose(|s: &mut SelectStoryState, id, _| s.current = id.to_string())
                    .width(220.0)
                    .build(&kit, &mut layer);
                root(col().padding(20.0).child(trigger), layer)
            },
        ))
        .story(Story::new(
            "Core/BoxxyFilterDropdown",
            FilterDropdownStoryState::default,
            |st: &FilterDropdownStoryState, _cx: &mut Cx<FilterDropdownStoryState>| {
                let kit = build_boxxy_kit("boxxy-dark", false, None, true);
                let mut layer = Vec::new();
                let trigger = BoxxyFilterDropdown::new(
                    "story-filter-dd",
                    &st.combo,
                    &st.options,
                    |s: &mut FilterDropdownStoryState| &mut s.combo,
                )
                .label("Terminal ANSI Palette")
                .search_placeholder("Search 889 terminal palettes…")
                .current(Some(&st.current))
                .width(260.0)
                .on_choose(|s: &mut FilterDropdownStoryState, id, _| s.current = id.to_string())
                .build(&kit, &mut layer);
                root(col().padding(20.0).child(trigger), layer)
            },
        ))
        .story(Story::new(
            "Core/BoxedEntryAndPasswordRows",
            EntryRowsStoryState::default,
            |st: &EntryRowsStoryState, _cx: &mut Cx<EntryRowsStoryState>| {
                let kit = build_boxxy_kit("boxxy-dark", false, None, true);
                col().w(440.0).child(
                    BoxedList::new("entry-rows-story")
                        .row(
                            BoxedEntryRow::new(
                                "story-url",
                                "Ollama Base URL",
                                &st.url,
                                |s: &mut EntryRowsStoryState| &mut s.url,
                            )
                            .mono(true)
                            .build(&kit),
                        )
                        .row(
                            BoxedPasswordRow::from_state(
                                "story-key",
                                "OpenAI API Key",
                                &st.secret,
                                |s: &mut EntryRowsStoryState| &mut s.secret,
                            )
                            .on_delete("Remove OpenAI API Key", |s: &mut EntryRowsStoryState, _| {
                                s.secret.edit = TextEdit::new("");
                            })
                            .build(&kit),
                        )
                        .build(&kit),
                )
            },
        ))
        .story(Story::new(
            "Core/ColorSwatchPicker",
            || ColorSwatchPickerState::from_hex("#ff7eb6"),
            |st: &ColorSwatchPickerState, _cx: &mut Cx<ColorSwatchPickerState>| {
                let kit = build_boxxy_kit("boxxy-dark", false, Some(&st.hex_string()), true);
                let mut layer = Vec::new();
                let picker = ColorSwatchPicker::new("story-color", st, |s| s)
                    .label("Custom Accent Color")
                    .preset_pairs(boxxy_themes::app_theme::ACCENT_PRESETS)
                    .active(true)
                    .build(&kit, &mut layer);
                root(col().padding(20.0).child(picker), layer)
            },
        ))
        .story(Story::new(
            "Core/ThemeMiniPreview",
            || (),
            |(): &(), _cx: &mut Cx<()>| {
                let builtins = boxxy_themes::app_theme::builtin_app_themes();
                row()
                    .gap(16.0)
                    .items_center()
                    .child(
                        ThemeMiniPreview::new("preview-dark", &builtins[0].colors)
                            .size(320.0, 148.0)
                            .build(),
                    )
                    .child(
                        ThemeMiniPreview::new("preview-light", &builtins[1].colors)
                            .size(320.0, 148.0)
                            .build(),
                    )
            },
        ))
        .story(Story::new(
            "Core/ColorDot",
            || 0usize,
            |selected: &usize, _cx: &mut Cx<usize>| {
                let kit = build_boxxy_kit("boxxy-dark", false, None, true);
                let mut r = row().gap(8.0).items_center();
                for (i, &(name, hex_code)) in
                    boxxy_themes::app_theme::ACCENT_PRESETS.iter().enumerate()
                {
                    let c = parse_rune_color(hex_code, kit.c.bg_accent);
                    r = r.child(
                        ColorDot::new(format!("dot-{i}"), c)
                            .selected(*selected == i)
                            .a11y_label(name)
                            .build(&kit)
                            .on_press(move |s: &mut usize| *s = i),
                    );
                }
                r
            },
        ))
        .story(Story::new(
            "Core/PortraitBanner",
            || (),
            |(): &(), _cx: &mut Cx<()>| {
                let kit = build_boxxy_kit("boxxy-dark", false, None, true);
                row()
                    .gap(14.0)
                    .items_center()
                    .child(
                        PortraitBanner::new("portrait-card", "Niko Una")
                            .badge("CUSTOM")
                            .build(&kit),
                    )
                    .child(SidebarPortraitFrame::new("portrait-side", "Levi Kujo").build(&kit))
            },
        ))
        .story(Story::new(
            "Core/AutocompletePopover",
            sample_autocomplete_state,
            |ac: &AutocompleteState, _cx: &mut Cx<AutocompleteState>| {
                let kit = build_boxxy_kit("boxxy-dark", false, None, true);
                AutocompletePopover::new("ac-story", ac).build(
                    &kit,
                    |s: &mut AutocompleteState, idx, _| {
                        s.selected_idx = idx;
                    },
                )
            },
        ))
        .story(Story::new(
            "Core/EditableAvatar",
            || (),
            |(): &(), _cx: &mut Cx<()>| {
                let kit = build_boxxy_kit("boxxy-dark", false, None, true);
                EditableAvatar::new("avatar-story", "ME").build(
                    &kit,
                    |(): &mut ()| {},
                    |(): &mut ()| {},
                )
            },
        ))
        .story(Story::new(
            "Core/AvatarCropDialog",
            || {
                let png = boxxy_gpa::png_asset("dev.boxxy.BoxxyTerminal").expect("app icon");
                AvatarCropState::from_source(
                    boxxy_assets::image::load_avatar_source(png).expect("app icon decodes"),
                )
            },
            |crop: &AvatarCropState, _cx: &mut Cx<AvatarCropState>| {
                let kit = build_boxxy_kit("boxxy-dark", false, None, true);
                AvatarCropDialog::new("crop-story", crop).build(
                    &kit,
                    |s: &mut AvatarCropState, action| s.apply(action),
                    |_| {},
                    |_| {},
                )
            },
        ));
    pg
}

/// Returns the list of all story names registered via `rune-register` in `boxxy-core-widgets`.
#[must_use]
pub fn registered_story_names() -> Vec<&'static str> {
    collect(&CORE_STORIES).iter().map(|e| e.name).collect()
}

fn noop_install(pg: Playground<()>) -> Playground<()> {
    pg
}

register!(CORE_STORIES: CoreStoryEntry = [
    CoreStoryEntry { name: "Core/TactileButton", install: noop_install },
    CoreStoryEntry { name: "Core/PillCtaButton", install: noop_install },
    CoreStoryEntry { name: "Core/LinkedStrip", install: noop_install },
    CoreStoryEntry { name: "Core/BoxedList", install: noop_install },
    CoreStoryEntry { name: "Core/BoxxySelect", install: noop_install },
    CoreStoryEntry { name: "Core/BoxxyFilterDropdown", install: noop_install },
    CoreStoryEntry { name: "Core/BoxedEntryAndPasswordRows", install: noop_install },
    CoreStoryEntry { name: "Core/ColorSwatchPicker", install: noop_install },
    CoreStoryEntry { name: "Core/ThemeMiniPreview", install: noop_install },
    CoreStoryEntry { name: "Core/ColorDot", install: noop_install },
    CoreStoryEntry { name: "Core/PortraitBanner", install: noop_install },
    CoreStoryEntry { name: "Core/AutocompletePopover", install: noop_install },
    CoreStoryEntry { name: "Core/EditableAvatar", install: noop_install },
    CoreStoryEntry { name: "Core/AvatarCropDialog", install: noop_install },
]);

#[must_use]
pub fn sample_autocomplete_state() -> AutocompleteState {
    let mut ac = AutocompleteState::default();
    ac.show(
        vec![
            AutocompleteItem::new("niko", ":niko-una", ":niko-una")
                .subtitle("Principal Systems Architect")
                .badge("Agent", Some("#7ec868".to_string())),
            AutocompleteItem::new("file", "@crates/app/src/main.rs", "@crates/app/src/main.rs")
                .icon("boxxy-file-symbolic")
                .detail("16.2 KB"),
            AutocompleteItem::new("cmd", "/debate", "/debate")
                .detail("Launch multi-character roundtable"),
        ],
        0..1,
    );
    ac
}

/// Renders a complete Boxxy Core Widgets gallery in either `Boxxy Dark` (`dark = true`) or
/// `Boxxy Light` (`dark = false`), drawn in `style`, for headless `--snap` visual verification.
#[must_use]
#[allow(clippy::too_many_lines)]
pub fn widget_gallery_view<S: 'static>(dark: bool, style: ThemeStyle) -> El {
    let theme_id = if dark { "boxxy-dark" } else { "boxxy-light" };
    let def = boxxy_themes::app_theme::resolve_app_theme(theme_id);
    let kit = build_boxxy_kit_styled(theme_id, false, None, Some(style), dark);
    let tok = boxxy_tokens(&kit);
    let ac = sample_autocomplete_state();

    let buttons_row = row()
        .gap(8.0)
        .items_center()
        .child(TactileButton::new("gal-def", "Default").build(&kit))
        .child(
            TactileButton::new("gal-sug", "Suggested")
                .tone(TactileTone::Suggested)
                .build(&kit),
        )
        .child(
            TactileButton::new("gal-sec", "Okay")
                .tone(TactileTone::Secondary)
                .build(&kit),
        )
        .child(
            TactileButton::new("gal-hi", "Store")
                .icon("boxxy-3d-box")
                .tone(TactileTone::Highlight)
                .build(&kit),
        )
        .child(
            TactileButton::new("gal-del", "Delete")
                .tone(TactileTone::Destructive)
                .compact_btn()
                .build(&kit),
        )
        .child(
            TactileButton::header_icon("gal-hdr", "boxxy-settings-symbolic", "Settings")
                .build(&kit),
        )
        .child(
            PillCtaButton::new("gal-cta", "Apply")
                .tone(TactileTone::Suggested)
                .build(&kit),
        );

    let mut dots = row().gap(8.0).items_center();
    for (i, &(name, hex_code)) in boxxy_themes::app_theme::ACCENT_PRESETS.iter().enumerate() {
        dots = dots.child(
            ColorDot::new(
                format!("gal-dot-{i}"),
                parse_rune_color(hex_code, tok.accent),
            )
            .selected(i == 0)
            .a11y_label(name)
            .build(&kit),
        );
    }

    let strip_and_dots = row()
        .gap(16.0)
        .items_center()
        .child(
            LinkedStrip::new("gal-strip")
                .button_segment("s0", "Copy", Some("boxxy-edit-copy-symbolic"), true, &kit)
                .button_segment("s1", "Link", None, false, &kit)
                .button_segment(
                    "s2",
                    "Split",
                    Some("boxxy-split-horizontal-symbolic"),
                    false,
                    &kit,
                )
                .build(&kit),
        )
        .child(dots)
        .child(EditableAvatar::new("gal-avatar", "ME").build::<S>(&kit, |_| {}, |_| {}));

    let left_col = col()
        .w(420.0)
        .gap(12.0)
        .child(
            BoxedList::new("gal-list")
                .row(
                    BoxedRow::new("gal-r1", "Frosted Glass Backdrop")
                        .subtitle("Wayland blur + translucent Boxxy tint")
                        .trailing(
                            TactileButton::new("gal-r1-btn", "Enabled")
                                .tone(TactileTone::Suggested)
                                .compact_btn()
                                .build(&kit),
                        )
                        .build(&kit),
                )
                .row(
                    BoxedRow::new("gal-r2", "Hide Header Bar")
                        .subtitle("Chromeless terminal mode")
                        .activatable(true)
                        .build(&kit),
                )
                .build(&kit),
        )
        .child(
            PortraitBanner::new("gal-portrait", "Niko Una · 16:9 Stage")
                .badge("THEME V2")
                .build(&kit),
        );

    let right_col = col()
        .grow(1.0)
        .min_w(0.0)
        .gap(12.0)
        .child(
            ThemeMiniPreview::new("gal-theme-preview", &def.colors)
                .style(style)
                .size(340.0, 140.0)
                .build(),
        )
        .child(
            AutocompletePopover::new("gal-ac", &ac)
                .width(340.0)
                .build::<S>(&kit, |_, _, _| {}),
        );

    col()
        .key("widget-gallery-root")
        .w_full()
        .h_full()
        .px(18.0)
        .py(14.0)
        .gap(12.0)
        .fill(tok.window_bg)
        .child(
            text(format!("Boxxy Core Widgets Gallery · {}", tok.theme_name))
                .font(type_scale::TITLE_4)
                .color(tok.window_fg),
        )
        .child(buttons_row)
        .child(strip_and_dots)
        .child(row().w_full().gap(16.0).child(left_col).child(right_col))
}
