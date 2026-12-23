use std::path::Path;

use boxxy_claw_protocol::SlashCommand;
use rune::Key;

use super::file_index::{FileQuery, WorkspaceEntry, scan, split_line_range, store};
use super::*;
use crate::tests::{character, press};
use crate::{CommandContext, ResumeSessionSummary};

fn labels(ctx: &CompletionContext, text: &str) -> Vec<String> {
    let found = resolve_completions(text, text.len(), ctx);
    let items = found.map(|(_, items)| items).unwrap_or_default();
    items.into_iter().map(|i| i.label).collect()
}

fn entry(path: &str) -> WorkspaceEntry {
    WorkspaceEntry {
        rel_path: path.into(),
        is_dir: path.ends_with('/'),
        size_bytes: 16_589,
        mtime_secs: 0,
    }
}

fn typed(msg: &mut MsgBarState, text: &str) -> TextEdit {
    let mut edit = TextEdit::new("");
    edit.focused = true;
    edit.insert(text);
    msg.refresh_autocomplete(&edit);
    edit
}

#[test]
fn a_scan_skips_ignored_folders_and_secrets() {
    let dir = tempfile::tempdir().expect("tempdir");
    for path in [
        "src/main.rs",
        "target/debug/x",
        ".git/HEAD",
        ".ssh/id_rsa",
        ".env",
    ] {
        let path = dir.path().join(path);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, "x").expect("write");
    }
    let mut found: Vec<_> = scan(dir.path()).into_iter().map(|e| e.rel_path).collect();
    found.sort();
    assert_eq!(found, [".env", ".ssh/", "src/", "src/main.rs"]);
}

#[test]
fn file_queries_find_their_folder_and_keep_line_ranges() {
    assert_eq!(split_line_range("a.rs#L10-L20"), ("a.rs", Some("#L10-L20")));
    assert_eq!(split_line_range("a.rs:7"), ("a.rs", Some(":7")));
    assert_eq!(split_line_range("a.rs#note"), ("a.rs#note", None));

    let root = |query| {
        FileQuery::parse(Path::new("/w/app"), query)
            .expect("query")
            .root
    };
    assert_eq!(root("main"), Path::new("/w/app"));
    assert_eq!(root("../lib"), Path::new("/w"));
    assert_eq!(root("/etc/ho"), Path::new("/etc/"));
    assert_eq!(FileQuery::parse(Path::new(""), "main"), None);

    let entries = [
        entry("src/domain.rs"),
        entry("src/main.rs"),
        entry("src/"),
        entry("src/logo.png"),
    ];
    let complete = |query| {
        let query = FileQuery::parse(Path::new("/w/app"), query).expect("query");
        query.complete(&entries)
    };
    let items = complete("main#L10-L20");
    assert_eq!(items[0].insert_text, "@src/main.rs#L10-L20");
    assert_eq!(items[0].detail.as_deref(), Some("L10-L20"));
    let items = complete("logo");
    assert_eq!(items[0].detail.as_deref(), Some("Image · 16.2 KB"));
    let items = complete("src/");
    assert_eq!(items.len(), 3, "what is in the folder");
}

#[test]
fn files_picked_before_come_first() {
    use super::frecency::Frecency;
    let mut picks = Frecency::default();
    picks.add(Path::new("/picked/b.rs"), u64::MAX);
    assert!(picks.below(Path::new("/picked")).contains_key("b.rs"));
    assert!(picks.below(Path::new("/other")).is_empty());

    let entries = [entry("a.rs"), entry("b.rs")];
    let query = FileQuery::parse(Path::new("/frecency-test"), "").expect("query");
    assert_eq!(query.complete(&entries)[0].label, "a.rs");
    super::frecency::record(Path::new("/frecency-test"), "b.rs");
    assert_eq!(query.complete(&entries)[0].label, "b.rs");
}

#[test]
fn results_for_another_folder_or_text_do_not_show() {
    let mut msg = MsgBarState::new();
    msg.completion_ctx.cwd = "/stale/new".into();
    let edit = typed(&mut msg, "see @mai");
    assert!(!msg.autocomplete.open, "nothing is loaded yet");

    // The folder that was current when the scan began.
    store("/stale/old".into(), vec![entry("main.rs")]);
    msg.completions_loaded(&edit);
    assert!(!msg.autocomplete.open);

    store("/stale/new".into(), vec![entry("main.rs")]);
    let moved_on = TextEdit::new("see it");
    msg.completions_loaded(&moved_on);
    assert!(!msg.autocomplete.open);
    msg.completions_loaded(&edit);
    assert!(msg.autocomplete.open);

    // Closed by the user, so a late result does not open it again.
    let mut edit = edit;
    assert_eq!(press(&mut msg, &mut edit, Key::Escape), KeyOutcome::Handled);
    msg.completions_loaded(&edit);
    assert!(!msg.autocomplete.open);
    msg.refresh_autocomplete(&edit);
    assert!(msg.autocomplete.open);
}

#[test]
fn accepting_a_folder_goes_on_and_a_file_becomes_a_pill() {
    let mut msg = MsgBarState::new();
    msg.completion_ctx.cwd = "/accept-test".into();
    store(
        "/accept-test".into(),
        vec![entry("docs/"), entry("docs/a.md")],
    );
    let mut edit = typed(&mut msg, "read @docs");
    assert_eq!(msg.autocomplete.items[0].label, "docs/");
    assert_eq!(press(&mut msg, &mut edit, Key::Tab), KeyOutcome::Handled);
    assert_eq!(edit.text, "read @docs/");
    assert_eq!(edit.pills().count(), 0);
    assert_eq!(msg.autocomplete.items[0].label, "docs/a.md");
    assert_eq!(press(&mut msg, &mut edit, Key::Enter), KeyOutcome::Handled);
    assert_eq!(edit.text, "read @docs/a.md ");
    assert_eq!(edit.pills().count(), 1);
    let sent = msg.take_submission(&mut edit, false).expect("message");
    assert_eq!(sent.payload.text.trim(), "read @docs/a.md");
}

#[test]
fn every_command_is_listed_and_paths_are_not_commands() {
    let ctx = CompletionContext::default();
    let listed = labels(&ctx, "/");
    let expected: Vec<_> = SlashCommand::ALL
        .iter()
        .map(|c| format!("/{}", c.name()))
        .collect();
    assert_eq!(listed, expected);
    for name in listed {
        assert!(SlashCommand::parse(&name).is_some(), "{name}");
    }
    assert_eq!(labels(&ctx, "/diffs"), ["/code"]);
    assert!(labels(&ctx, "/etc/hosts").is_empty());
    assert!(labels(&ctx, "run /st").is_empty(), "only at the start");
}

#[test]
fn commands_that_can_do_nothing_are_disabled() {
    let disabled = |ctx: CommandContext| -> Vec<&str> {
        let all = SlashCommand::ALL.into_iter();
        all.filter(|c| !ctx.allows(*c))
            .map(SlashCommand::name)
            .collect()
    };
    let fresh = CommandContext {
        web_search_available: true,
        ..CommandContext::default()
    };
    assert_eq!(
        disabled(fresh),
        ["stop", "undo", "sleep", "pin", "clear", "exit"]
    );
    let open = CommandContext {
        has_session: true,
        ..fresh
    };
    assert_eq!(disabled(open), ["incognito"]);
    let private = CommandContext {
        incognito: true,
        btw_busy: true,
        ..open
    };
    assert_eq!(
        disabled(private),
        [
            "btw",
            "incognito",
            "resume",
            "debate",
            "drama",
            "stop",
            "undo",
            "vibe",
            "sleep",
            "pin",
            "web"
        ]
    );
}

#[test]
fn arguments_offer_characters_and_conversations() {
    let mut msg = MsgBarState::new();
    msg.completion_ctx.characters = vec![character("niko-una", "Niko Una")];
    msg.completion_ctx.recent_sessions = [("s1", false), ("s2", true)]
        .map(|(id, unavailable)| ResumeSessionSummary {
            session_id: id.into(),
            title: format!("Debug {id}"),
            messages: 4,
            status: "2m".into(),
            agent_name: "Niko Una".into(),
            color_hex: None,
            avatar: None,
            pinned: false,
            unavailable,
        })
        .into();

    let mut edit = typed(&mut msg, "/debate nik");
    assert_eq!(press(&mut msg, &mut edit, Key::Enter), KeyOutcome::Handled);
    assert_eq!(edit.text, "/debate :niko-una ");
    assert!(labels(&msg.completion_ctx, "/debate :niko-una topic").is_empty());

    let mut edit = typed(&mut msg, "/res");
    assert_eq!(press(&mut msg, &mut edit, Key::Enter), KeyOutcome::Handled);
    assert_eq!(edit.text, "/resume ");
    assert_eq!(msg.autocomplete.items[0].label, "Debug s1 [4 msgs]");
    // The other one is busy, so Down stays.
    press(&mut msg, &mut edit, Key::Down);
    assert_eq!(press(&mut msg, &mut edit, Key::Enter), KeyOutcome::Submit);
    assert_eq!(edit.text, "/resume s1");

    let mut edit = TextEdit::new("/resume");
    assert!(msg.expand_resume(&mut edit));
    assert_eq!(edit.text, "/resume ");
    assert!(msg.autocomplete.open);
}
