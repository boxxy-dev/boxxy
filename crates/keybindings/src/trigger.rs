use bitflags::bitflags;
use std::fmt;

bitflags! {
    /// Standard keyboard modifier flags significant for shortcut matching and persistence.
    #[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
    pub struct Modifiers: u8 {
        const CTRL  = 0b0001;
        const SHIFT = 0b0010;
        const ALT   = 0b0100;
        const SUPER = 0b1000;
    }
}

/// Standard modifier mask considered significant for shortcut matching and persistence.
pub const ACCEL_MOD_MASK: Modifiers = Modifiers::CTRL
    .union(Modifiers::SHIFT)
    .union(Modifiers::ALT)
    .union(Modifiers::SUPER);

/// Pure-Rust normalized key identifier replacing legacy `gdk::Key`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum KeyCode {
    /// Normalized lowercase Unicode character (letters, digits, punctuation).
    Char(char),
    Return,
    Escape,
    BackSpace,
    Delete,
    Insert,
    Tab,
    Space,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    /// Function keys `F1`..=`F35`.
    F(u8),
    /// Media / clipboard hardware keys.
    Copy,
    Paste,
    Cut,
    Undo,
    Redo,
    Menu,
    Print,
    Pause,
    ScrollLock,
    /// Numpad keys.
    KpAdd,
    KpSubtract,
    KpMultiply,
    KpDivide,
    KpEnter,
    KpInsert,
    KpDelete,
    KpHome,
    KpEnd,
    KpPageUp,
    KpPageDown,
    KpUp,
    KpDown,
    KpLeft,
    KpRight,
    KpDigit(u8),
    /// Standalone modifier keys (rejected as non-key chord targets).
    Modifier(StandaloneModifier),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum StandaloneModifier {
    ShiftL,
    ShiftR,
    ControlL,
    ControlR,
    AltL,
    AltR,
    SuperL,
    SuperR,
    MetaL,
    MetaR,
    HyperL,
    HyperR,
    IsoLevel3Shift,
    CapsLock,
    NumLock,
}

impl KeyCode {
    /// Returns a lowercase-normalized version of `self` (`Char` lowercased).
    #[must_use]
    pub fn to_lower(self) -> Self {
        match self {
            Self::Char(c) => Self::Char(c.to_ascii_lowercase()),
            other => other,
        }
    }

    /// Canonical key name for legacy accelerator formatting (`"<Control><Shift>v"`).
    #[must_use]
    pub fn canonical_name(self) -> String {
        match self {
            Self::Char('+') => "plus".to_string(),
            Self::Char('-') => "minus".to_string(),
            Self::Char('=') => "equal".to_string(),
            Self::Char('_') => "underscore".to_string(),
            Self::Char('/') => "slash".to_string(),
            Self::Char('?') => "question".to_string(),
            Self::Char(',') => "comma".to_string(),
            Self::Char('.') => "period".to_string(),
            Self::Char(';') => "semicolon".to_string(),
            Self::Char(':') => "colon".to_string(),
            Self::Char('\'') => "apostrophe".to_string(),
            Self::Char('"') => "quotedbl".to_string(),
            Self::Char('[') => "bracketleft".to_string(),
            Self::Char(']') => "bracketright".to_string(),
            Self::Char('{') => "braceleft".to_string(),
            Self::Char('}') => "braceright".to_string(),
            Self::Char('|') => "bar".to_string(),
            Self::Char('\\') => "backslash".to_string(),
            Self::Char('`') => "grave".to_string(),
            Self::Char('~') => "asciitilde".to_string(),
            Self::Char('!') => "exclam".to_string(),
            Self::Char('@') => "at".to_string(),
            Self::Char('#') => "numbersign".to_string(),
            Self::Char('$') => "dollar".to_string(),
            Self::Char('%') => "percent".to_string(),
            Self::Char('^') => "asciicircum".to_string(),
            Self::Char('&') => "ampersand".to_string(),
            Self::Char('*') => "asterisk".to_string(),
            Self::Char('(') => "parenleft".to_string(),
            Self::Char(')') => "parenright".to_string(),
            Self::Char(c) => c.to_string(),
            Self::Return => "Return".to_string(),
            Self::Escape => "Escape".to_string(),
            Self::BackSpace => "BackSpace".to_string(),
            Self::Delete => "Delete".to_string(),
            Self::Insert => "Insert".to_string(),
            Self::Tab => "Tab".to_string(),
            Self::Space => "space".to_string(),
            Self::Up => "Up".to_string(),
            Self::Down => "Down".to_string(),
            Self::Left => "Left".to_string(),
            Self::Right => "Right".to_string(),
            Self::Home => "Home".to_string(),
            Self::End => "End".to_string(),
            Self::PageUp => "Page_Up".to_string(),
            Self::PageDown => "Page_Down".to_string(),
            Self::F(n) => format!("F{n}"),
            Self::Copy => "Copy".to_string(),
            Self::Paste => "Paste".to_string(),
            Self::Cut => "Cut".to_string(),
            Self::Undo => "Undo".to_string(),
            Self::Redo => "Redo".to_string(),
            Self::Menu => "Menu".to_string(),
            Self::Print => "Print".to_string(),
            Self::Pause => "Pause".to_string(),
            Self::ScrollLock => "Scroll_Lock".to_string(),
            Self::KpAdd => "KP_Add".to_string(),
            Self::KpSubtract => "KP_Subtract".to_string(),
            Self::KpMultiply => "KP_Multiply".to_string(),
            Self::KpDivide => "KP_Divide".to_string(),
            Self::KpEnter => "KP_Enter".to_string(),
            Self::KpInsert => "KP_Insert".to_string(),
            Self::KpDelete => "KP_Delete".to_string(),
            Self::KpHome => "KP_Home".to_string(),
            Self::KpEnd => "KP_End".to_string(),
            Self::KpPageUp => "KP_Page_Up".to_string(),
            Self::KpPageDown => "KP_Page_Down".to_string(),
            Self::KpUp => "KP_Up".to_string(),
            Self::KpDown => "KP_Down".to_string(),
            Self::KpLeft => "KP_Left".to_string(),
            Self::KpRight => "KP_Right".to_string(),
            Self::KpDigit(n) => format!("KP_{n}"),
            Self::Modifier(m) => format!("{m:?}"),
        }
    }
}

/// A normalized single key combination, optionally marked `performable:`.
///
/// Keys are normalized to lowercase so `"Ctrl+Shift+V"`, `"<Control><Shift>v"`,
/// and `"<Ctrl><Shift>V"` compare equal.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Chord {
    pub key: KeyCode,
    pub modifiers: Modifiers,
    pub performable: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TriggerParseError {
    pub input: String,
    pub reason: String,
}

impl fmt::Display for TriggerParseError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "invalid shortcut '{}': {}", self.input, self.reason)
    }
}

impl std::error::Error for TriggerParseError {}

impl Chord {
    /// Constructs a canonical `Chord` from a `KeyCode` and modifier set.
    #[must_use]
    pub fn new(key: KeyCode, modifiers: Modifiers, performable: bool) -> Self {
        let clean_mods = modifiers & ACCEL_MOD_MASK;
        Self {
            key: key.to_lower(),
            modifiers: clean_mods,
            performable,
        }
    }

    /// Identity key ignoring `performable:` for collision and override checks.
    #[must_use]
    pub const fn signature(self) -> (KeyCode, Modifiers) {
        (self.key, self.modifiers)
    }

    /// Returns `true` if this chord is a bare `F1`..=`F12` press with no modifiers.
    #[must_use]
    pub const fn is_bare_function_key(self) -> bool {
        self.modifiers.is_empty() && matches!(self.key, KeyCode::F(1..=12))
    }

    /// Parses either human syntax (`"Ctrl+Shift+V"`, `"Ctrl+/"`, `"performable:Ctrl+C"`)
    /// or legacy GTK accelerator syntax (`"<Ctrl><Shift>v"`, `"<Control>slash"`).
    ///
    /// # Errors
    /// Returns `TriggerParseError` if `raw` is empty, lacks a non-modifier key, or names
    /// an unrecognized modifier or key.
    pub fn parse(raw: &str) -> Result<Self, TriggerParseError> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Err(TriggerParseError {
                input: raw.to_string(),
                reason: "shortcut cannot be empty".to_string(),
            });
        }

        let (performable, body) = strip_performable_prefix(trimmed);
        if body.is_empty() {
            return Err(TriggerParseError {
                input: raw.to_string(),
                reason: "missing key after 'performable:'".to_string(),
            });
        }

        let (mut mods, key_token) = if body.starts_with('<') {
            parse_angle_syntax(body)
        } else {
            parse_human_plus_syntax(body)
        }
        .map_err(|reason| TriggerParseError {
            input: raw.to_string(),
            reason,
        })?;

        // Special-case ISO_Left_Tab -> Shift+Tab normalization.
        if key_token.eq_ignore_ascii_case("iso_left_tab") {
            mods.insert(Modifiers::SHIFT);
            return Ok(Self::new(KeyCode::Tab, mods, performable));
        }

        let Some(key) = parse_key_code(&key_token) else {
            return Err(TriggerParseError {
                input: raw.to_string(),
                reason: format!("unrecognized key '{key_token}'"),
            });
        };

        if is_standalone_modifier(key) {
            return Err(TriggerParseError {
                input: raw.to_string(),
                reason: "shortcut must include a non-modifier key".to_string(),
            });
        }

        Ok(Self::new(key, mods, performable))
    }

    /// Formats as a legacy angle-bracket accelerator string (e.g. `"<Control><Shift>v"`).
    #[must_use]
    pub fn to_accel_string(self) -> String {
        let mut out = String::with_capacity(28);
        if self.modifiers.contains(Modifiers::CTRL) {
            out.push_str("<Control>");
        }
        if self.modifiers.contains(Modifiers::ALT) {
            out.push_str("<Alt>");
        }
        if self.modifiers.contains(Modifiers::SHIFT) {
            out.push_str("<Shift>");
        }
        if self.modifiers.contains(Modifiers::SUPER) {
            out.push_str("<Super>");
        }
        out.push_str(&self.key.canonical_name());
        out
    }

    /// Formats in clean human-readable syntax (`"Ctrl+Shift+V"`, `"performable:Ctrl+C"`, `"Ctrl+/"`)
    /// for `keybindings.toml`, Rune badges, and CLI output.
    #[must_use]
    pub fn to_human_string(self) -> String {
        let mut out = String::with_capacity(24);
        if self.performable {
            out.push_str("performable:");
        }
        if self.modifiers.contains(Modifiers::CTRL) {
            out.push_str("Ctrl+");
        }
        if self.modifiers.contains(Modifiers::ALT) {
            out.push_str("Alt+");
        }
        if self.modifiers.contains(Modifiers::SHIFT) {
            out.push_str("Shift+");
        }
        if self.modifiers.contains(Modifiers::SUPER) {
            out.push_str("Super+");
        }
        out.push_str(&human_key_name(self.key));
        out
    }

    /// The text of each keycap in display order, named as in GTK's shortcut labels
    /// (`["Ctrl", "Shift", "N"]`, `["Ctrl", "+"]`, `["Alt", "←"]`).
    #[must_use]
    pub fn key_labels(self) -> Vec<String> {
        let mut labels: Vec<String> = [
            (Modifiers::SUPER, "Super"),
            (Modifiers::CTRL, "Ctrl"),
            (Modifiers::ALT, "Alt"),
            (Modifiers::SHIFT, "Shift"),
        ]
        .into_iter()
        .filter(|(modifier, _)| self.modifiers.contains(*modifier))
        .map(|(_, label)| label.to_string())
        .collect();
        labels.push(match self.key {
            KeyCode::Return => "⏎".to_string(),
            KeyCode::Escape => "Escape".to_string(),
            KeyCode::Space => "␣".to_string(),
            KeyCode::Up => "↑".to_string(),
            KeyCode::Down => "↓".to_string(),
            KeyCode::Left => "←".to_string(),
            KeyCode::Right => "→".to_string(),
            KeyCode::PageUp => "Page Up".to_string(),
            KeyCode::PageDown => "Page Down".to_string(),
            KeyCode::ScrollLock => "Scroll Lock".to_string(),
            KeyCode::KpAdd => "KP +".to_string(),
            KeyCode::KpSubtract => "KP -".to_string(),
            KeyCode::KpMultiply => "KP *".to_string(),
            KeyCode::KpDivide => "KP /".to_string(),
            KeyCode::KpEnter => "Enter (keypad)".to_string(),
            KeyCode::KpInsert => "Insert (keypad)".to_string(),
            KeyCode::KpDelete => "Delete (keypad)".to_string(),
            KeyCode::KpHome => "Home (keypad)".to_string(),
            KeyCode::KpEnd => "End (keypad)".to_string(),
            KeyCode::KpPageUp => "Page Up (keypad)".to_string(),
            KeyCode::KpPageDown => "Page Down (keypad)".to_string(),
            KeyCode::KpUp => "Up (keypad)".to_string(),
            KeyCode::KpDown => "Down (keypad)".to_string(),
            KeyCode::KpLeft => "Left (keypad)".to_string(),
            KeyCode::KpRight => "Right (keypad)".to_string(),
            KeyCode::KpDigit(n) => format!("KP {n}"),
            key => human_key_name(key),
        });
        labels
    }
}

impl fmt::Display for Chord {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_human_string())
    }
}

#[must_use]
pub fn is_unbind_keyword(raw: &str) -> bool {
    matches!(
        raw.trim().to_ascii_lowercase().as_str(),
        "none" | "disabled" | "unbind" | "unbound" | "never"
    )
}

#[must_use]
pub const fn is_standalone_modifier(key: KeyCode) -> bool {
    matches!(key, KeyCode::Modifier(_))
}

fn strip_performable_prefix(s: &str) -> (bool, &str) {
    const PREFIX: &str = "performable:";
    if s.len() >= PREFIX.len() && s[..PREFIX.len()].eq_ignore_ascii_case(PREFIX) {
        (true, s[PREFIX.len()..].trim())
    } else {
        (false, s)
    }
}

/// Parses `<Control><Shift>v` / `<Ctrl>slash` / `<Ctrl>/` into `(Modifiers, key_token)`.
fn parse_angle_syntax(mut rest: &str) -> Result<(Modifiers, String), String> {
    let mut mods = Modifiers::empty();
    while rest.starts_with('<') {
        let Some(end) = rest.find('>') else {
            return Err("unclosed '<' in modifier".to_string());
        };
        let mod_name = rest[1..end].trim();
        let Some(flag) = map_modifier_token(mod_name) else {
            return Err(format!("unknown modifier '<{mod_name}>'"));
        };
        mods.insert(flag);
        rest = rest[end + 1..].trim();
    }

    let trimmed = rest.trim();
    if trimmed.is_empty() {
        return Err("missing key after modifier".to_string());
    }
    Ok((mods, trimmed.to_string()))
}

/// Parses `"Ctrl+Shift+V"` / `"Ctrl++"` / `"Ctrl+-"` into `(Modifiers, key_token)`.
fn parse_human_plus_syntax(input: &str) -> Result<(Modifiers, String), String> {
    let mut mods = Modifiers::empty();
    let mut rest = input.trim();

    // Peel recognized `Modifier+` prefixes from left to right while preserving trailing `+` keys
    // (so `"Ctrl++"` peels `"Ctrl+"` and leaves `rest == "+"`).
    while let Some((head, tail)) = rest.split_once('+') {
        if tail.is_empty() {
            break;
        }
        let Some(flag) = map_modifier_token(head.trim()) else {
            return Err(format!("unknown modifier '{}'", head.trim()));
        };
        mods.insert(flag);
        rest = tail.trim();
    }

    let trimmed = rest.trim();
    if trimmed.is_empty() {
        return Err(format!("empty or invalid key token '{rest}'"));
    }
    Ok((mods, trimmed.to_string()))
}

fn map_modifier_token(token: &str) -> Option<Modifiers> {
    match token.to_ascii_lowercase().as_str() {
        "ctrl" | "control" | "primary" | "ctl" => Some(Modifiers::CTRL),
        "shift" | "shft" => Some(Modifiers::SHIFT),
        "alt" | "opt" | "option" | "mod1" => Some(Modifiers::ALT),
        "super" | "meta" | "win" | "cmd" | "command" | "mod4" => Some(Modifiers::SUPER),
        _ => None,
    }
}

fn parse_key_code(token: &str) -> Option<KeyCode> {
    let t = token.trim();
    if t.is_empty() {
        return None;
    }

    // Single ASCII character fast path
    if t.len() == 1 {
        let ch = t.as_bytes()[0] as char;
        if ch.is_ascii_graphic() {
            return Some(KeyCode::Char(ch.to_ascii_lowercase()));
        }
        if ch == ' ' {
            return Some(KeyCode::Space);
        }
    }

    let lower = t.to_ascii_lowercase();
    match lower.as_str() {
        "plus" => Some(KeyCode::Char('+')),
        "minus" | "hyphen" => Some(KeyCode::Char('-')),
        "equal" | "equals" => Some(KeyCode::Char('=')),
        "underscore" => Some(KeyCode::Char('_')),
        "slash" => Some(KeyCode::Char('/')),
        "question" => Some(KeyCode::Char('?')),
        "comma" => Some(KeyCode::Char(',')),
        "period" | "dot" => Some(KeyCode::Char('.')),
        "semicolon" => Some(KeyCode::Char(';')),
        "colon" => Some(KeyCode::Char(':')),
        "apostrophe" | "quote" => Some(KeyCode::Char('\'')),
        "quotedbl" => Some(KeyCode::Char('"')),
        "bracketleft" => Some(KeyCode::Char('[')),
        "bracketright" => Some(KeyCode::Char(']')),
        "braceleft" => Some(KeyCode::Char('{')),
        "braceright" => Some(KeyCode::Char('}')),
        "bar" | "pipe" => Some(KeyCode::Char('|')),
        "backslash" => Some(KeyCode::Char('\\')),
        "grave" | "backtick" | "backquote" => Some(KeyCode::Char('`')),
        "asciitilde" | "tilde" => Some(KeyCode::Char('~')),
        "exclam" => Some(KeyCode::Char('!')),
        "at" => Some(KeyCode::Char('@')),
        "numbersign" => Some(KeyCode::Char('#')),
        "dollar" => Some(KeyCode::Char('$')),
        "percent" => Some(KeyCode::Char('%')),
        "asciicircum" => Some(KeyCode::Char('^')),
        "ampersand" => Some(KeyCode::Char('&')),
        "asterisk" => Some(KeyCode::Char('*')),
        "parenleft" => Some(KeyCode::Char('(')),
        "parenright" => Some(KeyCode::Char(')')),
        "enter" | "return" => Some(KeyCode::Return),
        "esc" | "escape" => Some(KeyCode::Escape),
        "backspace" | "bs" => Some(KeyCode::BackSpace),
        "del" | "delete" => Some(KeyCode::Delete),
        "ins" | "insert" => Some(KeyCode::Insert),
        "tab" => Some(KeyCode::Tab),
        "space" => Some(KeyCode::Space),
        "up" | "arrowup" => Some(KeyCode::Up),
        "down" | "arrowdown" => Some(KeyCode::Down),
        "left" | "arrowleft" => Some(KeyCode::Left),
        "right" | "arrowright" => Some(KeyCode::Right),
        "home" => Some(KeyCode::Home),
        "end" => Some(KeyCode::End),
        "pageup" | "pgup" | "page_up" => Some(KeyCode::PageUp),
        "pagedown" | "pgdn" | "pgdown" | "page_down" => Some(KeyCode::PageDown),
        "copy" => Some(KeyCode::Copy),
        "paste" => Some(KeyCode::Paste),
        "cut" => Some(KeyCode::Cut),
        "undo" => Some(KeyCode::Undo),
        "redo" => Some(KeyCode::Redo),
        "menu" => Some(KeyCode::Menu),
        "print" => Some(KeyCode::Print),
        "pause" => Some(KeyCode::Pause),
        "scroll_lock" | "scrolllock" => Some(KeyCode::ScrollLock),
        "kp_add" => Some(KeyCode::KpAdd),
        "kp_subtract" => Some(KeyCode::KpSubtract),
        "kp_multiply" => Some(KeyCode::KpMultiply),
        "kp_divide" => Some(KeyCode::KpDivide),
        "kp_enter" => Some(KeyCode::KpEnter),
        "kp_insert" => Some(KeyCode::KpInsert),
        "kp_delete" => Some(KeyCode::KpDelete),
        "kp_home" => Some(KeyCode::KpHome),
        "kp_end" => Some(KeyCode::KpEnd),
        "kp_page_up" | "kp_pageup" | "kp_prior" => Some(KeyCode::KpPageUp),
        "kp_page_down" | "kp_pagedown" | "kp_next" => Some(KeyCode::KpPageDown),
        "kp_up" => Some(KeyCode::KpUp),
        "kp_down" => Some(KeyCode::KpDown),
        "kp_left" => Some(KeyCode::KpLeft),
        "kp_right" => Some(KeyCode::KpRight),
        "shift_l" => Some(KeyCode::Modifier(StandaloneModifier::ShiftL)),
        "shift_r" => Some(KeyCode::Modifier(StandaloneModifier::ShiftR)),
        "control_l" => Some(KeyCode::Modifier(StandaloneModifier::ControlL)),
        "control_r" => Some(KeyCode::Modifier(StandaloneModifier::ControlR)),
        "alt_l" => Some(KeyCode::Modifier(StandaloneModifier::AltL)),
        "alt_r" => Some(KeyCode::Modifier(StandaloneModifier::AltR)),
        "super_l" => Some(KeyCode::Modifier(StandaloneModifier::SuperL)),
        "super_r" => Some(KeyCode::Modifier(StandaloneModifier::SuperR)),
        "meta_l" => Some(KeyCode::Modifier(StandaloneModifier::MetaL)),
        "meta_r" => Some(KeyCode::Modifier(StandaloneModifier::MetaR)),
        "hyper_l" => Some(KeyCode::Modifier(StandaloneModifier::HyperL)),
        "hyper_r" => Some(KeyCode::Modifier(StandaloneModifier::HyperR)),
        "iso_level3_shift" => Some(KeyCode::Modifier(StandaloneModifier::IsoLevel3Shift)),
        "caps_lock" | "capslock" => Some(KeyCode::Modifier(StandaloneModifier::CapsLock)),
        "num_lock" | "numlock" => Some(KeyCode::Modifier(StandaloneModifier::NumLock)),
        _ => {
            if let Some(rest) = lower.strip_prefix("kp_")
                && rest.len() == 1
                && let Some(d) = rest.chars().next().and_then(|c| c.to_digit(10))
            {
                return Some(KeyCode::KpDigit(d as u8));
            }
            if let Some(rest) = lower.strip_prefix('f')
                && let Ok(n) = rest.parse::<u8>()
                && (1..=35).contains(&n)
            {
                return Some(KeyCode::F(n));
            }
            None
        }
    }
}

fn human_key_name(key: KeyCode) -> String {
    match key {
        KeyCode::Char(c) if c.is_ascii_alphanumeric() => c.to_ascii_uppercase().to_string(),
        KeyCode::Char(c) => c.to_string(),
        KeyCode::Return => "Enter".to_string(),
        KeyCode::Escape => "Esc".to_string(),
        KeyCode::BackSpace => "Backspace".to_string(),
        KeyCode::Delete => "Delete".to_string(),
        KeyCode::Insert => "Insert".to_string(),
        KeyCode::Tab => "Tab".to_string(),
        KeyCode::Space => "Space".to_string(),
        KeyCode::Up => "Up".to_string(),
        KeyCode::Down => "Down".to_string(),
        KeyCode::Left => "Left".to_string(),
        KeyCode::Right => "Right".to_string(),
        KeyCode::Home => "Home".to_string(),
        KeyCode::End => "End".to_string(),
        KeyCode::PageUp => "PageUp".to_string(),
        KeyCode::PageDown => "PageDown".to_string(),
        KeyCode::F(n) => format!("F{n}"),
        other => other.canonical_name(),
    }
}
