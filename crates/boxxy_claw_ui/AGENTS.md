# boxxy-claw-ui Agents & Architecture

## Responsibilities
Native Rune rendering layer for Boxxy-Claw's virtualized conversation timeline (`El::virtual_rows`), collapsible activity traces, trailing FIFO follow-up prompt queue rows (`Queued · Edit · Cancel` / `Paused · Send · Edit · Cancel`), and the window's Claw sidebar (the character and its reminders, or past conversations, above Models, Context and MCP).

## Module Layout
- **`src/timeline/`**: The conversation. Rows are flat: round picture, coloured name, body.
  - `mod.rs`: `virtual_conversation_view`, and the version stamps that decide when rows are built again. Anything new that rows draw from must go into `surroundings_stamp` or the row's `memo` version, otherwise rows go stale.
  - `state.rs`: `ConversationTimelineState`, `RowId`, `TimelineAction`, `TimelineEffect`, and what the reader opened (`Disclosure`, `ViewerPart`).
  - `rows.rs`: `RowCx`, the frame shared by all rows, copy buttons, disclosures and viewers. `user_row.rs` (long prompts fold), `agent_row.rs` (live and finished turns) and `queue.rs` (waiting prompts) build on it.
  - `copy.rs`: `format_exchange_for_copy` and the tick on copy buttons. `typing.rs`: the `/drama` typewriter. `follow.rs`: "Jump to latest".
- **`src/trace/`**: Steps of a turn. A step with a `command_id` also says how its background command is doing. That comes from `ConversationTimelineState::set_commands`, which touches a row only when a command starts or ends, never for new output. `group.rs` folds them into lines and labels without any UI; `view.rs` draws the summary line, the rail and the steps.
- **`src/character_style.rs`**: `Speaker`, `resolve_speaker`, round pictures and `CHARACTER_IMAGES`. Call `note_character_image` after loading a picture.
- **`src/live_turn.rs`**: Changes the engine makes while a turn runs (`ensure_live_turn`, `push_live_trace`, `settle_live_turn`, `finish_turn`, `set_queue`, `restore`). Every change bumps `version`.
- **`src/sidebar/`**:
  - `tasks.rs`: Single-shot reminders and Multi-Round Interval Cards (`ROUND X/N` / `BREAK` pills, round pip capsules, live `MM:SS left` countdown, progress bar, Pause/Resume/`×`/`Dismiss all`).
  - `rules.rs`: "Project Rules", the instruction files in use. A click sends `SidebarAction::OpenProjectRule`. It scrolls above a fixed height, because the footer does not.
  - `commands.rs`: "Running Commands" (or "Finished Commands" when none runs): time, latest output, Stop and Dismiss. It scrolls together with the reminders, so a long list never moves the footer.
  - `past_sessions.rs`: The list of conversations in groups (Now, Pinned, by day) and the menu behind each `⋮` (Pin, Rename, Regenerate Title, Continue with…, Archive, Delete). Rows have one line: avatar, title and age; a card beside the row has the character, messages, cost, context, location and date (`ClawSidebarState::hovered`, `past_session_card_view`, for the root of the window like the menu). It hides while the pointer is on the `⋮`, which has no tooltip. A dot on the avatar says that it is open or that its character is busy. A row whose character is busy opens the menu. `past_session_menu_view` belongs at the root of the window, because the sidebar would clip it.
  - `history.rs`: What surrounds that list: the search and the archive. The list has a one-line footer for the model and MCP.
  - `character.rs`: The picture and facts of the character, which show first in every conversation, and the small button in the corner that swaps them for the conversations and back (`ClawSidebarState::history_open`, `shows_history`).
  - `mod.rs`: `ClawSidebarState`, `SidebarAction`, `claw_sidebar_view` and its footer. It only draws: `boxxy-app` fills the state and carries out the actions. The Models section appears always, Context only during a conversation, and Project Rules only while there are some.
- **`src/tests.rs`**: Unit and headless Rune `Runtime` tests.

## Rune Invariants
- Zero LLM/engine SDK dependencies (`no boxxy-claw`, `no rig`).
- The sidebar's middle part (reminders or past conversations) and the virtualized conversation viewport carry `.grow(1.0).min_h(0.0)` inside bounded `.h_full()` flex columns.
- Row builders hold an `Rc<ConversationTimelineState>` from the last frame, so change the timeline with `Rc::make_mut`.
- A `RowId` is unique across panes and lasts: a turn keeps its id when it finishes, and a queued prompt when it is sent. Never key a row by index.
- Anything that changes a row's height on click calls `tx.keep_on_screen` with the row's key.
- Timers (`tick` / `next_due`) run only while a copy tick or the typewriter is active, so a settled conversation stays at 0 Hz.
- Drawer text goes through `BoxxyTokens::scaled`, which applies `overlay_font_scale`.
- Zero disk/network I/O inside `view`.
- Text uses `boxxy_themes::type_scale` styles matched to the GTK label's CSS class, not hardcoded sizes.
