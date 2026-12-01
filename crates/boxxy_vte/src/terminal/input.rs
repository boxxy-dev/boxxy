use crate::engine::term::TermMode;
use gtk4::gdk::{Key, ModifierType};

/// Key event transition type for the Kitty Keyboard Protocol (`REPORT_EVENT_TYPES`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum KeyEventType {
    Press = 1,
    Repeat = 2,
    Release = 3,
}

/// Translates a GTK key press event into an ANSI byte sequence for the PTY using
/// legacy xterm/VT100 encoding rules (with optional `APP_CURSOR` mode).
pub fn translate_key(key: Key, modifiers: ModifierType, is_app_cursor: bool) -> Option<Vec<u8>> {
    let mut mode = TermMode::NONE;
    if is_app_cursor {
        mode.insert(TermMode::APP_CURSOR);
    }
    translate_key_with_mode(key, modifiers, mode)
}

/// Translates a GTK key press event into an ANSI byte sequence for the PTY,
/// respecting legacy modes (`APP_CURSOR`), `modifyOtherKeys`, and the Kitty Keyboard Protocol.
pub fn translate_key_with_mode(
    key: Key,
    modifiers: ModifierType,
    mode: TermMode,
) -> Option<Vec<u8>> {
    translate_key_event(key, modifiers, mode, KeyEventType::Press)
}

/// Translates a GTK key event (`Press`, `Repeat`, or `Release`) into an ANSI byte
/// sequence for the PTY according to active `TermMode` flags.
pub fn translate_key_event(
    key: Key,
    modifiers: ModifierType,
    mode: TermMode,
    event_type: KeyEventType,
) -> Option<Vec<u8>> {
    translate_key_event_with_base(key, None, modifiers, mode, event_type)
}

/// Translates a GTK key event into an ANSI byte sequence, optionally including the
/// PC-101 base-layout key (`unicode:shifted:base_layout`) when `REPORT_ALTERNATE_KEYS`
/// is enabled on a non-Latin keyboard layout.
pub fn translate_key_event_with_base(
    key: Key,
    base_layout_char: Option<char>,
    modifiers: ModifierType,
    mode: TermMode,
    event_type: KeyEventType,
) -> Option<Vec<u8>> {
    let report_events = mode.contains(TermMode::REPORT_EVENT_TYPES);
    if event_type == KeyEventType::Release && !report_events {
        return None;
    }

    let mut bytes = Vec::new();

    let ctrl = modifiers.contains(ModifierType::CONTROL_MASK);
    let alt = modifiers.contains(ModifierType::ALT_MASK);
    let shift = modifiers.contains(ModifierType::SHIFT_MASK);
    let super_mod = modifiers.contains(ModifierType::SUPER_MASK);
    let hyper_mod = modifiers.contains(ModifierType::HYPER_MASK);
    let meta_mod = modifiers.contains(ModifierType::META_MASK);
    let caps_lock = modifiers.contains(ModifierType::LOCK_MASK);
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
    // Per Kitty spec, lock modifiers are reported only when `REPORT_ALL_KEYS_AS_ESC` is active.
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

    // xterm `modifyOtherKeys` (`CSI > 4 ; Pv m` with default `formatOtherKeys = 0`)
    // encodes modified keys as `CSI 27 ; <modifier> ; <codepoint> ~`.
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

    let encode_csi_letter =
        |out: &mut Vec<u8>, letter: char, app_mode_ss3: bool, mod_str: &str| {
            if !mod_str.is_empty() {
                out.extend_from_slice(format!("\x1b[1;{mod_str}{letter}").as_bytes());
            } else if app_mode_ss3 {
                out.extend_from_slice(format!("\x1bO{letter}").as_bytes());
            } else {
                out.extend_from_slice(format!("\x1b[{letter}").as_bytes());
            }
        };

    // Handle functional and special keys
    match key {
        Key::Return | Key::KP_Enter => {
            // Per Kitty Keyboard spec: unmodified Enter does NOT emit release events
            // unless `REPORT_ALL_KEYS_AS_ESC` (`8`) is active, so typing `reset<Enter>`
            // at a shell prompt still works if an application crashes without popping modes.
            if (kitty_disambiguate && has_non_lock_modifier) || kitty_all_esc {
                encode_csi_u(&mut bytes, 13, &mod_param);
            } else if event_type == KeyEventType::Release {
                if shift || ctrl || ext_mod {
                    encode_csi_u(&mut bytes, 13, &mod_param);
                } else {
                    return None;
                }
            } else if modify_other_keys && has_non_lock_modifier {
                encode_modify_other_keys(&mut bytes, 13, modifier_code);
            } else if shift || ctrl || ext_mod {
                encode_csi_u(&mut bytes, 13, &mod_param);
            } else {
                if alt {
                    bytes.push(0x1b);
                }
                bytes.push(b'\r');
            }
            return Some(bytes);
        }
        Key::BackSpace => {
            let bs_mode = mode.contains(TermMode::BACKARROW_BS);
            if (kitty_disambiguate && has_non_lock_modifier) || kitty_all_esc {
                encode_csi_u(&mut bytes, 127, &mod_param);
            } else if event_type == KeyEventType::Release {
                return None;
            } else if (modify_other_keys_2 && has_non_lock_modifier)
                || (modify_other_keys_1 && (shift || ext_mod))
            {
                let bs_code = if bs_mode { 8 } else { 127 };
                encode_modify_other_keys(&mut bytes, bs_code, modifier_code);
            } else if ext_mod {
                encode_csi_u(&mut bytes, 127, &mod_param);
            } else {
                if alt {
                    bytes.push(0x1b);
                }
                if ctrl ^ bs_mode {
                    bytes.push(0x08); // BS (^H)
                } else {
                    bytes.push(0x7f); // DEL
                }
            }
            return Some(bytes);
        }
        Key::Insert | Key::KP_Insert => {
            encode_csi_tilde(&mut bytes, 2, &mod_param);
            return Some(bytes);
        }
        Key::Delete | Key::KP_Delete => {
            encode_csi_tilde(&mut bytes, 3, &mod_param);
            return Some(bytes);
        }
        Key::Tab | Key::KP_Tab | Key::ISO_Left_Tab => {
            // On GTK4/XKB, Shift+Tab produces Key::ISO_Left_Tab (often with SHIFT_MASK consumed).
            let tab_shift = shift || key == Key::ISO_Left_Tab;
            let tab_has_non_lock_mod = tab_shift || alt || ctrl || ext_mod;
            let tab_mod_code: u16 = 1
                + if tab_shift { 1 } else { 0 }
                + if alt { 2 } else { 0 }
                + if ctrl { 4 } else { 0 }
                + if super_mod { 8 } else { 0 }
                + if hyper_mod { 16 } else { 0 }
                + if meta_mod { 32 } else { 0 }
                + if kitty_all_esc && caps_lock { 64 } else { 0 };
            let tab_mod_param = format_mod_param(tab_mod_code);
            if (kitty_disambiguate && tab_has_non_lock_mod) || kitty_all_esc {
                encode_csi_u(&mut bytes, 9, &tab_mod_param);
            } else if event_type == KeyEventType::Release {
                return None;
            } else if (modify_other_keys_2 && tab_has_non_lock_mod)
                || (modify_other_keys_1 && (ctrl || ext_mod || (alt && tab_shift)))
            {
                encode_modify_other_keys(&mut bytes, 9, tab_mod_code);
            } else if ext_mod {
                encode_csi_u(&mut bytes, 9, &tab_mod_param);
            } else if tab_shift {
                if alt {
                    bytes.push(0x1b);
                }
                bytes.extend_from_slice(b"\x1b[Z");
            } else {
                if alt {
                    bytes.push(0x1b);
                }
                bytes.push(b'\t');
            }
            return Some(bytes);
        }
        Key::Escape => {
            // Only Kitty keyboard protocol (`DISAMBIGUATE_ESC_CODES` / `REPORT_ALL_KEYS_AS_ESC`)
            // encodes unmodified Escape as `CSI 27 u`. Under xterm `modifyOtherKeys`, unmodified
            // Escape MUST remain raw `0x1b`.
            if kitty_disambiguate {
                encode_csi_u(&mut bytes, 27, &mod_param);
            } else if event_type == KeyEventType::Release {
                return None;
            } else if (modify_other_keys_2 && has_non_lock_modifier)
                || (modify_other_keys_1 && (shift || ctrl || ext_mod))
            {
                encode_modify_other_keys(&mut bytes, 27, modifier_code);
            } else if ext_mod {
                encode_csi_u(&mut bytes, 27, &mod_param);
            } else {
                if alt {
                    bytes.push(0x1b);
                }
                bytes.push(0x1b);
            }
            return Some(bytes);
        }
        Key::Up | Key::KP_Up => {
            encode_csi_letter(&mut bytes, 'A', is_app_cursor, &mod_param);
            return Some(bytes);
        }
        Key::Down | Key::KP_Down => {
            encode_csi_letter(&mut bytes, 'B', is_app_cursor, &mod_param);
            return Some(bytes);
        }
        Key::Right | Key::KP_Right => {
            encode_csi_letter(&mut bytes, 'C', is_app_cursor, &mod_param);
            return Some(bytes);
        }
        Key::Left | Key::KP_Left => {
            encode_csi_letter(&mut bytes, 'D', is_app_cursor, &mod_param);
            return Some(bytes);
        }
        Key::Home | Key::KP_Home => {
            encode_csi_letter(&mut bytes, 'H', is_app_cursor, &mod_param);
            return Some(bytes);
        }
        Key::End | Key::KP_End => {
            encode_csi_letter(&mut bytes, 'F', is_app_cursor, &mod_param);
            return Some(bytes);
        }
        Key::Page_Up | Key::KP_Page_Up => {
            encode_csi_tilde(&mut bytes, 5, &mod_param);
            return Some(bytes);
        }
        Key::Page_Down | Key::KP_Page_Down => {
            encode_csi_tilde(&mut bytes, 6, &mod_param);
            return Some(bytes);
        }
        Key::KP_Begin => {
            encode_csi_letter(&mut bytes, 'E', false, &mod_param);
            return Some(bytes);
        }
        Key::F1 => {
            encode_csi_letter(&mut bytes, 'P', true, &mod_param);
            return Some(bytes);
        }
        Key::F2 => {
            encode_csi_letter(&mut bytes, 'Q', true, &mod_param);
            return Some(bytes);
        }
        Key::F3 => {
            encode_csi_letter(&mut bytes, 'R', true, &mod_param);
            return Some(bytes);
        }
        Key::F4 => {
            encode_csi_letter(&mut bytes, 'S', true, &mod_param);
            return Some(bytes);
        }
        Key::F5 => {
            encode_csi_tilde(&mut bytes, 15, &mod_param);
            return Some(bytes);
        }
        Key::F6 => {
            encode_csi_tilde(&mut bytes, 17, &mod_param);
            return Some(bytes);
        }
        Key::F7 => {
            encode_csi_tilde(&mut bytes, 18, &mod_param);
            return Some(bytes);
        }
        Key::F8 => {
            encode_csi_tilde(&mut bytes, 19, &mod_param);
            return Some(bytes);
        }
        Key::F9 => {
            encode_csi_tilde(&mut bytes, 20, &mod_param);
            return Some(bytes);
        }
        Key::F10 => {
            encode_csi_tilde(&mut bytes, 21, &mod_param);
            return Some(bytes);
        }
        Key::F11 => {
            encode_csi_tilde(&mut bytes, 23, &mod_param);
            return Some(bytes);
        }
        Key::F12 => {
            encode_csi_tilde(&mut bytes, 24, &mod_param);
            return Some(bytes);
        }
        // Extended Kitty functional keys (`CSI <pua_code> ; <mod> u`)
        Key::Print | Key::Sys_Req if kitty_disambiguate => {
            encode_csi_u(&mut bytes, 57361, &mod_param);
            return Some(bytes);
        }
        Key::Pause if kitty_disambiguate => {
            encode_csi_u(&mut bytes, 57362, &mod_param);
            return Some(bytes);
        }
        Key::Menu => {
            encode_csi_u(&mut bytes, 57363, &mod_param);
            return Some(bytes);
        }
        Key::F13 | Key::F14 | Key::F15 | Key::F16 | Key::F17 | Key::F18 | Key::F19 | Key::F20
        | Key::F21 | Key::F22 | Key::F23 | Key::F24 | Key::F25 | Key::F26 | Key::F27 | Key::F28
        | Key::F29 | Key::F30 | Key::F31 | Key::F32 | Key::F33 | Key::F34 | Key::F35 => {
            let f_idx = match key {
                Key::F13 => 0,
                Key::F14 => 1,
                Key::F15 => 2,
                Key::F16 => 3,
                Key::F17 => 4,
                Key::F18 => 5,
                Key::F19 => 6,
                Key::F20 => 7,
                Key::F21 => 8,
                Key::F22 => 9,
                Key::F23 => 10,
                Key::F24 => 11,
                Key::F25 => 12,
                Key::F26 => 13,
                Key::F27 => 14,
                Key::F28 => 15,
                Key::F29 => 16,
                Key::F30 => 17,
                Key::F31 => 18,
                Key::F32 => 19,
                Key::F33 => 20,
                Key::F34 => 21,
                _ => 22,
            };
            encode_csi_u(&mut bytes, 57376 + f_idx, &mod_param);
            return Some(bytes);
        }
        // Standalone modifier and lock keys are reported only when REPORT_ALL_KEYS_AS_ESC (8) is active
        Key::Caps_Lock if kitty_all_esc => {
            encode_csi_u(&mut bytes, 57358, &mod_param);
            return Some(bytes);
        }
        Key::Scroll_Lock if kitty_all_esc => {
            encode_csi_u(&mut bytes, 57359, &mod_param);
            return Some(bytes);
        }
        Key::Num_Lock if kitty_all_esc => {
            encode_csi_u(&mut bytes, 57360, &mod_param);
            return Some(bytes);
        }
        Key::Shift_L | Key::Shift_R if kitty_all_esc => {
            let code = if key == Key::Shift_L { 57441 } else { 57447 };
            let m = if event_type == KeyEventType::Release {
                modifier_code.saturating_sub(if shift { 1 } else { 0 })
            } else if !shift {
                modifier_code + 1
            } else {
                modifier_code
            };
            encode_csi_u(&mut bytes, code, &format_mod_param(m.max(1)));
            return Some(bytes);
        }
        Key::Control_L | Key::Control_R if kitty_all_esc => {
            let code = if key == Key::Control_L { 57442 } else { 57448 };
            let m = if event_type == KeyEventType::Release {
                modifier_code.saturating_sub(if ctrl { 4 } else { 0 })
            } else if !ctrl {
                modifier_code + 4
            } else {
                modifier_code
            };
            encode_csi_u(&mut bytes, code, &format_mod_param(m.max(1)));
            return Some(bytes);
        }
        Key::Alt_L | Key::Alt_R if kitty_all_esc => {
            let code = if key == Key::Alt_L { 57443 } else { 57449 };
            let m = if event_type == KeyEventType::Release {
                modifier_code.saturating_sub(if alt { 2 } else { 0 })
            } else if !alt {
                modifier_code + 2
            } else {
                modifier_code
            };
            encode_csi_u(&mut bytes, code, &format_mod_param(m.max(1)));
            return Some(bytes);
        }
        Key::Super_L | Key::Super_R if kitty_all_esc => {
            let code = if key == Key::Super_L { 57444 } else { 57450 };
            let m = if event_type == KeyEventType::Release {
                modifier_code.saturating_sub(if super_mod { 8 } else { 0 })
            } else if !super_mod {
                modifier_code + 8
            } else {
                modifier_code
            };
            encode_csi_u(&mut bytes, code, &format_mod_param(m.max(1)));
            return Some(bytes);
        }
        Key::Hyper_L | Key::Hyper_R if kitty_all_esc => {
            let code = if key == Key::Hyper_L { 57445 } else { 57451 };
            let m = if event_type == KeyEventType::Release {
                modifier_code.saturating_sub(if hyper_mod { 16 } else { 0 })
            } else if !hyper_mod {
                modifier_code + 16
            } else {
                modifier_code
            };
            encode_csi_u(&mut bytes, code, &format_mod_param(m.max(1)));
            return Some(bytes);
        }
        Key::Meta_L | Key::Meta_R if kitty_all_esc => {
            let code = if key == Key::Meta_L { 57446 } else { 57452 };
            let m = if event_type == KeyEventType::Release {
                modifier_code.saturating_sub(if meta_mod { 32 } else { 0 })
            } else if !meta_mod {
                modifier_code + 32
            } else {
                modifier_code
            };
            encode_csi_u(&mut bytes, code, &format_mod_param(m.max(1)));
            return Some(bytes);
        }
        _ => {}
    }

    // Handle printable characters and Control / Alt / Super / Hyper / Meta combinations
    if let Some(ch) = key.to_unicode() {
        let base_char = ch.to_lowercase().next().unwrap_or(ch);
        let base_cp = base_char as u32;
        let shifted_char = if shift && ch == base_char {
            let mut up = ch.to_uppercase();
            match (up.next(), up.next()) {
                (Some(u), None) => u,
                _ => ch,
            }
        } else {
            ch
        };
        let shifted_cp = shifted_char as u32;

        // Per Kitty Keyboard spec, text-producing keys are encoded as `CSI u` ONLY when
        // disambiguated by modifiers (`Ctrl`/`Alt`/`Super`/`Hyper`/`Meta` or `Shift+Space`)
        // or when `REPORT_ALL_KEYS_AS_ESC` (`8`) is active. Plain text keys never emit
        // repeat/release `CSI u` events without `REPORT_ALL_KEYS_AS_ESC`.
        let use_csi_u = (kitty_disambiguate && (ctrl || alt || ext_mod || (shift && ch == ' ')))
            || kitty_all_esc;

        if use_csi_u {
            let layout_cp = base_layout_char
                .map(|c| c.to_ascii_lowercase() as u32)
                .filter(|&cp| cp != base_cp);

            let key_field = if report_alt_keys {
                let has_shifted = shift && shifted_cp != base_cp;
                match (has_shifted, layout_cp) {
                    (true, Some(lcp)) => format!("{base_cp}:{shifted_cp}:{lcp}"),
                    (true, None) => format!("{base_cp}:{shifted_cp}"),
                    (false, Some(lcp)) => format!("{base_cp}::{lcp}"),
                    (false, None) => format!("{base_cp}"),
                }
            } else {
                format!("{base_cp}")
            };

            let include_assoc_text = report_assoc_text
                && event_type != KeyEventType::Release
                && !ctrl
                && !alt
                && !ext_mod;

            if include_assoc_text {
                bytes.extend_from_slice(
                    format!("\x1b[{key_field};{mod_param};{shifted_cp}u").as_bytes(),
                );
            } else if !mod_param.is_empty() {
                bytes.extend_from_slice(format!("\x1b[{key_field};{mod_param}u").as_bytes());
            } else {
                bytes.extend_from_slice(format!("\x1b[{key_field}u").as_bytes());
            }
            return Some(bytes);
        }

        if event_type == KeyEventType::Release {
            return None;
        }

        let ctrl_byte = if ctrl {
            match ch {
                'a'..='z' | 'A'..='Z' => Some(ch.to_ascii_uppercase() as u8 - b'A' + 1),
                ' ' | '@' | '2' => Some(0x00),
                '[' | '3' => Some(0x1b),
                '\\' | '4' => Some(0x1c),
                ']' | '5' => Some(0x1d),
                '^' | '~' | '6' => Some(0x1e),
                '_' | '/' | '7' => Some(0x1f),
                '?' | '8' => Some(0x7f),
                _ => None,
            }
        } else {
            None
        };

        let is_well_defined_ctrl =
            ctrl && !shift && !ext_mod && ctrl_byte.is_some() && !ch.is_ascii_digit();
        let use_modify_other_keys = if modify_other_keys_2 {
            ctrl || alt || ext_mod || (shift && ch == ' ')
        } else if modify_other_keys_1 {
            ext_mod || (ctrl && !is_well_defined_ctrl)
        } else {
            false
        };

        if use_modify_other_keys {
            let cp = if shift { shifted_cp } else { base_cp };
            encode_modify_other_keys(&mut bytes, cp, modifier_code);
            return Some(bytes);
        }

        if ctrl {
            if let Some(b) = ctrl_byte {
                if alt {
                    bytes.push(0x1b);
                }
                bytes.push(b);
                return Some(bytes);
            }
        } else {
            if alt {
                bytes.push(0x1b);
            }
            let mut b = [0; 4];
            let s = ch.encode_utf8(&mut b);
            bytes.extend_from_slice(s.as_bytes());
            return Some(bytes);
        }
    }

    if bytes.is_empty() { None } else { Some(bytes) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gtk4::gdk::ModifierType;

    #[test]
    fn test_translate_basic_keys() {
        assert_eq!(
            translate_key(Key::Return, ModifierType::empty(), false),
            Some(vec![b'\r'])
        );
        assert_eq!(
            translate_key(Key::BackSpace, ModifierType::empty(), false),
            Some(vec![0x7f])
        );
        assert_eq!(
            translate_key(Key::Tab, ModifierType::empty(), false),
            Some(vec![b'\t'])
        );
        assert_eq!(
            translate_key(Key::Escape, ModifierType::empty(), false),
            Some(vec![0x1b])
        );
        // DECBKM (mode 67): BackSpace sends BS (0x08), Ctrl+BackSpace sends DEL (0x7f)
        assert_eq!(
            translate_key_with_mode(Key::BackSpace, ModifierType::empty(), TermMode::BACKARROW_BS),
            Some(vec![0x08])
        );
        assert_eq!(
            translate_key_with_mode(
                Key::BackSpace,
                ModifierType::CONTROL_MASK,
                TermMode::BACKARROW_BS
            ),
            Some(vec![0x7f])
        );
    }

    #[test]
    fn test_translate_arrows_no_mod() {
        assert_eq!(
            translate_key(Key::Up, ModifierType::empty(), false),
            Some(b"\x1b[A".to_vec())
        );
        assert_eq!(
            translate_key(Key::Down, ModifierType::empty(), false),
            Some(b"\x1b[B".to_vec())
        );
        assert_eq!(
            translate_key(Key::Right, ModifierType::empty(), false),
            Some(b"\x1b[C".to_vec())
        );
        assert_eq!(
            translate_key(Key::Left, ModifierType::empty(), false),
            Some(b"\x1b[D".to_vec())
        );
    }

    #[test]
    fn test_translate_arrows_app_cursor() {
        assert_eq!(
            translate_key(Key::Up, ModifierType::empty(), true),
            Some(b"\x1bOA".to_vec())
        );
        assert_eq!(
            translate_key(Key::Down, ModifierType::empty(), true),
            Some(b"\x1bOB".to_vec())
        );
        assert_eq!(
            translate_key(Key::Right, ModifierType::empty(), true),
            Some(b"\x1bOC".to_vec())
        );
        assert_eq!(
            translate_key(Key::Left, ModifierType::empty(), true),
            Some(b"\x1bOD".to_vec())
        );
    }

    #[test]
    fn test_translate_ctrl_chars() {
        assert_eq!(
            translate_key(Key::a, ModifierType::CONTROL_MASK, false),
            Some(vec![1])
        );
        assert_eq!(
            translate_key(Key::c, ModifierType::CONTROL_MASK, false),
            Some(vec![3])
        );
        assert_eq!(
            translate_key(Key::z, ModifierType::CONTROL_MASK, false),
            Some(vec![26])
        );
    }

    #[test]
    fn test_translate_arrows_with_modifiers() {
        assert_eq!(
            translate_key(Key::Right, ModifierType::CONTROL_MASK, false),
            Some(b"\x1b[1;5C".to_vec())
        );
        assert_eq!(
            translate_key(Key::Left, ModifierType::ALT_MASK, false),
            Some(b"\x1b[1;3D".to_vec())
        );
        assert_eq!(
            translate_key(
                Key::Up,
                ModifierType::CONTROL_MASK | ModifierType::ALT_MASK,
                false
            ),
            Some(b"\x1b[1;7A".to_vec())
        );
    }

    #[test]
    fn test_translate_home_end_with_modifiers() {
        assert_eq!(
            translate_key(Key::Home, ModifierType::CONTROL_MASK, false),
            Some(b"\x1b[1;5H".to_vec())
        );
        assert_eq!(
            translate_key(Key::End, ModifierType::ALT_MASK, false),
            Some(b"\x1b[1;3F".to_vec())
        );
    }

    #[test]
    fn test_translate_delete_page_with_modifiers() {
        assert_eq!(
            translate_key(Key::Delete, ModifierType::CONTROL_MASK, false),
            Some(b"\x1b[3;5~".to_vec())
        );
        assert_eq!(
            translate_key(Key::Page_Up, ModifierType::SHIFT_MASK, false),
            Some(b"\x1b[5;2~".to_vec())
        );
    }

    #[test]
    fn test_translate_ctrl_alt_chars() {
        assert_eq!(
            translate_key(
                Key::c,
                ModifierType::CONTROL_MASK | ModifierType::ALT_MASK,
                false
            ),
            Some(vec![0x1b, 3])
        );
    }

    #[test]
    fn test_translate_kp_keys() {
        assert_eq!(
            translate_key(Key::KP_Up, ModifierType::empty(), false),
            Some(b"\x1b[A".to_vec())
        );
        assert_eq!(
            translate_key(Key::KP_Home, ModifierType::empty(), false),
            Some(b"\x1b[H".to_vec())
        );
        assert_eq!(
            translate_key(Key::Insert, ModifierType::empty(), false),
            Some(b"\x1b[2~".to_vec())
        );
        assert_eq!(
            translate_key(Key::KP_Insert, ModifierType::empty(), false),
            Some(b"\x1b[2~".to_vec())
        );
        assert_eq!(
            translate_key(Key::KP_Begin, ModifierType::empty(), false),
            Some(b"\x1b[E".to_vec())
        );
        assert_eq!(
            translate_key(Key::KP_Tab, ModifierType::empty(), false),
            Some(vec![b'\t'])
        );
        assert_eq!(
            translate_key(Key::KP_Delete, ModifierType::empty(), false),
            Some(b"\x1b[3~".to_vec())
        );
    }

    #[test]
    fn test_translate_shift_tab_and_modified_c0_keys() {
        assert_eq!(
            translate_key(Key::ISO_Left_Tab, ModifierType::empty(), false),
            Some(b"\x1b[Z".to_vec())
        );
        assert_eq!(
            translate_key(Key::ISO_Left_Tab, ModifierType::SHIFT_MASK, false),
            Some(b"\x1b[Z".to_vec())
        );
        assert_eq!(
            translate_key(Key::Tab, ModifierType::SHIFT_MASK, false),
            Some(b"\x1b[Z".to_vec())
        );
        assert_eq!(
            translate_key(Key::BackSpace, ModifierType::ALT_MASK, false),
            Some(vec![0x1b, 0x7f])
        );
        assert_eq!(
            translate_key(Key::BackSpace, ModifierType::CONTROL_MASK, false),
            Some(vec![0x08])
        );
        assert_eq!(
            translate_key(Key::Return, ModifierType::ALT_MASK, false),
            Some(vec![0x1b, b'\r'])
        );
        assert_eq!(
            translate_key(Key::Return, ModifierType::SHIFT_MASK, false),
            Some(b"\x1b[13;2u".to_vec())
        );
    }

    #[test]
    fn test_translate_non_alpha_ctrl_and_modified_fkeys() {
        assert_eq!(
            translate_key(Key::space, ModifierType::CONTROL_MASK, false),
            Some(vec![0x00])
        );
        assert_eq!(
            translate_key(Key::slash, ModifierType::CONTROL_MASK, false),
            Some(vec![0x1f])
        );
        assert_eq!(
            translate_key(Key::underscore, ModifierType::CONTROL_MASK, false),
            Some(vec![0x1f])
        );
        assert_eq!(
            translate_key(Key::bracketright, ModifierType::CONTROL_MASK, false),
            Some(vec![0x1d])
        );
        assert_eq!(
            translate_key(Key::F1, ModifierType::SHIFT_MASK, false),
            Some(b"\x1b[1;2P".to_vec())
        );
        assert_eq!(
            translate_key(Key::F5, ModifierType::CONTROL_MASK, false),
            Some(b"\x1b[15;5~".to_vec())
        );
    }

    #[test]
    fn test_kitty_keyboard_protocol_disambiguate() {
        let mode = TermMode::DISAMBIGUATE_ESC_CODES;
        assert_eq!(
            translate_key_with_mode(Key::Return, ModifierType::empty(), mode),
            Some(vec![b'\r'])
        );
        assert_eq!(
            translate_key_with_mode(Key::Tab, ModifierType::empty(), mode),
            Some(vec![b'\t'])
        );
        assert_eq!(
            translate_key_with_mode(Key::BackSpace, ModifierType::empty(), mode),
            Some(vec![0x7f])
        );
        assert_eq!(
            translate_key_with_mode(Key::Escape, ModifierType::empty(), mode),
            Some(b"\x1b[27u".to_vec())
        );
        assert_eq!(
            translate_key_with_mode(Key::Return, ModifierType::SHIFT_MASK, mode),
            Some(b"\x1b[13;2u".to_vec())
        );
        assert_eq!(
            translate_key_with_mode(Key::ISO_Left_Tab, ModifierType::SHIFT_MASK, mode),
            Some(b"\x1b[9;2u".to_vec())
        );
        assert_eq!(
            translate_key_with_mode(Key::i, ModifierType::CONTROL_MASK, mode),
            Some(b"\x1b[105;5u".to_vec())
        );
        assert_eq!(
            translate_key_with_mode(
                Key::A,
                ModifierType::CONTROL_MASK | ModifierType::SHIFT_MASK,
                mode
            ),
            Some(b"\x1b[97;6u".to_vec())
        );
    }

    #[test]
    fn test_kitty_event_types_alternate_keys_and_associated_text() {
        // 1. Key release is ignored when REPORT_EVENT_TYPES is not active
        assert_eq!(
            translate_key_event(
                Key::a,
                ModifierType::empty(),
                TermMode::DISAMBIGUATE_ESC_CODES,
                KeyEventType::Release
            ),
            None
        );

        // 2. Under DISAMBIGUATE_ESC_CODES | REPORT_EVENT_TYPES (without REPORT_ALL_KEYS_AS_ESC):
        //    - Plain text keys (`a`) and unmodified `Return`/`Tab`/`BackSpace` MUST NOT emit
        //      release CSI u sequences (Kitty spec safety invariant so `reset<Enter>` works).
        //    - Modified keys (`Ctrl+a`, `Shift+Return`) and functional keys (`Escape`, `Up`, `Page_Up`)
        //      DO emit `:2` repeat and `:3` release suffixes!
        let ev_mode = TermMode::DISAMBIGUATE_ESC_CODES | TermMode::REPORT_EVENT_TYPES;
        assert_eq!(
            translate_key_event(Key::a, ModifierType::empty(), ev_mode, KeyEventType::Release),
            None
        );
        assert_eq!(
            translate_key_event(Key::a, ModifierType::empty(), ev_mode, KeyEventType::Repeat),
            Some(b"a".to_vec())
        );
        for legacy_key in [Key::Return, Key::Tab, Key::BackSpace] {
            assert_eq!(
                translate_key_event(legacy_key, ModifierType::empty(), ev_mode, KeyEventType::Release),
                None
            );
        }
        assert_eq!(
            translate_key_event(
                Key::Return,
                ModifierType::SHIFT_MASK,
                ev_mode,
                KeyEventType::Release
            ),
            Some(b"\x1b[13;2:3u".to_vec())
        );
        assert_eq!(
            translate_key_event(
                Key::Escape,
                ModifierType::empty(),
                ev_mode,
                KeyEventType::Release
            ),
            Some(b"\x1b[27;1:3u".to_vec())
        );
        assert_eq!(
            translate_key_event(
                Key::a,
                ModifierType::CONTROL_MASK,
                ev_mode,
                KeyEventType::Release
            ),
            Some(b"\x1b[97;5:3u".to_vec())
        );
        assert_eq!(
            translate_key_event(
                Key::Up,
                ModifierType::empty(),
                ev_mode,
                KeyEventType::Release
            ),
            Some(b"\x1b[1;1:3A".to_vec())
        );
        assert_eq!(
            translate_key_event(
                Key::Page_Up,
                ModifierType::empty(),
                ev_mode,
                KeyEventType::Repeat
            ),
            Some(b"\x1b[5;1:2~".to_vec())
        );

        // 3. When REPORT_ALL_KEYS_AS_ESC (8) IS active, plain `a` and `Return` DO emit `:3` release!
        let all_ev_mode = TermMode::REPORT_ALL_KEYS_AS_ESC | TermMode::REPORT_EVENT_TYPES;
        assert_eq!(
            translate_key_event(Key::a, ModifierType::empty(), all_ev_mode, KeyEventType::Release),
            Some(b"\x1b[97;1:3u".to_vec())
        );
        assert_eq!(
            translate_key_event(
                Key::Return,
                ModifierType::empty(),
                all_ev_mode,
                KeyEventType::Release
            ),
            Some(b"\x1b[13;1:3u".to_vec())
        );

        // 4. REPORT_ALTERNATE_KEYS (4) encodes `base:shifted` and non-Latin `base::pc101` / `base:shifted:pc101`
        let alt_mode = TermMode::DISAMBIGUATE_ESC_CODES | TermMode::REPORT_ALTERNATE_KEYS;
        assert_eq!(
            translate_key_with_mode(
                Key::A,
                ModifierType::CONTROL_MASK | ModifierType::SHIFT_MASK,
                alt_mode
            ),
            Some(b"\x1b[97:65;6u".to_vec())
        );
        // Cyrillic 'с' (U+0441 = 1089, shifted U+0421 = 1057) on physical 'c' (99) key
        assert_eq!(
            translate_key_event_with_base(
                Key::Cyrillic_es,
                Some('c'),
                ModifierType::CONTROL_MASK,
                alt_mode,
                KeyEventType::Press
            ),
            Some(b"\x1b[1089::99;5u".to_vec())
        );
        assert_eq!(
            translate_key_event_with_base(
                Key::Cyrillic_ES,
                Some('c'),
                ModifierType::CONTROL_MASK | ModifierType::SHIFT_MASK,
                alt_mode,
                KeyEventType::Press
            ),
            Some(b"\x1b[1089:1057:99;6u".to_vec())
        );

        // 5. REPORT_ALL_KEYS_AS_ESC (8) | REPORT_ALTERNATE_KEYS (4) | REPORT_ASSOCIATED_TEXT (16)
        let full_mode = TermMode::REPORT_ALL_KEYS_AS_ESC
            | TermMode::REPORT_ALTERNATE_KEYS
            | TermMode::REPORT_ASSOCIATED_TEXT;
        assert_eq!(
            translate_key_with_mode(Key::a, ModifierType::empty(), full_mode),
            Some(b"\x1b[97;;97u".to_vec())
        );
        assert_eq!(
            translate_key_with_mode(Key::A, ModifierType::SHIFT_MASK, full_mode),
            Some(b"\x1b[97:65;2;65u".to_vec())
        );

        // 6. Super (+8), Hyper (+16), Meta (+32), CapsLock (+64 only under REPORT_ALL_KEYS_AS_ESC), F13 (57376), and standalone modifiers
        assert_eq!(
            translate_key_with_mode(
                Key::k,
                ModifierType::SUPER_MASK,
                TermMode::DISAMBIGUATE_ESC_CODES
            ),
            Some(b"\x1b[107;9u".to_vec())
        );
        assert_eq!(
            translate_key_with_mode(
                Key::k,
                ModifierType::HYPER_MASK | ModifierType::META_MASK,
                TermMode::DISAMBIGUATE_ESC_CODES
            ),
            Some(b"\x1b[107;49u".to_vec())
        );
        // CapsLock bit (+64 -> 65) is omitted under DISAMBIGUATE_ESC_CODES alone, included under REPORT_ALL_KEYS_AS_ESC
        assert_eq!(
            translate_key_with_mode(
                Key::k,
                ModifierType::CONTROL_MASK | ModifierType::LOCK_MASK,
                TermMode::DISAMBIGUATE_ESC_CODES
            ),
            Some(b"\x1b[107;5u".to_vec())
        );
        assert_eq!(
            translate_key_with_mode(
                Key::k,
                ModifierType::LOCK_MASK,
                TermMode::REPORT_ALL_KEYS_AS_ESC
            ),
            Some(b"\x1b[107;65u".to_vec())
        );
        assert_eq!(
            translate_key_with_mode(Key::F13, ModifierType::empty(), TermMode::NONE),
            Some(b"\x1b[57376u".to_vec())
        );
        assert_eq!(
            translate_key_with_mode(
                Key::Shift_L,
                ModifierType::empty(),
                TermMode::REPORT_ALL_KEYS_AS_ESC
            ),
            Some(b"\x1b[57441;2u".to_vec())
        );
    }

    #[test]
    fn test_xterm_modify_other_keys_1_and_2() {
        let mode2 = TermMode::MODIFY_OTHER_KEYS_2;
        let mode1 = TermMode::MODIFY_OTHER_KEYS_1;

        for mode in [mode1, mode2] {
            assert_eq!(
                translate_key_with_mode(Key::Escape, ModifierType::empty(), mode),
                Some(vec![0x1b])
            );
            assert_eq!(
                translate_key_with_mode(Key::Return, ModifierType::empty(), mode),
                Some(vec![b'\r'])
            );
            assert_eq!(
                translate_key_with_mode(Key::Tab, ModifierType::empty(), mode),
                Some(vec![b'\t'])
            );
            assert_eq!(
                translate_key_with_mode(Key::BackSpace, ModifierType::empty(), mode),
                Some(vec![0x7f])
            );
            assert_eq!(
                translate_key_with_mode(Key::a, ModifierType::empty(), mode),
                Some(b"a".to_vec())
            );
            assert_eq!(
                translate_key_with_mode(Key::A, ModifierType::SHIFT_MASK, mode),
                Some(b"A".to_vec())
            );
            assert_eq!(
                translate_key_with_mode(Key::at, ModifierType::SHIFT_MASK, mode),
                Some(b"@".to_vec())
            );
        }

        assert_eq!(
            translate_key_with_mode(Key::Escape, ModifierType::SHIFT_MASK, mode2),
            Some(b"\x1b[27;2;27~".to_vec())
        );
        assert_eq!(
            translate_key_with_mode(Key::Return, ModifierType::SHIFT_MASK, mode2),
            Some(b"\x1b[27;2;13~".to_vec())
        );
        assert_eq!(
            translate_key_with_mode(Key::Return, ModifierType::CONTROL_MASK, mode2),
            Some(b"\x1b[27;5;13~".to_vec())
        );
        assert_eq!(
            translate_key_with_mode(Key::ISO_Left_Tab, ModifierType::SHIFT_MASK, mode2),
            Some(b"\x1b[27;2;9~".to_vec())
        );
        assert_eq!(
            translate_key_with_mode(Key::Tab, ModifierType::CONTROL_MASK, mode2),
            Some(b"\x1b[27;5;9~".to_vec())
        );
        assert_eq!(
            translate_key_with_mode(Key::BackSpace, ModifierType::CONTROL_MASK, mode2),
            Some(b"\x1b[27;5;127~".to_vec())
        );
        assert_eq!(
            translate_key_with_mode(Key::space, ModifierType::SHIFT_MASK, mode2),
            Some(b"\x1b[27;2;32~".to_vec())
        );
        assert_eq!(
            translate_key_with_mode(Key::v, ModifierType::CONTROL_MASK, mode2),
            Some(b"\x1b[27;5;118~".to_vec())
        );
        assert_eq!(
            translate_key_with_mode(
                Key::V,
                ModifierType::CONTROL_MASK | ModifierType::SHIFT_MASK,
                mode2
            ),
            Some(b"\x1b[27;6;86~".to_vec())
        );
        assert_eq!(
            translate_key_with_mode(Key::bracketleft, ModifierType::CONTROL_MASK, mode2),
            Some(b"\x1b[27;5;91~".to_vec())
        );
        assert_eq!(
            translate_key_with_mode(
                Key::braceleft,
                ModifierType::CONTROL_MASK | ModifierType::SHIFT_MASK,
                mode2
            ),
            Some(b"\x1b[27;6;123~".to_vec())
        );
        assert_eq!(
            translate_key_with_mode(Key::x, ModifierType::ALT_MASK, mode2),
            Some(b"\x1b[27;3;120~".to_vec())
        );

        assert_eq!(
            translate_key_with_mode(Key::v, ModifierType::CONTROL_MASK, mode1),
            Some(vec![0x16])
        );
        assert_eq!(
            translate_key_with_mode(Key::i, ModifierType::CONTROL_MASK, mode1),
            Some(vec![0x09])
        );
        assert_eq!(
            translate_key_with_mode(Key::ISO_Left_Tab, ModifierType::SHIFT_MASK, mode1),
            Some(b"\x1b[Z".to_vec())
        );
        assert_eq!(
            translate_key_with_mode(
                Key::I,
                ModifierType::CONTROL_MASK | ModifierType::SHIFT_MASK,
                mode1
            ),
            Some(b"\x1b[27;6;73~".to_vec())
        );
        assert_eq!(
            translate_key_with_mode(Key::semicolon, ModifierType::CONTROL_MASK, mode1),
            Some(b"\x1b[27;5;59~".to_vec())
        );
        assert_eq!(
            translate_key_with_mode(Key::_1, ModifierType::CONTROL_MASK, mode1),
            Some(b"\x1b[27;5;49~".to_vec())
        );
        assert_eq!(
            translate_key_with_mode(Key::Return, ModifierType::SHIFT_MASK, mode1),
            Some(b"\x1b[27;2;13~".to_vec())
        );
        assert_eq!(
            translate_key_with_mode(Key::Tab, ModifierType::CONTROL_MASK, mode1),
            Some(b"\x1b[27;5;9~".to_vec())
        );
    }
}
