use std::sync::Arc;

use chrono::{TimeDelta, Utc};

use super::*;

fn session(id: &str, title: &str, dir: &str, hours: i64) -> Session {
    Session {
        id: id.into(),
        title: Some(title.into()),
        last_cwd: Some(dir.into()),
        updated_at: Some(
            (Utc::now() - TimeDelta::hours(hours))
                .format("%Y-%m-%d %H:%M:%S")
                .to_string(),
        ),
        ..Session::default()
    }
}

fn from(filter: HistoryFilter) -> RowSources {
    RowSources {
        revision: 1,
        sources: PickerSources {
            catalog: Arc::default(),
            claims: Arc::default(),
            settings: Arc::default(),
            images: 0,
        },
        filter,
        found: 0,
        open: Vec::new(),
        current: None,
        pane_id: String::new(),
    }
}

fn ids(rows: &[PastSessionItem]) -> Vec<&str> {
    rows.iter().map(|r| r.session_id.as_str()).collect()
}

#[test]
fn a_search_looks_at_names_first_and_then_at_what_was_said() {
    let mut sessions = vec![
        session("said", "Build", "/work/app", 1),
        session("named", "Fix the Parser", "/work/app", 2),
        session("away", "Parser again", "/other", 3),
        session("old", "Parser, archived", "/work/app", 4),
        session("folder", "Tests", "/work/parser", 5),
        session("no", "Lunch", "/work/app", 5),
    ];
    sessions[3].archived = true;
    let hit = |id: &str| ConversationMatch {
        session_id: id.into(),
        title: None,
        character_display_name: String::new(),
        last_cwd: None,
        updated_at: None,
        excerpt: "the parser fails".into(),
    };
    let filter = HistoryFilter {
        query: " parser ".into(),
        ..HistoryFilter::default()
    };
    let hits = [hit("said"), hit("named")];
    let (rows, _) = history_rows(&sessions, &from(filter), &hits);
    assert_eq!(ids(&rows), ["named", "away", "old", "folder", "said"]);
    assert_eq!(rows[4].excerpt, "the parser fails");
}

#[test]
fn rows_are_grouped_and_long_lists_have_pages() {
    let mut sessions: Vec<Session> = (0..100)
        .map(|n| session(&format!("s{n}"), "Old", "/a", 24 * 30 + n))
        .collect();
    sessions.push(session("new", "New", "/a", 0));
    sessions.push(session("pin", "Pinned", "/a", 24 * 60));
    sessions[101].pinned = true;
    sessions.push(session("gone", "Archived", "/a", 1));
    sessions[102].archived = true;

    let (rows, state) = history_rows(&sessions, &from(HistoryFilter::default()), &[]);
    assert_eq!(rows.len(), PAGE);
    assert_eq!((state.more, state.archived), (102 - PAGE, 1));
    assert_eq!(ids(&rows[..3]), ["pin", "new", "s0"]);
    let groups: Vec<_> = rows[..3].iter().map(|r| r.group).collect();
    assert_eq!(
        groups,
        [
            SessionGroup::Pinned,
            SessionGroup::Today,
            SessionGroup::Older
        ]
    );

    let filter = HistoryFilter {
        pages: 9,
        ..HistoryFilter::default()
    };
    let (rows, state) = history_rows(&sessions, &from(filter), &[]);
    assert_eq!((rows.len(), state.more), (102, 0));

    let filter = HistoryFilter {
        archived: true,
        ..HistoryFilter::default()
    };
    let (rows, _) = history_rows(&sessions, &from(filter), &[]);
    assert_eq!(ids(&rows), ["gone"]);
}

#[test]
fn an_idle_character_can_leave_its_conversation_for_another() {
    let (catalog, _) = crate::claw_scene::demo_characters();
    let mut one = session("one", "One", "/a", 1);
    one.character_id = "kuro".into();
    let two = Session {
        id: "two".into(),
        ..one.clone()
    };
    let sessions = [one, two];
    let mut from = from(HistoryFilter::default());
    from.sources.catalog = catalog.into();
    from.sources.claims = Arc::new(vec![boxxy_claw_protocol::characters::CharacterClaim {
        holder_id: "pane".into(),
        holder_kind: boxxy_claw_protocol::characters::HolderKind::Pane,
        character_id: "kuro".into(),
        session_id: "one".into(),
        petname: String::new(),
        owner_bus_name: ":1.1".into(),
    }]);
    from.current = Some("one".into());
    from.pane_id = "pane".into();
    let in_use = |from: &RowSources| {
        let (rows, _) = history_rows(&sessions, from, &[]);
        let row = rows.iter().find(|r| r.session_id == "two");
        row.expect("row").in_use
    };
    from.open = vec![("one".into(), None)];
    assert_eq!(in_use(&from), SessionUse::Free);
    from.open = vec![("one".into(), Some(SessionStatus::Working))];
    assert_eq!(in_use(&from), SessionUse::Busy { background: false });
    from.open = vec![("one".into(), None)];
    from.pane_id = "another".into();
    assert_eq!(in_use(&from), SessionUse::Busy { background: false });
}

#[test]
fn the_card_leaves_out_what_is_unknown() {
    let now = chrono::Local::now().naive_local();
    let settings = Settings::default();
    let mut s = Session::default();
    assert_eq!(facts(&s, &settings, now), []);
    s = session("s", "", "/work/app", 0);
    s.message_count = 12;
    s.total_cost_usd = 0.5;
    s.context_tokens = 24_800;
    let facts = facts(&s, &settings, now);
    let shown: Vec<_> = facts.iter().map(|(n, v)| (*n, v.as_str())).collect();
    assert_eq!(
        shown[..4],
        [
            ("Messages", "12"),
            ("Cost", "$0.50"),
            ("Context", "24,800 tokens"),
            ("Location", "/work/app"),
        ]
    );
    assert_eq!(shown[4].0, "Last active");
}

#[test]
fn dates_are_as_short_as_they_can_be() {
    let at = |text| NaiveDateTime::parse_from_str(text, "%Y-%m-%d %H:%M").expect("date");
    let now = at("2026-03-10 09:00");
    for (when, label) in [
        ("2026-03-10 08:05", "Today, 08:05"),
        ("2026-03-09 23:59", "Yesterday, 23:59"),
        ("2026-01-02 10:00", "Jan 2, 10:00"),
        ("2025-12-31 10:00", "Dec 31, 2025, 10:00"),
    ] {
        assert_eq!(date_label(at(when), now), label);
    }
}

#[test]
fn the_last_conversations_of_every_folder_are_offered() {
    let mut sessions = vec![
        session("pinned", "Pinned", "/work/app", 50),
        session("new", "", "/work/app", 1),
        session("two", "Two", "/work/app", 2),
        session("three", "Three", "", 3),
        session("other", "Other", "/else", 0),
        session("gone", "Archived", "/else", 0),
    ];
    sessions[0].pinned = true;
    sessions[1].last_prompt = Some("Hello".into());
    sessions[5].archived = true;
    let from = from(HistoryFilter::default());
    let (recent, _) = recent_conversations(&sessions, &from.sources);
    let titles: Vec<_> = recent.iter().map(|r| r.title.as_str()).collect();
    assert_eq!(titles, ["Other", "Hello", "Two", "Three"]);
}
