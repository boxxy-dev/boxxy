//! Example characters and conversations for snapshots and tests.

use boxxy_claw_protocol::characters::{
    CharacterClaim, CharacterConfig, CharacterInfo, CharacterStatus, HolderKind, RegistrySnapshot,
};
use boxxy_claw_protocol::{
    CompanionArtifactChip, CompanionChatItem, CompanionSessionSnapshot, PendingTaskInfo, TaskType,
};
use rune::{App, AppSpec, TextEdit, Tx};

use crate::agent::Event;
use crate::state::Spotlight;
use crate::surface::SIZE;
use crate::view::{on_key, view};

pub(crate) fn character(slug: &str, name: &str, duties: &str, color: &str) -> CharacterInfo {
    let mut info = CharacterInfo::new(
        CharacterConfig {
            id: format!("id-{slug}"),
            name: slug.into(),
            display_name: name.into(),
            color: color.into(),
            duties: duties.into(),
            personality: String::new(),
            greetings: vec![format!("{name} here. What are we fixing today?")],
        },
        true,
    );
    info.has_portrait = true;
    info.model_label = Some("Gemini 3 Flash".into());
    info
}

pub(crate) fn registry(revision: u64) -> RegistrySnapshot {
    let mut catalog = vec![
        character("niko-una", "Niko", "Keeps the terminal tidy", "#8035D4"),
        character("levi-kujo", "Levi", "Finds the bottleneck", "#204A87"),
        character("kuro", "Kuro", "Arch sage", "#B31825"),
        character("ada", "Ada", "Has no pictures", "#ffbe0b"),
        character("bee", "Bee", "Writes the docs", "#06d6a0"),
        character("cleo", "Cleo", "Reviews everything twice", "#3a86ff"),
    ];
    catalog[2].status = CharacterStatus::Active {
        pane_id: "pane-1".into(),
    };
    RegistrySnapshot {
        claims: vec![CharacterClaim {
            holder_id: "pane-1".into(),
            holder_kind: HolderKind::Pane,
            character_id: "id-kuro".into(),
            session_id: "session-kuro".into(),
            petname: String::new(),
            owner_bus_name: String::new(),
        }],
        catalog,
        revision,
    }
}

pub(crate) fn conversation(items: Vec<CompanionChatItem>) -> CompanionSessionSnapshot {
    CompanionSessionSnapshot {
        holder_id: "companion:1".into(),
        session_id: "session-1".into(),
        character_id: "id-niko-una".into(),
        surface_owner: "companion".into(),
        pane_id: None,
        is_thinking: false,
        active_status: None,
        total_items: items.len(),
        items,
    }
}

pub(crate) fn user(content: &str) -> CompanionChatItem {
    CompanionChatItem::User {
        content: content.into(),
        attachments: Vec::new(),
    }
}

pub(crate) fn assistant(content: &str, command: Option<&str>) -> CompanionChatItem {
    CompanionChatItem::Assistant {
        agent_name: String::new(),
        character_id: String::new(),
        content: content.into(),
        suggested_command: command.map(Into::into),
        artifacts: vec![
            CompanionArtifactChip {
                kind: "trace".into(),
                label: "Read 3 files".into(),
            },
            CompanionArtifactChip {
                kind: "diff".into(),
                label: "Edited main.rs".into(),
            },
        ],
    }
}

/// Shown, with the agent's characters known.
pub(crate) fn online(s: &mut Spotlight) {
    let mut tx = Tx::default();
    s.apply(Event::Online(true), &mut tx);
    s.apply(Event::Registry(registry(1)), &mut tx);
    s.present(Some("niko-una".into()));
}

pub(crate) fn opened(s: &mut Spotlight, snapshot: CompanionSessionSnapshot) {
    let epoch = s.session.as_ref().map_or(0, |session| session.epoch);
    s.apply(
        Event::Opened {
            epoch,
            result: Ok(snapshot),
        },
        &mut Tx::default(),
    );
}

fn greeting(s: &mut Spotlight) {
    online(s);
    opened(s, conversation(Vec::new()));
}

fn chat(s: &mut Spotlight) {
    online(s);
    let mut snapshot = conversation(vec![
        user("Why does the build fail?"),
        assistant(
            "The **linker** is missing. Install it first:\n\n```sh\nsudo dnf install mold\n```\n\n\
             1. Then clean the target folder\n2. Build again",
            Some("cargo build --release"),
        ),
        user("Thanks! And what does `mold` do?"),
    ]);
    snapshot.total_items = 9;
    snapshot.is_thinking = true;
    snapshot.active_status = Some("Reading Cargo.toml…".into());
    opened(s, snapshot);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs().cast_signed());
    s.apply(
        Event::Tasks(vec![PendingTaskInfo {
            id: Default::default(),
            pane_id: "companion:1".into(),
            session_id: "session-1".into(),
            character_id: "id-niko-una".into(),
            character_name: "Niko".into(),
            character_slug: "niko-una".into(),
            task_type: TaskType::Notification,
            payload: "Stand up and stretch".into(),
            due_at_unix: now + 754,
            remaining_secs: 754,
            is_detached: false,
            pid: None,
        }]),
        &mut Tx::default(),
    );
    s.tasks_open = true;
    s.prompt = TextEdit::new("One more thing");
}

fn picker(s: &mut Spotlight) {
    greeting(s);
    s.toggle_picker();
}

fn terminal(s: &mut Spotlight) {
    online(s);
    s.open_character("id-kuro");
    let mut snapshot = conversation(vec![user("Update the system"), assistant("Done.", None)]);
    snapshot.surface_owner = "pane".into();
    snapshot.pane_id = Some("pane-1".into());
    snapshot.session_id = "session-kuro".into();
    opened(s, snapshot);
}

fn failed(s: &mut Spotlight) {
    greeting(s);
    if let Some(session) = &mut s.session {
        session.failed("No model is set up. Choose one in the preferences.");
    }
}

fn offline(s: &mut Spotlight) {
    s.present(None);
}

/// An app that takes Rune's `--snap`, `--tree` and `--scene`.
#[must_use]
pub fn app() -> App<impl Sized> {
    let mut spec = AppSpec::new("Boxxy Spotlight", SIZE, Spotlight::default, view);
    spec.poll = Some(Spotlight::poll);
    spec.on_key = Some(on_key);
    spec.scenes = &[
        ("greeting", greeting),
        ("chat", chat),
        ("picker", picker),
        ("terminal", terminal),
        ("failed", failed),
        ("offline", offline),
    ];
    App::new(spec)
}

/// Where the pictures of the example characters are looked up, by folder name.
pub fn portrait_paths() -> impl Iterator<Item = (String, std::path::PathBuf)> {
    registry(0).catalog.into_iter().filter_map(|info| {
        let path = boxxy_claw_protocol::character_loader::resolve_character_portrait_path(&info)?;
        Some((info.config.name, path))
    })
}
