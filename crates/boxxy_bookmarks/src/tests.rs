use super::*;
use boxxy_themes::build_boxxy_kit;
use rune::{Env, Runtime, el};

fn sample_entries() -> Vec<BookmarkEntry> {
    let bm1 = Bookmark::new(
        "Deploy Staging".to_string(),
        String::new(),
        "deploy_staging.sh".to_string(),
    );
    let bm2 = Bookmark::new(
        "Audit Metrics".to_string(),
        String::new(),
        "audit_metrics.py".to_string(),
    );
    let bm3 = Bookmark::new(
        "Tail Logs".to_string(),
        String::new(),
        "tail_logs.sh".to_string(),
    );
    vec![
        BookmarkEntry::from_bookmark(
            bm1,
            "#!/bin/bash\n./deploy.sh --env {{{env}}} --tag {{{tag}}}"
                .to_string()
                .into(),
        ),
        BookmarkEntry::from_bookmark(
            bm2,
            "#!/usr/bin/env python3\nimport sys\nprint('ok')"
                .to_string()
                .into(),
        ),
        BookmarkEntry::from_bookmark(
            bm3,
            "#!/bin/bash\njournalctl -u {{{service}}} -f"
                .to_string()
                .into(),
        ),
    ]
}

#[test]
fn detects_python_and_parses_unique_placeholders() {
    assert_eq!(
        ScriptLanguage::detect("deploy.py", "print('hi')"),
        ScriptLanguage::Python
    );
    assert_eq!(
        ScriptLanguage::detect("test,py", "print('hi')"),
        ScriptLanguage::Python
    );
    assert_eq!(
        ScriptLanguage::detect("runner", "#!/usr/bin/env python3\nimport sys"),
        ScriptLanguage::Python
    );
    assert_eq!(
        ScriptLanguage::detect("backup.sh", "#!/bin/bash\necho ok"),
        ScriptLanguage::Bash
    );

    let tpl = BookmarkTemplate::parse(
        "#!/bin/bash\nssh {{{ user }}}@{{{host}}} -p {{{port}}} # {{{user}}}",
    );
    assert_eq!(tpl.placeholders, vec!["user", "host", "port"]);
    assert_eq!(tpl.get_default_input(), "user, host, port");
    assert_eq!(
        tpl.render("root, example.com, 2222"),
        "#!/bin/bash\nssh root@example.com -p 2222 # root"
    );

    let existing = vec![Bookmark::new(
        "deploy".to_string(),
        String::new(),
        "deploy.sh".to_string(),
    )];
    assert_eq!(
        BookmarksManager::generate_unique_filename_in(
            &existing,
            "deploy",
            "#!/bin/bash\necho hi",
            None
        ),
        "deploy_2.sh"
    );
    assert_eq!(
        BookmarksManager::generate_unique_filename_in(&existing, "test,py", "print(1)", None),
        "test.py"
    );
}

/// The editor alone, saving to nowhere.
struct Editing {
    editor: Option<BookmarkEditorState>,
    requests: Vec<BookmarkEditorRequest>,
}

fn editing(editor: BookmarkEditorState) -> Runtime<Editing> {
    let env = Env {
        system_dark: true,
        scale: 1.0,
    };
    let state = Editing {
        editor: Some(editor),
        requests: Vec::new(),
    };
    let mut rt = Runtime::new(
        state,
        |s: &Editing, cx| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, cx.system_dark());
            let Some(editor) = &s.editor else { return el() };
            bookmark_editor_view(
                editor,
                [860.0, 680.0],
                &kit,
                |s: &mut Editing| s.editor.as_mut(),
                |s: &mut Editing, action, tx: &mut rune::Tx| {
                    let request = s.editor.as_mut().and_then(|e| e.apply_action(action, tx));
                    s.requests.extend(request);
                },
            )
        },
        (860.0, 680.0),
        env,
    );
    rt.frame(0.0);
    rt
}

fn press(rt: &mut Runtime<Editing>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("{key} is shown"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(0.016);
}

fn deploy(script: &str) -> BookmarkEditorState {
    let bookmark = Bookmark::new("Deploy".into(), String::new(), "Deploy.py".into());
    BookmarkEditorState::edit(&BookmarkEntry::from_bookmark(bookmark, Some(script.into())))
}

#[test]
fn a_variable_goes_in_at_the_cursor_with_its_name_selected() {
    let mut editor = deploy("echo  now");
    editor.script.set_caret(5);
    let mut rt = editing(editor);
    press(&mut rt, "bm-editor-insert");
    let edit = |rt: &Runtime<Editing>| rt.state.editor.clone().expect("open");
    assert_eq!(edit(&rt).script.text, "echo {{{variable}}} now");
    assert_eq!(edit(&rt).script.selected(), "variable");
    assert_eq!(edit(&rt).placeholders(), ["variable"]);
    assert!(rt.find("bm-variable-variable").is_some());

    // The keyboard is in the script, so typing renames it.
    rt.key(rune::KeyEvent {
        key: rune::Key::Text("env".into()),
        mods: rune::Mods::NONE,
    });
    rt.frame(0.016);
    assert_eq!(edit(&rt).script.text, "echo {{{env}}} now");
    assert_eq!(edit(&rt).placeholders(), ["env"]);
}

#[test]
fn the_editor_asks_before_it_drops_changes() {
    let mut rt = editing(deploy("a"));
    press(&mut rt, "bm-editor-cancel");
    assert_eq!(rt.state.requests, [BookmarkEditorRequest::Close]);

    let mut rt = editing(deploy("a"));
    press(&mut rt, "bm-editor-insert");
    press(&mut rt, "bm-editor-cancel");
    assert!(rt.state.requests.is_empty());
    press(&mut rt, "bm-discard-keep");
    assert!(!rt.state.editor.as_ref().expect("open").is_asking_discard());
    press(&mut rt, "bm-editor-cancel");
    press(&mut rt, "bm-discard-confirm");
    assert_eq!(rt.state.requests, [BookmarkEditorRequest::Close]);
}

#[test]
fn a_save_keeps_what_was_typed_meanwhile() {
    let mut rt = editing(deploy("a"));
    press(&mut rt, "bm-editor-save");
    let Some(BookmarkEditorRequest::Save(draft)) = rt.state.requests.pop() else {
        panic!("no save")
    };
    let editor = rt.state.editor.as_mut().expect("open");
    assert!(!editor.can_save(), "one save at a time");
    assert!(!editor.saved(draft.clone(), Err("full".into())));
    assert!(editor.can_save());

    let saved = Bookmark::new("Deploy".into(), String::new(), "Deploy.py".into());
    editor.script.insert("b");
    assert!(!editor.saved(draft.clone(), Ok(saved.clone())));
    assert!(editor.is_dirty());
    editor.script = rune::TextEdit::new("a");
    assert!(!editor.is_dirty());
    assert!(editor.saved(draft, Ok(saved)));
}

#[test]
fn the_editor_knows_the_language_and_zooms_by_points() {
    // The file says Python, though neither the name nor the script does.
    let mut editor = deploy("print(1)").with_font(rune::Family::SystemMono, 12.0);
    assert_eq!(editor.language(), ScriptLanguage::Python);
    assert_eq!(
        BookmarkEditorState::new_blank().language(),
        ScriptLanguage::Bash
    );

    editor.zoom(Some(1));
    assert_eq!(editor.font_pt(), 13.0);
    editor.zoom(Some(-100));
    assert_eq!(editor.font_pt(), 4.0);
    editor.zoom(None);
    assert_eq!(editor.font_pt(), 12.0);
}

#[test]
fn a_drop_moves_a_bookmark_and_a_drag_outside_changes_nothing() {
    let mut state = BookmarksSidebarState::new(sample_entries());
    let ids: Vec<_> = state.entries().iter().map(|e| e.bookmark.id).collect();
    let mut drop_at = |id, to| {
        let drag = sidebar::BookmarkDrag { id, to };
        let _ = state.apply_action(&BookmarksSidebarAction::Drag(drag));
        state.apply_action(&BookmarksSidebarAction::Drop)
    };
    assert_eq!(drop_at(ids[0], Some(2)), Some(vec![ids[1], ids[2], ids[0]]));
    assert_eq!(drop_at(ids[2], Some(0)), Some(vec![ids[2], ids[0], ids[1]]));
    assert_eq!(drop_at(ids[1], Some(1)), None);
    assert_eq!(drop_at(ids[0], None), None);

    // What was open for a bookmark closes when it goes away.
    let _ = state.apply_action(&BookmarksSidebarAction::OpenMenu(ids[0]));
    state.set_entries(sample_entries());
    assert_eq!(state.menu, None);
}

#[test]
fn runtime_bookmark_prompt_form_renders_script_for_execute_script() {
    let mut prompt = BookmarkPromptState::new(
        "Deploy Staging".to_string(),
        "deploy_staging.sh".to_string(),
        "#!/bin/bash\n./deploy.sh --env {{{env}}} --tag {{{tag}}}",
    );
    prompt.apply_action(BookmarkPromptAction::FieldChanged {
        name: "env".to_string(),
        value: "staging".to_string(),
    });
    prompt.apply_action(BookmarkPromptAction::FieldChanged {
        name: "tag".to_string(),
        value: "v1.4.2".to_string(),
    });
    let rendered = prompt
        .apply_action(BookmarkPromptAction::Submit)
        .expect("rendered script");
    assert_eq!(rendered.filename, "deploy_staging.sh");
    assert_eq!(
        rendered.script,
        "#!/bin/bash\n./deploy.sh --env staging --tag v1.4.2"
    );
}
