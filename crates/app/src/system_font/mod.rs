//! Follows the desktop's interface font for all non-terminal text: its family fills Rune's sans
//! slot, and its size, relative to 11 pt, joins `Cx::system_text_scale` in the window's zoom.
//!
//! This module is platform-neutral. Each platform lists its [`Source`]s, best first, and the
//! best one that answers wins; `freedesktop` does so for Linux and the BSDs, per desktop. A
//! platform without a list keeps the bundled Inter.

#![forbid(unsafe_code)]

#[cfg(all(unix, not(target_os = "macos")))]
mod freedesktop;
#[cfg(test)]
mod tests;

use std::fmt;
use std::path::PathBuf;
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use boxxy_settings::AppState;
use notify::{EventKindMask, RecommendedWatcher, RecursiveMode, Watcher};
use rune::{AppHandle, DesktopSettingWatch};

use crate::live::LiveEvent;
use crate::{BootstrapState, windows};

const FALLBACK_SANS: &str = "Inter";
pub(crate) const MONO_FAMILIES: &str = "ui-monospace";
/// The interface font size Boxxy's layout is designed for (GNOME's default). Points mean the
/// same on every desktop, so Plasma's default 10 pt is drawn smaller, as in GTK.
const DESIGN_SIZE_PT: f32 = 11.0;
/// How long a better source may take to answer before a lesser one is used, so the font doesn't
/// change twice at launch.
const GRACE: Duration = Duration::from_secs(2);
/// Lets a settings file finish being rewritten before it is read again.
const FILE_SETTLE: Duration = Duration::from_millis(150);

/// Style words Pango accepts between the family and the size, compared without hyphens.
const PANGO_STYLE_WORDS: &[&str] = &[
    "normal",
    "roman",
    "oblique",
    "italic",
    "smallcaps",
    "thin",
    "ultralight",
    "extralight",
    "light",
    "semilight",
    "demilight",
    "book",
    "regular",
    "medium",
    "semibold",
    "demibold",
    "bold",
    "ultrabold",
    "extrabold",
    "heavy",
    "black",
    "ultraheavy",
    "extraheavy",
    "ultrablack",
    "extrablack",
    "ultracondensed",
    "extracondensed",
    "condensed",
    "semicondensed",
    "semiexpanded",
    "expanded",
    "extraexpanded",
    "ultraexpanded",
];

/// The desktop's interface font. A desktop may set only a family (COSMIC).
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct InterfaceFont {
    family: Option<String>,
    size_pt: Option<f32>,
}

impl InterfaceFont {
    fn new(family: &str, size_pt: Option<f32>) -> Option<Self> {
        let family = family.trim();
        (!family.is_empty()).then(|| Self {
            family: Some(family.to_string()),
            size_pt: size_pt.filter(|s| s.is_finite() && *s > 0.0),
        })
    }

    /// Parses a Pango description such as `Ubuntu Sans Bold 11 @wght=700`. Style words are
    /// dropped: Boxxy's own text styles pick the weight.
    fn from_pango(description: &str) -> Option<Self> {
        // Font features (`#`) and variation axes (`@opsz=20,wght=100`) trail the size and may
        // hold commas of their own.
        let mut words: Vec<&str> = description
            .split_whitespace()
            .take_while(|w| !w.starts_with('@') && !w.starts_with('#'))
            .collect();
        let mut size_pt = None;
        if words.len() > 1
            && let Some(size) = words.last().and_then(|w| w.parse::<f32>().ok())
        {
            size_pt = Some(size);
            words.pop();
        }
        let joined = words.join(" ");
        let family = if let Some((first, _)) = joined.split_once(',') {
            first.trim().to_string()
        } else {
            while words.len() > 1
                && words.last().is_some_and(|w| {
                    PANGO_STYLE_WORDS.contains(&w.replace('-', "").to_ascii_lowercase().as_str())
                })
            {
                words.pop();
            }
            words.join(" ")
        };
        Self::new(&family, size_pt)
    }

    /// The font the last launch ended with, so Frame 1 already uses it.
    pub(crate) fn cached(state: &AppState) -> Self {
        state
            .interface_font
            .as_deref()
            .and_then(Self::from_pango)
            .unwrap_or_default()
    }

    /// Family list for Rune's sans slot, falling back to the bundled Inter.
    pub(crate) fn sans_families(&self) -> String {
        match &self.family {
            Some(family) => format!("\"{}\", {FALLBACK_SANS}", family.replace('"', "")),
            None => FALLBACK_SANS.to_string(),
        }
    }

    /// Interface scale this font's size asks for (`1.0` at 11 pt).
    pub(crate) fn scale(&self) -> f32 {
        self.size_pt
            .map_or(1.0, |size| (size / DESIGN_SIZE_PT).clamp(0.5, 3.0))
    }
}

/// A Pango description, the format `AppState::interface_font` caches. The comma keeps a family
/// ending in a number or a style word intact.
impl fmt::Display for InterfaceFont {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{},", self.family.as_deref().unwrap_or(FALLBACK_SANS))?;
        match self.size_pt {
            Some(size) => write!(f, " {size}"),
            None => Ok(()),
        }
    }
}

type Parser = fn(&str) -> Option<InterfaceFont>;

/// One place a desktop may keep its interface font.
#[cfg_attr(not(all(unix, not(target_os = "macos"))), allow(dead_code))]
enum Source {
    /// A key of the XDG Settings portal. Works in sandboxes and reports changes.
    Portal {
        namespace: &'static str,
        key: &'static str,
        parse: Parser,
    },
    /// A settings file, watched for changes when no portal answers.
    File { path: PathBuf, parse: Parser },
    /// `font-name` of a `GSettings` schema that no portal serves. Read once per launch.
    GSettings { schema: &'static str },
    /// What the desktop uses when the user never chose a font.
    Assumed {
        family: &'static str,
        size_pt: Option<f32>,
    },
}

impl Source {
    /// Reads the source now. Portals answer later, through their watch.
    fn read(&self) -> Answer {
        let font = match self {
            Self::Portal { .. } => return Answer::Pending,
            Self::File { path, parse } => std::fs::read_to_string(path)
                .ok()
                .and_then(|text| parse(&text)),
            Self::GSettings { schema } => std::process::Command::new("gsettings")
                .args(["get", schema, "font-name"])
                .stderr(std::process::Stdio::null())
                .output()
                .ok()
                .filter(|out| out.status.success())
                .and_then(|out| {
                    let value = String::from_utf8(out.stdout).ok()?;
                    InterfaceFont::from_pango(value.trim().trim_matches('\''))
                }),
            Self::Assumed { family, size_pt } => InterfaceFont::new(family, *size_pt),
        };
        font.map_or(Answer::Missing, Answer::Found)
    }
}

#[derive(Clone, Debug, PartialEq)]
enum Answer {
    Pending,
    Missing,
    Found(InterfaceFont),
}

/// The best answer and its index. `None` while a better source may still answer, unless `waited`.
fn best(answers: &[Answer], waited: bool) -> Option<(usize, &InterfaceFont)> {
    for (index, answer) in answers.iter().enumerate() {
        match answer {
            Answer::Found(font) => return Some((index, font)),
            Answer::Pending if !waited => return None,
            Answer::Pending | Answer::Missing => {}
        }
    }
    None
}

fn platform_sources() -> Vec<Source> {
    #[cfg(all(unix, not(target_os = "macos")))]
    return freedesktop::sources();
    #[cfg(not(all(unix, not(target_os = "macos"))))]
    return Vec::new();
}

enum Message {
    Portal(usize, Option<InterfaceFont>),
    FileChanged,
}

/// Applies the desktop's interface font now and whenever it changes, and caches it for the next
/// launch. `cached` is the description the app was built with. Dropping the result stops
/// following the portal.
pub(crate) fn follow(
    handle: AppHandle<BootstrapState>,
    cached: Option<String>,
) -> Vec<DesktopSettingWatch> {
    let sources = platform_sources();
    if sources.is_empty() {
        return Vec::new();
    }
    let (send, receive) = mpsc::channel();
    let watches = sources
        .iter()
        .enumerate()
        .filter_map(|(index, source)| {
            let Source::Portal {
                namespace,
                key,
                parse,
            } = source
            else {
                return None;
            };
            let (send, parse) = (send.clone(), *parse);
            Some(rune::desktop_setting(namespace, key, move |value| {
                let font = value.as_str().and_then(parse);
                send.send(Message::Portal(index, font)).ok();
            }))
        })
        .collect();
    let mut current = cached.as_deref().and_then(InterfaceFont::from_pango);
    let apply = move |font: &InterfaceFont| {
        if current.as_ref() == Some(font) {
            return;
        }
        current = Some(font.clone());
        let applied = font.clone();
        handle.update(move |s, tx| s.live.use_interface_font(&applied, tx));
        windows::send_to_later_windows(|| LiveEvent::InterfaceFont(font.clone()));
        let description = Some(font.to_string());
        AppState::update(|state| state.interface_font.clone_from(&description));
    };
    if let Err(e) = std::thread::Builder::new()
        .name("boxxy-system-font".into())
        .spawn(move || run(&sources, &send, &receive, GRACE, apply))
    {
        log::warn!("Could not follow the desktop's interface font: {e}");
    }
    watches
}

/// Resolves the font on its own thread. It sleeps until a source changes.
fn run(
    sources: &[Source],
    send: &mpsc::Sender<Message>,
    receive: &mpsc::Receiver<Message>,
    grace: Duration,
    mut apply: impl FnMut(&InterfaceFont),
) {
    let mut answers: Vec<Answer> = sources.iter().map(Source::read).collect();
    let deadline = Instant::now() + grace;
    let mut waited = false;
    let mut file_watcher = None;
    loop {
        let found = best(&answers, waited);
        if let Some((_, font)) = found {
            apply(font);
        }
        let from_portal =
            found.is_some_and(|(index, _)| matches!(sources[index], Source::Portal { .. }));
        if (found.is_some() || waited) && !from_portal && file_watcher.is_none() {
            file_watcher = watch_files(sources, send);
        }

        let message = if waited || found.is_some() {
            receive.recv().map_err(|_| RecvTimeoutError::Disconnected)
        } else {
            receive.recv_timeout(deadline.saturating_duration_since(Instant::now()))
        };
        match message {
            Ok(Message::Portal(index, font)) => {
                answers[index] = font.map_or(Answer::Missing, Answer::Found);
            }
            Ok(Message::FileChanged) => {
                std::thread::sleep(FILE_SETTLE);
                for (answer, source) in answers.iter_mut().zip(sources) {
                    if matches!(source, Source::File { .. }) {
                        *answer = source.read();
                    }
                }
            }
            Err(RecvTimeoutError::Timeout) => waited = true,
            Err(RecvTimeoutError::Disconnected) => return,
        }
    }
}

/// Watches the folders of all file sources, because settings are usually replaced by a rename.
fn watch_files(sources: &[Source], send: &mpsc::Sender<Message>) -> Option<RecommendedWatcher> {
    let paths: Vec<PathBuf> = sources
        .iter()
        .filter_map(|source| match source {
            Source::File { path, .. } => Some(path.clone()),
            _ => None,
        })
        .collect();
    let mut folders: Vec<PathBuf> = paths
        .iter()
        .filter_map(|path| path.parent())
        .filter(|folder| folder.is_dir())
        .map(PathBuf::from)
        .collect();
    folders.sort();
    folders.dedup();
    if folders.is_empty() {
        return None;
    }
    let send = send.clone();
    // `CORE` leaves out reads, so reading a file never triggers another read.
    let config = notify::Config::default().with_event_kinds(EventKindMask::CORE);
    let on_event = move |event: notify::Result<notify::Event>| {
        if let Ok(event) = event
            && event.paths.iter().any(|path| paths.contains(path))
        {
            send.send(Message::FileChanged).ok();
        }
    };
    let mut watcher = RecommendedWatcher::new(on_event, config).ok()?;
    for folder in folders {
        if let Err(e) = watcher.watch(&folder, RecursiveMode::NonRecursive) {
            log::debug!("Not watching {} for font changes: {e}", folder.display());
        }
    }
    Some(watcher)
}
