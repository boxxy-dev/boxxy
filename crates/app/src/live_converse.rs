//! Conversations that Boxxy Spotlight or the GNOME extension asks the terminal to open.

#![forbid(unsafe_code)]

use boxxy_terminal::{AgentManager, Companion};
use rune::Tx;

use crate::live::LiveSession;
use crate::live_launch::ShellLaunch;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Converse {
    /// Start one with the character of this id.
    Character(String),
    /// Go on with one from outside.
    Companion(Companion),
    /// Pick who to talk to.
    Choose,
    /// Go on with a past one, perhaps with someone else.
    Session {
        session_id: String,
        character_id: Option<String>,
    },
}

impl LiveSession {
    /// Opens the conversation in a new tab and brings the window to the front.
    pub(crate) fn converse(&self, with: Converse, cwd: String, at_start: bool, tx: &mut Tx) {
        if !(at_start && self.has_only_a_fresh_tab()) {
            self.open_tab(ShellLaunch {
                cwd: (!cwd.is_empty()).then_some(cwd),
                ..ShellLaunch::default()
            });
        }
        let Some(pane_id) = self.active_pane_id() else {
            return;
        };
        self.with_claw_pane(&pane_id, tx, |pane| match with {
            Converse::Character(id) => pane.start_claw_with(id),
            Converse::Companion(companion) => pane.take_over_claw_session(companion),
            Converse::Choose => {
                pane.open_claw_with_extracted_text(None);
                Vec::new()
            }
            Converse::Session {
                session_id,
                character_id,
            } => pane.resume_claw_session(&session_id, character_id),
        });
        tx.focus_window(self.window.borrow().window_id.clone());
    }

    fn has_only_a_fresh_tab(&self) -> bool {
        let win = self.window.borrow();
        let [tab] = &win.tabs[..] else {
            return false;
        };
        let mut panes = tab.terminal.panes.values();
        self.initial_command.borrow().is_none()
            && panes.next().is_some_and(|pane| !pane.has_claw_session())
            && panes.next().is_none()
    }
}

/// What was asked for while no window was open, with the folder to start in.
pub(crate) async fn pending_conversations(agent: &AgentManager) -> Vec<(Converse, String)> {
    let characters = agent
        .take_pending_character_spawns()
        .await
        .unwrap_or_default();
    let companions = agent
        .take_pending_session_continuations()
        .await
        .unwrap_or_default();
    let characters = characters
        .into_iter()
        .map(|(id, cwd)| (Converse::Character(id), cwd));
    let companions = companions
        .into_iter()
        .map(|(holder_id, session_id, character_id, cwd)| {
            let companion = Companion {
                holder_id,
                session_id,
                character_id,
            };
            (Converse::Companion(companion), cwd)
        });
    characters.chain(companions).collect()
}
