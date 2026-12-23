//! The right-click menus of the window's panes, Claw drawers and sidebar, over everything else in
//! the window so that no pane clips it.

#![forbid(unsafe_code)]

use boxxy_terminal::{
    AppMenuAction, AppMenuContext, AppMenuSurface, PaneAction, TabAction, app_menu_view,
};
use rune::{El, Tx};
use rune_kit::Kit;

use crate::shell::{AppWindowState, WindowAction};

impl AppWindowState {
    #[must_use]
    pub fn is_context_menu_open(&self) -> bool {
        self.sidebar_menu.open
            || self.tab_bar.context_menu.open_tab_id.is_some()
            || self.active_tab().is_some_and(|t| {
                t.terminal
                    .panes
                    .values()
                    .any(|p| p.aux.as_ref().is_some_and(|a| a.app_menu.open))
            })
    }

    pub(crate) fn open_sidebar_menu(&mut self, x: f32, y: f32) {
        let context = AppMenuContext {
            surface: AppMenuSurface::Sidebar,
            chromeless: self.hide_headerbar,
            ..AppMenuContext::default()
        };
        self.sidebar_menu.show(x, y, context);
    }
}

pub(crate) fn context_menu_view<S, W>(
    win: &AppWindowState,
    window_width: f32,
    kit: &Kit,
    on_window_cmd: W,
) -> Option<El>
where
    S: 'static,
    W: Fn(&mut S, WindowAction, &mut Tx) + Clone + 'static,
{
    if win.sidebar_menu.open {
        return app_menu_view(
            &win.sidebar_menu,
            window_width,
            "sidebar-menu",
            win.sidebar_open,
            kit,
            move |s: &mut S, act, tx: &mut Tx| {
                on_window_cmd(s, WindowAction::DismissSidebarMenu, tx);
                let action = match act {
                    AppMenuAction::CommandPalette => WindowAction::OpenCommandPalette,
                    AppMenuAction::Preferences => WindowAction::OpenPreferences,
                    AppMenuAction::ToggleSidebar => WindowAction::ToggleSidebar,
                    AppMenuAction::TabsOverview => WindowAction::ToggleTabOverview,
                    _ => return,
                };
                on_window_cmd(s, action, tx);
            },
        );
    }
    let panes = &win.active_tab()?.terminal.panes;
    let (pane, menu) = panes.values().find_map(|p| {
        let menu = &p.aux.as_ref()?.app_menu;
        menu.open.then_some((p, menu))
    })?;
    let pane_id = pane.id.clone();
    app_menu_view(
        menu,
        window_width,
        &format!("pane-{pane_id}-menu"),
        win.sidebar_open,
        kit,
        move |s: &mut S, act, tx: &mut Tx| {
            let action = TabAction::Pane(PaneAction::Menu(pane_id.clone(), act));
            on_window_cmd(s, WindowAction::Terminal(action), tx);
        },
    )
}
