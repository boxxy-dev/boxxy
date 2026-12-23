//! Bridge between Rune [`KeyEvent`] / [`TerminalKeyInput`] and `boxxy-vte`'s pure-Rust [`ViController`],
//! including XKB non-Latin layout fallback (`hjkl`/`w`/`v`/`y` on Russian/Greek layouts while
//! preserving literal non-Latin targets after `f`/`F`/`t`/`T`) and `SwallowedViKey` release tracking.

use boxxy_keybindings::{KeyCode, Modifiers};
use rune::{Key, KeyEvent, Mods, PhysicalKeyCode};

use crate::engine::term::RenderState;
use crate::engine::term::cell::Flags;
use crate::terminal::vi_controller::{ViCommand, ViController};
use crate::view::input::{TerminalKeyInput, resolve_latin_fallback_char};

/// Identifies the key press that exited Vi mode (`q`, `i`, `Esc`, `Ctrl+C`, `y`, `yy`, `Y`, `a`,
/// or `Ctrl+Shift+Space`) so its subsequent `key_up` is swallowed even if `Shift` or `Ctrl` is
/// released before the main key under `TermMode::REPORT_EVENT_TYPES`.
#[derive(Clone, Debug, PartialEq)]
pub struct SwallowedViKey {
    pub physical: Option<PhysicalKeyCode>,
    pub key: Key,
}

impl SwallowedViKey {
    #[must_use]
    pub fn from_input(input: &TerminalKeyInput) -> Self {
        Self {
            physical: input.physical_key,
            key: input.event.key.clone(),
        }
    }

    #[must_use]
    pub fn matches(&self, input: &TerminalKeyInput) -> bool {
        if let (Some(p1), Some(p2)) = (self.physical, input.physical_key) {
            return p1 == p2;
        }
        keys_match_ignoring_shift_or_cmd(&self.key, &input.event.key)
    }
}

fn keys_match_ignoring_shift_or_cmd(a: &Key, b: &Key) -> bool {
    if a == b {
        return true;
    }
    match (single_key_char(a), single_key_char(b)) {
        (Some(ca), Some(cb)) => ca.eq_ignore_ascii_case(&cb),
        _ => false,
    }
}

fn single_key_char(key: &Key) -> Option<char> {
    match key {
        Key::Command(c) => Some(*c),
        Key::Text(s) => {
            let mut it = s.chars();
            let ch = it.next()?;
            if it.next().is_some() { None } else { Some(ch) }
        }
        _ => None,
    }
}

/// Converts Rune [`Mods`] into `boxxy_keybindings::Modifiers`.
#[must_use]
pub fn rune_mods_to_keybindings(mods: Mods) -> Modifiers {
    let mut out = Modifiers::empty();
    if mods.ctrl {
        out.insert(Modifiers::CTRL);
    }
    if mods.shift {
        out.insert(Modifiers::SHIFT);
    }
    if mods.alt {
        out.insert(Modifiers::ALT);
    }
    if mods.logo {
        out.insert(Modifiers::SUPER);
    }
    out
}

/// Converts a Rune [`Key`] into a `boxxy_keybindings::KeyCode` suitable for [`ViController`],
/// preserving uppercase vs. lowercase distinction on character keys (`G` vs `g`, `V` vs `v`).
#[must_use]
pub fn rune_key_to_vi_keycode(key: &Key) -> Option<KeyCode> {
    match key {
        Key::Text(s) => {
            let mut chars = s.chars();
            let ch = chars.next()?;
            if chars.next().is_some() {
                return None;
            }
            if ch == ' ' {
                Some(KeyCode::Space)
            } else {
                Some(KeyCode::Char(ch))
            }
        }
        Key::Command(ch) => {
            if *ch == ' ' {
                Some(KeyCode::Space)
            } else {
                Some(KeyCode::Char(*ch))
            }
        }
        Key::Enter => Some(KeyCode::Return),
        Key::Escape => Some(KeyCode::Escape),
        Key::Backspace => Some(KeyCode::BackSpace),
        Key::Delete => Some(KeyCode::Delete),
        Key::Insert => Some(KeyCode::Insert),
        Key::Tab => Some(KeyCode::Tab),
        Key::Up => Some(KeyCode::Up),
        Key::Down => Some(KeyCode::Down),
        Key::Left => Some(KeyCode::Left),
        Key::Right => Some(KeyCode::Right),
        Key::Home => Some(KeyCode::Home),
        Key::End => Some(KeyCode::End),
        Key::PageUp => Some(KeyCode::PageUp),
        Key::PageDown => Some(KeyCode::PageDown),
        Key::Function(n) => Some(KeyCode::F(*n)),
        _ => None,
    }
}

/// Feeds a plain Rune [`KeyEvent`] directly into [`ViController`] (without physical-key metadata).
pub fn handle_rune_vi_key(controller: &mut ViController, ev: &KeyEvent) -> ViCommand {
    let Some(code) = rune_key_to_vi_keycode(&ev.key) else {
        return ViCommand::None;
    };
    let mods = rune_mods_to_keybindings(ev.mods);
    controller.handle_key(code, mods)
}

/// Feeds a full [`TerminalKeyInput`] into [`ViController`], applying XKB non-Latin layout
/// fallback (`key_base` / `PhysicalKeyCode`) whenever `!controller.is_awaiting_find_char()`
/// so `hjkl`/`w`/`b`/`v`/`V`/`Ctrl+v`/`y`/`g`/`a` work on Russian/Greek/Cyrillic layouts while
/// `f`/`F`/`t`/`T` still accept non-Latin target characters.
pub fn handle_rune_vi_key_input(
    controller: &mut ViController,
    input: &TerminalKeyInput,
) -> ViCommand {
    let awaiting_char = controller.is_awaiting_find_char();
    let primary = rune_key_to_vi_keycode(&input.event.key);

    let resolved_code = if awaiting_char {
        primary
    } else {
        let needs_latin = match primary {
            None => true,
            Some(KeyCode::Char(c)) => !c.is_ascii(),
            Some(_) => false,
        };
        if needs_latin {
            resolve_latin_fallback_char(&input.event, input.key_base, input.physical_key)
                .map(|ch| {
                    if ch == ' ' {
                        KeyCode::Space
                    } else {
                        KeyCode::Char(ch)
                    }
                })
                .or(primary)
        } else {
            primary
        }
    };

    let Some(code) = resolved_code else {
        return ViCommand::None;
    };
    let mods = rune_mods_to_keybindings(input.event.mods);
    controller.handle_key(code, mods)
}

/// Synchronously extracts the logical line under `state.vi_cursor_point` when its entire
/// soft-wrapped span lies within the visible viewport (`0..state.screen_lines`), enabling
/// 0 ms synchronous `Tx::copy` on `yy` / `Y` (returning `None` if soft-wrapped offscreen so
/// `EventLoop`'s `Event::ClipboardStore` handles full offscreen history extraction).
#[must_use]
pub fn extract_visible_vi_yank_line(state: &RenderState) -> Option<String> {
    if state.columns == 0 || state.screen_lines == 0 {
        return None;
    }
    let cur_row = state.vi_cursor_point.line.0 + state.display_offset;
    if cur_row < 0 || cur_row >= state.screen_lines as i32 {
        return None;
    }
    let mut start_row = cur_row as usize;
    while start_row > 0 {
        let prev_end = start_row * state.columns - 1;
        if state
            .cells
            .get(prev_end)
            .is_some_and(|c| c.flags.contains(Flags::WRAPLINE))
        {
            start_row -= 1;
        } else {
            break;
        }
    }
    // If `start_row == 0` and there is scrollback above us (`display_offset < history_size`),
    // we can't be 100% sure the row above viewport row 0 wasn't `WRAPLINE` — defer to EventLoop.
    let history_size = state.total_lines.saturating_sub(state.screen_lines) as i32;
    if start_row == 0 && state.display_offset < history_size {
        return None;
    }

    let mut end_row = cur_row as usize;
    loop {
        let row_last = (end_row + 1) * state.columns - 1;
        let wraps = state
            .cells
            .get(row_last)
            .is_some_and(|c| c.flags.contains(Flags::WRAPLINE));
        if !wraps {
            break;
        }
        if end_row + 1 >= state.screen_lines {
            return None;
        }
        end_row += 1;
    }

    let mut out = String::new();
    for r in start_row..=end_row {
        let slice = state
            .cells
            .get(r * state.columns..(r + 1) * state.columns)?;
        let mut row_str = String::with_capacity(state.columns);
        for cell in slice {
            if cell
                .flags
                .intersects(Flags::WIDE_CHAR_SPACER | Flags::LEADING_WIDE_CHAR_SPACER)
            {
                continue;
            }
            let ch = if cell.c == '\0' { ' ' } else { cell.c };
            row_str.push(ch);
            if let Some(zw) = cell.zerowidth() {
                for &z in zw {
                    row_str.push(z);
                }
            }
        }
        if r == end_row {
            out.push_str(row_str.trim_end_matches(' '));
        } else {
            out.push_str(&row_str);
        }
    }

    if out.trim_matches(['\n', '\r']).is_empty() {
        None
    } else {
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::selection::SelectionType;
    use crate::engine::vi_actions::ViAction;
    use crate::engine::vi_mode::ViMotion;
    use rune::KeyModifierState;

    #[test]
    fn rune_key_events_drive_vi_controller_motions_visual_and_yank() {
        let mut vc = ViController::new();
        vc.toggle();

        let press = |key: Key, mods: Mods| KeyEvent { key, mods };

        assert_eq!(
            handle_rune_vi_key(&mut vc, &press(Key::Text("3".into()), Mods::NONE)),
            ViCommand::None
        );
        assert_eq!(
            handle_rune_vi_key(&mut vc, &press(Key::Text("w".into()), Mods::NONE)),
            ViCommand::Engine(ViAction::Motion(ViMotion::SemanticRight, 3))
        );
        assert_eq!(
            handle_rune_vi_key(&mut vc, &press(Key::Text("V".into()), Mods::SHIFT)),
            ViCommand::Engine(ViAction::ToggleSelection(SelectionType::Lines))
        );
        assert_eq!(
            handle_rune_vi_key(&mut vc, &press(Key::Text("y".into()), Mods::NONE)),
            ViCommand::Engine(ViAction::Yank { exit_after: true })
        );
        assert!(!vc.is_active());
    }

    #[test]
    fn non_latin_layout_resolves_vi_commands_while_preserving_find_char_targets() {
        let mut vc = ViController::new();
        vc.toggle();

        let mk_input = |text: &str, mods: Mods, pk: PhysicalKeyCode| TerminalKeyInput {
            event: KeyEvent {
                key: Key::Text(text.into()),
                mods,
            },
            repeat: false,
            ext_mods: KeyModifierState::default(),
            key_base: None,
            physical_key: Some(pk),
        };

        // Russian layout: physical `KeyW` emits `"ц"` -> resolves to `'w'` (`SemanticRight`)
        assert_eq!(
            handle_rune_vi_key_input(&mut vc, &mk_input("ц", Mods::NONE, PhysicalKeyCode::KeyW)),
            ViCommand::Engine(ViAction::Motion(ViMotion::SemanticRight, 1))
        );

        // Russian layout: physical `KeyF` emits `"а"` -> enters `FindChar` pending op
        assert_eq!(
            handle_rune_vi_key_input(&mut vc, &mk_input("а", Mods::NONE, PhysicalKeyCode::KeyF)),
            ViCommand::None
        );
        assert!(vc.is_awaiting_find_char());

        // Next key `"д"` on physical `KeyL` MUST keep `'д'` instead of mapping to `'l'`!
        assert_eq!(
            handle_rune_vi_key_input(&mut vc, &mk_input("д", Mods::NONE, PhysicalKeyCode::KeyL)),
            ViCommand::Engine(ViAction::FindChar {
                ch: 'д',
                forward: true,
                till: false,
                count: 1,
            })
        );
        assert!(!vc.is_awaiting_find_char());
    }

    #[test]
    fn swallowed_vi_key_matches_even_when_shift_or_ctrl_released_first() {
        let down_y_upper = TerminalKeyInput {
            event: KeyEvent {
                key: Key::Text("Y".into()),
                mods: Mods::SHIFT,
            },
            repeat: false,
            ext_mods: KeyModifierState::default(),
            key_base: Some('y'),
            physical_key: None,
        };
        let up_y_lower = TerminalKeyInput {
            event: KeyEvent {
                key: Key::Text("y".into()),
                mods: Mods::NONE,
            },
            repeat: false,
            ext_mods: KeyModifierState::default(),
            key_base: Some('y'),
            physical_key: None,
        };
        let swallowed = SwallowedViKey::from_input(&down_y_upper);
        assert!(swallowed.matches(&up_y_lower));

        let down_ctrl_c = TerminalKeyInput {
            event: KeyEvent {
                key: Key::Command('c'),
                mods: Mods::CTRL,
            },
            repeat: false,
            ext_mods: KeyModifierState::default(),
            key_base: Some('c'),
            physical_key: Some(PhysicalKeyCode::KeyC),
        };
        let up_plain_c = TerminalKeyInput {
            event: KeyEvent {
                key: Key::Text("c".into()),
                mods: Mods::NONE,
            },
            repeat: false,
            ext_mods: KeyModifierState::default(),
            key_base: Some('c'),
            physical_key: Some(PhysicalKeyCode::KeyC),
        };
        assert!(SwallowedViKey::from_input(&down_ctrl_c).matches(&up_plain_c));
    }
}
