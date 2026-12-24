//! The script bookmarks of the live app: one list for the Command Palette and the sidebar, and
//! what is pressed in the sidebar's page. Changes are saved off the UI thread. The page shows
//! them once they come back through `BOOKMARKS_EVENT_BUS`.

#![forbid(unsafe_code)]

use std::io;
use std::time::Duration;

use boxxy_ai_core::AiCredentials;
use boxxy_bookmarks::parser::BookmarkTemplate;
use boxxy_bookmarks::{
    BOOKMARKS_EVENT_BUS, Bookmark, BookmarkDraft, BookmarkEditorAction, BookmarkEditorRequest,
    BookmarkEditorState, BookmarkEntry, BookmarksManager, BookmarksSidebarAction,
    BroadcastRecvError,
};
use boxxy_command_palette::{CommandItem, CommandPaletteState};
use boxxy_settings::Settings;
use boxxy_vte::view::TerminalFontConfig;
use boxxy_window::{TabBarAction, WindowAction};
use rune::Tx;
use uuid::Uuid;

use crate::live::{LiveEvent, LiveSession};

const GENERATOR_PROMPT: &str = include_str!("../../../resources/prompts/bookmark_generator.md");
/// How long the model may take to write a script.
const GENERATE_TIMEOUT: Duration = Duration::from_secs(180);

/// Asks the Claw model for a script.
async fn generate_script(prompt: String) -> Result<String, String> {
    let settings = Settings::load();
    let creds = AiCredentials::new(
        settings.get_effective_api_keys(),
        settings.ollama_base_url.clone(),
    )
    .with_llama_cpp_url(settings.llama_cpp_base_url.clone())
    .with_custom_endpoints(settings.openai_compatible_endpoints.clone());
    let agent = boxxy_ai_core::create_agent(&settings.claw_model, &creds, GENERATOR_PROMPT);
    match tokio::time::timeout(GENERATE_TIMEOUT, agent.prompt(&prompt)).await {
        Ok(Ok(answer)) => Ok(answer.0),
        Ok(Err(err)) => Err(err.to_string()),
        Err(_) => Err("the model took too long to answer".into()),
    }
}

impl LiveSession {
    /// Loads the bookmarks, now and after each change.
    pub(crate) fn watch_bookmarks(&self) {
        let mut changes = BOOKMARKS_EVENT_BUS.subscribe();
        let updates = self.updates();
        let runtime = boxxy_sys_utils::runtime();
        runtime.spawn(async move {
            loop {
                let Ok(entries) = runtime.spawn_blocking(BookmarksManager::entries).await else {
                    return;
                };
                updates.send(LiveEvent::BookmarksChanged(entries));
                if matches!(changes.recv().await, Err(BroadcastRecvError::Closed)) {
                    return;
                }
                if updates.is_closed() {
                    return;
                }
            }
        });
    }

    pub(crate) fn show_bookmarks(
        &self,
        entries: Vec<BookmarkEntry>,
        palette: &mut CommandPaletteState,
    ) {
        let commands = entries.iter().map(|e| {
            let bookmark = &e.bookmark;
            CommandItem::bookmark(&bookmark.name, &bookmark.filename, bookmark.id.to_string())
        });
        palette.set_dynamic_commands(commands.collect());
        self.window
            .borrow_mut()
            .bookmarks_sidebar
            .set_entries(entries);
    }

    /// Carries out what was pressed in the sidebar's page, its menu or its question.
    pub(crate) fn handle_bookmark_action(&self, action: BookmarksSidebarAction, tx: &mut Tx) {
        let order = {
            let mut win = self.window.borrow_mut();
            let order = win.bookmarks_sidebar.apply_action(&action);
            win.sync_modal_toast_deferral();
            order
        };
        match action {
            BookmarksSidebarAction::Run(id) => self.run_bookmark(id),
            BookmarksSidebarAction::RunInNewTab(id) => {
                self.handle_window_action(WindowAction::TabBar(TabBarAction::NewTab));
                if let Some(pane_id) = self.active_pane_id() {
                    self.waiting_bookmarks.borrow_mut().push((pane_id, id));
                }
            }
            BookmarksSidebarAction::Copy(id) => self.copy_bookmark(id, tx),
            BookmarksSidebarAction::Rename { id, name } => {
                self.change_bookmarks("Could not rename the bookmark", move || {
                    BookmarksManager::rename(id, name)
                });
            }
            BookmarksSidebarAction::Delete(id) => {
                self.change_bookmarks("Could not delete the bookmark", move || {
                    BookmarksManager::delete(id)
                });
            }
            BookmarksSidebarAction::Drop => {
                if let Some(order) = order {
                    self.change_bookmarks("Could not save the new order", move || {
                        BookmarksManager::reorder(order)
                    });
                }
            }
            BookmarksSidebarAction::New => self.updates().send(LiveEvent::EditBookmark(None)),
            BookmarksSidebarAction::Edit(id) => {
                self.updates().send(LiveEvent::EditBookmark(Some(id)));
            }
            BookmarksSidebarAction::Search(_)
            | BookmarksSidebarAction::AskDelete(_)
            | BookmarksSidebarAction::CancelDelete
            | BookmarksSidebarAction::OpenMenu(_)
            | BookmarksSidebarAction::CloseMenu
            | BookmarksSidebarAction::ToggleRename
            | BookmarksSidebarAction::Drag(_)
            | BookmarksSidebarAction::CancelDrag => {}
        }
    }

    pub(crate) fn open_bookmark_editor(
        &self,
        editor: &mut Option<BookmarkEditorState>,
        id: Option<Uuid>,
        tx: &mut Tx,
    ) {
        if editor.is_some() {
            return;
        }
        let mut win = self.window.borrow_mut();
        let state = match id {
            Some(id) => match win.bookmarks_sidebar.entry(id) {
                Some(entry) => BookmarkEditorState::edit(entry),
                None => return,
            },
            None => BookmarkEditorState::new_blank(),
        };
        let settings = Settings::load();
        let font = TerminalFontConfig {
            family: settings.font_name.clone(),
            ..TerminalFontConfig::default()
        };
        let state = state
            .with_font(font.resolved_family(), f32::from(settings.font_size))
            .with_palette(boxxy_themes::load_palette(&settings.theme));
        tx.focus(state.first_field(), false);
        *editor = Some(state);
        win.bookmark_editor_open = true;
        win.sync_modal_toast_deferral();
    }

    pub(crate) fn close_bookmark_editor(&self, editor: &mut Option<BookmarkEditorState>) {
        *editor = None;
        let mut win = self.window.borrow_mut();
        win.bookmark_editor_open = false;
        win.sync_modal_toast_deferral();
    }

    pub(crate) fn handle_bookmark_editor(
        &self,
        editor: &mut Option<BookmarkEditorState>,
        action: BookmarkEditorAction,
        tx: &mut Tx,
    ) {
        let request = editor.as_mut().and_then(|e| e.apply_action(action, tx));
        match request {
            None => {}
            Some(BookmarkEditorRequest::Close) => self.close_bookmark_editor(editor),
            Some(BookmarkEditorRequest::Generate { id, prompt }) => {
                let updates = self.updates();
                boxxy_sys_utils::runtime().spawn(async move {
                    let result = generate_script(prompt).await.inspect_err(|err| {
                        log::warn!("Could not generate a script: {err}");
                    });
                    updates.send(LiveEvent::ScriptGenerated { id, result });
                });
            }
            Some(BookmarkEditorRequest::Save(draft)) => {
                let updates = self.updates();
                boxxy_sys_utils::runtime().spawn_blocking(move || {
                    let (name, script) = (draft.name.clone(), draft.script.clone());
                    let result = match draft.id {
                        Some(id) => BookmarksManager::update(id, name, script),
                        None => BookmarksManager::add(name, script),
                    };
                    let result = result.map_err(|err| {
                        log::warn!("Could not save a bookmark: {err}");
                        err.to_string()
                    });
                    updates.send(LiveEvent::BookmarkSaved { draft, result });
                });
            }
        }
    }

    pub(crate) fn bookmark_saved(
        &self,
        editor: &mut Option<BookmarkEditorState>,
        draft: BookmarkDraft,
        result: Result<Bookmark, String>,
    ) {
        if editor.as_mut().is_some_and(|e| e.saved(draft, result)) {
            self.close_bookmark_editor(editor);
        }
    }

    /// Whether the window has to stay open for unsaved changes. The editor then asks about them.
    pub(crate) fn keeps_window_for_bookmark(
        &self,
        editor: &mut Option<BookmarkEditorState>,
        tx: &mut Tx,
    ) -> bool {
        let unsaved = editor.as_ref().is_some_and(BookmarkEditorState::is_dirty);
        if unsaved {
            self.handle_bookmark_editor(editor, BookmarkEditorAction::Close, tx);
        }
        unsaved
    }

    /// Changes the saved bookmarks off the UI thread, and says so when that fails.
    fn change_bookmarks(
        &self,
        failure: &'static str,
        change: impl FnOnce() -> io::Result<()> + Send + 'static,
    ) {
        let updates = self.updates();
        boxxy_sys_utils::runtime().spawn_blocking(move || {
            if let Err(err) = change() {
                log::warn!("{failure}: {err}");
                updates.send(LiveEvent::Notice {
                    title: failure.into(),
                    body: Some(err.to_string()),
                });
            }
        });
    }

    /// The bookmark's filename and script. Without a script, a notice says so.
    fn bookmark_script(&self, id: Uuid) -> Option<(String, String)> {
        let found = {
            let win = self.window.borrow();
            win.bookmarks_sidebar
                .entry(id)
                .and_then(|e| Some((e.bookmark.filename.clone(), e.script.clone()?)))
        };
        if found.is_none() {
            self.notify("This bookmark's script is gone".into(), None);
        }
        found
    }

    fn copy_bookmark(&self, id: Uuid, tx: &mut Tx) {
        if let Some((_, script)) = self.bookmark_script(id) {
            tx.copy(script);
            self.notify("Script copied to the clipboard".into(), None);
        }
    }

    /// Asks in the active pane whether to run a bookmark.
    pub(crate) fn run_bookmark(&self, id: Uuid) {
        if let Some(pane_id) = self.active_pane_id() {
            self.offer_bookmark(&pane_id, id);
        }
    }

    /// Asks for the bookmark that a new tab was opened for, now that its shell runs.
    pub(crate) fn offer_waiting_bookmark(&self, pane_id: &str) {
        let waiting = {
            let mut waiting = self.waiting_bookmarks.borrow_mut();
            let found = waiting.iter().position(|(pane, _)| pane == pane_id);
            found.map(|idx| waiting.remove(idx).1)
        };
        if let Some(id) = waiting {
            self.offer_bookmark(pane_id, id);
        }
    }

    pub(crate) fn offer_bookmark(&self, pane_id: &str, id: Uuid) {
        let Some((filename, script)) = self.bookmark_script(id) else {
            return;
        };
        let template = BookmarkTemplate::parse(&script);
        let offered = match self.window.borrow_mut().pane_mut(pane_id) {
            Some(pane) => pane.offer_bookmark(filename, template.raw_script, template.placeholders),
            None => return,
        };
        if !offered {
            self.notify(
                "Claw is waiting for your answer".into(),
                Some("Answer it first, then run the bookmark.".into()),
            );
        }
    }
}
