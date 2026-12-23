//! Shaders outside the panes: the catalog and the preview for Preferences, hot reload, and
//! whether the computer runs on battery.

#![forbid(unsafe_code)]

use std::sync::Arc;

use arc_swap::ArcSwap;
use boxxy_agent::daemon::power;
use boxxy_preferences::ui::{PreferencesUiState, SHADER_PREVIEW_SIZE, ShaderSlot};
use boxxy_preferences::{PreferencesAction, PreferencesSubpage};
use boxxy_settings::{PaneMoveHandleMode, Settings};
use boxxy_shaders::{
    AnimationKind, PaneShaderSlot, ShaderSummary, clear_shader_cache, discover_shader_catalog,
    get_shaders_dir, spawn_shader_watcher,
};
use boxxy_terminal::{
    PaneRenderContext, PaneState, set_shader_on_battery_cached, terminal_pane_view,
};
use boxxy_vte::engine::term::RenderState;
use boxxy_vte::terminal::HeadlessTerminal;
use rune::{El, Tx, WakeKey};
use rune_kit::Kit;

use crate::live::{LiveEvent, LiveSession};
use crate::{AppScene, BootstrapState};

const WAKE_SHADER_PREVIEW: WakeKey = WakeKey::new(0xB0CC_0609);
/// Time between two events in the preview, such as a jump of its cursor.
const EVENT_SECS: f64 = 1.5;
/// How long the preview outlives its page, which is still sliding away.
const LINGER_SECS: f64 = 0.4;
/// Where the preview's cursor goes, as rows and columns from 1.
const STOPS: [(u8, u8); 5] = [(8, 3), (3, 34), (6, 12), (1, 24), (8, 22)];
const SAMPLE: &str = "\x1b[1;34m~/projects/boxxy\x1b[0m \x1b[35mmain\x1b[0m\r\n\
\x1b[32m$\x1b[0m cargo build --release\r\n\
\x1b[1;32m   Compiling\x1b[0m boxxy-shaders v2.0.0\r\n\
\x1b[1;32m   Compiling\x1b[0m boxxy-terminal v2.0.0\r\n\
\x1b[1;32m    Finished\x1b[0m `release` in \x1b[33m4.20s\x1b[0m\r\n\
\x1b[32m$\x1b[0m echo \x1b[36m\"hello, space\"\x1b[0m\r\n\
hello, space\r\n\
\x1b[32m$\x1b[0m ";

pub(crate) enum ShadersUpdate {
    Catalog(Vec<ShaderSummary>),
    /// Files in the shaders folder changed.
    FilesChanged,
    /// Shaders may have to go on after a pause.
    PowerChanged,
}

/// A terminal without a shell that shows the effect whose settings are open.
pub(crate) struct ShaderPreview {
    pane: PaneState,
    terminal: HeadlessTerminal,
    screen: Arc<ArcSwap<RenderState>>,
    stop: usize,
    next_event: Option<f64>,
    closes_at: Option<f64>,
    settings: Option<(Arc<Settings>, bool)>,
    /// The effect on show.
    effect: Option<(ShaderSlot, String)>,
}

impl ShaderPreview {
    fn new() -> Self {
        let mut terminal = HeadlessTerminal::new(90, 12);
        terminal.feed(SAMPLE.as_bytes());
        let screen = Arc::new(ArcSwap::from_pointee(terminal.render_state()));
        Self {
            pane: PaneState::new_with_render_state("shader-preview", screen.clone()),
            terminal,
            screen,
            stop: 0,
            next_event: None,
            closes_at: None,
            settings: None,
            effect: None,
        }
    }

    fn sync(&mut self, settings: &Arc<Settings>, is_dark: bool, slot: ShaderSlot, id: &str) {
        let unchanged = self
            .settings
            .as_ref()
            .is_some_and(|(known, dark)| Arc::ptr_eq(known, settings) && *dark == is_dark)
            && self
                .effect
                .as_ref()
                .is_some_and(|(known, shown)| *known == slot && shown == id);
        if unchanged {
            return;
        }
        self.settings = Some((settings.clone(), is_dark));
        self.effect = Some((slot, id.to_string()));
        let only = |wanted| (slot == wanted).then(|| id.to_string());
        // It also shows effects that are not in use, or paused.
        let shown = Settings {
            enable_shaders: true,
            screen_shader: only(ShaderSlot::Screen),
            cursor_shader: only(ShaderSlot::Cursor),
            pause_shaders_on_battery: false,
            font_size: 11,
            padding: 12,
            opacity: 1.0,
            cursor_blinking: false,
            ..(**settings).clone()
        };
        self.pane.apply_settings(&shown, is_dark);
    }

    /// Whether the effect sleeps until something happens in the terminal.
    fn waits_for_events(&self) -> bool {
        let shaders = &self.pane.shaders;
        [&shaders.screen, &shaders.cursor]
            .into_iter()
            .flatten()
            .any(|active| {
                let shader = &active.shader;
                shader.capabilities.effective_animation(&shader.metadata) == AnimationKind::OnEvent
            })
    }

    /// Gives the effect something to react to: a jump of the cursor, or a key and a failed command.
    fn play_event(&mut self) {
        let shaders = &mut self.pane.shaders;
        let now = shaders.elapsed_secs();
        if shaders.cursor.is_none() {
            shaders.osc133_command = (3, 1, now);
            shaders.last_keystroke_secs = Some(now);
            return;
        }
        self.stop = (self.stop + 1) % STOPS.len();
        let (row, column) = STOPS[self.stop];
        self.terminal
            .feed(format!("\x1b[{row};{column}H").as_bytes());
        let generation = self.screen.load().generation + 1;
        let mut next = RenderState::default();
        next.update_from(&mut self.terminal.term, generation);
        self.screen.store(Arc::new(next));
    }

    pub(crate) fn slot(&self, mark: u32) -> Option<PaneShaderSlot> {
        let now = self.pane.shaders.elapsed_secs();
        self.pane.build_shader_slot(mark, now)
    }
}

impl LiveSession {
    /// Reloads shaders whose files change, and notices when the computer goes on battery.
    pub(crate) fn watch_shaders(&self) {
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn(async move {
            let watcher =
                tokio::task::spawn_blocking(|| spawn_shader_watcher(&get_shaders_dir())).await;
            let Ok(Some((_guard, mut changes))) = watcher else {
                return;
            };
            while changes.recv().await.is_some() && !updates.is_closed() {
                clear_shader_cache();
                updates.send(LiveEvent::Shaders(ShadersUpdate::FilesChanged));
            }
        });

        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn(async move {
            let (tx, monitor) = power::channel();
            let mut changes = monitor.subscribe();
            if let Err(err) = power::start(tx).await {
                log::warn!("Shaders cannot pause on battery: {err}");
            }
            loop {
                set_shader_on_battery_cached(*changes.borrow_and_update());
                updates.send(LiveEvent::Shaders(ShadersUpdate::PowerChanged));
                if changes.changed().await.is_err() || updates.is_closed() {
                    return;
                }
            }
        });
    }

    pub(crate) fn load_shader_catalog(&self) {
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn_blocking(move || {
            let catalog = discover_shader_catalog();
            updates.send(LiveEvent::Shaders(ShadersUpdate::Catalog(catalog)));
        });
    }

    pub(crate) fn handle_shaders_update(&self, update: ShadersUpdate) {
        match update {
            ShadersUpdate::Catalog(catalog) => {
                if let Some(prefs) = self.prefs.borrow_mut().inner.as_mut() {
                    prefs.set_shaders(catalog);
                }
            }
            ShadersUpdate::FilesChanged => self.shaders_changed(),
            ShadersUpdate::PowerChanged => {}
        }
    }

    /// Takes the shaders again after [`clear_shader_cache`].
    pub(crate) fn shaders_changed(&self) {
        let settings = Settings::load();
        for tab in &mut self.window.borrow_mut().tabs {
            for pane in tab.terminal.panes.values_mut() {
                pane.apply_shader_settings(&settings);
            }
        }
        if let Some(preview) = self.shader_preview.borrow_mut().as_mut() {
            preview.settings = None;
        }
        if self.prefs.borrow().is_open() {
            self.load_shader_catalog();
        }
    }

    /// The picture at the top of an effect's settings, while those are open.
    pub(crate) fn shader_preview_view<S: 'static>(
        &self,
        settings: &Arc<Settings>,
        is_dark: bool,
        scale: f32,
        kit: &Kit,
    ) -> Option<El> {
        let prefs = self.prefs.borrow();
        let effect = prefs.inner.as_ref()?.shown_shader()?;
        let mut preview = self.shader_preview.borrow_mut();
        let preview = preview.get_or_insert_with(ShaderPreview::new);
        preview.sync(settings, is_dark, ShaderSlot::of(effect), &effect.id);
        let [width, height] = SHADER_PREVIEW_SIZE;
        let context = PaneRenderContext {
            tab_id: "shader-preview".to_string(),
            is_active: true,
            keyboard_elsewhere: false,
            has_splits: false,
            pane_move_handle: PaneMoveHandleMode::Never,
            active_drop_zone: None,
            dim_inactive: false,
            scale,
            width,
            height,
        };
        Some(terminal_pane_view(
            &mut preview.pane,
            &context,
            kit,
            |_: &mut S, _| {},
        ))
    }

    /// Keeps effects that wait for events busy in the preview, and drops it after its page closed.
    pub(crate) fn tick_shader_preview(&self, now: f64, tx: &mut Tx) -> bool {
        let mut slot = self.shader_preview.borrow_mut();
        let Some(preview) = slot.as_mut() else {
            return false;
        };
        let prefs = self.prefs.borrow();
        let is_shown = prefs
            .inner
            .as_deref()
            .and_then(PreferencesUiState::shown_shader)
            .is_some();
        if !is_shown {
            let closes_at = *preview.closes_at.get_or_insert(now + LINGER_SECS);
            if now + 1e-4 >= closes_at {
                *slot = None;
                tx.cancel_wake(WAKE_SHADER_PREVIEW);
            } else {
                tx.wake_at_key(WAKE_SHADER_PREVIEW, closes_at);
            }
            return false;
        }
        preview.closes_at = None;
        let plays = preview.waits_for_events()
            && !self.reduced_motion.get()
            && self.window.borrow().window_visible;
        if !plays {
            if preview.next_event.take().is_some() {
                tx.cancel_wake(WAKE_SHADER_PREVIEW);
            }
            return false;
        }
        let due = preview.next_event.unwrap_or(now + 0.4);
        let is_due = now + 1e-4 >= due;
        if is_due {
            preview.play_event();
        }
        let next = if is_due { now + EVENT_SECS } else { due };
        preview.next_event = Some(next);
        tx.wake_at_key(WAKE_SHADER_PREVIEW, next);
        is_due
    }
}

/// Preferences > Shaders, or the settings of one effect, for the `preferences-shader*` scenes.
pub(crate) fn show_shaders(s: &mut BootstrapState, effect: Option<&str>) {
    s.scene = AppScene::Live;
    Settings::preview(|settings| {
        *settings = Settings {
            enable_shaders: true,
            screen_shader: Some("bundled:bg_boxxy_aurora".to_string()),
            cursor_shader: Some("bundled:cursor_blaze".to_string()),
            ..Settings::default()
        };
    });
    s.live
        .open_preferences_category(Some("shaders"), &mut s.live_prefs_controls, true);
    let mut prefs = s.live.prefs.borrow_mut();
    if let Some(prefs) = prefs.inner.as_mut() {
        prefs.set_shaders(discover_shader_catalog());
    }
    if let Some(id) = effect.map(str::to_string) {
        let _ = prefs.apply_action(PreferencesAction::SetSubpage(PreferencesSubpage::Shader {
            id,
        }));
    }
}

#[cfg(test)]
#[path = "live_shaders_tests.rs"]
mod tests;
