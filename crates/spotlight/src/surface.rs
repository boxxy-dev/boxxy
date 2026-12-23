//! What Spotlight is shown on: a layer-shell overlay (an overlay window on X11), or on GNOME,
//! which has no layer-shell, a borderless window that the Boxxy extension puts in place.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::Instant;

use rune::{
    App, AppHandle, AppSpec, KeyPolicy, OutsideArea, OverlayHandle, OverlayOptions,
    OverlayPlacement, OverlaySpec, Tx, WindowOptions, el,
};

use crate::agent::{self, Command, Event};
use crate::service::{SpotlightAction, SpotlightRequest};
use crate::state::Spotlight;
use crate::view::{on_key, view};

/// The window around the card, which grows and shrinks inside it. The rest is transparent.
pub(crate) const SIZE: (f32, f32) = (800.0, 780.0);
const NAME: &str = "Boxxy Spotlight";

enum Surface {
    Window(AppHandle<Spotlight>),
    Overlay(OverlayHandle<Spotlight>),
}

static SURFACE: OnceLock<Surface> = OnceLock::new();
static SHOWN: AtomicBool = AtomicBool::new(false);
static ASKED_AT: Mutex<Option<Instant>> = Mutex::new(None);

/// The app in the form that this desktop needs.
pub(crate) enum SpotlightApp {
    Window(App<Spotlight>),
    Overlay(App<()>),
}

impl SpotlightApp {
    pub(crate) fn run(self) {
        match self {
            Self::Window(app) => app.run(),
            Self::Overlay(app) => app.run(),
        }
    }
}

pub(crate) fn needs_window(desktop: &str, wayland: bool) -> bool {
    wayland && desktop.split(':').any(|d| d.eq_ignore_ascii_case("GNOME"))
}

pub(crate) fn build() -> SpotlightApp {
    let desktop = std::env::var("XDG_CURRENT_DESKTOP").unwrap_or_default();
    let wayland = std::env::var_os("WAYLAND_DISPLAY").is_some();
    let (app, surface) = if needs_window(&desktop, wayland) {
        let app = window();
        let handle = app.handle();
        (SpotlightApp::Window(app), Surface::Window(handle))
    } else {
        let (app, handle) = overlay();
        (SpotlightApp::Overlay(app), Surface::Overlay(handle))
    };
    let _ = SURFACE.set(surface);
    app
}

pub(crate) fn window() -> App<Spotlight> {
    let mut spec = AppSpec::new(NAME, SIZE, Spotlight::default, view);
    spec.poll = Some(Spotlight::poll);
    spec.on_key = Some(on_key);
    App::new(spec)
        .windowless()
        .window_options(
            WindowOptions::default()
                .visible(false)
                .borderless(true)
                .transparent(true)
                .resizable(false)
                .min_size((0.0, 0.0)),
        )
        .args([])
        .on_ready(|_| log_shown())
        .on_focus(|_, focused, _| {
            if !focused {
                hide();
            }
        })
}

fn overlay() -> (App<()>, OverlayHandle<Spotlight>) {
    let mut app = App::new(AppSpec::new(NAME, SIZE, || (), |(), _| el()))
        .windowless()
        .args([]);
    let options = OverlayOptions {
        placement: Some(OverlayPlacement::FullScreen),
        keys: KeyPolicy::Exclusive,
        // Without it the first show has to wait for the GPU device.
        prewarm: true,
        ..OverlayOptions::default()
    };
    let mut spec = OverlaySpec::new("boxxy-spotlight", SIZE, view)
        .interactive(true)
        .options(options)
        .outside("boxxy-spotlight-outside", |_, _, _| hide());
    spec.poll = Some(Spotlight::poll);
    spec.on_key = Some(on_key);
    let handle = app.overlay(spec, Spotlight::default());
    (app, handle)
}

/// Carries out `request`. Returns false if the app is not built yet.
pub(crate) fn apply(request: SpotlightRequest) -> bool {
    if SURFACE.get().is_none() {
        return false;
    }
    match request.action {
        SpotlightAction::Start => {}
        SpotlightAction::Hide => hide(),
        SpotlightAction::Toggle if !SHOWN.load(Ordering::Relaxed) => show(request),
        SpotlightAction::Toggle => match request.character {
            Some(character) => update(move |s, _| {
                if s.shows(&character) {
                    hide();
                } else {
                    s.options = request.options;
                    s.present(Some(character));
                }
                true
            }),
            None => hide(),
        },
    }
    true
}

/// Changes the state from any thread. `f` returns whether that is visible.
fn update(f: impl FnOnce(&mut Spotlight, &mut Tx) -> bool + Send + 'static) {
    match SURFACE.get() {
        Some(Surface::Window(window)) => window.update_if(f),
        Some(Surface::Overlay(overlay)) => overlay.update_if(f),
        None => {}
    }
}

pub(crate) fn send(event: Event) {
    update(move |s, tx| s.apply(event, tx));
}

/// Call it before [`hide`]: only a visible overlay may pass on the right to take the focus.
pub(crate) fn raise_terminal(by_caller: bool) {
    let raise = move |token| {
        agent::send(Command::RaiseTerminal { by_caller, token });
    };
    match SURFACE.get() {
        Some(Surface::Overlay(overlay)) if !by_caller => overlay.activation_token(raise),
        _ => raise(None),
    }
}

fn show(request: SpotlightRequest) {
    let Some(surface) = SURFACE.get() else {
        return;
    };
    let SpotlightRequest {
        character,
        activation_token: token,
        options,
        ..
    } = request;
    SHOWN.store(true, Ordering::Relaxed);
    *ASKED_AT.lock().unwrap_or_else(PoisonError::into_inner) = Some(Instant::now());
    update(move |s, _| {
        s.options = options;
        s.present(character);
        true
    });
    match surface {
        Surface::Window(window) => match token {
            Some(token) => window.activate(token),
            None => window.open(),
        },
        Surface::Overlay(overlay) => {
            overlay.after_presented(|_, _, _| log_shown());
            overlay.show();
            overlay.request_keys();
            overlay.set_outside(Some(OutsideArea::default()));
        }
    }
}

pub(crate) fn hide() {
    let Some(surface) = SURFACE.get() else {
        return;
    };
    if !SHOWN.swap(false, Ordering::Relaxed) {
        return;
    }
    update(|s, _| {
        s.hidden();
        false
    });
    match surface {
        Surface::Window(window) => window.close(),
        Surface::Overlay(overlay) => {
            overlay.set_outside(None);
            overlay.release_keys();
            overlay.hide();
        }
    }
}

/// Ends the process. The extension or the next `+spotlight` starts another one.
pub(crate) fn quit() {
    update(|_, tx| {
        tx.quit();
        false
    });
}

fn log_shown() {
    let asked = ASKED_AT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    if let Some(asked) = asked {
        log::info!(
            "Spotlight shown after {:.1} ms",
            asked.elapsed().as_secs_f64() * 1000.0
        );
    }
}
