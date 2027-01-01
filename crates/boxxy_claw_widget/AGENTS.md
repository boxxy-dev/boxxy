# boxxy-claw-widget Agents & Architecture

## Responsibilities
Surface-agnostic, native Rune Claw drawer UI crate. Owns `Proposal`, `OverlayState`, `ClawIndicator` (the drawer's `boxxy-spinner.gpa` thinking pill), `CharacterPicker` (`16:9` portraits below the last conversations), `MsgBar` (`rune::TextEdit` with native atomic `Mark::Pill` inline attachment chips, `@file` / `:character` inline spans, all 6 `AutocompletePopover` providers, and 100-entry `MsgHistory`), `TerminalOverlay` slide-down drawer (`Ctrl+/`, `60%..=220%` `overlay_font_scale`, `/incognito`), and the `/btw` ephemeral side-channel dialog (`Ctrl+Shift+B`).

## Module Layout
- **`src/proposal/`**: `mod.rs` (the `Proposal` enum), `actions.rs` (button labels, the reply for each answer, `fill_template`) and `view.rs` (the card, with a field for the command or template values).
- **`src/state.rs`**: `OverlayState` (`Idle`, `Thinking`, `Pending`, `Action(Proposal)`), and `OverlayMode` (`Claw`, `Bookmark`).
- **`src/tips.rs`**: `TIPS`, `PENDING_TIPS`, and pure-Rust `TipsCycleState`.
- **`src/claw_indicator.rs`**: Who is working and on what, and the drawer's thinking pill. The corner badge and the failed-command notice are drawn by `boxxy-terminal`.
- **`src/character_picker.rs`**: The first screen, which looks the same with and without past conversations: the recent ones if there are any, portraits (`16:9`, three in a row) with the model on the picture and the name below, then role, model, thinking level and greeting of the selected character, and the `"Models Selection • Open Characters • Boxxy Store"` links. A card in use leads to where the character is.
- **`src/recent_conversations.rs`**: Up to four recent conversations (`RecentConversation`) above the cards, in a `BoxedList` like those of Preferences. One whose character is busy asks in the sidebar who goes on. Each has the `⋮` menu of the sidebar (`CharacterPickerState::menu`); `recent_menu_view` belongs at the root of the window.
- **`src/folder_offer.rs`**: The line above the composer that offers to go to the folder of a resumed conversation.
- **`src/msgbar/`**:
  - `composer.rs`: `ClawInputHost` (each pane's `TextEdit`, kept outside the window's `RefCell` so the field can be bound, plus the sidebar's and the Store's search fields), `ComposerBinding`, `ComposerEvent`, `ComposerOp` (edits requested by code without access to the text), and `ComposerDraft` / `ComposerSubmission`.
  - `attachment/`: `AttachmentManager`, keyed by pill id: only entries with a live pill count towards the limits (`10 MiB` each, `20 MiB` and `16` items in total) and are sent. `ingest.rs` reads files on a worker (`IngestRequest::run`), `tokens.rs` names the pills. Enter while files load holds the message until they are there.
  - `plus_menu.rs`: The `+` menu: attach files, and the Vibe, Sleep, Pin and Web switches.
  - `autocomplete.rs`: Finds the trigger at the caret and builds its rows (`@file`, `:character`, `/command`, and the arguments of `/debate`, `/drama`, `/resume`) from `CompletionContext`, which the host keeps current. `CompletionSource` names what the host must load.
  - `slash.rs`: `CommandContext`: wording and availability of each command. The list itself is `SlashCommand::ALL`.
  - `file_index.rs`: One cached scan per folder (5 s TTL, on a worker), `@` queries (`../`, `~/`, `/`, `#L1-L2`) and ranking. Suggestions are always looked up by the current text and folder, so late scans cannot show stale rows.
  - `frecency.rs`: Files picked before, in `cache/file_frecency.jsonl`.
  - `history.rs`: 100 sent messages shared by all panes and saved in the database, images kept for the newest 20. Nothing is saved until `history::load()` was called, so tests stay in memory.
  - `view.rs`: The composer row and its suggestions. `mod.rs`: `MsgBarState`, key handling and submission.
- **`src/vibe_prompt.rs`**: The question whether to trust a folder for Vibe Mode.
- **`src/btw/`**: Side questions. `state.rs` (`BtwState`: `Idle → Loading → UnreadReady`, replies matched by request id, `apply(action) -> Option<BtwEffect>`), `ask.rs` (`AskField`, `@file` suggestions only) and `view.rs` (the action row's button, and `btw_dialog_view()`, a modal that the host puts over the whole window).
- **`src/overlay/`**: `mod.rs` (exports), `state.rs` (`TerminalOverlayState`, `OverlayAction`, timers), `view.rs` (`terminal_overlay_view()`: body, composer, action row), `action_row.rs` (GTK order from the left: sidebar, Reject / Okay / Accept or the thinking pill, BTW, Escape hint; then tips) and `escape.rs` (what Escape does next).
- **`src/tests.rs`**: Unit and headless Rune `Runtime` tests.

## Rune Invariants
- Acyclic dependency graph: uses `boxxy-claw-ui` for speakers and avatars, and never depends on `boxxy-claw`, `boxxy-vte`, `boxxy-agent`, or `boxxy-terminal`.
- A conversation passed to `terminal_overlay_view` scrolls itself; never wrap it in another scroll area.
- The composer grows to 8 lines, then scrolls. `Enter`, `Escape` and popup keys are handled by the native field, not by app key capture.
- Up and Down recall history only from the first and last line as shown (`Tx::input_at_visual_edge`).
- Keys used for anchors, scrolling or `Tx` queries include the pane id (`composer_field_key`, `completions_key`).
- Accepted `@` and `:` mentions are pills with ids starting `mention:`; folders stay plain text so completion can go on.
- `Proposal::trust_folder` is what "Trust this folder" would trust. The engine never sends it together with a rule.
- `Proposal::rule` is what "Always allow" would allow. Without one, there is no third button. The host must work it out again when `proposal_text` changes.
- `TerminalOverlayState::proposal_text` is what runs, not the text the engine proposed. The host copies the field into it on `ComposerEvent::ProposalEdited`, and refills the field when `proposal_changed` is set.
- `BtwState` never opens its dialog for a finished side question: an open dialog shows the answer, a closed one only marks the button `BTW Ready`. The app then opens it (`may_open_btw_answer`), unless the pane is in the background or the user is writing, as the dialog takes the keyboard; a toast tells about it instead. `BtwProgress` text replaces the text so far.
- Text fields in `/incognito` set `El::private_input`, so that input methods don't learn from them. The composer does so as soon as its text starts with the command.
- Tips and the second Escape use absolute deadlines (`tick(now)` / `next_due()`); an idle drawer asks for no frames.
- Picker cards are buttons with `.checked()`, not radios: Rune radios select on focus and ignore Enter.
- `overlay_font_scale` (`0.60..=2.20`) scopes strictly to drawer conversation content and composer text while keeping chrome buttons fixed.
- Text uses `boxxy_themes::type_scale` styles matched to the GTK label's CSS class, not hardcoded sizes. The composer is `1.1em` at 100% `overlay_font_scale`.
