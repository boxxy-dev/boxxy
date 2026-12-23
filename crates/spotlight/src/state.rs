//! What Spotlight knows and shows. Work for the agent leaves as [`Command`]s, and its answers come
//! back as [`Event`]s.

use std::collections::HashMap;

use boxxy_claw_protocol::PendingTaskInfo;
use boxxy_claw_protocol::characters::{
    CharacterClaim, CharacterInfo, CharacterStatus, HolderKind, find_character_exact,
};
use boxxy_claw_ui::character_style::resolve_character_display_name;
use rune::{TextEdit, Tx};

use crate::agent::{self, Command, Event};
use crate::history::History;
use crate::service::Options;
use crate::session::{Outcome, Session};
use crate::surface;

pub(crate) const PICKER_COLUMNS: usize = 2;
pub(crate) const TRANSCRIPT_KEY: &str = "spotlight-transcript";

/// What a character is doing, for the dots on its picture.
pub(crate) struct Activity {
    pub(crate) current: bool,
    pub(crate) in_terminal: bool,
    pub(crate) in_spotlight: bool,
    pub(crate) thinking: bool,
    pub(crate) tasks: usize,
}

#[derive(Default)]
pub(crate) struct Spotlight {
    pub(crate) prompt: TextEdit,
    pub(crate) search: TextEdit,
    pub(crate) options: Options,
    pub(crate) shown: bool,
    pub(crate) online: bool,
    pub(crate) start_error: Option<String>,
    pub(crate) catalog: Vec<CharacterInfo>,
    pub(crate) claims: Vec<CharacterClaim>,
    revision: Option<u64>,
    /// Status by holder of the characters that work somewhere else.
    pub(crate) thinking: HashMap<String, String>,
    pub(crate) tasks: Vec<PendingTaskInfo>,
    pub(crate) tasks_open: bool,
    pub(crate) session: Option<Session>,
    /// The highlighted character while the picker is open.
    pub(crate) picked: Option<usize>,
    pub(crate) last_character: Option<String>,
    history: History,
    /// To open as soon as the agent has answered.
    waiting: Option<Option<String>>,
    epoch: u64,
    /// When the countdowns of the open task list change.
    next_tick: f64,
    /// Commands that no agent link took, for tests.
    pub(crate) unsent: Vec<Command>,
}

pub(crate) fn pane_of(info: &CharacterInfo) -> Option<&str> {
    match &info.status {
        CharacterStatus::Active { pane_id } => Some(pane_id),
        CharacterStatus::Available => None,
    }
}

impl Spotlight {
    fn send(&mut self, command: Command) {
        if let Some(command) = agent::send(command) {
            self.unsent.push(command);
        }
    }

    pub(crate) fn find(&self, key: &str) -> Option<&CharacterInfo> {
        find_character_exact(&self.catalog, key, &[key])
    }

    pub(crate) fn character(&self) -> Option<&CharacterInfo> {
        let id = &self.session.as_ref()?.character_id;
        self.catalog.iter().find(|c| c.config.id == *id)
    }

    fn claim_of(&self, id: &str) -> Option<&CharacterClaim> {
        self.claims.iter().find(|c| c.character_id == id)
    }

    pub(crate) fn tasks_of(&self, id: &str) -> impl Iterator<Item = &PendingTaskInfo> {
        self.tasks.iter().filter(move |t| t.character_id == id)
    }

    pub(crate) fn activity(&self, info: &CharacterInfo) -> Activity {
        let id = &info.config.id;
        let session = self.session.as_ref().filter(|s| s.character_id == *id);
        let claim = self
            .claim_of(id)
            .filter(|c| c.holder_kind == HolderKind::Companion);
        let holders = [pane_of(info), claim.map(|c| c.holder_id.as_str())];
        Activity {
            current: session.is_some(),
            in_terminal: pane_of(info).is_some(),
            in_spotlight: claim.is_some(),
            thinking: session.map_or_else(
                || {
                    holders
                        .into_iter()
                        .flatten()
                        .any(|h| self.thinking.contains_key(h))
                },
                |s| s.thinking,
            ),
            tasks: self.tasks_of(id).count(),
        }
    }

    fn focus_prompt(&mut self) {
        self.search.focused = false;
        self.prompt.focused = true;
    }

    // --- Showing and hiding -------------------------------------------------------------------

    /// Gets ready to be shown. An unsent prompt stays.
    pub(crate) fn present(&mut self, character: Option<String>) {
        self.shown = true;
        self.close_picker();
        self.focus_prompt();
        self.send(Command::Refresh);
        if self.online && !self.catalog.is_empty() {
            self.open_target(character);
        } else {
            self.waiting = Some(character);
            if !self.online {
                self.start_agent();
            }
        }
    }

    /// Whether `key` names the character on screen.
    pub(crate) fn shows(&self, key: &str) -> bool {
        self.character()
            .zip(self.find(key))
            .is_some_and(|(a, b)| a.config.id == b.config.id)
    }

    /// Runs after every way of hiding. A turn that still runs is followed to its end.
    pub(crate) fn hidden(&mut self) {
        self.shown = false;
        self.waiting = None;
        self.tasks_open = false;
        self.close_picker();
        self.history.reset();
        if !self.session.as_ref().is_some_and(|s| s.thinking) {
            self.park();
        }
        self.send(Command::Hidden {
            busy: self.session.is_some(),
        });
    }

    pub(crate) fn start_agent(&mut self) {
        self.start_error = None;
        self.send(Command::StartAgent);
    }

    /// Who to open: the one asked for, one that works right now, the default, the last one, or
    /// one that is free.
    fn target(&self, asked: Option<&str>) -> Option<String> {
        let current = self.session.as_ref().map(|s| s.character_id.as_str());
        let busy = current.filter(|_| self.session.as_ref().is_some_and(|s| s.thinking));
        [
            asked,
            busy,
            self.options.default_character.as_deref(),
            current,
            self.last_character.as_deref(),
        ]
        .into_iter()
        .flatten()
        .find_map(|key| self.find(key))
        .or_else(|| self.catalog.iter().find(|c| pane_of(c).is_none()))
        .or_else(|| self.catalog.first())
        .map(|c| c.config.id.clone())
    }

    fn open_target(&mut self, asked: Option<String>) {
        if let Some(id) = self.target(asked.as_deref()) {
            self.open_character(&id);
        }
    }

    // --- Conversations ------------------------------------------------------------------------

    pub(crate) fn open_character(&mut self, id: &str) {
        self.close_picker();
        self.focus_prompt();
        let Some(info) = self.catalog.iter().find(|c| c.config.id == id) else {
            return;
        };
        let slug = info.config.name.clone();
        let in_use = pane_of(info).is_some()
            || self.claim_of(id).is_some()
            || self
                .session
                .as_ref()
                .is_some_and(|s| s.character_id == id && s.ready);
        if self.last_character.as_deref() != Some(&slug) {
            self.last_character = Some(slug.clone());
            self.send(Command::Remember(slug));
        }
        self.open_session(id, self.options.always_new && !in_use);
    }

    fn open_session(&mut self, id: &str, force_new: bool) {
        if let Some(session) = &self.session {
            let same = session.character_id == id;
            if same && !force_new && session.ready {
                return;
            }
            if same {
                self.drop_session();
            } else {
                self.park();
            }
        }
        let Some(info) = self.catalog.iter().find(|c| c.config.id == id) else {
            return;
        };
        self.epoch += 1;
        self.tasks_open = false;
        self.session = Some(Session::new(
            self.epoch,
            id.to_string(),
            pane_of(info).map(str::to_string),
        ));
        self.send(Command::Open {
            epoch: self.epoch,
            character_id: id.to_string(),
            force_new,
        });
    }

    /// Forgets the conversation here. The agent keeps it.
    fn drop_session(&mut self) -> Option<Session> {
        let session = self.take_session()?;
        self.send(Command::Leave { park: false });
        Some(session)
    }

    fn take_session(&mut self) -> Option<Session> {
        let session = self.session.take()?;
        self.epoch += 1;
        Some(session)
    }

    /// Leaves the conversation with the agent until it is opened again.
    fn park(&mut self) {
        let Some(session) = self.take_session() else {
            return;
        };
        let park = session.pane_id.is_none();
        if park && !session.has_activity() {
            // The agent ends an unused one, so that it does not count as in use.
            self.claims.retain(|c| c.holder_id != session.holder_id);
        }
        self.send(Command::Leave { park });
    }

    pub(crate) fn can_start_new(&self) -> bool {
        self.session.as_ref().is_some_and(|s| {
            s.pane_id.is_none() && !s.thinking && (!s.items.is_empty() || !s.error.is_empty())
        })
    }

    pub(crate) fn start_new(&mut self) {
        if self.can_start_new()
            && let Some(id) = self.session.as_ref().map(|s| s.character_id.clone())
        {
            self.open_session(&id, true);
            self.focus_prompt();
        }
    }

    pub(crate) fn can_exit(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|s| s.pane_id.is_none() && s.has_activity())
    }

    /// Ends the conversation and hides.
    pub(crate) fn exit(&mut self) {
        if self.session.as_ref().is_some_and(|s| s.pane_id.is_some()) {
            return;
        }
        if self.can_exit()
            && let Some(session) = self.drop_session()
        {
            self.claims.retain(|c| {
                c.character_id != session.character_id || c.holder_kind != HolderKind::Companion
            });
            self.send(Command::Close(session.character_id));
        }
        surface::hide();
    }

    pub(crate) fn can_send(&self) -> bool {
        self.online
            && self
                .session
                .as_ref()
                .is_some_and(|s| s.ready && !s.thinking)
            && !self.prompt.text.trim().is_empty()
    }

    /// Takes the prompt out of the field.
    fn take_prompt(&mut self) -> Option<(String, String)> {
        if !self.can_send() {
            return None;
        }
        let session_id = self.session.as_ref()?.session_id.clone();
        let text = self.prompt.text.trim().to_string();
        self.prompt.clear();
        self.history.add(&text);
        Some((session_id, text))
    }

    pub(crate) fn submit(&mut self, tx: &mut Tx) {
        let Some((session_id, text)) = self.take_prompt() else {
            return;
        };
        if let Some(session) = &mut self.session {
            session.sent(&text);
        }
        tx.scroll_to_bottom(TRANSCRIPT_KEY);
        self.send(Command::Send { session_id, text });
    }

    pub(crate) fn stop_turn(&mut self) {
        if let Some(session) = self.session.as_ref().filter(|s| s.ready) {
            let session_id = session.session_id.clone();
            self.send(Command::Abort(session_id));
        }
    }

    /// Moves the conversation to the terminal, with what is typed as the next prompt.
    pub(crate) fn continue_in_terminal(&mut self) {
        if !self.prompt.text.trim().is_empty() {
            let Some((session_id, text)) = self.take_prompt() else {
                return;
            };
            self.send(Command::Send { session_id, text });
        }
        let Some(session) = self.drop_session() else {
            return;
        };
        self.send(match session.pane_id {
            Some(pane_id) => Command::FocusPane(pane_id),
            None => Command::Continue {
                holder_id: session.holder_id,
                session_id: session.session_id,
                character_id: session.character_id,
            },
        });
        surface::raise_terminal(self.options.raises_terminal);
        surface::hide();
    }

    pub(crate) fn cancel_task(&mut self, pane_id: String, task_id: String) {
        self.send(Command::CancelTask { pane_id, task_id });
    }

    pub(crate) fn toggle_tasks(&mut self, tx: &mut Tx) {
        self.tasks_open = !self.tasks_open;
        self.focus_prompt();
        self.poll(tx.clock(), tx);
    }

    /// Keeps countdowns and the ticks on copy buttons current while there are any on screen.
    pub(crate) fn poll(&mut self, now: f64, tx: &mut Tx) -> bool {
        if !self.shown {
            return false;
        }
        let mut changed = false;
        if self.tasks_open {
            if now >= self.next_tick {
                self.next_tick = now + 1.0;
                changed = true;
            }
            tx.wake_at(self.next_tick);
        }
        for viewer in self.session.iter_mut().flat_map(Session::viewers_mut) {
            changed |= viewer.tick(now);
            if let Some(due) = viewer.next_due() {
                tx.wake_at(due);
            }
        }
        changed
    }

    // --- Moving around ------------------------------------------------------------------------

    pub(crate) fn cycle(&mut self, back: bool) {
        let len = self.catalog.len();
        if len < 2 {
            return;
        }
        let at = self
            .character()
            .and_then(|c| self.catalog.iter().position(|o| o.config.id == c.config.id))
            .unwrap_or(0);
        let next = (at + if back { len - 1 } else { 1 }) % len;
        self.open_nth(next);
    }

    pub(crate) fn open_nth(&mut self, index: usize) {
        if let Some(id) = self.catalog.get(index).map(|c| c.config.id.clone()) {
            self.open_character(&id);
        }
    }

    pub(crate) fn matches(&self) -> Vec<&CharacterInfo> {
        let query = self.search.text.trim().to_lowercase();
        self.catalog
            .iter()
            .filter(|c| {
                query.is_empty()
                    || [
                        resolve_character_display_name(c).as_str(),
                        &c.config.name,
                        &c.config.duties,
                        c.model_label.as_deref().unwrap_or_default(),
                    ]
                    .iter()
                    .any(|text| text.to_lowercase().contains(&query))
            })
            .collect()
    }

    pub(crate) fn toggle_picker(&mut self) {
        if self.picked.is_some() {
            self.close_picker();
            self.focus_prompt();
        } else if self.online && !self.catalog.is_empty() {
            let id = self.character().map(|c| c.config.id.clone());
            let at = self
                .catalog
                .iter()
                .position(|c| Some(&c.config.id) == id.as_ref());
            self.search.clear();
            self.picked = Some(at.unwrap_or(0));
            self.tasks_open = false;
            self.prompt.focused = false;
            self.search.focused = true;
        }
    }

    fn close_picker(&mut self) {
        self.picked = None;
        self.search.clear();
    }

    pub(crate) fn move_pick(&mut self, by: isize) {
        let len = self.matches().len();
        let Some(at) = self.picked.filter(|_| len > 0) else {
            return;
        };
        self.picked = Some(match at.checked_add_signed(by) {
            Some(next) if next < len => next,
            Some(_) => 0,
            None => len - 1,
        });
    }

    pub(crate) fn confirm_pick(&mut self) {
        let id = self
            .picked
            .and_then(|at| self.matches().get(at).map(|c| c.config.id.clone()));
        if let Some(id) = id {
            self.open_character(&id);
        }
    }

    /// The prompt was changed by hand.
    pub(crate) fn typed(&mut self) {
        self.history.reset();
    }

    pub(crate) fn recall(&mut self, older: bool) -> bool {
        let text = if older {
            self.history.older(&self.prompt.text)
        } else {
            self.history.newer()
        };
        let Some(text) = text else {
            return false;
        };
        self.prompt = TextEdit::new(text);
        self.prompt.set_caret(self.prompt.text.len());
        self.prompt.focused = true;
        true
    }

    // --- Events -------------------------------------------------------------------------------

    /// Returns whether the view has to be drawn again.
    pub(crate) fn apply(&mut self, event: Event, tx: &mut Tx) -> bool {
        match event {
            Event::Online(online) => self.set_online(online),
            Event::StartFailed(error) => self.start_error = Some(error),
            Event::Redraw => {}
            Event::Registry(snapshot) => {
                if self.revision.is_some_and(|seen| snapshot.revision < seen) {
                    return false;
                }
                self.revision = Some(snapshot.revision);
                self.catalog = snapshot.catalog;
                self.claims = snapshot.claims;
                self.follow_registry();
                self.load_pictures();
            }
            Event::Thinking(holders) => self.thinking = holders,
            Event::Tasks(tasks) => self.tasks = tasks,
            Event::History(prompts) => self.history.merge(prompts),
            Event::LastCharacter(slug) => self.last_character = Some(slug),
            Event::Opened { epoch, result } => {
                let Some(session) = self.session.as_mut().filter(|s| s.epoch == epoch) else {
                    return false;
                };
                match result {
                    Ok(snapshot) => {
                        session.opened(snapshot);
                        self.thinking.remove(&session.holder_id);
                    }
                    Err(error) => session.failed(error),
                }
                tx.instant();
                tx.scroll_to_bottom_instant(TRANSCRIPT_KEY);
                self.load_pictures();
            }
            Event::Claw { session_id, event } => {
                let Some(session) = self
                    .session
                    .as_mut()
                    .filter(|s| s.ready && s.session_id == session_id)
                else {
                    return false;
                };
                match session.apply(*event) {
                    Outcome::Nothing => return false,
                    Outcome::Changed => {}
                    Outcome::Replied => {
                        if !self.shown {
                            self.send(Command::ReplyReady);
                        }
                    }
                    Outcome::Evicted => {
                        self.drop_session();
                        if self.shown {
                            surface::hide();
                        }
                    }
                }
            }
            Event::SendFailed(session_id) => {
                if let Some(s) = self.session.as_mut().filter(|s| s.session_id == session_id) {
                    s.failed("Failed to send the message to Boxxy Agent.");
                }
            }
        }
        self.shown
    }

    fn set_online(&mut self, online: bool) {
        if self.online == online {
            return;
        }
        self.online = online;
        self.start_error = None;
        self.revision = None;
        if online {
            if !self.shown {
                // It may have started because of an update.
                self.send(Command::Hidden {
                    busy: self.session.is_some(),
                });
            }
            return;
        }
        self.catalog.clear();
        self.claims.clear();
        self.thinking.clear();
        self.tasks.clear();
        self.close_picker();
        let character = self.drop_session().map(|s| s.character_id);
        if self.shown {
            // An agent that restarts brings the conversation back.
            self.waiting = Some(character);
        }
    }

    /// Keeps up with characters that move between Spotlight and the terminal.
    fn follow_registry(&mut self) {
        if self.catalog.is_empty() {
            return;
        }
        if let Some(asked) = self.waiting.take() {
            self.open_target(asked);
            return;
        }
        let Some(session) = &self.session else {
            return;
        };
        let id = session.character_id.clone();
        let Some(info) = self.catalog.iter().find(|c| c.config.id == id) else {
            self.drop_session();
            if self.shown {
                self.open_target(None);
            }
            return;
        };
        if !session.ready {
            return;
        }
        let pane = pane_of(info).map(str::to_string);
        let claim = self.claim_of(&id);
        let moved = claim.is_some_and(|c| c.session_id != session.session_id);
        let gone = claim.is_none() && (session.listed || session.pane_id.is_some());
        if moved || (gone && pane.is_none()) {
            self.drop_session();
            if self.shown {
                self.open_session(&id, false);
            }
            return;
        }
        let listed = claim.is_some();
        if let Some(session) = &mut self.session {
            session.listed |= listed;
            if let Some(pane) = pane {
                session.holder_id.clone_from(&pane);
                session.pane_id = Some(pane);
            }
        }
    }

    /// Every round picture, but only the wide one that is shown.
    fn load_pictures(&mut self) {
        let command = Command::LoadPictures {
            avatars: self.catalog.clone(),
            portrait: self.character().cloned().map(Box::new),
        };
        self.send(command);
    }
}
