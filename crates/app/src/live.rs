//! Live interactive Boxxy Terminal runtime state (`AppScene::Live`):
//! Connects `AppWindowState` to `boxxy-agent` via `AgentManager`, spawns real host PTYs
//! (`spawn_new_pty`), routes keyboard input & global shortcuts (`Ctrl+Shift+P` Command Palette,
//! `Ctrl+,` Preferences, `Ctrl+Shift+T` New Tab, `Ctrl+Shift+G` Tab Overview, `Ctrl+Shift+S`
//! Boxxy Store), and wakes Rune's `poll` loop strictly on real PTY/daemon events (0 Hz idle).

#![forbid(unsafe_code)]

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use boxxy_bookmarks::{Bookmark, BookmarkDraft, BookmarkEditorState, BookmarkEntry};
use boxxy_claw_protocol::DaemonNotification;
use boxxy_claw_protocol::characters::CharacterInfo;
use boxxy_claw_widget::{ClawInputHost, OverlayAction};
use boxxy_command_palette::CommandPaletteState;
use boxxy_model_selection::GlobalModelSelectorHost;
use boxxy_preferences::{Integration, IntegrationRow, PreferencesDialogHost};
use boxxy_settings::{AppState, Settings};
use boxxy_shaders::PaneShaderSlot;
use boxxy_terminal::events::PaneOutput;
use boxxy_terminal::pane::spawn::SpawnedPty;
use boxxy_terminal::{PaneAction, PaneState, TabAction, new_pane_id};
use boxxy_themes::app_theme::discover_community_themes;
use boxxy_viewer::{MediaHost, ViewerEffect};
use boxxy_vte::engine::event::Event as VteEvent;
use boxxy_vte::engine::event_loop::Msg as VteLoopMsg;
use boxxy_window::{
    AppWindowState, CloseScope, OVERVIEW_SCROLL_KEY, PaletteAction, SidebarTab, TAB_SCROLL_KEY,
    TabBarAction, TabOverviewAction, ToastAction, ToastItem, ToastKind, UpdateAction, WindowAction,
    WindowTab, deserves_bell, overview_card_key,
};
use rune::{Tx, WakeKey, Waker};
use uuid::Uuid;

use crate::claw_completion::ResumeSessions;
use crate::live_appearance::{AppearanceUpdate, WindowGlass, is_glass, random_tab_color};
use crate::live_claw::{ClawOpener, ClawUpdate};
use crate::live_close::{CoveringHosts, ShellRunner, ShellUpdate};
use crate::live_history::{HistorySync, SessionChange};
use crate::live_launch::ShellLaunch;
use crate::live_news::{NewsRunner, NewsUpdate};
use crate::live_prefs::PrefsUpdate;
use crate::live_self_update::{UpdateNews, UpdateRunner};
use crate::live_shaders::{ShaderPreview, ShadersUpdate};
use crate::live_sidebar::SidebarSync;
use crate::live_store::{StoreJobs, StoreUpdate};
use crate::single_instance::ActivationPayload;
use crate::system_font::{InterfaceFont, MONO_FAMILIES};
use crate::window_state::WindowSnapshot;
use crate::windows::{self, MAIN_WINDOW};

/// Keyed Rune wake handle driving the 600 ms focus-gated terminal cursor blink (0 Hz at rest).
const WAKE_CURSOR_BLINK: WakeKey = WakeKey::new(0xB0CC_0600);
/// Removes toasts that have been up long enough.
const WAKE_TOASTS: WakeKey = WakeKey::new(0xB0CC_0604);
const WAKE_TAB_BELL: WakeKey = WakeKey::new(0xB0CC_060B);
const BELL_FRAME_SECS: f64 = 1.0 / 60.0;
/// Cursor blink half-period (`600 ms` visible / `600 ms` hidden).
pub(crate) const CURSOR_BLINK_INTERVAL_SECS: f64 = 0.600;

/// Asynchronous events arriving from `boxxy-agent` and live PTY worker tasks.
pub(crate) enum LiveEvent {
    PtySpawned {
        pane_id: String,
        spawned: SpawnedPty,
    },
    PtySpawnFailed {
        pane_id: String,
        message: String,
    },
    PtyWakeup,
    Vte {
        pane_id: String,
        event: VteEvent,
    },
    ForegroundChanged {
        pane_id: String,
        process: String,
    },
    PtyExited {
        pane_id: String,
    },
    ViWordSearched {
        pane_id: String,
        word: String,
    },
    ViOpenLink {
        pane_id: String,
        uri: String,
    },
    ViAskClawExtracted {
        pane_id: String,
        text: String,
    },
    ModelDiscoveryResult {
        provider_name: String,
        result: Result<Vec<String>, String>,
    },
    ChatGptModelsRefreshed,
    CopilotModelsRefreshed,
    ModelAvatarLoaded,
    /// `/models` was sent. Only `poll` can reach the dialog.
    OpenModels,
    CharacterImageLoaded,
    KeybindingsReloaded,
    CharactersChanged,
    Claw(Box<ClawUpdate>),
    /// A viewer asked for something. Relative links start at `cwd`.
    Viewer {
        effect: ViewerEffect,
        cwd: Option<String>,
    },
    MediaLoaded,
    Store(StoreUpdate),
    Shell(ShellUpdate),
    Update(UpdateNews),
    News(NewsUpdate),
    /// `boxxy-agent` has something to say. One window shows it.
    DaemonNotification(Box<DaemonNotification>),
    /// Has Claw read out What's New with this prompt.
    ReadWhatsNew(String),
    BookmarksChanged(Vec<BookmarkEntry>),
    /// Opens the editor for a bookmark, or for a new one. Only `poll` can reach the editor.
    EditBookmark(Option<Uuid>),
    BookmarkSaved {
        draft: BookmarkDraft,
        result: Result<Bookmark, String>,
    },
    /// The model's answer to the editor's request `id`.
    ScriptGenerated {
        id: Uuid,
        result: Result<String, String>,
    },
    /// Points to add to the editor's font size, or `None` to reset it.
    ZoomBookmarkEditor(Option<i32>),
    /// A picture for the clipboard, or none when it could not be loaded.
    ImageToCopy(Option<Vec<u8>>),
    /// A bookmark's script is on the disk.
    ScriptReady {
        pane_id: String,
        path: PathBuf,
    },
    Notice {
        title: String,
        body: Option<String>,
    },
    Appearance(AppearanceUpdate),
    Prefs(PrefsUpdate),
    Shaders(ShadersUpdate),
    /// Perhaps in another window.
    SettingsChanged,
    /// Boxxy was started again.
    Launch(Box<ActivationPayload>),
    /// The desktop has another interface font.
    InterfaceFont(InterfaceFont),
}

impl LiveEvent {
    /// The pane this is about, which another window may have by now.
    pub(crate) fn pane_id(&self) -> Option<&str> {
        match self {
            Self::PtySpawned { pane_id, .. }
            | Self::PtySpawnFailed { pane_id, .. }
            | Self::Vte { pane_id, .. }
            | Self::ForegroundChanged { pane_id, .. }
            | Self::PtyExited { pane_id }
            | Self::ViWordSearched { pane_id, .. }
            | Self::ViOpenLink { pane_id, .. }
            | Self::ViAskClawExtracted { pane_id, .. }
            | Self::ScriptReady { pane_id, .. } => Some(pane_id),
            Self::Claw(update) => update.pane_id(),
            _ => None,
        }
    }
}

/// Complete live interactive window session owned by `BootstrapState` when launched normally.
#[derive(Clone)]
pub(crate) struct LiveSession {
    pub(crate) window: Rc<RefCell<AppWindowState>>,
    pub(crate) prefs: Rc<RefCell<PreferencesDialogHost>>,
    pub(crate) tx: async_channel::Sender<LiveEvent>,
    pub(crate) rx: async_channel::Receiver<LiveEvent>,
    pub(crate) waker: Rc<RefCell<Option<Waker>>>,
    pub(crate) initial_pty_requested: Rc<RefCell<bool>>,
    /// The first tab came from another window, with its shell.
    pub(crate) has_shell: Rc<Cell<bool>>,
    pub(crate) is_main: bool,
    pub(crate) initial_working_dir: Rc<RefCell<Option<String>>>,
    pub(crate) initial_command: Rc<RefCell<Option<Vec<String>>>>,
    #[allow(clippy::type_complexity)]
    pub(crate) last_settings: Rc<RefCell<Option<(Arc<Settings>, bool)>>>,
    pub(crate) last_viewport: Rc<RefCell<(f32, f32, f32)>>,
    /// Whether the Tabs Overview was open, and its selected card, at the last poll.
    overview_shown: Rc<Cell<bool>>,
    overview_revealed: Rc<Cell<Option<usize>>>,
    pub(crate) window_snapshot: Rc<Cell<WindowSnapshot>>,
    /// Interface scale from the desktop font's size; excludes the system text scale.
    pub(crate) interface_font_scale: Rc<Cell<f32>>,
    /// Part of a zoom step that the wheel or a pinch has made.
    pub(crate) zoom_rest: Rc<Cell<f32>>,
    pub(crate) blink_deadline: Rc<Cell<Option<f64>>>,
    /// Active tab, tab count, and sidebar visibility last scrolled into view in the tab strip.
    pub(crate) revealed_tab: Rc<RefCell<(String, usize, bool)>>,
    /// Active pane at the last composer focus check.
    pub(crate) last_active_pane: Rc<RefCell<String>>,
    pub(crate) claw_opener: Rc<RefCell<ClawOpener>>,
    pub(crate) shell_runner: Rc<RefCell<ShellRunner>>,
    pub(crate) update_runner: Rc<RefCell<UpdateRunner>>,
    pub(crate) news_runner: Rc<RefCell<NewsRunner>>,
    /// Whether news may be told about in a toast. Replaced in tests, which never ask for any.
    pub(crate) news_allowed: Rc<Cell<fn() -> bool>>,
    /// The newest article that no toast was answered for: its id and title.
    pub(crate) unseen_news: Rc<RefCell<Option<(String, String)>>>,
    /// The settings whose default model was last checked, and what was wrong with it.
    #[allow(clippy::type_complexity)]
    pub(crate) checked_model: Rc<RefCell<(Option<Arc<Settings>>, Option<String>)>>,
    pub(crate) resume_sessions: Rc<RefCell<ResumeSessions>>,
    /// What the Claw sidebar was last filled from.
    pub(crate) sidebar: Rc<RefCell<SidebarSync>>,
    pub(crate) history: Rc<RefCell<HistorySync>>,
    /// Bookmarks to offer once the shell of their new tab runs, by pane id.
    pub(crate) waiting_bookmarks: Rc<RefCell<Vec<(String, Uuid)>>>,
    pub(crate) claw_timer_due: Rc<Cell<Option<f64>>>,
    /// The system's Reduce Motion setting, as the last frame saw it.
    pub(crate) reduced_motion: Rc<Cell<bool>>,
    /// When a button of the drawer last answered something.
    pub(crate) last_answer: Rc<Cell<f64>>,
    /// The lightbox or the media menu holds the keyboard, as the last frame saw it.
    pub(crate) media_open: Rc<Cell<bool>>,
    /// The same, as `poll` saw it.
    pub(crate) media_was_open: Rc<Cell<bool>>,
    pub(crate) palette_was_open: Rc<Cell<bool>>,
    /// The catalog whose pictures were last requested.
    pub(crate) pictured_catalog: Rc<RefCell<Option<Arc<Vec<CharacterInfo>>>>>,
    pub(crate) store: Rc<StoreJobs>,
    /// The background image that was last requested.
    pub(crate) wallpaper_path: Rc<RefCell<Option<String>>>,
    pub(crate) glass: Rc<Cell<WindowGlass>>,
    /// The rows of [`Integration::ALL`], which outlive the Preferences dialog.
    pub(crate) integrations: Rc<RefCell<[IntegrationRow; Integration::ALL.len()]>>,
    pub(crate) integrations_shown: Rc<Cell<bool>>,
    /// The picture at the top of an effect's settings, while those are open.
    pub(crate) shader_preview: Rc<RefCell<Option<ShaderPreview>>>,
}

impl Default for LiveSession {
    fn default() -> Self {
        Self::new()
    }
}

impl LiveSession {
    #[must_use]
    pub(crate) fn new() -> Self {
        let mut initial_pane = PaneState::new_blank(new_pane_id());
        initial_pane.apply_settings(&Settings::load(), true);
        let initial_tab = WindowTab::new("tab-1", initial_pane);
        Self::with_tab(MAIN_WINDOW.to_string(), initial_tab)
    }

    #[must_use]
    pub(crate) fn with_tab(window_id: String, tab: WindowTab) -> Self {
        let settings = Settings::load();
        let app_state = AppState::load();
        let is_main = window_id == MAIN_WINDOW;
        let mut window = AppWindowState::new(window_id, tab);
        window.is_dev_mode = boxxy_sys_utils::is_dev_instance();
        window.smart_tab_naming = settings.smart_tab_naming;
        window.hide_headerbar = settings.hide_headerbar;
        window.set_sidebar_width(settings.ai_chat_width as f32);
        window.pty_persistence = settings.pty_persistence;
        if settings.colored_tabs && window.tabs[0].meta.color.is_none() {
            window.tabs[0].meta.color = Some(random_tab_color(&window));
        }
        let (tx, rx) = async_channel::unbounded();
        Self {
            window: Rc::new(RefCell::new(window)),
            prefs: Rc::new(RefCell::new(PreferencesDialogHost::new())),
            tx,
            rx,
            waker: Rc::new(RefCell::new(None)),
            initial_pty_requested: Rc::new(RefCell::new(false)),
            has_shell: Rc::default(),
            is_main,
            initial_working_dir: Rc::new(RefCell::new(None)),
            initial_command: Rc::new(RefCell::new(None)),
            last_settings: Rc::new(RefCell::new(None)),
            overview_shown: Rc::default(),
            overview_revealed: Rc::default(),
            last_viewport: Rc::new(RefCell::new((
                app_state.window_width as f32,
                app_state.window_height as f32,
                1.0,
            ))),
            window_snapshot: Rc::new(Cell::new(WindowSnapshot::default())),
            zoom_rest: Rc::default(),
            interface_font_scale: Rc::new(Cell::new(InterfaceFont::cached(&app_state).scale())),
            blink_deadline: Rc::new(Cell::new(None)),
            revealed_tab: Rc::new(RefCell::new((String::new(), 1, false))),
            last_active_pane: Rc::new(RefCell::new(String::new())),
            news_allowed: Rc::new(Cell::new(boxxy_broadcast::is_auto_broadcast_enabled)),
            unseen_news: Rc::default(),
            checked_model: Rc::default(),
            resume_sessions: Rc::default(),
            sidebar: Rc::default(),
            history: Rc::default(),
            waiting_bookmarks: Rc::default(),
            claw_opener: Rc::new(RefCell::new(Rc::new(Self::open_claw_session))),
            shell_runner: Rc::new(RefCell::new(Rc::new(Self::run_on_daemon))),
            update_runner: Rc::new(RefCell::new(Rc::new(Self::run_update))),
            news_runner: Rc::new(RefCell::new(Rc::new(Self::run_news))),
            claw_timer_due: Rc::new(Cell::new(None)),
            reduced_motion: Rc::new(Cell::new(false)),
            last_answer: Rc::new(Cell::new(f64::NEG_INFINITY)),
            media_open: Rc::default(),
            media_was_open: Rc::default(),
            palette_was_open: Rc::default(),
            pictured_catalog: Rc::new(RefCell::new(None)),
            store: Rc::default(),
            wallpaper_path: Rc::default(),
            integrations: Rc::default(),
            integrations_shown: Rc::default(),
            shader_preview: Rc::default(),
            glass: Rc::default(),
        }
    }

    /// Resolves a live [`PaneShaderSlot`] for `mark` across visible panes in this window.
    #[must_use]
    pub(crate) fn shader_slot_for_mark(&self, mark: u32) -> Option<PaneShaderSlot> {
        if let Some(slot) = self
            .shader_preview
            .try_borrow()
            .ok()
            .and_then(|preview| preview.as_ref()?.slot(mark))
        {
            return Some(slot);
        }
        let win = self.window.try_borrow().ok()?;
        let tab = win.active_tab()?;
        for pane in tab.terminal.panes.values() {
            let now_secs = pane.shaders.elapsed_secs();
            if let Some(slot) = pane.build_shader_slot(mark, now_secs) {
                return Some(slot);
            }
        }
        None
    }

    pub(crate) fn use_interface_font(&self, font: &InterfaceFont, tx: &mut Tx) {
        self.interface_font_scale.set(font.scale());
        tx.set_font_families(font.sans_families(), MONO_FAMILIES);
        tx.instant();
    }

    /// Handles window-level focus transitions (`App::on_focus`): emits `DECSET 1004` (`\x1b[I` / `\x1b[O`)
    /// on the active pane and arms/disarms the 600 ms focus-gated cursor blink timer.
    pub(crate) fn handle_window_focus(&self, focused: bool, tx: &mut Tx) {
        {
            let mut win = self.window.borrow_mut();
            if win.window_focused == focused {
                tx.live_only();
                return;
            }
            win.window_focused = focused;
            win.sync_pane_lifecycle();
        }
        if focused {
            windows::focused(self);
            // The user may be back from editing `keybindings.toml`.
            let updates = self.updates();
            boxxy_sys_utils::runtime().spawn_blocking(move || {
                if boxxy_keybindings::reload_if_changed_on_disk() {
                    updates.send(LiveEvent::KeybindingsReloaded);
                }
            });
        }
        self.reset_cursor_blink(tx);
    }

    /// Handles window-level visibility transitions (`App::on_visibility`): emits `DECSET 2033`
    /// (`\x1b[?999;1n` / `\x1b[?999;2n`), drops GPU row/Kitty caches while occluded/minimized,
    /// and disarms cursor blink at 0 Hz.
    pub(crate) fn handle_window_visibility(&self, visible: bool, tx: &mut Tx) {
        {
            let mut win = self.window.borrow_mut();
            if win.window_visible == visible {
                tx.live_only();
                return;
            }
            win.window_visible = visible;
            win.sync_pane_lifecycle();
        }
        self.reset_cursor_blink(tx);
    }

    /// Clears stashed `OSC 52` clipboard fallbacks whenever a new external OS clipboard offer
    /// arrives (`App::on_clipboard_change`).
    pub(crate) fn handle_clipboard_change(&self, tx: &mut Tx) {
        let mut win = self.window.borrow_mut();
        for tab in &mut win.tabs {
            for pane in tab.terminal.panes.values_mut() {
                pane.view.pointer.osc52_clipboard_fallback = None;
                *pane.last_external_clipboard.borrow_mut() = None;
            }
        }
        tx.live_only();
    }

    /// Resets the active pane's cursor to solid visible and arms (or cancels at 0 Hz) the
    /// next 600 ms blink deadline.
    pub(crate) fn reset_cursor_blink(&self, tx: &mut Tx) {
        let should_blink = {
            let mut win = self.window.borrow_mut();
            let win_ok = win.terminal_has_keyboard();
            if let Some(tab) = win.active_tab_mut()
                && let Some(pane) = tab.terminal.active_pane_mut()
            {
                pane.view.cursor_blink_visible = true;
                win_ok && pane.view.cursor_should_blink()
            } else {
                false
            }
        };

        if should_blink {
            let due = tx.clock() + CURSOR_BLINK_INTERVAL_SECS;
            self.blink_deadline.set(Some(due));
            tx.wake_at_key(WAKE_CURSOR_BLINK, due);
        } else if self.blink_deadline.take().is_some() {
            tx.cancel_wake(WAKE_CURSOR_BLINK);
        }
    }

    fn tick_cursor_blink(&self, now: f64, tx: &mut Tx) -> bool {
        let mut win = self.window.borrow_mut();
        let win_ok = win.terminal_has_keyboard();
        let Some(tab) = win.active_tab_mut() else {
            if self.blink_deadline.take().is_some() {
                tx.cancel_wake(WAKE_CURSOR_BLINK);
            }
            return false;
        };
        let Some(pane) = tab.terminal.active_pane_mut() else {
            if self.blink_deadline.take().is_some() {
                tx.cancel_wake(WAKE_CURSOR_BLINK);
            }
            return false;
        };

        if !win_ok || !pane.view.cursor_should_blink() {
            let restored = !std::mem::replace(&mut pane.view.cursor_blink_visible, true);
            if self.blink_deadline.take().is_some() {
                tx.cancel_wake(WAKE_CURSOR_BLINK);
            }
            return restored;
        }

        let due = self
            .blink_deadline
            .get()
            .unwrap_or(now + CURSOR_BLINK_INTERVAL_SECS);
        if now + 1e-4 >= due {
            pane.view.cursor_blink_visible = !pane.view.cursor_blink_visible;
            let next_due = now + CURSOR_BLINK_INTERVAL_SECS;
            self.blink_deadline.set(Some(next_due));
            tx.wake_at_key(WAKE_CURSOR_BLINK, next_due);
            true
        } else {
            self.blink_deadline.set(Some(due));
            tx.wake_at_key(WAKE_CURSOR_BLINK, due);
            false
        }
    }

    /// Syncs `Settings` onto the window and all live panes only when the `Arc<Settings>`
    /// pointer or dark-mode state has changed (O(1) pointer check at rest, zero disk I/O).
    pub(crate) fn sync_settings_if_changed(&self, settings: &Arc<Settings>, is_dark: bool) {
        let unchanged = self
            .last_settings
            .borrow()
            .as_ref()
            .is_some_and(|(prev, prev_dark)| Arc::ptr_eq(prev, settings) && *prev_dark == is_dark);
        if unchanged {
            return;
        }
        *self.last_settings.borrow_mut() = Some((Arc::clone(settings), is_dark));
        boxxy_viewer::set_always_expand_code_blocks(settings.always_show_code_blocks);
        self.sync_wallpaper(settings);
        let mut win = self.window.borrow_mut();
        win.smart_tab_naming = settings.smart_tab_naming;
        win.hide_headerbar = settings.hide_headerbar;
        win.set_sidebar_width(settings.ai_chat_width as f32);
        win.pty_persistence = settings.pty_persistence;
        win.colors_sidebar
            .active_palette
            .clone_from(&settings.theme);
        for tab in &mut win.tabs {
            tab.terminal.dim_inactive_panes = settings.dim_inactive_panes;
            tab.terminal.pane_move_handle = settings.pane_move_handle;
            for pane in tab.terminal.panes.values_mut() {
                pane.apply_settings(settings, is_dark);
            }
        }
        win.glass_tint = is_glass(settings)
            .then(|| win.active_tab()?.terminal.active_pane())
            .flatten()
            .map(|pane| pane.view.palette.background);
    }

    /// Installs Rune's [`Waker`], initializes `keybindings.toml` (with one-time legacy
    /// `claw_msgbar_shortcut` migration), and spawns the initial host PTY via `boxxy-agent`.
    pub(crate) fn start(&self, waker: Waker) {
        *self.waker.borrow_mut() = Some(waker.clone());
        if *self.initial_pty_requested.borrow() {
            return;
        }
        *self.initial_pty_requested.borrow_mut() = true;
        windows::opened(self);
        self.watch_characters();
        self.watch_media();
        self.watch_mcp();
        self.watch_settings();
        self.watch_shaders();
        self.watch_bookmarks();
        self.watch_background_shells();
        self.watch_news();
        self.show_update();
        let settings = Settings::load();
        self.sync_wallpaper(&settings);
        boxxy_keybindings::init_with_legacy_claw_shortcut(&settings.claw_msgbar_shortcut);
        if self.has_shell.get() {
            // What arrived before the window was there has not woken it.
            waker();
            return;
        }
        let cwd = self.initial_working_dir.borrow().clone();
        let cmd = self.initial_command.borrow().clone();
        let target = self
            .window
            .borrow()
            .active_tab()
            .map(|t| (t.meta.id.clone(), t.terminal.active_pane_id.clone()));
        if let Some((tab_id, pane_id)) = target {
            self.spawn_pty_for(tab_id, pane_id, cwd.clone(), cmd);
        }
        if std::mem::take(&mut self.history.borrow_mut().continue_at_start) {
            self.continue_last(cwd, true);
        }
    }

    /// Drains pending async PTY/daemon/discovery events and advances the focus-gated 600 ms cursor
    /// blink deadline on Rune's `poll` tick.
    /// Returns `true` ONLY when visible state actually changed (0 Hz idle at rest).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn poll<S: 'static>(
        &self,
        palette: &mut CommandPaletteState,
        model_host: &mut GlobalModelSelectorHost,
        claw_inputs: &mut ClawInputHost,
        media: &mut MediaHost,
        bookmark_editor: &mut Option<BookmarkEditorState>,
        now: f64,
        tx: &mut Tx,
    ) -> bool {
        let mut changed = false;
        let mut woke = false;
        while let Ok(ev) = self.rx.try_recv() {
            changed = true;
            match ev {
                LiveEvent::PtyWakeup => woke = true,
                LiveEvent::Launch(payload) => self.launch(*payload),
                LiveEvent::PtySpawnFailed { pane_id, message } => {
                    let mut win = self.window.borrow_mut();
                    // Closed since, or it has a shell from elsewhere.
                    if win.pane(&pane_id).is_none_or(|p| p.backend.is_some()) {
                        continue;
                    }
                    win.toast_region.push(ToastItem {
                        id: "agent-connect-err".to_string(),
                        dedup_key: Some("agent-connect-err".to_string()),
                        persistent: true,
                        kind: ToastKind::Info {
                            title: "Could not open a shell".to_string(),
                            body: Some(message),
                        },
                    });
                }
                LiveEvent::PtySpawned { pane_id, spawned } => {
                    let vte_rx = spawned.vte_rx.clone();
                    let fg_rx = spawned.fg_rx.clone();
                    let exit_rx = spawned.exit_rx.clone();
                    let pid = spawned.pid;
                    let subscriptions = spawned.subscriptions;
                    let pty_input_tx = spawned.backend.notifier.0.clone();
                    let pending_wakeups = spawned.backend.pending_wakeups.clone();
                    let (cwd, foreground) = (spawned.cwd, spawned.foreground);

                    let attached = {
                        let mut win = self.window.borrow_mut();
                        if let Some(tab) = win
                            .tabs
                            .iter_mut()
                            .find(|t| t.terminal.panes.contains_key(&pane_id))
                            && let Some(pane) = tab.terminal.panes.get_mut(&pane_id)
                            && pane.backend.is_none()
                        {
                            pane.attach_backend(pid, spawned.backend);
                            if cwd.is_some() {
                                pane.working_dir = cwd;
                            }
                            if foreground.is_some() {
                                pane.foreground_process = foreground;
                            }
                            true
                        } else {
                            false
                        }
                    };
                    if !attached {
                        self.return_shell(pid);
                        continue;
                    }
                    self.start_claw_intent(&pane_id, tx);
                    self.offer_waiting_bookmark(&pane_id);

                    // Drain VTE events: answer `PtyWrite` (DA1/DA2/DSR/XTVERSION/XTGETTCAP/Kitty)
                    // directly on the background task in <0.1ms so shells like fish never block,
                    // reset `pending_wakeups` on `Wakeup` so repaints never stall, and forward
                    // remaining events to `PaneState::handle_vte_event`.
                    let updates = self.updates();
                    let (vte_updates, pid_v) = (updates.clone(), pane_id.clone());
                    boxxy_sys_utils::runtime().spawn(async move {
                        let _keep_subs = subscriptions;
                        while let Ok(ev) = vte_rx.recv().await {
                            match ev {
                                VteEvent::PtyWrite(text) => {
                                    if !text.is_empty() {
                                        let _ = pty_input_tx
                                            .send(VteLoopMsg::Input(text.into_bytes().into()));
                                    }
                                }
                                VteEvent::Wakeup => {
                                    pending_wakeups.store(0, std::sync::atomic::Ordering::SeqCst);
                                    vte_updates.redraw_pane(&pid_v);
                                }
                                other => vte_updates.send(LiveEvent::Vte {
                                    pane_id: pid_v.clone(),
                                    event: other,
                                }),
                            }
                        }
                    });

                    let (fg_updates, pid_f) = (updates.clone(), pane_id.clone());
                    boxxy_sys_utils::runtime().spawn(async move {
                        while let Ok(process) = fg_rx.recv().await {
                            fg_updates.send(LiveEvent::ForegroundChanged {
                                pane_id: pid_f.clone(),
                                process,
                            });
                        }
                    });

                    boxxy_sys_utils::runtime().spawn(async move {
                        if exit_rx.recv().await.is_ok() {
                            updates.send(LiveEvent::PtyExited { pane_id });
                        }
                    });
                }
                LiveEvent::Vte { pane_id, event } => {
                    let mut open_model_char = None;
                    let mut output_ended = false;
                    {
                        let mut win = self.window.borrow_mut();
                        let mut rings = false;
                        if let Some(pane) = win.pane_mut(&pane_id)
                            && let Some(output) =
                                pane.handle_vte_event_with_tx::<S>(event, None, Some(tx))
                        {
                            match output {
                                PaneOutput::BellRung(_) => rings = true,
                                PaneOutput::Exited(_, _) => output_ended = true,
                                PaneOutput::Osc133A(_) | PaneOutput::Osc133D(..) => {
                                    if let PaneOutput::Osc133D(_, Some(exit_code)) = output {
                                        pane.report_command_finished(exit_code);
                                    }
                                    let ended = pane.running_command.take();
                                    rings = ended.is_some_and(|command| deserves_bell(&command));
                                }
                                PaneOutput::OpenModelSelection(_, cid) => {
                                    open_model_char = Some(cid);
                                }
                                _ => {}
                            }
                        }
                        if rings {
                            win.ring_bell(&pane_id, now);
                        }
                    }
                    if output_ended {
                        self.close_exited(&pane_id, bookmark_editor, tx);
                    }
                    if let Some(cid) = open_model_char {
                        self.open_model_selection(model_host, cid, false);
                    }
                }
                LiveEvent::ForegroundChanged { pane_id, process } => {
                    let mut win = self.window.borrow_mut();
                    let pane = win.pane_mut(&pane_id);
                    let ended = pane.and_then(|pane| pane.set_foreground_process(process));
                    if ended.is_some_and(|command| deserves_bell(&command)) {
                        win.ring_bell(&pane_id, now);
                    }
                }
                LiveEvent::PtyExited { pane_id } => {
                    self.close_exited(&pane_id, bookmark_editor, tx);
                }
                LiveEvent::ViWordSearched { pane_id, word } => {
                    let mut win = self.window.borrow_mut();
                    if let Some(tab) = win
                        .tabs
                        .iter_mut()
                        .find(|t| t.terminal.panes.contains_key(&pane_id))
                        && let Some(pane) = tab.terminal.panes.get_mut(&pane_id)
                    {
                        pane.apply_vi_word_search_highlight(&word);
                    }
                }
                LiveEvent::ViOpenLink { pane_id, uri } => {
                    let cwd = {
                        let win = self.window.borrow();
                        win.pane(&pane_id).and_then(|p| p.working_dir.clone())
                    };
                    let _ = boxxy_terminal::open_uri_or_path_with_tx(&uri, cwd.as_deref(), tx);
                }
                LiveEvent::ViAskClawExtracted { pane_id, text } => {
                    let mut win = self.window.borrow_mut();
                    if let Some(tab) = win
                        .tabs
                        .iter_mut()
                        .find(|t| t.terminal.panes.contains_key(&pane_id))
                        && let Some(pane) = tab.terminal.panes.get_mut(&pane_id)
                    {
                        pane.open_claw_with_extracted_text(Some(&text));
                    }
                }
                LiveEvent::ModelDiscoveryResult {
                    provider_name,
                    result,
                } => {
                    if let Some(dlg) = model_host.state_mut_opt() {
                        dlg.apply_live_discovery(&provider_name, result);
                    }
                }
                LiveEvent::ChatGptModelsRefreshed => {
                    if let Some(dlg) = model_host.state_mut_opt() {
                        dlg.refresh_chatgpt_models();
                    }
                }
                LiveEvent::CopilotModelsRefreshed => {
                    if let Some(dlg) = model_host.state_mut_opt() {
                        dlg.refresh_copilot_models();
                    }
                }
                LiveEvent::ModelAvatarLoaded
                | LiveEvent::CharacterImageLoaded
                | LiveEvent::KeybindingsReloaded
                | LiveEvent::SettingsChanged
                | LiveEvent::MediaLoaded => {}
                LiveEvent::InterfaceFont(font) => self.use_interface_font(&font, tx),
                LiveEvent::CharactersChanged => self.recheck_store_characters(),
                LiveEvent::Viewer { effect, cwd } => {
                    self.run_viewer_effect(media, effect, cwd.as_deref(), tx);
                }
                LiveEvent::BookmarksChanged(entries) => self.show_bookmarks(entries, palette),
                LiveEvent::EditBookmark(id) => self.open_bookmark_editor(bookmark_editor, id, tx),
                LiveEvent::BookmarkSaved { draft, result } => {
                    self.bookmark_saved(bookmark_editor, draft, result);
                }
                LiveEvent::ScriptGenerated { id, result } => {
                    if let Some(editor) = bookmark_editor {
                        editor.generated(id, result);
                    }
                }
                LiveEvent::ZoomBookmarkEditor(points) => {
                    if let Some(editor) = bookmark_editor {
                        editor.zoom(points);
                    }
                }
                LiveEvent::Shell(update) => {
                    let hosts = CoveringHosts {
                        palette,
                        models: model_host,
                        media,
                        bookmark_editor,
                    };
                    self.handle_shell_update(update, hosts, tx);
                }
                LiveEvent::Update(news) => self.handle_update_news(news, tx),
                LiveEvent::Store(update) => self.handle_store_update(update, tx),
                LiveEvent::News(update) => self.handle_news_update(update),
                LiveEvent::DaemonNotification(notif) => {
                    if windows::is_first(self) {
                        self.window
                            .borrow_mut()
                            .toast_region
                            .push_daemon_notification(*notif);
                    }
                }
                LiveEvent::ReadWhatsNew(prompt) => self.read_whats_new(prompt, tx),
                LiveEvent::ImageToCopy(png) => self.copy_png(png, tx),
                LiveEvent::ScriptReady { pane_id, path } => self.run_script(&pane_id, &path),
                LiveEvent::Notice { title, body } => self.notify(title, body),
                LiveEvent::Appearance(update) => self.handle_appearance_update(update, tx),
                LiveEvent::Prefs(update) => self.handle_prefs_update(update, tx),
                LiveEvent::Shaders(update) => self.handle_shaders_update(update),
                LiveEvent::OpenModels => self.open_model_selection(model_host, None, false),
                LiveEvent::Claw(update) => self.handle_claw_update(claw_inputs, *update, tx),
            }
        }
        if woke {
            let mut win = self.window.borrow_mut();
            for tab in &mut win.tabs {
                let panes = tab.terminal.panes.values_mut();
                panes.for_each(PaneState::follow_terminal);
            }
        }
        changed |= media.poll(now, tx);
        if self.media_was_open.replace(media.is_open()) && !media.is_open() {
            self.focus_open_composer();
        }
        self.sync_palette_focus(palette, model_host);
        let elsewhere = self.is_keyboard_elsewhere(palette, model_host, tx);
        changed |= self.window.borrow_mut().set_keyboard_elsewhere(elsewhere);
        if self.tick_cursor_blink(now, tx) {
            changed = true;
        }
        if self.tick_scrollbar_pulses(now, tx) {
            changed = true;
        }
        changed |= self.window.borrow_mut().tick_pane_drag(now);
        changed |= self.sync_characters();
        changed |= self.sync_recent_conversations();
        changed |= self.sync_palette_conversations(palette);
        changed |= self.tick_claw_timers(now, tx);
        changed |= self.tick_tab_bells(now, tx);
        changed |= self.sync_claw_sidebar(now, tx);
        changed |= self.sync_news_toast();
        changed |= self.check_default_model();
        changed |= self.tick_toasts(now, tx);
        changed |= self.tick_store_toast(now, tx);
        changed |= self.tick_preferences_toast(now, tx);
        changed |= self.tick_shader_preview(now, tx);
        changed |= self.sync_integrations();
        changed |= self.sync_prefs_characters();
        changed |= self.poll_asset_updates();
        changed |= self.sync_claw_reader();
        if self.sync_claw_inputs(claw_inputs) {
            changed = true;
        }
        self.reveal_active_tab(tx);
        self.follow_tab_overview(tx);
        changed
    }

    /// Moves the bells of other tabs for as long as they ring.
    fn tick_tab_bells(&self, now: f64, tx: &mut Tx) -> bool {
        let mut win = self.window.borrow_mut();
        let animate = win.window_visible && !self.reduced_motion.get();
        let (changed, ringing) = win.tick_bells(now, animate);
        if ringing {
            tx.wake_at_key(WAKE_TAB_BELL, now + BELL_FRAME_SECS);
        }
        changed
    }

    /// Scrolls the tab strip to the active tab when it, the tab count, or the strip width changed.
    fn reveal_active_tab(&self, tx: &mut Tx) {
        let win = self.window.borrow();
        let Some(tab) = win.active_tab() else {
            return;
        };
        let mut revealed = self.revealed_tab.borrow_mut();
        let (id, count, sidebar_open) = &*revealed;
        if *id == tab.meta.id && *count == win.tabs.len() && *sidebar_open == win.sidebar_open {
            return;
        }
        tx.scroll_into_view_in(TAB_SCROLL_KEY, format!("tab-{}", tab.meta.id));
        *revealed = (tab.meta.id.clone(), win.tabs.len(), win.sidebar_open);
    }

    /// Keeps the selected card in view, and takes the keyboard from whatever had it when the
    /// overview opens or closes: Space must not press a button that is behind it or gone.
    fn follow_tab_overview(&self, tx: &mut Tx) {
        let win = self.window.borrow();
        let open = win.tab_overview.open;
        let was_open = self.overview_shown.replace(open);
        if open != was_open && !tx.text_focused() {
            tx.blur();
        }
        let selected = open.then_some(win.tab_overview.selected_index);
        if self.overview_revealed.replace(selected) != selected
            && let Some(tab) = win.overview_selection().and_then(|idx| win.tabs.get(idx))
        {
            tx.scroll_into_view_in(OVERVIEW_SCROLL_KEY, overview_card_key(&tab.meta.id));
        }
    }

    fn tick_toasts(&self, now: f64, tx: &mut Tx) -> bool {
        let toasts = &mut self.window.borrow_mut().toast_region;
        let was_due = toasts.due();
        let changed = toasts.tick(now);
        match toasts.due() {
            Some(due) => tx.wake_at_key(WAKE_TOASTS, due),
            None if was_due.is_some() => tx.cancel_wake(WAKE_TOASTS),
            None => {}
        }
        changed
    }

    fn tick_scrollbar_pulses(&self, now: f64, tx: &mut Tx) -> bool {
        let mut win = self.window.borrow_mut();
        let mut any_expired = false;
        let mut earliest_due: Option<f64> = None;
        for tab in &mut win.tabs {
            for pane in tab.terminal.panes.values_mut() {
                if pane.tick_scrollbar_pulse(now) {
                    any_expired = true;
                }
                if let Some(due) = pane.scrollbar_pulse_until {
                    earliest_due = Some(earliest_due.map_or(due, |cur| cur.min(due)));
                }
            }
        }
        if let Some(due) = earliest_due {
            tx.wake_at_key(boxxy_terminal::WAKE_TERMINAL_SCROLLBAR, due);
        } else if any_expired {
            tx.cancel_wake(boxxy_terminal::WAKE_TERMINAL_SCROLLBAR);
        }
        any_expired
    }

    /// Handles host window commands and terminal [`Tx`] actions (`MinimizeWindow`,
    /// `MaximizeWindow`, `RequestCloseWindow`, `CloseDialog`, `Terminal`).
    pub(crate) fn handle_window_cmd<S: 'static>(&self, action: WindowAction, tx: &mut Tx) {
        match action {
            WindowAction::MinimizeWindow => tx.minimize(),
            WindowAction::MaximizeWindow => tx.toggle_maximized(),
            WindowAction::RequestCloseWindow => self.request_close(CloseScope::Window),
            WindowAction::CloseDialog(decision) => self.answer_close_dialog(decision, tx),
            WindowAction::Terminal(TabAction::Pane(PaneAction::ClawOverlay(
                _,
                OverlayAction::ToggleSidebar,
            ))) => {
                let mut win = self.window.borrow_mut();
                win.sidebar_open = !(win.sidebar_open && win.sidebar_tab == SidebarTab::Claw);
                win.sidebar_tab = SidebarTab::Claw;
            }
            WindowAction::Terminal(TabAction::Pane(PaneAction::ClawOverlay(pane_id, act))) => {
                if self.takes_answer(&act, tx.clock()) {
                    self.apply_claw_action(&pane_id, act, tx);
                }
            }
            WindowAction::Terminal(TabAction::Pane(PaneAction::Magnify { pane_id, event })) => {
                self.magnify_text(&pane_id, &event);
            }
            WindowAction::Terminal(TabAction::Pane(PaneAction::ClawTimeline(pane_id, act))) => {
                self.apply_claw_timeline_action(&pane_id, act, tx);
            }
            WindowAction::Terminal(TabAction::Pane(PaneAction::ClickLazyError(pane_id))) => {
                self.with_claw_pane(&pane_id, tx, PaneState::diagnose_lazy_error);
            }
            WindowAction::ClawSidebar(act) => self.handle_sidebar_action(act, tx),
            WindowAction::Bookmarks(act) => self.handle_bookmark_action(act, tx),
            WindowAction::Terminal(ref ta) => {
                let is_split_spawn = matches!(
                    ta,
                    boxxy_terminal::TabAction::Pane(boxxy_terminal::PaneAction::Menu(
                        _,
                        boxxy_terminal::AppMenuAction::SplitVertical
                            | boxxy_terminal::AppMenuAction::SplitHorizontal
                    ))
                );
                self.window
                    .borrow_mut()
                    .apply_action_with_tx::<S>(action, tx);
                self.check_close_request();
                if is_split_spawn {
                    let settings = Settings::load();
                    let is_dark = self.last_settings.borrow().as_ref().is_none_or(|(_, d)| *d);
                    let spawn_target = {
                        let mut win = self.window.borrow_mut();
                        win.active_tab_mut().map(|tab| {
                            let tid = tab.meta.id.clone();
                            let pid = tab.terminal.active_pane_id.clone();
                            let cwd = tab.cwd().map(str::to_string);
                            if let Some(p) = tab.terminal.panes.get_mut(&pid) {
                                p.apply_settings(&settings, is_dark);
                            }
                            (tid, pid, cwd)
                        })
                    };
                    if let Some((tid, pid, cwd)) = spawn_target {
                        self.spawn_pty_for(tid, pid, cwd, None);
                    }
                }
            }
            other => self.handle_window_action(other),
        }
    }

    /// What the first shell of a new window starts with.
    pub(crate) fn set_first_shell(&self, shell: ShellLaunch) {
        self.initial_working_dir.replace(shell.cwd);
        self.initial_command.replace(shell.command);
        self.history.borrow_mut().continue_at_start = shell.continue_last;
        let tab = &mut self.window.borrow_mut().tabs[0];
        tab.meta.custom_title = shell.title;
        if let Some(pane) = tab.terminal.active_pane_mut() {
            pane.hold_on_exit = shell.hold;
        }
    }

    /// Opens a tab with a new shell. Without a folder of its own, it may take that of the active
    /// tab.
    pub(crate) fn open_tab(&self, shell: ShellLaunch) {
        let settings = Settings::load();
        let is_dark = self.last_settings.borrow().as_ref().is_none_or(|(_, d)| *d);
        let (tab_id, pane_id, cwd) = {
            let mut win = self.window.borrow_mut();
            let active_cwd = win
                .active_tab()
                .filter(|_| settings.preserve_working_dir)
                .and_then(|t| t.cwd().map(str::to_string));
            let cwd = shell.cwd.or(active_cwd);
            let color = settings.colored_tabs.then(|| random_tab_color(&win));
            let tid = win.add_blank_tab();
            let mut pid = String::new();
            if let Some(tab) = win.tabs.iter_mut().find(|t| t.meta.id == tid) {
                tab.meta.color = color;
                tab.meta.custom_title = shell.title;
                tab.terminal.dim_inactive_panes = settings.dim_inactive_panes;
                tab.terminal.pane_move_handle = settings.pane_move_handle;
                pid.clone_from(&tab.terminal.active_pane_id);
                if let Some(pane) = tab.terminal.panes.get_mut(&pid) {
                    pane.apply_settings(&settings, is_dark);
                    pane.hold_on_exit = shell.hold;
                    pane.working_dir.clone_from(&cwd);
                }
            }
            (tid, pid, cwd)
        };
        self.spawn_pty_for(tab_id, pane_id, cwd, shell.command);
    }

    /// Handles a [`WindowAction`] in live mode (including spawning a real PTY on `NewTab`).
    pub(crate) fn handle_window_action(&self, action: WindowAction) {
        let Some(action) = self
            .take_viewer_action(action)
            .and_then(|action| self.take_news_action(action))
        else {
            return;
        };
        if matches!(action, WindowAction::DismissAssetUpdatesToast) {
            self.acknowledge_asset_updates();
        }
        match action {
            WindowAction::OpenCommandPalette => {}
            WindowAction::ToggleHeaderBar => self.toggle_header_bar(),
            WindowAction::OpenBackgroundShells
            | WindowAction::TabOverview(TabOverviewAction::OpenBackgroundShells) => {
                self.open_background_shells();
            }
            WindowAction::BackgroundShells(act) => self.handle_background_shells(act),
            WindowAction::Update(act) => self.handle_update_action(act),
            WindowAction::Toast(ToastAction::RestoreConversation { ref session_id, .. }) => {
                let change = SessionChange::Trash(session_id.clone(), false);
                self.window.borrow_mut().apply_action(action);
                self.change_session(change);
            }
            WindowAction::Toast(ToastAction::OpenUpdate(offer)) => {
                self.handle_update_action(UpdateAction::Open(offer));
            }
            WindowAction::OpenPreferences => {
                let settings = (*Settings::load()).clone();
                let community = discover_community_themes();
                self.prefs.borrow_mut().open(settings, None, community);
            }
            WindowAction::TabBar(TabBarAction::NewTab) => self.open_tab(ShellLaunch::default()),
            WindowAction::TabOverview(TabOverviewAction::NewTab) => {
                self.open_tab(ShellLaunch::default());
                self.window.borrow_mut().close_tab_overview();
            }
            WindowAction::TerminalPalette(ref act) => {
                let act = act.clone();
                self.window.borrow_mut().apply_action(action);
                match act {
                    PaletteAction::Select(name) => {
                        let _ = Settings::update(|s| s.theme = name);
                    }
                    PaletteAction::Preview(name) => Settings::preview(|s| s.theme = name),
                    PaletteAction::Save => {
                        let _ = Settings::update(|_| {});
                    }
                }
            }
            WindowAction::CommitSidebarWidth(_) => {
                let width = {
                    let mut win = self.window.borrow_mut();
                    win.apply_action(action);
                    win.sidebar_width
                };
                let _ = Settings::update(|s| s.ai_chat_width = width.round() as i32);
            }
            WindowAction::TabBar(TabBarAction::DropTab { ref payload, slot }) => {
                let payload = payload.clone();
                self.window.borrow_mut().apply_action(action);
                self.take_dropped_tab(&payload, slot);
            }
            other => {
                if matches!(other, WindowAction::TabBar(TabBarAction::EndTabDrag(_))) {
                    self.close_gaps_elsewhere();
                }
                self.window.borrow_mut().apply_action(other);
                self.check_close_request();
                self.open_torn_off_tabs();
            }
        }
        self.run_store_signals();
    }
}
