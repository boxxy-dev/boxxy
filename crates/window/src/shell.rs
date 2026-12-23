//! Native Rune MVU `AppWindowState` shell: custom `HeaderBar`, `BoxxyTabBar`,
//! full-height docked sidebar with an invisible resize handle, unified `40×32pt` tactile
//! window controls, Close Protection, Background Shells dialog, and multi-window tear-off.

#![forbid(unsafe_code)]

use boxxy_bookmarks::{BookmarksSidebarAction, BookmarksSidebarState};
use boxxy_store::{BoxxyStoreDialog, StoreAction, StoreOpenRequest};
use boxxy_terminal::{CloseFate, ClosedPane, PaneState, TabAction, TabTerminalState, new_pane_id};
use rune::{Color, Pixels, Tx};
use std::sync::Arc;

use crate::boxxy_news::{BoxxyNewsAction, BoxxyNewsDialogState};
use crate::close_protection::{
    CloseDecision, CloseDialogState, CloseFlowGuard, CloseScope, CloseWork, decide_close,
};
use crate::detached_sessions::{BackgroundShellsAction, BackgroundShellsDialogState};
use crate::media::{SoundCuePlayer, WelcomeAction, WelcomeDialogState};
use crate::notifications::{ToastAction, ToastRegionState, UPDATE_KEY};
pub use crate::shell_view::{app_window_view, app_window_view_with_tx, demo_window_state};
use crate::store_bridge::{PendingAssetUpdateToast, WindowStoreSkillHost, WindowStoreThemeHost};
use crate::tab_bar::{TabBarAction, TabBarState, TabMeta};
use crate::tab_menu::TabMenuPlace;
use crate::tab_title::{ResolvedTabTitle, TabTitleInput, resolve_tab_titles};
use crate::update_dialog::{UpdateAction, UpdateOffer};
use crate::whats_new_dialog::{WhatsNewAction, WhatsNewDialogState};
use crate::widgets::{
    ColorsSidebarState, PaletteAction, SidebarTab, TabOverviewAction, TabOverviewState,
};
use crate::window_controls::WindowButtonLayout;

pub const HEADERBAR_HEIGHT: f32 = 44.0;
pub const SIDEBAR_DEFAULT_WIDTH: f32 = 400.0;
pub const SIDEBAR_MIN_WIDTH: f32 = 200.0;
pub const SIDEBAR_MAX_WIDTH: f32 = 800.0;
/// Sidebar width snaps to this step while dragging, bounding terminal reflows.
pub const SIDEBAR_RESIZE_STEP: f32 = 10.0;
/// Width kept for the header and terminal column in windows too narrow for the saved sidebar.
pub const CONTENT_MIN_WIDTH: f32 = 320.0;
/// `4pt` sidebar resize handle sits clear of Boxxy's `5pt` inset scrollbar.
pub const SIDEBAR_RESIZE_HANDLE_WIDTH: f32 = 4.0;

/// A single tab entry owned by an [`AppWindowState`].
pub struct WindowTab {
    pub meta: TabMeta,
    pub terminal: TabTerminalState,
    pub cwd: Option<String>,
    pub raw_title: Option<String>,
    pub foreground_process: Option<String>,
    pub alternate_screen_active: bool,
    /// Non-terminal tabs (e.g. `Bookmarks` gallery) automatically reveal the HeaderBar
    /// even when `hide_headerbar` is enabled.
    pub is_non_terminal: bool,
}

impl WindowTab {
    #[must_use]
    pub fn new(id: impl Into<String>, pane: PaneState) -> Self {
        let id = id.into();
        let cwd = pane.working_dir.clone();
        let raw_title = pane.title.clone();
        let foreground_process = pane.foreground_process.clone();
        let alternate_screen_active = pane.is_alt_screen;
        Self {
            meta: TabMeta {
                id: id.clone(),
                ..TabMeta::default()
            },
            terminal: TabTerminalState::new(id, pane),
            cwd,
            raw_title,
            foreground_process,
            alternate_screen_active,
            is_non_terminal: false,
        }
    }

    #[must_use]
    pub fn title_input(&self) -> TabTitleInput {
        TabTitleInput {
            custom_title: self.meta.custom_title.clone(),
            cwd: self.cwd.clone(),
            raw_title: self.raw_title.clone(),
            foreground_process: self.foreground_process.clone(),
            alternate_screen_active: self.alternate_screen_active,
        }
    }
}

/// A tab that left its window and waits for the host to give it one of its own.
pub struct TornOffTab {
    pub source_window_id: String,
    pub tab: WindowTab,
    /// Where it was let go, in physical desktop pixels, if the window system tells.
    pub screen: Option<(i32, i32)>,
}

/// High-level MVU actions dispatched from [`app_window_view`].
#[derive(Clone, Debug, PartialEq)]
pub enum WindowAction {
    ToggleSidebar,
    /// A right-click on the sidebar, in window points.
    OpenSidebarMenu {
        x: f32,
        y: f32,
    },
    DismissSidebarMenu,
    ToggleHeaderBar,
    ToggleTabOverview,
    ToggleHamburger,
    OpenBackgroundShells,
    OpenCommandPalette,
    OpenPreferences,
    OpenPreferencesPage(String),
    OpenModelSelection {
        character_id: Option<String>,
        open_dreams: bool,
    },
    OpenStore(StoreOpenRequest),
    Store(StoreAction),
    OpenWelcome,
    Welcome(WelcomeAction),
    OpenWhatsNew,
    WhatsNew(WhatsNewAction),
    OpenBoxxyNews,
    BoxxyNews(BoxxyNewsAction),
    Toast(ToastAction),
    ReviewAssetUpdatesToast,
    DismissAssetUpdatesToast,
    MinimizeWindow,
    MaximizeWindow,
    RequestCloseWindow,
    TabBar(TabBarAction),
    TabOverview(TabOverviewAction),
    Terminal(TabAction),
    CloseDialog(CloseDecision),
    Update(UpdateAction),
    BackgroundShells(BackgroundShellsAction),
    /// Live sidebar width while the resize handle is dragged.
    ResizeSidebar(f32),
    /// Final sidebar width on release; the host persists it.
    CommitSidebarWidth(f32),
    SetSidebarTab(SidebarTab),
    ClawSidebar(boxxy_claw_ui::SidebarAction),
    Bookmarks(BookmarksSidebarAction),
    SetColorsFilter(String),
    TerminalPalette(PaletteAction),
}

/// Root MVU state for a Boxxy Terminal window.
pub struct AppWindowState {
    pub window_id: String,
    pub tabs: Vec<WindowTab>,
    pub active_tab_idx: usize,
    pub smart_tab_naming: bool,
    pub sidebar_open: bool,
    pub sidebar_width: f32,
    pub sidebar_tab: SidebarTab,
    pub claw_sidebar: boxxy_claw_ui::ClawSidebarState,
    pub colors_sidebar: ColorsSidebarState,
    pub bookmarks_sidebar: BookmarksSidebarState,
    /// The sidebar's right-click menu.
    pub sidebar_menu: boxxy_terminal::AppMenuState,
    /// The app shows the bookmark editor over this window.
    pub bookmark_editor_open: bool,
    /// Chromeless **Hide Header Bar** mode: hides `HeaderBar` on terminal tabs. The sidebar
    /// stays docked.
    pub hide_headerbar: bool,
    /// What tints the see-through window, or `None` while it is opaque.
    pub glass_tint: Option<Color>,
    /// Drawn under the panes of every tab.
    pub background_image: Option<Pixels>,
    pub is_dev_mode: bool,
    pub is_maximized: bool,
    pub window_focused: bool,
    pub window_visible: bool,
    /// A dialog, menu or text field has the keyboard, so the terminal does not.
    pub keyboard_elsewhere: bool,
    pub window_buttons: WindowButtonLayout,
    pub hamburger_open: bool,
    pub tab_overview: TabOverviewState,
    pub pty_persistence: bool,
    pub tab_bar: TabBarState,
    pub close_guard: CloseFlowGuard,
    close_request: Option<CloseScope>,
    pub close_dialog: Option<CloseDialogState>,
    pub bg_shells_dialog: BackgroundShellsDialogState,
    /// The new version that the user is asked about.
    pub update_dialog: Option<UpdateOffer>,
    pub store_dialog: BoxxyStoreDialog,
    pub asset_updates_toast: PendingAssetUpdateToast,
    pub welcome_dialog: WelcomeDialogState,
    pub whats_new_dialog: WhatsNewDialogState,
    pub boxxy_news_dialog: BoxxyNewsDialogState,
    pub toast_region: ToastRegionState,
    pub sound_cues: SoundCuePlayer,
    pub pending_tear_offs: Vec<TornOffTab>,
    pub home_dir_override: Option<String>,
    pub hostname_override: Option<String>,
    next_tab_seq: u64,
}

impl AppWindowState {
    #[must_use]
    pub fn new(window_id: impl Into<String>, initial_tab: WindowTab) -> Self {
        Self {
            window_id: window_id.into(),
            tabs: vec![initial_tab],
            active_tab_idx: 0,
            smart_tab_naming: true,
            sidebar_open: false,
            sidebar_width: SIDEBAR_DEFAULT_WIDTH,
            sidebar_tab: SidebarTab::Claw,
            claw_sidebar: boxxy_claw_ui::ClawSidebarState::default(),
            colors_sidebar: ColorsSidebarState::default(),
            bookmarks_sidebar: BookmarksSidebarState::default(),
            sidebar_menu: boxxy_terminal::AppMenuState::default(),
            bookmark_editor_open: false,
            hide_headerbar: false,
            glass_tint: None,
            background_image: None,
            is_dev_mode: boxxy_sys_utils::is_dev_instance(),
            is_maximized: false,
            window_focused: true,
            window_visible: true,
            keyboard_elsewhere: false,
            window_buttons: WindowButtonLayout::detect().clone(),
            hamburger_open: false,
            tab_overview: TabOverviewState::default(),
            pty_persistence: true,
            tab_bar: TabBarState::default(),
            close_guard: CloseFlowGuard::default(),
            close_request: None,
            close_dialog: None,
            bg_shells_dialog: BackgroundShellsDialogState::default(),
            update_dialog: None,
            store_dialog: BoxxyStoreDialog::new(),
            asset_updates_toast: PendingAssetUpdateToast::default(),
            welcome_dialog: WelcomeDialogState::new(),
            whats_new_dialog: WhatsNewDialogState::new(),
            boxxy_news_dialog: BoxxyNewsDialogState::new(),
            toast_region: ToastRegionState::new(),
            sound_cues: SoundCuePlayer::new(),
            pending_tear_offs: Vec::new(),
            home_dir_override: None,
            hostname_override: None,
            next_tab_seq: 2,
        }
    }

    pub fn sync_modal_toast_deferral(&mut self) {
        let asking = self
            .active_tab()
            .and_then(|t| t.terminal.active_pane())
            .is_some_and(PaneState::is_btw_open);
        let modal = self.has_open_dialog() || asking;
        self.toast_region.set_modal_open(modal);
    }

    /// Tells about a new version, unless the dialog about it is open.
    pub fn offer_update(&mut self, offer: UpdateOffer) {
        if self.update_dialog.is_none() {
            self.toast_region.push_update(offer);
        }
    }

    /// Opens or closes the dialog about a new version. Returns the version that `action` is about.
    pub fn apply_update_action(&mut self, action: &UpdateAction) -> Option<UpdateOffer> {
        let offer = match action {
            UpdateAction::Open(offer) => {
                self.toast_region.withdraw(UPDATE_KEY);
                self.update_dialog = Some(offer.clone());
                self.update_dialog.clone()
            }
            UpdateAction::SeeChanges => self.update_dialog.clone(),
            UpdateAction::Later | UpdateAction::Download | UpdateAction::Restart => {
                self.update_dialog.take()
            }
        };
        self.sync_modal_toast_deferral();
        offer
    }

    /// Whether one of the window's own dialogs is open.
    #[must_use]
    pub fn has_open_dialog(&self) -> bool {
        self.store_dialog.is_open()
            || self.welcome_dialog.open
            || self.whats_new_dialog.open
            || self.boxxy_news_dialog.open
            || self.close_dialog.is_some()
            || self.update_dialog.is_some()
            || self.bg_shells_dialog.open
            || self.bookmarks_sidebar.deleting.is_some()
            || self.bookmark_editor_open
    }

    #[must_use]
    pub fn is_bookmark_menu_open(&self) -> bool {
        self.sidebar_open
            && self.sidebar_tab == SidebarTab::Bookmarks
            && self.bookmarks_sidebar.menu.is_some()
    }

    #[must_use]
    pub fn is_headerbar_visible(&self) -> bool {
        if !self.hide_headerbar {
            return true;
        }
        self.active_tab().is_some_and(|t| t.is_non_terminal)
    }

    pub const fn set_sidebar_width(&mut self, width: f32) {
        self.sidebar_width = width.clamp(SIDEBAR_MIN_WIDTH, SIDEBAR_MAX_WIDTH);
    }

    #[must_use]
    pub fn resolved_titles(&self) -> Vec<ResolvedTabTitle> {
        let inputs: Vec<TabTitleInput> = self.tabs.iter().map(WindowTab::title_input).collect();
        if self.home_dir_override.is_some() || self.hostname_override.is_some() {
            resolve_tab_titles(
                &inputs,
                self.smart_tab_naming,
                self.home_dir_override.as_deref(),
                self.hostname_override.as_deref(),
            )
        } else {
            crate::tab_title::resolve_tab_titles_for_host(&inputs, self.smart_tab_naming)
        }
    }

    #[must_use]
    pub fn active_tab(&self) -> Option<&WindowTab> {
        self.tabs.get(self.active_tab_idx)
    }

    pub fn active_tab_mut(&mut self) -> Option<&mut WindowTab> {
        self.tabs.get_mut(self.active_tab_idx)
    }

    /// The ids of the panes of all tabs.
    pub fn pane_ids(&self) -> impl Iterator<Item = String> + '_ {
        let panes = self.tabs.iter().flat_map(|t| t.terminal.panes.keys());
        panes.cloned()
    }

    /// Finds a pane by id in any tab.
    #[must_use]
    pub fn pane(&self, pane_id: &str) -> Option<&PaneState> {
        self.tabs.iter().find_map(|t| t.terminal.panes.get(pane_id))
    }

    pub fn pane_mut(&mut self, pane_id: &str) -> Option<&mut PaneState> {
        self.tabs
            .iter_mut()
            .find_map(|t| t.terminal.panes.get_mut(pane_id))
    }

    pub fn add_tab(&mut self, mut tab: WindowTab) -> String {
        if tab.meta.id.is_empty() {
            let id = self.next_tab_id();
            tab.meta.id = id.clone();
            tab.terminal.id = id;
        }
        let id = tab.meta.id.clone();
        self.tabs.push(tab);
        self.active_tab_idx = self.tabs.len().saturating_sub(1);
        self.sync_pane_lifecycle();
        id
    }

    /// Tabs keep their id when they move to another window, so no two windows give the same one.
    fn next_tab_id(&mut self) -> String {
        let seq = self.next_tab_seq;
        self.next_tab_seq += 1;
        match self.window_id.strip_prefix("window-") {
            Some(window) => format!("tab-{window}-{seq}"),
            None => format!("tab-{seq}"),
        }
    }

    pub fn add_blank_tab(&mut self) -> String {
        let tab_id = self.next_tab_id();
        let pane = PaneState::new_blank(new_pane_id());
        self.add_tab(WindowTab::new(tab_id, pane))
    }

    pub fn select_tab(&mut self, idx: usize) -> bool {
        if idx < self.tabs.len() {
            self.active_tab_idx = idx;
            if let Some(tab) = self.tabs.get_mut(idx) {
                tab.meta.bell_ringing = false;
            }
            self.sync_pane_lifecycle();
            true
        } else {
            false
        }
    }

    /// Whether the active pane gets the keys that are pressed.
    #[must_use]
    pub const fn terminal_has_keyboard(&self) -> bool {
        self.window_focused
            && self.window_visible
            && !self.tab_overview.open
            && !self.keyboard_elsewhere
    }

    /// Records whether something else has the keyboard. Returns whether that changed.
    pub fn set_keyboard_elsewhere(&mut self, elsewhere: bool) -> bool {
        if std::mem::replace(&mut self.keyboard_elsewhere, elsewhere) == elsewhere {
            return false;
        }
        self.sync_pane_lifecycle();
        true
    }

    /// Synchronizes `DECSET 1004` (`FOCUS_IN_OUT`) and `DECSET 2033` (`VISIBILITY_REPORTS` +
    /// hidden-tab GPU cache release) across all tabs and panes in focus-out-before-focus-in order.
    pub fn sync_pane_lifecycle(&mut self) {
        let keyboard_elsewhere = self.keyboard_elsewhere;
        let has_keyboard = self.window_focused && !keyboard_elsewhere;
        let win_focused = self.window_focused;
        let win_visible = self.window_visible;
        let overview_open = self.tab_overview.open;
        let active_tab_idx = self.active_tab_idx;

        for (tab_idx, tab) in self.tabs.iter_mut().enumerate() {
            let tab_vis =
                win_visible && !overview_open && tab_idx == active_tab_idx && !tab.is_non_terminal;
            let active_pid = tab.terminal.active_pane_id.clone();
            let is_max = tab.terminal.is_maximized;
            for (pid, pane) in &mut tab.terminal.panes {
                pane.window_focused.set(win_focused);
                let is_active_pane = tab_vis && *pid == active_pid;
                if !is_active_pane || !has_keyboard {
                    pane.set_effective_focus(false);
                }
                let pane_vis = tab_vis && (!is_max || *pid == active_pid);
                if !pane_vis {
                    pane.set_visible(false);
                }
            }
        }

        if win_visible
            && !overview_open
            && let Some(tab) = self.tabs.get_mut(active_tab_idx)
            && !tab.is_non_terminal
        {
            let active_pid = tab.terminal.active_pane_id.clone();
            let is_max = tab.terminal.is_maximized;
            for (pid, pane) in &mut tab.terminal.panes {
                let pane_vis = !is_max || *pid == active_pid;
                if pane_vis {
                    pane.set_visible(true);
                }
                if *pid == active_pid && has_keyboard {
                    pane.set_effective_focus(true);
                }
            }
        }
    }

    /// Asks the host to close `scope`. It first finds out what still runs there, off the UI
    /// thread, so nothing closes here. Ignored while another request is being handled.
    pub fn request_close(&mut self, scope: CloseScope) {
        let last_tab = self.tabs.len() <= 1;
        let scope = match scope {
            CloseScope::OtherTabs { .. } if last_tab => return,
            CloseScope::Tab { .. } if last_tab => CloseScope::Window,
            scope => scope,
        };
        if self.close_guard.try_begin() {
            self.close_request = Some(scope);
        }
    }

    /// The request that the host has to look into now.
    pub const fn take_close_request(&mut self) -> Option<CloseScope> {
        self.close_request.take()
    }

    /// Decides about `scope`, now that it is known what runs there. Returns what to do with its
    /// shells, or none after opening the dialog that asks.
    pub fn close_checked(&mut self, scope: CloseScope, work: CloseWork) -> Option<CloseFate> {
        let fate = decide_close(&work, self.pty_persistence);
        if fate.is_none() {
            let items = work.items;
            self.close_dialog = Some(CloseDialogState { scope, items });
        }
        fate
    }

    /// Closes the dialog. Returns what to close and how, or none after Cancel.
    pub fn resolve_close_dialog(
        &mut self,
        decision: CloseDecision,
    ) -> Option<(CloseScope, CloseFate)> {
        let answer = self
            .close_dialog
            .take()
            .map(|d| d.scope)
            .zip(decision.fate());
        if answer.is_none() {
            self.close_guard.finish();
        }
        answer
    }

    /// The panes that closing `scope` would close.
    #[must_use]
    pub fn panes_in(&self, scope: &CloseScope) -> Vec<&PaneState> {
        let in_tabs = |wanted: &dyn Fn(&str) -> bool| {
            let tabs = self.tabs.iter().filter(|t| wanted(&t.meta.id));
            tabs.flat_map(|t| t.terminal.panes.values()).collect()
        };
        match scope {
            CloseScope::Pane { pane_id, .. } => self.pane(pane_id).into_iter().collect(),
            CloseScope::Tab { tab_id } => in_tabs(&|id| id == tab_id),
            CloseScope::OtherTabs { keep_id } => in_tabs(&|id| id != keep_id),
            CloseScope::Window => in_tabs(&|_| true),
        }
    }

    /// Closes `scope` at once. Returns the shells and conversations that are left for the daemon,
    /// which outlive their panes until [`ClosedPane::settle`]. The tabs of a closed window stay, since the host closes the window.
    pub fn close(&mut self, scope: &CloseScope) -> Vec<ClosedPane> {
        let mut closed = Vec::new();
        let mut close_tabs = |tabs: &mut dyn Iterator<Item = &mut WindowTab>| {
            for tab in tabs {
                closed.extend(tab.terminal.panes.values_mut().map(PaneState::close));
            }
        };
        let active_id = self.active_tab().map(|t| t.meta.id.clone());
        match scope {
            CloseScope::Pane { tab_id, pane_id } => {
                let tab = self.tabs.iter_mut().find(|t| t.meta.id == *tab_id);
                let pane = tab.and_then(|t| t.terminal.extract_pane(pane_id));
                closed.extend(pane.map(|mut extracted| extracted.pane.close()));
            }
            CloseScope::Tab { tab_id } if self.tabs.len() > 1 => {
                close_tabs(&mut self.tabs.iter_mut().filter(|t| t.meta.id == *tab_id));
                self.tabs.retain(|t| t.meta.id != *tab_id);
            }
            CloseScope::OtherTabs { keep_id }
                if self.tabs.iter().any(|t| t.meta.id == *keep_id) =>
            {
                close_tabs(&mut self.tabs.iter_mut().filter(|t| t.meta.id != *keep_id));
                self.tabs.retain(|t| t.meta.id == *keep_id);
            }
            CloseScope::Tab { .. } | CloseScope::OtherTabs { .. } => {}
            CloseScope::Window => close_tabs(&mut self.tabs.iter_mut()),
        }
        let still_active = self
            .tabs
            .iter()
            .position(|t| Some(&t.meta.id) == active_id.as_ref());
        self.active_tab_idx = still_active
            .unwrap_or_else(|| self.active_tab_idx.min(self.tabs.len().saturating_sub(1)));
        self.sync_pane_lifecycle();
        closed
    }

    pub fn apply_action(&mut self, action: WindowAction) {
        let mut dummy_tx = Tx::default();
        self.apply_action_with_tx::<()>(action, &mut dummy_tx);
    }

    pub fn apply_action_with_tx<S: 'static>(&mut self, action: WindowAction, tx: &mut Tx) {
        match action {
            WindowAction::ToggleSidebar => {
                self.sidebar_open = !self.sidebar_open;
            }
            WindowAction::OpenSidebarMenu { x, y } => self.open_sidebar_menu(x, y),
            WindowAction::DismissSidebarMenu => self.sidebar_menu.dismiss(),
            WindowAction::ToggleHeaderBar => {
                self.hide_headerbar = !self.hide_headerbar;
            }
            WindowAction::ToggleTabOverview => {
                if self.tab_overview.open {
                    self.tab_overview.dismiss();
                } else {
                    let active_id = self
                        .active_tab()
                        .map(|t| t.meta.id.clone())
                        .unwrap_or_default();
                    self.tab_overview
                        .open_anchored(self.active_tab_idx, active_id);
                }
            }
            WindowAction::TabOverview(ov) => match ov {
                TabOverviewAction::SelectTab(idx) => {
                    self.select_tab(idx);
                    self.tab_overview.dismiss();
                }
                TabOverviewAction::CloseTab(tab_id) => {
                    self.request_close(CloseScope::Tab { tab_id });
                }
                TabOverviewAction::NewTab => {
                    self.add_blank_tab();
                    self.tab_overview.dismiss();
                }
                TabOverviewAction::ToggleSearch => {
                    self.tab_overview.search_open = !self.tab_overview.search_open;
                    if !self.tab_overview.search_open {
                        self.tab_overview.search_query.clear();
                    }
                }
                TabOverviewAction::SetSearchQuery(q) => {
                    self.tab_overview.search_open = true;
                    self.tab_overview.search_query = q;
                    self.tab_overview.selected_index = 0;
                }
                TabOverviewAction::LaunchBookmark(_) | TabOverviewAction::Dismiss => {
                    self.tab_overview.dismiss();
                }
                TabOverviewAction::OpenTabMenu(tab_id) => {
                    self.tab_bar
                        .context_menu
                        .open(tab_id, TabMenuPlace::Overview);
                }
                TabOverviewAction::OpenBackgroundShells => {
                    self.tab_overview.dismiss();
                    self.bg_shells_dialog.open = true;
                }
            },
            WindowAction::ToggleHamburger => {
                self.hamburger_open = !self.hamburger_open;
            }
            WindowAction::OpenBackgroundShells => {
                self.bg_shells_dialog.open = true;
                self.hamburger_open = false;
            }
            WindowAction::ResizeSidebar(w) | WindowAction::CommitSidebarWidth(w) => {
                self.set_sidebar_width(w);
            }
            WindowAction::SetSidebarTab(tab) => {
                self.sidebar_tab = tab;
            }
            WindowAction::ClawSidebar(sa) => {
                self.claw_sidebar.apply_action(sa, chrono::Utc::now());
            }
            WindowAction::Bookmarks(act) => {
                let _ = self.bookmarks_sidebar.apply_action(&act);
                self.sync_modal_toast_deferral();
            }
            WindowAction::SetColorsFilter(query) => {
                self.colors_sidebar.set_query(query);
            }
            WindowAction::TerminalPalette(PaletteAction::Save) => {}
            WindowAction::TerminalPalette(
                PaletteAction::Select(name) | PaletteAction::Preview(name),
            ) => {
                self.colors_sidebar.active_palette.clone_from(&name);
                if let Some(parsed) = boxxy_themes::load_palette(&name) {
                    for tab in &mut self.tabs {
                        for pane in tab.terminal.panes.values_mut() {
                            let is_dark = boxxy_vte::engine::term::is_dark_rgb(
                                boxxy_vte::view::color_to_srgb_u8(pane.view.palette.background),
                            );
                            let variant = if is_dark { parsed.dark } else { parsed.light };
                            let opacity = pane.view.palette.background.a;
                            for (dst, hex_str) in
                                pane.view.palette.ansi.iter_mut().zip(variant.colors.iter())
                            {
                                *dst = boxxy_themes::parse_rune_color(hex_str, *dst);
                            }
                            pane.view.palette.foreground = boxxy_themes::parse_rune_color(
                                variant.foreground,
                                pane.view.palette.foreground,
                            );
                            pane.view.palette.background = boxxy_themes::parse_rune_color(
                                variant.background,
                                pane.view.palette.background,
                            )
                            .alpha(opacity);
                            pane.view.palette.cursor = boxxy_themes::parse_rune_color(
                                variant.cursor,
                                pane.view.palette.foreground,
                            );
                            pane.view.palette.revision = pane.view.palette.revision.wrapping_add(1);
                        }
                    }
                }
            }
            WindowAction::RequestCloseWindow => {
                self.request_close(CloseScope::Window);
            }
            // The host carries out the answer; here only the dialog goes away.
            WindowAction::CloseDialog(decision) => {
                let _ = self.resolve_close_dialog(decision);
                self.close_guard.finish();
            }
            // The host carries it out.
            WindowAction::Update(act) => {
                let _ = self.apply_update_action(&act);
            }
            WindowAction::BackgroundShells(act) => self.bg_shells_dialog.apply(&act),
            WindowAction::TabBar(tb) => self.apply_tab_bar_action(tb),
            WindowAction::Terminal(ta) => {
                self.apply_terminal_tab_action::<S>(ta, tx);
            }
            WindowAction::OpenCommandPalette
            | WindowAction::OpenPreferences
            | WindowAction::OpenPreferencesPage(_)
            | WindowAction::OpenModelSelection { .. }
            | WindowAction::MinimizeWindow
            | WindowAction::MaximizeWindow => {}
            WindowAction::OpenStore(req) => {
                self.store_dialog.open(
                    req,
                    Some(Arc::new(WindowStoreThemeHost)),
                    Some(Arc::new(WindowStoreSkillHost)),
                );
                self.sync_modal_toast_deferral();
            }
            WindowAction::Store(act) => {
                self.store_dialog.apply(act);
                self.sync_modal_toast_deferral();
            }
            WindowAction::OpenWelcome => {
                self.welcome_dialog.open();
                self.sync_modal_toast_deferral();
            }
            WindowAction::Welcome(act) => {
                self.welcome_dialog.apply(act);
                self.sync_modal_toast_deferral();
            }
            WindowAction::OpenWhatsNew => {
                self.whats_new_dialog.open();
                self.sync_modal_toast_deferral();
            }
            WindowAction::WhatsNew(act) => {
                let _ = self.whats_new_dialog.apply(act);
                self.sync_modal_toast_deferral();
            }
            WindowAction::OpenBoxxyNews => {
                self.boxxy_news_dialog.open(None);
                self.sync_modal_toast_deferral();
            }
            WindowAction::BoxxyNews(act) => {
                let _ = self.boxxy_news_dialog.apply(act);
                self.sync_modal_toast_deferral();
            }
            WindowAction::Toast(act) => match act {
                ToastAction::Dismiss { id, .. } => {
                    let _ = self.toast_region.dismiss(&id);
                }
                ToastAction::OpenUpdate(offer) => {
                    let _ = self.apply_update_action(&UpdateAction::Open(offer));
                }
                ToastAction::Hover { id, over } => self.toast_region.hover(id, over),
                ToastAction::JumpToTabPane {
                    toast_id,
                    tab_id,
                    pane_id,
                } => {
                    let _ = self.toast_region.dismiss(&toast_id);
                    if let Some(idx) = self.tabs.iter().position(|t| t.meta.id == tab_id) {
                        self.select_tab(idx);
                        if let Some(tab) = self.tabs.get_mut(idx) {
                            tab.terminal.focus_pane(&pane_id);
                        }
                    }
                }
                ToastAction::DaemonTarget { toast_id, target } => {
                    let _ = self.toast_region.dismiss(&toast_id);
                    if let boxxy_claw_protocol::DaemonNotificationTarget::FocusPane { pane_id } =
                        target
                        && let Some(idx) = self
                            .tabs
                            .iter()
                            .position(|t| t.terminal.panes.contains_key(&pane_id))
                    {
                        self.select_tab(idx);
                        if let Some(tab) = self.tabs.get_mut(idx) {
                            tab.terminal.focus_pane(&pane_id);
                        }
                    }
                }
                ToastAction::OpenNewsArticle {
                    toast_id,
                    article_id,
                } => {
                    let _ = self.toast_region.dismiss(&toast_id);
                    self.boxxy_news_dialog.open(Some(article_id));
                    self.sync_modal_toast_deferral();
                }
            },
            WindowAction::ReviewAssetUpdatesToast => {
                self.asset_updates_toast.dismiss();
                self.store_dialog.open(
                    StoreOpenRequest::Updates,
                    Some(Arc::new(WindowStoreThemeHost)),
                    Some(Arc::new(WindowStoreSkillHost)),
                );
                self.sync_modal_toast_deferral();
            }
            WindowAction::DismissAssetUpdatesToast => {
                self.asset_updates_toast.dismiss();
            }
        }
        self.sync_pane_lifecycle();
    }
}
