//! The Claw drawer (`Ctrl+/` shows and focuses it, and never hides it): conversation or character
//! picker, then a waiting proposal, the composer and the action row.

mod action_row;
mod escape;
mod state;
mod view;

pub use escape::EscapeOutcome;
pub use state::{
    MAX_OVERLAY_FONT_SCALE, MIN_OVERLAY_FONT_SCALE, OverlayAction, OverlayPrefs,
    TerminalOverlayState,
};
pub use view::terminal_overlay_view;

use crate::character_picker::{CardModel, CharacterCardModel, CharacterPickerState};
use crate::proposal::Proposal;
use boxxy_claw_protocol::CommandRule;

/// Builds a rich demo `TerminalOverlayState` for headless `--snap` verification.
#[must_use]
pub fn demo_overlay_state(show_picker: bool) -> TerminalOverlayState {
    let mut state = TerminalOverlayState::new();
    state.revealed = true;
    state.picker = CharacterPickerState {
        selected_id: Some("niko-una".to_string()),
        cards: vec![
            CharacterCardModel {
                id: "niko-una".to_string(),
                name: "Niko Una".to_string(),
                role: "Systems & Rust Companion".to_string(),
                color_hex: "#7ec868".to_string(),
                portrait: None,
                avatar: None,
                tooltip: None,
                in_use: false,
                session_id: None,
                model: CardModel {
                    label: "claude-sonnet-4".to_string(),
                    thinking: Some("Medium".to_string()),
                    ..CardModel::default()
                },
                has_custom_override: false,
                greeting: Some("Ready to ship zero-copy Rune frames whenever you are!".to_string()),
            },
            CharacterCardModel {
                id: "levi-kujo".to_string(),
                name: "Levi Kujo".to_string(),
                role: "Security & Debugging Specialist".to_string(),
                color_hex: "#7dc4e4".to_string(),
                portrait: None,
                avatar: None,
                tooltip: None,
                in_use: false,
                session_id: None,
                model: CardModel {
                    label: "gpt-5.2".to_string(),
                    thinking: Some("High".to_string()),
                    ..CardModel::default()
                },
                has_custom_override: true,
                greeting: Some("Point me at the stack trace.".to_string()),
            },
        ],
        ..CharacterPickerState::default()
    };

    if !show_picker {
        state.has_session = true;
        state.agent_name = Some("Niko Una".to_string());
        state.indicator.agent_name = Some("Niko Una".to_string());
        state.indicator.character_color = Some("#7ec868".to_string());
        state.diagnosis_viewer.set_markdown(
            "**Diagnosis:** `cargo check` failed on missing `rune` import in `src/lib.rs`.",
        );
        state.show_proposal(Proposal::Command {
            command: "cargo test -p boxxy-claw-widget".to_string(),
            rule: Some(CommandRule {
                project: "/home/user/Projects/example".to_string(),
                command: "cargo test".to_string(),
            }),
            trust_folder: None,
            cwd: None,
            target_pane_id: None,
            target_pane_label: None,
        });
    }

    state
}
