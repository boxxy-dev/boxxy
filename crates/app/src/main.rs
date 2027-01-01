//! Binary entry point for `boxxy-terminal` on Rune.

#![forbid(unsafe_code)]

mod agent_deployer;
mod app_window;
mod claw_btw;
mod claw_completion;
mod claw_files;
mod claw_host;
mod claw_scene;
mod claw_zoom;
mod glass_scene;
mod harness;
mod history_rows;
mod keys;
mod live;
mod live_appearance;
mod live_bookmarks;
mod live_branch;
mod live_characters;
mod live_claw;
mod live_close;
mod live_converse;
mod live_history;
mod live_launch;
mod live_media;
mod live_news;
mod live_palette;
mod live_prefs;
mod live_prefs_characters;
mod live_proposals;
mod live_pty;
mod live_self_update;
mod live_shaders;
mod live_sidebar;
mod live_store;
mod live_store_skills;
mod live_store_updates;
mod live_view;
mod logging;
mod media_scene;
mod model_selection_host;
mod restart_guard;
mod sidebar_scene;
mod single_instance;
mod startup;
mod system_font;
mod window_state;
mod windows;

#[cfg(test)]
mod claw_tests;
#[cfg(test)]
mod click_target_tests;
#[cfg(test)]
#[path = "tests.rs"]
mod startup_tests;

use boxxy_shaders::{
    BoxxyExtUbo, BoxxyShaderCompositor, GlobalsUbo, PaneShaderSlot, ShaderMode,
    load_and_compile_shader,
};
use boxxy_spotlight::{SpotlightAction, SpotlightRequest};
use boxxy_themes::{
    BoxxyChrome, BoxxyTokens, Surface, ThemeStyle,
    app_theme::{AppThemeColors, AppThemeDefinition},
    boxxy_tokens, build_boxxy_kit, build_boxxy_kit_for_definition, type_scale,
};
use rune::{App, AppSpec, Color, Cx, El, Playground, col, effect, el, row, text};
use rune_kit::Kit;

use crate::live_launch::ShellLaunch;
use crate::sidebar_scene::{
    BookmarksScene, EditorScene, SidebarScene, show_bookmark_editor, show_bookmarks, show_sidebar,
    show_store,
};

const MARK_SHADER_CRT: u32 = 4001;
const MARK_SHADER_CURSOR: u32 = 4002;

/// Theme showcase preset selectable via `--scene` or the interactive header toggle.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ShowcaseTheme {
    BoxxyDark,
    BoxxyLight,
    AccentOverride,
    CommunityPastel,
}

impl ShowcaseTheme {
    const fn next(self) -> Self {
        match self {
            Self::BoxxyDark => Self::BoxxyLight,
            Self::BoxxyLight => Self::AccentOverride,
            Self::AccentOverride => Self::CommunityPastel,
            Self::CommunityPastel => Self::BoxxyDark,
        }
    }

    const fn subtitle(self) -> &'static str {
        match self {
            Self::BoxxyDark => "Official Carbon Dark · Peanut Green / Sky Slate / Solar Amber",
            Self::BoxxyLight => "Official Warm Mint Paper · Boxxy Cyan / Iris Lavender / Tangerine",
            Self::AccentOverride => {
                "Boxxy Dark + Custom Accent (#ff7eb6) · Triad Secondary/Highlight Preserved"
            }
            Self::CommunityPastel => {
                "Community Themes v2 (Cotton Candy) · OKLCH Readability Clamping"
            }
        }
    }

    fn build_kit(self, system_dark: bool) -> Kit {
        match self {
            Self::BoxxyDark => build_boxxy_kit("boxxy-dark", false, None, system_dark),
            Self::BoxxyLight => build_boxxy_kit("boxxy-light", false, None, system_dark),
            Self::AccentOverride => {
                build_boxxy_kit("boxxy-dark", false, Some("#ff7eb6"), system_dark)
            }
            Self::CommunityPastel => {
                let pastel = community_pastel_fixture();
                build_boxxy_kit_for_definition(&pastel, None)
            }
        }
    }
}

fn community_pastel_fixture() -> AppThemeDefinition {
    AppThemeDefinition {
        id: "cotton-candy".to_string(),
        uuid: Some("a1b4c720-8e3f-4d19-9c2a-5f6e7d8c9b05".to_string()),
        name: "Cotton Candy".to_string(),
        author: "Community".to_string(),
        authors: vec!["Community".to_string()],
        description: "Soft pastels in baby pink, sky blue, and lemon candy.".to_string(),
        is_dark: false,
        style: ThemeStyle::Tactile,
        is_builtin: false,
        is_v2_package: true,
        schema_version: 2,
        version: Some("1.0.0".to_string()),
        license: Some("MIT".to_string()),
        homepage: None,
        recommended_palette: Some("Catppuccin Latte".to_string()),
        partner_theme: None,
        tags: vec![
            "pastel".to_string(),
            "pink".to_string(),
            "light".to_string(),
        ],
        colors: AppThemeColors {
            window_bg: "#fff5f8".to_string(),
            window_fg: "#1e1b24".to_string(),
            sidebar_bg: "#fce8ef".to_string(),
            sidebar_fg: "#1e1b24".to_string(),
            card_bg: "#ffffff".to_string(),
            card_fg: "#1e1b24".to_string(),
            headerbar_bg: "#ffffff".to_string(),
            headerbar_fg: "#1e1b24".to_string(),
            popover_bg: "#fce8ef".to_string(),
            popover_fg: "#1e1b24".to_string(),
            accent: "#ff7eb6".to_string(),
            accent_fg: "#1e1b24".to_string(),
            secondary: "#7cc6fe".to_string(),
            secondary_fg: "#1e1b24".to_string(),
            highlight: "#ffe066".to_string(),
            highlight_fg: "#1e1b24".to_string(),
            ink_border: "#1e1b24".to_string(),
            shadow: "#1e1b24".to_string(),
        },
        status: boxxy_themes::app_theme::ThemeStatusColors::default(),
    }
}

/// Active headless showcase scene.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum AppScene {
    Live,
    Theme(ShowcaseTheme),
    IconSheet,
    WidgetsDark,
    WidgetsSoft { dark: bool },
    WidgetsGlass { dark: bool },
    WidgetsLight,
    TerminalGrid,
    ShaderCrt,
    ShaderCursor,
    SplitTree,
    ContextMenu,
    WindowShell,
    TabMenu,
    TabOverview,
    ChromelessSidebar,
    FrostedGlass,
    GlassWindow { dark: bool, dialog: bool },
    CloseDialog,
    UpdateDialog,
    UpdateRestart,
    BackgroundShells,
    ViewerSplit,
    ViewerCompact,
    ClawPicker,
    ClawOverlay,
    ClawUi,
    CommandPalette { dark: bool },
    ModelSelector,
    Preferences,
    PreferencesThemes,
    StoreCharacters,
    StoreThemes,
    StoreSkills,
    StoreUpdates,
    WelcomeDialog,
    WhatsNewDialog,
    BoxxyNewsDialog,
    ToastRegion,
}

/// Root application state for the Boxxy Rune shell.
#[derive(Clone)]
struct BootstrapState {
    scene: AppScene,
    live: live::LiveSession,
    live_palette: boxxy_command_palette::CommandPaletteState,
    live_prefs_controls: boxxy_preferences::PreferencesLiveControls,
    live_model_selector: boxxy_model_selection::GlobalModelSelectorHost,
    live_claw: boxxy_claw_widget::ClawInputHost,
    live_media: boxxy_viewer::MediaHost,
    live_bookmark_editor: Option<boxxy_bookmarks::BookmarkEditorState>,
    terminal_demo: std::rc::Rc<std::cell::RefCell<Option<boxxy_vte::view::TerminalViewState>>>,
    split_demo: std::rc::Rc<std::cell::RefCell<Option<boxxy_terminal::TabTerminalState>>>,
    window_demo: std::rc::Rc<std::cell::RefCell<Option<boxxy_window::AppWindowState>>>,
    viewer_demo: std::rc::Rc<std::cell::RefCell<Option<boxxy_viewer::StructuredViewerState>>>,
    claw_demo: std::rc::Rc<std::cell::RefCell<Option<boxxy_claw_widget::TerminalOverlayState>>>,
    timeline_demo: std::rc::Rc<boxxy_claw_ui::ConversationTimelineState>,
    sidebar_demo: std::rc::Rc<std::cell::RefCell<Option<boxxy_claw_ui::ClawSidebarState>>>,
    palette_demo: boxxy_command_palette::CommandPaletteState,
    model_dialog_demo:
        std::rc::Rc<std::cell::RefCell<Option<boxxy_model_selection::GlobalModelSelectorState>>>,
    prefs_demo: boxxy_preferences::PreferencesDialogHost,
    store_demo: std::rc::Rc<std::cell::RefCell<Option<boxxy_store::StoreDialogState>>>,
    welcome_demo: std::rc::Rc<std::cell::RefCell<boxxy_window::WelcomeDialogState>>,
    whats_new_demo: boxxy_window::WhatsNewDialogState,
    news_demo: boxxy_window::BoxxyNewsDialogState,
    toast_demo: boxxy_window::ToastRegionState,
}

impl Default for BootstrapState {
    fn default() -> Self {
        let mut timeline_demo = boxxy_claw_ui::ConversationTimelineState::new(
            boxxy_claw_ui::character_style::Speaker {
                name: "Mii".into(),
                color_hex: boxxy_claw_ui::character_style::DEFAULT_USER_COLOR.into(),
                avatar: None,
            },
        );
        timeline_demo.push_row(boxxy_claw_protocol::PersistentClawRow::User {
            pane_id: "p1".into(),
            content: "Run the tests and check the diff.".into(),
            images: vec![],
            text_attachments: vec![],
        });
        timeline_demo.push_row(boxxy_claw_protocol::PersistentClawRow::Diagnosis {
            pane_id: "p1".into(),
            agent_name: Some("Niko Una".into()),
            character_id: Some("niko-una".into()),
            content: "All **workspace tests** passed cleanly on Rune!".into(),
            trace: vec![
                boxxy_claw_protocol::TurnTraceItem::Tool {
                    tool_name: "exec_shell".into(),
                    category: boxxy_claw_protocol::TraceCategory::Command,
                    label: "cargo test --workspace".into(),
                    preview: None,
                    failed: false,
                    command_id: None,
                },
                boxxy_claw_protocol::TurnTraceItem::Skill {
                    name: "boxxy-self-dev".into(),
                },
            ],
            usage: None,
        });
        timeline_demo.set_queue(
            &[boxxy_claw_protocol::QueuedPromptSummary {
                id: uuid::Uuid::new_v4(),
                display_text: "Now benchmark Frame-1 startup".into(),
                images: vec![],
                text_attachments: vec![],
            }],
            false,
        );
        let mut palette_demo = boxxy_command_palette::CommandPaletteState::new();
        palette_demo.set_bookmarks(
            [
                ("Deploy Staging", "deploy_staging.sh"),
                (
                    "Rebuild the search index and warm every regional cache",
                    "rebuild_the_search_index_and_warm_every_regional_cache.sh",
                ),
            ]
            .into_iter()
            .map(|(name, file)| boxxy_command_palette::CommandItem::bookmark(name, file, file))
            .collect(),
        );
        palette_demo.open();
        let mut prefs_demo = boxxy_preferences::PreferencesDialogHost::new();
        prefs_demo.open(
            boxxy_settings::Settings::default(),
            None,
            vec![community_pastel_fixture()],
        );
        Self {
            scene: AppScene::Live,
            live: live::LiveSession::new(),
            live_palette: boxxy_command_palette::CommandPaletteState::new(),
            live_prefs_controls: boxxy_preferences::PreferencesLiveControls::default(),
            live_model_selector: boxxy_model_selection::GlobalModelSelectorHost::new(),
            live_claw: boxxy_claw_widget::ClawInputHost::default(),
            live_media: boxxy_viewer::MediaHost::default(),
            live_bookmark_editor: None,
            terminal_demo: std::rc::Rc::new(std::cell::RefCell::new(None)),
            split_demo: std::rc::Rc::new(std::cell::RefCell::new(None)),
            window_demo: std::rc::Rc::new(std::cell::RefCell::new(None)),
            viewer_demo: std::rc::Rc::new(std::cell::RefCell::new(None)),
            claw_demo: std::rc::Rc::new(std::cell::RefCell::new(None)),
            timeline_demo: std::rc::Rc::new(timeline_demo),
            sidebar_demo: std::rc::Rc::new(std::cell::RefCell::new(None)),
            palette_demo,
            model_dialog_demo: std::rc::Rc::new(std::cell::RefCell::new(None)),
            prefs_demo,
            store_demo: std::rc::Rc::new(std::cell::RefCell::new(None)),
            welcome_demo: std::rc::Rc::new(std::cell::RefCell::new(
                boxxy_window::WelcomeDialogState::new(),
            )),
            whats_new_demo: boxxy_window::WhatsNewDialogState::new(),
            news_demo: boxxy_window::BoxxyNewsDialogState::new(),
            toast_demo: boxxy_window::demo_toast_region(),
        }
    }
}

fn badge_pill(key: &str, label: &str, fill: Color, fg: Color, tok: &BoxxyTokens) -> El {
    el().key(key)
        .px(10.0)
        .py(4.0)
        .radius(6.0)
        .fill(fill)
        .border(tok.border_width, tok.ink_border)
        .child(text(label).font(type_scale::BODY).color(fg))
}

fn subtle_chip(key: &str, label: &str, fill: Color, fg: Color, border: Color) -> El {
    el().key(key)
        .px(8.0)
        .py(3.0)
        .radius(6.0)
        .fill(fill)
        .border(1.5, border)
        .child(text(label).font(type_scale::BODY).color(fg))
}

fn sidebar_row(
    key: &str,
    label: &str,
    fill: Color,
    fg: Color,
    tok: &BoxxyTokens,
    elevated: bool,
) -> El {
    let base = row()
        .key(key)
        .w_full()
        .px(10.0)
        .py(6.0)
        .radius(8.0)
        .items_center()
        .fill(fill)
        .border(tok.border_width, tok.ink_border)
        .child(text(label).shrink().font(type_scale::HEADING).color(fg));
    if elevated {
        base.box_shadow(tok.shadow_control)
    } else {
        base
    }
}

fn icon_tile(
    name: &str,
    state: Option<&str>,
    elapsed: f32,
    tok: &BoxxyTokens,
    accent_tint: bool,
) -> El {
    let fg = if accent_tint { tok.accent } else { tok.card_fg };
    let short = name
        .strip_prefix("boxxy-")
        .unwrap_or(name)
        .strip_suffix("-symbolic")
        .unwrap_or_else(|| name.strip_prefix("boxxy-").unwrap_or(name));

    col()
        .key(format!("icon-{name}"))
        .w(116.0)
        .px(8.0)
        .py(8.0)
        .gap(6.0)
        .items_center()
        .radius(8.0)
        .fill(tok.card_bg)
        .border(tok.border_width, tok.ink_border)
        .box_shadow(tok.shadow_control)
        .child(boxxy_gpa::gpa_el(name, state, elapsed, 22.0, fg))
        .child(
            text(short)
                .shrink()
                .font(type_scale::CAPTION)
                .color(tok.card_fg),
        )
}

fn view_icon_sheet(cx: &mut Cx<BootstrapState>) -> El {
    let kit = build_boxxy_kit("boxxy-dark", false, None, cx.system_dark());
    let tok = boxxy_tokens(&kit);

    let gpa_names = [
        ("boxxy-bell", Some("1"), 0.12, true),
        ("boxxy-spinner", None, 0.35, false),
        ("boxxy-celestial-loader", None, 0.40, true),
        ("boxxy-terminal-working", None, 0.30, true),
        ("boxxy-boxxyclaw", None, 0.0, true),
        ("boxxy-terminal", None, 0.0, false),
        ("boxxy-git", None, 0.0, false),
        ("boxxy-pencil", None, 0.0, false),
        ("boxxy-monitor", None, 0.0, false),
        ("boxxy-3d-box", None, 0.0, false),
        ("boxxy-ai-slop", None, 0.0, true),
        ("boxxy-clock", None, 0.0, false),
    ];

    let svg_names = [
        "boxxy-settings-symbolic",
        "boxxy-tab-overview-symbolic",
        "boxxy-split-horizontal-symbolic",
        "boxxy-split-vertical-symbolic",
        "boxxy-vibe-symbolic",
        "boxxy-brain-symbolic",
    ];

    let mut gpa_row_1 = row().gap(8.0).items_center();
    for &(name, st, t, tint) in &gpa_names[..6] {
        gpa_row_1 = gpa_row_1.child(icon_tile(name, st, t, &tok, tint));
    }
    let mut gpa_row_2 = row().gap(8.0).items_center();
    for &(name, st, t, tint) in &gpa_names[6..] {
        gpa_row_2 = gpa_row_2.child(icon_tile(name, st, t, &tok, tint));
    }
    let mut svg_row = row().gap(8.0).items_center();
    for &name in &svg_names {
        svg_row = svg_row.child(icon_tile(name, None, 0.0, &tok, false));
    }

    col()
        .key("icon-sheet-root")
        .w_full()
        .h_full()
        .px(18.0)
        .py(16.0)
        .gap(12.0)
        .fill(tok.window_bg)
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .child(
                    text("Boxxy Grappa (.gpa) & Static Symbolic (.svg) Icon Sheet")
                        .font(type_scale::TITLE_4)
                        .color(tok.window_fg),
                )
                .child(badge_pill(
                    "gpa-count",
                    &format!(
                        "{} .gpa · {} .svg",
                        boxxy_gpa::all_gpa_icon_names().len(),
                        boxxy_gpa::all_static_icon_names().len()
                    ),
                    tok.secondary,
                    tok.secondary_fg,
                    &tok,
                )),
        )
        .child(
            text("GRAPPA ANIMATED & SYMBOLIC (.gpa)")
                .font(type_scale::CAPTION_HEADING)
                .color(tok.secondary_readable),
        )
        .child(gpa_row_1)
        .child(gpa_row_2)
        .child(
            text("STATIC SYMBOLIC (.svg)")
                .font(type_scale::CAPTION_HEADING)
                .color(tok.highlight_readable),
        )
        .child(svg_row)
}

fn view_terminal_grid(state: &BootstrapState, cx: &mut Cx<BootstrapState>) -> El {
    let kit = ShowcaseTheme::BoxxyDark.build_kit(cx.system_dark());
    let tok = boxxy_tokens(&kit);
    let scale = cx.env().scale;

    let mut slot = state.terminal_demo.borrow_mut();
    let tv = slot.get_or_insert_with(|| {
        let mut s =
            boxxy_vte::view::TerminalViewState::new(boxxy_vte::view::demo_terminal_fixture(78, 12));
        s.search_query = Some("boxxy".to_string());
        s.hovered_link = Some((4, 21, 30));
        s
    });
    let grid_el = boxxy_vte::view::terminal_view(tv, "demo-terminal", scale);

    col()
        .key("terminal-grid-scene")
        .w_full()
        .h_full()
        .min_h(0.0)
        .px(16.0)
        .py(14.0)
        .gap(10.0)
        .fill(tok.window_bg)
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .child(
                    text("Boxxy-VTE Native Rune GPU TerminalView")
                        .font(type_scale::HEADING)
                        .color(tok.window_fg),
                )
                .child(badge_pill(
                    "scale-pill",
                    &format!("scale {scale:.2}x · 2-gen cache"),
                    tok.accent,
                    tok.accent_fg,
                    &tok,
                )),
        )
        .child(
            el().key("terminal-frame")
                .radius(10.0)
                .border(tok.border_width, tok.ink_border)
                .box_shadow(tok.shadow_card)
                .clip_rounded(10.0)
                .child(grid_el),
        )
}

fn view_terminal_shader(
    state: &BootstrapState,
    cx: &mut Cx<BootstrapState>,
    mark: u32,
    title: &str,
    badge: &str,
    stage2_backdrop: bool,
) -> El {
    let kit = ShowcaseTheme::BoxxyDark.build_kit(cx.system_dark());
    let tok = boxxy_tokens(&kit);
    let scale = cx.env().scale;

    let mut slot = state.terminal_demo.borrow_mut();
    let tv = slot.get_or_insert_with(|| {
        let mut s =
            boxxy_vte::view::TerminalViewState::new(boxxy_vte::view::demo_terminal_fixture(78, 12));
        s.search_query = Some("boxxy".to_string());
        s
    });
    let (tw, th) = tv.preferred_size(scale);
    let grid_el = boxxy_vte::view::terminal_view(tv, "demo-terminal", scale);

    let mut fx = effect(mark)
        .key(format!("shader-fx-{mark}"))
        .absolute(0.0, 0.0)
        .size(tw, th);
    if stage2_backdrop {
        fx = fx.effect_backdrop(true).effect_backdrop_bounded(true);
    }

    let stage = el()
        .key("terminal-shader-stage")
        .size(tw, th)
        .radius(10.0)
        .border(tok.border_width, tok.ink_border)
        .box_shadow(tok.shadow_card)
        .clip_rounded(10.0)
        .child(grid_el)
        .child(fx);

    col()
        .key("terminal-shader-scene")
        .w_full()
        .h_full()
        .min_h(0.0)
        .px(16.0)
        .py(14.0)
        .gap(10.0)
        .fill(tok.window_bg)
        .child(
            row()
                .w_full()
                .items_center()
                .justify_between()
                .child(text(title).font(type_scale::HEADING).color(tok.window_fg))
                .child(badge_pill(
                    "shader-badge",
                    badge,
                    tok.accent,
                    tok.accent_fg,
                    &tok,
                )),
        )
        .child(stage)
}

fn view(state: &BootstrapState, cx: &mut Cx<BootstrapState>) -> El {
    let theme = match state.scene {
        AppScene::Live => {
            return state.live.view(
                &state.live_palette,
                &state.live_prefs_controls,
                &state.live_model_selector,
                &state.live_claw,
                &state.live_media,
                state.live_bookmark_editor.as_ref(),
                cx,
                |s: &BootstrapState| &s.live,
                |s: &BootstrapState| &s.live_palette,
                |s: &mut BootstrapState| &mut s.live_palette,
                |s: &mut BootstrapState| live_palette::CommandHosts {
                    palette: &mut s.live_palette,
                    prefs_controls: &mut s.live_prefs_controls,
                    model_host: &mut s.live_model_selector,
                },
                |s: &mut BootstrapState| &mut s.live_prefs_controls,
                |s: &mut BootstrapState| &mut s.live_model_selector,
                |s: &mut BootstrapState| &mut s.live_claw,
                |s: &mut BootstrapState| &mut s.live_media,
                |s: &mut BootstrapState| &mut s.live_bookmark_editor,
            );
        }
        AppScene::Theme(theme) => theme,
        AppScene::IconSheet => return view_icon_sheet(cx),
        AppScene::WidgetsDark => {
            return boxxy_core_widgets::widget_gallery_view::<BootstrapState>(
                true,
                ThemeStyle::Tactile,
            );
        }
        AppScene::WidgetsSoft { dark } => {
            return boxxy_core_widgets::widget_gallery_view::<BootstrapState>(
                dark,
                ThemeStyle::Soft,
            );
        }
        AppScene::WidgetsGlass { dark } => {
            return boxxy_core_widgets::widget_gallery_view::<BootstrapState>(
                dark,
                ThemeStyle::Glass,
            );
        }
        AppScene::WidgetsLight => {
            return boxxy_core_widgets::widget_gallery_view::<BootstrapState>(
                false,
                ThemeStyle::Tactile,
            );
        }
        AppScene::TerminalGrid => return view_terminal_grid(state, cx),
        AppScene::ShaderCrt => {
            return view_terminal_shader(
                state,
                cx,
                MARK_SHADER_CRT,
                "Boxxy-Shaders Stage 2 · bundled:crt_classic (WGSL)",
                "Stage 2 · FullContent",
                true,
            );
        }
        AppScene::ShaderCursor => {
            return view_terminal_shader(
                state,
                cx,
                MARK_SHADER_CURSOR,
                "Boxxy-Shaders Stage 1 · bundled:cursor_blaze (WGSL)",
                "Stage 1 · OnEvent Cursor",
                false,
            );
        }
        AppScene::SplitTree => {
            let kit = ShowcaseTheme::BoxxyDark.build_kit(cx.system_dark());
            let scale = cx.env().scale;
            let mut slot = state.split_demo.borrow_mut();
            let tab = slot.get_or_insert_with(|| {
                boxxy_terminal::demo_split_tree_tab(true, Some(boxxy_terminal::Direction::Right))
            });
            return boxxy_terminal::tab_terminal_view(
                tab,
                820.0,
                500.0,
                scale,
                &kit,
                |_: &mut BootstrapState, _| {},
            );
        }
        AppScene::ContextMenu => {
            let kit = ShowcaseTheme::BoxxyDark.build_kit(cx.system_dark());
            let mut menu_state = boxxy_terminal::AppMenuState::default();
            menu_state.show(148.0, 86.0, boxxy_terminal::AppMenuContext::default());
            let mut root = el()
                .key("context-menu-scene")
                .size(540.0, 560.0)
                .fill(Color::srgb(0x111113));
            if let Some(menu_el) = boxxy_terminal::app_menu_view(
                &menu_state,
                540.0,
                "ctx-demo",
                false,
                &kit,
                |_: &mut BootstrapState, _, _| {},
            ) {
                root = root.child(menu_el);
            }
            return root;
        }
        AppScene::WindowShell
        | AppScene::TabMenu
        | AppScene::TabOverview
        | AppScene::ChromelessSidebar
        | AppScene::FrostedGlass
        | AppScene::CloseDialog
        | AppScene::UpdateDialog
        | AppScene::UpdateRestart
        | AppScene::BackgroundShells => {
            let kit = ShowcaseTheme::BoxxyDark.build_kit(cx.system_dark());
            let scale = cx.env().scale;
            let scene = state.scene;
            let mut slot = state.window_demo.borrow_mut();
            let win = slot.get_or_insert_with(|| {
                let mut w = boxxy_window::demo_window_state();
                w.tab_overview.pinned_bookmarks =
                    vec!["Deploy Prod".to_string(), "Tail Logs".to_string()];
                match scene {
                    AppScene::TabMenu => {
                        w.sidebar_open = false;
                        let menu = &mut w.tab_bar.context_menu;
                        menu.open("tab-2".to_string(), boxxy_window::TabMenuPlace::Strip);
                        menu.toggle_picker(Some(boxxy_window::TabColor::Purple));
                    }
                    AppScene::TabOverview => {
                        w.open_tab_overview();
                        w.tab_overview.search_open = true;
                    }
                    AppScene::CloseDialog => {
                        w.request_close(boxxy_window::CloseScope::Window);
                        w.pty_persistence = false;
                        if let Some(scope) = w.take_close_request() {
                            let _ = w.close_checked(scope, boxxy_window::demo_close_work());
                        }
                    }
                    AppScene::UpdateDialog | AppScene::UpdateRestart => {
                        w.update_dialog = Some(boxxy_window::UpdateOffer {
                            info: boxxy_window::UpdateInfo::demo(),
                            ready: scene == AppScene::UpdateRestart,
                        });
                    }
                    AppScene::BackgroundShells => w.bg_shells_dialog.open = true,
                    AppScene::ChromelessSidebar => {
                        w.hide_headerbar = true;
                        w.sidebar_open = true;
                    }
                    AppScene::FrostedGlass => {
                        w.sidebar_open = false;
                        w.glass_tint = Some(boxxy_tokens(&kit).window_bg.alpha(0.78));
                    }
                    _ => {}
                }
                w
            });
            return boxxy_window::app_window_view(
                win,
                1040.0,
                600.0,
                scale,
                &kit,
                |s: &mut BootstrapState, act| {
                    if let Some(ref mut w) = *s.window_demo.borrow_mut() {
                        w.apply_action(act);
                        if let Some(scope) = w.take_close_request() {
                            let _ = w.close(&scope);
                            w.close_guard.finish();
                        }
                    }
                },
            );
        }
        AppScene::GlassWindow { dark, dialog } => {
            return glass_scene::view(state, cx.env().scale, dark, dialog);
        }
        AppScene::ViewerSplit | AppScene::ViewerCompact => {
            let kit = ShowcaseTheme::BoxxyDark.build_kit(cx.system_dark());
            let tok = boxxy_tokens(&kit);
            let compact = state.scene == AppScene::ViewerCompact;
            let avail_w = if compact { 390.0 } else { 760.0 };
            let mut slot = state.viewer_demo.borrow_mut();
            let viewer = slot.get_or_insert_with(|| boxxy_viewer::demo_viewer_state(false));
            let content = boxxy_viewer::structured_viewer_view(
                viewer,
                avail_w,
                &kit,
                |s: &mut BootstrapState, act, _| {
                    if let Some(ref mut v) = *s.viewer_demo.borrow_mut() {
                        v.apply_action(act);
                    }
                },
            );
            return col()
                .key("viewer-scene-root")
                .w_full()
                .h_full()
                .min_h(0.0)
                .px(16.0)
                .py(14.0)
                .fill(tok.window_bg)
                .child(
                    col()
                        .key("viewer-scene-scroll")
                        .w(avail_w)
                        .grow(1.0)
                        .min_h(0.0)
                        .scroll(rune::ScrollSpec::default())
                        .child(content)
                        .boxxy_scroll_bar(&tok),
                );
        }
        AppScene::ClawPicker | AppScene::ClawOverlay => {
            let kit = ShowcaseTheme::BoxxyDark.build_kit(cx.system_dark());
            let tok = boxxy_tokens(&kit);
            let show_picker = state.scene == AppScene::ClawPicker;
            let mut slot = state.claw_demo.borrow_mut();
            let overlay =
                slot.get_or_insert_with(|| boxxy_claw_widget::demo_overlay_state(show_picker));
            let drawer = boxxy_claw_widget::terminal_overlay_view(
                overlay,
                780.0,
                &kit,
                None,
                None,
                |s: &mut BootstrapState, act, _| {
                    if let Some(ref mut ov) = *s.claw_demo.borrow_mut() {
                        ov.apply_action(act);
                    }
                },
            );
            return col()
                .key("claw-scene-root")
                .w_full()
                .h_full()
                .min_h(0.0)
                .px(16.0)
                .py(14.0)
                .fill(tok.window_bg)
                .child(drawer);
        }
        AppScene::ClawUi => {
            let kit = ShowcaseTheme::BoxxyDark.build_kit(cx.system_dark());
            let tok = boxxy_tokens(&kit);
            let now = chrono::Utc::now();
            let mut sb_slot = state.sidebar_demo.borrow_mut();
            let sb = sb_slot.get_or_insert_with(|| boxxy_claw_ui::demo_sidebar_state(now));
            let sidebar_el = boxxy_claw_ui::claw_sidebar_view(
                sb,
                None,
                now,
                &kit,
                move |s: &mut BootstrapState, act, _| {
                    if let Some(ref mut sb_st) = *s.sidebar_demo.borrow_mut() {
                        sb_st.apply_action(act, now);
                    }
                },
            );
            let timeline_el = boxxy_claw_ui::virtual_conversation_view(
                "demo",
                &state.timeline_demo,
                520.0,
                1.0,
                &kit,
                |s: &mut BootstrapState, act, _| {
                    let _ = std::rc::Rc::make_mut(&mut s.timeline_demo).apply_action(act);
                },
            );
            return row()
                .key("claw-ui-scene-root")
                .w_full()
                .h_full()
                .min_h(0.0)
                .fill(tok.window_bg)
                .child(
                    col()
                        .grow(1.0)
                        .min_w(0.0)
                        .min_h(0.0)
                        .h_full()
                        .px(14.0)
                        .py(12.0)
                        .child(timeline_el),
                )
                .child(el().w(tok.chrome_border).h_full().fill(tok.ink_border))
                .child(el().w(290.0).h_full().min_h(0.0).child(sidebar_el));
        }
        AppScene::CommandPalette { dark } => {
            let theme = if dark { "boxxy-dark" } else { "boxxy-light" };
            let kit = build_boxxy_kit(theme, false, None, dark);
            let tok = boxxy_tokens(&kit);
            let overlay = boxxy_command_palette::command_palette_view(
                &state.palette_demo,
                kit.clone(),
                |s: &BootstrapState| &s.palette_demo,
                |s: &mut BootstrapState| &mut s.palette_demo,
                |s: &mut BootstrapState, act, tx: &mut rune::Tx| {
                    let _ = s.palette_demo.apply_action(act, tx);
                },
            );
            return el()
                .key("command-palette-scene-root")
                .w_full()
                .h_full()
                .fill(tok.window_bg)
                .child(overlay.unwrap_or_else(el));
        }
        AppScene::ModelSelector => {
            let kit = build_boxxy_kit("boxxy-dark", false, None, true);
            let tok = boxxy_tokens(&kit);
            let mut slot = state.model_dialog_demo.borrow_mut();
            let dlg = slot.get_or_insert_with(|| {
                let mut keys = std::collections::HashMap::new();
                keys.insert("OpenAI".to_string(), "sk-demo".to_string());
                keys.insert("Anthropic".to_string(), "sk-demo".to_string());
                keys.insert("OpenRouter".to_string(), "sk-demo".to_string());
                let chars = vec![
                    boxxy_models::CharacterModelTarget {
                        id: "kuro".to_string(),
                        display_name: "Kuro".to_string(),
                        duties: "Demonic Arch User, btw".to_string(),
                        color: "#c0392b".to_string(),
                        avatar_path: None,
                    },
                    boxxy_models::CharacterModelTarget {
                        id: "niko-una".to_string(),
                        display_name: "Niko".to_string(),
                        duties: "Lead systems & terminal operations".to_string(),
                        color: "#7ec868".to_string(),
                        avatar_path: None,
                    },
                    boxxy_models::CharacterModelTarget {
                        id: "levi-kujo".to_string(),
                        display_name: "Levi".to_string(),
                        duties: "Rust compiler & performance audits".to_string(),
                        color: "#7dc4e4".to_string(),
                        avatar_path: None,
                    },
                ];
                let mut char_models = std::collections::HashMap::new();
                char_models.insert(
                    "kuro".to_string(),
                    boxxy_models::ModelProvider::OpenRouter(
                        boxxy_models::OpenRouterConfig::new("anthropic/claude-sonnet-5.5")
                            .with_thinking(Some(boxxy_models::ThinkingLevel::Medium)),
                    ),
                );
                let mut st = boxxy_model_selection::GlobalModelSelectorState::new(
                    boxxy_models::ModelAssignmentConfig {
                        character_models: char_models,
                        initial_selected_character_id: Some("kuro".to_string()),
                        ..boxxy_models::ModelAssignmentConfig::default()
                    },
                    chars,
                    "http://localhost:11434".to_string(),
                    keys,
                    Vec::new(),
                );
                if let Some(idx) = st
                    .default_selector
                    .provider_names()
                    .iter()
                    .position(|&n| n == "Anthropic")
                {
                    let _ =
                        st.apply_action(boxxy_model_selection::ModelDialogAction::DefaultSelector(
                            boxxy_model_selection::SelectorAction::SelectProvider(Some(idx)),
                        ));
                }
                st
            });
            let overlay = boxxy_model_selection::global_model_selector_view(
                dlg,
                &kit,
                |s: &mut BootstrapState, act| {
                    if let Some(ref mut d) = *s.model_dialog_demo.borrow_mut() {
                        let _ = d.apply_action(act);
                    }
                },
            );
            return el()
                .key("model-selector-scene-root")
                .w_full()
                .h_full()
                .fill(tok.window_bg)
                .child(overlay.unwrap_or_else(el));
        }
        AppScene::Preferences | AppScene::PreferencesThemes => {
            let kit = build_boxxy_kit("boxxy-dark", false, None, true);
            let tok = boxxy_tokens(&kit);
            let overlay = boxxy_preferences::preferences_dialog_view_with_lens(
                &state.prefs_demo,
                &kit,
                |s: &mut BootstrapState| &mut s.prefs_demo,
                |s: &mut BootstrapState, act| {
                    let _ = s.prefs_demo.apply_action(act);
                },
            );
            return el()
                .key("preferences-scene-root")
                .w_full()
                .h_full()
                .fill(tok.window_bg)
                .child(overlay.unwrap_or_else(el));
        }
        AppScene::StoreCharacters
        | AppScene::StoreThemes
        | AppScene::StoreSkills
        | AppScene::StoreUpdates => {
            let kit = build_boxxy_kit("boxxy-dark", false, None, true);
            let tab = match state.scene {
                AppScene::StoreCharacters => boxxy_store::StoreTab::Characters,
                AppScene::StoreThemes => boxxy_store::StoreTab::Themes,
                AppScene::StoreSkills => boxxy_store::StoreTab::Skills,
                _ => boxxy_store::StoreTab::Updates,
            };
            let mut slot = state.store_demo.borrow_mut();
            let dlg = slot.get_or_insert_with(|| boxxy_store::demo_store_state(tab));
            return boxxy_store::store_dialog_view(dlg, &kit, |s: &mut BootstrapState, act| {
                if let Some(ref mut d) = *s.store_demo.borrow_mut() {
                    let _ = d.apply(act);
                }
            });
        }
        AppScene::WelcomeDialog => {
            let kit = build_boxxy_kit("boxxy-dark", false, None, true);
            let tok = boxxy_tokens(&kit);
            let wel = state.welcome_demo.borrow();
            let overlay = boxxy_window::welcome_dialog_view(
                &wel,
                920.0,
                700.0,
                &kit,
                |s: &mut BootstrapState, act| {
                    s.welcome_demo.borrow_mut().apply(act);
                },
            );
            return el()
                .key("welcome-scene-root")
                .w_full()
                .h_full()
                .fill(tok.window_bg)
                .child(overlay.unwrap_or_else(el));
        }
        AppScene::WhatsNewDialog => {
            let kit = build_boxxy_kit("boxxy-dark", false, None, true);
            let tok = boxxy_tokens(&kit);
            let overlay = boxxy_window::whats_new_dialog_view(
                &state.whats_new_demo,
                None,
                920.0,
                700.0,
                &kit,
                |s: &mut BootstrapState, act| {
                    let _ = s.whats_new_demo.apply(act);
                },
            );
            return el()
                .key("whats-new-scene-root")
                .w_full()
                .h_full()
                .fill(tok.window_bg)
                .child(overlay.unwrap_or_else(el));
        }
        AppScene::BoxxyNewsDialog => {
            let kit = build_boxxy_kit("boxxy-dark", false, None, true);
            let tok = boxxy_tokens(&kit);
            let overlay = boxxy_window::boxxy_news_dialog_view(
                &state.news_demo,
                920.0,
                700.0,
                &kit,
                |s: &mut BootstrapState, act| {
                    let _ = s.news_demo.apply(act);
                },
            );
            return el()
                .key("boxxy-news-scene-root")
                .w_full()
                .h_full()
                .fill(tok.window_bg)
                .child(overlay.unwrap_or_else(el));
        }
        AppScene::ToastRegion => {
            let kit = build_boxxy_kit("boxxy-dark", false, None, true);
            let tok = boxxy_tokens(&kit);
            let overlay = boxxy_window::toast_region_view(
                &state.toast_demo,
                &kit,
                |s: &mut BootstrapState, act| {
                    if let boxxy_window::ToastAction::Dismiss { id, .. } = act {
                        let _ = s.toast_demo.dismiss(&id);
                    }
                },
            );
            return el()
                .key("toast-region-scene-root")
                .w_full()
                .h_full()
                .fill(tok.window_bg)
                .child(overlay.unwrap_or_else(el));
        }
    };
    let kit = theme.build_kit(cx.system_dark());
    let tok = boxxy_tokens(&kit);

    let header = row()
        .key("headerbar")
        .w_full()
        .px(16.0)
        .py(10.0)
        .items_center()
        .justify_between()
        .gap(12.0)
        .surface(&tok, Surface::Header)
        .child(
            row()
                .items_center()
                .gap(10.0)
                .child(
                    text("Boxxy Terminal · Rune")
                        .font(type_scale::HEADING)
                        .color(tok.headerbar_fg),
                )
                .child(badge_pill(
                    "theme-id-badge",
                    &tok.theme_name,
                    tok.highlight,
                    tok.highlight_fg,
                    &tok,
                )),
        )
        .child(
            el().key("theme-toggle")
                .role("button")
                .label(format!("Switch theme (current: {})", tok.theme_name))
                .focusable(true)
                .px(12.0)
                .py(5.0)
                .radius(8.0)
                .fill(tok.accent)
                .border(tok.border_width, tok.ink_border)
                .box_shadow(tok.shadow_control)
                .on_press(|s: &mut BootstrapState| {
                    if let AppScene::Theme(t) = s.scene {
                        s.scene = AppScene::Theme(t.next());
                    }
                })
                .child(
                    text("Cycle Theme")
                        .font(type_scale::HEADING)
                        .color(tok.accent_fg),
                ),
        );

    let sidebar = col()
        .key("sidebar-surface")
        .w(210.0)
        .h_full()
        .px(12.0)
        .py(12.0)
        .gap(8.0)
        .surface(&tok, Surface::Sidebar)
        .child(
            text("SIDEBAR SURFACE")
                .font(type_scale::CAPTION_HEADING)
                .color(tok.sidebar_fg.alpha(0.7)),
        )
        .child(sidebar_row(
            "nav-active",
            "Active Tab (accent)",
            tok.accent,
            tok.accent_fg,
            &tok,
            true,
        ))
        .child(sidebar_row(
            "nav-hover",
            "Hover State (surface_hover)",
            tok.surface_hover,
            tok.accent_fg,
            &tok,
            true,
        ))
        .child(sidebar_row(
            "nav-rest",
            "Idle Row (card_bg)",
            tok.card_bg,
            tok.card_fg,
            &tok,
            false,
        ));

    let triad_row = row()
        .gap(8.0)
        .items_center()
        .child(badge_pill(
            "triad-accent",
            "Accent",
            tok.accent,
            tok.accent_fg,
            &tok,
        ))
        .child(badge_pill(
            "triad-secondary",
            "Secondary",
            tok.secondary,
            tok.secondary_fg,
            &tok,
        ))
        .child(badge_pill(
            "triad-highlight",
            "Highlight",
            tok.highlight,
            tok.highlight_fg,
            &tok,
        ));

    let readable_row = row()
        .gap(8.0)
        .items_center()
        .child(subtle_chip(
            "chip-file",
            "@src/main.rs",
            tok.secondary_subtle,
            tok.secondary_readable,
            tok.secondary_readable,
        ))
        .child(subtle_chip(
            "chip-char",
            ":niko-una",
            tok.highlight_subtle,
            tok.highlight_readable,
            tok.highlight_readable,
        ))
        .child(subtle_chip(
            "chip-search",
            "search match",
            tok.search_match_bg,
            tok.search_match_fg,
            tok.highlight,
        ));

    let status_row = row()
        .gap(8.0)
        .items_center()
        .child(badge_pill(
            "status-ok",
            "Success",
            tok.success_bg,
            tok.success_fg,
            &tok,
        ))
        .child(badge_pill(
            "status-warn",
            "Warning",
            tok.warning_bg,
            tok.warning_fg,
            &tok,
        ))
        .child(badge_pill(
            "status-err",
            "Destructive",
            tok.destructive_bg,
            tok.destructive_fg,
            &tok,
        ))
        .child(
            text("+42")
                .font(type_scale::HEADING)
                .color(tok.success_text),
        )
        .child(
            text("-12")
                .font(type_scale::HEADING)
                .color(tok.destructive_text),
        );

    let main_card = col()
        .key("showcase-card")
        .w_full()
        .px(16.0)
        .py(16.0)
        .gap(12.0)
        .radius(kit.radius.md)
        .fill(tok.card_bg)
        .border(tok.border_width, tok.ink_border)
        .box_shadow(tok.shadow_card)
        .child(
            text(theme.subtitle())
                .shrink()
                .font(type_scale::BODY)
                .color(tok.card_fg),
        )
        .child(triad_row)
        .child(readable_row)
        .child(status_row);

    let popover_preview = row()
        .key("popover-preview")
        .w_full()
        .px(12.0)
        .py(12.0)
        .items_center()
        .justify_between()
        .gap(10.0)
        .radius(kit.radius.md)
        .surface(&tok, Surface::Popup)
        .child(
            text("Popover / Dialog Surface (popover_bg == sidebar_bg)")
                .shrink()
                .font(type_scale::BODY)
                .color(tok.popover_fg),
        )
        .child(
            el().key("popover-inner-btn")
                .px(10.0)
                .py(4.0)
                .radius(6.0)
                .fill(tok.card_bg)
                .border(tok.border_width, tok.ink_border)
                .box_shadow(tok.shadow_control)
                .child(
                    text("Card Action")
                        .font(type_scale::HEADING)
                        .color(tok.card_fg),
                ),
        );

    let content = col()
        .key("content-pane")
        .grow(1.0)
        .min_w(0.0)
        .min_h(0.0)
        .h_full()
        .px(16.0)
        .py(16.0)
        .gap(14.0)
        .fill(tok.window_bg)
        .child(main_card)
        .child(popover_preview);

    col()
        .key("root")
        .w_full()
        .h_full()
        .min_h(0.0)
        .fill(tok.window_bg)
        .child(header)
        .child(el().w_full().h(tok.chrome_border).fill(tok.ink_border))
        .child(
            row()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(sidebar)
                .child(el().w(tok.chrome_border).h_full().fill(tok.ink_border))
                .child(content),
        )
}

fn build_app(initial_req: Option<boxxy_cli::LaunchRequest>) -> App<BootstrapState> {
    let has_initial_req = initial_req.is_some();
    let replace = initial_req.as_ref().is_some_and(|r| r.replace_existing);
    let first_shell = initial_req.map_or_default(ShellLaunch::from);
    let app_state = boxxy_settings::AppState::load();
    let window_size = (
        app_state.window_width as f32,
        app_state.window_height as f32,
    );
    let spec = AppSpec::<BootstrapState> {
        scenes: &[
            ("live", |s| {
                s.scene = AppScene::Live;
            }),
            ("boxxy-dark", |s| {
                s.scene = AppScene::Theme(ShowcaseTheme::BoxxyDark);
            }),
            ("boxxy-light", |s| {
                s.scene = AppScene::Theme(ShowcaseTheme::BoxxyLight);
            }),
            ("accent-override", |s| {
                s.scene = AppScene::Theme(ShowcaseTheme::AccentOverride);
            }),
            ("community-pastel", |s| {
                s.scene = AppScene::Theme(ShowcaseTheme::CommunityPastel);
            }),
            ("icon-sheet", |s| {
                s.scene = AppScene::IconSheet;
            }),
            ("widgets-dark", |s| {
                s.scene = AppScene::WidgetsDark;
            }),
            ("widgets-light", |s| {
                s.scene = AppScene::WidgetsLight;
            }),
            ("widgets-soft-dark", |s| {
                s.scene = AppScene::WidgetsSoft { dark: true };
            }),
            ("widgets-soft-light", |s| {
                s.scene = AppScene::WidgetsSoft { dark: false };
            }),
            ("widgets-glass-dark", |s| {
                s.scene = AppScene::WidgetsGlass { dark: true };
            }),
            ("widgets-glass-light", |s| {
                s.scene = AppScene::WidgetsGlass { dark: false };
            }),
            ("terminal-grid", |s| {
                s.scene = AppScene::TerminalGrid;
            }),
            ("shader-crt", |s| {
                s.scene = AppScene::ShaderCrt;
            }),
            ("shader-cursor", |s| {
                s.scene = AppScene::ShaderCursor;
            }),
            ("split-tree", |s| {
                s.scene = AppScene::SplitTree;
            }),
            ("context-menu", |s| {
                s.scene = AppScene::ContextMenu;
            }),
            ("window-shell", |s| {
                s.scene = AppScene::WindowShell;
            }),
            ("tab-menu", |s| {
                s.scene = AppScene::TabMenu;
            }),
            ("tab-overview", |s| {
                s.scene = AppScene::TabOverview;
            }),
            ("chromeless-sidebar", |s| {
                s.scene = AppScene::ChromelessSidebar;
            }),
            ("frosted-glass", |s| {
                s.scene = AppScene::FrostedGlass;
            }),
            ("glass-window-dark", |s| glass_scene::show(s, true, false)),
            ("glass-window-light", |s| glass_scene::show(s, false, false)),
            ("glass-dialog-dark", |s| glass_scene::show(s, true, true)),
            ("glass-dialog-light", |s| glass_scene::show(s, false, true)),
            ("close-dialog", |s| {
                s.scene = AppScene::CloseDialog;
            }),
            ("update-dialog", |s| {
                s.scene = AppScene::UpdateDialog;
            }),
            ("update-restart", |s| {
                s.scene = AppScene::UpdateRestart;
            }),
            ("background-shells", |s| {
                s.scene = AppScene::BackgroundShells;
            }),
            ("viewer-split", |s| {
                s.scene = AppScene::ViewerSplit;
            }),
            ("viewer-compact", |s| {
                s.scene = AppScene::ViewerCompact;
            }),
            ("claw-picker", |s| {
                s.scene = AppScene::ClawPicker;
            }),
            ("claw-overlay", |s| {
                s.scene = AppScene::ClawOverlay;
            }),
            ("claw-live", |s| claw_scene::show(s, false)),
            ("claw-live-proposal", |s| claw_scene::show(s, true)),
            ("claw-live-always-allow", claw_scene::show_always_allow),
            ("claw-live-trust-folder", claw_scene::show_trust_folder),
            ("claw-live-edit", claw_scene::show_edit_proposal),
            ("claw-live-bookmark", claw_scene::show_bookmark),
            ("claw-live-composer", |s| {
                claw_scene::show_composer(s, false);
            }),
            ("claw-live-vibe", |s| claw_scene::show_composer(s, true)),
            ("claw-live-commands", |s| {
                claw_scene::show_suggestions(s, "/");
            }),
            ("claw-live-files", |s| {
                claw_scene::show_suggestions(s, "Look at @main");
            }),
            ("claw-live-peers", |s| {
                claw_scene::show_suggestions(s, "Ask :");
            }),
            ("claw-live-resume", |s| {
                claw_scene::show_suggestions(s, "/resume ");
            }),
            ("claw-live-btw-ask", |s| {
                claw_scene::show_btw(s, claw_scene::BtwScene::Ask);
            }),
            ("claw-live-btw-loading", |s| {
                claw_scene::show_btw(s, claw_scene::BtwScene::Loading);
            }),
            ("claw-live-btw-answer", |s| {
                claw_scene::show_btw(s, claw_scene::BtwScene::Answer);
            }),
            ("claw-live-btw-error", |s| {
                claw_scene::show_btw(s, claw_scene::BtwScene::Error);
            }),
            ("claw-live-btw-unread", |s| {
                claw_scene::show_btw(s, claw_scene::BtwScene::Unread);
            }),
            ("claw-live-picker", claw_scene::show_picker),
            ("claw-live-recent", sidebar_scene::show_recent),
            ("claw-live-recent-menu", sidebar_scene::show_recent_menu),
            ("claw-live-folder", sidebar_scene::show_folder_offer),
            ("claw-live-rows", |s| claw_scene::show_every_row(s, false)),
            ("claw-live-rows-open", |s| {
                claw_scene::show_every_row(s, true);
            }),
            ("claw-live-media", media_scene::show_media),
            ("claw-live-lightbox", media_scene::show_lightbox),
            ("claw-live-media-menu", media_scene::show_media_menu),
            ("sidebar-empty", |s| show_sidebar(s, SidebarScene::Empty)),
            ("sidebar-past", |s| show_sidebar(s, SidebarScene::Past)),
            ("sidebar-menu", |s| show_sidebar(s, SidebarScene::Menu)),
            ("sidebar-menu-open", |s| {
                show_sidebar(s, SidebarScene::MenuOpen);
            }),
            ("sidebar-active", |s| show_sidebar(s, SidebarScene::Active)),
            ("sidebar-history", |s| {
                show_sidebar(s, SidebarScene::History);
            }),
            ("sidebar-card", |s| show_sidebar(s, SidebarScene::Card)),
            ("sidebar-commands", |s| {
                show_sidebar(s, SidebarScene::Commands);
            }),
            ("sidebar-incognito", |s| {
                show_sidebar(s, SidebarScene::Incognito);
            }),
            ("sidebar-colors", |s| {
                show_sidebar(s, SidebarScene::Empty);
                s.live.show_terminal_colors();
            }),
            ("sidebar-bookmarks", |s| {
                show_bookmarks(s, BookmarksScene::List);
            }),
            ("sidebar-bookmarks-empty", |s| {
                show_bookmarks(s, BookmarksScene::Empty);
            }),
            ("sidebar-bookmarks-none", |s| {
                show_bookmarks(s, BookmarksScene::NoResults);
            }),
            ("sidebar-bookmarks-menu", |s| {
                show_bookmarks(s, BookmarksScene::Menu);
            }),
            ("sidebar-bookmarks-rename", |s| {
                show_bookmarks(s, BookmarksScene::Rename);
            }),
            ("sidebar-bookmarks-drag", |s| {
                show_bookmarks(s, BookmarksScene::Drag);
            }),
            ("sidebar-bookmarks-delete", |s| {
                show_bookmarks(s, BookmarksScene::Delete);
            }),
            ("claw-ui", |s| {
                s.scene = AppScene::ClawUi;
            }),
            ("command-palette", |s| {
                s.scene = AppScene::CommandPalette { dark: true };
            }),
            ("command-palette-light", |s| {
                s.scene = AppScene::CommandPalette { dark: false };
            }),
            ("command-palette-bookmarks", |s| {
                s.scene = AppScene::CommandPalette { dark: true };
                s.palette_demo.set_query("bookmark");
            }),
            ("command-palette-empty", |s| {
                s.scene = AppScene::CommandPalette { dark: true };
                s.palette_demo.set_query("zzzzqq");
            }),
            ("model-selector", |s| {
                s.scene = AppScene::ModelSelector;
            }),
            ("bookmarks-editor", |s| {
                show_bookmark_editor(s, EditorScene::Edit);
            }),
            ("bookmarks-editor-new", |s| {
                show_bookmark_editor(s, EditorScene::New);
            }),
            ("bookmarks-editor-discard", |s| {
                show_bookmark_editor(s, EditorScene::Discard);
            }),
            ("bookmarks-editor-ai", |s| {
                show_bookmark_editor(s, EditorScene::Generate);
            }),
            ("bookmarks-editor-error", |s| {
                show_bookmark_editor(s, EditorScene::Failed);
            }),
            ("preferences", |s| {
                s.scene = AppScene::Preferences;
                s.prefs_demo.open(
                    boxxy_settings::Settings::default(),
                    Some("appearance"),
                    vec![community_pastel_fixture()],
                );
            }),
            ("preferences-allowed", claw_scene::show_allowed_commands),
            ("preferences-endpoints", claw_scene::show_custom_endpoints),
            ("preferences-add-endpoint", |s| {
                claw_scene::show_custom_endpoints(s);
                let _ =
                    s.prefs_demo
                        .apply_action(boxxy_preferences::PreferencesAction::SetSubpage(
                            boxxy_preferences::PreferencesSubpage::CustomEndpointEditor,
                        ));
            }),
            ("preferences-font", |s| {
                s.scene = AppScene::Preferences;
                s.prefs_demo.open(
                    boxxy_settings::Settings::default(),
                    Some("appearance"),
                    Vec::new(),
                );
                let _ = s
                    .prefs_demo
                    .apply_action(boxxy_preferences::PreferencesAction::OpenFontChooser);
                if let Some(prefs) = s.prefs_demo.inner.as_mut()
                    && let Some(chooser) = prefs.font_chooser.as_mut()
                {
                    chooser.set_families(boxxy_preferences::load_font_families());
                }
            }),
            ("preferences-characters", |s| {
                claw_scene::show_character_preferences(s);
            }),
            ("preferences-crop-picture", |s| {
                claw_scene::show_picture_cropper(s);
            }),
            ("preferences-shortcuts", |s| {
                live_prefs::show_shortcuts(s, None);
            }),
            ("preferences-shortcut", |s| {
                live_prefs::show_shortcuts(s, Some("Ctrl+Shift+T"));
            }),
            ("preferences-shaders", |s| {
                live_shaders::show_shaders(s, None);
            }),
            ("preferences-shader", |s| {
                live_shaders::show_shaders(s, Some("bundled:bg_boxxy_aurora"));
            }),
            ("preferences-themes", |s| {
                s.scene = AppScene::PreferencesThemes;
                s.prefs_demo.open(
                    boxxy_settings::Settings::default(),
                    Some("themes"),
                    vec![community_pastel_fixture()],
                );
            }),
            ("store-characters", |s| {
                s.scene = AppScene::StoreCharacters;
                *s.store_demo.borrow_mut() = Some(boxxy_store::demo_store_state(
                    boxxy_store::StoreTab::Characters,
                ));
            }),
            ("store-window", |s| {
                show_store(s, boxxy_store::StoreTab::Characters, false);
            }),
            ("store-remove", |s| {
                show_store(s, boxxy_store::StoreTab::Characters, true);
            }),
            ("store-themes-window", |s| {
                show_store(s, boxxy_store::StoreTab::Themes, false);
            }),
            ("store-themes-remove", |s| {
                show_store(s, boxxy_store::StoreTab::Themes, true);
            }),
            ("store-skills-window", |s| {
                show_store(s, boxxy_store::StoreTab::Skills, false);
            }),
            ("store-skills-remove", |s| {
                show_store(s, boxxy_store::StoreTab::Skills, true);
            }),
            ("store-updates-window", |s| {
                show_store(s, boxxy_store::StoreTab::Updates, false);
            }),
            ("store-updates-overwrite", |s| {
                show_store(s, boxxy_store::StoreTab::Updates, true);
            }),
            ("store-themes", |s| {
                s.scene = AppScene::StoreThemes;
                *s.store_demo.borrow_mut() =
                    Some(boxxy_store::demo_store_state(boxxy_store::StoreTab::Themes));
            }),
            ("store-skills", |s| {
                s.scene = AppScene::StoreSkills;
                *s.store_demo.borrow_mut() =
                    Some(boxxy_store::demo_store_state(boxxy_store::StoreTab::Skills));
            }),
            ("store-updates", |s| {
                s.scene = AppScene::StoreUpdates;
                *s.store_demo.borrow_mut() = Some(boxxy_store::demo_store_state(
                    boxxy_store::StoreTab::Updates,
                ));
            }),
            ("welcome-dialog", |s| {
                s.scene = AppScene::WelcomeDialog;
                s.welcome_demo.borrow_mut().open();
            }),
            ("welcome-style", |s| {
                s.scene = AppScene::WelcomeDialog;
                let mut welcome = s.welcome_demo.borrow_mut();
                welcome.open();
                welcome.apply(boxxy_window::WelcomeAction::ChooseStyle);
            }),
            ("whats-new-dialog", |s| {
                s.scene = AppScene::WhatsNewDialog;
                s.whats_new_demo = boxxy_window::demo_whats_new_state();
            }),
            ("whats-new-commit", |s| {
                s.scene = AppScene::WhatsNewDialog;
                s.whats_new_demo = boxxy_window::demo_whats_new_state();
                s.whats_new_demo.selected = Some(0);
            }),
            ("whats-new-loading", |s| {
                s.scene = AppScene::WhatsNewDialog;
                s.whats_new_demo = boxxy_window::demo_whats_new_state();
                s.whats_new_demo.loading = true;
            }),
            ("boxxy-news-dialog", |s| {
                s.scene = AppScene::BoxxyNewsDialog;
                s.news_demo = boxxy_window::demo_boxxy_news_state();
            }),
            ("boxxy-news-article", |s| {
                s.scene = AppScene::BoxxyNewsDialog;
                s.news_demo = boxxy_window::demo_boxxy_news_state();
                let first = s.news_demo.articles[0].id.clone();
                s.news_demo.open(Some(first));
            }),
            ("boxxy-news-empty", |s| {
                s.scene = AppScene::BoxxyNewsDialog;
                s.news_demo = boxxy_window::demo_boxxy_news_state();
                s.news_demo.articles.clear();
            }),
            ("toast-region", |s| {
                s.scene = AppScene::ToastRegion;
                s.toast_demo = boxxy_window::demo_toast_region();
            }),
        ],
        ..app_window::spec(&app_state, window_size)
    };
    let crt_shader = std::sync::Arc::new(
        load_and_compile_shader("bundled:crt_classic").expect("compile bundled:crt_classic"),
    );
    let cursor_shader = std::sync::Arc::new(
        load_and_compile_shader("bundled:cursor_blaze").expect("compile bundled:cursor_blaze"),
    );
    let compositor = BoxxyShaderCompositor::new(move |state: &BootstrapState, mark: u32| {
        match mark {
            MARK_SHADER_CRT => {
                let ctrls = crt_shader
                    .controls
                    .pack_ubo(&std::collections::HashMap::new());
                let mut ext = BoxxyExtUbo::default();
                ext.i_opacity = 1.0;
                ext.i_brightness = 1.0;
                ext.i_full_content = 1.0;
                Some(PaneShaderSlot {
                    shader: crt_shader.clone(),
                    mode: ShaderMode::FullContent,
                    globals: GlobalsUbo::default(),
                    boxxy_ext: ext,
                    user_controls: ctrls,
                    focused: false, // settled for headless --settle snap
                    visible: true,
                    battery_paused: false,
                    seconds_since_event: 0.0,
                    capture_token: 1,
                })
            }
            MARK_SHADER_CURSOR => {
                let ctrls = cursor_shader
                    .controls
                    .pack_ubo(&std::collections::HashMap::new());
                let mut globals = GlobalsUbo::default();
                globals.i_time = 0.08;
                globals.i_time_cursor_change = 0.0;
                globals.i_cursor_visible = 1;
                globals.i_current_cursor = [540.0, 324.0, 21.0, 43.0];
                globals.i_previous_cursor = [1100.0, 520.0, 21.0, 43.0];
                globals.i_current_cursor_color = [0.494, 0.784, 0.408, 1.0];
                let mut ext = BoxxyExtUbo::default();
                ext.i_opacity = 1.0;
                ext.i_brightness = 1.0;
                ext.i_boxxy_character_color = [0.494, 0.784, 0.408, 1.0];
                ext.i_boxxy_highlight_color = [0.961, 0.725, 0.443, 1.0];
                Some(PaneShaderSlot {
                    shader: cursor_shader.clone(),
                    mode: ShaderMode::Background,
                    globals,
                    boxxy_ext: ext,
                    user_controls: ctrls,
                    focused: true,
                    visible: true,
                    battery_paused: false,
                    seconds_since_event: 0.08,
                    capture_token: 1,
                })
            }
            live_mark => state.live.shader_slot_for_mark(live_mark),
        }
    });
    let is_harness = !has_initial_req && harness::is_harness_run();
    let rune_argv: Vec<String> = if is_harness {
        let mut args: Vec<String> = std::env::args().skip(1).collect();
        if !args
            .iter()
            .any(|a| a == "--scroll-bars" || a.starts_with("--scroll-bars="))
        {
            args.splice(
                0..0,
                ["--scroll-bars".to_string(), "when-scrolling".to_string()],
            );
        }
        args
    } else {
        vec!["--scroll-bars".to_string(), "when-scrolling".to_string()]
    };

    let app = App::new_with(spec, move || {
        let state = BootstrapState::default();
        state.live.set_first_shell(first_shell);
        state
    });
    app_window::with_hooks(app)
        .args(rune_argv)
        .maximized(app_state.is_maximized)
        .compositor(compositor)
        .on_ready(move |_tx| {
            startup::spawn_on_ready_hydration();
            if has_initial_req {
                startup::take_launches(replace);
                live_self_update::watch();
            }
        })
        .playground(boxxy_core_widgets::install_core_stories(Playground::new()))
}

fn is_metadata_only_invocation() -> bool {
    std::env::args()
        .skip(1)
        .any(|arg| matches!(arg.as_str(), "--list-scenes" | "--list-stories"))
}

/// Spotlight is a process of its own and needs nothing of the terminal's startup.
fn run_spotlight(
    dev: boxxy_sys_utils::CliDevOverrides,
    args: boxxy_cli::SpotlightArgs,
) -> std::process::ExitCode {
    let debug_context = dev.debug_context;
    boxxy_sys_utils::configure_dev_options(dev);
    logging::init(debug_context);
    boxxy_sys_utils::set_max_runtime_workers(2);
    let action = if args.hide {
        SpotlightAction::Hide
    } else if args.background {
        SpotlightAction::Start
    } else {
        SpotlightAction::Toggle
    };
    boxxy_spotlight::run(SpotlightRequest::from_env(action, args.character), || {
        Box::pin(agent_deployer::ensure_agent_running())
    })
}

fn main() -> std::process::ExitCode {
    // 1. Single-threaded allocator tuning before any threads spawn.
    boxxy_sys_utils::tune_allocator();

    // 2. Fast-exit headless +action CLI dispatch before touching GPU or Rune.
    let launch_request = if harness::is_harness_run() {
        None
    } else {
        match boxxy_cli::dispatch_from_env() {
            boxxy_cli::ParseOutcome::Exit(code) => return code,
            boxxy_cli::ParseOutcome::Launch(req) => Some(req),
            boxxy_cli::ParseOutcome::Spotlight(dev, args) => return run_spotlight(dev, args),
        }
    };

    // 3. Isolated --dev / --instance / --ephemeral / --sync-settings configuration.
    if let Some(ref req) = launch_request {
        boxxy_sys_utils::configure_dev_options(req.dev.clone());
        logging::init(req.dev.debug_context);
        restart_guard::wait_for_restarting_parent(req.replace_existing);
    } else {
        harness::configure();
        logging::init(false);
    }

    // 4. Cap Tokio worker threads to 4 for UI process and hydrate local ENV_API_KEYS before Frame 1.
    boxxy_sys_utils::set_max_runtime_workers(4);
    let _ = startup::hydrate_env_api_keys_sync();

    // 5. Single-instance D-Bus forwarding for non-harness CLI invocations.
    if let Some(ref req) = launch_request
        && !req.replace_existing
    {
        let payload = single_instance::ActivationPayload::from_env_with_request(req.clone());
        if boxxy_sys_utils::runtime().block_on(single_instance::try_forward_to_primary(&payload))
            == Ok(true)
        {
            return std::process::ExitCode::SUCCESS;
        }
    }

    // 6. Background GPU and system font prewarming (skipped on metadata-only --list-scenes / --list-stories).
    if !is_metadata_only_invocation() {
        rune::prewarm_gpu();
        rune::text::prewarm_system_fonts();
    }

    // 7. Restore window size and cached interface font, then follow the desktop's font live.
    // Harness runs keep the defaults so snapshots don't depend on the machine.
    let is_harness = launch_request.is_none();
    if !is_harness {
        boxxy_terminal::register_agent_ensure_hook(agent_deployer::ensure_agent_running);
        boxxy_settings::AppState::init();
    }
    let app = build_app(launch_request);
    if !is_harness {
        // Matches the windows to the desktop entry and its icon.
        rune::set_app_id(boxxy_sys_utils::app_id());
        let handle = app.handle();
        windows::set_raise(windows::MAIN_WINDOW, move |token| match token {
            Some(token) => handle.activate(token),
            None => handle.focus(),
        });
    }
    let _font_watch = (!is_harness).then(|| {
        system_font::follow(
            app.handle(),
            boxxy_settings::AppState::load().interface_font,
        )
    });
    app.run();
    startup::give_back_all_hidden_caches();
    std::process::ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    use rune::{Env, Runtime};

    #[test]
    fn toggle_cycles_through_all_theme_scenes() {
        let env = Env {
            system_dark: true,
            scale: 1.0,
        };
        let mut init = BootstrapState::default();
        init.scene = AppScene::Theme(ShowcaseTheme::BoxxyDark);
        let mut rt = Runtime::new(init, view, (820.0, 420.0), env);
        rt.frame(0.0);
        assert_eq!(rt.state.scene, AppScene::Theme(ShowcaseTheme::BoxxyDark));

        for expected in [
            ShowcaseTheme::BoxxyLight,
            ShowcaseTheme::AccentOverride,
            ShowcaseTheme::CommunityPastel,
            ShowcaseTheme::BoxxyDark,
        ] {
            let (x, y) = rt
                .find("theme-toggle")
                .expect("theme-toggle button present");
            rt.pointer_down(x, y);
            rt.pointer_up(x, y);
            rt.frame(1.0 / 60.0);
            assert_eq!(rt.state.scene, AppScene::Theme(expected));
        }
    }
}
