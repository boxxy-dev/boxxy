//! `boxxy-claw-widget`: Native Rune slide-down `TerminalOverlay`, `CharacterPicker`,
//! `ClawIndicator`, `MsgBar` (`Mark::Pill` inline attachments + 6 autocomplete providers),
//! and `/btw` ephemeral side-channel dialog.

#![forbid(unsafe_code)]

pub mod btw;
pub mod character_picker;
pub mod claw_indicator;
mod folder_offer;
pub mod msgbar;
pub mod overlay;
pub mod proposal;
pub mod recent_conversations;
pub mod state;
pub mod tips;
pub mod vibe_prompt;

#[cfg(test)]
mod tests;

pub use btw::{
    AskField, BtwAction, BtwAgent, BtwEffect, BtwExchange, BtwPage, BtwState, BtwStatus,
    PriorExchange, ask_completions_key, ask_field_key, btw_button_view, btw_dialog_view,
};
pub use character_picker::{
    CardModel, CharacterCardModel, CharacterPickerAction, CharacterPickerState, ModelsLink,
    character_picker_view,
};
pub use claw_indicator::{ClawIndicatorState, IndicatorAction, claw_thinking_pill_view};
pub use msgbar::{
    KeyOutcome, MsgBarAction, MsgBarState, PasteOutcome,
    attachment::{
        Attachment, AttachmentContent, AttachmentKind, AttachmentManager, AttachmentPayload,
        MAX_ATTACHMENTS_PER_MESSAGE, MAX_SINGLE_ATTACHMENT_BYTES, MAX_TEXT_SNIPPET_BYTES,
        MAX_TOTAL_ATTACHMENT_BYTES, detect_image_mime,
        ingest::{IngestBatch, IngestItem, IngestRequest, IngestSource, TEXT_EXTENSIONS},
    },
    autocomplete::{
        CompletionCharacter, CompletionContext, CompletionSource, ResumeSessionSummary,
        completion_source, resolve_completions,
    },
    composer::{
        AskEvent, ClawInput, ClawInputBinding, ClawInputHost, ComposerBinding, ComposerDraft,
        ComposerEvent, ComposerOp, ComposerSubmission,
    },
    file_index::{FileQuery, WorkspaceEntry},
    history::{HistoryEntry, MsgHistory},
    slash::CommandContext,
    view::{completions_key, composer_field_key, compute_mention_spans, msgbar_view},
};
pub use overlay::{
    EscapeOutcome, MAX_OVERLAY_FONT_SCALE, MIN_OVERLAY_FONT_SCALE, OverlayAction, OverlayPrefs,
    TerminalOverlayState, demo_overlay_state, terminal_overlay_view,
};
pub use proposal::{Proposal, fill_template, proposal_field_key};
pub use recent_conversations::{RecentConversation, recent_menu_view};
pub use state::{OverlayMode, OverlayState};
pub use tips::{PENDING_TIPS, TIPS, TipsCycleState};
pub use vibe_prompt::{VibePrompt, vibe_prompt_view};
