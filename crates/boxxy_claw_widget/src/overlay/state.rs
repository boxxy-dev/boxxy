//! State of the Claw drawer and the changes its controls make.

use boxxy_claw_ui::character_style::resolve_speaker;
use boxxy_viewer::StructuredViewerState;

use crate::btw::{BtwAction, BtwState};
use crate::character_picker::{CharacterPickerAction, CharacterPickerState};
use crate::claw_indicator::{ClawIndicatorState, IndicatorAction};
use crate::msgbar::{MsgBarAction, MsgBarState, composer::ComposerOp};
use crate::proposal::Proposal;
use crate::state::{OverlayMode, OverlayState};
use crate::tips::TipsCycleState;
use crate::vibe_prompt::VibePrompt;

pub const MIN_OVERLAY_FONT_SCALE: f32 = 0.60;
pub const MAX_OVERLAY_FONT_SCALE: f32 = 2.20;

/// Actions emitted by interactive controls inside `TerminalOverlay`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OverlayAction {
    AcceptProposal,
    /// Accept, and never ask again for this command in this project.
    AlwaysAllow,
    /// Accept, and let Vibe Mode act in this folder from now on.
    TrustFolder,
    RejectProposal,
    DismissOkay,
    /// Shows the Claw sidebar, or closes it if it shows already.
    ToggleSidebar,
    Indicator(IndicatorAction),
    Picker(CharacterPickerAction),
    MsgBar(MsgBarAction),
    Btw(BtwAction),
    /// Whether to go to the folder of the resumed conversation.
    AnswerFolderOffer(bool),
    /// Answer to the Vibe Mode question: whether to trust the folder.
    AnswerVibePrompt(bool),
}

/// Settings that change how the drawer looks.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct OverlayPrefs {
    /// Leaves the shell's last lines visible below the drawer.
    pub bottom_gap: bool,
    pub enable_tips: bool,
    pub font_scale: f32,
    pub web_search_available: bool,
}

impl Default for OverlayPrefs {
    fn default() -> Self {
        Self {
            bottom_gap: false,
            enable_tips: true,
            font_scale: 1.0,
            web_search_available: true,
        }
    }
}

/// Complete UI state for the slide-down `TerminalOverlay` drawer.
#[derive(Clone, Debug)]
pub struct TerminalOverlayState {
    pub revealed: bool,
    pub mode: OverlayMode,
    pub overlay_state: OverlayState,
    pub incognito: bool,
    pub has_session: bool,
    pub agent_name: Option<String>,
    pub overlay_font_scale: f32,
    pub bottom_gap: bool,
    pub tips: TipsCycleState,
    pub indicator: ClawIndicatorState,
    pub picker: CharacterPickerState,
    pub msgbar: MsgBarState,
    pub btw: BtwState,
    pub diagnosis_viewer: StructuredViewerState,
    pub last_proposal_resolution: Option<bool>,
    /// The proposal's text field, kept in step by the app: the command to run or template values.
    pub proposal_text: String,
    /// The field must be filled again, because the proposal is new.
    pub proposal_changed: bool,
    pub vibe_prompt: Option<VibePrompt>,
    /// The folder of the resumed conversation, while the shell is in another one.
    pub folder_offer: Option<String>,
    /// While set, a second Escape before this time interrupts the turn.
    pub(super) escape_armed_until: Option<f64>,
}

impl Default for TerminalOverlayState {
    fn default() -> Self {
        Self::new()
    }
}

impl TerminalOverlayState {
    #[must_use]
    pub fn new() -> Self {
        Self {
            revealed: false,
            mode: OverlayMode::Claw,
            overlay_state: OverlayState::Idle,
            incognito: false,
            has_session: false,
            agent_name: None,
            overlay_font_scale: 1.0,
            bottom_gap: false,
            tips: TipsCycleState::default(),
            indicator: ClawIndicatorState::default(),
            picker: CharacterPickerState::default(),
            msgbar: MsgBarState::new(),
            btw: BtwState::default(),
            diagnosis_viewer: StructuredViewerState::new(),
            last_proposal_resolution: None,
            proposal_text: String::new(),
            proposal_changed: false,
            vibe_prompt: None,
            folder_offer: None,
            escape_armed_until: None,
        }
    }

    pub fn apply_prefs(&mut self, prefs: OverlayPrefs) {
        self.set_font_scale(prefs.font_scale);
        self.bottom_gap = prefs.bottom_gap;
        self.msgbar.web_search_available = prefs.web_search_available;
        if self.tips.enabled != prefs.enable_tips {
            self.tips.set_enabled(prefs.enable_tips);
        }
    }

    /// The picker is for a drawer with no conversation and nothing on its way.
    #[must_use]
    pub fn shows_picker(&self) -> bool {
        self.mode == OverlayMode::Claw
            && !self.has_session
            && !self.incognito
            && matches!(self.overlay_state, OverlayState::Idle)
    }

    /// What the empty composer says.
    #[must_use]
    pub fn placeholder(&self) -> String {
        let base = self.idle_placeholder();
        if matches!(self.overlay_state, OverlayState::Thinking) {
            let stem = base.trim_end_matches('.');
            return format!("{stem}… (Enter to queue · Esc Esc to interrupt)");
        }
        base
    }

    fn idle_placeholder(&self) -> String {
        if self.incognito {
            return "Message Inco Gnito (Incognito — no context sent, nothing saved)..."
                .to_string();
        }
        let card = self
            .shows_picker()
            .then(|| self.picker.selected_card())
            .flatten();
        let name = card.map(|c| c.name.clone()).or_else(|| {
            // The engine's names are like ids, such as `niko-una`.
            resolve_speaker(
                self.picker.selected_id.as_deref(),
                self.agent_name.as_deref(),
            )
            .map(|speaker| speaker.name)
        });
        match name {
            Some(name) => format!("Message {name}..."),
            None => "Ask Boxxy-Claw… (@file, :character, /command)".to_string(),
        }
    }

    /// Whether the side question button belongs in the action row.
    #[must_use]
    pub fn shows_btw(&self) -> bool {
        self.mode == OverlayMode::Claw && (!self.shows_picker() || self.btw.is_active_or_unread())
    }

    /// Hides the drawer. What it shows stays for the next time.
    pub fn close(&mut self) {
        self.revealed = false;
        self.msgbar.plus_open = false;
        self.vibe_prompt = None;
        self.disarm_escape();
        self.tips.stop();
        self.tips.hide();
    }

    /// Runs the drawer's timers up to `now`. Returns `true` when something visible changed.
    pub fn tick(&mut self, now: f64) -> bool {
        if !self.revealed {
            return false;
        }
        if let Some(until) = self.escape_armed_until {
            if now < until {
                return false;
            }
            self.disarm_escape();
            self.start_tips();
            self.tips.tick(now);
            return true;
        }
        self.start_tips();
        self.tips.tick(now)
    }

    /// When [`Self::tick`] next has something to do, or `None` at rest.
    #[must_use]
    pub fn next_due(&self) -> Option<f64> {
        if !self.revealed {
            return None;
        }
        self.escape_armed_until.or_else(|| self.tips.due())
    }

    /// Tips run only while the user waits, so a drawer reopened mid-turn starts them again.
    fn start_tips(&mut self) {
        match self.overlay_state {
            OverlayState::Thinking => self.tips.start(false),
            OverlayState::Pending => self.tips.start(true),
            OverlayState::Idle | OverlayState::Action(_) => {}
        }
    }

    /// Sets `overlay_font_scale` clamped strictly to `60%..=220%`.
    pub fn set_font_scale(&mut self, scale: f32) {
        self.overlay_font_scale = scale.clamp(MIN_OVERLAY_FONT_SCALE, MAX_OVERLAY_FONT_SCALE);
    }

    /// The `Ctrl+/` entry point: reveals the drawer if closed; never hides or clobbers an
    /// active `Thinking` or `Action(Proposal)` state.
    pub fn show_input_only(&mut self, agent_name: Option<String>) {
        if let Some(name) = agent_name {
            self.agent_name = Some(name.clone());
            self.indicator.agent_name = Some(name);
        }
        self.revealed = true;
    }

    /// Transitions immediately to `OverlayState::Thinking`, collapsing proposal controls.
    pub fn enter_waiting_state(&mut self, tool: Option<String>) {
        self.revealed = true;
        self.set_thinking(tool);
    }

    /// [`Self::enter_waiting_state`] without opening the drawer.
    pub fn set_thinking(&mut self, tool: Option<String>) {
        self.has_session = true;
        self.overlay_state = OverlayState::Thinking;
        self.msgbar.is_thinking = true;
        self.indicator.show_thinking(tool);
    }

    /// Leaves Thinking, Pending or a proposal, whether or not the drawer is open.
    pub fn set_idle(&mut self) {
        self.mode = OverlayMode::Claw;
        self.overlay_state = OverlayState::Idle;
        self.msgbar.is_thinking = false;
        self.indicator.clear_thinking();
        self.disarm_escape();
        self.tips.stop();
    }

    /// An approved background command is starting; the user may type meanwhile.
    pub fn set_pending(&mut self) {
        self.set_idle();
        self.overlay_state = OverlayState::Pending;
    }

    /// Transitions to `OverlayState::Action(proposal)`.
    pub fn show_proposal(&mut self, proposal: Proposal) {
        self.revealed = true;
        if matches!(proposal, Proposal::Bookmark { .. }) {
            self.mode = OverlayMode::Bookmark;
        } else {
            self.mode = OverlayMode::Claw;
            self.has_session = true;
        }
        self.proposal_text = proposal.field_text().unwrap_or_default().to_string();
        self.proposal_changed = true;
        self.overlay_state = OverlayState::Action(proposal);
        self.msgbar.is_thinking = false;
        self.indicator.clear_thinking();
        self.disarm_escape();
        self.tips.stop();
        self.tips.hide();
    }

    /// Enters `/incognito` ephemeral **Inco Gnito** mode.
    pub fn enter_incognito(&mut self) {
        self.incognito = true;
        self.has_session = true;
        self.agent_name = Some("Inco Gnito".to_string());
        self.indicator.agent_name = Some("Inco Gnito".to_string());
        self.revealed = true;
    }

    /// Resets session state cleanly when closing/exiting the drawer.
    pub fn reset_for_exit(&mut self) {
        self.close();
        self.folder_offer = None;
        self.set_idle();
    }

    /// Applies an `OverlayAction` locally to state.
    pub fn apply_action(&mut self, action: OverlayAction) {
        match action {
            OverlayAction::AcceptProposal
            | OverlayAction::AlwaysAllow
            | OverlayAction::TrustFolder => {
                self.last_proposal_resolution = Some(true);
                self.enter_waiting_state(None);
            }
            OverlayAction::RejectProposal => {
                self.last_proposal_resolution = Some(false);
                self.set_idle();
            }
            OverlayAction::DismissOkay => self.close(),
            OverlayAction::ToggleSidebar => {}
            OverlayAction::Indicator(IndicatorAction::CancelThinking) => self.set_idle(),
            OverlayAction::Picker(act) => {
                if let CharacterPickerAction::SelectCharacter(id) = act
                    && let Some(card) = self.picker.select(&id)
                {
                    self.agent_name = Some(card.name.clone());
                    self.indicator.agent_name = Some(card.name.clone());
                    self.indicator.character_color = Some(card.color_hex.clone());
                    self.msgbar.queue(ComposerOp::Focus);
                }
            }
            OverlayAction::MsgBar(act) => match act {
                MsgBarAction::ToggleSleep => {
                    self.msgbar.is_sleep = !self.msgbar.is_sleep;
                }
                MsgBarAction::TogglePin => {
                    self.msgbar.is_pinned = !self.msgbar.is_pinned;
                }
                MsgBarAction::ToggleWebSearch => {
                    self.msgbar.is_web_search = !self.msgbar.is_web_search;
                }
                MsgBarAction::ToggleVibe => {
                    self.msgbar.is_vibe = !self.msgbar.is_vibe;
                }
                MsgBarAction::TogglePlusMenu => {
                    self.msgbar.plus_open = !self.msgbar.plus_open;
                }
                MsgBarAction::ClosePlusMenu | MsgBarAction::OpenAttachPicker => {
                    self.msgbar.plus_open = false;
                    self.msgbar.queue(ComposerOp::Focus);
                }
            },
            OverlayAction::AnswerFolderOffer(_) => {
                self.folder_offer = None;
                self.msgbar.queue(ComposerOp::Focus);
            }
            OverlayAction::AnswerVibePrompt(_) => {
                self.vibe_prompt = None;
                self.msgbar.queue(ComposerOp::Focus);
            }
            OverlayAction::Btw(act) => {
                let _ = self.btw.apply(act);
            }
        }
    }
}
