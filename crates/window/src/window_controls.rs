//! Desktop-aware window caption controls (`Minimize`, `Maximize`, `Close`) rendered as
//! unified `32×32pt` Boxxy tactile icon buttons (`BOXXY_THEME_API.md` §5.4).
//!
//! Honors GNOME / GTK `button-layout` (e.g. `appmenu:close` on GNOME, `appmenu:minimize,maximize,close`
//! on KDE/Ubuntu, or `close,minimize,maximize:appmenu` on left-handed layouts) and caches the
//! probed layout once per process so `view` and `poll` never perform disk or subprocess I/O.

#![forbid(unsafe_code)]

use std::sync::OnceLock;

use boxxy_core_widgets::{HEADER_ICON_WIDTH, TactileButton};
use boxxy_themes::boxxy_tokens;
use rune::{El, Tx, row};
use rune_kit::Kit;

use crate::shell::WindowAction;

/// Standard window caption button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WindowControlButton {
    Minimize,
    Maximize,
    Close,
}

/// Leading and trailing window caption buttons parsed from the desktop's `button-layout`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowButtonLayout {
    pub leading: Vec<WindowControlButton>,
    pub trailing: Vec<WindowControlButton>,
}

impl Default for WindowButtonLayout {
    fn default() -> Self {
        Self::gnome_default()
    }
}

impl WindowButtonLayout {
    /// GNOME's default layout (`appmenu:close`): single Close button on the trailing edge.
    #[must_use]
    pub fn gnome_default() -> Self {
        Self {
            leading: Vec::new(),
            trailing: vec![WindowControlButton::Close],
        }
    }

    /// Classic 3-button trailing layout (`appmenu:minimize,maximize,close`).
    #[must_use]
    pub fn three_button_trailing() -> Self {
        Self {
            leading: Vec::new(),
            trailing: vec![
                WindowControlButton::Minimize,
                WindowControlButton::Maximize,
                WindowControlButton::Close,
            ],
        }
    }

    /// Parses a GTK / GNOME `button-layout` string such as `"appmenu:close"`,
    /// `"appmenu:minimize,maximize,close"`, or `"close,minimize,maximize:appmenu"`.
    #[must_use]
    pub fn parse(spec: &str) -> Self {
        let trimmed = spec.trim().trim_matches('\'').trim_matches('"');
        let (left_raw, right_raw) = match trimmed.split_once(':') {
            Some((l, r)) => (l, r),
            None => ("", trimmed),
        };
        let leading = parse_side(left_raw);
        let trailing = parse_side(right_raw);
        if leading.is_empty() && trailing.is_empty() {
            return Self::gnome_default();
        }
        Self { leading, trailing }
    }

    /// Returns the cached desktop button layout, probing once per process.
    #[must_use]
    pub fn detect() -> &'static Self {
        static LAYOUT: OnceLock<WindowButtonLayout> = OnceLock::new();
        LAYOUT.get_or_init(detect_desktop_layout)
    }

    /// Estimated horizontal width in logical points occupied by `buttons` (including internal gaps).
    #[must_use]
    pub fn width_for(buttons: &[WindowControlButton]) -> f32 {
        if buttons.is_empty() {
            return 0.0;
        }
        let n = buttons.len() as f32;
        n * HEADER_ICON_WIDTH + (n - 1.0) * 6.0
    }
}

fn parse_side(side: &str) -> Vec<WindowControlButton> {
    let mut out = Vec::new();
    for token in side.split(',') {
        let btn = match token.trim().to_ascii_lowercase().as_str() {
            "minimize" => Some(WindowControlButton::Minimize),
            "maximize" => Some(WindowControlButton::Maximize),
            "close" => Some(WindowControlButton::Close),
            _ => None,
        };
        if let Some(b) = btn
            && !out.contains(&b)
        {
            out.push(b);
        }
    }
    out
}

fn detect_desktop_layout() -> WindowButtonLayout {
    #[cfg(target_os = "linux")]
    {
        if let Some(layout) = probe_gsettings_button_layout() {
            return layout;
        }
        if let Some(layout) = probe_gtk_settings_ini() {
            return layout;
        }
        if let Ok(desktop) = std::env::var("XDG_CURRENT_DESKTOP") {
            let upper = desktop.to_ascii_uppercase();
            if upper.contains("GNOME") || upper.contains("PANTHEON") {
                return WindowButtonLayout::gnome_default();
            }
        }
        WindowButtonLayout::three_button_trailing()
    }
    #[cfg(not(target_os = "linux"))]
    {
        WindowButtonLayout::three_button_trailing()
    }
}

#[cfg(target_os = "linux")]
fn probe_gsettings_button_layout() -> Option<WindowButtonLayout> {
    let output = std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.wm.preferences", "button-layout"])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return None;
    }
    Some(WindowButtonLayout::parse(trimmed))
}

#[cfg(target_os = "linux")]
fn probe_gtk_settings_ini() -> Option<WindowButtonLayout> {
    let config_home = std::env::var_os("XDG_CONFIG_HOME")
        .map(std::path::PathBuf::from)
        .or_else(|| {
            std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join(".config"))
        })?;
    for rel in ["gtk-4.0/settings.ini", "gtk-3.0/settings.ini"] {
        let path = config_home.join(rel);
        let Ok(contents) = std::fs::read_to_string(&path) else {
            continue;
        };
        for line in contents.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("gtk-decoration-layout")
                && let Some((_, val)) = rest.split_once('=')
                && !val.trim().is_empty()
            {
                return Some(WindowButtonLayout::parse(val));
            }
        }
    }
    None
}

/// Renders a row of unified `40×32pt` Boxxy tactile window caption buttons.
pub fn window_controls_row<S, F>(
    key: &str,
    buttons: &[WindowControlButton],
    is_maximized: bool,
    kit: &Kit,
    on_action: F,
) -> El
where
    S: 'static,
    F: Fn(&mut S, WindowAction, &mut Tx) + Clone + 'static,
{
    let tok = boxxy_tokens(kit);
    let mut r = row().key(key).gap(6.0).items_center();
    for &btn in buttons {
        let cb = on_action.clone();
        let el_btn = match btn {
            WindowControlButton::Minimize => {
                TactileButton::header_icon("win-min", "boxxy-minus-symbolic", "Minimize Window")
                    .in_header(tok.headerbar_fg)
                    .build(kit)
                    .on_press(move |s: &mut S, tx: &mut Tx| cb(s, WindowAction::MinimizeWindow, tx))
            }
            WindowControlButton::Maximize => {
                let (icon, label) = if is_maximized {
                    ("boxxy-view-restore-symbolic", "Restore Window")
                } else {
                    ("boxxy-view-fullscreen-symbolic", "Maximize Window")
                };
                TactileButton::header_icon("win-max", icon, label)
                    .in_header(tok.headerbar_fg)
                    .build(kit)
                    .on_press(move |s: &mut S, tx: &mut Tx| cb(s, WindowAction::MaximizeWindow, tx))
            }
            WindowControlButton::Close => TactileButton::header_icon(
                "win-close",
                "boxxy-window-close-symbolic",
                "Close Window",
            )
            .in_header(tok.headerbar_fg)
            .build(kit)
            .on_press(move |s: &mut S, tx: &mut Tx| cb(s, WindowAction::RequestCloseWindow, tx)),
        };
        r = r.child(el_btn.keyboard_focus_only());
    }
    r
}
