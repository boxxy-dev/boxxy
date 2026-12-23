use crate::action::{ActionScope, ShortcutId};
use crate::defaults::spec_for;
use crate::trigger::{Chord, KeyCode, Modifiers};

/// Status of an individual chord attached to an action.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChordStatus {
    /// Active and reachable.
    Active,
    /// Shadowed because a higher-priority action in an encompassing scope claims the same chord.
    ShadowedBy(ShortcutId),
}

/// Describes what a binding overrides when active.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutgoingOverride {
    /// Overrides a lower-priority Boxxy shortcut action on `chord`.
    Action {
        chord: Chord,
        shadowed_action: ShortcutId,
        /// `true` when `shadowed_action` still has at least one other unshadowed chord
        /// (for example `PrevPrompt` retaining `Ctrl+Shift+PageUp` when `SwapUp` claims `Ctrl+Shift+Up`).
        shadowed_has_active_alt: bool,
    },
    /// Intercepts a built-in terminal shell signal or navigation key before it can reach `boxxy-vte` / PTY.
    TerminalBuiltin {
        chord: Chord,
        builtin_label: &'static str,
        /// `true` when enabling `performable:` allows the key to pass through to the PTY when idle
        /// (for example `performable:Ctrl+C` on `Copy`).
        can_make_performable: bool,
    },
}

/// Complete conflict & override diagnostics for one `ShortcutId`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ActionDiagnostics {
    pub chord_statuses: Vec<(Chord, ChordStatus)>,
    pub outgoing_overrides: Vec<OutgoingOverride>,
}

impl ActionDiagnostics {
    #[must_use]
    pub const fn has_outgoing_overrides(&self) -> bool {
        !self.outgoing_overrides.is_empty()
    }

    #[must_use]
    pub fn has_shadowed_chords(&self) -> bool {
        self.chord_statuses
            .iter()
            .any(|(_, st)| matches!(st, ChordStatus::ShadowedBy(_)))
    }
}

/// Returns `true` if two `ActionScope`s can be active at the same time (which is true for all
/// three scopes whenever a terminal widget has focus).
#[must_use]
pub const fn scopes_overlap(_a: ActionScope, _b: ActionScope) -> bool {
    true
}

/// Computes `(winner, loser)` priority key: broader `ActionScope` wins first (`GlobalWindow` <
/// `PaneOrOverlay` < `TerminalFocused`), breaking ties by `ShortcutId` declaration order.
const fn priority_key(id: ShortcutId) -> (ActionScope, usize) {
    (spec_for(id).scope, id as usize)
}

/// Analyzes the resolved chords for all `ShortcutId::ALL` actions and computes incoming
/// `ShadowedBy` statuses as well as outgoing `Action` and `TerminalBuiltin` overrides.
#[must_use]
pub fn analyze_diagnostics(
    resolved: &[Vec<Chord>; ShortcutId::ALL.len()],
) -> Vec<ActionDiagnostics> {
    let mut result: Vec<ActionDiagnostics> = ShortcutId::ALL
        .iter()
        .map(|&id| ActionDiagnostics {
            chord_statuses: resolved[id as usize]
                .iter()
                .map(|&c| (c, ChordStatus::Active))
                .collect(),
            outgoing_overrides: Vec::new(),
        })
        .collect();

    // 1. Pairwise action-vs-action collision & override resolution
    for &id_a in &ShortcutId::ALL {
        let spec_a = spec_for(id_a);
        for (idx_a, &chord_a) in resolved[id_a as usize].iter().enumerate() {
            let mut winning_blocker: Option<ShortcutId> = None;

            for &id_b in &ShortcutId::ALL {
                if id_a == id_b || !scopes_overlap(spec_a.scope, spec_for(id_b).scope) {
                    continue;
                }
                let shares_sig = resolved[id_b as usize]
                    .iter()
                    .any(|cb| cb.signature() == chord_a.signature());
                if shares_sig
                    && priority_key(id_b) < priority_key(id_a)
                    && winning_blocker.is_none_or(|cur| priority_key(id_b) < priority_key(cur))
                {
                    winning_blocker = Some(id_b);
                }
            }

            if let Some(winner) = winning_blocker {
                result[id_a as usize].chord_statuses[idx_a].1 = ChordStatus::ShadowedBy(winner);
            }
        }
    }

    // 2. Populate outgoing `Action` overrides now that all `ShadowedBy` statuses are known
    for &shadowed_id in &ShortcutId::ALL {
        let has_active_alt = result[shadowed_id as usize]
            .chord_statuses
            .iter()
            .any(|(_, st)| *st == ChordStatus::Active);

        let statuses = result[shadowed_id as usize].chord_statuses.clone();
        for (chord, status) in statuses {
            if let ChordStatus::ShadowedBy(winner_id) = status {
                result[winner_id as usize]
                    .outgoing_overrides
                    .push(OutgoingOverride::Action {
                        chord,
                        shadowed_action: shadowed_id,
                        shadowed_has_active_alt: has_active_alt,
                    });
            }
        }
    }

    // 3. Detect terminal/PTY built-in shadows for active non-performable chords
    for &id in &ShortcutId::ALL {
        let statuses = result[id as usize].chord_statuses.clone();
        for (chord, status) in statuses {
            if status != ChordStatus::Active || chord.performable {
                continue;
            }
            if let Some(builtin_label) = terminal_builtin_label(id, chord) {
                result[id as usize]
                    .outgoing_overrides
                    .push(OutgoingOverride::TerminalBuiltin {
                        chord,
                        builtin_label,
                        can_make_performable: id.supports_performable(),
                    });
            }
        }
    }

    result
}

/// Why `chord` cannot be a shortcut at all, or `None` when it can. Without Ctrl, Alt or Super only
/// function and media keys are free: the others type, or move, scroll and select in the terminal.
#[must_use]
pub const fn reserved_reason(chord: Chord) -> Option<&'static str> {
    if chord.modifiers.intersects(
        Modifiers::CTRL
            .union(Modifiers::ALT)
            .union(Modifiers::SUPER),
    ) {
        return None;
    }
    match chord.key {
        KeyCode::F(_)
        | KeyCode::Copy
        | KeyCode::Paste
        | KeyCode::Cut
        | KeyCode::Undo
        | KeyCode::Redo
        | KeyCode::Menu
        | KeyCode::Print
        | KeyCode::Pause
        | KeyCode::ScrollLock => None,
        KeyCode::PageUp
        | KeyCode::PageDown
        | KeyCode::Home
        | KeyCode::End
        | KeyCode::Up
        | KeyCode::Down
        | KeyCode::Left
        | KeyCode::Right => {
            Some("The terminal needs this key to move, scroll and select. Add Ctrl, Alt or Super.")
        }
        _ => Some("This key is needed for typing. Add Ctrl, Alt or Super."),
    }
}

/// Whether desktops usually keep `chord` for themselves, so that it may never reach the window.
#[must_use]
pub const fn is_usually_taken_by_desktop(chord: Chord) -> bool {
    if chord.modifiers.contains(Modifiers::SUPER) {
        return true;
    }
    let alt = chord.modifiers.contains(Modifiers::ALT);
    if alt && chord.modifiers.contains(Modifiers::CTRL) {
        return matches!(chord.key, KeyCode::Delete | KeyCode::F(1..=12));
    }
    alt && matches!(
        chord.key,
        KeyCode::Tab | KeyCode::Escape | KeyCode::Space | KeyCode::F(2 | 4)
    )
}

/// What `chord` does in a shell or terminal program when `owner` does not claim it: a control
/// signal, a TUI function key, or built-in scrolling and selecting.
#[must_use]
pub fn terminal_builtin_label(owner: ShortcutId, chord: Chord) -> Option<&'static str> {
    if chord.is_bare_function_key() {
        return Some("Terminal TUI Function Key (htop, mc)");
    }

    // Unshifted `Ctrl+<key>` C0 control characters
    if chord.modifiers == Modifiers::CTRL {
        return match chord.key {
            KeyCode::Char('c') => Some("Terminal Interrupt Signal (SIGINT / ^C)"),
            KeyCode::Char('d') => Some("Terminal End-of-File (EOF / ^D)"),
            KeyCode::Char('z') => Some("Terminal Suspend Signal (SIGTSTP / ^Z)"),
            KeyCode::Char('\\') => Some("Terminal Quit Signal (SIGQUIT / ^\\)"),
            KeyCode::Char('s') => Some("Terminal Pause Output (^S)"),
            KeyCode::Char('q') => Some("Terminal Resume Output (^Q)"),
            KeyCode::Char('l') => Some("Shell Clear Screen (^L)"),
            KeyCode::Char('r') => Some("Shell Reverse History Search (^R)"),
            KeyCode::Char('w') => Some("Shell Delete Previous Word (^W)"),
            KeyCode::Char('u') => Some("Shell Clear Line (^U)"),
            KeyCode::Char('k') => Some("Shell Delete to End of Line (^K)"),
            KeyCode::Char('y') => Some("Shell Paste Deleted Text (^Y)"),
            KeyCode::Char('a') => Some("Shell Beginning of Line (^A)"),
            KeyCode::Char('e') => Some("Shell End of Line (^E)"),
            KeyCode::Char('b') => Some("Shell Move Back (^B)"),
            KeyCode::Char('f') => Some("Shell Move Forward (^F)"),
            KeyCode::Char('p') => Some("Shell Previous Command (^P)"),
            KeyCode::Char('n') => Some("Shell Next Command (^N)"),
            KeyCode::Char('t') => Some("Shell Swap Characters (^T)"),
            KeyCode::Char('h') => Some("Terminal Backspace (^H)"),
            KeyCode::Char('i') => Some("Terminal Tab (^I)"),
            KeyCode::Char('j' | 'm') => Some("Terminal Enter (^J / ^M)"),
            KeyCode::Char('[') => Some("Terminal Escape (^[)"),
            KeyCode::Char('g' | 'o' | 'v' | 'x') => Some("Shell and Editor Control Key"),
            _ => None,
        };
    }

    // `Shift+PageUp/PageDown/Home/End` scrollback and `Shift+Arrow` selection adjustment
    if chord.modifiers == Modifiers::SHIFT {
        return match chord.key {
            KeyCode::PageUp | KeyCode::PageDown | KeyCode::Home | KeyCode::End => {
                Some("Terminal Scrollback Navigation")
            }
            KeyCode::Left | KeyCode::Right | KeyCode::Up | KeyCode::Down => {
                Some("Terminal Selection Adjustment")
            }
            _ => None,
        };
    }

    // `Ctrl+Shift+PageUp/PageDown` OSC 133 prompt-jump fallback
    if chord.modifiers == (Modifiers::CTRL | Modifiers::SHIFT)
        && !matches!(owner, ShortcutId::PrevPrompt | ShortcutId::NextPrompt)
    {
        return match chord.key {
            KeyCode::PageUp | KeyCode::PageDown => Some("Terminal Command Block Jump (OSC 133)"),
            _ => None,
        };
    }

    None
}
