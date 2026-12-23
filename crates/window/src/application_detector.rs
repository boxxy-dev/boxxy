//! Terminal application category classification (11 categories) mapped directly to
//! pure-Rust `boxxy-gpa` animated vector icon names.

#![forbid(unsafe_code)]

/// Terminal application category classification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ApplicationCategory {
    #[default]
    Idle,
    /// Text editors: `vim`, `vi`, `nvim`, `micro`, `nano`, `hx`, `helix`, `emacs`, `kak`, `msedit`
    Editor,
    /// System and hardware monitors: `btop`, `htop`, `top`, `nvtop`, `iotop`, `btm`, `glances`, `watch`
    Monitor,
    /// Terminal AI coding agents: `opencode`, `claude`, `aider`, `codex`, `goose`
    AiAgent,
    /// Git TUI tools: `lazygit`, `tig`, `gitui`, `gh-dash`
    Git,
    /// Terminal file managers: `yazi`, `ranger`, `nnn`, `lf`, `mc`, `broot`, `vifm`
    FileManager,
    /// Pagers and documentation viewers: `less`, `more`, `man`, `bat`, `glow`, `most`, `info`
    Pager,
    /// Terminal multiplexers: `tmux`, `zellij`, `screen`, `byobu`
    Multiplexer,
    /// Remote shell sessions: `ssh`, `mosh`, `et`, `telnet`
    Remote,
    /// Unrecognized application actively using the alternate screen buffer (`?1049h`)
    GenericTui,
    /// Other running foreground CLI command / build job (`cargo`, `make`, `npm`, `pytest`, etc.)
    RunningCommand,
}

impl ApplicationCategory {
    /// Returns `true` when any foreground application or command is active.
    #[must_use]
    pub const fn is_active(self) -> bool {
        !matches!(self, Self::Idle)
    }

    /// Returns the pure-Rust `boxxy-gpa` icon name for this category.
    #[must_use]
    pub const fn gpa_icon_name(self) -> Option<&'static str> {
        match self {
            Self::Idle => None,
            Self::Editor => Some("boxxy-pencil"),
            Self::AiAgent => Some("boxxy-ai-slop"),
            Self::FileManager => Some("boxxy-folder-silhouette"),
            Self::Git => Some("boxxy-git"),
            Self::Pager => Some("boxxy-text-left"),
            Self::Monitor => Some("boxxy-monitor"),
            Self::RunningCommand => Some("boxxy-celestial-loader"),
            Self::Multiplexer => Some("boxxy-zoom-fit"),
            Self::Remote => Some("boxxy-folder-remote"),
            Self::GenericTui => Some("boxxy-3d-box"),
        }
    }

    /// Human-readable category label for tab hover tooltips.
    #[must_use]
    pub const fn label(self) -> Option<&'static str> {
        match self {
            Self::Idle => None,
            Self::Editor => Some("Text editor"),
            Self::Monitor => Some("System monitor"),
            Self::AiAgent => Some("AI agent"),
            Self::Git => Some("Git interface"),
            Self::FileManager => Some("File manager"),
            Self::Pager => Some("Pager"),
            Self::Multiplexer => Some("Terminal multiplexer"),
            Self::Remote => Some("Remote session"),
            Self::GenericTui => Some("TUI application"),
            Self::RunningCommand => Some("Running command"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TerminalAppState {
    pub foreground_process: Option<String>,
    pub application_category: ApplicationCategory,
    pub alternate_screen_active: bool,
}

/// Pure-Rust `boxxy-gpa` bell notification icon name (`state 0` = resting, `state 1` = ringing).
pub const BELL_GPA_ICON: &str = "boxxy-bell";

/// Claw / timer session indicator states on `BoxxyTab`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum TabIndicatorKind {
    #[default]
    None,
    /// Pending reminder or scheduled task (`boxxy-clock`)
    Timer,
    /// Active Claw session (`boxxy-boxxyclaw`)
    Claw,
}

impl TabIndicatorKind {
    #[must_use]
    pub const fn is_active(self) -> bool {
        !matches!(self, Self::None)
    }

    #[must_use]
    pub const fn gpa_icon_name(self) -> Option<&'static str> {
        match self {
            Self::None => None,
            Self::Timer => Some("boxxy-clock"),
            Self::Claw => Some("boxxy-boxxyclaw"),
        }
    }
}

/// Classifies the current terminal application state from the foreground process
/// name, remote host detection, and VT alternate-screen mode (`?1049h` / `?1049l`).
#[must_use]
pub fn detect_application_state(
    foreground_process: Option<&str>,
    remote_host: Option<&str>,
    alternate_screen_active: bool,
) -> TerminalAppState {
    let fg_clean = foreground_process
        .and_then(normalize_executable_name)
        .filter(|name| !is_shell_executable(name) && !is_prompt_helper_executable(name));

    if remote_host.is_some() {
        return TerminalAppState {
            foreground_process: fg_clean,
            application_category: ApplicationCategory::Remote,
            alternate_screen_active,
        };
    }

    if let Some(ref proc_name) = fg_clean {
        let category = classify_executable(proc_name, alternate_screen_active);
        return TerminalAppState {
            foreground_process: fg_clean,
            application_category: category,
            alternate_screen_active,
        };
    }

    TerminalAppState {
        foreground_process: None,
        application_category: ApplicationCategory::Idle,
        alternate_screen_active,
    }
}

/// Matches a normalized executable basename against the known application registry.
#[must_use]
pub fn classify_executable(name: &str, alternate_screen_active: bool) -> ApplicationCategory {
    match name.to_ascii_lowercase().as_str() {
        "vim" | "vi" | "nvim" | "vimdiff" | "rview" | "rvim" | "micro" | "nano" | "hx"
        | "helix" | "emacs" | "emacsclient" | "kak" | "msedit" | "edit" | "ne" | "joe" | "jed"
        | "mcedit" | "amp" | "lapce" => ApplicationCategory::Editor,

        "btop" | "htop" | "top" | "atop" | "nvtop" | "iotop" | "iftop" | "nethogs" | "btm"
        | "bottom" | "glances" | "nmon" | "s-tui" | "powertop" | "radeontop" | "intel_gpu_top"
        | "watch" => ApplicationCategory::Monitor,

        "opencode" | "claude" | "aider" | "codex" | "goose" => ApplicationCategory::AiAgent,

        "lazygit" | "tig" | "gitui" | "git-absorb" | "gh-dash" => ApplicationCategory::Git,

        "yazi" | "ranger" | "nnn" | "lf" | "mc" | "broot" | "vifm" | "superfile" | "spf"
        | "joshuto" | "xplr" | "tere" => ApplicationCategory::FileManager,

        "less" | "more" | "man" | "most" | "info" | "pinfo" | "bat" | "glow" | "ov" | "moar" => {
            ApplicationCategory::Pager
        }

        "tmux" | "zellij" | "screen" | "byobu" | "abduco" | "dtach" => {
            ApplicationCategory::Multiplexer
        }

        "ssh" | "mosh" | "mosh-client" | "et" | "telnet" => ApplicationCategory::Remote,

        _ if alternate_screen_active => ApplicationCategory::GenericTui,
        _ => ApplicationCategory::RunningCommand,
    }
}

#[must_use]
pub fn normalize_executable_name(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    let token = trimmed.split_whitespace().next()?;
    let base = token.rsplit('/').next().unwrap_or(token);
    let stripped = base.trim_start_matches('-');
    if stripped.is_empty() {
        None
    } else {
        Some(stripped.to_string())
    }
}

#[must_use]
pub fn is_shell_executable(name: &str) -> bool {
    let Some(norm) = normalize_executable_name(name) else {
        return false;
    };
    matches!(
        norm.to_ascii_lowercase().as_str(),
        "sh" | "bash"
            | "zsh"
            | "fish"
            | "nu"
            | "nushell"
            | "dash"
            | "ksh"
            | "mksh"
            | "tcsh"
            | "csh"
            | "elvish"
            | "xonsh"
            | "oil"
            | "osh"
            | "pwsh"
    )
}

#[must_use]
pub fn is_prompt_helper_executable(name: &str) -> bool {
    let Some(norm) = normalize_executable_name(name) else {
        return false;
    };
    matches!(
        norm.to_ascii_lowercase().as_str(),
        "starship" | "gitstatusd" | "gitstatusd-linu" | "direnv"
    )
}

#[must_use]
pub fn is_ssh_executable(name: &str) -> bool {
    let Some(norm) = normalize_executable_name(name) else {
        return false;
    };
    matches!(
        norm.to_ascii_lowercase().as_str(),
        "ssh" | "mosh" | "mosh-client" | "et"
    )
}
