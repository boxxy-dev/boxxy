//! Pure-Rust Vi/Copy Mode key state machine for `TerminalView`.
//!
//! Translates `boxxy_keybindings::{KeyCode, Modifiers}` key events into
//! high-level `ViCommand`s without touching UI widgets directly, keeping the
//! entire modal grammar deterministic and thoroughly unit-testable.

use boxxy_keybindings::{KeyCode, Modifiers};

use crate::engine::index::Direction;
use crate::engine::selection::SelectionType;
use crate::engine::vi_actions::{ViAction, ViViewportAlign};
use crate::engine::vi_mode::ViMotion;

/// Active visual selection flavor while in Vi mode.
#[derive(Debug, Copy, Clone, PartialEq, Eq)]
pub enum ViVisualKind {
    Char,
    Line,
    Block,
}

impl ViVisualKind {
    #[must_use]
    pub const fn to_selection_type(self) -> SelectionType {
        match self {
            Self::Char => SelectionType::Simple,
            Self::Line => SelectionType::Lines,
            Self::Block => SelectionType::Block,
        }
    }

    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Char => "VI VISUAL",
            Self::Line => "VI LINE",
            Self::Block => "VI BLOCK",
        }
    }
}

/// Snapshot of Vi mode state surfaced to the UI (e.g. OSD mode pill).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ViModeStatus {
    pub active: bool,
    pub visual: Option<ViVisualKind>,
    /// Pending count and/or operator prefix (e.g. `"12"`, `"g"`, `"3f"`).
    pub pending: String,
}

impl ViModeStatus {
    /// Human-readable mode badge text for the pane OSD pill.
    #[must_use]
    pub fn display_label(&self) -> String {
        let base = match self.visual {
            Some(kind) => kind.label(),
            None => "VI NORMAL",
        };
        if self.pending.is_empty() {
            base.to_string()
        } else {
            format!("{base} · {}", self.pending)
        }
    }
}

/// High-level command emitted by `ViController::handle_key`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ViCommand {
    /// No engine action needed (e.g. count digit or prefix key accumulated).
    None,
    /// Execute a `ViAction` on `Term<T>`.
    Engine(ViAction),
    /// Open the pane's search bar (`forward = true` for `/`, `false` for `?`).
    StartSearch { forward: bool },
    /// Jump to the next/previous match of the active search query (`n` / `N`).
    SearchNext { forward: bool },
    /// Search for the word under the Vi cursor (`*` / `#`).
    SearchWord { forward: bool },
    /// Open the OSC 8 hyperlink or URL under the Vi cursor (`Enter` / `gx`).
    OpenLink,
    /// Send the active selection or OSC 133 command block to Ask Boxxy-Claw (`a`).
    AskClaw,
}

#[derive(Debug, Default, Copy, Clone, PartialEq, Eq)]
enum PendingOp {
    #[default]
    None,
    G,
    Z,
    Y,
    LeftBracket,
    RightBracket,
    FindChar {
        forward: bool,
        till: bool,
    },
}

#[derive(Debug, Copy, Clone, PartialEq, Eq)]
struct LastFind {
    ch: char,
    forward: bool,
    till: bool,
}

/// Stateful modal key interpreter for a single `TerminalView`.
#[derive(Debug, Default)]
pub struct ViController {
    active: bool,
    visual: Option<ViVisualKind>,
    count: Option<u32>,
    pending: PendingOp,
    last_find: Option<LastFind>,
    /// Tracks whether the most recent search was forward (`/`, `*`) or backward (`?`, `#`)
    /// so `n` and `N` always move in the expected relative direction.
    last_search_forward: bool,
}

impl ViController {
    #[must_use]
    pub fn new() -> Self {
        Self {
            last_search_forward: true,
            ..Self::default()
        }
    }

    #[must_use]
    pub const fn is_active(&self) -> bool {
        self.active
    }

    #[must_use]
    pub const fn is_visual(&self) -> bool {
        self.active && self.visual.is_some()
    }

    /// Returns `true` when the next keypress is a literal target character for `f`/`F`/`t`/`T`.
    #[must_use]
    pub const fn is_awaiting_find_char(&self) -> bool {
        matches!(self.pending, PendingOp::FindChar { .. })
    }

    /// Enter or exit Vi mode, returning the engine `ViAction` to dispatch.
    pub fn toggle(&mut self) -> ViAction {
        if self.active {
            self.exit()
        } else {
            self.active = true;
            self.visual = None;
            self.count = None;
            self.pending = PendingOp::None;
            ViAction::Toggle
        }
    }

    /// Explicitly exit Vi mode and reset transient state.
    pub fn exit(&mut self) -> ViAction {
        self.active = false;
        self.visual = None;
        self.count = None;
        self.pending = PendingOp::None;
        ViAction::Exit
    }

    /// Clear any active visual selection state while remaining in Vi Normal mode
    /// (e.g. when a mouse drag or alt-screen swap replaces `Term::selection`).
    pub fn clear_visual(&mut self) -> bool {
        self.visual.take().is_some()
    }

    /// Record the direction of an externally initiated search (`/` vs `?`).
    pub fn set_last_search_forward(&mut self, forward: bool) {
        self.last_search_forward = forward;
    }

    /// Snapshot current UI status for the mode OSD pill.
    #[must_use]
    pub fn status(&self) -> ViModeStatus {
        let mut pending = String::new();
        if let Some(c) = self.count {
            pending.push_str(&c.to_string());
        }
        match self.pending {
            PendingOp::None => {}
            PendingOp::G => pending.push('g'),
            PendingOp::Z => pending.push('z'),
            PendingOp::Y => pending.push('y'),
            PendingOp::LeftBracket => pending.push('['),
            PendingOp::RightBracket => pending.push(']'),
            PendingOp::FindChar { forward, till } => {
                pending.push(match (forward, till) {
                    (true, false) => 'f',
                    (false, false) => 'F',
                    (true, true) => 't',
                    (false, true) => 'T',
                });
            }
        }
        ViModeStatus {
            active: self.active,
            visual: self.visual,
            pending,
        }
    }

    fn take_count(&mut self) -> usize {
        self.count.take().unwrap_or(1) as usize
    }

    fn clear_pending(&mut self) {
        self.count = None;
        self.pending = PendingOp::None;
    }

    /// Process a single key press while Vi mode is active.
    ///
    /// For character keys, `KeyCode::Char(c)` should carry the resolved
    /// (shift-applied) Unicode character (e.g., `'G'`, `'V'`, `'?'`, `'{'`).
    pub fn handle_key(&mut self, key: KeyCode, modifier: Modifiers) -> ViCommand {
        if !self.active {
            return ViCommand::None;
        }

        let ctrl = modifier.contains(Modifiers::CTRL);
        let alt = modifier.contains(Modifiers::ALT);
        let super_key = modifier.contains(Modifiers::SUPER);

        // Escape always unwinds one layer: pending -> visual -> exit Vi mode.
        if key == KeyCode::Escape && !ctrl && !alt && !super_key {
            if self.pending != PendingOp::None || self.count.is_some() {
                self.clear_pending();
                return ViCommand::None;
            }
            if self.visual.take().is_some() {
                return ViCommand::Engine(ViAction::ClearSelection);
            }
            return ViCommand::Engine(self.exit());
        }

        // Ctrl-modified Vi commands (no Alt/Super).
        if ctrl && !alt && !super_key {
            return self.handle_ctrl_key(key);
        }

        // Ignore other Alt/Super combinations (handled by window/WM).
        if alt || super_key {
            return ViCommand::None;
        }

        // Resolve pending two-key sequences first.
        match self.pending {
            PendingOp::FindChar { forward, till } => {
                self.pending = PendingOp::None;
                let count = self.take_count();
                let target_char = match key {
                    KeyCode::Char(c) if !c.is_control() => Some(c),
                    KeyCode::Space => Some(' '),
                    _ => None,
                };
                if let Some(ch) = target_char {
                    self.last_find = Some(LastFind { ch, forward, till });
                    return ViCommand::Engine(ViAction::FindChar {
                        ch,
                        forward,
                        till,
                        count,
                    });
                }
                return ViCommand::None;
            }
            PendingOp::G => {
                self.pending = PendingOp::None;
                let explicit_count = self.count.take();
                let count = explicit_count.unwrap_or(1) as usize;
                return match key {
                    KeyCode::Char('g') => match explicit_count {
                        Some(line) => ViCommand::Engine(ViAction::GotoLine(line as usize)),
                        None => ViCommand::Engine(ViAction::GotoTop),
                    },
                    KeyCode::Char('e') => {
                        ViCommand::Engine(ViAction::Motion(ViMotion::SemanticLeftEnd, count))
                    }
                    KeyCode::Char('E') => {
                        ViCommand::Engine(ViAction::Motion(ViMotion::WordLeftEnd, count))
                    }
                    KeyCode::Char('x') => ViCommand::OpenLink,
                    _ => ViCommand::None,
                };
            }
            PendingOp::Z => {
                self.pending = PendingOp::None;
                self.count = None;
                return match key {
                    KeyCode::Char('z') => {
                        ViCommand::Engine(ViAction::AlignViewport(ViViewportAlign::Center))
                    }
                    KeyCode::Char('t') => {
                        ViCommand::Engine(ViAction::AlignViewport(ViViewportAlign::Top))
                    }
                    KeyCode::Char('b') => {
                        ViCommand::Engine(ViAction::AlignViewport(ViViewportAlign::Bottom))
                    }
                    _ => ViCommand::None,
                };
            }
            PendingOp::Y => {
                self.pending = PendingOp::None;
                self.count = None;
                if key == KeyCode::Char('y') {
                    self.active = false;
                    self.visual = None;
                    return ViCommand::Engine(ViAction::YankLine);
                }
                return ViCommand::None;
            }
            PendingOp::LeftBracket => {
                self.pending = PendingOp::None;
                let count = self.take_count();
                if key == KeyCode::Char('[') {
                    return ViCommand::Engine(ViAction::JumpPrompt(Direction::Left, count));
                }
                return ViCommand::None;
            }
            PendingOp::RightBracket => {
                self.pending = PendingOp::None;
                let count = self.take_count();
                if key == KeyCode::Char(']') {
                    return ViCommand::Engine(ViAction::JumpPrompt(Direction::Right, count));
                }
                return ViCommand::None;
            }
            PendingOp::None => {}
        }

        // Numeric count prefix (`1`..`9`, or `0` once a count is already in progress).
        if let KeyCode::Char(c) = key
            && let Some(digit) = c.to_digit(10)
            && (digit > 0 || self.count.is_some())
        {
            let next = self
                .count
                .unwrap_or(0)
                .saturating_mul(10)
                .saturating_add(digit)
                .min(9999);
            self.count = Some(next);
            return ViCommand::None;
        }

        match key {
            // ── Exit ─────────────────────────────────────────────────────────
            KeyCode::Char('q' | 'i') => ViCommand::Engine(self.exit()),

            // ── Basic directional motions ────────────────────────────────────
            KeyCode::Char('h') | KeyCode::Left | KeyCode::KpLeft | KeyCode::BackSpace => {
                let n = self.take_count();
                ViCommand::Engine(ViAction::Motion(ViMotion::Left, n))
            }
            KeyCode::Char('j') | KeyCode::Down | KeyCode::KpDown => {
                let n = self.take_count();
                ViCommand::Engine(ViAction::Motion(ViMotion::Down, n))
            }
            KeyCode::Char('k') | KeyCode::Up | KeyCode::KpUp => {
                let n = self.take_count();
                ViCommand::Engine(ViAction::Motion(ViMotion::Up, n))
            }
            KeyCode::Char('l' | ' ') | KeyCode::Right | KeyCode::KpRight | KeyCode::Space => {
                let n = self.take_count();
                ViCommand::Engine(ViAction::Motion(ViMotion::Right, n))
            }

            // ── Line & viewport motions ──────────────────────────────────────
            KeyCode::Char('0') | KeyCode::Home | KeyCode::KpHome => {
                self.count = None;
                ViCommand::Engine(ViAction::Motion(ViMotion::First, 1))
            }
            KeyCode::Char('^' | '_') => {
                self.count = None;
                ViCommand::Engine(ViAction::Motion(ViMotion::FirstOccupied, 1))
            }
            KeyCode::Char('$') | KeyCode::End | KeyCode::KpEnd => {
                self.count = None;
                ViCommand::Engine(ViAction::Motion(ViMotion::Last, 1))
            }
            KeyCode::Char('H') => {
                self.count = None;
                ViCommand::Engine(ViAction::Motion(ViMotion::High, 1))
            }
            KeyCode::Char('M') => {
                self.count = None;
                ViCommand::Engine(ViAction::Motion(ViMotion::Middle, 1))
            }
            KeyCode::Char('L') => {
                self.count = None;
                ViCommand::Engine(ViAction::Motion(ViMotion::Low, 1))
            }

            // ── Word & semantic motions ──────────────────────────────────────
            KeyCode::Char('w') => {
                let n = self.take_count();
                ViCommand::Engine(ViAction::Motion(ViMotion::SemanticRight, n))
            }
            KeyCode::Char('b') => {
                let n = self.take_count();
                ViCommand::Engine(ViAction::Motion(ViMotion::SemanticLeft, n))
            }
            KeyCode::Char('e') => {
                let n = self.take_count();
                ViCommand::Engine(ViAction::Motion(ViMotion::SemanticRightEnd, n))
            }
            KeyCode::Char('W') => {
                let n = self.take_count();
                ViCommand::Engine(ViAction::Motion(ViMotion::WordRight, n))
            }
            KeyCode::Char('B') => {
                let n = self.take_count();
                ViCommand::Engine(ViAction::Motion(ViMotion::WordLeft, n))
            }
            KeyCode::Char('E') => {
                let n = self.take_count();
                ViCommand::Engine(ViAction::Motion(ViMotion::WordRightEnd, n))
            }

            // ── Bracket & paragraph motions ──────────────────────────────────
            KeyCode::Char('%') => {
                self.count = None;
                ViCommand::Engine(ViAction::Motion(ViMotion::Bracket, 1))
            }
            KeyCode::Char('{') => {
                let n = self.take_count();
                ViCommand::Engine(ViAction::Motion(ViMotion::ParagraphUp, n))
            }
            KeyCode::Char('}') => {
                let n = self.take_count();
                ViCommand::Engine(ViAction::Motion(ViMotion::ParagraphDown, n))
            }

            // ── Top / Bottom / Page ──────────────────────────────────────────
            KeyCode::Char('G') => {
                if let Some(line) = self.count.take() {
                    ViCommand::Engine(ViAction::GotoLine(line as usize))
                } else {
                    ViCommand::Engine(ViAction::GotoBottom)
                }
            }
            KeyCode::PageUp | KeyCode::KpPageUp => {
                let n = self.take_count() as i32;
                ViCommand::Engine(ViAction::ScrollPage {
                    numerator: n,
                    denominator: 1,
                })
            }
            KeyCode::PageDown | KeyCode::KpPageDown => {
                let n = self.take_count() as i32;
                ViCommand::Engine(ViAction::ScrollPage {
                    numerator: -n,
                    denominator: 1,
                })
            }

            // ── Multi-key prefixes ───────────────────────────────────────────
            KeyCode::Char('g') => {
                self.pending = PendingOp::G;
                ViCommand::None
            }
            KeyCode::Char('z') => {
                self.pending = PendingOp::Z;
                ViCommand::None
            }
            KeyCode::Char('[') => {
                self.pending = PendingOp::LeftBracket;
                ViCommand::None
            }
            KeyCode::Char(']') => {
                self.pending = PendingOp::RightBracket;
                ViCommand::None
            }

            // ── Inline character find (f/F/t/T + ;/,) ────────────────────────
            KeyCode::Char('f') => {
                self.pending = PendingOp::FindChar {
                    forward: true,
                    till: false,
                };
                ViCommand::None
            }
            KeyCode::Char('F') => {
                self.pending = PendingOp::FindChar {
                    forward: false,
                    till: false,
                };
                ViCommand::None
            }
            KeyCode::Char('t') => {
                self.pending = PendingOp::FindChar {
                    forward: true,
                    till: true,
                };
                ViCommand::None
            }
            KeyCode::Char('T') => {
                self.pending = PendingOp::FindChar {
                    forward: false,
                    till: true,
                };
                ViCommand::None
            }
            KeyCode::Char(';') => {
                let n = self.take_count();
                if let Some(last) = self.last_find {
                    ViCommand::Engine(ViAction::FindChar {
                        ch: last.ch,
                        forward: last.forward,
                        till: last.till,
                        count: n,
                    })
                } else {
                    ViCommand::None
                }
            }
            KeyCode::Char(',') => {
                let n = self.take_count();
                if let Some(last) = self.last_find {
                    ViCommand::Engine(ViAction::FindChar {
                        ch: last.ch,
                        forward: !last.forward,
                        till: last.till,
                        count: n,
                    })
                } else {
                    ViCommand::None
                }
            }

            // ── Visual selection & yank ──────────────────────────────────────
            KeyCode::Char('v') => {
                self.count = None;
                self.toggle_visual(ViVisualKind::Char)
            }
            KeyCode::Char('V') => {
                self.count = None;
                self.toggle_visual(ViVisualKind::Line)
            }
            KeyCode::Char('o' | 'O') => {
                self.count = None;
                if self.visual.is_some() {
                    ViCommand::Engine(ViAction::SwapSelectionAnchor)
                } else {
                    ViCommand::None
                }
            }
            KeyCode::Char('y') => {
                self.count = None;
                if self.visual.is_some() {
                    self.active = false;
                    self.visual = None;
                    ViCommand::Engine(ViAction::Yank { exit_after: true })
                } else {
                    self.pending = PendingOp::Y;
                    ViCommand::None
                }
            }
            KeyCode::Char('Y') => {
                self.count = None;
                self.active = false;
                self.visual = None;
                ViCommand::Engine(ViAction::YankLine)
            }

            // ── Search (/ ? n N * #) ─────────────────────────────────────────
            KeyCode::Char('/') => {
                self.count = None;
                self.last_search_forward = true;
                ViCommand::StartSearch { forward: true }
            }
            KeyCode::Char('?') => {
                self.count = None;
                self.last_search_forward = false;
                ViCommand::StartSearch { forward: false }
            }
            KeyCode::Char('n') => {
                self.count = None;
                ViCommand::SearchNext {
                    forward: self.last_search_forward,
                }
            }
            KeyCode::Char('N') => {
                self.count = None;
                ViCommand::SearchNext {
                    forward: !self.last_search_forward,
                }
            }
            KeyCode::Char('*') => {
                self.count = None;
                self.last_search_forward = true;
                ViCommand::SearchWord { forward: true }
            }
            KeyCode::Char('#') => {
                self.count = None;
                self.last_search_forward = false;
                ViCommand::SearchWord { forward: false }
            }

            // ── Open link & Boxxy Ask-Claw ───────────────────────────────────
            KeyCode::Return | KeyCode::KpEnter => {
                self.count = None;
                ViCommand::OpenLink
            }
            KeyCode::Char('a') => {
                self.count = None;
                ViCommand::AskClaw
            }

            _ => {
                self.clear_pending();
                ViCommand::None
            }
        }
    }

    fn handle_ctrl_key(&mut self, key: KeyCode) -> ViCommand {
        match key.to_lower() {
            KeyCode::Char('c') => ViCommand::Engine(self.exit()),
            KeyCode::Char('v') => {
                self.clear_pending();
                self.toggle_visual(ViVisualKind::Block)
            }
            KeyCode::Char('d') => {
                let n = self.take_count() as i32;
                self.pending = PendingOp::None;
                ViCommand::Engine(ViAction::ScrollPage {
                    numerator: -n,
                    denominator: 2,
                })
            }
            KeyCode::Char('u') => {
                let n = self.take_count() as i32;
                self.pending = PendingOp::None;
                ViCommand::Engine(ViAction::ScrollPage {
                    numerator: n,
                    denominator: 2,
                })
            }
            KeyCode::Char('f') => {
                let n = self.take_count() as i32;
                self.pending = PendingOp::None;
                ViCommand::Engine(ViAction::ScrollPage {
                    numerator: -n,
                    denominator: 1,
                })
            }
            KeyCode::Char('b') => {
                let n = self.take_count() as i32;
                self.pending = PendingOp::None;
                ViCommand::Engine(ViAction::ScrollPage {
                    numerator: n,
                    denominator: 1,
                })
            }
            KeyCode::Char('e') => {
                let n = self.take_count() as i32;
                self.pending = PendingOp::None;
                ViCommand::Engine(ViAction::Scroll(-n))
            }
            KeyCode::Char('y') => {
                let n = self.take_count() as i32;
                self.pending = PendingOp::None;
                ViCommand::Engine(ViAction::Scroll(n))
            }
            _ => ViCommand::None,
        }
    }

    fn toggle_visual(&mut self, kind: ViVisualKind) -> ViCommand {
        if self.visual == Some(kind) {
            self.visual = None;
        } else {
            self.visual = Some(kind);
        }
        ViCommand::Engine(ViAction::ToggleSelection(kind.to_selection_type()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NONE: Modifiers = Modifiers::empty();
    const CTRL: Modifiers = Modifiers::CTRL;

    #[test]
    fn count_prefix_and_basic_motions() {
        let mut vc = ViController::new();
        assert_eq!(vc.toggle(), ViAction::Toggle);
        assert!(vc.is_active());

        assert_eq!(vc.handle_key(KeyCode::Char('1'), NONE), ViCommand::None);
        assert_eq!(vc.handle_key(KeyCode::Char('2'), NONE), ViCommand::None);
        assert_eq!(vc.status().display_label(), "VI NORMAL · 12");

        assert_eq!(
            vc.handle_key(KeyCode::Char('j'), NONE),
            ViCommand::Engine(ViAction::Motion(ViMotion::Down, 12))
        );
        assert_eq!(vc.status().display_label(), "VI NORMAL");

        // Bare 0 moves to start of line, not count 0.
        assert_eq!(
            vc.handle_key(KeyCode::Char('0'), NONE),
            ViCommand::Engine(ViAction::Motion(ViMotion::First, 1))
        );
    }

    #[test]
    fn two_step_escape_unwinds_pending_then_visual_then_exits() {
        let mut vc = ViController::new();
        vc.toggle();

        // Enter visual mode
        assert_eq!(
            vc.handle_key(KeyCode::Char('v'), NONE),
            ViCommand::Engine(ViAction::ToggleSelection(SelectionType::Simple))
        );
        assert!(vc.is_visual());
        assert_eq!(vc.status().display_label(), "VI VISUAL");

        // Start a prefix inside visual mode
        assert_eq!(vc.handle_key(KeyCode::Char('g'), NONE), ViCommand::None);
        assert_eq!(vc.status().display_label(), "VI VISUAL · g");

        // First Esc cancels pending prefix
        assert_eq!(vc.handle_key(KeyCode::Escape, NONE), ViCommand::None);
        assert!(vc.is_visual());
        assert_eq!(vc.status().display_label(), "VI VISUAL");

        // Second Esc clears visual selection, stays in Vi Normal
        assert_eq!(
            vc.handle_key(KeyCode::Escape, NONE),
            ViCommand::Engine(ViAction::ClearSelection)
        );
        assert!(vc.is_active());
        assert!(!vc.is_visual());

        // Third Esc exits Vi mode
        assert_eq!(
            vc.handle_key(KeyCode::Escape, NONE),
            ViCommand::Engine(ViAction::Exit)
        );
        assert!(!vc.is_active());
    }

    #[test]
    fn multi_key_prefixes_and_find_repeat() {
        let mut vc = ViController::new();
        vc.toggle();

        // gg -> GotoTop, 5gg -> GotoLine(5)
        assert_eq!(vc.handle_key(KeyCode::Char('g'), NONE), ViCommand::None);
        assert_eq!(
            vc.handle_key(KeyCode::Char('g'), NONE),
            ViCommand::Engine(ViAction::GotoTop)
        );
        vc.handle_key(KeyCode::Char('5'), NONE);
        vc.handle_key(KeyCode::Char('g'), NONE);
        assert_eq!(
            vc.handle_key(KeyCode::Char('g'), NONE),
            ViCommand::Engine(ViAction::GotoLine(5))
        );

        // zz -> AlignViewport(Center)
        assert_eq!(vc.handle_key(KeyCode::Char('z'), NONE), ViCommand::None);
        assert_eq!(
            vc.handle_key(KeyCode::Char('z'), NONE),
            ViCommand::Engine(ViAction::AlignViewport(ViViewportAlign::Center))
        );

        // [[ -> JumpPrompt(Left, 1), 3]] -> JumpPrompt(Right, 3)
        assert_eq!(vc.handle_key(KeyCode::Char('['), NONE), ViCommand::None);
        assert_eq!(
            vc.handle_key(KeyCode::Char('['), NONE),
            ViCommand::Engine(ViAction::JumpPrompt(Direction::Left, 1))
        );
        vc.handle_key(KeyCode::Char('3'), NONE);
        vc.handle_key(KeyCode::Char(']'), NONE);
        assert_eq!(
            vc.handle_key(KeyCode::Char(']'), NONE),
            ViCommand::Engine(ViAction::JumpPrompt(Direction::Right, 3))
        );

        // 2fa -> FindChar('a', forward=true, till=false, count=2)
        vc.handle_key(KeyCode::Char('2'), NONE);
        vc.handle_key(KeyCode::Char('f'), NONE);
        assert_eq!(
            vc.handle_key(KeyCode::Char('a'), NONE),
            ViCommand::Engine(ViAction::FindChar {
                ch: 'a',
                forward: true,
                till: false,
                count: 2
            })
        );

        // ; repeats forward, , repeats backward
        assert_eq!(
            vc.handle_key(KeyCode::Char(';'), NONE),
            ViCommand::Engine(ViAction::FindChar {
                ch: 'a',
                forward: true,
                till: false,
                count: 1
            })
        );
        assert_eq!(
            vc.handle_key(KeyCode::Char(','), NONE),
            ViCommand::Engine(ViAction::FindChar {
                ch: 'a',
                forward: false,
                till: false,
                count: 1
            })
        );
    }

    #[test]
    fn ctrl_v_block_visual_and_yank_exits() {
        let mut vc = ViController::new();
        vc.toggle();

        assert_eq!(
            vc.handle_key(KeyCode::Char('v'), CTRL),
            ViCommand::Engine(ViAction::ToggleSelection(SelectionType::Block))
        );
        assert_eq!(vc.status().display_label(), "VI BLOCK");

        assert_eq!(
            vc.handle_key(KeyCode::Char('y'), NONE),
            ViCommand::Engine(ViAction::Yank { exit_after: true })
        );
        assert!(!vc.is_active());
    }

    #[test]
    fn yy_yanks_line_and_exits() {
        let mut vc = ViController::new();
        vc.toggle();

        assert_eq!(vc.handle_key(KeyCode::Char('y'), NONE), ViCommand::None);
        assert_eq!(
            vc.handle_key(KeyCode::Char('y'), NONE),
            ViCommand::Engine(ViAction::YankLine)
        );
        assert!(!vc.is_active());
    }
}
