use crate::action::{ActionScope, ShortcutId, TerminalInputMode};
use crate::defaults::spec_for;
use crate::trigger::{Chord, KeyCode, Modifiers};

/// Describes where keyboard focus currently resides inside a Rune `AppWindow`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FocusContext {
    /// Focus is directly on `TerminalView` in the given input mode (`Normal`, `Search`, `Vi*`).
    Terminal(TerminalInputMode),
    /// Focus is inside the terminal pane's `SearchBar`.
    TerminalSearchBar,
    /// Focus is inside the Claw overlay drawer.
    ClawOverlay { in_text_input: bool },
    /// Focus is inside the full-window `BoxxyTabOverview`.
    TabOverview { in_text_input: bool },
    /// Focus is inside an open popover (`CommandPalette`, `Autocomplete`, menu).
    Popover,
    /// Focus is elsewhere in the window chrome (Sidebar, `TabBar`, Bookmarks tab).
    WindowChrome { in_text_input: bool },
}

/// Host callbacks implemented by the window layer so `boxxy-keybindings` stays decoupled
/// from `boxxy-window` and `boxxy-terminal` internals.
pub trait ShortcutDispatchHost {
    /// Evaluates whether a `performable:` conditional binding can act right now.
    fn can_perform(&self, id: ShortcutId) -> bool;

    /// Queries the focused terminal pane's `TerminalInputMode`.
    fn terminal_input_mode(&self) -> TerminalInputMode {
        TerminalInputMode::Normal
    }
}

/// Checks whether a shortcut with `(id, scope, chord)` is allowed to fire in `focus`.
#[must_use]
pub fn is_binding_eligible(
    id: ShortcutId,
    scope: ActionScope,
    chord: Chord,
    focus: FocusContext,
) -> bool {
    match focus {
        FocusContext::Popover => {
            // While a popover (e.g. Command Palette or Autocomplete) is open, only allow
            // toggling the Command Palette itself; never hijack Up/Down/Enter/Tab/Ctrl+V.
            id == ShortcutId::CommandPalette
        }
        FocusContext::Terminal(mode) => match mode {
            TerminalInputMode::Normal => true,
            TerminalInputMode::Search => {
                scope != ActionScope::TerminalFocused || id == ShortcutId::Search
            }
            // Vi/Copy Mode: always allow ToggleViMode, while letting unmodified keys,
            // shifted Vi commands (`V`, `G`, `Y`, `N`, `*`, `#`, `?`, `$`, `{`, `}`, `F`, `T`),
            // and Vi's own single-Ctrl navigation chords (`Ctrl+d/u/f/b/v/e/y/c`) pass through
            // to `TerminalView`'s Vi controller.
            TerminalInputMode::ViNormal | TerminalInputMode::ViVisual => {
                if id == ShortcutId::ToggleViMode {
                    return true;
                }
                if is_vi_reserved_ctrl_chord(chord) {
                    return false;
                }
                chord
                    .modifiers
                    .intersects(Modifiers::CTRL | Modifiers::ALT | Modifiers::SUPER)
                    || chord.is_bare_function_key()
            }
        },
        FocusContext::TerminalSearchBar => {
            if id == ShortcutId::Search {
                return true;
            }
            if scope == ActionScope::TerminalFocused {
                return false;
            }
            !conflicts_with_text_entry(chord)
        }
        FocusContext::ClawOverlay { in_text_input } => {
            if scope == ActionScope::TerminalFocused {
                return false;
            }
            if in_text_input && conflicts_with_text_entry(chord) {
                return false;
            }
            true
        }
        FocusContext::TabOverview { in_text_input } => {
            if scope != ActionScope::GlobalWindow {
                return false;
            }
            if in_text_input && conflicts_with_text_entry(chord) {
                return false;
            }
            true
        }
        FocusContext::WindowChrome { in_text_input } => {
            let allowed_scope = scope == ActionScope::GlobalWindow
                || matches!(
                    id,
                    ShortcutId::ZoomIn | ShortcutId::ZoomOut | ShortcutId::ResetZoom
                );
            if !allowed_scope {
                return false;
            }
            if in_text_input && conflicts_with_text_entry(chord) {
                return false;
            }
            true
        }
    }
}

/// Resolves the highest-priority eligible `ShortcutId` matching `(key, modifiers)` in `focus`.
///
/// Accepts an optional `fallback_key` (e.g. Latin XKB base key on non-Latin keyboard layouts)
/// tried only if no exact match on `key` is found.
#[must_use]
pub fn resolve_shortcut(
    keymap: &crate::CompiledKeymap,
    key: KeyCode,
    fallback_key: Option<KeyCode>,
    modifiers: Modifiers,
    focus: FocusContext,
    can_perform: impl Fn(ShortcutId) -> bool,
) -> Option<ShortcutId> {
    if crate::trigger::is_standalone_modifier(key) {
        return None;
    }

    let exact = Chord::new(key, modifiers, false).signature();
    let fallback = fallback_key.map(|k| Chord::new(k, modifiers, false).signature());
    let mut partial_candidate: Option<ShortcutId> = None;

    for entry in keymap.dispatch_entries() {
        let spec = spec_for(entry.id);
        if !is_binding_eligible(entry.id, spec.scope, entry.chord, focus) {
            continue;
        }

        if entry.chord.signature() == exact {
            if !entry.chord.performable || can_perform(entry.id) {
                return Some(entry.id);
            }
            continue;
        }

        if partial_candidate.is_none()
            && fallback.is_some_and(|fb| entry.chord.signature() == fb)
            && (!entry.chord.performable || can_perform(entry.id))
        {
            partial_candidate = Some(entry.id);
        }
    }

    partial_candidate
}

/// Returns `true` for single-Ctrl chords owned by Vi/Copy Mode (`Ctrl+d/u/f/b/v/e/y/c`)
/// so custom user shortcuts on those keys don't hijack Vi navigation while active.
fn is_vi_reserved_ctrl_chord(chord: Chord) -> bool {
    chord.modifiers == Modifiers::CTRL
        && matches!(
            chord.key.to_lower(),
            KeyCode::Char('d' | 'u' | 'f' | 'b' | 'v' | 'e' | 'y' | 'c')
        )
}

/// Protects standard text-editing keys (`Ctrl+C/V/X/A/Z/Y`, unmodified keys, `Shift+<char>`,
/// navigation arrows, `Enter`, `Backspace`, `Tab`) when focus is inside a text input widget.
fn conflicts_with_text_entry(chord: Chord) -> bool {
    if !chord
        .modifiers
        .intersects(Modifiers::CTRL | Modifiers::ALT | Modifiers::SUPER)
    {
        return !chord.is_bare_function_key();
    }

    if chord.modifiers == Modifiers::CTRL {
        return matches!(
            chord.key,
            KeyCode::Char('c' | 'v' | 'x' | 'a' | 'z' | 'y')
                | KeyCode::BackSpace
                | KeyCode::Delete
                | KeyCode::Left
                | KeyCode::Right
                | KeyCode::Up
                | KeyCode::Down
                | KeyCode::Home
                | KeyCode::End
        );
    }

    if chord.modifiers == (Modifiers::CTRL | Modifiers::SHIFT) {
        return matches!(
            chord.key,
            KeyCode::Char('z') | KeyCode::Left | KeyCode::Right | KeyCode::Home | KeyCode::End
        );
    }

    false
}
