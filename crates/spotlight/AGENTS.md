# `boxxy-spotlight` Agents & Architecture

## Responsibilities
Character Spotlight: a small window over the desktop to talk to a character (`boxxy-terminal +spotlight [CHARACTER] [--hide] [--background]`). It is the same program file as the terminal but a process of its own, named `boxxy-spotlight` in system monitors, which stays hidden between uses.

## Module Layout
- **`src/lib.rs`**: `run`: hands the request to the running Spotlight, or becomes it. The app calls it before any of the terminal's startup, and passes the function that starts the agent.
- **`src/service.rs`**: `SpotlightRequest` with its `Options`, and the D-Bus service. The process owns `boxxy_sys_utils::spotlight_app_id()` and takes requests as JSON through `Request` at `/dev/boxxy/Spotlight`. It answers with an error until the app is built, and the caller tries again. Signals: `ReplyReady` (an answer came while hidden) and `RaiseTerminal`.
- **`src/surface.rs`**: Showing, hiding and quitting. A full-screen layer-shell overlay with exclusive keys (Rune picks an override-redirect window on X11), or on GNOME under Wayland, which has no layer-shell, a borderless window.
- **`src/state.rs`**: What is on screen and what each action does. Sends `Command`s to the worker and takes `Event`s back; it never waits.
- **`src/agent.rs`**: The link to `boxxy-agent`: one worker runs the commands in order and tracks the character's holder. Keeps the last character in `spotlight.json`, as `state.json` belongs to the terminal.
- **`src/session.rs`** & **`src/history.rs`**: The open conversation, and rows made from its events and saved history.
- **`src/view/`**: The card and its keys (`mod.rs`), portrait and controls (`hero.rs`), character grid (`picker.rs`), conversation (`transcript.rs`).
- **`src/demo.rs`** & **`examples/scenes.rs`**: Example states for tests and snapshots: `scenes --scene greeting|chat|picker|terminal|failed|offline --snap out.png`.

## Invariants
- An app can neither place nor raise its window on GNOME. The Boxxy extension does that (`ui/spotlightWindow.js`) and finds the window by its app ID, so keep `spotlight_app_id()` stable. The extension also uses `Request` and both signals, and may be older or newer than this program.
- Hide through `surface::hide`, which also keeps track of what the next toggle does.
- Losing the focus (window) or a press outside (overlay) hides it. The unsent prompt stays, and a running turn goes on.
- Nothing runs while it is hidden.
- After an update replaced the program file, it quits the next time it is hidden and idle; the extension or the next `+spotlight` starts the new one.
- "Continue in Boxxy" leaves the holder claimed, so that the terminal can take over the live session (`OpenGoal::TakeOver`). Do not park or close it first.
