//! Complete keyboard, 54-action `boxxy-keybindings`, Kitty `CSI u` (`repeat` / `release` /
//! `key_base`), non-Latin XKB fallback, and Wayland / desktop IME (`zwp_text_input_v3`)
//! pipeline for `LiveSession`.

#![forbid(unsafe_code)]

use boxxy_claw_widget::ClawInputHost;
use boxxy_command_palette::CommandPaletteState;
use boxxy_keybindings::{
    FocusContext, KeyCode as KbKeyCode, ShortcutId, TerminalInputMode, keymap, resolve_shortcut,
};
use boxxy_model_selection::GlobalModelSelectorHost;
use boxxy_preferences::PreferencesLiveControls;
use boxxy_store::StoreOpenRequest;
use boxxy_terminal::{Direction, PaneState, SearchBarAction};
use boxxy_vte::engine::index::Direction as VteDirection;
use boxxy_vte::engine::term::ClipboardType;
use boxxy_vte::view::{
    TerminalKeyInput, resolve_latin_fallback_char, rune_key_to_vi_keycode, rune_mods_to_keybindings,
};
use boxxy_window::{
    COLORS_PANE_KEY, CloseScope, SidebarTab, TabBarAction, TabOverviewAction, WindowAction,
};
use rune::{Ime, Key, KeyEvent, Mods, Tx};

use crate::BootstrapState;
use crate::live::{LiveEvent, LiveSession};
use crate::live_launch::ShellLaunch;

impl LiveSession {
    /// Window-wide capture-phase key handler (`App::on_key_capture`):
    /// resolves all 54 `boxxy-keybindings` actions (honoring `FocusContext`, `TerminalInputMode`,
    /// `performable:Ctrl+C`, and non-Latin XKB layout fallback) and modal `Escape` dismissal
    /// before child controls consume the key.
    pub(crate) fn handle_key_capture<S: 'static>(
        &self,
        palette: &mut CommandPaletteState,
        prefs_controls: &mut PreferencesLiveControls,
        model_host: &mut GlobalModelSelectorHost,
        ev: &KeyEvent,
        tx: &mut Tx,
    ) -> bool {
        // Standalone modifier events are handled in `on_key` for Kitty `REPORT_ALL_KEYS_AS_ESC`.
        if matches!(ev.key, Key::Modifier { .. }) {
            return false;
        }

        // Let Rune's native `.on_escape` stacking inside `GlobalModelSelectorDialog` dismiss any
        // open `BoxxySelect` / `BoxxyFilterDropdown` popover first before closing the dialog.
        if model_host.is_open() {
            if let Some(primary_code) = rune_key_to_vi_keycode(&ev.key) {
                let fallback_code =
                    resolve_latin_fallback_char(ev, tx.key_base(), tx.physical_key())
                        .map(|ch| {
                            if ch == ' ' {
                                KbKeyCode::Space
                            } else {
                                KbKeyCode::Char(ch)
                            }
                        })
                        .filter(|&fb| fb != primary_code);
                let kb_mods = rune_mods_to_keybindings(ev.mods);
                let km = keymap();
                if let Some(ShortcutId::ModelSelection) = resolve_shortcut(
                    &km,
                    primary_code,
                    fallback_code,
                    kb_mods,
                    FocusContext::WindowChrome {
                        in_text_input: tx.text_focused(),
                    },
                    |_| true,
                ) {
                    model_host.close();
                    self.sync_modal_toast_state(false);
                    return true;
                }
            }
            return false;
        }

        // The lightbox and its menu are above everything else, and take all keys themselves.
        if self.media_open.get() {
            return false;
        }

        if let Some(handled) = self.record_shortcut_key(prefs_controls, ev, tx) {
            return handled;
        }

        if !palette.open
            && !self.prefs.borrow().is_open()
            && let Some(handled) = self.btw_key_capture(ev, tx)
        {
            return handled;
        }

        // An open context menu has the keyboard: Rune moves through it and closes it.
        if self.window.borrow().is_context_menu_open() {
            return false;
        }

        // 1. Escape dismissal for open top-level overlays / dialogs.
        if ev.key == Key::Escape && !ev.mods.ctrl && !ev.mods.alt && !ev.mods.shift && !ev.mods.logo
        {
            if palette.open {
                palette.close();
                return true;
            }
            {
                // Rune closes these, also over an open drawer.
                let win = self.window.borrow();
                if win.is_bookmark_menu_open()
                    || win.bookmarks_sidebar.deleting.is_some()
                    || win.bookmark_editor_open
                {
                    return false;
                }
            }
            if prefs_controls.is_list_open() {
                return false;
            }
            if let Some(prefs) = self.prefs.borrow_mut().inner.as_mut()
                && prefs.font_chooser.take().is_some()
            {
                prefs_controls.sync_from_state(prefs, self.is_dark());
                return true;
            }
            if let Some(prefs) = self.prefs.borrow_mut().inner.as_mut()
                && (std::mem::take(&mut prefs.confirm_reset_everything)
                    || std::mem::take(&mut prefs.confirm_reset_shortcuts))
            {
                return true;
            }
            if self.prefs.borrow().is_open() && prefs_controls.clear_shortcut_search() {
                return true;
            }
            if self.prefs.borrow().is_open() {
                self.prefs.borrow_mut().close();
                self.sync_modal_toast_state(false);
                return true;
            }
            if self.escape_news_dialogs() {
                return true;
            }
            {
                let mut win = self.window.borrow_mut();
                if let Some(store) = win.store_dialog.state() {
                    // An open menu or question, or a search with text, takes it first.
                    if store.takes_escape()
                        || (tx.text_focused()
                            && store.search_text().is_some_and(|text| !text.is_empty()))
                    {
                        return false;
                    }
                    win.store_dialog.close();
                    win.sync_modal_toast_deferral();
                    return true;
                }
                if win.tab_overview.open {
                    win.escape_tab_overview();
                    return true;
                }
                // The sidebar's search and palettes take it, also beside an open drawer.
                if tx.focus_within("bookmarks-search") || tx.focus_within(COLORS_PANE_KEY) {
                    return false;
                }
                if let Some(tab) = win.active_tab_mut()
                    && let Some(pane) = tab.terminal.active_pane_mut()
                {
                    if pane.is_search_input_focused()
                        || (pane.aux.as_ref().is_some_and(|a| a.search_bar.open)
                            && tx.text_focused())
                    {
                        pane.apply_search_action(SearchBarAction::Dismiss);
                        return true;
                    }
                    if pane.is_claw_drawer_visible() {
                        let action = pane.press_claw_escape(tx.clock(), tx.key_repeat());
                        let pane_id = pane.id.clone();
                        drop(win);
                        match action {
                            Some(action) => self.apply_claw_action(&pane_id, action, tx),
                            None => self.arm_claw_timers(tx),
                        }
                        return true;
                    }
                    if pane
                        .aux
                        .as_ref()
                        .is_some_and(|a| a.media_preview.active_uri.is_some())
                    {
                        if let Some(ref mut aux) = pane.aux {
                            aux.media_preview.clear();
                        }
                        return true;
                    }
                }
            }
        }

        // 2. When a full modal dialog (`Preferences`, `Store`, `CloseDialog`, `BackgroundShells`)
        // is open, suspend workspace shortcuts except toggling `Preferences` while inside it.
        let prefs_open = self.prefs.borrow().is_open();
        let other_modal_open = self.window.borrow().has_open_dialog();

        let Some(primary_code) = rune_key_to_vi_keycode(&ev.key) else {
            return false;
        };
        let fallback_code = resolve_latin_fallback_char(ev, tx.key_base(), tx.physical_key())
            .map(|ch| {
                if ch == ' ' {
                    KbKeyCode::Space
                } else {
                    KbKeyCode::Char(ch)
                }
            })
            .filter(|&fb| fb != primary_code);
        let kb_mods = rune_mods_to_keybindings(ev.mods);

        if self.window.borrow().bookmark_editor_open {
            let focus = FocusContext::WindowChrome {
                in_text_input: tx.text_focused(),
            };
            let shortcut = resolve_shortcut(
                &keymap(),
                primary_code,
                fallback_code,
                kb_mods,
                focus,
                |_| true,
            );
            let points = match shortcut {
                Some(ShortcutId::ZoomIn) => Some(1),
                Some(ShortcutId::ZoomOut) => Some(-1),
                Some(ShortcutId::ResetZoom) => None,
                _ => return false,
            };
            self.updates().send(LiveEvent::ZoomBookmarkEditor(points));
            return true;
        }
        if other_modal_open {
            return false;
        }
        if prefs_open {
            let km = keymap();
            if let Some(ShortcutId::Preferences) = resolve_shortcut(
                &km,
                primary_code,
                fallback_code,
                kb_mods,
                FocusContext::WindowChrome {
                    in_text_input: tx.text_focused(),
                },
                |_| true,
            ) {
                self.prefs.borrow_mut().close();
                self.sync_modal_toast_state(false);
                return true;
            }
            return false;
        }

        // 3. Determine active `FocusContext` for focus-scoped shortcut dispatch.
        let focus = self.current_focus_context(palette, tx.text_focused());
        let km = keymap();
        let matched = resolve_shortcut(&km, primary_code, fallback_code, kb_mods, focus, |id| {
            self.can_perform_shortcut(id)
        });

        if let Some(shortcut_id) = matched {
            // One-shot UI actions ignore OS key-repeat so holding `Ctrl+Shift+T` / `Ctrl+,`
            // doesn't spam dozens of dialogs, while zoom/tab-cycle/prompt-jump allow repeat.
            if tx.key_repeat() && !shortcut_allows_repeat(shortcut_id) {
                return true;
            }
            if shortcut_id == ShortcutId::ToggleViMode {
                let trigger = TerminalKeyInput::from_rune(ev, tx);
                let mut win = self.window.borrow_mut();
                if let Some(tab) = win.active_tab_mut()
                    && let Some(pane) = tab.terminal.active_pane_mut()
                {
                    pane.toggle_vi_mode_with_input(Some(&trigger));
                }
                return true;
            }
            self.execute_shortcut_id::<S>(shortcut_id, palette, prefs_controls, model_host, tx);
            return true;
        }

        false
    }

    /// Bubble-phase key handler (`AppSpec::on_key`): routes unhandled keys when no modal or
    /// text input owns focus into the active terminal pane (selection keys, scrollback keys,
    /// Vi mode, Kitty `CSI u`, and PTY input).
    pub(crate) fn handle_key<S: 'static>(
        &self,
        palette: &mut CommandPaletteState,
        model_host: &GlobalModelSelectorHost,
        claw_inputs: &mut ClawInputHost,
        ev: &KeyEvent,
        tx: &mut Tx,
    ) -> bool {
        if self.type_into_unfocused_ask(claw_inputs, ev, tx)
            || self.type_into_tab_overview(palette, model_host, claw_inputs, ev, tx)
        {
            return true;
        }
        if self.is_keyboard_elsewhere(palette, model_host, tx) {
            return false;
        }
        if self.type_into_unfocused_composer(claw_inputs, ev, tx) {
            return true;
        }

        let input = TerminalKeyInput::from_rune(ev, tx);
        let (handled, pending_op) = {
            let mut win = self.window.borrow_mut();
            if let Some(tab) = win.active_tab_mut() {
                if let Some(pane) = tab.terminal.active_pane_mut() {
                    let pane_id = pane.id.clone();
                    let (h, op) = pane.apply_key_down_with_vi::<S>(&input, tx);
                    (h, op.map(|o| (pane_id, o)))
                } else {
                    (false, None)
                }
            } else {
                (false, None)
            }
        };
        if let Some((pane_id, op)) = pending_op {
            self.spawn_vi_async_op(pane_id, op);
        }
        if handled {
            self.reset_cursor_blink(tx);
        }
        handled
    }

    /// Keys in the Tabs Overview that no control took: the arrows and Enter pick a tab, and typing
    /// starts a search.
    fn type_into_tab_overview(
        &self,
        palette: &CommandPaletteState,
        model_host: &GlobalModelSelectorHost,
        claw_inputs: &mut ClawInputHost,
        ev: &KeyEvent,
        tx: &Tx,
    ) -> bool {
        let covered = palette.open
            || model_host.is_open()
            || self.media_open.get()
            || self.prefs.borrow().is_open()
            || tx.text_focused();
        let mut win = self.window.borrow_mut();
        if covered || !win.tab_overview.open || win.has_open_dialog() || win.is_context_menu_open()
        {
            return false;
        }
        if ev.mods.ctrl && matches!(&ev.key, Key::Text(t) if ["f", "l"].contains(&t.as_str())) {
            win.tab_overview.open_search();
            return true;
        }
        if ev.mods.ctrl || ev.mods.alt || ev.mods.logo {
            return false;
        }
        let width = self.last_viewport.borrow().0;
        let step = |direction| TabOverviewAction::Move(direction, width);
        let action = match &ev.key {
            Key::Left => step(Direction::Left),
            Key::Right => step(Direction::Right),
            Key::Up => step(Direction::Up),
            Key::Down => step(Direction::Down),
            Key::Enter => TabOverviewAction::SelectCurrent,
            Key::Text(typed) if !typed.trim().is_empty() || win.tab_overview.search_open => {
                let field = &mut claw_inputs.tab_search;
                field.insert(typed);
                win.tab_overview.open_search();
                TabOverviewAction::SetSearchQuery(field.text.to_string())
            }
            _ => return false,
        };
        win.apply_action(WindowAction::TabOverview(action));
        true
    }

    /// Capture-phase key-release handler (`App::on_key_up_capture`): forwards key releases
    /// to the active terminal pane when `TermMode::REPORT_EVENT_TYPES` (`CSI u`) is active.
    pub(crate) fn handle_key_up(
        &self,
        palette: &CommandPaletteState,
        model_host: &GlobalModelSelectorHost,
        ev: &KeyEvent,
        tx: &mut Tx,
    ) -> bool {
        if self.is_keyboard_elsewhere(palette, model_host, tx) {
            return false;
        }

        let input = TerminalKeyInput::from_rune(ev, tx);
        let mut win = self.window.borrow_mut();
        if let Some(tab) = win.active_tab_mut()
            && let Some(pane) = tab.terminal.active_pane_mut()
        {
            return pane.apply_key_up(&input, tx);
        }
        false
    }

    /// Window modifier-state observer (`App::on_modifiers`): refreshes `Ctrl+hover` URL/path
    /// underlining immediately without requiring pointer movement.
    pub(crate) fn handle_modifiers(&self, mods: Mods, tx: &mut Tx) {
        let mut win = self.window.borrow_mut();
        if let Some(tab) = win.active_tab_mut()
            && let Some(pane) = tab.terminal.active_pane_mut()
        {
            pane.apply_modifiers_changed(mods, tx);
        } else {
            tx.live_only();
        }
    }

    /// Wayland / Desktop IME handler (`App::on_ime`): delivers `Ime::Preedit` inline composition
    /// and `Ime::Commit` UTF-8 text into the active PTY.
    pub(crate) fn handle_ime(
        &self,
        palette: &CommandPaletteState,
        model_host: &GlobalModelSelectorHost,
        claw_inputs: &mut ClawInputHost,
        ime: &Ime,
        tx: &mut Tx,
    ) -> bool {
        if self.ime_into_unfocused_ask(claw_inputs, ime, tx) {
            return true;
        }
        if self.is_keyboard_elsewhere(palette, model_host, tx) {
            return false;
        }
        if self.ime_into_unfocused_composer(claw_inputs, ime, tx) {
            return true;
        }

        let mut win = self.window.borrow_mut();
        if let Some(tab) = win.active_tab_mut()
            && let Some(pane) = tab.terminal.active_pane_mut()
        {
            if pane.is_search_input_focused() {
                if let Ime::Commit(s) = ime
                    && !s.is_empty()
                {
                    let synth = KeyEvent {
                        key: Key::Text(s.clone()),
                        mods: Mods::NONE,
                    };
                    return pane.handle_focused_overlay_key(&synth);
                }
                tx.live_only();
                return true;
            }
            return pane.apply_ime(ime, tx);
        }
        false
    }

    /// Executes any of the 54 `boxxy-keybindings` [`ShortcutId`] actions.
    pub(crate) fn execute_shortcut_id<S: 'static>(
        &self,
        id: ShortcutId,
        palette: &mut CommandPaletteState,
        prefs_controls: &mut PreferencesLiveControls,
        model_host: &mut GlobalModelSelectorHost,
        tx: &mut Tx,
    ) {
        let (vw, vh, _) = *self.last_viewport.borrow();
        let is_dark = self.is_dark();
        match id {
            // ── General ──────────────────────────────────────────────────────
            ShortcutId::NewWindow => {
                self.open_new_window(ShellLaunch {
                    cwd: self.inherited_cwd(),
                    ..ShellLaunch::default()
                });
            }
            ShortcutId::CommandPalette => {
                if palette.open {
                    palette.close();
                } else {
                    palette.open();
                }
            }
            ShortcutId::ToggleSidebar => {
                self.handle_window_action(WindowAction::ToggleSidebar);
            }
            ShortcutId::ToggleHeaderBar => {
                self.handle_window_action(WindowAction::ToggleHeaderBar);
            }
            ShortcutId::ClawBtw => self.open_btw(),
            ShortcutId::ToggleClawCodeBlocks => self.toggle_code_blocks(),
            ShortcutId::AskClaw => {
                let mut win = self.window.borrow_mut();
                if let Some(tab) = win.active_tab_mut()
                    && let Some(pane) = tab.terminal.active_pane_mut()
                {
                    pane.open_claw_with_extracted_text(None);
                }
            }
            ShortcutId::Preferences => {
                if self.prefs.borrow().is_open() {
                    self.prefs.borrow_mut().close();
                    self.sync_modal_toast_state(false);
                } else {
                    self.open_preferences_category(None, prefs_controls, is_dark);
                }
            }
            ShortcutId::DetachedSessions => {
                self.handle_window_action(WindowAction::OpenBackgroundShells);
            }
            ShortcutId::ModelSelection => {
                if model_host.is_open() {
                    model_host.close();
                    self.sync_modal_toast_state(false);
                } else {
                    self.open_model_selection(model_host, None, false);
                }
            }
            ShortcutId::BoxxyStore => {
                self.handle_window_action(WindowAction::OpenStore(StoreOpenRequest::Default));
            }
            ShortcutId::Bookmarks => {
                let mut win = self.window.borrow_mut();
                win.sidebar_open = true;
                win.sidebar_tab = SidebarTab::Bookmarks;
            }

            // ── Terminal ─────────────────────────────────────────────────────
            ShortcutId::Copy => {
                let mut win = self.window.borrow_mut();
                if let Some(tab) = win.active_tab_mut()
                    && let Some(pane) = tab.terminal.active_pane_mut()
                {
                    let _ = pane.copy_selection_with_tx::<S>(tx);
                }
            }
            ShortcutId::Paste => {
                let win = self.window.borrow();
                if let Some(tab) = win.active_tab()
                    && let Some(pane) = tab.terminal.active_pane()
                {
                    pane.paste_clipboard_with_tx(tx);
                }
            }
            ShortcutId::SelectAll => {
                let win = self.window.borrow();
                if let Some(tab) = win.active_tab()
                    && let Some(pane) = tab.terminal.active_pane()
                {
                    pane.select_all_with_tx::<S>(tx);
                }
            }
            ShortcutId::Search => {
                let mut win = self.window.borrow_mut();
                if let Some(tab) = win.active_tab_mut()
                    && let Some(pane) = tab.terminal.active_pane_mut()
                {
                    let is_open = pane.aux.as_ref().is_some_and(|a| a.search_bar.open);
                    if is_open {
                        pane.apply_search_action(SearchBarAction::Dismiss);
                    } else {
                        pane.open_search_bar();
                    }
                }
            }
            ShortcutId::ToggleViMode => {
                let mut win = self.window.borrow_mut();
                if let Some(tab) = win.active_tab_mut()
                    && let Some(pane) = tab.terminal.active_pane_mut()
                {
                    pane.toggle_vi_mode();
                }
            }
            ShortcutId::PrevPrompt => {
                let win = self.window.borrow();
                if let Some(tab) = win.active_tab()
                    && let Some(pane) = tab.terminal.active_pane()
                    && !pane.is_full_screen()
                    && let Some(ref backend) = pane.backend
                {
                    backend.scroll_to_prompt(VteDirection::Left);
                }
            }
            ShortcutId::NextPrompt => {
                let win = self.window.borrow();
                if let Some(tab) = win.active_tab()
                    && let Some(pane) = tab.terminal.active_pane()
                    && !pane.is_full_screen()
                    && let Some(ref backend) = pane.backend
                {
                    backend.scroll_to_prompt(VteDirection::Right);
                }
            }
            ShortcutId::CopyLastOutput => {
                let win = self.window.borrow();
                if let Some(tab) = win.active_tab()
                    && let Some(pane) = tab.terminal.active_pane()
                    && let Some(ref backend) = pane.backend
                {
                    backend.copy_last_command_output(ClipboardType::Clipboard);
                }
            }
            ShortcutId::OpenScrollback => {
                let win = self.window.borrow();
                if let Some(tab) = win.active_tab()
                    && let Some(pane) = tab.terminal.active_pane()
                {
                    pane.open_scrollback_in_editor();
                }
            }
            ShortcutId::ClearScrollback => {
                let win = self.window.borrow();
                if let Some(tab) = win.active_tab()
                    && let Some(pane) = tab.terminal.active_pane()
                    && let Some(ref backend) = pane.backend
                {
                    backend.clear_scrollback();
                }
            }
            ShortcutId::ResetTerminal => {
                let mut win = self.window.borrow_mut();
                if let Some(tab) = win.active_tab_mut()
                    && let Some(pane) = tab.terminal.active_pane_mut()
                {
                    pane.reset_terminal();
                }
            }
            ShortcutId::ZoomIn => {
                if self.zoom_claw(Some(1)) {
                    return;
                }
                let mut win = self.window.borrow_mut();
                if let Some(tab) = win.active_tab_mut()
                    && let Some(pane) = tab.terminal.active_pane_mut()
                {
                    let _ = pane.view.zoom_step(1.0);
                }
            }
            ShortcutId::ZoomOut => {
                if self.zoom_claw(Some(-1)) {
                    return;
                }
                let mut win = self.window.borrow_mut();
                if let Some(tab) = win.active_tab_mut()
                    && let Some(pane) = tab.terminal.active_pane_mut()
                {
                    let _ = pane.view.zoom_step(-1.0);
                }
            }
            ShortcutId::ResetZoom => {
                if self.zoom_claw(None) {
                    return;
                }
                let mut win = self.window.borrow_mut();
                if let Some(tab) = win.active_tab_mut()
                    && let Some(pane) = tab.terminal.active_pane_mut()
                {
                    let _ = pane.view.reset_zoom();
                }
            }

            // ── Split Panes ──────────────────────────────────────────────────
            ShortcutId::SplitDown => self.split_active_pane(Direction::Down),
            ShortcutId::SplitRight => self.split_active_pane(Direction::Right),
            ShortcutId::ClosePane => {
                let scope = self.window.borrow().active_tab().map(|tab| {
                    let tab_id = tab.meta.id.clone();
                    if tab.terminal.has_splits() {
                        let pane_id = tab.terminal.active_pane_id.clone();
                        CloseScope::Pane { tab_id, pane_id }
                    } else {
                        CloseScope::Tab { tab_id }
                    }
                });
                if let Some(scope) = scope {
                    self.request_close(scope);
                }
            }
            ShortcutId::ToggleMaximizePane => {
                let mut win = self.window.borrow_mut();
                if let Some(tab) = win.active_tab_mut() {
                    tab.terminal.toggle_maximize();
                }
                win.sync_pane_lifecycle();
            }
            ShortcutId::EqualizeSplits => {
                let mut win = self.window.borrow_mut();
                if let Some(tab) = win.active_tab_mut() {
                    tab.terminal.equalize_splits();
                }
            }
            ShortcutId::FocusUp => self.focus_split_dir(Direction::Up, vw, vh),
            ShortcutId::FocusDown => self.focus_split_dir(Direction::Down, vw, vh),
            ShortcutId::FocusLeft => self.focus_split_dir(Direction::Left, vw, vh),
            ShortcutId::FocusRight => self.focus_split_dir(Direction::Right, vw, vh),
            ShortcutId::SwapUp => self.swap_split_dir(Direction::Up, vw, vh),
            ShortcutId::SwapDown => self.swap_split_dir(Direction::Down, vw, vh),
            ShortcutId::SwapLeft => self.swap_split_dir(Direction::Left, vw, vh),
            ShortcutId::SwapRight => self.swap_split_dir(Direction::Right, vw, vh),

            // ── Tabs ─────────────────────────────────────────────────────────
            ShortcutId::NewTab => {
                self.handle_window_action(WindowAction::TabBar(TabBarAction::NewTab));
            }
            ShortcutId::CloseTab => {
                let tab_id = self.window.borrow().active_tab().map(|t| t.meta.id.clone());
                if let Some(tid) = tab_id {
                    self.request_close(CloseScope::Tab { tab_id: tid });
                }
            }
            ShortcutId::NextTab => {
                let mut win = self.window.borrow_mut();
                let count = win.tabs.len();
                if count > 1 {
                    let next = (win.active_tab_idx + 1) % count;
                    win.select_tab(next);
                }
            }
            ShortcutId::PrevTab => {
                let mut win = self.window.borrow_mut();
                let count = win.tabs.len();
                if count > 1 {
                    let prev = (win.active_tab_idx + count - 1) % count;
                    win.select_tab(prev);
                }
            }
            ShortcutId::TabOverview => {
                self.handle_window_action(WindowAction::ToggleTabOverview);
            }
            ShortcutId::SwitchTab1 => self.select_tab_index(0),
            ShortcutId::SwitchTab2 => self.select_tab_index(1),
            ShortcutId::SwitchTab3 => self.select_tab_index(2),
            ShortcutId::SwitchTab4 => self.select_tab_index(3),
            ShortcutId::SwitchTab5 => self.select_tab_index(4),
            ShortcutId::SwitchTab6 => self.select_tab_index(5),
            ShortcutId::SwitchTab7 => self.select_tab_index(6),
            ShortcutId::SwitchTab8 => self.select_tab_index(7),
            ShortcutId::SwitchTab9 => self.select_tab_index(8),
            ShortcutId::SwitchTab10 => self.select_tab_index(9),
        }
    }

    fn current_focus_context(
        &self,
        palette: &CommandPaletteState,
        text_focused: bool,
    ) -> FocusContext {
        if palette.open {
            return FocusContext::Popover;
        }
        let win = self.window.borrow();
        if win.tab_overview.open {
            return FocusContext::TabOverview {
                in_text_input: text_focused,
            };
        }
        if let Some(tab) = win.active_tab()
            && let Some(pane) = tab.terminal.active_pane()
        {
            if pane.is_search_input_focused()
                || (pane.aux.as_ref().is_some_and(|a| a.search_bar.open) && text_focused)
            {
                return FocusContext::TerminalSearchBar;
            }
            if pane.is_claw_input_focused()
                || (pane.aux.as_ref().is_some_and(|a| a.claw_drawer_open) && text_focused)
            {
                return FocusContext::ClawOverlay {
                    in_text_input: true,
                };
            }
            if text_focused {
                return FocusContext::WindowChrome {
                    in_text_input: true,
                };
            }
            let mode = if pane.view.vi.is_active() {
                if pane.view.vi.is_visual() {
                    TerminalInputMode::ViVisual
                } else {
                    TerminalInputMode::ViNormal
                }
            } else if pane.aux.as_ref().is_some_and(|a| a.search_bar.open) {
                TerminalInputMode::Search
            } else {
                TerminalInputMode::Normal
            };
            return FocusContext::Terminal(mode);
        }
        FocusContext::WindowChrome {
            in_text_input: text_focused,
        }
    }

    fn can_perform_shortcut(&self, id: ShortcutId) -> bool {
        let win = self.window.borrow();
        let Some(tab) = win.active_tab() else {
            return false;
        };
        match id {
            ShortcutId::Copy => tab
                .terminal
                .active_pane()
                .is_some_and(PaneState::has_copyable_selection),
            ShortcutId::Paste => true,
            ShortcutId::ClosePane => tab.terminal.panes.len() > 1,
            ShortcutId::ToggleMaximizePane | ShortcutId::EqualizeSplits => {
                tab.terminal.panes.len() > 1 || tab.terminal.is_maximized
            }
            _ => true,
        }
    }

    /// Whether a text field or something over the panes gets the keys instead of the terminal.
    pub(crate) fn is_keyboard_elsewhere(
        &self,
        palette: &CommandPaletteState,
        model_host: &GlobalModelSelectorHost,
        tx: &Tx,
    ) -> bool {
        tx.text_focused()
            || tx.focus_within(COLORS_PANE_KEY)
            || palette.open
            || model_host.is_open()
            || self.prefs.borrow().is_open()
            || self.has_blocking_window_overlay()
    }

    fn has_blocking_window_overlay(&self) -> bool {
        let win = self.window.borrow();
        self.media_open.get()
            || win.tab_overview.open
            || win.has_open_dialog()
            || win.is_bookmark_menu_open()
            || win.is_context_menu_open()
            || win
                .active_tab()
                .and_then(|t| t.terminal.active_pane())
                .is_some_and(|p| p.is_claw_asking() || p.is_btw_open())
    }

    fn focus_split_dir(&self, dir: Direction, vw: f32, vh: f32) {
        let mut win = self.window.borrow_mut();
        if let Some(tab) = win.active_tab_mut() {
            tab.terminal.focus_direction(dir, vw, vh);
        }
        win.sync_pane_lifecycle();
    }

    fn swap_split_dir(&self, dir: Direction, vw: f32, vh: f32) {
        let mut win = self.window.borrow_mut();
        if let Some(tab) = win.active_tab_mut() {
            tab.terminal.swap_direction(dir, vw, vh);
        }
    }

    fn select_tab_index(&self, idx: usize) {
        let mut win = self.window.borrow_mut();
        if idx < win.tabs.len() {
            win.select_tab(idx);
        }
    }

    /// The desktop asked to close the window. It stays for now: unsaved edits come first, then it
    /// takes a moment to find out what still runs, after which the window closes itself or asks.
    pub(crate) fn desktop_asked_to_close(&self, s: &mut BootstrapState, tx: &mut Tx) {
        if !self.keeps_window_for_bookmark(&mut s.live_bookmark_editor, tx) {
            self.request_close(CloseScope::Window);
        }
    }
}

const fn shortcut_allows_repeat(id: ShortcutId) -> bool {
    matches!(
        id,
        ShortcutId::PrevPrompt
            | ShortcutId::NextPrompt
            | ShortcutId::ZoomIn
            | ShortcutId::ZoomOut
            | ShortcutId::NextTab
            | ShortcutId::PrevTab
            | ShortcutId::FocusUp
            | ShortcutId::FocusDown
            | ShortcutId::FocusLeft
            | ShortcutId::FocusRight
    )
}
