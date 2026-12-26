use boxxy_claw_protocol::characters::{CHARACTER_CACHE, CLAIMS_CACHE, CharacterInfo, HolderKind};
use std::collections::VecDeque;

/// Default maximum number of autonomous character-to-character turns allowed before
/// automatically pausing for user input.
pub const MAX_ROUNDTABLE_ROUNDS: u8 = 20;

/// Returns the user-configured maximum number of autonomous character-to-character
/// roundtable turns from `Settings`, clamped to `1..=100` (defaulting to `20`).
#[must_use]
pub fn configured_max_roundtable_rounds() -> u8 {
    boxxy_settings::Settings::load()
        .max_roundtable_turns
        .clamp(1, 100) as u8
}

/// Extracts an explicit turn/round count requested in a user prompt (e.g. `"for 3 turns"`, `"4 rounds"`),
/// capped at the user's configured global permission limit.
#[must_use]
pub fn resolve_turn_limit_for_prompt(prompt: &str) -> u8 {
    let configured_max = configured_max_roundtable_rounds();
    let words: Vec<&str> = prompt.split_whitespace().collect();
    for pair in words.windows(2) {
        let unit = pair[1]
            .trim_matches(|c: char| !c.is_ascii_alphabetic())
            .to_ascii_lowercase();
        if matches!(unit.as_str(), "turn" | "turns" | "round" | "rounds") {
            let num_str = pair[0].trim_matches(|c: char| !c.is_ascii_digit());
            if let Ok(n) = num_str.parse::<u8>()
                && (1..=100).contains(&n)
            {
                return n.min(configured_max);
            }
        }
    }
    configured_max
}

/// Marker a character can emit at the end of its response when a debate/discussion
/// has reached a natural conclusion or requires user input to proceed.
pub const YIELD_TO_USER_MARKER: &str = "[YIELD_TO_USER]";

/// Marker a guest emits at the end of its goodbye to leave the conversation.
pub const LEAVE_CHAT_MARKER: &str = "[LEAVE_CHAT]";

/// Tells a guest how to leave, for its turn instructions.
pub const LEAVE_CHAT_RULE: &str = "If the user asks you to leave, or you have said goodbye for good, append `[LEAVE_CHAT]` at the end of your message. Only this marker takes you out of the chat; saying that you leave does not.";

/// Removes the markers that are meant for the engine from a character's answer.
#[must_use]
pub fn strip_chat_markers(text: &str) -> String {
    text.replace(YIELD_TO_USER_MARKER, "")
        .replace(LEAVE_CHAT_MARKER, "")
        .trim()
        .to_string()
}

/// Identity of the character executing a specific turn in a pane's `ClawSession`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpeakerIdentity {
    pub character_id: String,
    pub display_name: String,
    pub slug: String,
    pub is_guest: bool,
    /// If this character is currently claimed by another live terminal pane in the swarm,
    /// holds that pane's ID so we can bridge its live CWD, status, and terminal snapshot.
    pub home_pane_id: Option<String>,
}

/// Parsed roundtable intent from a user's message in the overlay.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UserRoundtableIntent {
    /// User explicitly asked to stop the ongoing multi-character conversation/debate.
    /// `is_slash` is `true` for `/stop` (never echoed as a user chat bubble) and `false`
    /// for natural conversational stop phrases (`"stop"`, `"enough"`, etc.).
    Stop { is_slash: bool },
    /// User invoked `/drama` with no arguments to toggle Visual Novel Drama Mode ON/OFF.
    ToggleDrama,
    /// User invoked `/drama [@char1] [@char2] [topic]` to start a Visual Novel Drama Mode chat.
    Drama {
        guests: Vec<SpeakerIdentity>,
        topic: String,
        /// Explicit user-authored topic/message text (`None` when only `/drama :char` was given).
        custom_topic: Option<String>,
    },
    /// User invoked `/debate` (with optional `@character` mentions and a topic).
    Debate {
        guests: Vec<SpeakerIdentity>,
        topic: String,
        /// Explicit user-authored topic text (`None` when `/debate` or `/debate :char` was given).
        custom_topic: Option<String>,
    },
    /// User mentioned one or more `@character`s in a regular message.
    Mention {
        mentioned: Vec<SpeakerIdentity>,
        /// True if the prompt asks characters to converse/debate with each other
        /// or mentions multiple characters.
        multi_turn: bool,
        prompt: String,
    },
    /// Standard message with no new `@character` mentions or `/debate` command.
    None,
}

/// Formats participant display names into a concise human-readable roster
/// (e.g. `"Niko Una & Levi Kujo"` or `"Niko Una, Levi Kujo & Kuro"`).
#[must_use]
pub fn format_participants_banner(participants: &[SpeakerIdentity]) -> String {
    match participants {
        [] => String::new(),
        [single] => single.display_name.clone(),
        [first, second] => format!("{} & {}", first.display_name, second.display_name),
        many => {
            let last = &many[many.len() - 1].display_name;
            let init: Vec<&str> = many[..many.len() - 1]
                .iter()
                .map(|p| p.display_name.as_str())
                .collect();
            format!("{} & {last}", init.join(", "))
        }
    }
}

/// Per-session state tracking active multi-character roundtable / debate turns.
#[derive(Debug, Clone)]
pub struct RoundtableState {
    /// Ordered roster of participants (Host + invited Guests) in the current roundtable.
    pub participants: Vec<SpeakerIdentity>,
    /// Queue of speakers scheduled to take the next turn(s).
    pub speaker_queue: VecDeque<SpeakerIdentity>,
    /// Remaining autonomous character-to-character turns (capped at `max_rounds`).
    pub remaining_rounds: u8,
    /// Configured maximum autonomous character-to-character turns for the current exchange.
    pub max_rounds: u8,
    /// Number of autonomous character-to-character handoff turns taken in the current exchange.
    pub rounds_taken: u8,
    /// True when characters should automatically alternate turns (e.g. `/debate` or "talk to each other").
    pub auto_alternate: bool,
    /// True for `/debate` and `/drama`, where the user asked for a longer exchange. In any other
    /// chat the characters decide themselves whether to go on.
    pub staged: bool,
    /// True when Visual Novel Drama Mode is enabled (1-2 sentence casual spoken dialogue + typewriter effect).
    pub drama_mode: bool,
    /// The original user prompt or debate topic that started the current roundtable.
    pub topic: String,
    /// Last character ID that spoke, used to pick the next participant in `auto_alternate` mode.
    pub last_speaker_id: Option<String>,
    /// Characters that left. Another character's `@mention` does not bring them back, only the
    /// user or `invite_character` does. Kept by `clear`, which runs on every ordinary message.
    pub departed: Vec<String>,
}

impl Default for RoundtableState {
    fn default() -> Self {
        Self {
            participants: Vec::new(),
            speaker_queue: VecDeque::new(),
            remaining_rounds: 0,
            max_rounds: configured_max_roundtable_rounds(),
            rounds_taken: 0,
            auto_alternate: false,
            staged: false,
            drama_mode: false,
            topic: String::new(),
            last_speaker_id: None,
            departed: Vec::new(),
        }
    }
}

impl RoundtableState {
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.remaining_rounds > 0 && (!self.speaker_queue.is_empty() || self.auto_alternate)
    }

    /// Updates `max_rounds` (e.g., when Preferences change or in tests) and clamps `remaining_rounds`
    /// so an active roundtable immediately respects the updated limit.
    pub fn sync_max_rounds(&mut self, new_max: u8) {
        let clamped = new_max.clamp(1, 100);
        self.max_rounds = clamped;
        let allowed_remaining = clamped.saturating_sub(self.rounds_taken);
        if self.remaining_rounds > allowed_remaining {
            self.remaining_rounds = allowed_remaining;
        }
    }

    pub fn clear(&mut self) {
        let keep_drama = self.drama_mode;
        self.participants.clear();
        self.speaker_queue.clear();
        self.remaining_rounds = 0;
        self.max_rounds = configured_max_roundtable_rounds();
        self.rounds_taken = 0;
        self.auto_alternate = false;
        self.staged = false;
        self.drama_mode = keep_drama;
        self.topic.clear();
        self.last_speaker_id = None;
    }

    /// Takes a guest out of the conversation if its answer has the `[LEAVE_CHAT]` marker.
    /// Returns `true` if it left. The host owns the pane and cannot leave.
    pub fn leave_if_requested(&mut self, speaker: &SpeakerIdentity, response: &str) -> bool {
        if !speaker.is_guest || !response.contains(LEAVE_CHAT_MARKER) {
            return false;
        }
        let id = &speaker.character_id;
        self.participants.retain(|p| p.character_id != *id);
        self.speaker_queue.retain(|p| p.character_id != *id);
        if !self.departed.contains(id) {
            self.departed.push(id.clone());
        }
        if self.participants.len() < 2 {
            self.pause_for_interjection();
            self.auto_alternate = false;
        }
        true
    }

    /// Tells the current speaker when to go on and when to hand back to the user.
    #[must_use]
    pub fn continue_rule(&self) -> String {
        if self.staged || self.drama_mode {
            return format!(
                "End your message by addressing the other character with a sharp counter-point or follow-up question so the conversation continues naturally (or append `{YIELD_TO_USER_MARKER}` if the discussion has reached a natural conclusion)!"
            );
        }
        if self.speaker_queue.is_empty() {
            format!(
                "Go on only if you have something new to add or the user asked for a longer discussion: then address the other character with it. Otherwise do not end with a question to them, and append `{YIELD_TO_USER_MARKER}` so the user can speak. After a greeting or a simple question, one answer from each of you is enough."
            )
        } else {
            let next: Vec<String> = self
                .speaker_queue
                .iter()
                .map(|p| format!("`@{}`", p.slug))
                .collect();
            format!(
                "Next to answer the user: {}. They speak without being asked, so do not end with a question just to keep the chat going. Append `{YIELD_TO_USER_MARKER}` only if the user's message needs no answer from them.",
                next.join(", ")
            )
        }
    }

    fn welcome_back(&mut self, character_id: &str) {
        self.departed.retain(|id| id != character_id);
    }

    /// Pauses autonomous turn generation when the user clicks the Cancel (`×`) button,
    /// while preserving `participants` and `auto_alternate` so a follow-up user message
    /// (like `"btw ..."`) seamlessly resumes the roundtable with all participants!
    pub fn pause_for_interjection(&mut self) {
        self.speaker_queue.clear();
        self.remaining_rounds = 0;
    }

    /// Resumes an active roundtable after the user interjects a follow-up message.
    pub fn resume_after_interjection(&mut self, host: SpeakerIdentity, user_input: String) {
        let max_rounds = resolve_turn_limit_for_prompt(&user_input);
        self.speaker_queue.clear();
        self.topic = user_input;
        self.max_rounds = max_rounds;
        self.remaining_rounds = max_rounds;
        self.rounds_taken = 0;
        self.auto_alternate = true;

        if !self
            .participants
            .iter()
            .any(|p| p.character_id == host.character_id)
        {
            self.participants.insert(0, host.clone());
        }

        // Queue Host first, followed by Guest participant(s)
        self.speaker_queue.push_back(host.clone());
        for p in &self.participants {
            if p.character_id != host.character_id {
                self.speaker_queue.push_back(p.clone());
            }
        }
    }

    /// Configures a multi-round debate between the Host and one or more Guests.
    pub fn start_debate(
        &mut self,
        host: SpeakerIdentity,
        guests: Vec<SpeakerIdentity>,
        topic: String,
    ) {
        self.clear();
        let max_rounds = resolve_turn_limit_for_prompt(&topic);
        self.topic = topic;
        self.max_rounds = max_rounds;
        self.remaining_rounds = max_rounds;
        self.rounds_taken = 0;
        self.auto_alternate = true;
        self.staged = true;

        // Build deduplicated participant roster: Host + Guests
        self.participants.push(host.clone());
        for g in &guests {
            self.welcome_back(&g.character_id);
            if !self
                .participants
                .iter()
                .any(|p| p.character_id == g.character_id)
            {
                self.participants.push(g.clone());
            }
        }

        // Queue initial turns: Host opens first, then Guest(s) reply, then auto-alternation continues!
        self.speaker_queue.push_back(host.clone());
        for g in guests {
            if g.character_id != host.character_id {
                self.speaker_queue.push_back(g);
            }
        }
    }

    /// Configures a `@mention` turn or multi-character conversation.
    pub fn start_mention_turn(
        &mut self,
        host: SpeakerIdentity,
        mentioned: Vec<SpeakerIdentity>,
        multi_turn: bool,
        prompt: String,
    ) {
        let max_rounds = resolve_turn_limit_for_prompt(&prompt);
        self.speaker_queue.clear();
        self.topic.clone_from(&prompt);
        self.auto_alternate = multi_turn;
        self.staged = false;
        self.max_rounds = max_rounds;
        self.rounds_taken = 0;
        self.remaining_rounds = if multi_turn {
            max_rounds
        } else {
            // Even in a standard `@character` mention, allow a natural follow-up handoff
            // if the guest explicitly `@mentions` another character in its reply,
            // strictly capped at `max_rounds`.
            4.min(max_rounds)
        };

        if self.participants.is_empty() {
            self.participants.push(host.clone());
        }
        for spk in &mentioned {
            self.welcome_back(&spk.character_id);
            if !self
                .participants
                .iter()
                .any(|p| p.character_id == spk.character_id)
            {
                self.participants.push(spk.clone());
            }
        }

        // If `multi_turn` is true (e.g. "hey Niko ... talk about it with :levi-kujo") or if the prompt
        // does not start directly with `:<guest>` / `@<guest>`, the Host character speaks FIRST, followed by the Guest(s)!
        let starts_with_guest_mention = prompt.trim_start().starts_with(['@', ':'])
            && mentioned
                .first()
                .is_some_and(|first| first.character_id != host.character_id);

        if multi_turn || !starts_with_guest_mention {
            self.speaker_queue.push_back(host.clone());
            for spk in mentioned {
                if spk.character_id != host.character_id {
                    self.speaker_queue.push_back(spk);
                }
            }
        } else {
            for spk in mentioned {
                self.speaker_queue.push_back(spk);
            }
        }
    }

    /// Invites a guest character mid-turn (e.g., via the `invite_character` tool)
    /// so they speak immediately after the current speaker finishes.
    ///
    /// When `debate` is `false` and no multi-turn roundtable is active, grants a single
    /// 1-turn collaborative handoff (`remaining_rounds = 1`) so the guest completes the task
    /// and yields back to the user without starting a multi-round loop.
    /// Returns `false` if the configured character chat turn limit has already been reached.
    pub fn invite_guest(
        &mut self,
        host: SpeakerIdentity,
        guest: SpeakerIdentity,
        topic_or_prompt: String,
        debate: bool,
    ) -> bool {
        if debate {
            self.auto_alternate = true;
        }
        if self.rounds_taken == 0 && self.remaining_rounds == 0 {
            self.max_rounds = if debate || self.auto_alternate {
                resolve_turn_limit_for_prompt(&topic_or_prompt)
            } else {
                1
            };
        }
        let max_rounds = self.max_rounds.max(1);
        if self.rounds_taken >= max_rounds {
            return false;
        }

        self.welcome_back(&guest.character_id);
        if self.participants.is_empty() {
            self.participants.push(host);
        }
        if !self
            .participants
            .iter()
            .any(|p| p.character_id == guest.character_id)
        {
            self.participants.push(guest.clone());
        }
        if self.topic.is_empty() {
            self.topic = topic_or_prompt;
        }
        // Only initialize `remaining_rounds` if no handoff turns have been taken yet;
        // never refill an active or exhausted turn budget mid-conversation!
        if self.remaining_rounds == 0 && self.rounds_taken == 0 {
            self.remaining_rounds = if debate || self.auto_alternate {
                max_rounds
            } else {
                1
            };
        } else {
            let allowed = max_rounds.saturating_sub(self.rounds_taken);
            if self.remaining_rounds > allowed {
                self.remaining_rounds = allowed;
            }
        }
        // Push to the front of the queue so the invited character speaks next
        if !self
            .speaker_queue
            .iter()
            .any(|s| s.character_id == guest.character_id)
        {
            self.speaker_queue.push_front(guest);
        }
        true
    }

    /// Called when a turn finishes. Evaluates the speaker's response and determines
    /// whether another character should speak next, returning `(next_speaker, handoff_prompt)`.
    pub fn on_turn_completed(
        &mut self,
        speaker: &SpeakerIdentity,
        response: &str,
        had_blocking_proposal: bool,
        host_pane_id: &str,
        catalog: &[CharacterInfo],
    ) -> Option<(SpeakerIdentity, String)> {
        self.last_speaker_id = Some(speaker.character_id.clone());

        // The last guest just left: a goodbye to `@host` must not start another exchange.
        if self.departed.contains(&speaker.character_id) && self.participants.len() < 2 {
            return None;
        }

        let max_rounds = self.max_rounds.max(1);
        let allowed_remaining = max_rounds.saturating_sub(self.rounds_taken);
        if self.remaining_rounds > allowed_remaining {
            self.remaining_rounds = allowed_remaining;
        }

        // If the turn proposed a command/file edit waiting on user approval, or
        // the speaker explicitly yielded to the user, pause autonomous turns
        // (while keeping `participants` and `auto_alternate` so the roundtable can resume).
        if had_blocking_proposal || response.contains(YIELD_TO_USER_MARKER) {
            self.speaker_queue.clear();
            self.remaining_rounds = 0;
            return None;
        }

        // Hard guard: if we have already reached the configured turn limit, stop immediately
        // before inspecting `@mentions` in the response so characters can never bypass the limit.
        if self.rounds_taken >= max_rounds {
            self.speaker_queue.clear();
            self.remaining_rounds = 0;
            return None;
        }

        // 1. Check if the speaker's response explicitly `@mentioned` another character
        let clean_resp = strip_code_blocks(response);
        let mentioned_in_reply = extract_mentioned_characters(&clean_resp, host_pane_id, catalog);
        for mut target in mentioned_in_reply {
            if target.character_id != speaker.character_id
                && !self.departed.contains(&target.character_id)
            {
                if let Some(existing) = self
                    .participants
                    .iter()
                    .find(|p| p.character_id == target.character_id)
                {
                    target.is_guest = existing.is_guest;
                }
                if !self
                    .participants
                    .iter()
                    .any(|p| p.character_id == target.character_id)
                {
                    self.participants.push(target.clone());
                }
                if !self
                    .speaker_queue
                    .iter()
                    .any(|s| s.character_id == target.character_id)
                {
                    self.speaker_queue.push_front(target);
                }
                // Only seed a small follow-up budget if no autonomous handoffs have happened yet
                // in this user exchange; never refill an exhausted turn budget!
                if self.remaining_rounds == 0 && self.rounds_taken == 0 && !self.auto_alternate {
                    self.remaining_rounds = 2.min(max_rounds);
                }
            }
        }

        if self.remaining_rounds == 0 {
            self.speaker_queue.clear();
            return None;
        }

        // 2. Pop the next queued speaker, or if `auto_alternate` is active, pick the next participant
        let next_speaker = if let Some(queued) = self.speaker_queue.pop_front() {
            if queued.character_id == speaker.character_id {
                self.speaker_queue.pop_front().or_else(|| {
                    if self.auto_alternate {
                        self.pick_next_after(&speaker.character_id)
                    } else {
                        None
                    }
                })
            } else {
                Some(queued)
            }
        } else if self.auto_alternate && self.participants.len() >= 2 {
            self.pick_next_after(&speaker.character_id)
        } else {
            None
        }?;

        self.remaining_rounds = self.remaining_rounds.saturating_sub(1);
        self.rounds_taken = self.rounds_taken.saturating_add(1);
        let is_final_round = self.remaining_rounds == 0 || self.rounds_taken >= max_rounds;

        let other_names: Vec<String> = self
            .participants
            .iter()
            .filter(|p| p.character_id != next_speaker.character_id)
            .map(|p| format!("{} (@{})", p.display_name, p.slug))
            .collect();

        let continue_rule = self.continue_rule();
        let style_instructions = match (self.drama_mode, self.auto_alternate, is_final_round) {
            (true, _, true) => String::from(
                "- DRAMA / VISUAL NOVEL MODE IS ACTIVE: Reply in ONLY 1 to 2 short, punchy spoken sentences (under 35 words max)!\n\
                - STRICTLY FORBIDDEN: NO bullet points, NO numbered lists, NO markdown headers, NO multi-paragraph essays, and NO routine tool calls!\n\
                - FINAL TURN (TURN LIMIT REACHED): Deliver a punchy closing line that wraps up the scene for the user — do NOT ask another follow-up question to continue the loop!",
            ),
            (true, _, false) => String::from(
                "- DRAMA / VISUAL NOVEL MODE IS ACTIVE: Reply in ONLY 1 to 2 short, punchy spoken sentences (under 35 words max)!\n\
                - STRICTLY FORBIDDEN: NO bullet points, NO numbered lists, NO markdown headers, NO multi-paragraph essays, and NO routine tool calls!\n\
                - Speak like a live anime / visual novel character reacting directly to what was just said, and end with a quick hook or reaction to the other character (or append `[YIELD_TO_USER]` if the scene has concluded)!",
            ),
            (false, false, true) => String::from(
                "- Complete the requested task or assistance in your character's voice using your tools if needed (such as `generate_image`), present the result directly to the user, and conclude without starting a back-and-forth loop.\n\
                - Do NOT re-run system inspection commands that were already executed in the previous turn unless checking a brand-new fact.\n\
                - Do NOT ask another character a follow-up question to continue the loop!",
            ),
            (false, true, true) => String::from(
                "- Challenge, agree, banter, or build on the previous speaker's specific points from your own technical perspective and personality.\n\
                - Do NOT re-run system inspection commands that were already executed in the previous turn unless checking a brand-new fact.\n\
                - FINAL TURN (TURN LIMIT REACHED): Deliver your concluding take and wrap up the discussion for the user — do NOT ask another follow-up question to continue the loop!",
            ),
            (false, _, false) => {
                format!(
                    "- Challenge, agree, banter, or build on the previous speaker's specific points from your own technical perspective and personality.\n\
                - Do NOT re-run system inspection commands that were already executed in the previous turn unless checking a brand-new fact.\n\
                - {continue_rule}"
                )
            }
        };

        let leave_rule = if next_speaker.is_guest && self.auto_alternate {
            format!("\n- {LEAVE_CHAT_RULE}")
        } else {
            String::new()
        };

        let round_badge = if !self.auto_alternate && max_rounds == 1 {
            "[COLLABORATIVE HANDOFF — 1 Turn]".to_string()
        } else if is_final_round {
            format!(
                "[ROUNDTABLE TURN — Round {}/{} (FINAL TURN — LIMIT REACHED)]",
                self.rounds_taken, max_rounds
            )
        } else {
            format!(
                "[ROUNDTABLE TURN — Round {}/{}]",
                self.rounds_taken, max_rounds
            )
        };

        let prompt = format!(
            "{}\n\
            **{}** (`@{}`) just spoke in the overlay conversation (see their latest message in history).\n\
            Other participants in this conversation: {}.\n\
            Original Topic / Context: {}\n\
            INSTRUCTIONS FOR YOUR TURN:\n\
            - Speak ONLY as **{}** (`@{}`) in your own distinct personality and technical role — NEVER write lines for other characters, NEVER prefix your reply with `[Character ... said]:`, and do NOT call `invite_character` for participants already in the room.\n\
            - Respond directly to **{}** (`@{}`) and the user (use inline code or ` ```text ` blocks for example commands unless executing a command right now).\n\
            {}{}",
            round_badge,
            speaker.display_name,
            speaker.slug,
            if other_names.is_empty() {
                "Host".to_string()
            } else {
                other_names.join(", ")
            },
            if self.topic.is_empty() {
                "General discussion"
            } else {
                &self.topic
            },
            next_speaker.display_name,
            next_speaker.slug,
            speaker.display_name,
            speaker.slug,
            style_instructions,
            leave_rule,
        );

        Some((next_speaker, prompt))
    }

    fn pick_next_after(&self, current_character_id: &str) -> Option<SpeakerIdentity> {
        if self.participants.len() < 2 {
            return None;
        }
        let idx = self
            .participants
            .iter()
            .position(|p| p.character_id == current_character_id)
            .unwrap_or(0);
        let next_idx = (idx + 1) % self.participants.len();
        let candidate = &self.participants[next_idx];
        if candidate.character_id == current_character_id {
            None
        } else {
            Some(candidate.clone())
        }
    }
}

/// Loads the character catalog from `CHARACTER_CACHE`, falling back to disk if the cache is empty.
pub fn get_active_catalog() -> Vec<CharacterInfo> {
    let cached = CHARACTER_CACHE.load();
    if !cached.is_empty() {
        return (**cached).clone();
    }
    boxxy_claw_protocol::character_loader::load_characters().unwrap_or_default()
}

/// Formats a character slug like `"niko-una"` or `"levi-kujo"` into `"Niko Una"` / `"Levi Kujo"`,
/// matching `boxxy_claw_ui`'s header rendering.
#[must_use]
pub fn format_character_title(slug_or_name: &str) -> String {
    slug_or_name
        .split(['-', ' '])
        .filter(|w| !w.is_empty())
        .map(|word| {
            let mut c = word.chars();
            match c.next() {
                None => String::new(),
                Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
            }
        })
        .collect::<Vec<String>>()
        .join(" ")
}

/// Builds a `SpeakerIdentity` from a `CharacterInfo`, checking `CLAIMS_CACHE` for an active swarm pane.
pub fn speaker_from_info(
    info: &CharacterInfo,
    host_character_id: &str,
    host_pane_id: &str,
) -> SpeakerIdentity {
    let claims = CLAIMS_CACHE.load();
    let home_pane_id = claims
        .iter()
        .find(|c| {
            c.character_id == info.config.id
                && c.holder_kind == HolderKind::Pane
                && c.holder_id != host_pane_id
        })
        .map(|c| c.holder_id.clone());

    let from_slug = format_character_title(&info.config.name);
    let from_disp = format_character_title(&info.config.display_name);
    let is_slug_prefix = from_slug.len() > from_disp.len()
        && from_slug
            .get(..from_disp.len())
            .is_some_and(|prefix| prefix.eq_ignore_ascii_case(&from_disp))
        && from_slug.as_bytes().get(from_disp.len()) == Some(&b' ');
    let display_name = if from_disp.is_empty() || is_slug_prefix {
        from_slug
    } else {
        from_disp
    };

    SpeakerIdentity {
        character_id: info.config.id.clone(),
        display_name,
        slug: info.config.name.clone(),
        is_guest: info.config.id != host_character_id,
        home_pane_id,
    }
}

/// Resolves the canonical `SpeakerIdentity` for a pane's Host character from `catalog`
/// (falling back to `fallback_name` for transient workers or `/incognito`).
#[must_use]
pub fn resolve_host_speaker(
    character_id: &str,
    fallback_name: &str,
    catalog: &[CharacterInfo],
) -> SpeakerIdentity {
    if !character_id.is_empty()
        && let Some(info) = catalog.iter().find(|c| c.config.id == character_id)
    {
        let mut spk = speaker_from_info(info, character_id, "");
        spk.is_guest = false;
        spk.home_pane_id = None;
        return spk;
    }

    let slug = fallback_name.to_lowercase().replace(' ', "-");
    SpeakerIdentity {
        character_id: character_id.to_string(),
        display_name: fallback_name.to_string(),
        slug,
        is_guest: false,
        home_pane_id: None,
    }
}

/// Resolves a character token (slug like `levi-kujo`, first name like `levi`, display name,
/// UUID, or active swarm petname) into a `SpeakerIdentity`.
/// Supports both `:character` (primary) and `@character` (fallback, ignoring file paths).
pub fn resolve_speaker_token(
    token: &str,
    host_character_id: &str,
    host_pane_id: &str,
    catalog: &[CharacterInfo],
) -> Option<SpeakerIdentity> {
    let stripped_prefix = token
        .trim()
        .trim_start_matches(['@', ':'])
        .trim_end_matches([',', ';', '!', '?', '.', ')', ']', '}']);

    // Never treat file paths (`@src/levi.rs`, `@crates/kuro/mod.rs`, `@file#10-20`) as character mentions
    if stripped_prefix.contains(['/', '.', '#', ':']) {
        return None;
    }

    let cleaned =
        stripped_prefix.trim_matches(|c: char| !c.is_alphanumeric() && c != '-' && c != '_');
    if cleaned.is_empty() {
        return None;
    }

    // 1. Check exact ID, slug (`config.name`), or `display_name`
    if let Some(info) = catalog.iter().find(|c| {
        c.config.id.eq_ignore_ascii_case(cleaned)
            || c.config.name.eq_ignore_ascii_case(cleaned)
            || c.config.display_name.eq_ignore_ascii_case(cleaned)
    }) {
        return Some(speaker_from_info(info, host_character_id, host_pane_id));
    }

    // 2. Check first-name prefix match (e.g. `@levi` -> `levi-kujo`, `@niko` -> `niko-una`)
    if cleaned.len() >= 2
        && let Some(info) = catalog.iter().find(|c| {
            let first_slug = c.config.name.split('-').next().unwrap_or_default();
            let first_disp = c
                .config
                .display_name
                .split_whitespace()
                .next()
                .unwrap_or_default();
            first_slug.eq_ignore_ascii_case(cleaned) || first_disp.eq_ignore_ascii_case(cleaned)
        })
    {
        return Some(speaker_from_info(info, host_character_id, host_pane_id));
    }

    // 3. Check active swarm petname in `CLAIMS_CACHE`
    let claims = CLAIMS_CACHE.load();
    if let Some(claim) = claims
        .iter()
        .find(|cl| cl.petname.eq_ignore_ascii_case(cleaned))
        && let Some(info) = catalog.iter().find(|c| c.config.id == claim.character_id)
    {
        return Some(speaker_from_info(info, host_character_id, host_pane_id));
    }

    None
}

/// Extracts all `:<character>` (or non-file `@<character>`) mentions from a text string in order of appearance.
#[must_use]
pub fn extract_mentioned_characters(
    text: &str,
    host_pane_id: &str,
    catalog: &[CharacterInfo],
) -> Vec<SpeakerIdentity> {
    let mut results = Vec::new();
    for word in text.split_whitespace() {
        if let Some(rest) = word.strip_prefix(':').or_else(|| word.strip_prefix('@')) {
            let trimmed_punct = rest.trim_end_matches([',', ';', '!', '?', '.', ')', ']', '}']);
            if trimmed_punct.contains(['/', '.', '#', ':']) {
                continue;
            }
            let candidate = trimmed_punct
                .trim_end_matches(|c: char| !c.is_alphanumeric() && c != '-' && c != '_');
            if !candidate.is_empty()
                && let Some(spk) = resolve_speaker_token(candidate, "", host_pane_id, catalog)
                && !results
                    .iter()
                    .any(|r: &SpeakerIdentity| r.character_id == spk.character_id)
            {
                results.push(spk);
            }
        }
    }
    results
}

/// Parses a user message to determine whether it triggers `/stop`, `/debate`, or `@character` roundtable chat.
#[must_use]
pub fn parse_user_roundtable_intent(
    raw_input: &str,
    host: &SpeakerIdentity,
    roundtable_active: bool,
    catalog: &[CharacterInfo],
) -> UserRoundtableIntent {
    let trimmed = raw_input.trim();
    if trimmed.is_empty() {
        return UserRoundtableIntent::None;
    }

    let lower = trimmed.to_ascii_lowercase();

    // 1. Explicit `/stop` command or natural stop command while a roundtable is active
    if lower == "/stop" {
        return UserRoundtableIntent::Stop { is_slash: true };
    }
    if roundtable_active
        && matches!(
            lower.trim_end_matches(['!', '.']),
            "stop"
                | "stop debate"
                | "stop chatting"
                | "stop talking"
                | "enough"
                | "pause"
                | "quiet"
        )
    {
        return UserRoundtableIntent::Stop { is_slash: false };
    }

    // 2. `/drama` command: `/drama` (toggle) or `/drama [@char1] [@char2] [topic]`
    if lower == "/drama" || lower.starts_with("/drama ") {
        let rest = trimmed.get("/drama".len()..).unwrap_or("").trim();
        if rest.is_empty() {
            return UserRoundtableIntent::ToggleDrama;
        }

        let mut guests = Vec::new();
        let mut topic_words = Vec::new();

        for word in rest.split_whitespace() {
            if word.starts_with(['@', ':'])
                && let Some(mut spk) = resolve_speaker_token(word, &host.character_id, "", catalog)
            {
                spk.is_guest = spk.character_id != host.character_id;
                if spk.character_id != host.character_id
                    && !guests
                        .iter()
                        .any(|g: &SpeakerIdentity| g.character_id == spk.character_id)
                {
                    guests.push(spk);
                }
                continue;
            }
            topic_words.push(word);
        }

        let custom_topic = (!topic_words.is_empty()).then(|| topic_words.join(" "));
        let topic = custom_topic.clone().unwrap_or_else(|| {
            "Start a lively, dramatic in-character visual-novel banter scene together!".to_string()
        });

        return UserRoundtableIntent::Drama {
            guests,
            topic,
            custom_topic,
        };
    }

    // 3. `/debate` command: `/debate [@char1] [@char2] <topic>`
    if lower == "/debate" || lower.starts_with("/debate ") {
        let rest = trimmed.get("/debate".len()..).unwrap_or("").trim();
        let mut guests = Vec::new();
        let mut topic_words = Vec::new();

        for word in rest.split_whitespace() {
            if word.starts_with(['@', ':'])
                && let Some(mut spk) = resolve_speaker_token(word, &host.character_id, "", catalog)
            {
                spk.is_guest = spk.character_id != host.character_id;
                if spk.character_id != host.character_id
                    && !guests
                        .iter()
                        .any(|g: &SpeakerIdentity| g.character_id == spk.character_id)
                {
                    guests.push(spk);
                }
                continue;
            }
            topic_words.push(word);
        }

        // If the user didn't explicitly `@mention` a guest in `/debate <topic>`,
        // check if the first word of `<topic>` is a character name (e.g. `/debate levi rust vs c`),
        // otherwise pick the first other character in the catalog.
        if guests.is_empty()
            && !topic_words.is_empty()
            && let Some(mut spk) =
                resolve_speaker_token(topic_words[0], &host.character_id, "", catalog)
            && spk.character_id != host.character_id
        {
            spk.is_guest = true;
            guests.push(spk);
            topic_words.remove(0);
        }

        if guests.is_empty()
            && let Some(other) = catalog.iter().find(|c| c.config.id != host.character_id)
        {
            guests.push(speaker_from_info(other, &host.character_id, ""));
        }

        let custom_topic = (!topic_words.is_empty()).then(|| topic_words.join(" "));
        let topic = custom_topic.clone().unwrap_or_else(|| {
            "Have a lively in-character conversation and debate about the current terminal workspace and your favorite engineering approaches.".to_string()
        });

        if !guests.is_empty() {
            return UserRoundtableIntent::Debate {
                guests,
                topic,
                custom_topic,
            };
        }
    }

    // 3. Check for `@character` mentions anywhere in the user message (outside fenced code blocks)
    let unfenced = strip_code_blocks(trimmed);
    let mut mentioned = Vec::new();
    for mut spk in extract_mentioned_characters(&unfenced, "", catalog) {
        spk.is_guest = spk.character_id != host.character_id;
        mentioned.push(spk);
    }

    let has_guest = mentioned.iter().any(|m| m.is_guest);
    if has_guest {
        // Detect if the user wants a multi-turn back-and-forth (e.g. mentioned multiple characters,
        // or didn't just start the message with `:guest` / `@guest`, or used conversational keywords like
        // "talk", "chat", "debate", "discuss", "argue", "with :", "with @", etc.)
        let starts_with_mention = trimmed.starts_with(['@', ':']);
        let wants_multi_turn = mentioned.len() >= 2
            || !starts_with_mention
            || lower.contains("debate")
            || lower.contains("each other")
            || lower.contains("discuss")
            || lower.contains("talk")
            || lower.contains("chat")
            || lower.contains("argue")
            || lower.contains("with :")
            || lower.contains("with @");

        return UserRoundtableIntent::Mention {
            mentioned,
            multi_turn: wants_multi_turn,
            prompt: trimmed.to_string(),
        };
    }

    UserRoundtableIntent::None
}

fn strip_code_blocks(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut active_fence_ticks: Option<usize> = None;
    for line in s.lines() {
        let trimmed_end = line.trim_end_matches('\r');
        if let Some(fence_len) = active_fence_ticks {
            let trimmed = trimmed_end.trim();
            let ticks = trimmed.bytes().take_while(|&b| b == b'`').count();
            if ticks >= fence_len && trimmed.len() == ticks {
                active_fence_ticks = None;
            }
            continue;
        }
        let trimmed_start = trimmed_end.trim_start();
        let ticks = trimmed_start.bytes().take_while(|&b| b == b'`').count();
        if ticks >= 3 {
            active_fence_ticks = Some(ticks);
            continue;
        }
        out.push_str(line);
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use boxxy_claw_protocol::characters::CharacterConfig;

    fn sample_catalog() -> Vec<CharacterInfo> {
        vec![
            CharacterInfo::new(
                CharacterConfig {
                    id: "id-niko".to_string(),
                    name: "niko-una".to_string(),
                    display_name: "Niko Una".to_string(),
                    color: "#ff6699".to_string(),
                    duties: "Rust engineer".to_string(),
                    personality: "Energetic".to_string(),
                    greetings: Vec::new(),
                },
                true,
            ),
            CharacterInfo::new(
                CharacterConfig {
                    id: "id-levi".to_string(),
                    name: "levi-kujo".to_string(),
                    display_name: "Levi Kujo".to_string(),
                    color: "#3399ff".to_string(),
                    duties: "Systems architect".to_string(),
                    personality: "Calm and analytical".to_string(),
                    greetings: Vec::new(),
                },
                true,
            ),
            CharacterInfo::new(
                CharacterConfig {
                    id: "id-kuro".to_string(),
                    name: "kuro".to_string(),
                    display_name: "Kuro".to_string(),
                    color: "#9966ff".to_string(),
                    duties: "Security specialist".to_string(),
                    personality: "Dry wit".to_string(),
                    greetings: Vec::new(),
                },
                true,
            ),
        ]
    }

    fn host_niko() -> SpeakerIdentity {
        SpeakerIdentity {
            character_id: "id-niko".to_string(),
            display_name: "Niko Una".to_string(),
            slug: "niko-una".to_string(),
            is_guest: false,
            home_pane_id: None,
        }
    }

    #[test]
    fn resolves_by_slug_first_name_and_display_name() {
        let cat = sample_catalog();
        let s1 = resolve_speaker_token("@levi-kujo", "id-niko", "pane-1", &cat).unwrap();
        assert_eq!(s1.character_id, "id-levi");
        assert!(s1.is_guest);

        let s2 = resolve_speaker_token("levi", "id-niko", "pane-1", &cat).unwrap();
        assert_eq!(s2.character_id, "id-levi");

        let s3 = resolve_speaker_token("@kuro,", "id-niko", "pane-1", &cat).unwrap();
        assert_eq!(s3.character_id, "id-kuro");

        // `resolve_host_speaker` expands short first-name `display_name` (`"niko"` -> `"Niko Una"`)
        // while preserving distinct multi-word `display_name`s on custom characters.
        let mut custom_cat = cat;
        custom_cat[0].config.display_name = "niko".to_string();
        let resolved_niko = resolve_host_speaker("id-niko", "niko", &custom_cat);
        assert_eq!(resolved_niko.display_name, "Niko Una");
        assert_eq!(resolved_niko.slug, "niko-una");

        custom_cat.push(CharacterInfo::new(
            CharacterConfig {
                id: "id-custom".to_string(),
                name: "nyx".to_string(),
                display_name: "Lady Nyx".to_string(),
                color: "#22aacc".to_string(),
                duties: "Archivist".to_string(),
                personality: "Calm".to_string(),
                greetings: Vec::new(),
            },
            false,
        ));
        let resolved_custom = resolve_host_speaker("id-custom", "nyx", &custom_cat);
        assert_eq!(resolved_custom.display_name, "Lady Nyx");
        assert_eq!(resolved_custom.slug, "nyx");
    }

    #[test]
    fn parses_debate_and_mention_intents() {
        let cat = sample_catalog();
        let host = host_niko();

        let intent =
            parse_user_roundtable_intent("/debate @levi-kujo Rust vs C++", &host, false, &cat);
        assert_eq!(
            intent,
            UserRoundtableIntent::Debate {
                guests: vec![SpeakerIdentity {
                    character_id: "id-levi".to_string(),
                    display_name: "Levi Kujo".to_string(),
                    slug: "levi-kujo".to_string(),
                    is_guest: true,
                    home_pane_id: None,
                }],
                topic: "Rust vs C++".to_string(),
                custom_topic: Some("Rust vs C++".to_string()),
            }
        );

        // `/debate <topic>` without explicit @mention picks first non-host character
        let auto_intent =
            parse_user_roundtable_intent("/debate async vs threads", &host, false, &cat);
        if let UserRoundtableIntent::Debate {
            guests,
            topic,
            custom_topic,
        } = auto_intent
        {
            assert_eq!(guests.len(), 1);
            assert_eq!(guests[0].character_id, "id-levi");
            assert_eq!(topic, "async vs threads");
            assert_eq!(custom_topic.as_deref(), Some("async vs threads"));
        } else {
            panic!("Expected Debate intent");
        }

        // `/debate` with no custom topic keeps `custom_topic: None`
        let default_debate = parse_user_roundtable_intent("/debate :levi-kujo", &host, false, &cat);
        if let UserRoundtableIntent::Debate { custom_topic, .. } = default_debate {
            assert_eq!(custom_topic, None);
        } else {
            panic!("Expected Debate intent");
        }

        // `@levi` mention
        let mention =
            parse_user_roundtable_intent("@levi what do you think of this?", &host, false, &cat);
        if let UserRoundtableIntent::Mention {
            mentioned,
            multi_turn,
            ..
        } = mention
        {
            assert_eq!(mentioned.len(), 1);
            assert_eq!(mentioned[0].character_id, "id-levi");
            assert!(!multi_turn);
        } else {
            panic!("Expected Mention intent");
        }

        // Stop detection: natural vs `/stop` slash command
        let stop = parse_user_roundtable_intent("stop", &host, true, &cat);
        assert_eq!(stop, UserRoundtableIntent::Stop { is_slash: false });
        let slash_stop = parse_user_roundtable_intent("/stop", &host, false, &cat);
        assert_eq!(slash_stop, UserRoundtableIntent::Stop { is_slash: true });

        // `/drama` with no arguments toggles drama mode
        let toggle = parse_user_roundtable_intent("/drama", &host, false, &cat);
        assert_eq!(toggle, UserRoundtableIntent::ToggleDrama);

        // `/drama @levi-kujo` starts Drama mode with Levi
        let drama =
            parse_user_roundtable_intent("/drama @levi-kujo cursed kernel", &host, false, &cat);
        if let UserRoundtableIntent::Drama {
            guests,
            topic,
            custom_topic,
        } = drama
        {
            assert_eq!(guests.len(), 1);
            assert_eq!(guests[0].character_id, "id-levi");
            assert_eq!(topic, "cursed kernel");
            assert_eq!(custom_topic.as_deref(), Some("cursed kernel"));
        } else {
            panic!("Expected Drama intent");
        }

        // `/drama <prompt>` without `@character` stays single-character (no auto-picked guest)
        let solo_drama = parse_user_roundtable_intent("/drama hello Rikka!", &host, false, &cat);
        if let UserRoundtableIntent::Drama {
            guests,
            topic,
            custom_topic,
        } = solo_drama
        {
            assert!(guests.is_empty());
            assert_eq!(topic, "hello Rikka!");
            assert_eq!(custom_topic.as_deref(), Some("hello Rikka!"));
        } else {
            panic!("Expected single-character Drama intent");
        }

        // `:levi` primary colon mention syntax
        let colon_mention = parse_user_roundtable_intent(
            ":levi check @src/levi.rs and tell me what you think",
            &host,
            false,
            &cat,
        );
        if let UserRoundtableIntent::Mention {
            mentioned,
            multi_turn,
            ..
        } = colon_mention
        {
            assert_eq!(mentioned.len(), 1);
            assert_eq!(mentioned[0].character_id, "id-levi");
            assert!(!multi_turn);
        } else {
            panic!("Expected Mention intent for :levi");
        }

        // File mentions (`@src/levi.rs`, `@kuro.toml`) must NOT trigger character roundtable
        let file_only = parse_user_roundtable_intent(
            "refactor @src/levi.rs and @kuro.toml#10-20",
            &host,
            false,
            &cat,
        );
        assert_eq!(file_only, UserRoundtableIntent::None);
    }

    #[test]
    fn roundtable_enforces_20_round_guard_and_yield_marker() {
        let cat = sample_catalog();
        let host = host_niko();
        let levi = resolve_speaker_token("levi", "id-niko", "pane-1", &cat).unwrap();

        let mut rt = RoundtableState::default();
        rt.start_debate(
            host.clone(),
            vec![levi.clone()],
            "Tokio vs async-std".into(),
        );
        assert_eq!(rt.remaining_rounds, MAX_ROUNDTABLE_ROUNDS);

        // Pop initial speaker (Host: Niko)
        let first = rt.speaker_queue.pop_front().unwrap();
        assert_eq!(first.character_id, "id-niko");

        // Simulate 20 back-and-forth rounds
        let mut current = first;
        let mut count = 0;
        while let Some((next, _prompt)) = rt.on_turn_completed(
            &current,
            "I disagree with your point!",
            false,
            "pane-1",
            &cat,
        ) {
            assert_ne!(next.character_id, current.character_id);
            current = next;
            count += 1;
        }
        assert_eq!(count, MAX_ROUNDTABLE_ROUNDS as usize);
        assert_eq!(rt.remaining_rounds, 0);

        // Yield marker stops immediately
        rt.start_debate(host.clone(), vec![levi.clone()], "Test yield".into());
        let first = rt.speaker_queue.pop_front().unwrap();
        let next = rt.on_turn_completed(
            &first,
            "We agree on this. [YIELD_TO_USER]",
            false,
            "pane-1",
            &cat,
        );
        assert!(next.is_none());
        assert_eq!(rt.remaining_rounds, 0);

        // Custom turn limit (e.g. 4 turns) is strictly respected even when characters
        // @mention each other in every single reply or attempt to call invite_guest.
        rt.start_debate(host.clone(), vec![levi.clone()], "Memory models".into());
        rt.sync_max_rounds(4);
        assert_eq!(rt.remaining_rounds, 4);
        let mut current = rt.speaker_queue.pop_front().unwrap();
        let mut count = 0;
        let mut last_prompt = String::new();
        while let Some((next, prompt)) = rt.on_turn_completed(
            &current,
            "What do you think @niko-una @levi-kujo?",
            false,
            "pane-1",
            &cat,
        ) {
            current = next;
            count += 1;
            last_prompt = prompt;
        }
        assert_eq!(count, 4);
        assert_eq!(rt.remaining_rounds, 0);
        assert!(last_prompt.contains("FINAL TURN — LIMIT REACHED"));
        assert!(
            !rt.invite_guest(
                host.clone(),
                levi.clone(),
                "Try to keep talking".into(),
                true
            ),
            "invite_guest must be rejected once turn limit is reached"
        );

        // Prompt-level turn request ("for 3 turns") is respected and capped by configured max
        rt.start_debate(
            host.clone(),
            vec![levi.clone()],
            "Debate for 3 turns about allocators".into(),
        );
        assert_eq!(rt.max_rounds, 3);
        assert_eq!(rt.remaining_rounds, 3);

        // One-shot collaborative handoff (`debate: false`) executes exactly 1 guest turn
        // and finishes cleanly without ping-ponging even if the guest @mentions the host.
        let mut single_rt = RoundtableState::default();
        assert!(single_rt.invite_guest(
            host.clone(),
            levi,
            "Generate a geometric blue cube".into(),
            false,
        ));
        assert!(!single_rt.auto_alternate);
        assert_eq!(single_rt.max_rounds, 1);
        assert_eq!(single_rt.remaining_rounds, 1);

        let (guest_turn, guest_prompt) = single_rt
            .on_turn_completed(
                &host,
                "Hey @levi-kujo, could you generate that geometric blue cube?",
                false,
                "pane-1",
                &cat,
            )
            .expect("invited guest should take 1 turn");
        assert_eq!(guest_turn.character_id, "id-levi");
        assert!(guest_prompt.contains("[COLLABORATIVE HANDOFF — 1 Turn]"));
        assert!(guest_prompt.contains("generate_image"));
        assert_eq!(single_rt.remaining_rounds, 0);
        assert_eq!(single_rt.rounds_taken, 1);

        // Even if the guest mentions `@niko-una` in its reply, no further turn is scheduled!
        let after_guest = single_rt.on_turn_completed(
            &guest_turn,
            "Here is the image you asked for, @niko-una!\n\n![cube](/tmp/synthetic/cube.png)",
            false,
            "pane-1",
            &cat,
        );
        assert!(after_guest.is_none());
    }

    #[test]
    fn only_debates_and_drama_push_characters_to_go_on() {
        let cat = sample_catalog();
        let host = host_niko();
        let levi = resolve_speaker_token("levi", "id-niko", "pane-1", &cat).unwrap();
        let kuro = resolve_speaker_token("kuro", "id-niko", "pane-1", &cat).unwrap();
        let handoff = |rt: &mut RoundtableState, speaker: &SpeakerIdentity| {
            rt.on_turn_completed(speaker, "Hello.", false, "pane-1", &cat)
                .expect("next speaker")
                .1
        };
        let push = "so the conversation continues naturally";

        // In an ordinary chat everyone who was greeted answers, and the last one may stop.
        let mut rt = RoundtableState::default();
        rt.start_mention_turn(
            host.clone(),
            vec![levi.clone(), kuro],
            true,
            "hello :levi and :kuro".into(),
        );
        rt.speaker_queue.pop_front();
        assert!(rt.continue_rule().contains("`@levi-kujo`, `@kuro`"));
        let first = handoff(&mut rt, &host);
        assert!(first.contains("Next to answer the user: `@kuro`"));
        let last = handoff(&mut rt, &levi);
        assert!(last.contains("Go on only if you have something new to add"));
        assert!(!first.contains(push) && !last.contains(push));

        rt.start_debate(host.clone(), vec![levi.clone()], "Tabs or spaces".into());
        rt.speaker_queue.pop_front();
        assert!(handoff(&mut rt, &host).contains(push));

        // A later mention is an ordinary chat again, unless Drama Mode is on.
        rt.start_mention_turn(host, vec![levi], true, "hello :levi".into());
        rt.speaker_queue.pop_front();
        assert!(!rt.continue_rule().contains(push));
        rt.drama_mode = true;
        assert!(rt.continue_rule().contains(push));
    }

    #[test]
    fn a_guest_that_leaves_stays_away_until_invited_again() {
        let cat = sample_catalog();
        let host = host_niko();
        let levi = resolve_speaker_token("levi", "id-niko", "pane-1", &cat).unwrap();
        let kuro = resolve_speaker_token("kuro", "id-niko", "pane-1", &cat).unwrap();
        let bye = "Goodbye, @niko-una. [LEAVE_CHAT]";
        assert_eq!(strip_chat_markers(bye), "Goodbye, @niko-una.");

        // With another guest in the room the conversation goes on without the one who left.
        let mut rt = RoundtableState::default();
        rt.start_debate(host.clone(), vec![levi.clone(), kuro], "Editors".into());
        rt.speaker_queue.pop_front();
        rt.speaker_queue.pop_front();
        assert!(rt.leave_if_requested(&levi, bye));
        assert_eq!(rt.participants.len(), 2);
        assert!(
            rt.on_turn_completed(&levi, bye, false, "pane-1", &cat)
                .is_some_and(|(next, _)| next.character_id != "id-levi")
        );

        // The last guest leaving ends it, even when it is addressed directly and mentions the host.
        let mut rt = RoundtableState::default();
        rt.start_mention_turn(host.clone(), vec![levi.clone()], false, ":levi bye".into());
        rt.speaker_queue.pop_front();
        assert!(!rt.leave_if_requested(&host, bye), "the host cannot leave");
        assert!(rt.leave_if_requested(&levi, bye));
        assert!(
            rt.on_turn_completed(&levi, bye, false, "pane-1", &cat)
                .is_none()
        );

        // The host talking about the guest later does not bring it back.
        rt.clear();
        assert!(
            rt.on_turn_completed(&host, "I miss @levi-kujo.", false, "pane-1", &cat)
                .is_none()
        );
        assert!(rt.participants.is_empty());

        // The user or the host's `invite_character` does.
        assert!(rt.invite_guest(host, levi, "Come back".into(), true));
        assert!(rt.departed.is_empty());
        assert!(rt.participants.iter().any(|p| p.character_id == "id-levi"));
    }
}
