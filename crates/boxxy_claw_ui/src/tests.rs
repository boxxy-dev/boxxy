use std::rc::Rc;

use super::*;
use crate::character_style::Speaker;
use crate::timeline::format_exchange_for_copy;
use crate::trace::group::{
    TraceGroup, exploration_label, format_duration_ms, group_trace_steps, thoughts_label,
    thoughts_markdown,
};
use boxxy_claw_protocol::{PersistentClawRow, TraceCategory, TurnTraceItem};
use boxxy_themes::build_boxxy_kit;
use chrono::Utc;
use rune::{Env, Runtime};

fn mii() -> Speaker {
    Speaker {
        name: "Mii".into(),
        ..Speaker::default()
    }
}

fn answer(content: &str, trace: Vec<TurnTraceItem>) -> PersistentClawRow {
    PersistentClawRow::Diagnosis {
        pane_id: "p1".into(),
        agent_name: Some("Niko Una".into()),
        character_id: None,
        content: content.into(),
        trace,
        usage: None,
    }
}

fn prompt(content: &str) -> PersistentClawRow {
    PersistentClawRow::User {
        pane_id: "p1".into(),
        content: content.into(),
        images: Vec::new(),
        text_attachments: Vec::new(),
    }
}

fn system(content: &str) -> PersistentClawRow {
    PersistentClawRow::SystemMessage {
        pane_id: "p1".into(),
        content: content.into(),
    }
}

fn thought(summary: Option<&str>, content: &str, duration_ms: Option<u64>) -> TurnTraceItem {
    TurnTraceItem::Thought {
        summary: summary.map(Into::into),
        content: content.into(),
        duration_ms,
    }
}

fn tool(category: TraceCategory, label: &str) -> TurnTraceItem {
    TurnTraceItem::Tool {
        tool_name: "tool".into(),
        category,
        label: label.into(),
        preview: Some("output".into()),
        failed: false,
        command_id: None,
    }
}

type Shared = Rc<ConversationTimelineState>;

fn show(timeline: ConversationTimelineState) -> Runtime<Shared> {
    let env = Env {
        system_dark: true,
        scale: 1.0,
    };
    let mut rt = Runtime::new(
        Rc::new(timeline),
        |s: &Shared, cx| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, cx.system_dark());
            let list = virtual_conversation_view(
                "t",
                s,
                720.0,
                1.0,
                &kit,
                |s: &mut Shared, action, tx| {
                    if let Some(TimelineEffect::Copy(text)) = Rc::make_mut(s).apply_action(action) {
                        tx.copy(text);
                    }
                },
            );
            rune::col().w_full().h_full().child(list)
        },
        (720.0, 520.0),
        env,
    );
    settle(&mut rt);
    rt
}

fn settle(rt: &mut Runtime<Shared>) {
    for _ in 0..90 {
        rt.frame(1.0 / 60.0);
    }
}

fn click(rt: &mut Runtime<Shared>, key: &str) {
    let (x, y) = rt.find(key).unwrap_or_else(|| panic!("no {key}"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    settle(rt);
}

/// The top of an element in the window.
fn top(rt: &Runtime<Shared>, key: &str) -> f32 {
    rt.elements()
        .iter()
        .find(|e| e.key.as_deref() == Some(key))
        .unwrap_or_else(|| panic!("no {key}"))
        .rect[1]
}

fn built_rows(rt: &Runtime<Shared>) -> usize {
    rt.elements()
        .iter()
        .filter(|e| {
            e.key.as_deref().is_some_and(|k| {
                k.strip_prefix("claw-row-")
                    .is_some_and(|n| n.parse::<u64>().is_ok())
            })
        })
        .count()
}

#[test]
fn long_conversations_build_only_what_shows() {
    for count in [500, 5_000] {
        let mut timeline = ConversationTimelineState::new(mii());
        for i in 0..count {
            timeline.push_row(answer(
                &format!("Turn #{i}: checked **workspace**."),
                vec![],
            ));
        }
        let last = timeline.full_rows[count - 1].id.key();
        let rt = show(timeline);
        let built = built_rows(&rt);
        assert!((5..60).contains(&built), "{built} of {count} rows built");
        assert!(rt.find(&last).is_some(), "opens at the end");
    }
}

#[test]
fn opening_a_trace_keeps_its_header_in_place() {
    let mut timeline = ConversationTimelineState::new(mii());
    for i in 0..30 {
        timeline.push_row(answer(
            &format!("Turn #{i}"),
            (0..8)
                .flat_map(|n| {
                    [
                        tool(TraceCategory::Command, &format!("$ {n}")),
                        thought(None, "Hm.", None),
                    ]
                })
                .collect(),
        ));
    }
    let ids: Vec<RowId> = timeline.full_rows.iter().map(|r| r.id).collect();
    let mut rt = show(timeline);
    // At the end, then in the middle, then at the start.
    for (row, scroll) in [(29, 0.0), (20, 700.0), (0, 9_000.0)] {
        rt.wheel(360.0, 260.0, scroll);
        settle(&mut rt);
        let header = format!("{}-trace", ids[row].key());
        if rt.find(&header).is_none() {
            let shown: Vec<_> = rt.elements().into_iter().filter_map(|e| e.key).collect();
            panic!("{header} not among {shown:?}");
        }
        for _ in 0..2 {
            let before = top(&rt, &header);
            click(&mut rt, &header);
            let after = top(&rt, &header);
            assert!(
                (before - after).abs() < 1.0,
                "row {row}: {before} -> {after}"
            );
        }
    }
}

#[test]
fn selection_spans_rows() {
    let mut timeline = ConversationTimelineState::new(mii());
    timeline.push_row(prompt("First prompt"));
    timeline.push_row(answer("Middle answer", vec![]));
    timeline.push_row(prompt("Last prompt"));
    let mut rt = show(timeline);
    let rect = |text: &str| {
        rt.elements()
            .iter()
            .find(|e| e.text.as_deref() == Some(text))
            .unwrap_or_else(|| panic!("no {text}"))
            .rect
    };
    let (from, to) = (rect("First prompt"), rect("Last prompt"));
    rt.pointer_down(from[0] + 1.0, from[1] + from[3] * 0.5);
    rt.pointer_move(to[0] + 40.0, to[1] + to[3] * 0.5);
    rt.frame(1.0 / 60.0);
    rt.pointer_move(to[0] + to[2] - 1.0, to[1] + to[3] * 0.5);
    rt.pointer_up(to[0] + to[2] - 1.0, to[1] + to[3] * 0.5);
    settle(&mut rt);
    let selected = rt.selected_text().expect("selection");
    for part in ["First prompt", "Middle answer", "Last"] {
        assert!(selected.contains(part), "{part} not in {selected:?}");
    }
}

#[test]
fn streaming_does_not_move_a_reader_who_scrolled_up() {
    let mut timeline = ConversationTimelineState::new(mii());
    for i in 0..40 {
        timeline.push_row(answer(&format!("Turn #{i}"), vec![]));
    }
    timeline.ensure_live_turn("Niko", "");
    let mut rt = show(timeline);
    assert!(rt.find("claw-jump-latest").is_none());

    rt.wheel(360.0, 260.0, 900.0);
    settle(&mut rt);
    let anchor = rt
        .elements()
        .into_iter()
        .filter(|e| (100.0..400.0).contains(&e.rect[1]))
        .find_map(|e| e.key.filter(|k| k.starts_with("claw-row-")))
        .expect("a row");
    let before = top(&rt, &anchor);
    for n in 1..30 {
        rt.update(|s, _| {
            let live = Rc::make_mut(s).ensure_live_turn("Niko", "");
            live.streamed_prose = "More text.\n\n".repeat(n);
        });
        rt.frame(1.0 / 60.0);
    }
    settle(&mut rt);
    assert!((top(&rt, &anchor) - before).abs() < 1.0);

    click(&mut rt, "claw-jump-latest");
    settle(&mut rt);
    assert!(rt.find("claw-jump-latest").is_none());
    let live = rt.state.live_turn.row.key();
    assert!(rt.find(&live).is_some());
}

#[test]
fn copying_pairs_the_prompt_with_its_answer() {
    let mut timeline = ConversationTimelineState::new(mii());
    for row in [
        prompt("Explain the parser module."),
        system("Claw: Model A"),
        answer("The parser converts source tokens into an AST.", vec![]),
        prompt("What about errors?"),
        answer("Errors are collected into a diagnostic list.", vec![]),
        system("🎙️ **Debate started** • Niko Una & Levi Kujo — async vs threads"),
        answer("Async tasks multiplex I/O cleanly.", vec![]),
        PersistentClawRow::Suggested {
            pane_id: "p1".into(),
            agent_name: Some("levi-kujo".into()),
            character_id: None,
            diagnosis: "Try it:".into(),
            command: "cargo bench".into(),
            trace: vec![],
            usage: None,
        },
    ] {
        timeline.push_row(row);
    }
    let copy = |i: usize| format_exchange_for_copy(&timeline, timeline.full_rows[i].id);
    let first = "Mii:\nExplain the parser module.\n\nNiko Una:\nThe parser converts source tokens into an AST.";
    let second =
        "Mii:\nWhat about errors?\n\nNiko Una:\nErrors are collected into a diagnostic list.";
    assert_eq!(copy(0), first);
    assert_eq!(copy(2), first);
    assert_eq!(copy(3), second);
    assert_eq!(copy(4), second);
    assert_eq!(
        copy(7),
        "Niko Una:\nAsync tasks multiplex I/O cleanly.\n\nLevi Kujo:\nTry it:\n\n```bash\ncargo bench\n```"
    );
}

#[test]
fn a_branch_leaves_out_the_prompts_after_its_answer() {
    let mut timeline = ConversationTimelineState::new(mii());
    for row in [
        prompt("One"),
        answer("First", vec![]),
        prompt("Two"),
        answer("Second", vec![]),
    ] {
        timeline.push_row(row);
    }
    let mut later = |row: usize| {
        let id = timeline.full_rows[row].id;
        match timeline.apply_action(TimelineAction::Branch(id)) {
            Some(TimelineEffect::Branch { later_prompts }) => later_prompts,
            other => panic!("{other:?}"),
        }
    };
    assert_eq!((later(1), later(3)), (1, 0));
}

#[test]
fn the_copy_button_shows_a_tick_for_a_while() {
    let mut timeline = ConversationTimelineState::new(mii());
    timeline.push_row(prompt("Hello"));
    let row = timeline.full_rows[0].id;
    let effect = timeline.apply_action(TimelineAction::Copy(row));
    assert_eq!(effect, Some(TimelineEffect::Copy("Mii:\nHello".into())));
    assert!(timeline.needs_tick(10.0));
    assert!(!timeline.tick(10.0, false));
    assert_eq!(timeline.next_due(), Some(11.5));
    assert!(timeline.tick(11.5, false));
    assert_eq!(timeline.next_due(), None);
}

#[test]
fn a_turn_keeps_its_row_and_what_was_opened_when_it_finishes() {
    let mut timeline = ConversationTimelineState::new(mii());
    timeline.ensure_live_turn("Niko", "");
    timeline.push_live_trace(tool(TraceCategory::Command, "$ ls"));
    let row = timeline.live_turn.row;
    timeline.apply_action(TimelineAction::Toggle(row, Disclosure::Trace));
    timeline.push_live_trace(tool(TraceCategory::Command, "$ pwd"));
    timeline.finish_turn(
        "p1",
        crate::live_turn::FinishedTurn {
            agent_name: "Niko".into(),
            diagnosis: "Done, and here is a longer answer.".into(),
            typewriter: true,
            ..Default::default()
        },
    );
    assert_eq!(timeline.full_rows[0].id, row);
    assert_eq!(timeline.full_rows[0].data.trace().len(), 2);
    assert!(timeline.is_open(row, Disclosure::Trace));

    // The typewriter runs until the text is complete, or not at all under Reduce Motion.
    let mut reduced = timeline.clone();
    assert!(reduced.tick(1.0, true));
    assert_eq!(reduced.next_due(), None);
    let mut now = 1.0;
    let mut ticks = 0;
    while let Some(due) = timeline.next_due() {
        now = f64::max(now, due);
        timeline.tick(now, false);
        ticks += 1;
        assert!(ticks < 100);
    }
    assert!(ticks > 10);
}

#[test]
fn steps_are_grouped_as_in_gtk() {
    let diff = boxxy_claw_protocol::FileDiff::compute("a.rs", Some("a\n"), "b\n");
    let items = [
        thought(None, "  ", None),
        thought(Some("Plan"), "Look first", Some(900)),
        thought(Some("Next"), "Then edit", Some(700)),
        TurnTraceItem::Skill { name: "s".into() },
        tool(TraceCategory::Read, "a.rs"),
        tool(TraceCategory::Search, "b"),
        tool(TraceCategory::Read, "c.rs"),
        tool(TraceCategory::Command, "$ ls"),
        tool(TraceCategory::Read, "d.rs"),
        TurnTraceItem::Edit {
            diff,
            auto_approved: true,
        },
    ];
    assert_eq!(
        group_trace_steps(&items),
        [
            TraceGroup::Thoughts { at: 1, len: 2 },
            TraceGroup::Exploration { at: 4, len: 3 },
            TraceGroup::Tool { at: 7 },
            TraceGroup::Tool { at: 8 },
            TraceGroup::Edit { at: 9 },
        ]
    );
    assert_eq!(
        thoughts_label(&items[1..]),
        "Thought: Next · 2 steps · 1.6s"
    );
    assert_eq!(
        thoughts_markdown(&items[1..]),
        "**Plan**\n\nLook first\n\n---\n\n**Next**\n\nThen edit"
    );
    assert_eq!(
        exploration_label(&items[4..7]),
        "Explored: 2 reads, 1 search"
    );
    assert_eq!(format_duration_ms(250), "250ms");
    assert_eq!(format_duration_ms(61_400), "1m 1s");
}

#[test]
fn thoughts_build_their_text_only_when_opened() {
    let mut timeline = ConversationTimelineState::new(mii());
    timeline.push_row(answer(
        "Done",
        vec![thought(None, "Secret plan", Some(120))],
    ));
    let row = timeline.full_rows[0].id.key();
    let mut rt = show(timeline);
    let shows = |rt: &Runtime<Shared>, text: &str| {
        rt.elements()
            .iter()
            .any(|e| e.text.as_deref().is_some_and(|t| t.contains(text)))
    };
    assert!(shows(&rt, "1 thought"));
    click(&mut rt, &format!("{row}-trace"));
    assert!(shows(&rt, "Thought · 120ms"));
    assert!(!shows(&rt, "Secret plan"));
    click(&mut rt, &format!("{row}-step-0"));
    assert!(shows(&rt, "Secret plan"));
}

#[test]
fn temporary_clear_preserves_full_history() {
    let mut timeline = ConversationTimelineState::new(mii());
    timeline.push_row(PersistentClawRow::SystemMessage {
        pane_id: "p1".into(),
        content: "Welcome".into(),
    });
    assert_eq!(timeline.settled().len(), 1);
    timeline.temporary_clear();
    assert_eq!(timeline.settled().len(), 0);
    assert_eq!(timeline.full_rows.len(), 1);
    timeline.restore_cleared();
    assert_eq!(timeline.settled().len(), 1);
}

#[test]
fn claw_sidebar_renders_three_rows_with_multi_round_interval_card() {
    let now = Utc::now();
    let sidebar = demo_sidebar_state(now);
    let interval_id = sidebar.tasks[0].id;

    let env = Env {
        system_dark: true,
        scale: 1.0,
    };
    let mut rt = Runtime::new(
        sidebar,
        |s: &ClawSidebarState, cx| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, cx.system_dark());
            let ts = Utc::now();
            claw_sidebar_view(
                s,
                None,
                ts,
                &kit,
                move |st: &mut ClawSidebarState, act, _| {
                    st.apply_action(act, ts);
                },
            )
        },
        (290.0, 760.0),
        env,
    );
    rt.frame(0.0);

    assert!(rt.find("claw-sidebar-hero").is_some());
    assert!(rt.find("tasks-section").is_some());
    assert!(rt.find(&format!("interval-card-{interval_id}")).is_some());
    assert!(rt.find("claw-sidebar-footer").is_some());
    assert!(rt.find("sb-context-panel").is_some());
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some("93% cached"))
    );

    // Pause multi-round interval card via UI click
    let (px, py) = rt
        .find(&format!("iv-pause-{interval_id}"))
        .expect("pause button");
    rt.pointer_down(px, py);
    rt.pointer_up(px, py);
    rt.frame(1.0 / 60.0);
    assert!(rt.state.tasks[0].is_paused());
}

#[test]
fn live_turn_settles_with_content_and_is_pruned_without() {
    let mut timeline = ConversationTimelineState::new(mii());
    let thought = |content| thought(None, content, None);

    let live = timeline.ensure_live_turn("Niko", "niko-una");
    live.active_status = Some("Preparing edit…".into());
    timeline.push_live_trace(thought("  "));
    timeline.settle_live_turn("p1");
    assert!(!timeline.live_turn.active);
    assert!(timeline.full_rows.is_empty());

    timeline.ensure_live_turn("Niko", "niko-una");
    timeline.push_live_trace(thought("Check the parser"));
    timeline.settle_live_turn("p1");
    assert_eq!(timeline.full_rows.len(), 1);
    assert_eq!(timeline.full_rows[0].data.trace().len(), 1);
    assert_eq!(timeline.live_turn, LiveTurnState::default());
}

#[test]
fn user_message_replaces_the_queued_prompt_it_came_from() {
    let mut timeline = ConversationTimelineState::new(mii());
    let item = |text: &str| boxxy_claw_protocol::QueuedPromptSummary {
        id: uuid::Uuid::new_v4(),
        display_text: text.into(),
        images: Vec::new(),
        text_attachments: Vec::new(),
    };
    timeline.set_queue(&[item("one"), item("two")], true);
    assert_eq!(timeline.queued_prompts[1].status, QueuedRowStatus::Paused);
    let queued = timeline.queued_prompts[0].row;
    timeline.push_user_row("p1", "one".into(), Vec::new(), Vec::new());
    assert_eq!(timeline.full_rows[0].id, queued);
    assert_eq!(timeline.queued_prompts.len(), 1);
    assert_eq!(timeline.queued_prompts[0].text, "two");
    assert_eq!(timeline.full_rows.len(), 1);
}

fn show_sidebar(state: ClawSidebarState, width: f32) -> Runtime<(ClawSidebarState, Vec<String>)> {
    let env = Env {
        system_dark: true,
        scale: 1.0,
    };
    let mut rt = Runtime::new(
        (state, Vec::new()),
        |s: &(ClawSidebarState, Vec<String>), cx| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, cx.system_dark());
            claw_sidebar_view(
                &s.0,
                None,
                Utc::now(),
                &kit,
                |st: &mut (ClawSidebarState, Vec<String>), act, _| {
                    if let SidebarAction::OpenProjectRule(path) = act {
                        st.1.push(path);
                    }
                },
            )
        },
        (width, 760.0),
        env,
    );
    rt.frame(0.0);
    rt
}

#[test]
fn project_rules_show_only_when_there_are_some_and_open_on_click() {
    let file = |path: String, truncated| boxxy_claw_protocol::ProjectRuleFile {
        path,
        size_bytes: 2_000,
        truncated,
    };
    let with = |files| {
        let mut state = demo_sidebar_state(Utc::now());
        state.project_rules = boxxy_claw_protocol::ProjectRules {
            root: "/work/app".into(),
            files,
        };
        state
    };

    let rt = show_sidebar(with(Vec::new()), 290.0);
    assert!(rt.find("sb-rules-panel").is_none());

    let one = with(vec![file("/work/app/AGENTS.md".into(), true)]);
    let mut rt = show_sidebar(one.clone(), 290.0);
    let shows = |text: &str| {
        rt.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some(text))
    };
    assert!(shows("AGENTS.md") && shows("2 KB, shortened"));
    let (x, y) = rt.find("sb-rule-0").expect("file");
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
    assert_eq!(rt.state.1, ["/work/app/AGENTS.md"]);

    let mut private = one;
    private.agent.as_mut().expect("agent").incognito = true;
    assert!(
        show_sidebar(private, 290.0)
            .find("sb-rules-panel")
            .is_none()
    );

    // Many files scroll instead of pushing the rest of the sidebar away.
    let many = (1..=20)
        .map(|n| {
            let folders = "a-rather-long-folder-name/".repeat(n);
            file(format!("/work/app/{folders}AGENTS.md"), n % 2 == 0)
        })
        .collect();
    let rt = show_sidebar(with(many), 200.0);
    let rect = |key: &str| {
        let elements = rt.elements();
        let found = elements.iter().find(|e| e.key.as_deref() == Some(key));
        found.unwrap_or_else(|| panic!("{key}")).rect
    };
    let (list, mcp) = (rect("sb-rules-scroll"), rect("sb-mcp-panel"));
    assert!(list[3] <= 96.5, "{list:?}");
    assert!(mcp[1] + mcp[3] <= 760.5, "{mcp:?}");
}

#[test]
fn background_commands_fit_and_leave_the_rest_of_the_sidebar_in_place() {
    let now = Utc::now();
    let demo = demo_commands(now);
    let with = |commands: Vec<boxxy_claw_protocol::CommandInfo>| {
        let mut state = demo_sidebar_state(now);
        state.commands = commands;
        state
    };
    let shows = |rt: &Runtime<(ClawSidebarState, Vec<String>)>, text: &str| {
        rt.elements()
            .iter()
            .any(|e| e.text.as_deref() == Some(text))
    };
    let rect = |rt: &Runtime<(ClawSidebarState, Vec<String>)>, key: &str| {
        let elements = rt.elements();
        let found = elements.iter().find(|e| e.key.as_deref() == Some(key));
        found.unwrap_or_else(|| panic!("{key}")).rect
    };

    let none = show_sidebar(with(Vec::new()), 290.0);
    assert!(none.find("sb-commands-panel").is_none());
    let footer = rect(&none, "claw-sidebar-footer");

    let one = show_sidebar(with(vec![demo[1].clone()]), 290.0);
    assert!(shows(&one, "Running Commands") && shows(&one, "npm run dev"));
    assert!(shows(&one, "1h 10m") && shows(&one, "GET /index.html 200 in 14ms"));

    let ended = show_sidebar(with(vec![demo[0].clone()]), 290.0);
    assert!(shows(&ended, "Finished Commands"));
    assert!(shows(&ended, "Failed after 1m 35s (exit code 101)"));

    let eight = (0..8)
        .map(|n| boxxy_claw_protocol::CommandInfo {
            id: format!("many-{n}"),
            command: "a-very-long-command --with=options ".repeat(20),
            last_line: "x".repeat(200),
            ..demo[2].clone()
        })
        .collect();
    let rt = show_sidebar(with(eight), 200.0);
    let card = rect(&rt, "sb-command-many-0");
    let stop = rect(&rt, "sb-command-stop-many-0");
    assert!(card[0] >= 0.0 && card[0] + card[2] <= 200.5, "{card:?}");
    assert!(stop[0] + stop[2] <= card[0] + card[2], "{stop:?}");
    assert!(card[3] < 60.0, "one line each: {card:?}");
    let narrow = rect(
        &show_sidebar(with(Vec::new()), 200.0),
        "claw-sidebar-footer",
    );
    assert_eq!(rect(&rt, "claw-sidebar-footer"), narrow);
    assert_eq!(rect(&one, "claw-sidebar-footer"), footer);

    let mut private = with(demo);
    private.agent.as_mut().expect("agent").incognito = true;
    let private = show_sidebar(private, 290.0);
    assert!(private.find("sb-commands-panel").is_none());
}

#[test]
fn a_step_follows_the_command_it_left_in_the_background() {
    let demo = demo_commands(Utc::now());
    let step = TurnTraceItem::Tool {
        tool_name: "sys_shell_exec".into(),
        category: TraceCategory::Command,
        label: "$ npm run dev".into(),
        preview: None,
        failed: false,
        command_id: Some(demo[1].id.clone()),
    };
    let mut timeline = ConversationTimelineState::new(mii());
    timeline.push_row(answer("It runs.", vec![step]));
    let row = timeline.full_rows[0].id.key();
    let mut rt = show(timeline);
    click(&mut rt, &format!("{row}-trace"));
    let shows = |rt: &Runtime<Shared>, text: &str| {
        rt.elements()
            .iter()
            .any(|e| e.text.as_deref().is_some_and(|t| t.contains(text)))
    };
    let set = |rt: &mut Runtime<Shared>, commands: &[boxxy_claw_protocol::CommandInfo]| {
        rt.update(|s, _| Rc::make_mut(s).set_commands(commands));
        settle(rt);
    };
    assert!(shows(&rt, "Ran in the background"));

    set(&mut rt, &demo[1..2]);
    assert!(shows(&rt, "Running in the background"));
    // New output is not a reason to build the conversation again.
    let mut talking = demo[1].clone();
    talking.last_line = "GET /other".into();
    assert!(!rt.state.commands_differ(&[talking]));

    let mut ended = demo[1].clone();
    ended.state = boxxy_claw_protocol::CommandState::Exited;
    ended.exit_code = Some(1);
    ended.finished_at = Some(ended.started_at + chrono::TimeDelta::seconds(5));
    set(&mut rt, &[ended]);
    assert!(shows(&rt, "Failed after 5s (exit code 1)"));
    // The result stays when the user dismisses the command.
    set(&mut rt, &[]);
    assert!(shows(&rt, "Failed after 5s (exit code 1)"));
}
