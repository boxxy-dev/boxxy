//! Pure-Rust Rune view composition for [`LiveSession`] (`AppWindowState` + `CommandPalette` +
//! lazy `PreferencesDialogHost` + lazy `GlobalModelSelectorHost`).

#![forbid(unsafe_code)]

use boxxy_asset_updater::ManualManageTarget;
use boxxy_bookmarks::{BookmarkEditorState, bookmark_editor_view};
use boxxy_claw_protocol::DaemonNotificationTarget;
use boxxy_claw_protocol::character_loader::get_characters_dir;
use boxxy_claw_widget::{CharacterPickerAction, ClawInputBinding, ClawInputHost, OverlayAction};
use boxxy_command_palette::{CommandPaletteState, command_palette_view};
use boxxy_model_selection::{GlobalModelSelectorHost, global_model_selector_view_with_lens};
use boxxy_preferences::{PreferencesLiveControls, preferences_dialog_view_with_controls};
use boxxy_settings::Settings;
use boxxy_store::{StoreAction, StoreOpenRequest};
use boxxy_terminal::{AppMenuAction, PaneAction, TabAction};
use boxxy_themes::{
    ThemeStyle, boxxy_tokens, build_boxxy_kit_styled, kit_over_desktop, kit_with_blur,
};
use boxxy_viewer::{MediaHost, media_host_view};
use boxxy_window::{ToastAction, WindowAction, app_window_view_with_tx};
use rune::{Cx, El, Tx, WindowBackdrop, el};

use crate::live::LiveSession;
use crate::live_appearance::{WindowGlass, is_glass};
use crate::live_palette::CommandHosts;

enum InterceptedWindowRoute {
    PassThrough(WindowAction),
    OpenCommandPalette(Option<WindowAction>),
    OpenPreferences {
        category: Option<String>,
        before: Option<WindowAction>,
    },
    OpenModelSelection {
        character_id: Option<String>,
        open_dreams: bool,
        before: Option<WindowAction>,
    },
    OpenFolder {
        characters_dir: bool,
        before: WindowAction,
    },
}

fn classify_window_route(act: WindowAction) -> InterceptedWindowRoute {
    match act {
        WindowAction::OpenCommandPalette => InterceptedWindowRoute::OpenCommandPalette(None),
        WindowAction::Terminal(TabAction::Pane(PaneAction::Menu(
            _,
            AppMenuAction::CommandPalette,
        ))) => InterceptedWindowRoute::OpenCommandPalette(Some(act)),
        WindowAction::OpenPreferences => InterceptedWindowRoute::OpenPreferences {
            category: None,
            before: None,
        },
        WindowAction::OpenPreferencesPage(category) => InterceptedWindowRoute::OpenPreferences {
            category: Some(category),
            before: None,
        },
        WindowAction::Store(StoreAction::ManageUpdate(ManualManageTarget::PreferencesPage {
            page_id,
        })) => InterceptedWindowRoute::OpenPreferences {
            category: Some(page_id),
            before: Some(WindowAction::Store(StoreAction::Close)),
        },
        WindowAction::Terminal(TabAction::Pane(PaneAction::Menu(
            _,
            AppMenuAction::Preferences,
        ))) => InterceptedWindowRoute::OpenPreferences {
            category: None,
            before: Some(act),
        },
        WindowAction::OpenModelSelection {
            character_id,
            open_dreams,
        } => InterceptedWindowRoute::OpenModelSelection {
            character_id,
            open_dreams,
            before: None,
        },
        WindowAction::Terminal(TabAction::Pane(PaneAction::ClawOverlay(
            _,
            OverlayAction::Picker(ref picker_act),
        ))) => match picker_act {
            CharacterPickerAction::OpenModelSelection(cid) => {
                InterceptedWindowRoute::OpenModelSelection {
                    character_id: cid.clone(),
                    open_dreams: false,
                    before: None,
                }
            }
            CharacterPickerAction::OpenCharactersPreferences => {
                InterceptedWindowRoute::OpenPreferences {
                    category: Some("characters".to_string()),
                    before: None,
                }
            }
            CharacterPickerAction::OpenBoxxyStore => InterceptedWindowRoute::PassThrough(
                WindowAction::OpenStore(StoreOpenRequest::Default),
            ),
            CharacterPickerAction::SelectCharacter(_)
            | CharacterPickerAction::Resume(_)
            | CharacterPickerAction::Choose(_)
            | CharacterPickerAction::Conversation(_)
            | CharacterPickerAction::ShowHistory => InterceptedWindowRoute::PassThrough(act),
        },
        WindowAction::Toast(ToastAction::DaemonTarget {
            ref toast_id,
            ref target,
        }) => {
            let dismiss_only = WindowAction::Toast(ToastAction::Dismiss {
                id: toast_id.clone(),
                reason: boxxy_window::ToastExitReason::ActionInvoked,
            });
            match target {
                DaemonNotificationTarget::OpenModelSelection {
                    character_id,
                    open_dreams,
                } => InterceptedWindowRoute::OpenModelSelection {
                    character_id: character_id.clone(),
                    open_dreams: *open_dreams,
                    before: Some(dismiss_only),
                },
                DaemonNotificationTarget::OpenPreferencesPage(page) => {
                    InterceptedWindowRoute::OpenPreferences {
                        category: Some(page.clone()),
                        before: Some(dismiss_only),
                    }
                }
                DaemonNotificationTarget::OpenCharactersFolder => {
                    InterceptedWindowRoute::OpenFolder {
                        characters_dir: true,
                        before: dismiss_only,
                    }
                }
                DaemonNotificationTarget::OpenClawDataFolder => {
                    InterceptedWindowRoute::OpenFolder {
                        characters_dir: false,
                        before: dismiss_only,
                    }
                }
                DaemonNotificationTarget::FocusPane { .. } => {
                    InterceptedWindowRoute::PassThrough(act)
                }
            }
        }
        other => InterceptedWindowRoute::PassThrough(other),
    }
}

fn spawn_open_daemon_folder(characters_dir: bool) {
    boxxy_sys_utils::runtime().spawn_blocking(move || {
        let dir = if characters_dir {
            get_characters_dir().unwrap_or_else(|_| boxxy_sys_utils::get_config_dir())
        } else {
            boxxy_sys_utils::get_config_dir()
        };
        let _ = std::fs::create_dir_all(&dir);
        let _ = std::process::Command::new("xdg-open").arg(dir).spawn();
    });
}

impl LiveSession {
    /// Renders the live interactive Boxxy Terminal window plus active overlays (`CommandPalette`,
    /// `PreferencesDialogHost`, and `GlobalModelSelectorHost`).
    #[allow(clippy::too_many_arguments, clippy::too_many_lines)]
    pub(crate) fn view<S: 'static>(
        &self,
        palette: &CommandPaletteState,
        prefs_controls: &PreferencesLiveControls,
        model_host: &GlobalModelSelectorHost,
        claw_inputs: &ClawInputHost,
        media: &MediaHost,
        bookmark_editor: Option<&BookmarkEditorState>,
        cx: &mut Cx<S>,
        get_live: impl Fn(&S) -> &Self + Clone + 'static,
        get_palette: impl Fn(&S) -> &CommandPaletteState + Clone + 'static,
        get_palette_mut: impl for<'a> Fn(&'a mut S) -> &'a mut CommandPaletteState + Clone + 'static,
        get_command_hosts: impl for<'a> Fn(&'a mut S) -> CommandHosts<'a> + Clone + 'static,
        get_prefs_controls_mut: impl for<'a> Fn(&'a mut S) -> &'a mut PreferencesLiveControls
        + Clone
        + 'static,
        get_model_host_mut: impl for<'a> Fn(&'a mut S) -> &'a mut GlobalModelSelectorHost
        + Clone
        + 'static,
        get_claw_inputs_mut: impl for<'a> Fn(&'a mut S) -> &'a mut ClawInputHost + Clone + 'static,
        get_media_mut: impl for<'a> Fn(&'a mut S) -> &'a mut MediaHost + Clone + 'static,
        get_bookmark_editor: impl for<'a> Fn(&'a mut S) -> &'a mut Option<BookmarkEditorState>
        + Clone
        + 'static,
    ) -> El {
        // Sizes are fixed points throughout, so desktop text size scales the whole window.
        // Terminal text follows the text scale but not the interface font's size, as in GTK.
        let font_scale = self.interface_font_scale.get();
        cx.zoom(cx.system_text_scale() * font_scale);
        // The keys are for the shell unless a text field or dialog has them. A clicked button must
        // not keep the focus, nor one nearby get it when a focused field goes away: the next Space
        // would press it. What needs the keys after a click asks with `focus_on_press`.
        cx.keyboard_focus_only();
        cx.no_focus_rescue();
        self.reduced_motion.set(cx.is_reduced_motion());
        self.media_open.set(media.is_open());
        let get_live_media = get_live.clone();
        let settings = Settings::load();
        crate::startup::note_system_dark(cx.system_dark());
        let kit = build_boxxy_kit_styled(
            &settings.app_theme_id,
            settings.follow_system_scheme,
            settings.custom_accent_color.as_deref(),
            settings
                .interface_style
                .style_name()
                .and_then(ThemeStyle::from_name),
            cx.system_dark(),
        );
        let desktop_blur = cx.window_backdrop_supported(WindowBackdrop::Blur);
        let kit = kit_with_blur(kit, cx.blur_allowed());
        let kit = kit_over_desktop(kit, desktop_blur && cx.blur_allowed());
        let (is_dark, over_desktop) = {
            let tok = boxxy_tokens(&kit);
            (tok.is_dark, tok.over_desktop)
        };
        let [_, _, vw, vh] = cx.visible_viewport();
        let w = if vw > 1.0 { vw } else { 1040.0 };
        let h = if vh > 1.0 { vh } else { 680.0 };
        let scale = cx.env().scale;
        *self.last_viewport.borrow_mut() = (w, h, scale);
        self.sync_settings_if_changed(&settings, is_dark);
        self.sync_glass(WindowGlass {
            see_through: over_desktop || is_glass(&settings),
            can_blur: desktop_blur,
        });

        let get_w = get_live.clone();
        let get_w_cmd = get_live.clone();
        let get_pm = get_palette_mut.clone();
        let get_pm_cmd = get_palette_mut.clone();
        let get_pc_open = get_prefs_controls_mut.clone();
        let get_pc_cmd = get_prefs_controls_mut.clone();
        let get_mh_open = get_model_host_mut.clone();
        let get_mh_cmd = get_model_host_mut.clone();
        let sys_dark = cx.system_dark();
        let is_maximized = cx.is_maximized();

        let claw_binding = {
            let (get_live, get_inputs) = (get_live.clone(), get_claw_inputs_mut.clone());
            ClawInputBinding::new(
                claw_inputs,
                get_claw_inputs_mut,
                move |s: &mut S, pane_id, event, tx| {
                    let live = get_live(s).clone();
                    live.handle_composer_event(get_inputs(s), pane_id, event, tx)
                },
            )
        };

        let window_el = {
            let mut win = self.window.borrow_mut();
            win.is_maximized = is_maximized;
            for pane in win
                .tabs
                .iter_mut()
                .flat_map(|t| t.terminal.panes.values_mut())
            {
                pane.view.config.font.interface_zoom = font_scale;
            }
            app_window_view_with_tx(
                &mut win,
                w,
                h,
                scale,
                &kit,
                Some(&claw_binding),
                move |s: &mut S, act| match classify_window_route(act) {
                    InterceptedWindowRoute::OpenCommandPalette(before) => {
                        if let Some(pre) = before {
                            get_w(s).handle_window_action(pre);
                        }
                        get_pm(s).open();
                    }
                    InterceptedWindowRoute::OpenPreferences { category, before } => {
                        let live = get_w(s).clone();
                        if let Some(pre) = before {
                            live.handle_window_action(pre);
                        }
                        live.open_preferences_category(
                            category.as_deref(),
                            get_pc_open(s),
                            sys_dark,
                        );
                    }
                    InterceptedWindowRoute::OpenModelSelection {
                        character_id,
                        open_dreams,
                        before,
                    } => {
                        let live = get_w(s).clone();
                        if let Some(pre) = before {
                            live.handle_window_action(pre);
                        }
                        live.open_model_selection(get_mh_open(s), character_id, open_dreams);
                    }
                    InterceptedWindowRoute::OpenFolder {
                        characters_dir,
                        before,
                    } => {
                        get_w(s).handle_window_action(before);
                        spawn_open_daemon_folder(characters_dir);
                    }
                    InterceptedWindowRoute::PassThrough(other) => {
                        get_w(s).handle_window_action(other);
                    }
                },
                move |s: &mut S, act, tx: &mut Tx| match classify_window_route(act) {
                    InterceptedWindowRoute::OpenCommandPalette(before) => {
                        if let Some(pre) = before {
                            get_w_cmd(s).handle_window_cmd::<S>(pre, tx);
                        }
                        get_pm_cmd(s).open();
                    }
                    InterceptedWindowRoute::OpenPreferences { category, before } => {
                        let live = get_w_cmd(s).clone();
                        if let Some(pre) = before {
                            live.handle_window_cmd::<S>(pre, tx);
                        }
                        live.open_preferences_category(
                            category.as_deref(),
                            get_pc_cmd(s),
                            sys_dark,
                        );
                    }
                    InterceptedWindowRoute::OpenModelSelection {
                        character_id,
                        open_dreams,
                        before,
                    } => {
                        let live = get_w_cmd(s).clone();
                        if let Some(pre) = before {
                            live.handle_window_cmd::<S>(pre, tx);
                        }
                        live.open_model_selection(get_mh_cmd(s), character_id, open_dreams);
                    }
                    InterceptedWindowRoute::OpenFolder {
                        characters_dir,
                        before,
                    } => {
                        get_w_cmd(s).handle_window_cmd::<S>(before, tx);
                        spawn_open_daemon_folder(characters_dir);
                    }
                    InterceptedWindowRoute::PassThrough(other) => {
                        get_w_cmd(s).handle_window_cmd::<S>(other, tx);
                    }
                },
            )
        };

        // The window and each overlay are keyed siblings, so that opening or closing an overlay
        // remounts nothing else and it can play its own motion.
        let full = |layer: El| layer.absolute(0.0, 0.0).size(w, h);
        let mut layers = vec![window_el];
        layers.extend(self.btw_dialog([w, h], &kit, &claw_binding, get_live.clone()));

        if let Some(editor) = bookmark_editor {
            let (get_live, get_editor) = (get_live.clone(), get_bookmark_editor.clone());
            layers.push(bookmark_editor_view(
                editor,
                [w, h],
                &kit,
                move |s: &mut S| get_bookmark_editor(s).as_mut(),
                move |s: &mut S, action, tx: &mut Tx| {
                    let live = get_live(s).clone();
                    live.handle_bookmark_editor(get_editor(s), action, tx);
                },
            ));
        }

        // Optional Command Palette overlay.
        if palette.open {
            let get_p_live = get_live.clone();
            let get_pm_pal = get_palette_mut.clone();
            let pal_el = command_palette_view(
                palette,
                kit.clone(),
                get_palette,
                get_palette_mut,
                move |s: &mut S, act, tx: &mut Tx| {
                    if let Some(command) = get_pm_pal(s).apply_action(act, tx) {
                        let live = get_p_live(s).clone();
                        live.run_palette_command::<S>(&command, get_command_hosts(s), tx);
                    }
                },
            );
            if let Some(el_p) = pal_el {
                layers.push(full(el_p));
            }
        }

        // Optional lazy Preferences dialog overlay.
        if self.prefs.borrow().is_open() {
            let get_pr = get_live.clone();
            let get_ctrl_sync = get_prefs_controls_mut.clone();
            let get_mh_pref = get_model_host_mut.clone();
            let shader_preview = self.shader_preview_view::<S>(&settings, is_dark, scale, &kit);
            let prefs = self.prefs.borrow();
            if let Some(pref_el) = preferences_dialog_view_with_controls(
                &prefs,
                prefs_controls,
                shader_preview,
                &kit,
                get_prefs_controls_mut.clone(),
                move |s: &mut S, act| {
                    let preview = act.is_preview();
                    let (sig, synced_state, still_open) = {
                        let live = get_pr(s);
                        let mut host = live.prefs.borrow_mut();
                        let sig = host.apply_action(act);
                        let snapshot = host.inner.as_deref().cloned();
                        (sig, snapshot, host.is_open())
                    };
                    if let Some(ref st) = synced_state {
                        let next_settings = st.settings.clone();
                        if next_settings.background_image_path.is_none()
                            && let Some(old) = Settings::load().background_image_path.clone()
                        {
                            Self::delete_background(old);
                        }
                        if preview {
                            Settings::preview(|cur| *cur = next_settings);
                        } else {
                            let _ = Settings::update(|cur| *cur = next_settings);
                        }
                        get_ctrl_sync(s).sync_from_state(st, sys_dark);
                    }
                    if !still_open {
                        get_pr(s).sync_modal_toast_state(false);
                    }
                    if let Some(signal) = sig {
                        let live = get_pr(s).clone();
                        live.handle_preferences_signal(signal, get_mh_pref(s));
                    }
                    let _ = get_pr(s).sync_integrations();
                },
            ) {
                layers.push(full(pref_el));
            }
        }

        // Optional lazy Global Model Selection dialog overlay (`Option<Box<GlobalModelSelectorState>>`).
        if let Some(dlg_state) = model_host.state() {
            let get_m_live = get_live;
            let get_mh_lens = get_model_host_mut.clone();
            let get_mh_act = get_model_host_mut;
            let get_pc_act = get_prefs_controls_mut;
            if let Some(dlg_el) = global_model_selector_view_with_lens(
                dlg_state,
                &kit,
                move |s: &mut S| get_mh_lens(s).state_mut(),
                move |s: &mut S, act| {
                    let live = get_m_live(s).clone();
                    let open_apis = {
                        let mh = get_mh_act(s);
                        let mut scratch_pc = PreferencesLiveControls::default();
                        live.apply_model_dialog_action(mh, &mut scratch_pc, sys_dark, act);
                        live.prefs.borrow().is_open()
                    };
                    if open_apis {
                        let snap = live.prefs.borrow().inner.as_deref().cloned();
                        if let Some(ref st) = snap {
                            get_pc_act(s).open(st, sys_dark);
                        }
                    }
                },
            ) {
                layers.push(full(dlg_el));
            }
        }

        if media.is_open() {
            layers.extend(media_host_view(
                media,
                &kit,
                [w, h],
                cx.is_reduced_motion(),
                get_media_mut,
                move |s: &mut S, command, tx: &mut Tx| {
                    get_live_media(s).clone().run_media_command(command, tx);
                },
            ));
        }

        el().key("live-root")
            .size(w, h)
            .clip_rounded(0.0)
            .children(layers)
    }
}
