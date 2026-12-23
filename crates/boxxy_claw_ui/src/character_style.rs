//! How characters look everywhere in Claw: their names, colours and pictures.

use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::sync::LazyLock;
use std::sync::atomic::{AtomicU64, Ordering};

use boxxy_assets::user::get_user_avatar_path;
use boxxy_claw_protocol::character_loader::{
    resolve_character_avatar_path, resolve_character_portrait_path,
};
use boxxy_claw_protocol::characters::{
    CHARACTER_CACHE, CharacterInfo, INCOGNITO_COLOR, INCOGNITO_DISPLAY_NAME, find_character_exact,
    is_incognito_character,
};
use boxxy_core_widgets::PortraitImageCache;
use boxxy_themes::app_theme::readable_color_on_surface;
use boxxy_themes::{BoxxyTokens, parse_rune_color};
use rune::{Color, El, Pixels, SurfaceFit, TextStyle, el, text};

/// The user's colour until they pick one.
pub const DEFAULT_USER_COLOR: &str = "#0461be";

/// Decoded pictures by path. Reading it never touches the disk; the app requests the loads and
/// calls [`note_character_image`] after each.
pub static CHARACTER_IMAGES: LazyLock<PortraitImageCache> = LazyLock::new(PortraitImageCache::new);

static IMAGES_REVISION: AtomicU64 = AtomicU64::new(0);

/// Tells views that [`CHARACTER_IMAGES`] changed.
pub fn note_character_image() {
    IMAGES_REVISION.fetch_add(1, Ordering::Relaxed);
}

#[must_use]
pub fn character_images_revision() -> u64 {
    IMAGES_REVISION.load(Ordering::Relaxed)
}

/// Who a row is from.
#[derive(Clone, Debug, Default)]
pub struct Speaker {
    pub name: String,
    /// Empty when the speaker has no colour of their own.
    pub color_hex: String,
    pub avatar: Option<Pixels>,
}

/// Pictures are left out: [`character_images_revision`] tells when they change.
impl Hash for Speaker {
    fn hash<H: Hasher>(&self, state: &mut H) {
        self.name.hash(state);
        self.color_hex.hash(state);
        self.avatar.is_some().hash(state);
    }
}

impl Speaker {
    #[must_use]
    pub fn unknown() -> Self {
        Self {
            name: "Unknown Agent".to_string(),
            ..Self::default()
        }
    }

    /// The colour of the ring around the picture.
    #[must_use]
    pub fn tint(&self, tok: &BoxxyTokens) -> Color {
        parse_rune_color(&self.color_hex, tok.window_fg.alpha(0.5))
    }

    /// The colour of the name, moved towards the text colour where it could not be read.
    #[must_use]
    pub fn title_color(&self, tok: &BoxxyTokens) -> Color {
        let readable = readable_color_on_surface(&self.color_hex, is_dark(tok.window_bg));
        parse_rune_color(&readable, tok.window_fg)
    }
}

fn is_dark(c: Color) -> bool {
    0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b < 0.5
}

/// Finds the character a row is from. A character that was deleted keeps the name it had.
#[must_use]
pub fn resolve_speaker(character_id: Option<&str>, agent_name: Option<&str>) -> Option<Speaker> {
    let id = character_id.unwrap_or_default();
    let name = agent_name.unwrap_or_default();
    if is_incognito_character(id) || is_incognito_character(name) {
        return Some(Speaker {
            name: INCOGNITO_DISPLAY_NAME.to_string(),
            color_hex: INCOGNITO_COLOR.to_string(),
            avatar: None,
        });
    }
    if id.is_empty() && name.trim().is_empty() {
        return None;
    }
    if let Some(info) = find_character_exact(&CHARACTER_CACHE.load(), id, &[name]) {
        return Some(Speaker {
            name: resolve_character_display_name(info),
            color_hex: info.config.color.clone(),
            avatar: cached_avatar(info),
        });
    }
    (!name.trim().is_empty()).then(|| Speaker {
        name: prettify_character_name(name),
        ..Speaker::default()
    })
}

/// Converts a hyphenated or space-separated character identifier (e.g. `"niko-una"`)
/// into title case (`"Niko Una"`).
#[must_use]
pub fn prettify_character_name(raw: &str) -> String {
    raw.split(['-', ' '])
        .filter(|word| !word.is_empty())
        .map(|word| {
            let mut chars = word.chars();
            chars.next().map_or_else(String::new, |first| {
                first.to_uppercase().collect::<String>() + chars.as_str()
            })
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// How long ago a database timestamp was: `3d`, `5h`, `12m` or `now`.
#[must_use]
pub fn format_relative_age(updated_at: &str) -> Option<String> {
    let at = chrono::NaiveDateTime::parse_from_str(updated_at, "%Y-%m-%d %H:%M:%S").ok()?;
    let age = chrono::Utc::now().naive_utc().signed_duration_since(at);
    Some(match (age.num_days(), age.num_hours(), age.num_minutes()) {
        (days, ..) if days > 0 => format!("{days}d"),
        (_, hours, _) if hours > 0 => format!("{hours}h"),
        (.., minutes) if minutes > 0 => format!("{minutes}m"),
        _ => "now".to_string(),
    })
}

/// Resolves the canonical human-readable display name for a [`CharacterInfo`].
#[must_use]
pub fn resolve_character_display_name(info: &CharacterInfo) -> String {
    if info.config.display_name.trim().is_empty() {
        prettify_character_name(&info.config.name)
    } else {
        prettify_character_name(&info.config.display_name)
    }
}

/// Like [`resolve_character_display_name`], but a display name that only repeats the start of the
/// package name gives way to it: `niko` in `niko-una` is "Niko Una".
#[must_use]
pub fn full_character_title(info: &CharacterInfo) -> String {
    let package = prettify_character_name(&info.config.name);
    let display = prettify_character_name(&info.config.display_name);
    let shortened = package.len() > display.len()
        && package
            .get(..display.len())
            .is_some_and(|start| start.eq_ignore_ascii_case(&display))
        && package.as_bytes().get(display.len()) == Some(&b' ');
    if display.is_empty() || shortened {
        package
    } else {
        display
    }
}

/// The files of a character's wide and round pictures.
pub fn card_image_paths(info: &CharacterInfo) -> impl Iterator<Item = PathBuf> + use<> {
    [
        resolve_character_portrait_path(info),
        resolve_character_avatar_path(info),
    ]
    .into_iter()
    .flatten()
}

#[must_use]
pub fn cached_portrait(info: &CharacterInfo) -> Option<Pixels> {
    CHARACTER_IMAGES.get_cached(&resolve_character_portrait_path(info)?)
}

#[must_use]
pub fn cached_avatar(info: &CharacterInfo) -> Option<Pixels> {
    CHARACTER_IMAGES.get_cached(&resolve_character_avatar_path(info)?)
}

#[must_use]
pub fn cached_user_avatar() -> Option<Pixels> {
    CHARACTER_IMAGES.get_cached(&get_user_avatar_path())
}

/// Up to two capitals standing in for a missing picture.
#[must_use]
pub fn initials(name: &str) -> String {
    let mut words = name.split_whitespace().filter_map(|w| w.chars().next());
    let first = words.next();
    let last = words.next_back();
    let letters: String = first.into_iter().chain(last).collect();
    if letters.is_empty() {
        "?".to_string()
    } else {
        letters.to_uppercase()
    }
}

/// A round picture, or the name's initials on `color`.
#[must_use]
pub fn round_avatar(pixels: Option<&Pixels>, name: &str, color: Color, size: f32) -> El {
    let frame = el().size(size, size).radius(size * 0.5);
    match pixels {
        Some(px) => frame.pixels_fit(px, SurfaceFit::Fill),
        None => frame.fill(color.alpha(0.22)).center().child(
            text(initials(name))
                .font(TextStyle::new((size * 0.38).round(), 700.0))
                .color(color),
        ),
    }
}
