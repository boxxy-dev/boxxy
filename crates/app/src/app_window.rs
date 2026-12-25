//! What every native window of the app has in common, and opening more of them.

#![forbid(unsafe_code)]

use std::sync::Mutex;

use boxxy_settings::{AppState, Settings};
use boxxy_shaders::BoxxyShaderCompositor;
use rune::{App, AppSpec, BlurPolicy, CpuFirst, WindowSpec};

use crate::live::LiveSession;
use crate::system_font::{InterfaceFont, MONO_FAMILIES};
use crate::{AppScene, BootstrapState, live_appearance, view, windows};

/// `AppSpec::families` is `&'static`, so each list the desktop asks for is kept for good.
fn sans_families(app_state: &AppState) -> &'static str {
    static KNOWN: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());
    let wanted = InterfaceFont::cached(app_state).sans_families();
    let mut known = KNOWN
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(families) = known.iter().find(|f| **f == wanted) {
        return families;
    }
    let families: &'static str = Box::leak(wanted.into_boxed_str());
    known.push(families);
    families
}

pub(crate) fn spec(app_state: &AppState, size: (f32, f32)) -> AppSpec<BootstrapState> {
    AppSpec {
        setup: Some(|s: &mut BootstrapState, waker: rune::Waker| {
            if s.scene == AppScene::Live {
                s.live.start(waker);
            }
        }),
        poll: Some(|s: &mut BootstrapState, t: f64, tx: &mut rune::Tx| {
            if s.scene == AppScene::Live {
                s.live.poll::<BootstrapState>(
                    &mut s.live_palette,
                    &mut s.live_model_selector,
                    &mut s.live_claw,
                    &mut s.live_media,
                    &mut s.live_bookmark_editor,
                    t,
                    tx,
                )
            } else {
                false
            }
        }),
        on_key: Some(
            |s: &mut BootstrapState, ev: &rune::KeyEvent, tx: &mut rune::Tx| {
                if s.scene == AppScene::Live {
                    s.live.handle_key::<BootstrapState>(
                        &mut s.live_palette,
                        &s.live_model_selector,
                        &mut s.live_claw,
                        ev,
                        tx,
                    )
                } else {
                    false
                }
            },
        ),
        families: (sans_families(app_state), MONO_FAMILIES),
        ..AppSpec::new("Boxxy Terminal", size, BootstrapState::default, view)
    }
}

pub(crate) fn with_hooks(app: App<BootstrapState>) -> App<BootstrapState> {
    app.titlebar(
        rune::Titlebar::new(boxxy_window::HEADERBAR_HEIGHT)
            .controls(false)
            .own_frame(true),
    )
    .transparent(live_appearance::starts_see_through(&Settings::load()))
    .cpu_first(CpuFirst::Auto)
    .blur_policy(BlurPolicy::Auto)
    .on_window_geometry(|s: &mut BootstrapState, geometry, _tx| {
        let mut snapshot = s.live.window_snapshot.get();
        snapshot.record(geometry);
        s.live.window_snapshot.set(snapshot);
        false
    })
    .on_close_request(|s: &mut BootstrapState, tx| {
        if s.scene != AppScene::Live {
            return rune::CloseResponse::Close;
        }
        let live = s.live.clone();
        live.desktop_asked_to_close(s, tx);
        rune::CloseResponse::Defer
    })
    .on_close(|s: &mut BootstrapState, _tx| {
        s.live.window_snapshot.get().save();
        windows::closed(&s.live);
    })
    .modifier_keys()
    .on_key_capture(
        |s: &mut BootstrapState, ev: &rune::KeyEvent, tx: &mut rune::Tx| {
            if s.scene == AppScene::Live {
                let handled = s.live.handle_key_capture::<BootstrapState>(
                    &mut s.live_palette,
                    &mut s.live_prefs_controls,
                    &mut s.live_model_selector,
                    ev,
                    tx,
                );
                s.live.sync_claw_inputs(&mut s.live_claw);
                handled
            } else {
                false
            }
        },
    )
    .on_key_up_capture(
        |s: &mut BootstrapState, ev: &rune::KeyEvent, tx: &mut rune::Tx| {
            if s.scene == AppScene::Live {
                s.live
                    .handle_key_up(&s.live_palette, &s.live_model_selector, ev, tx)
            } else {
                false
            }
        },
    )
    .on_modifiers(
        |s: &mut BootstrapState, mods: rune::Mods, tx: &mut rune::Tx| {
            if s.scene == AppScene::Live {
                s.live.handle_modifiers(mods, tx);
            } else {
                tx.live_only();
            }
        },
    )
    .on_ime(
        |s: &mut BootstrapState, ime: &rune::Ime, tx: &mut rune::Tx| {
            if s.scene == AppScene::Live {
                s.live.handle_ime(
                    &s.live_palette,
                    &s.live_model_selector,
                    &mut s.live_claw,
                    ime,
                    tx,
                )
            } else {
                false
            }
        },
    )
    .on_focus(|s: &mut BootstrapState, focused: bool, tx: &mut rune::Tx| {
        if s.scene == AppScene::Live {
            s.live.handle_window_focus(focused, tx);
        } else {
            tx.live_only();
        }
    })
    .on_visibility(|s: &mut BootstrapState, visible: bool, tx: &mut rune::Tx| {
        if s.scene == AppScene::Live {
            s.live.handle_window_visibility(visible, tx);
        } else {
            tx.live_only();
        }
    })
    .on_clipboard_change(|s: &mut BootstrapState, tx: &mut rune::Tx| {
        if s.scene == AppScene::Live {
            s.live.handle_clipboard_change(tx);
        } else {
            tx.live_only();
        }
    })
}

/// Opens a native window for `live`, at `position` in physical desktop pixels where the window
/// system allows it.
pub(crate) fn open(live: LiveSession, size: Option<(i32, i32)>, position: Option<(i32, i32)>) {
    let app_state = AppState::load();
    let (width, height) = size.unwrap_or((app_state.window_width, app_state.window_height));
    let key = live.window.borrow().window_id.clone();
    let spec = spec(&app_state, (width as f32, height as f32));
    let app = App::new_with(spec, move || BootstrapState {
        live,
        ..BootstrapState::default()
    });
    let app = with_hooks(app).compositor(BoxxyShaderCompositor::new(
        |state: &BootstrapState, mark: u32| state.live.shader_slot_for_mark(mark),
    ));
    let mut window = WindowSpec::from_app(key.clone(), app);
    window.options.position = position;
    let handle = rune::open_window(window);
    windows::set_raise(&key, move |token| match token {
        Some(token) => handle.activate(token),
        None => handle.focus(),
    });
}
