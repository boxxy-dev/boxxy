use super::*;
use boxxy_themes::build_boxxy_kit;
use rune::{Env, Runtime, el};
use std::collections::HashSet;

fn ranked_titles(entries: &[IndexedEntry], query: &str) -> Vec<(String, CommandKind)> {
    let mut scores = Vec::new();
    let indices = ranked_visible_indices(entries, query, &mut scores);
    indices
        .into_iter()
        .map(|idx| (entries[idx].item.title.clone(), entries[idx].item.kind))
        .collect()
}

fn indexed_builtins() -> Vec<IndexedEntry> {
    builtin_commands()
        .into_iter()
        .map(IndexedEntry::new)
        .collect()
}

#[test]
fn preferences_categories_have_13_unique_pages_and_titles() {
    assert_eq!(PREFERENCES_CATEGORIES.len(), 13);
    let mut pages = HashSet::new();
    let mut subtitles = HashSet::new();
    let mut titles = HashSet::new();
    for cat in PREFERENCES_CATEGORIES {
        assert_ne!(cat.page_name, "");
        assert!(cat.subtitle_id.starts_with("pref."));
        assert_ne!(cat.title, "");
        assert!(pages.insert(cat.page_name));
        assert!(subtitles.insert(cat.subtitle_id));
        assert!(titles.insert(cat.title));
    }
}

#[test]
fn builtin_commands_have_unique_targets_and_registered_shortcuts() {
    let km = boxxy_keybindings::keymap();
    let known_triggers: HashSet<_> = boxxy_keybindings::ShortcutId::ALL
        .into_iter()
        .filter_map(|id| km.chords_for(id).first().copied())
        .collect();

    let cmds = builtin_commands();
    let mut seen_targets = HashSet::new();
    let mut pref_cat_count = 0usize;

    for cmd in &cmds {
        assert_ne!(cmd.title.trim(), "");
        assert!(
            cmd.action.starts_with("win.") || cmd.action.starts_with("app."),
            "unexpected action namespace: {}",
            cmd.action
        );
        // Zero legacy GTK inspector references
        assert!(!cmd.title.contains("GTK"));

        let param_repr = cmd.parameter.as_deref().unwrap_or("");
        let key = format!("{}::{param_repr}", cmd.action);
        assert!(seen_targets.insert(key.clone()), "duplicate target: {key}");

        if cmd.kind == CommandKind::PreferencesCategory {
            pref_cat_count += 1;
            assert!(cmd.display_subtitle().starts_with("pref."));
            assert_eq!(cmd.action, OPEN_PREFERENCES_PAGE_ACTION);
            assert!(cmd.parameter.is_some());
        }

        if let Some(sc) = cmd.shortcut {
            assert!(
                known_triggers.contains(&sc),
                "unregistered shortcut '{sc}' on '{}'",
                cmd.title
            );
        }
    }

    assert_eq!(pref_cat_count, PREFERENCES_CATEGORIES.len());
    assert!(cmds.iter().all(|c| c.action != "app.inspector"));
}

#[test]
fn normalize_handles_punctuation_ampersands_and_apostrophes() {
    assert_eq!(normalize_for_search("What's New"), "whats new");
    assert_eq!(
        normalize_for_search("Claw UI & Sounds"),
        "claw ui and sounds"
    );
    assert_eq!(
        normalize_for_search("  win.open-preferences_page  "),
        "win open preferences page"
    );
}

/// Checks that each query lists `title` first.
fn assert_first(queries: &[&str], title: &str) {
    let entries = indexed_builtins();
    for query in queries {
        let results = ranked_titles(&entries, query);
        let first = results.first().map(|(title, _)| title.as_str());
        assert_eq!(first, Some(title), "'{query}' lists {results:?}");
    }
}

#[test]
fn queries_list_the_expected_command_first() {
    assert_first(
        &[
            "API",
            "pref.apis",
            "preferences api",
            "subscription",
            "subscriptions",
            "chatgpt",
            "codex",
            "oauth",
        ],
        "APIs & Subscriptions",
    );
    assert_first(&["copy output"], "Copy Last Command Output");
    assert_first(&["claw ui sounds"], "Claw UI & Sounds");
    assert_first(&["keyboard shortcuts"], "Shortcuts");
    assert_first(&["app themes"], "Themes");
    assert_first(&["pref."], "Terminal");
    assert_first(&["welcome", "first run", "first boot"], "Welcome Screen");
    assert_first(
        &["chromeless", "chrome-less", "hide header", "toggle header"],
        "Toggle Header Bar",
    );
    // An acronym.
    assert_first(&["tccb"], "Toggle Claw Code & Diff Blocks");
}

#[test]
fn preferences_query_lists_the_dialog_then_every_page() {
    let results = ranked_titles(&indexed_builtins(), "preferences");
    assert_eq!(results[0], ("Preferences".to_string(), CommandKind::Action));
    let pages = results
        .iter()
        .filter(|(_, kind)| *kind == CommandKind::PreferencesCategory);
    assert_eq!(pages.count(), PREFERENCES_CATEGORIES.len());
}

#[test]
fn typos_still_match_and_clear_matches_have_no_noise() {
    let entries = indexed_builtins();
    let lists = |query: &str, title: &str| {
        ranked_titles(&entries, query)
            .iter()
            .any(|(t, _)| t == title)
    };
    assert!(lists("prefrences", "Preferences"));
    assert!(!lists("API", "Swap Pane Right"));
}

#[test]
fn every_shortcut_is_listed_except_the_palette_and_tab_numbers() {
    let listed: HashSet<String> = builtin_commands().into_iter().map(|c| c.action).collect();
    let missing: Vec<&str> = boxxy_keybindings::ShortcutId::ALL
        .into_iter()
        .map(|id| boxxy_keybindings::spec_for(id).action_name)
        .filter(|action| !listed.contains(*action))
        .collect();
    assert_eq!(missing.len(), 11, "{missing:?}");
    assert!(missing.contains(&"win.command-palette"), "{missing:?}");
}

#[test]
fn dynamic_bookmarks_and_headless_runtime_activation_work() {
    let mut state = CommandPaletteState::new();
    state.set_dynamic_commands(vec![CommandItem::bookmark(
        "Deploy Staging",
        "deploy_staging.sh",
        "deploy_staging.sh",
    )]);
    state.open();

    // Filter to bookmark via namespace query (bookmark.* ranks first ahead of "Bookmarks")
    state.set_query("bookmark.");
    assert!(state.visible_count() >= 1);
    assert_eq!(
        state.selected_item().map(|i| i.title.as_str()),
        Some("Bookmark: Deploy Staging")
    );

    // Filter to APIs & Subscriptions
    state.set_query("api");
    let env = Env {
        system_dark: true,
        scale: 1.0,
    };
    let mut rt = Runtime::new(
        state,
        |s: &CommandPaletteState, cx| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, cx.system_dark());
            command_palette_view(
                s,
                kit,
                |st: &CommandPaletteState| st,
                |st: &mut CommandPaletteState| st,
                |st: &mut CommandPaletteState, act, tx: &mut rune::Tx| {
                    let _ = st.apply_action(act, tx);
                },
            )
            .unwrap_or_else(el)
        },
        (800.0, 600.0),
        env,
    );
    rt.frame(0.0);

    assert!(rt.find("cmd-palette-card").is_some());
    let apis = rt.state.visible_item(0).expect("result").row_key();
    assert!(rt.find(&apis).is_some());

    // "APIs & Subscriptions"
    assert_eq!(
        rt.state.activate_selected(),
        Some(CommandActivation {
            title: "APIs & Subscriptions".to_string(),
            action: OPEN_PREFERENCES_PAGE_ACTION.to_string(),
            parameter: Some("apis".to_string()),
            kind: CommandKind::PreferencesCategory,
        })
    );
    assert!(!rt.state.open);
}
