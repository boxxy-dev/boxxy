//! A conversation for the `claw-live` scenes, built from the events an engine would send.

use std::rc::Rc;

use boxxy_claw_protocol::character_loader::{
    bundled_default_avatar, bundled_default_greetings, bundled_default_portrait,
    resolve_character_avatar_path, resolve_character_portrait_path,
};
use boxxy_claw_protocol::characters::{
    CharacterClaim, CharacterConfig, CharacterInfo, HolderKind, update_caches,
};
use boxxy_claw_protocol::{
    AgentStatus, ClawEngineEvent, CommandRule, FileDiff, PersistentClawRow, QueuedPromptSummary,
    TraceCategory, TurnTraceItem,
};
use boxxy_claw_ui::character_style::CHARACTER_IMAGES;
use boxxy_claw_ui::{Disclosure, TimelineAction};
use boxxy_claw_widget::msgbar::file_index;
use boxxy_claw_widget::{
    AttachmentContent, BtwAction, BtwAgent, BtwExchange, ResumeSessionSummary, VibePrompt,
    WorkspaceEntry,
};
use boxxy_core_widgets::{AvatarCropState, CropAction};
use boxxy_preferences::PreferencesAction;
use boxxy_settings::{ProjectPermissions, Settings};
use boxxy_terminal::{PickerSources, reduce};
use rune::Pixels;
use uuid::Uuid;

use crate::AppScene;
use crate::BootstrapState;

/// Shows the live window with a conversation open, with a command waiting for approval if asked.
pub(crate) fn show(s: &mut BootstrapState, with_proposal: bool) {
    s.scene = AppScene::Live;
    let mut win = s.live.window.borrow_mut();
    let Some(pane) = win
        .active_tab_mut()
        .and_then(|t| t.terminal.active_pane_mut())
    else {
        return;
    };
    let agent = || ("Levi".to_string(), "levi".to_string());
    let user = |content: &str| ClawEngineEvent::UserMessage {
        content: content.into(),
        images: Vec::new(),
        text_attachments: Vec::new(),
    };
    let (agent_name, character_id) = agent();
    let mut events = vec![
        user("Which files changed since yesterday?"),
        ClawEngineEvent::DiagnosisComplete {
            agent_name,
            character_id,
            diagnosis: "Two files changed:\n\n- `src/main.rs`\n- `Cargo.toml`".into(),
            trace: Vec::new(),
            usage: None,
            typewriter: false,
        },
        user("Commit them."),
    ];
    let (agent_name, character_id) = agent();
    events.push(if with_proposal {
        ClawEngineEvent::ProposeTerminalCommand {
            agent_name,
            character_id,
            command: "git commit -am \"Update main\"".into(),
            explanation: "This commits both files.".into(),
            rule: None,
            trust_folder: None,
            cwd: None,
            target_pane_id: None,
            target_pane_label: None,
            auto_approve: false,
            usage: None,
        }
    } else {
        ClawEngineEvent::ToolCallStarted {
            agent_name,
            character_id,
            tool_name: "file_read".into(),
        }
    });
    pane.open_claw_with_extracted_text(None);
    for event in events {
        let _ = reduce(pane, event);
    }
}

/// The conversation with attachments in the composer, and either the `+` menu or the Vibe Mode
/// question open.
pub(crate) fn show_composer(s: &mut BootstrapState, asking: bool) {
    show(s, false);
    s.live.sync_claw_inputs(&mut s.live_claw);
    let mut win = s.live.window.borrow_mut();
    let Some(pane) = win
        .active_tab_mut()
        .and_then(|t| t.terminal.active_pane_mut())
    else {
        return;
    };
    let input = s.live_claw.ensure(&pane.id);
    let overlay = &mut pane.aux_mut().claw_overlay;
    let bar = &mut overlay.msgbar;
    let edit = &mut input.composer;
    edit.insert("Compare");
    for (label, content) in [
        (
            "before.png",
            AttachmentContent::Image(b"\x89PNG\r\n\x1a\n".as_slice().into()),
        ),
        ("main.rs", AttachmentContent::File("fn main() {}".into())),
        ("", AttachmentContent::Snippet("one\ntwo\nthree".into())),
    ] {
        let _ = bar.attachments.attach(edit, label, content);
    }
    edit.insert("for :levi in @src/main.rs");
    bar.status = AgentStatus::Working;
    bar.is_vibe = true;
    bar.is_sleep = true;
    bar.plus_open = !asking;
    if asking {
        overlay.vibe_prompt = Some(VibePrompt::Trust("/home/user/Projects/example".into()));
    }
}

/// The composer after typing `text`, with its suggestions open.
pub(crate) fn show_suggestions(s: &mut BootstrapState, text: &str) {
    let (catalog, claims) = demo_characters();
    update_caches(catalog, claims, 1);
    show(s, false);
    s.live.sync_claw_inputs(&mut s.live_claw);
    let mut win = s.live.window.borrow_mut();
    let Some(pane) = win
        .active_tab_mut()
        .and_then(|t| t.terminal.active_pane_mut())
    else {
        return;
    };
    pane.working_dir = Some("/demo".into());
    let file = |path: &str, size_bytes| WorkspaceEntry {
        rel_path: path.into(),
        is_dir: path.ends_with('/'),
        size_bytes,
        mtime_secs: 0,
    };
    file_index::store(
        "/demo".into(),
        vec![
            file("src/", 0),
            file("src/main.rs", 4_812),
            file(
                "src/a_very_long_folder_name/with_another_one_inside/main_window.rs",
                912,
            ),
            file("assets/main.png", 16_589),
        ],
    );
    let session = |id: &str, title: &str, color: &str, pinned, unavailable| ResumeSessionSummary {
        session_id: id.into(),
        title: title.into(),
        messages: 12,
        status: if unavailable { "In Use" } else { "5h" }.into(),
        agent_name: "Niko Una".into(),
        color_hex: Some(color.into()),
        avatar: None,
        pinned,
        unavailable,
    };
    let sessions = Rc::new([
        session("s1", "Port the viewer to Rune", "#7ec868", true, false),
        session(
            "s2",
            "Why does the build fail on a clean checkout of main?",
            "#7dc4e4",
            false,
            false,
        ),
        session("s3", "Fix the parser", "#f5b971", false, true),
    ]);
    pane.refresh_completions(&PickerSources::current(0), sessions);
    let input = s.live_claw.ensure(&pane.id);
    input.composer.focused = true;
    input.composer.insert(text);
    let bar = &mut pane.aux_mut().claw_overlay.msgbar;
    bar.refresh_autocomplete(&input.composer);
}

/// Five characters covering every kind of card: portrait, avatar only, initials, and one in use.
pub(crate) fn demo_characters() -> (Vec<CharacterInfo>, Vec<CharacterClaim>) {
    let character = |slug: &str, name: &str, duties: &str, color: &str| {
        let mut info = CharacterInfo::new(
            CharacterConfig {
                id: slug.into(),
                name: slug.into(),
                display_name: name.into(),
                color: color.into(),
                duties: duties.into(),
                personality: String::new(),
                greetings: bundled_default_greetings(slug)
                    .unwrap_or_default()
                    .iter()
                    .map(ToString::to_string)
                    .collect(),
            },
            true,
        );
        info.has_portrait = true;
        info
    };
    let mut catalog = vec![
        character(
            "niko-una",
            "Niko",
            "Keeps the terminal tidy and the build green, whatever it takes.",
            "#8035D4",
        ),
        character("levi-kujo", "Levi", "Finds the bottleneck.", "#204A87"),
        character("kuro", "Kuro", "Arch sage.", "#B31825"),
        character("kuro-chibi", "Chibi", "Has only an avatar.", "#06d6a0"),
        character(
            "ada",
            "Ada",
            "Has no pictures, and duties long enough to need cutting off after the second line.",
            "#ffbe0b",
        ),
    ];
    catalog[3].has_portrait = false;
    catalog[4].has_portrait = false;
    catalog[4].has_avatar = false;
    let claims = vec![CharacterClaim {
        holder_id: "another-pane".into(),
        holder_kind: HolderKind::Pane,
        character_id: "kuro".into(),
        session_id: "s".into(),
        petname: String::new(),
        owner_bus_name: String::new(),
    }];
    (catalog, claims)
}

fn show_demo_pictures(catalog: &[CharacterInfo]) {
    for info in catalog {
        let slug = info.config.name.trim_end_matches("-chibi");
        let pictures = [
            (
                resolve_character_portrait_path(info),
                bundled_default_portrait(slug),
            ),
            (
                resolve_character_avatar_path(info),
                bundled_default_avatar(slug),
            ),
        ];
        for (path, bytes) in pictures {
            if let (Some(path), Some(bytes)) = (path, bytes)
                && let Ok(image) = boxxy_assets::image::decode_character_asset_rgba(bytes)
            {
                CHARACTER_IMAGES.insert_pixels(
                    path,
                    Pixels::from_rgba(image.width, image.height, image.rgba),
                );
            }
        }
    }
}

/// Shows the Characters page of Preferences.
pub(crate) fn show_character_preferences(s: &mut BootstrapState) {
    let (catalog, claims) = demo_characters();
    show_demo_pictures(&catalog);
    if let Some(bytes) = bundled_default_avatar("niko-una")
        && let Ok(image) = boxxy_assets::image::decode_character_asset_rgba(bytes)
    {
        CHARACTER_IMAGES.insert_pixels(
            boxxy_assets::user::get_user_avatar_path(),
            Pixels::from_rgba(image.width, image.height, image.rgba),
        );
    }
    s.scene = AppScene::Preferences;
    s.prefs_demo
        .open(Settings::default(), Some("characters"), Vec::new());
    if let Some(prefs) = s.prefs_demo.inner.as_mut() {
        prefs.show_characters(&catalog.into(), &claims.into());
        prefs
            .characters
            .set_custom_colors(["levi-kujo".to_string()].into());
    }
}

/// The commands that are always allowed, found with the search.
pub(crate) fn show_allowed_commands(s: &mut BootstrapState) {
    let allowed = |dir: &str, commands: &[&str]| ProjectPermissions {
        dir: dir.into(),
        commands: commands.iter().map(ToString::to_string).collect(),
    };
    let settings = Settings {
        project_permissions: vec![
            allowed("/usr", &["cargo test", "cargo clippy"]),
            allowed("/home/user/Projects/old-website", &["npm run build"]),
        ],
        ..Settings::default()
    };
    s.scene = AppScene::Preferences;
    s.prefs_demo.open(settings, Some("toolbox"), Vec::new());
    let _ = s
        .prefs_demo
        .apply_action(PreferencesAction::SearchChanged("allowed".into()));
}

/// Two custom endpoints on the APIs page, one with an API key.
pub(crate) fn show_custom_endpoints(s: &mut BootstrapState) {
    s.scene = AppScene::Preferences;
    s.prefs_demo
        .open(Settings::default(), Some("apis"), Vec::new());
    for (name, base_url, api_key) in [
        ("Local vLLM", "http://localhost:8000/v1", ""),
        ("Gateway", "https://gateway.example/v1", "sk-example"),
    ] {
        let _ = s
            .prefs_demo
            .apply_action(PreferencesAction::AddCustomEndpoint {
                name: name.into(),
                base_url: base_url.into(),
                api_key: api_key.into(),
            });
    }
}

/// Shows the cropper for the user's picture over the Characters page.
pub(crate) fn show_picture_cropper(s: &mut BootstrapState) {
    show_character_preferences(s);
    if let Some(prefs) = s.prefs_demo.inner.as_mut()
        && let Some(picture) = bundled_default_portrait("levi-kujo")
        && let Ok(source) = boxxy_assets::image::load_avatar_source(picture)
    {
        let mut crop = AvatarCropState::from_source(source);
        crop.apply(CropAction::SetSize(60));
        prefs.avatar_crop = Some(crop);
    }
}

/// Shows the live window with the character picker open.
pub(crate) fn show_picker(s: &mut BootstrapState) {
    let (catalog, claims) = demo_characters();
    show_demo_pictures(&catalog);
    update_caches(catalog, claims, 1);
    s.scene = AppScene::Live;
    if let Some(pane) = s
        .live
        .window
        .borrow_mut()
        .active_tab_mut()
        .and_then(|t| t.terminal.active_pane_mut())
    {
        pane.open_claw_with_extracted_text(None);
    }
    s.live.sync_characters();
}

/// Shows one row of every kind, closed or with everything open.
pub(crate) fn show_every_row(s: &mut BootstrapState, open: bool) {
    let (catalog, claims) = demo_characters();
    update_caches(catalog, claims, 1);
    s.scene = AppScene::Live;
    let mut win = s.live.window.borrow_mut();
    let Some(pane) = win
        .active_tab_mut()
        .and_then(|t| t.terminal.active_pane_mut())
    else {
        return;
    };
    pane.open_claw_with_extracted_text(None);
    let timeline = Rc::make_mut(&mut pane.claw_mut().timeline);
    let agent = |name: &str, id: &str| (Some(name.to_string()), Some(id.to_string()));
    let pane_id = String::from("p");
    let diff = FileDiff::compute(
        "src/parser.rs",
        Some("fn parse(s: &str) {\n    let a = 1;\n}\n"),
        "fn parse(s: &str) {\n    let a = 2;\n    run(a);\n}\n",
    );
    let lookup = |category, label: &str| TurnTraceItem::Tool {
        tool_name: "file_read".into(),
        category,
        label: label.into(),
        preview: None,
        failed: false,
        command_id: None,
    };
    let trace = vec![
        TurnTraceItem::Skill {
            name: "boxxy-self-dev".into(),
        },
        TurnTraceItem::Thought {
            summary: Some("Checking the parser".into()),
            content: "The parser **drops** the last token.".into(),
            duration_ms: Some(1_400),
        },
        lookup(TraceCategory::Read, "Read src/parser.rs"),
        lookup(TraceCategory::Read, "Read src/lexer.rs"),
        lookup(TraceCategory::Search, "Search \"parse(\""),
        TurnTraceItem::Tool {
            tool_name: "sys_shell_exec".into(),
            category: TraceCategory::Command,
            label: "$ cargo test -p parser".into(),
            preview: Some("test result: ok. 12 passed".into()),
            failed: false,
            command_id: None,
        },
        TurnTraceItem::Tool {
            tool_name: "sys_shell_exec".into(),
            category: TraceCategory::Command,
            label: "$ cargo clippy".into(),
            preview: Some("error: unused variable".into()),
            failed: true,
            command_id: None,
        },
        TurnTraceItem::Edit {
            diff: diff.clone(),
            auto_approved: true,
        },
        TurnTraceItem::Tool {
            tool_name: "sys_shell_exec".into(),
            category: TraceCategory::Command,
            label: "$ npm run dev".into(),
            preview: Some("listening on port 5173".into()),
            failed: false,
            command_id: Some("cmd-2".into()),
        },
        TurnTraceItem::Tool {
            tool_name: "sys_shell_exec".into(),
            category: TraceCategory::Command,
            label: "$ cargo clippy --all-targets".into(),
            preview: None,
            failed: false,
            command_id: Some("cmd-1".into()),
        },
    ];
    let (agent_name, character_id) = agent("Levi", "levi-kujo");
    let rows = [
        PersistentClawRow::SystemMessage {
            pane_id: pane_id.clone(),
            content: "Claw: **GPT-6.1 Terra** ● Dreams: **Gemini 4 Neon** ● Search: **On**".into(),
        },
        PersistentClawRow::User {
            pane_id: pane_id.clone(),
            content: (1..=14)
                .map(|i| format!("Line {i} of a long prompt\n"))
                .collect(),
            images: vec!["a.png".into()],
            text_attachments: vec!["notes.txt".into()],
        },
        PersistentClawRow::Diagnosis {
            pane_id: pane_id.clone(),
            agent_name: agent_name.clone(),
            character_id: character_id.clone(),
            content: "Fixed in `src/parser.rs`.".into(),
            trace,
            usage: None,
        },
        PersistentClawRow::Command {
            command: "cargo run".into(),
            exit_code: 1,
        },
        PersistentClawRow::Suggested {
            pane_id: pane_id.clone(),
            agent_name: agent("Niko Una", "niko-una").0,
            character_id: agent("Niko Una", "niko-una").1,
            diagnosis: "Run it again:".into(),
            command: "cargo run --release".into(),
            trace: Vec::new(),
            usage: None,
        },
        PersistentClawRow::FileDiff {
            pane_id: pane_id.clone(),
            agent_name: agent("A Deleted Character", "gone").0,
            character_id: None,
            diff,
            auto_approved: false,
            usage: None,
        },
        PersistentClawRow::ToolCall {
            pane_id: pane_id.clone(),
            agent_name: agent_name.clone(),
            character_id: character_id.clone(),
            tool_name: "file_read".into(),
            result: String::new(),
            usage: None,
        },
        PersistentClawRow::ProcessList {
            pane_id,
            agent_name,
            character_id,
            result_json: "[]".into(),
            usage: None,
        },
    ];
    for row in rows {
        timeline.push_row(row);
    }
    timeline.set_commands(&boxxy_claw_ui::demo_commands(chrono::Utc::now()));
    timeline
        .ensure_live_turn("Niko Una", "niko-una")
        .active_status = Some("Running tests…".into());
    timeline.push_live_trace(lookup(TraceCategory::Read, "Read Cargo.toml"));
    let queued = |text: &str| QueuedPromptSummary {
        id: Uuid::new_v4(),
        display_text: text.into(),
        images: Vec::new(),
        text_attachments: Vec::new(),
    };
    timeline.set_queue(&[queued("Then commit it"), queued("And push")], true);
    if open {
        let (prompt, turn) = (timeline.full_rows[1].id, timeline.full_rows[2].id);
        for (row, part) in [
            (prompt, Disclosure::Prompt),
            (turn, Disclosure::Trace),
            (turn, Disclosure::Step(1)),
            (turn, Disclosure::Group(2)),
            (turn, Disclosure::Step(5)),
        ] {
            let _ = timeline.apply_action(TimelineAction::Toggle(row, part));
        }
    }
}

/// A command that can always be allowed.
pub(crate) fn show_always_allow(s: &mut BootstrapState) {
    show(s, false);
    let mut win = s.live.window.borrow_mut();
    let Some(pane) = win
        .active_tab_mut()
        .and_then(|t| t.terminal.active_pane_mut())
    else {
        return;
    };
    let _ = reduce(
        pane,
        ClawEngineEvent::ProposeTerminalCommand {
            agent_name: "Levi".into(),
            character_id: "levi".into(),
            command: "cargo test --workspace".into(),
            explanation: "This runs all tests.".into(),
            rule: Some(CommandRule {
                project: "/home/user/Projects/example".into(),
                command: "cargo test".into(),
            }),
            trust_folder: None,
            cwd: None,
            target_pane_id: None,
            target_pane_label: None,
            auto_approve: false,
            usage: None,
        },
    );
}

/// A change in a folder that Vibe Mode could be allowed to work in.
pub(crate) fn show_trust_folder(s: &mut BootstrapState) {
    show(s, false);
    let mut win = s.live.window.borrow_mut();
    let Some(pane) = win
        .active_tab_mut()
        .and_then(|t| t.terminal.active_pane_mut())
    else {
        return;
    };
    let path = "/home/user/.config/hypr/hyprland.conf";
    let new = "gaps_in = 4\ngaps_out = 8\n";
    let _ = reduce(
        pane,
        ClawEngineEvent::ProposeFileWrite {
            agent_name: "Levi".into(),
            character_id: "levi".into(),
            path: path.into(),
            diff: Some(FileDiff::compute(path, Some("gaps_in = 4\n"), new)),
            content: new.into(),
            trust_folder: Some("/home/user/.config/hypr".into()),
            auto_approve: false,
            usage: None,
        },
    );
}

/// A file change that waits for approval, with its diff in the live row.
pub(crate) fn show_edit_proposal(s: &mut BootstrapState) {
    show(s, false);
    let old: String = (1..60).map(|i| format!("let value_{i} = {i};\n")).collect();
    let new = old
        .replace("value_3 = 3", "value_3 = compute(3)")
        .replace("let value_40 = 40;\n", "")
        .replace(
            "value_41 = 41",
            "value_41 = \"a longer line that needs to wrap in a narrow column\"",
        );
    let mut win = s.live.window.borrow_mut();
    let Some(pane) = win
        .active_tab_mut()
        .and_then(|t| t.terminal.active_pane_mut())
    else {
        return;
    };
    let _ = reduce(
        pane,
        ClawEngineEvent::ProposeFileWrite {
            agent_name: "Levi".into(),
            character_id: "levi".into(),
            path: "src/values.rs".into(),
            diff: Some(FileDiff::compute("src/values.rs", Some(&old), &new)),
            content: new,
            trust_folder: None,
            auto_approve: false,
            usage: None,
        },
    );
}

/// A bookmark that asks for its template values.
pub(crate) fn show_bookmark(s: &mut BootstrapState) {
    show(s, false);
    let mut win = s.live.window.borrow_mut();
    let Some(pane) = win
        .active_tab_mut()
        .and_then(|t| t.terminal.active_pane_mut())
    else {
        return;
    };
    pane.offer_bookmark(
        "deploy.sh".into(),
        "#!/bin/sh\nset -e\n./deploy --env {{{env}}} --tag {{{tag}}}\n".into(),
        vec!["env".into(), "tag".into()],
    );
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum BtwScene {
    Ask,
    Loading,
    Answer,
    Error,
    Unread,
}

/// A side question over the conversation, at one of its stages.
pub(crate) fn show_btw(s: &mut BootstrapState, stage: BtwScene) {
    const ANSWER: &str = "It reads `Cargo.toml` first, so the **workspace** version wins:\n\n\
```toml\nversion.workspace = true\n```\n\n- `crates/app` follows it\n- `crates/db` does too";
    let (catalog, claims) = demo_characters();
    update_caches(catalog, claims, 1);
    show(s, false);
    {
        let mut win = s.live.window.borrow_mut();
        let Some(pane) = win
            .active_tab_mut()
            .and_then(|t| t.terminal.active_pane_mut())
        else {
            return;
        };
        let agent = BtwAgent {
            name: "Levi".into(),
            character_id: "levi-kujo".into(),
        };
        let overlay = &mut pane.aux_mut().claw_overlay;
        overlay.agent_name = Some(agent.name.clone());
        overlay.picker.selected_id = Some(agent.character_id.clone());
        let btw = &mut overlay.btw;
        let question = "Which version does the build use, and where does it come from?";
        let id = btw.start(question.into(), None);
        let status = Some("Thinking: Comparing the manifests…".into());
        btw.on_progress(id, agent.clone(), status, Some(&ANSWER[..60]));
        if stage != BtwScene::Loading {
            let failed = stage == BtwScene::Error;
            let exchange = BtwExchange {
                agent,
                question: question.into(),
                answer: if failed { String::new() } else { ANSWER.into() },
                error: failed.then(|| "**Provider error:** the connection was closed.".into()),
                model_label: "GPT-6.1 Terra".into(),
                duration_ms: 4_200,
                prior: None,
            };
            btw.on_complete(id, exchange);
        }
        if stage != BtwScene::Unread {
            let _ = btw.apply(BtwAction::Open);
        }
        if stage == BtwScene::Ask {
            let _ = btw.apply(BtwAction::FollowUp);
        }
    }
    s.live.sync_claw_inputs(&mut s.live_claw);
}
