//! Keyboard encoding (legacy xterm/VT100, `modifyOtherKeys`, Kitty Keyboard
//! Protocol `CSI u`), pointer/scroll interactions (high-res touchpad accumulator,
//! mouse reporting `1000`/`1002`/`1003`/`1006`, passive TUI drag tracking),
//! `OSC 22` pointer shapes, idle `Ctrl+hover` URL/path matching, and mouse autohide.

use std::sync::Arc;

use arc_swap::ArcSwap;
use rune::{
    Cursor, Drag, GesturePhase, Key, KeyEvent, KeyModifierState, MagnifyEvent, Modifier, Mods,
    Phase, PhysicalKeyCode, PointerButton, Tx, WheelEvent,
};

use crate::engine::grid::Scroll;
use crate::engine::index::{Column, Direction as VteDirection, Line, Point, Side};
use crate::engine::selection::{Selection, SelectionAdjust};
use crate::engine::term::{RenderState, TermMode};
use crate::engine::vi_actions::ViAction;
use crate::terminal::matcher::{MatchRule, builtin_match_regexes, match_row_cells};
use crate::terminal::{HeadlessTerminal, TerminalBackend};

/// Repeat interval (`25 ms` = `40 Hz`) while dragging selection in the top/bottom edge zone.
pub const AUTOSCROLL_INTERVAL_MS: u64 = 25;
/// Maximum lines scrolled per 25 ms autoscroll tick.
pub const AUTOSCROLL_MAX_LINES_PER_TICK: i32 = 12;
/// Minimum pointer travel in logical points before a single-click initiates drag selection.
pub const SELECTION_DRAG_SLOP_PT: f32 = 3.0;

/// Key event transition type for the Kitty Keyboard Protocol (`REPORT_EVENT_TYPES`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum KeyEventType {
    Press = 1,
    Repeat = 2,
    Release = 3,
}

/// Translates a Rune [`KeyEvent`] (`Press`, `Repeat`, or `Release`) into an ANSI
/// byte sequence for the PTY according to active [`TermMode`] flags.
///
/// Supports:
/// - Legacy xterm/VT100 sequences (`APP_CURSOR`, `DECBKM` backarrow mode `67`,
///   `Shift+Tab`, `Alt+Backspace`, `Ctrl+Backspace`, `Alt+Return`, `F1`–`F12`, C0 controls)
/// - `xterm` `modifyOtherKeys` (`CSI > 4 ; 1/2 m`)
/// - Full Kitty Keyboard Protocol (`CSI u`: `DISAMBIGUATE_ESC_CODES`, `REPORT_EVENT_TYPES`,
///   `REPORT_ALTERNATE_KEYS`, `REPORT_ALL_KEYS_AS_ESC` including standalone modifiers,
///   and `REPORT_ASSOCIATED_TEXT`).
#[must_use]
pub fn translate_rune_key_event(
    ev: &KeyEvent,
    ext_mods: KeyModifierState,
    base_layout_char: Option<char>,
    mode: TermMode,
    event_type: KeyEventType,
) -> Option<Vec<u8>> {
    let report_events = mode.contains(TermMode::REPORT_EVENT_TYPES);
    if event_type == KeyEventType::Release && !report_events {
        return None;
    }

    let ctrl = ev.mods.ctrl;
    let alt = ev.mods.alt;
    let shift = ev.mods.shift;
    let super_mod = ev.mods.logo;
    let hyper_mod = ext_mods.hyper();
    let meta_mod = ext_mods.xkb_meta();
    let caps_lock = ext_mods.caps_lock();
    let ext_mod = super_mod || hyper_mod || meta_mod;

    let is_app_cursor = mode.contains(TermMode::APP_CURSOR);
    let kitty_disambiguate =
        mode.intersects(TermMode::DISAMBIGUATE_ESC_CODES | TermMode::REPORT_ALL_KEYS_AS_ESC);
    let kitty_all_esc = mode.contains(TermMode::REPORT_ALL_KEYS_AS_ESC);
    let modify_other_keys_1 = mode.contains(TermMode::MODIFY_OTHER_KEYS_1);
    let modify_other_keys_2 = mode.contains(TermMode::MODIFY_OTHER_KEYS_2);
    let modify_other_keys = modify_other_keys_1 || modify_other_keys_2;
    let report_alt_keys = mode.contains(TermMode::REPORT_ALTERNATE_KEYS);
    let report_assoc_text = mode.contains(TermMode::REPORT_ASSOCIATED_TEXT);
    let needs_event_suffix = report_events && event_type != KeyEventType::Press;

    // Kitty modifier bitmask: 1 + (1=shift, 2=alt, 4=ctrl, 8=super, 16=hyper, 32=meta, 64=caps_lock).
    let modifier_code: u16 = {
        let mut code = 1u16;
        if shift {
            code += 1;
        }
        if alt {
            code += 2;
        }
        if ctrl {
            code += 4;
        }
        if super_mod {
            code += 8;
        }
        if hyper_mod {
            code += 16;
        }
        if meta_mod {
            code += 32;
        }
        if kitty_all_esc && caps_lock {
            code += 64;
        }
        code
    };

    let has_non_lock_modifier = shift || alt || ctrl || ext_mod;
    let format_mod_param = |mod_code: u16| -> String {
        if needs_event_suffix {
            format!("{}:{}", mod_code, event_type as u8)
        } else if mod_code > 1 {
            format!("{mod_code}")
        } else {
            String::new()
        }
    };
    let mod_param = format_mod_param(modifier_code);

    let encode_csi_u = |out: &mut Vec<u8>, key_code: u32, mod_str: &str| {
        if mod_str.is_empty() {
            out.extend_from_slice(format!("\x1b[{key_code}u").as_bytes());
        } else {
            out.extend_from_slice(format!("\x1b[{key_code};{mod_str}u").as_bytes());
        }
    };

    let encode_modify_other_keys = |out: &mut Vec<u8>, key_code: u32, mod_code: u16| {
        out.extend_from_slice(format!("\x1b[27;{mod_code};{key_code}~").as_bytes());
    };

    let encode_csi_tilde = |out: &mut Vec<u8>, num: u8, mod_str: &str| {
        if mod_str.is_empty() {
            out.extend_from_slice(format!("\x1b[{num}~").as_bytes());
        } else {
            out.extend_from_slice(format!("\x1b[{num};{mod_str}~").as_bytes());
        }
    };

    let encode_csi_letter = |out: &mut Vec<u8>, letter: char, app_mode_ss3: bool, mod_str: &str| {
        if !mod_str.is_empty() {
            out.extend_from_slice(format!("\x1b[1;{mod_str}{letter}").as_bytes());
        } else if app_mode_ss3 {
            out.extend_from_slice(format!("\x1bO{letter}").as_bytes());
        } else {
            out.extend_from_slice(format!("\x1b[{letter}").as_bytes());
        }
    };

    let mut bytes = Vec::new();

    match &ev.key {
        Key::Enter => {
            if (kitty_disambiguate && has_non_lock_modifier) || kitty_all_esc {
                encode_csi_u(&mut bytes, 13, &mod_param);
            } else if event_type == KeyEventType::Release {
                return None;
            } else if modify_other_keys && has_non_lock_modifier {
                encode_modify_other_keys(&mut bytes, 13, modifier_code);
            } else if alt {
                bytes.extend_from_slice(b"\x1b\r");
            } else {
                bytes.push(b'\r');
            }
        }
        Key::Backspace => {
            if (kitty_disambiguate && has_non_lock_modifier) || kitty_all_esc {
                encode_csi_u(&mut bytes, 127, &mod_param);
            } else if event_type == KeyEventType::Release {
                return None;
            } else if modify_other_keys_2 && has_non_lock_modifier {
                encode_modify_other_keys(&mut bytes, 127, modifier_code);
            } else {
                let base = if mode.contains(TermMode::BACKARROW_BS) {
                    0x08
                } else {
                    0x7f
                };
                if alt {
                    bytes.push(0x1b);
                }
                if ctrl {
                    bytes.push(if base == 0x7f { 0x08 } else { 0x7f });
                } else {
                    bytes.push(base);
                }
            }
        }
        Key::Tab => {
            if (kitty_disambiguate && has_non_lock_modifier) || kitty_all_esc {
                encode_csi_u(&mut bytes, 9, &mod_param);
            } else if event_type == KeyEventType::Release {
                return None;
            } else if modify_other_keys && has_non_lock_modifier && !(shift && !ctrl && !alt) {
                encode_modify_other_keys(&mut bytes, 9, modifier_code);
            } else if shift {
                bytes.extend_from_slice(b"\x1b[Z");
            } else if alt {
                bytes.extend_from_slice(b"\x1b\t");
            } else {
                bytes.push(b'\t');
            }
        }
        Key::Escape => {
            if kitty_disambiguate || kitty_all_esc {
                encode_csi_u(&mut bytes, 27, &mod_param);
            } else if event_type == KeyEventType::Release {
                return None;
            } else if modify_other_keys_2 && has_non_lock_modifier {
                encode_modify_other_keys(&mut bytes, 27, modifier_code);
            } else {
                bytes.push(0x1b);
            }
        }
        Key::Up => encode_csi_letter(&mut bytes, 'A', is_app_cursor, &mod_param),
        Key::Down => encode_csi_letter(&mut bytes, 'B', is_app_cursor, &mod_param),
        Key::Right => encode_csi_letter(&mut bytes, 'C', is_app_cursor, &mod_param),
        Key::Left => encode_csi_letter(&mut bytes, 'D', is_app_cursor, &mod_param),
        Key::Home => encode_csi_letter(&mut bytes, 'H', is_app_cursor, &mod_param),
        Key::End => encode_csi_letter(&mut bytes, 'F', is_app_cursor, &mod_param),
        Key::Insert => encode_csi_tilde(&mut bytes, 2, &mod_param),
        Key::Delete => encode_csi_tilde(&mut bytes, 3, &mod_param),
        Key::PageUp => encode_csi_tilde(&mut bytes, 5, &mod_param),
        Key::PageDown => encode_csi_tilde(&mut bytes, 6, &mod_param),
        Key::Function(n) => match n {
            1 => encode_csi_letter(&mut bytes, 'P', true, &mod_param),
            2 => encode_csi_letter(&mut bytes, 'Q', true, &mod_param),
            3 => {
                if kitty_disambiguate || kitty_all_esc {
                    encode_csi_tilde(&mut bytes, 13, &mod_param);
                } else {
                    encode_csi_letter(&mut bytes, 'R', true, &mod_param);
                }
            }
            4 => encode_csi_letter(&mut bytes, 'S', true, &mod_param),
            5 => encode_csi_tilde(&mut bytes, 15, &mod_param),
            6 => encode_csi_tilde(&mut bytes, 17, &mod_param),
            7 => encode_csi_tilde(&mut bytes, 18, &mod_param),
            8 => encode_csi_tilde(&mut bytes, 19, &mod_param),
            9 => encode_csi_tilde(&mut bytes, 20, &mod_param),
            10 => encode_csi_tilde(&mut bytes, 21, &mod_param),
            11 => encode_csi_tilde(&mut bytes, 23, &mod_param),
            12 => encode_csi_tilde(&mut bytes, 24, &mod_param),
            _ => return None,
        },
        Key::Modifier { modifier, pressed } => {
            if !kitty_all_esc {
                return None;
            }
            let eff_type = if *pressed {
                event_type
            } else {
                KeyEventType::Release
            };
            if eff_type == KeyEventType::Release && !report_events {
                return None;
            }
            let mod_str = if report_events && eff_type != KeyEventType::Press {
                format!("{}:{}", modifier_code, eff_type as u8)
            } else if modifier_code > 1 {
                format!("{modifier_code}")
            } else {
                String::new()
            };
            let code = match modifier {
                Modifier::ShiftLeft => 57441,
                Modifier::ControlLeft => 57442,
                Modifier::AltLeft => 57443,
                Modifier::SuperLeft => 57444,
                Modifier::HyperLeft => 57445,
                Modifier::MetaLeft => 57446,
                Modifier::ShiftRight => 57447,
                Modifier::ControlRight => 57448,
                Modifier::AltRight => 57449,
                Modifier::SuperRight => 57450,
                Modifier::HyperRight => 57451,
                Modifier::MetaRight => 57452,
                Modifier::AltGraph => 57453,
                Modifier::Fn | _ => return None,
            };
            encode_csi_u(&mut bytes, code, &mod_str);
        }
        Key::Command(ch) => {
            encode_unicode_key(
                &mut bytes,
                *ch,
                base_layout_char,
                shift,
                alt,
                ctrl,
                ext_mod,
                modifier_code,
                &mod_param,
                kitty_disambiguate,
                kitty_all_esc,
                modify_other_keys_1,
                modify_other_keys_2,
                report_alt_keys,
                report_assoc_text,
                event_type,
            );
        }
        Key::Text(s) => {
            let mut chars = s.chars();
            if let Some(ch) = chars.next()
                && chars.next().is_none()
            {
                encode_unicode_key(
                    &mut bytes,
                    ch,
                    base_layout_char,
                    shift,
                    alt,
                    ctrl,
                    ext_mod,
                    modifier_code,
                    &mod_param,
                    kitty_disambiguate,
                    kitty_all_esc,
                    modify_other_keys_1,
                    modify_other_keys_2,
                    report_alt_keys,
                    report_assoc_text,
                    event_type,
                );
            } else if event_type != KeyEventType::Release && !s.is_empty() {
                bytes.extend_from_slice(s.as_bytes());
            }
        }
        _ => return None,
    }

    if bytes.is_empty() { None } else { Some(bytes) }
}

#[allow(clippy::too_many_arguments)]
fn encode_unicode_key(
    bytes: &mut Vec<u8>,
    ch: char,
    base_layout_char: Option<char>,
    shift: bool,
    alt: bool,
    ctrl: bool,
    ext_mod: bool,
    modifier_code: u16,
    mod_param: &str,
    kitty_disambiguate: bool,
    kitty_all_esc: bool,
    modify_other_keys_1: bool,
    modify_other_keys_2: bool,
    report_alt_keys: bool,
    report_assoc_text: bool,
    event_type: KeyEventType,
) {
    let lower = ch.to_lowercase().next().unwrap_or(ch);
    let shifted_key = (shift && ch != lower).then_some(ch as u32);
    let base_key = base_layout_char.filter(|&b| b != lower).map(|b| b as u32);

    let use_kitty_csi_u = kitty_all_esc || (kitty_disambiguate && (ctrl || alt || ext_mod));
    if use_kitty_csi_u {
        let mut key_field = format!("{}", lower as u32);
        if report_alt_keys {
            match (shifted_key, base_key) {
                (Some(s), Some(b)) => key_field.push_str(&format!(":{s}:{b}")),
                (Some(s), None) => key_field.push_str(&format!(":{s}")),
                (None, Some(b)) => key_field.push_str(&format!("::{b}")),
                (None, None) => {}
            }
        }

        let assoc_text = if report_assoc_text
            && event_type != KeyEventType::Release
            && !ctrl
            && !alt
            && !ext_mod
        {
            Some(ch as u32)
        } else {
            None
        };

        if let Some(txt) = assoc_text {
            let m = if mod_param.is_empty() { "1" } else { mod_param };
            bytes.extend_from_slice(format!("\x1b[{key_field};{m};{txt}u").as_bytes());
        } else if mod_param.is_empty() {
            bytes.extend_from_slice(format!("\x1b[{key_field}u").as_bytes());
        } else {
            bytes.extend_from_slice(format!("\x1b[{key_field};{mod_param}u").as_bytes());
        }
        return;
    }

    if event_type == KeyEventType::Release {
        return;
    }

    // xterm modifyOtherKeys
    if (modify_other_keys_2 && (ctrl || alt || ext_mod)) || (modify_other_keys_1 && ctrl && shift) {
        bytes.extend_from_slice(format!("\x1b[27;{modifier_code};{}~", ch as u32).as_bytes());
        return;
    }

    if ctrl {
        if alt {
            bytes.push(0x1b);
        }
        let b = lower as u32;
        if (u32::from(b'a')..=u32::from(b'z')).contains(&b) {
            bytes.push((b - u32::from(b'a') + 1) as u8);
        } else {
            match ch {
                ' ' | '@' | '2' => bytes.push(0x00),
                '[' | '3' => bytes.push(0x1b),
                '\\' | '4' => bytes.push(0x1c),
                ']' | '5' => bytes.push(0x1d),
                '^' | '6' => bytes.push(0x1e),
                '_' | '/' | '7' => bytes.push(0x1f),
                '?' | '8' => bytes.push(0x7f),
                _ => {
                    let mut utf8 = [0u8; 4];
                    bytes.extend_from_slice(ch.encode_utf8(&mut utf8).as_bytes());
                }
            }
        }
        return;
    }

    if alt {
        bytes.push(0x1b);
    }
    let mut utf8 = [0u8; 4];
    bytes.extend_from_slice(ch.encode_utf8(&mut utf8).as_bytes());
}

/// Maps a Rune [`PhysicalKeyCode`] to its US-Latin ASCII character (`shift`-aware),
/// used as a layout-independent fallback when an active non-Latin XKB layout (e.g.
/// Russian, Greek, Hebrew, Arabic) produces non-ASCII characters under `Ctrl`/`Alt`
/// or in Vi Normal/Visual mode.
#[must_use]
pub const fn physical_key_to_latin_char(code: PhysicalKeyCode, shift: bool) -> Option<char> {
    use PhysicalKeyCode::{
        Backquote, Backslash, BracketLeft, BracketRight, Comma, Digit0, Digit1, Digit2, Digit3,
        Digit4, Digit5, Digit6, Digit7, Digit8, Digit9, Equal, KeyA, KeyB, KeyC, KeyD, KeyE, KeyF,
        KeyG, KeyH, KeyI, KeyJ, KeyK, KeyL, KeyM, KeyN, KeyO, KeyP, KeyQ, KeyR, KeyS, KeyT, KeyU,
        KeyV, KeyW, KeyX, KeyY, KeyZ, Minus, Period, Quote, Semicolon, Slash, Space,
    };
    let ch = match code {
        KeyA => 'a',
        KeyB => 'b',
        KeyC => 'c',
        KeyD => 'd',
        KeyE => 'e',
        KeyF => 'f',
        KeyG => 'g',
        KeyH => 'h',
        KeyI => 'i',
        KeyJ => 'j',
        KeyK => 'k',
        KeyL => 'l',
        KeyM => 'm',
        KeyN => 'n',
        KeyO => 'o',
        KeyP => 'p',
        KeyQ => 'q',
        KeyR => 'r',
        KeyS => 's',
        KeyT => 't',
        KeyU => 'u',
        KeyV => 'v',
        KeyW => 'w',
        KeyX => 'x',
        KeyY => 'y',
        KeyZ => 'z',
        Digit0 => return Some(if shift { ')' } else { '0' }),
        Digit1 => return Some(if shift { '!' } else { '1' }),
        Digit2 => return Some(if shift { '@' } else { '2' }),
        Digit3 => return Some(if shift { '#' } else { '3' }),
        Digit4 => return Some(if shift { '$' } else { '4' }),
        Digit5 => return Some(if shift { '%' } else { '5' }),
        Digit6 => return Some(if shift { '^' } else { '6' }),
        Digit7 => return Some(if shift { '&' } else { '7' }),
        Digit8 => return Some(if shift { '*' } else { '8' }),
        Digit9 => return Some(if shift { '(' } else { '9' }),
        Minus => return Some(if shift { '_' } else { '-' }),
        Equal => return Some(if shift { '+' } else { '=' }),
        BracketLeft => return Some(if shift { '{' } else { '[' }),
        BracketRight => return Some(if shift { '}' } else { ']' }),
        Backslash => return Some(if shift { '|' } else { '\\' }),
        Semicolon => return Some(if shift { ':' } else { ';' }),
        Quote => return Some(if shift { '"' } else { '\'' }),
        Backquote => return Some(if shift { '~' } else { '`' }),
        Comma => return Some(if shift { '<' } else { ',' }),
        Period => return Some(if shift { '>' } else { '.' }),
        Slash => return Some(if shift { '?' } else { '/' }),
        Space => return Some(' '),
        _ => return None,
    };
    Some(if shift { ch.to_ascii_uppercase() } else { ch })
}

/// Resolves an ASCII Latin fallback character for `ev` by preferring `key_base` when
/// ASCII (preserving Dvorak/Colemak/AZERTY layouts) and falling back to `physical_key`
/// when `key_base` is non-ASCII or absent (supporting Russian/Greek/Cyrillic layouts).
#[must_use]
pub fn resolve_latin_fallback_char(
    ev: &KeyEvent,
    key_base: Option<char>,
    physical_key: Option<PhysicalKeyCode>,
) -> Option<char> {
    if let Some(base) = key_base.filter(|c| c.is_ascii_graphic() || *c == ' ') {
        if ev.mods.shift && base.is_ascii_lowercase() {
            return Some(base.to_ascii_uppercase());
        }
        return Some(base);
    }
    physical_key.and_then(|pk| physical_key_to_latin_char(pk, ev.mods.shift))
}

/// Resolves `(effective_key_event, kitty_base_layout_char)` for PTY translation:
/// - Under `TermMode::REPORT_ALTERNATE_KEYS`, keeps the non-Latin character in `effective_ev`
///   and populates `base_layout_char` (`::base` in `CSI u`).
/// - Otherwise, when `Ctrl`/`Alt`/`Super`/`Hyper`/`Meta` is held and `ev.key` produced a
///   non-ASCII character, substitutes the Latin fallback character so `Ctrl+C`, `Ctrl+D`,
///   `Ctrl+Z`, `Alt+B`, `Alt+F` work on every XKB layout.
#[must_use]
pub fn resolve_key_for_pty(
    ev: &KeyEvent,
    ext_mods: KeyModifierState,
    key_base: Option<char>,
    physical_key: Option<PhysicalKeyCode>,
    mode: TermMode,
) -> (KeyEvent, Option<char>) {
    let single_char = match &ev.key {
        Key::Command(c) => Some(*c),
        Key::Text(s) => {
            let mut it = s.chars();
            let first = it.next();
            if it.next().is_some() { None } else { first }
        }
        _ => None,
    };

    let unshifted_latin = key_base
        .filter(char::is_ascii_graphic)
        .map(|c| c.to_ascii_lowercase())
        .or_else(|| physical_key.and_then(|pk| physical_key_to_latin_char(pk, false)));

    if mode.contains(TermMode::REPORT_ALTERNATE_KEYS) {
        let base = if single_char.is_some_and(|c| !c.is_ascii()) {
            unshifted_latin
        } else {
            key_base
                .filter(char::is_ascii_graphic)
                .map(|c| c.to_ascii_lowercase())
        };
        return (ev.clone(), base);
    }

    let has_cmd_mod =
        ev.mods.ctrl || ev.mods.alt || ev.mods.logo || ext_mods.hyper() || ext_mods.xkb_meta();
    if has_cmd_mod
        && single_char.is_some_and(|c| !c.is_ascii())
        && let Some(latin) = resolve_latin_fallback_char(ev, key_base, physical_key)
    {
        let mut mapped = ev.clone();
        mapped.key = Key::Text(latin.to_string());
        return (mapped, None);
    }

    (ev.clone(), None)
}

/// Complete keyboard metadata captured from Rune's `KeyEvent` + `Tx` for terminal key handling.
#[derive(Clone, Debug)]
pub struct TerminalKeyInput {
    pub event: KeyEvent,
    pub repeat: bool,
    pub ext_mods: KeyModifierState,
    pub key_base: Option<char>,
    pub physical_key: Option<PhysicalKeyCode>,
}

impl TerminalKeyInput {
    #[must_use]
    pub fn from_rune(ev: &KeyEvent, tx: &Tx) -> Self {
        Self {
            event: ev.clone(),
            repeat: tx.key_repeat(),
            ext_mods: tx.key_modifier_state(),
            key_base: tx.key_base(),
            physical_key: tx.physical_key(),
        }
    }
}

/// Outcome of processing a terminal-focused key event in [`super::TerminalViewState`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TerminalKeyOutcome {
    NotHandled,
    Consumed,
    /// `Shift + Arrow/Home/End` adjusted the active selection; caller should offer `PRIMARY`.
    SelectionAdjusted,
    /// `Ctrl + Insert` requested copying active selection to clipboard.
    CopyClipboard,
    /// `Shift + Insert` requested pasting from `PRIMARY`.
    PastePrimary,
    /// Vi mode processed a count, prefix, motion, visual toggle, or exit (refresh `.vi-mode-osd`).
    ViUpdated,
    /// Vi mode yanked text (`y`, `yy`, `Y`); carries `Some(text)` when extracted synchronously.
    ViYank(Option<String>),
    /// Vi mode pressed `/` (`forward = true`) or `?` (`forward = false`).
    ViStartSearch {
        forward: bool,
    },
    /// Vi mode pressed `n` or `N` (`forward` resolved against `ViController::last_search_forward`).
    ViSearchNext {
        forward: bool,
    },
    /// Vi mode pressed `*` (`forward = true`) or `#` (`forward = false`); `sync_word` is `Some`
    /// when evaluated synchronously on [`HeadlessPointerTarget`].
    ViSearchWord {
        forward: bool,
        sync_word: Option<String>,
    },
    /// Vi mode pressed `Enter` or `gx`; `sync_uri` is `Some` on synchronous targets.
    ViOpenLink {
        sync_uri: Option<String>,
    },
    /// Vi mode pressed `a` (Ask Boxxy-Claw); `sync_text` is `Some` on synchronous targets.
    ViAskClaw {
        sync_text: Option<String>,
    },
}

/// Maps Kitty `OSC 22` CSS / X11 cursor names to Rune [`Cursor`] variants.
#[must_use]
pub fn osc22_to_rune_cursor(name: &str) -> Cursor {
    match name {
        "none" | "hidden" => Cursor::Hidden,
        "pointer" | "hand" | "hand2" => Cursor::Pointer,
        "text" | "xterm" | "ibeam" | "vertical-text" => Cursor::Text,
        "crosshair" | "cross" => Cursor::Crosshair,
        "cell" | "plus" => Cursor::Cell,
        "grab" | "openhand" => Cursor::Grab,
        "grabbing" | "closedhand" => Cursor::Grabbing,
        "not-allowed" | "no-drop" | "forbidden" => Cursor::NotAllowed,
        "move" | "fleur" => Cursor::Move,
        "all-scroll" => Cursor::AllScroll,
        "alias" | "link" => Cursor::Alias,
        "copy" => Cursor::Copy,
        "help" | "question_arrow" => Cursor::Help,
        "progress" | "half-busy" | "left_ptr_watch" => Cursor::Progress,
        "wait" | "watch" => Cursor::Wait,
        "zoom-in" => Cursor::ZoomIn,
        "zoom-out" => Cursor::ZoomOut,
        "col-resize" | "sb_h_double_arrow" => Cursor::ResizeColumn,
        "row-resize" | "sb_v_double_arrow" => Cursor::ResizeRow,
        "ew-resize" => Cursor::ResizeEw,
        "ns-resize" => Cursor::ResizeNs,
        "nwse-resize" | "nw-resize" | "se-resize" => Cursor::ResizeNwse,
        "nesw-resize" | "ne-resize" | "sw-resize" => Cursor::ResizeNesw,
        "n-resize" | "top_side" => Cursor::ResizeN,
        "e-resize" | "right_side" => Cursor::ResizeE,
        "s-resize" | "bottom_side" => Cursor::ResizeS,
        "w-resize" | "left_side" => Cursor::ResizeW,
        _ => Cursor::Default,
    }
}

/// Maps a Rune [`PointerButton`] to a terminal [`MouseButton`].
#[inline]
#[must_use]
pub const fn rune_button_to_mouse_button(button: PointerButton) -> Option<MouseButton> {
    match button {
        PointerButton::Primary => Some(MouseButton::Left),
        PointerButton::Middle => Some(MouseButton::Middle),
        PointerButton::Secondary => Some(MouseButton::Right),
        _ => None,
    }
}

/// Converts widget-local logical pixel coordinates `(x, y)` into a viewport selection
/// endpoint `(row, Column, Side)`, snapping to `(0, Column(0), Side::Left)` when dragged
/// above the viewport and `(lines - 1, Column(cols - 1), Side::Right)` when dragged below.
#[inline]
#[must_use]
pub fn pixel_to_selection_point(
    x: f32,
    y: f32,
    padding: f32,
    char_width: f32,
    char_height: f32,
    cols: usize,
    lines: usize,
) -> (usize, Column, Side) {
    let cols = cols.max(1);
    let lines = lines.max(1);
    if char_width <= 0.0 || char_height <= 0.0 {
        return (0, Column(0), Side::Left);
    }

    let raw_row = ((y - padding) / char_height).floor() as isize;
    if raw_row < 0 {
        return (0, Column(0), Side::Left);
    }
    if raw_row >= lines as isize {
        return (lines - 1, Column(cols - 1), Side::Right);
    }

    let row = raw_row as usize;
    let cell_x = (x - padding) / char_width;
    if cell_x < 0.0 {
        (row, Column(0), Side::Left)
    } else if cell_x >= cols as f32 {
        (row, Column(cols - 1), Side::Right)
    } else {
        let col = (cell_x.floor() as usize).min(cols - 1);
        let side = if (cell_x - cell_x.floor()) > 0.5 {
            Side::Right
        } else {
            Side::Left
        };
        (row, Column(col), side)
    }
}

/// Computes the vertical autoscroll line delta (positive = scroll up into history,
/// negative = scroll down toward bottom) when the pointer is pushed into or beyond
/// the top/bottom terminal edge zones (`1..=12` lines per 25 ms tick).
#[inline]
#[must_use]
pub fn calculate_autoscroll_delta(
    y: f32,
    start_y: f32,
    height: f32,
    padding: f32,
    char_height: f32,
) -> i32 {
    if char_height <= 0.0 || height <= 0.0 {
        return 0;
    }

    let edge_band = (padding + char_height).max(20.0);
    let top_zone = edge_band;
    let bottom_zone = (height - edge_band).max(top_zone);

    if y < top_zone {
        let dragged_up =
            start_y >= top_zone || (start_y - y) > char_height * 0.35 || y <= padding.max(4.0);
        if dragged_up {
            let dist = top_zone - y;
            return ((dist / (char_height * 0.65)).ceil() as i32)
                .clamp(1, AUTOSCROLL_MAX_LINES_PER_TICK);
        }
    } else if y > bottom_zone {
        let dragged_down = start_y <= bottom_zone
            || (y - start_y) > char_height * 0.35
            || y >= height - padding.max(4.0);
        if dragged_down {
            let dist = y - bottom_zone;
            let speed = ((dist / (char_height * 0.65)).ceil() as i32)
                .clamp(1, AUTOSCROLL_MAX_LINES_PER_TICK);
            return -speed;
        }
    }

    0
}

/// Snapshot of a Rune `El::on_drag` event for terminal pointer gesture processing.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct PointerDragInput {
    pub phase: Phase,
    pub button: PointerButton,
    pub x: f32,
    pub y: f32,
    pub start_x: f32,
    pub start_y: f32,
    pub pane_width: f32,
    pub pane_height: f32,
    pub clicks: u32,
    pub press_mods: Mods,
    pub live_mods: Mods,
    pub cancelled: bool,
}

impl PointerDragInput {
    #[inline]
    #[must_use]
    pub fn from_rune(d: &Drag, tx: &Tx, pane_width: f32, pane_height: f32) -> Self {
        Self {
            phase: d.phase,
            button: tx.button(),
            x: d.x,
            y: d.y,
            start_x: d.start_x,
            start_y: d.start_y,
            pane_width,
            pane_height,
            clicks: d.clicks.max(1),
            press_mods: d.press_mods(),
            live_mods: tx.mods(),
            cancelled: d.cancelled(),
        }
    }
}

/// High-level UI side effect requested after [`super::TerminalViewState::handle_pointer_drag`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PointerDragOutcome {
    None,
    /// Arm `tx.drag_repeat_after(Duration::from_millis(AUTOSCROLL_INTERVAL_MS))` for 40 Hz edge autoscroll.
    ArmAutoscroll,
    /// Selection drag or multi-click completed: publish selected text to `PRIMARY` and clipboard.
    PublishSelection,
    /// Middle mouse button released in normal mode: paste from `PRIMARY` (with clipboard fallback).
    MiddleClickPaste,
    /// Unmodified `Ctrl + Click` released without dragging at `(col, row)`.
    CtrlClick {
        col: usize,
        row: usize,
    },
    /// Unmodified `Shift + Click` released without dragging at `(col, row)`.
    ShiftClick {
        col: usize,
        row: usize,
    },
    /// `OSC 133` prompt click-to-move-cursor navigation sequence was written to the PTY.
    Osc133Moved,
    /// Vi cursor moved via `ViAction::GotoPoint`.
    ViMoved,
}

/// Abstract terminal surface target driven by pointer/selection/mouse-report gestures.
///
/// Implemented for live async [`TerminalBackend`]s, deterministic synchronous
/// [`HeadlessPointerTarget`]s in headless Rune `Runtime` tests, and [`NoopPointerTarget`]
/// for unattached static preview panes.
pub trait TerminalPointerTarget {
    fn render_state(&self) -> Arc<RenderState>;
    fn has_selection(&self) -> bool;
    fn set_selection(&mut self, sel: Option<Selection>);
    fn adjust_selection(&mut self, adjust: SelectionAdjust);
    fn update_selection_viewport(&mut self, row: usize, col: Column, side: Side);
    fn scroll_and_update_selection(&mut self, scroll: Scroll, row: usize, col: Column, side: Side);
    fn scroll_display(&mut self, scroll: Scroll);
    fn scroll_to_prompt(&mut self, direction: VteDirection);
    fn vi_goto_point(&mut self, point: Point);
    fn vi_action(&mut self, action: ViAction) -> Option<String> {
        if let ViAction::GotoPoint(pt) = action {
            self.vi_goto_point(pt);
        }
        None
    }
    fn search_scrollback(
        &mut self,
        _pattern: String,
        _direction: VteDirection,
        _case_insensitive: bool,
        _wrap_around: bool,
    ) {
    }
    fn vi_search_word_sync(&mut self, _direction: VteDirection) -> Option<String> {
        None
    }
    fn vi_open_link_sync(&mut self) -> Option<String> {
        None
    }
    fn vi_extract_for_claw_sync(&mut self) -> Option<String> {
        None
    }
    fn is_sync_target(&self) -> bool {
        false
    }
    fn write_pty(&mut self, bytes: Vec<u8>);
    fn request_async_copy_selection(&mut self) {}
}

impl TerminalPointerTarget for TerminalBackend {
    #[inline]
    fn render_state(&self) -> Arc<RenderState> {
        self.render_state.load_full()
    }

    #[inline]
    fn has_selection(&self) -> bool {
        Self::has_selection(self)
    }

    #[inline]
    fn set_selection(&mut self, sel: Option<Selection>) {
        Self::set_selection(self, sel);
    }

    #[inline]
    fn adjust_selection(&mut self, adjust: SelectionAdjust) {
        Self::adjust_selection(self, adjust);
        Self::copy_selection(self, crate::engine::term::ClipboardType::Selection);
    }

    #[inline]
    fn update_selection_viewport(&mut self, row: usize, col: Column, side: Side) {
        Self::update_selection_viewport(self, row, col, side);
    }

    #[inline]
    fn scroll_and_update_selection(&mut self, scroll: Scroll, row: usize, col: Column, side: Side) {
        Self::scroll_and_update_selection(self, scroll, row, col, side);
    }

    #[inline]
    fn scroll_display(&mut self, scroll: Scroll) {
        Self::scroll_display(self, scroll);
    }

    #[inline]
    fn scroll_to_prompt(&mut self, direction: VteDirection) {
        Self::scroll_to_prompt(self, direction);
    }

    #[inline]
    fn vi_goto_point(&mut self, point: Point) {
        Self::vi_action(self, ViAction::GotoPoint(point));
    }

    #[inline]
    fn vi_action(&mut self, action: ViAction) -> Option<String> {
        Self::vi_action(self, action);
        None
    }

    #[inline]
    fn search_scrollback(
        &mut self,
        pattern: String,
        direction: VteDirection,
        case_insensitive: bool,
        wrap_around: bool,
    ) {
        Self::search(self, pattern, direction, case_insensitive, wrap_around);
    }

    #[inline]
    fn write_pty(&mut self, bytes: Vec<u8>) {
        Self::write_to_pty(self, bytes);
    }

    #[inline]
    fn request_async_copy_selection(&mut self) {
        Self::copy_selection(self, crate::engine::term::ClipboardType::Selection);
        Self::copy_selection(self, crate::engine::term::ClipboardType::Clipboard);
    }
}

/// Read-only fallback target for panes that have not yet attached a live `TerminalBackend`.
pub struct NoopPointerTarget<'a>(pub &'a Arc<ArcSwap<RenderState>>);

impl TerminalPointerTarget for NoopPointerTarget<'_> {
    fn render_state(&self) -> Arc<RenderState> {
        self.0.load_full()
    }
    fn has_selection(&self) -> bool {
        self.0.load().selection_range.is_some()
    }
    fn set_selection(&mut self, _sel: Option<Selection>) {}
    fn adjust_selection(&mut self, _adjust: SelectionAdjust) {}
    fn update_selection_viewport(&mut self, _row: usize, _col: Column, _side: Side) {}
    fn scroll_and_update_selection(
        &mut self,
        _scroll: Scroll,
        _row: usize,
        _col: Column,
        _side: Side,
    ) {
    }
    fn scroll_display(&mut self, _scroll: Scroll) {}
    fn scroll_to_prompt(&mut self, _direction: VteDirection) {}
    fn vi_goto_point(&mut self, _point: Point) {}
    fn write_pty(&mut self, _bytes: Vec<u8>) {}
}

/// Synchronous in-memory pointer target wrapping [`HeadlessTerminal`] for deterministic
/// headless Rune `Runtime` gesture tests (zero async channel latency).
pub struct HeadlessPointerTarget<'a> {
    pub term: &'a mut HeadlessTerminal,
    pub render_state: &'a Arc<ArcSwap<RenderState>>,
    pub pty_writes: &'a mut Vec<Vec<u8>>,
    pub next_gen: u64,
}

impl<'a> HeadlessPointerTarget<'a> {
    pub fn new(
        term: &'a mut HeadlessTerminal,
        render_state: &'a Arc<ArcSwap<RenderState>>,
        pty_writes: &'a mut Vec<Vec<u8>>,
    ) -> Self {
        let next_gen = render_state.load().generation.wrapping_add(1);
        Self {
            term,
            render_state,
            pty_writes,
            next_gen,
        }
    }

    fn sync_snapshot(&mut self) {
        let mut snap = RenderState::default();
        snap.update_from(&mut self.term.term, self.next_gen);
        self.next_gen = self.next_gen.wrapping_add(1);
        self.render_state.store(Arc::new(snap));
    }
}

impl TerminalPointerTarget for HeadlessPointerTarget<'_> {
    fn render_state(&self) -> Arc<RenderState> {
        self.render_state.load_full()
    }

    fn has_selection(&self) -> bool {
        self.term
            .term
            .selection
            .as_ref()
            .is_some_and(|s| !s.is_empty())
    }

    fn set_selection(&mut self, sel: Option<Selection>) {
        self.term.term.selection = sel;
        self.sync_snapshot();
    }

    fn adjust_selection(&mut self, adjust: SelectionAdjust) {
        if self.term.term.adjust_selection(adjust) {
            self.sync_snapshot();
        }
    }

    fn update_selection_viewport(&mut self, row: usize, col: Column, side: Side) {
        let offset = self.term.term.grid().display_offset() as i32;
        let pt = Point::new(Line(row as i32 - offset), col);
        if let Some(ref mut sel) = self.term.term.selection {
            sel.update(pt, side);
        }
        self.sync_snapshot();
    }

    fn scroll_and_update_selection(&mut self, scroll: Scroll, row: usize, col: Column, side: Side) {
        self.term.term.scroll_display(scroll);
        let offset = self.term.term.grid().display_offset() as i32;
        let pt = Point::new(Line(row as i32 - offset), col);
        if let Some(ref mut sel) = self.term.term.selection {
            sel.update(pt, side);
        }
        self.sync_snapshot();
    }

    fn scroll_display(&mut self, scroll: Scroll) {
        self.term.term.scroll_display(scroll);
        self.sync_snapshot();
    }

    fn scroll_to_prompt(&mut self, direction: VteDirection) {
        if self.term.term.scroll_to_prompt(direction) {
            self.sync_snapshot();
        }
    }

    fn vi_goto_point(&mut self, point: Point) {
        self.term.term.vi_apply_action(ViAction::GotoPoint(point));
        self.sync_snapshot();
    }

    fn vi_action(&mut self, action: ViAction) -> Option<String> {
        let outcome = self.term.term.vi_apply_action(action);
        if outcome.needs_render {
            self.sync_snapshot();
        }
        outcome.clipboard_text
    }

    fn search_scrollback(
        &mut self,
        pattern: String,
        direction: VteDirection,
        case_insensitive: bool,
        wrap_around: bool,
    ) {
        use crate::engine::grid::Dimensions;
        use crate::engine::index::Boundary;
        use crate::engine::selection::SelectionType;

        let Ok(mut searcher) =
            crate::engine::term::search::RegexSearch::new(&pattern, case_insensitive)
        else {
            return;
        };
        let is_vi = self.term.term.mode().contains(TermMode::VI);
        let display_offset = self.term.term.grid().display_offset() as i32;
        let mut origin = if direction == VteDirection::Right {
            Point::new(Line(-display_offset), Column(0))
        } else {
            Point::new(
                Line(self.term.term.screen_lines() as i32 - 1 - display_offset),
                self.term.term.last_column(),
            )
        };
        let mut at_unwrapped_end = false;
        if is_vi {
            let cur = self.term.term.vi_mode_cursor.point;
            let boundary = if wrap_around {
                Boundary::None
            } else {
                Boundary::Grid
            };
            if direction == VteDirection::Right {
                let last = Point::new(
                    self.term.term.bottommost_line(),
                    self.term.term.last_column(),
                );
                if cur >= last && !wrap_around {
                    at_unwrapped_end = true;
                }
                origin = cur.add(&self.term.term, boundary, 1);
            } else {
                let first = Point::new(self.term.term.topmost_line(), Column(0));
                if cur <= first && !wrap_around {
                    at_unwrapped_end = true;
                }
                origin = cur.sub(&self.term.term, boundary, 1);
            }
        } else if let Some(ref sel) = self.term.term.selection
            && let Some(range) = sel.to_range(&self.term.term)
        {
            if direction == VteDirection::Right {
                let last = Point::new(
                    self.term.term.bottommost_line(),
                    self.term.term.last_column(),
                );
                if range.end >= last && !wrap_around {
                    at_unwrapped_end = true;
                }
                origin = range.end.add(&self.term.term, Boundary::Grid, 1);
            } else {
                let first = Point::new(self.term.term.topmost_line(), Column(0));
                if range.start <= first && !wrap_around {
                    at_unwrapped_end = true;
                }
                origin = range.start.sub(&self.term.term, Boundary::Grid, 1);
            }
        }

        if at_unwrapped_end {
            return;
        }
        if let Some(m) = self
            .term
            .term
            .search_next(&mut searcher, origin, direction, Side::Left, None)
            .filter(|m| {
                wrap_around
                    || match direction {
                        VteDirection::Right => *m.start() >= origin,
                        VteDirection::Left => *m.start() <= origin,
                    }
            })
        {
            if is_vi {
                self.term.term.vi_jump_to_match(*m.start());
            } else {
                let mut sel = Selection::new(SelectionType::Simple, *m.start(), Side::Left);
                sel.update(*m.end(), Side::Right);
                self.term.term.selection = Some(sel);
                self.term.term.scroll_to_point(*m.start());
            }
            self.sync_snapshot();
        }
    }

    fn vi_search_word_sync(&mut self, direction: VteDirection) -> Option<String> {
        use crate::engine::index::Boundary;

        let (word, start, end) = self.term.term.vi_word_span_at_cursor()?;
        let escaped = crate::engine::vi_actions::build_word_search_regex(&word);
        if let Ok(mut searcher) = crate::engine::term::search::RegexSearch::new(&escaped, false) {
            let origin = if direction == VteDirection::Right {
                end.add(&self.term.term, Boundary::None, 1)
            } else {
                start.sub(&self.term.term, Boundary::None, 1)
            };
            if let Some(m) =
                self.term
                    .term
                    .search_next(&mut searcher, origin, direction, Side::Left, None)
            {
                self.term.term.vi_jump_to_match(*m.start());
                self.sync_snapshot();
            }
        }
        Some(word)
    }

    fn vi_open_link_sync(&mut self) -> Option<String> {
        self.term.term.vi_hyperlink_at_cursor()
    }

    fn vi_extract_for_claw_sync(&mut self) -> Option<String> {
        self.term.term.vi_extract_for_claw()
    }

    fn is_sync_target(&self) -> bool {
        true
    }

    fn write_pty(&mut self, bytes: Vec<u8>) {
        if !bytes.is_empty() {
            self.pty_writes.push(bytes);
        }
    }
}

/// Mouse button identifiers for SGR/X10 terminal mouse reporting.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MouseButton {
    Left = 0,
    Middle = 1,
    Right = 2,
    WheelUp = 64,
    WheelDown = 65,
}

/// Result of processing a scroll delta on `TerminalView`.
#[derive(Clone, Debug, PartialEq)]
pub enum ScrollOutcome {
    /// Scroll viewport history by `Scroll::Delta(lines)`.
    History(Scroll),
    /// Write mouse wheel reports (`MOUSE_MODE`) or arrow keys (`ALTERNATE_SCROLL`) to PTY.
    PtyBytes(Vec<u8>),
    /// Adjust terminal font zoom by `steps` (`> 0.0` zooms in, `< 0.0` zooms out).
    ZoomSteps(f32),
    /// Delta accumulated below 1 line threshold (no action yet).
    None,
}

/// Pointer, high-resolution touchpad scroll, mouse reporting, passive TUI drag,
/// `Ctrl+hover` URL/regex matching, and mouse-autohide state for a single `TerminalView`.
pub struct PointerInputState {
    /// Fractional line accumulator for Wayland smooth touchpad scrolling.
    pub scroll_accumulator: f64,
    /// Whether a pointer button gesture is currently pressed on this surface.
    pub mouse_pressed: bool,
    /// Active mouse button for the in-flight drag gesture.
    pub active_button: Option<MouseButton>,
    /// Latest widget-local pointer position `(x, y)` in logical points.
    pub mouse_pos: Option<(f32, f32)>,
    /// Initial press position `(start_x, start_y)` for 3 pt drag-slop & edge autoscroll.
    pub drag_start_pos: Option<(f32, f32)>,
    /// `true` once the pointer moved >= 3 pt or initiated a multi-click / `Shift+Click` selection.
    pub selection_dragged: bool,
    /// Last viewport selection endpoint `(row, col, side)` applied during the active drag.
    pub last_selection_point: Option<(usize, Column, Side)>,
    /// `true` when the active press/drag gesture is owned by a TUI app (`MOUSE_MODE && !Shift`).
    pub gesture_owned_by_app: bool,
    /// Last reported `(col, row)` for `MOUSE_DRAG` (`1002`) / `MOUSE_MOTION` (`1003`) dedup.
    pub last_reported_cell: Option<(usize, usize)>,
    /// Passive TUI drag endpoints recorded while `MOUSE_MODE` is active without `Shift`.
    pub tui_drag_start: Option<(usize, usize)>,
    pub tui_drag_end: Option<(usize, usize)>,
    /// Most recent `OSC 52` clipboard payload stored by a TUI app.
    pub last_osc52_text: Option<String>,
    /// Fallback `OSC 52` clipboard payload preserved across Wayland empty-clipboard reads.
    pub osc52_clipboard_fallback: Option<String>,
    /// Compiled URL/path regex rules for `Ctrl+hover` link matching.
    pub match_rules: Vec<MatchRule>,
    /// Whether pointer is currently hidden due to typing (`mouse_autohide`).
    pub pointer_hidden_by_typing: bool,
    pub mouse_autohide: bool,
}

impl Default for PointerInputState {
    fn default() -> Self {
        let match_rules = builtin_match_regexes()
            .into_iter()
            .enumerate()
            .map(|(idx, re)| MatchRule {
                id: (idx + 1) as i32,
                regex: re.clone(),
                cursor_name: "pointer".to_string(),
            })
            .collect();
        Self {
            scroll_accumulator: 0.0,
            mouse_pressed: false,
            active_button: None,
            mouse_pos: None,
            drag_start_pos: None,
            selection_dragged: false,
            last_selection_point: None,
            gesture_owned_by_app: false,
            last_reported_cell: None,
            tui_drag_start: None,
            tui_drag_end: None,
            last_osc52_text: None,
            osc52_clipboard_fallback: None,
            match_rules,
            pointer_hidden_by_typing: false,
            mouse_autohide: false,
        }
    }
}

impl PointerInputState {
    /// Uses `pattern` for the paths in the terminal, or the built-in one for `None` and for a
    /// pattern that is not valid. URLs always count.
    pub fn set_path_regex(&mut self, pattern: Option<&str>) {
        let [.., builtin] = builtin_match_regexes();
        let Some(rule) = self.match_rules.last_mut() else {
            return;
        };
        if rule.regex.as_str() != pattern.unwrap_or(builtin.as_str()) {
            rule.regex = pattern
                .and_then(|p| regex::Regex::new(p).ok())
                .unwrap_or_else(|| builtin.clone());
        }
    }

    /// Processes a vertical scroll delta (`delta_lines > 0` = scroll down, `< 0` = scroll up)
    /// with instant direction-reversal reset across history, `MOUSE_MODE`, and `ALTERNATE_SCROLL`.
    pub fn handle_scroll(
        &mut self,
        delta_lines: f64,
        col: usize,
        row: usize,
        mods: Mods,
        mode: TermMode,
        is_alt_screen: bool,
    ) -> ScrollOutcome {
        self.handle_scroll_with_options(
            delta_lines,
            true,
            false,
            false,
            col,
            row,
            mods,
            mode,
            is_alt_screen,
        )
    }

    /// Processes a Rune [`WheelEvent`] (`ev.precise` touchpad pixel deltas vs discrete
    /// `ev.ticks * 3.0` wheel notches, `GesturePhase::Ended` accumulator reset, `Ctrl+Wheel`
    /// zoom, `invert_scroll`, clamped `MOUSE_MODE` `1..=5` bursts, and `ALTERNATE_SCROLL`
    /// `1..=15` cursor keys).
    #[allow(clippy::too_many_arguments)]
    pub fn handle_rune_wheel(
        &mut self,
        ev: &WheelEvent,
        char_height: f32,
        invert_scroll: bool,
        is_vi: bool,
        col: usize,
        row: usize,
        mode: TermMode,
        is_alt_screen: bool,
    ) -> ScrollOutcome {
        if ev.cancelled {
            self.scroll_accumulator = 0.0;
            return ScrollOutcome::None;
        }

        // Ctrl + Wheel always zooms (even when a TUI app owns MOUSE_MODE).
        if ev.mods.ctrl && !ev.mods.alt && !ev.mods.logo {
            let v_dy = ev.unrouted_dy.unwrap_or(ev.dy);
            let steps = ev.ticks.unwrap_or_else(|| v_dy / 40.0);
            if ev.phase == GesturePhase::Ended {
                self.scroll_accumulator = 0.0;
            }
            return if steps.is_finite() && steps.abs() > 1e-4 {
                ScrollOutcome::ZoomSteps(steps)
            } else {
                ScrollOutcome::None
            };
        }

        // In Rune's `WheelEvent`, positive `ticks` / `dy` moves content down (scrolling UP into
        // earlier scrollback history); negate into `delta_lines` (`< 0` = wheel up, `> 0` = down).
        // Read `unrouted_dy` so `Shift + Wheel` (re-routed horizontally by Rune) still scrolls
        // vertical scrollback when overriding TUI `MOUSE_MODE`!
        let is_surface = ev.ticks.is_none();
        let delta_lines = if let Some(t) = ev.ticks {
            -f64::from(t) * 3.0
        } else {
            let v_dy = ev.unrouted_dy.unwrap_or(ev.dy);
            -f64::from(v_dy / char_height.max(1.0))
        };

        let outcome = self.handle_scroll_with_options(
            delta_lines,
            is_surface,
            invert_scroll,
            is_vi,
            col,
            row,
            ev.mods,
            mode,
            is_alt_screen,
        );

        if ev.phase == GesturePhase::Ended {
            self.scroll_accumulator = 0.0;
        }

        outcome
    }

    /// Converts a Rune [`MagnifyEvent`] (trackpad two-finger pinch or `Ctrl + Wheel`) into
    /// a multiplicative font zoom factor.
    #[inline]
    #[must_use]
    pub fn magnify_to_zoom_factor(ev: &MagnifyEvent) -> Option<f32> {
        if ev.cancelled {
            return None;
        }
        let factor = if ev.wheel {
            if let Some(t) = ev.ticks {
                1.1_f32.powf(t)
            } else {
                1.0 + ev.delta
            }
        } else {
            1.0 + ev.delta
        };
        (factor.is_finite() && factor > 0.05 && (factor - 1.0).abs() > 1e-4).then_some(factor)
    }

    #[allow(clippy::too_many_arguments)]
    pub fn handle_scroll_with_options(
        &mut self,
        delta_lines: f64,
        is_surface: bool,
        invert_scroll: bool,
        is_vi: bool,
        col: usize,
        row: usize,
        mods: Mods,
        mode: TermMode,
        is_alt_screen: bool,
    ) -> ScrollOutcome {
        if delta_lines == 0.0 || !delta_lines.is_finite() {
            return ScrollOutcome::None;
        }
        // Instant direction-reversal reset so reversing a touchpad swipe responds on tick 1.
        if (self.scroll_accumulator > 0.0 && delta_lines < 0.0)
            || (self.scroll_accumulator < 0.0 && delta_lines > 0.0)
        {
            self.scroll_accumulator = 0.0;
        }
        self.scroll_accumulator += delta_lines;

        let steps = self.scroll_accumulator.trunc() as i32;
        if steps == 0 {
            return ScrollOutcome::None;
        }
        self.scroll_accumulator -= f64::from(steps);

        let wheel_up = steps < 0;
        let raw_count = steps.unsigned_abs() as usize;

        if !is_vi && mode.intersects(TermMode::MOUSE_MODE) && !mods.shift {
            let btn = if wheel_up {
                MouseButton::WheelUp
            } else {
                MouseButton::WheelDown
            };
            let count = if is_surface { raw_count.clamp(1, 5) } else { 1 };
            let mut out = Vec::new();
            for _ in 0..count {
                if let Some(seq) = encode_mouse_report(btn, col, row, mods, true, false, mode) {
                    out.extend_from_slice(&seq);
                }
            }
            return if out.is_empty() {
                ScrollOutcome::None
            } else {
                ScrollOutcome::PtyBytes(out)
            };
        }

        if !is_vi && is_alt_screen && mode.contains(TermMode::ALTERNATE_SCROLL) && !mods.shift {
            let count = raw_count.clamp(1, 15);
            let seq: &[u8] = match (wheel_up, mode.contains(TermMode::APP_CURSOR)) {
                (true, true) => b"\x1bOA",
                (true, false) => b"\x1b[A",
                (false, true) => b"\x1bOB",
                (false, false) => b"\x1b[B",
            };
            let mut out = Vec::with_capacity(seq.len() * count);
            for _ in 0..count {
                out.extend_from_slice(seq);
            }
            return ScrollOutcome::PtyBytes(out);
        }

        // Standard viewport scrollback (positive Scroll::Delta scrolls UP into history).
        let mut history_delta = -steps;
        if invert_scroll {
            history_delta = -history_delta;
        }
        ScrollOutcome::History(Scroll::Delta(history_delta))
    }

    /// Encodes a mouse motion report deduplicated by `(col, row)`.
    pub fn report_mouse_motion(
        &mut self,
        button: Option<MouseButton>,
        col: usize,
        row: usize,
        mods: Mods,
        mode: TermMode,
    ) -> Option<Vec<u8>> {
        let wants_motion = mode.contains(TermMode::MOUSE_MOTION)
            || (mode.contains(TermMode::MOUSE_DRAG) && button.is_some());
        if !wants_motion || mods.shift {
            return None;
        }
        if self.last_reported_cell == Some((col, row)) {
            return None;
        }
        self.last_reported_cell = Some((col, row));
        if button == Some(MouseButton::Left) {
            self.tui_drag_end = Some((col, row));
        }
        let btn = button.unwrap_or(MouseButton::Left);
        let motion_code = if button.is_some() {
            (btn as u8) + 32
        } else {
            35 // no button held (1003 any-event motion)
        };
        encode_raw_mouse_code(motion_code, col, row, mods, true, mode)
    }

    /// Evaluates idle hover over `(row, col)` for OSC 8 hyperlinks or `Ctrl+hover` regex matches.
    #[must_use]
    pub fn check_hover_link(
        &self,
        state: &RenderState,
        row: usize,
        col: usize,
        ctrl_held: bool,
    ) -> Option<(String, (usize, usize, usize))> {
        if row >= state.screen_lines || col >= state.columns {
            return None;
        }
        let row_start = row * state.columns;
        let row_cells = state.cells.get(row_start..row_start + state.columns)?;

        // 1. OSC 8 explicit hyperlink under pointer.
        if let Some(link) = row_cells[col].hyperlink() {
            let uri = link.uri().to_string();
            let mut start_col = col;
            while start_col > 0
                && row_cells[start_col - 1]
                    .hyperlink()
                    .is_some_and(|h| h.uri() == uri)
            {
                start_col -= 1;
            }
            let mut end_col = col + 1;
            while end_col < state.columns
                && row_cells[end_col]
                    .hyperlink()
                    .is_some_and(|h| h.uri() == uri)
            {
                end_col += 1;
            }
            return Some((uri, (row, start_col, end_col)));
        }

        // 2. Regex URL/path matching runs strictly when Ctrl is held (zero-work idle hover).
        if ctrl_held {
            let (matched, _, bounds) = match_row_cells(row_cells, row, col, &self.match_rules);
            if let (Some(text), Some(span)) = (matched, bounds) {
                return Some((text, span));
            }
        }

        None
    }

    /// Hides the mouse pointer while typing when `mouse_autohide` is enabled.
    pub fn on_key_typed(&mut self) {
        if self.mouse_autohide {
            self.pointer_hidden_by_typing = true;
        }
    }

    /// Restores the mouse pointer on pointer movement.
    pub fn on_pointer_moved(&mut self) {
        self.pointer_hidden_by_typing = false;
    }

    /// Returns passive TUI drag endpoints `(start, end)` when recorded.
    #[must_use]
    pub const fn tui_drag_span(&self) -> Option<((usize, usize), (usize, usize))> {
        match (self.tui_drag_start, self.tui_drag_end) {
            (Some(s), Some(e)) => Some((s, e)),
            _ => None,
        }
    }
}

/// Encodes a mouse button press or release in SGR (`1006`) or legacy X10 format.
#[must_use]
pub fn encode_mouse_report(
    button: MouseButton,
    col: usize,
    row: usize,
    mods: Mods,
    pressed: bool,
    motion: bool,
    mode: TermMode,
) -> Option<Vec<u8>> {
    if !mode.intersects(TermMode::MOUSE_MODE) {
        return None;
    }
    let code = (button as u8) + if motion { 32 } else { 0 };
    encode_raw_mouse_code(code, col, row, mods, pressed, mode)
}

fn encode_raw_mouse_code(
    base_code: u8,
    col: usize,
    row: usize,
    mods: Mods,
    pressed: bool,
    mode: TermMode,
) -> Option<Vec<u8>> {
    let mut cb = base_code;
    if mods.shift {
        cb |= 4;
    }
    if mods.alt {
        cb |= 8;
    }
    if mods.ctrl {
        cb |= 16;
    }

    let cx = col + 1;
    let cy = row + 1;

    if mode.contains(TermMode::SGR_MOUSE) {
        let suffix = if pressed { 'M' } else { 'm' };
        Some(format!("\x1b[<{cb};{cx};{cy}{suffix}").into_bytes())
    } else if cx <= 223 && cy <= 223 {
        let legacy_cb = if pressed { cb } else { (cb & !3) | 3 };
        Some(vec![
            0x1b,
            b'[',
            b'M',
            legacy_cb.saturating_add(32),
            (cx as u8).saturating_add(32),
            (cy as u8).saturating_add(32),
        ])
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kitty_csi_u_disambiguation_event_types_and_standalone_modifiers() {
        let mode = TermMode::DISAMBIGUATE_ESC_CODES | TermMode::REPORT_EVENT_TYPES;
        let ev_ctrl_i = KeyEvent {
            key: Key::Text("i".into()),
            mods: Mods::CTRL,
        };
        assert_eq!(
            translate_rune_key_event(
                &ev_ctrl_i,
                KeyModifierState::default(),
                None,
                mode,
                KeyEventType::Press
            ),
            Some(b"\x1b[105;5u".to_vec())
        );
        assert_eq!(
            translate_rune_key_event(
                &ev_ctrl_i,
                KeyModifierState::default(),
                None,
                mode,
                KeyEventType::Release
            ),
            Some(b"\x1b[105;5:3u".to_vec())
        );

        // Standalone Shift modifier reported only under REPORT_ALL_KEYS_AS_ESC
        let shift_ev = KeyEvent {
            key: Key::Modifier {
                modifier: Modifier::ShiftLeft,
                pressed: true,
            },
            mods: Mods::SHIFT,
        };
        assert_eq!(
            translate_rune_key_event(
                &shift_ev,
                KeyModifierState::default(),
                None,
                mode,
                KeyEventType::Press
            ),
            None
        );
        assert_eq!(
            translate_rune_key_event(
                &shift_ev,
                KeyModifierState::default(),
                None,
                mode | TermMode::REPORT_ALL_KEYS_AS_ESC,
                KeyEventType::Press,
            ),
            Some(b"\x1b[57441;2u".to_vec())
        );
    }

    #[test]
    fn smooth_touchpad_scroll_accumulates_and_resets_on_direction_reversal() {
        let mut ptr = PointerInputState::default();
        assert_eq!(
            ptr.handle_scroll(-0.6, 0, 0, Mods::NONE, TermMode::NONE, false),
            ScrollOutcome::None
        );
        assert_eq!(
            ptr.handle_scroll(-0.6, 0, 0, Mods::NONE, TermMode::NONE, false),
            ScrollOutcome::History(Scroll::Delta(1))
        );
        // Immediate direction reversal resets leftover -0.2 fraction
        assert_eq!(
            ptr.handle_scroll(1.0, 0, 0, Mods::NONE, TermMode::NONE, false),
            ScrollOutcome::History(Scroll::Delta(-1))
        );
    }

    #[test]
    fn mouse_motion_deduplicates_cells_and_tracks_sgr_reports() {
        let mut ptr = PointerInputState::default();
        let mode = TermMode::MOUSE_DRAG | TermMode::SGR_MOUSE;
        let first = ptr.report_mouse_motion(Some(MouseButton::Left), 4, 2, Mods::NONE, mode);
        assert_eq!(first, Some(b"\x1b[<32;5;3M".to_vec()));
        // Same cell deduplicated
        assert_eq!(
            ptr.report_mouse_motion(Some(MouseButton::Left), 4, 2, Mods::NONE, mode),
            None
        );
        // Moving to next cell emits updated report
        let next = ptr.report_mouse_motion(Some(MouseButton::Left), 5, 2, Mods::NONE, mode);
        assert_eq!(next, Some(b"\x1b[<32;6;3M".to_vec()));
    }
}
