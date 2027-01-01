//! The live window with the Claw sidebar open, for the `sidebar-*` scenes and tests.

use boxxy_bookmarks::sidebar::BookmarkDrag;
use boxxy_bookmarks::{
    Bookmark, BookmarkDraft, BookmarkEditorState, BookmarkEntry, BookmarksSidebarAction,
};
use boxxy_claw_protocol::characters::{CharacterClaim, HolderKind, update_caches};
use boxxy_claw_protocol::{ClawEngineEvent, SessionUsage};
use boxxy_claw_ui::{
    PastSessionAction, SessionMenu, SidebarAction, demo_commands, demo_sidebar_state,
};
use boxxy_db::models::Session;
use boxxy_store::{StoreAction, StoreOpenRequest, StoreTab};
use boxxy_terminal::{PickerSources, reduce};
use boxxy_window::SidebarTab;
use chrono::{TimeDelta, Utc};

use crate::claw_scene::{demo_characters, show_picker};
use crate::{AppScene, BootstrapState};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum SidebarScene {
    Empty,
    Past,
    Menu,
    /// The menu with its name field and its characters open.
    MenuOpen,
    Active,
    /// The conversations during one of them.
    History,
    /// The card about one of them.
    Card,
    Commands,
    Incognito,
}

fn here() -> String {
    let dir = std::env::current_dir().unwrap_or_default();
    dir.to_string_lossy().into_owned()
}

pub(crate) fn demo_sessions() -> Vec<Session> {
    let here = &here();
    let session = |id: &str, title: &str, character: &str, messages, hours, dir: &str| Session {
        id: id.into(),
        name: character.into(),
        agent_name: Some(character.into()),
        character_id: character.into(),
        character_display_name: String::new(),
        title: Some(title.into()),
        pinned: id == "s1",
        last_cwd: Some(dir.into()),
        last_prompt: Some("Can you take a look at this?".into()),
        updated_at: Some(
            (Utc::now() - TimeDelta::hours(hours))
                .format("%Y-%m-%d %H:%M:%S")
                .to_string(),
        ),
        message_count: messages,
        context_tokens: messages * 1_550,
        total_cost_usd: messages as f64 * 0.012,
        ..Session::default()
    };
    vec![
        session("s1", "Port the sidebar to Rune", "levi-kujo", 48, 3, here),
        session(
            "s2",
            "Explain the borrow checker error in the parser",
            "kuro",
            12,
            5,
            here,
        ),
        session("s3", "Nightly build", "niko-una", 1, 26, here),
        session("s4", "", "a-deleted-character", 7, 200, "/srv/website"),
        session("s5", "Shell aliases", "kuro-chibi", 5, 400, here),
    ]
}

pub(crate) fn show_sidebar(s: &mut BootstrapState, scene: SidebarScene) {
    show_picker(s);
    let (catalog, mut claims) = demo_characters();
    claims.push(CharacterClaim {
        holder_id: "s3-holder".into(),
        holder_kind: HolderKind::Pane,
        character_id: "niko-una".into(),
        session_id: "s3".into(),
        petname: String::new(),
        owner_bus_name: String::new(),
    });
    update_caches(catalog, claims, 2);
    let sources = PickerSources::current(0);
    let pane_id = {
        let mut win = s.live.window.borrow_mut();
        win.sidebar_open = true;
        win.sidebar_tab = SidebarTab::Claw;
        let Some(pane) = win
            .active_tab_mut()
            .and_then(|t| t.terminal.active_pane_mut())
        else {
            return;
        };
        if matches!(
            scene,
            SidebarScene::Active
                | SidebarScene::History
                | SidebarScene::Card
                | SidebarScene::Commands
                | SidebarScene::Incognito
        ) {
            let _ = reduce(
                pane,
                ClawEngineEvent::Identity {
                    agent_name: "Niko".into(),
                    character_id: "niko-una".into(),
                    pinned: false,
                    web_search_enabled: true,
                    vibe_enabled: true,
                    total_tokens: 0,
                    context_tokens: 0,
                    context_window: None,
                    total_cost_usd: 0.0,
                },
            );
            pane.is_claw_active = true;
            pane.aux_mut().claw_overlay.incognito = scene == SidebarScene::Incognito;
            let demo = demo_sidebar_state(Utc::now());
            pane.claw_mut().tasks = demo.tasks;
            pane.claw_mut().project_rules = demo.project_rules;
            if scene == SidebarScene::Commands {
                pane.set_claw_commands(demo_commands(Utc::now()));
            }
            pane.claw_mut().usage = SessionUsage {
                total_tokens: 68_420,
                ..demo.usage
            };
        } else {
            pane.close_claw_drawer();
        }
        win.claw_sidebar.memories = 62;
        win.active_tab().map(|t| t.terminal.active_pane_id.clone())
    };
    if scene != SidebarScene::Empty {
        s.live.resume_sessions.borrow_mut().preload(demo_sessions());
    }
    let preload = || {
        if let Some(pane_id) = pane_id.clone() {
            s.live.sidebar.borrow_mut().preload(pane_id, &sources);
        }
    };
    preload();
    s.live.fill_claw_sidebar();
    if matches!(scene, SidebarScene::History | SidebarScene::Card) {
        s.live.window.borrow_mut().claw_sidebar.history_open = true;
        preload();
        s.live.fill_claw_sidebar();
    }
    if scene == SidebarScene::Card {
        s.live.window.borrow_mut().claw_sidebar.hovered = Some("s3".to_string());
    }
    if matches!(scene, SidebarScene::Menu | SidebarScene::MenuOpen) {
        let id = "s1".to_string();
        let mut actions = vec![PastSessionAction::OpenMenu(id)];
        if scene == SidebarScene::MenuOpen {
            s.live_claw.rename = rune::TextEdit::new("Port the sidebar to Rune");
            actions.push(PastSessionAction::ToggleRename);
            actions.push(PastSessionAction::ToggleCharacters);
        }
        let mut win = s.live.window.borrow_mut();
        for action in actions {
            win.claw_sidebar
                .apply_action(SidebarAction::PastSession(action), Utc::now());
        }
    }
    s.scene = AppScene::Live;
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum BookmarksScene {
    List,
    Empty,
    NoResults,
    Menu,
    Rename,
    Drag,
    Delete,
}

fn demo_bookmarks() -> Vec<BookmarkEntry> {
    let entry = |name: &str, file: &str, script: Option<&str>| {
        BookmarkEntry::from_bookmark(
            Bookmark::new(name.into(), String::new(), file.into()),
            script.map(Into::into),
        )
    };
    vec![
        entry(
            "Deploy Staging",
            "deploy_staging.sh",
            Some("./deploy.sh --env {{{env}}} --tag {{{tag}}}"),
        ),
        entry("Audit Metrics", "audit_metrics.py", Some("print('ok')")),
        entry(
            "Rebuild the search index and warm every regional cache",
            "rebuild.sh",
            Some("./rebuild --region {{{region}}}"),
        ),
        entry("Tail Logs", "tail_logs.sh", Some("journalctl -f")),
        entry("Lost Script", "lost_script.sh", None),
    ]
}

/// The live window with the sidebar's Bookmarks page open.
pub(crate) fn show_bookmarks(s: &mut BootstrapState, scene: BookmarksScene) {
    s.scene = AppScene::Live;
    // Starting the session would replace the demo bookmarks with the saved ones.
    *s.live.initial_pty_requested.borrow_mut() = true;
    let mut win = s.live.window.borrow_mut();
    win.sidebar_open = true;
    win.sidebar_tab = SidebarTab::Bookmarks;
    if scene == BookmarksScene::Empty {
        return;
    }
    let entries = demo_bookmarks();
    let (first, last) = (entries[0].bookmark.id, entries[3].bookmark.id);
    let page = &mut win.bookmarks_sidebar;
    page.set_entries(entries);
    let actions = match scene {
        BookmarksScene::List | BookmarksScene::Empty => vec![],
        BookmarksScene::NoResults => {
            s.live_claw.bookmark_search = rune::TextEdit::new("zzz");
            vec![BookmarksSidebarAction::Search("zzz".into())]
        }
        BookmarksScene::Menu => vec![BookmarksSidebarAction::OpenMenu(first)],
        BookmarksScene::Rename => {
            s.live_claw.rename = rune::TextEdit::new("Deploy Staging");
            vec![
                BookmarksSidebarAction::OpenMenu(first),
                BookmarksSidebarAction::ToggleRename,
            ]
        }
        BookmarksScene::Drag => vec![BookmarksSidebarAction::Drag(BookmarkDrag {
            id: last,
            to: Some(1),
        })],
        BookmarksScene::Delete => vec![BookmarksSidebarAction::AskDelete(first)],
    };
    for action in actions {
        let _ = page.apply_action(&action);
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum EditorScene {
    Edit,
    New,
    Discard,
    Failed,
    Generate,
}

/// The live window with the bookmark editor open.
pub(crate) fn show_bookmark_editor(s: &mut BootstrapState, scene: EditorScene) {
    show_bookmarks(s, BookmarksScene::List);
    let script = "#!/bin/bash\n# Deploy to the target environment\nset -e\n\nfor host in web-1 web-2; do\n    ssh {{{user}}}@$host \"./deploy.sh --env {{{env}}} --tag {{{tag}}}\"\ndone\n\necho \"Finished at $(date)\"\n";
    let mut editor = if scene == EditorScene::New {
        BookmarkEditorState::new_blank()
    } else {
        BookmarkEditorState::edit(&BookmarkEntry::from_bookmark(
            Bookmark::new(
                "Deploy Staging".into(),
                String::new(),
                "deploy_staging.sh".into(),
            ),
            Some(script.into()),
        ))
    };
    editor = editor.with_palette(boxxy_themes::load_palette(
        &boxxy_settings::Settings::load().theme,
    ));
    match scene {
        EditorScene::Edit | EditorScene::New => {}
        EditorScene::Discard => editor.ask_discard(),
        EditorScene::Generate => editor.toggle_generator(&mut rune::Tx::default()),
        EditorScene::Failed => {
            let draft = BookmarkDraft {
                id: None,
                name: String::new(),
                script: String::new(),
            };
            editor.saved(draft, Err("No space left on device (os error 28)".into()));
        }
    }
    s.live_bookmark_editor = Some(editor);
    s.live.window.borrow_mut().bookmark_editor_open = true;
}

/// The live window with the Store open on `tab`, and with its question when `asking`.
pub(crate) fn show_store(s: &mut BootstrapState, tab: StoreTab, asking: bool) {
    s.scene = AppScene::Live;
    *s.live.initial_pty_requested.borrow_mut() = true;
    let mut win = s.live.window.borrow_mut();
    win.store_dialog.open(StoreOpenRequest::Default, None, None);
    let Some(store) = win.store_dialog.state_mut() else {
        return;
    };
    *store = boxxy_store::demo_store_state(tab);
    if !asking {
        return;
    }
    let question = match tab {
        StoreTab::Characters => store
            .characters
            .selected_slug
            .clone()
            .map(StoreAction::RemoveCharacter),
        StoreTab::Themes => store
            .themes
            .selected_slug
            .clone()
            .map(StoreAction::RemoveTheme),
        StoreTab::Skills => store
            .skills
            .selected_slug
            .clone()
            .map(StoreAction::RemoveSkill),
        StoreTab::Updates => store
            .updates
            .rows
            .iter()
            .find(|row| row.update.has_local_modifications)
            .map(|row| StoreAction::ApplyUpdate(row.update.key.clone())),
    };
    if let Some(question) = question {
        store.apply(question);
    }
}

/// The first screen of the drawer with past conversations.
pub(crate) fn show_recent(s: &mut BootstrapState) {
    s.live.resume_sessions.borrow_mut().preload(demo_sessions());
    show_picker(s);
}

/// The same with the menu of one of them open.
pub(crate) fn show_recent_menu(s: &mut BootstrapState) {
    show_recent(s);
    s.live.sync_recent_conversations();
    let mut win = s.live.window.borrow_mut();
    let pane = win
        .active_tab_mut()
        .and_then(|t| t.terminal.active_pane_mut());
    if let Some(pane) = pane {
        let menu = &mut pane.aux_mut().claw_overlay.picker.menu;
        SessionMenu::update(menu, &PastSessionAction::OpenMenu("s1".to_string()));
    }
}

/// A resumed conversation that was in another folder.
pub(crate) fn show_folder_offer(s: &mut BootstrapState) {
    show_sidebar(s, SidebarScene::Active);
    let mut win = s.live.window.borrow_mut();
    win.sidebar_open = false;
    let pane = win
        .active_tab_mut()
        .and_then(|t| t.terminal.active_pane_mut());
    if let Some(pane) = pane {
        pane.aux_mut().claw_overlay.folder_offer = Some("/srv/website".into());
    }
}
