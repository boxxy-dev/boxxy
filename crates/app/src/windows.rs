//! The open windows of the app, and tabs that move between them. Every window has its own
//! [`LiveSession`], and all of them live on the UI thread.
//!
//! Background work of a pane keeps sending to the window it started in, so [`send`] looks up
//! where the pane is now.

#![forbid(unsafe_code)]

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{LazyLock, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

use boxxy_claw_widget::{ClawInput, ClawInputHost};
use boxxy_settings::Settings;
use boxxy_terminal::{PaneState, new_pane_id};
use boxxy_window::{AppWindowState, TabDragPayload, TornOffTab, WindowTab};

use crate::app_window;
use crate::live::{LiveEvent, LiveSession};
use crate::live_claw::Updates;
use crate::live_close::ShellUpdate;
use crate::live_launch::ShellLaunch;
use crate::single_instance::ActivationPayload;

pub(crate) const MAIN_WINDOW: &str = "main";

/// From the corner of a new window to the pointer that dropped a tab, so that it holds the tab.
const POINTER_IN_WINDOW: (i32, i32) = (140, 22);

#[derive(Default)]
struct Routes {
    windows: Vec<Updates>,
    /// Where the events of a pane go, by pane id. Panes that never moved may be missing.
    panes: HashMap<String, Updates>,
    /// The window that had the keyboard last.
    focused: Option<Updates>,
}

/// Brings a window to the front, with the activation token of whoever asked for it.
type Raise = Box<dyn Fn(Option<String>)>;

static ROUTES: LazyLock<RwLock<Routes>> = LazyLock::new(RwLock::default);
static NEXT_WINDOW: AtomicUsize = AtomicUsize::new(2);

thread_local! {
    static OPEN: RefCell<Vec<LiveSession>> = const { RefCell::new(Vec::new()) };
    /// By window id.
    static RAISE: RefCell<HashMap<String, Raise>> = RefCell::default();
    /// Unsent text of panes on their way to another window.
    static DRAFTS: RefCell<HashMap<String, ClawInput>> = RefCell::default();
}

fn routes() -> RwLockReadGuard<'static, Routes> {
    ROUTES.read().unwrap_or_else(PoisonError::into_inner)
}

fn routes_mut() -> RwLockWriteGuard<'static, Routes> {
    ROUTES.write().unwrap_or_else(PoisonError::into_inner)
}

/// Sends an event of `pane_id` to the window that has the pane, or to `from`.
pub(crate) fn send(from: &Updates, pane_id: Option<&str>, event: LiveEvent) {
    let to = {
        // Held while sending, so that no event overtakes those that `hand_over` moves.
        let routes = routes();
        let to = pane_id.and_then(|id| routes.panes.get(id)).unwrap_or(from);
        to.queue(event);
        to.clone()
    };
    to.wake();
}

/// Sends an event to `from` and to all other windows.
pub(crate) fn send_to_all(from: &Updates, event: impl Fn() -> LiveEvent) {
    let others: Vec<_> = {
        let routes = routes();
        let others = routes.windows.iter().filter(|w| !w.is_same_window(from));
        others.cloned().collect()
    };
    for window in others.iter().chain([from]) {
        window.queue(event());
        window.wake();
    }
}

/// Sends an event to every window but the first, whose [`rune::AppHandle`] the app has.
pub(crate) fn send_to_later_windows(event: impl Fn() -> LiveEvent) {
    let windows = routes().windows.clone();
    for window in windows.iter().filter(|w| !w.is_main()) {
        window.queue(event());
        window.wake();
    }
}

/// Sends an event to the window that answers for the whole app.
pub(crate) fn send_to_first(event: LiveEvent) {
    let first = routes().windows.first().cloned();
    if let Some(first) = first {
        first.send(event);
    }
}

/// `live` can take events and tabs from now on.
pub(crate) fn opened(live: &LiveSession) {
    let updates = live.updates();
    let mut routes = routes_mut();
    for id in live.window.borrow().pane_ids() {
        routes.panes.insert(id, updates.clone());
    }
    routes.windows.push(updates);
    OPEN.with_borrow_mut(|open| open.push(live.clone()));
}

pub(crate) fn closed(live: &LiveSession) {
    let updates = live.updates();
    let mut routes = routes_mut();
    routes.windows.retain(|w| !w.is_same_window(&updates));
    routes.panes.retain(|_, w| !w.is_same_window(&updates));
    if routes
        .focused
        .as_ref()
        .is_some_and(|w| w.is_same_window(&updates))
    {
        routes.focused = None;
    }
    OPEN.with_borrow_mut(|open| open.retain(|other| !other.is_same_window(live)));
    RAISE.with_borrow_mut(|raise| raise.remove(&live.window.borrow().window_id));
}

pub(crate) fn focused(live: &LiveSession) {
    routes_mut().focused = Some(live.updates());
}

/// Hands a launch to the window that was used last. Returns `false` when none is open.
pub(crate) fn launch(payload: ActivationPayload) -> bool {
    let window = {
        let routes = routes();
        routes
            .focused
            .as_ref()
            .or_else(|| routes.windows.first())
            .cloned()
    };
    let Some(window) = window else {
        return false;
    };
    window.send(LiveEvent::Launch(Box::new(payload)));
    true
}

pub(crate) fn set_raise(window_id: &str, raise: impl Fn(Option<String>) + 'static) {
    RAISE.with_borrow_mut(|all| all.insert(window_id.to_string(), Box::new(raise)));
}

pub(crate) fn raise(window_id: &str, token: Option<String>) {
    RAISE.with_borrow(|all| {
        if let Some(raise) = all.get(window_id) {
            raise(token);
        }
    });
}

/// Whether this window answers for the whole app: the one that has been open the longest.
pub(crate) fn is_first(live: &LiveSession) -> bool {
    OPEN.with_borrow(|open| open.first().is_none_or(|first| first.is_same_window(live)))
}

fn find(is_it: impl Fn(&AppWindowState) -> bool) -> Option<LiveSession> {
    OPEN.with_borrow(|open| {
        let found = open
            .iter()
            .find(|live| live.window.try_borrow().is_ok_and(|win| is_it(&win)));
        found.cloned()
    })
}

/// Moves the queued and the future events of `panes` to their new window.
fn hand_over(panes: &[String], from: &LiveSession, to: &LiveSession) {
    let mut routes = routes_mut();
    for id in panes {
        routes.panes.insert(id.clone(), to.updates());
    }
    let queued: Vec<_> = std::iter::from_fn(|| from.rx.try_recv().ok()).collect();
    for event in queued {
        let moves = event
            .pane_id()
            .is_some_and(|id| panes.iter().any(|p| p == id));
        let _ = if moves { &to.tx } else { &from.tx }.try_send(event);
    }
    drop(routes);

    let (moved, kept) = from
        .waiting_bookmarks
        .take()
        .into_iter()
        .partition(|(pane_id, _)| panes.contains(pane_id));
    from.waiting_bookmarks.replace(kept);
    to.waiting_bookmarks.borrow_mut().extend::<Vec<_>>(moved);
}

/// Puts the text fields of panes that left `live` aside for their new window, and drops those of
/// closed panes.
pub(crate) fn leave_drafts(live: &LiveSession, win: &AppWindowState, inputs: &mut ClawInputHost) {
    if inputs.is_empty() {
        return;
    }
    for (pane_id, input) in inputs.take_closed(|id| win.pane(id).is_some()) {
        let to = routes().panes.get(&pane_id).cloned();
        if let Some(to) = to.filter(|to| !to.is_same_window(&live.updates())) {
            DRAFTS.with_borrow_mut(|drafts| drafts.insert(pane_id, input));
            to.send(LiveEvent::PtyWakeup);
        }
    }
}

/// Takes the text fields that came with the panes of `win`. Returns `true` if there were any.
pub(crate) fn take_drafts(win: &AppWindowState, inputs: &mut ClawInputHost) -> bool {
    DRAFTS.with_borrow_mut(|drafts| {
        let mut any = false;
        for (id, input) in drafts.extract_if(|id, _| win.pane(id).is_some()) {
            inputs.insert(id, input);
            any = true;
        }
        any
    })
}

fn next_window_id() -> String {
    format!("window-{}", NEXT_WINDOW.fetch_add(1, Ordering::Relaxed))
}

impl LiveSession {
    fn is_same_window(&self, other: &Self) -> bool {
        self.tx.same_channel(&other.tx)
    }

    /// The window that has `pane_id`, or this one if no window has it.
    pub(crate) fn window_of_pane(&self, pane_id: &str) -> Self {
        if self.window.borrow().pane(pane_id).is_some() {
            return self.clone();
        }
        find(|win| win.pane(pane_id).is_some()).unwrap_or_else(|| self.clone())
    }

    /// Takes a tab that was dropped here from its window.
    pub(crate) fn take_dropped_tab(&self, payload: &TabDragPayload, slot: Option<usize>) {
        if self.window.borrow().window_id == payload.window_id {
            return;
        }
        let Some(from) = find(|win| win.window_id == payload.window_id) else {
            return;
        };
        let Some(tab) = from.window.borrow_mut().take_tab(&payload.tab_id) else {
            return;
        };
        let panes: Vec<_> = tab.terminal.panes.keys().cloned().collect();
        self.window
            .borrow_mut()
            .insert_tab(slot.unwrap_or(usize::MAX), tab);
        hand_over(&panes, &from, self);
        self.updates().send(LiveEvent::PtyWakeup);
        if from.window.borrow().tabs.is_empty() {
            from.updates().shell(ShellUpdate::CloseWindow);
        } else {
            from.updates().send(LiveEvent::PtyWakeup);
        }
    }

    /// Closes the places that other windows made for a dragged tab of this one. Rune tells only
    /// this window when a drag is given up.
    pub(crate) fn close_gaps_elsewhere(&self) {
        while let Some(other) = find(|win| win.tab_bar.incoming.is_some()) {
            other.window.borrow_mut().tab_bar.incoming = None;
            other.updates().send(LiveEvent::PtyWakeup);
        }
    }

    /// Opens a window for each tab that was dragged out of this one, or sent out by its menu.
    pub(crate) fn open_torn_off_tabs(&self) {
        let torn = std::mem::take(&mut self.window.borrow_mut().pending_tear_offs);
        for torn in torn {
            let screen = torn.screen;
            let live = self.window_for(torn);
            let at = screen.map(|(x, y)| (x - POINTER_IN_WINDOW.0, y - POINTER_IN_WINDOW.1));
            app_window::open(live, self.window_snapshot.get().floating_size(), at);
        }
    }

    /// The state of a new window that has only the tab `torn`.
    pub(crate) fn window_for(&self, torn: TornOffTab) -> Self {
        let panes: Vec<_> = torn.tab.terminal.panes.keys().cloned().collect();
        let live = Self::with_tab(next_window_id(), torn.tab);
        live.has_shell.set(true);
        hand_over(&panes, self, &live);
        live
    }

    /// Opens a window with a new shell, and returns its id.
    pub(crate) fn open_new_window(&self, shell: ShellLaunch) -> String {
        let window_id = next_window_id();
        let mut pane = PaneState::new_blank(new_pane_id());
        pane.apply_settings(&Settings::load(), self.is_dark());
        let tab_id = format!("tab-{}-1", window_id.trim_start_matches("window-"));
        let live = Self::with_tab(window_id.clone(), WindowTab::new(tab_id, pane));
        live.set_first_shell(shell);
        app_window::open(live, self.window_snapshot.get().floating_size(), None);
        window_id
    }
}
