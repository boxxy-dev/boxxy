//! How the `/` commands look in the completion list.

use boxxy_claw_protocol::SlashCommand;
use boxxy_core_widgets::AutocompleteItem;

/// What decides the wording of a command and whether it can run.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "independent switches")]
pub struct CommandContext {
    pub has_session: bool,
    pub incognito: bool,
    pub sleeping: bool,
    pub pinned: bool,
    pub web_search: bool,
    /// Whether the settings allow web search at all.
    pub web_search_available: bool,
    pub vibe: bool,
    /// A side question is being answered.
    pub btw_busy: bool,
    pub shows_code: bool,
}

impl CommandContext {
    #[must_use]
    pub const fn describe(&self, command: SlashCommand) -> &'static str {
        match command {
            SlashCommand::Btw if self.btw_busy => "Side question already in progress…",
            SlashCommand::Btw => "Ask a quick side question without adding to chat",
            SlashCommand::Incognito => "Start a private, context-free chat (nothing saved)",
            SlashCommand::Resume => "Resume a past conversation",
            SlashCommand::Debate => "Start a multi-character debate or chat",
            SlashCommand::Drama => "Toggle Visual Novel mode (1-sentence dialogue + typewriter)",
            SlashCommand::Stop => "Stop an ongoing multi-character debate",
            SlashCommand::Undo => "Revert file edits from the last turn",
            SlashCommand::Models => "Switch model",
            SlashCommand::Store => "Browse community characters and themes in Boxxy Store",
            SlashCommand::Vibe if self.vibe => "Disable Vibe Mode",
            SlashCommand::Vibe => "Enable Vibe Mode (auto-run safe tasks)",
            SlashCommand::Sleep if self.sleeping => "Wake character from sleep",
            SlashCommand::Sleep => "Put character to sleep",
            SlashCommand::Pin if self.pinned => "Unpin conversation",
            SlashCommand::Pin => "Pin conversation",
            SlashCommand::Web if self.web_search => "Disable web search",
            SlashCommand::Web => "Enable web search",
            SlashCommand::Code if self.shows_code => "Collapse code and diff blocks into trace",
            SlashCommand::Code => "Always expand code and diff blocks inline",
            SlashCommand::Clear => "Clear conversation history",
            SlashCommand::Exit => "Withdraw character from terminal",
        }
    }

    /// Whether the command would do anything now.
    #[must_use]
    pub const fn allows(&self, command: SlashCommand) -> bool {
        match command {
            SlashCommand::Btw => !self.btw_busy,
            SlashCommand::Incognito => !self.has_session,
            SlashCommand::Resume
            | SlashCommand::Debate
            | SlashCommand::Drama
            | SlashCommand::Vibe => !self.incognito,
            SlashCommand::Stop | SlashCommand::Undo | SlashCommand::Sleep | SlashCommand::Pin => {
                self.has_session && !self.incognito
            }
            SlashCommand::Web => self.web_search_available && !self.incognito,
            SlashCommand::Clear | SlashCommand::Exit => self.has_session,
            SlashCommand::Models | SlashCommand::Store | SlashCommand::Code => true,
        }
    }
}

/// The commands whose name contains `query`.
pub(super) fn command_items(ctx: &CommandContext, query: &str) -> Vec<AutocompleteItem> {
    let query = query.to_lowercase();
    SlashCommand::ALL
        .into_iter()
        .filter(|cmd| {
            cmd.name().contains(&query) || *cmd == SlashCommand::Code && "diffs".contains(&query)
        })
        .map(|cmd| {
            let typed = format!("/{}", cmd.name());
            // These go on to pick an argument.
            let insert = match cmd {
                SlashCommand::Resume | SlashCommand::Debate => format!("{typed} "),
                _ => typed.clone(),
            };
            AutocompleteItem::new(typed.clone(), typed, insert)
                .detail(ctx.describe(cmd))
                .disabled(!ctx.allows(cmd))
        })
        .collect()
}
