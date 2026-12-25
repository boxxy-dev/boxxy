//! OSC 8 hyperlink media preview classification and floating Rune hover card.

#![forbid(unsafe_code)]

use boxxy_assets::image::ThumbnailSpec;
use boxxy_themes::{boxxy_tokens, type_scale};
use boxxy_viewer::LinkSafetyPolicy;
use boxxy_viewer::media::{MediaState, lookup};
use rune::{El, col, el, row, text};
use rune_kit::Kit;

/// Sharp at the largest preview size on a 2x screen.
const PREVIEW_SPEC: ThumbnailSpec = ThumbnailSpec::new(1200, 1200);
/// Leaves room for the file name under small pictures.
const MIN_W: f32 = 90.0;

/// Classified media kind for an OSC 8 hyperlink or file path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Image,
    Video,
}

/// Classifies a URI or path by media extension with zero heap allocations.
#[must_use]
pub fn classify_media_uri(raw: &str) -> Option<MediaKind> {
    let trimmed = raw.trim().trim_matches(|c| c == '\'' || c == '"');
    let without_query = trimmed.split(['?', '#']).next().unwrap_or(trimmed);
    let (_, ext) = without_query.rsplit_once('.')?;

    if ext.eq_ignore_ascii_case("png")
        || ext.eq_ignore_ascii_case("jpg")
        || ext.eq_ignore_ascii_case("jpeg")
        || ext.eq_ignore_ascii_case("gif")
        || ext.eq_ignore_ascii_case("webp")
        || ext.eq_ignore_ascii_case("bmp")
        || ext.eq_ignore_ascii_case("svg")
    {
        Some(MediaKind::Image)
    } else if ext.eq_ignore_ascii_case("mp4")
        || ext.eq_ignore_ascii_case("webm")
        || ext.eq_ignore_ascii_case("mkv")
        || ext.eq_ignore_ascii_case("avi")
        || ext.eq_ignore_ascii_case("mov")
    {
        Some(MediaKind::Video)
    } else {
        None
    }
}

/// Lazily allocated OSC 8 media preview state for a pane.
#[derive(Clone, Debug, Default)]
pub struct MediaPreviewState {
    pub active_uri: Option<String>,
    pub kind: Option<MediaKind>,
    pub anchor_pos: (f32, f32),
    pub is_pinned: bool,
}

impl MediaPreviewState {
    /// Requests a media preview for `uri` at `(x, y)`. Returns `true` if the URI is
    /// a supported media asset and the preview became active.
    pub fn show(&mut self, uri: &str, x: f32, y: f32, is_hover: bool) -> bool {
        if is_hover && self.is_pinned {
            return true;
        }
        let Some(kind) = classify_media_uri(uri) else {
            return false;
        };
        if self.active_uri.as_deref() == Some(uri) {
            if !is_hover {
                self.is_pinned = true;
            }
            return true;
        }
        self.active_uri = Some(uri.to_string());
        self.kind = Some(kind);
        self.anchor_pos = (x, y);
        self.is_pinned = !is_hover;
        true
    }

    pub fn hide_if_not_pinned(&mut self) {
        if !self.is_pinned {
            self.clear();
        }
    }

    pub fn clear(&mut self) {
        self.active_uri = None;
        self.kind = None;
        self.is_pinned = false;
    }
}

/// Size at which a `width` by `height` picture fits `max`, never enlarged.
fn fit_size([width, height]: [u32; 2], max: (f32, f32)) -> (f32, f32) {
    let (w, h) = (width.max(1) as f32, height.max(1) as f32);
    let scale = (max.0 / w).min(max.1 / h).min(1.0);
    ((w * scale).max(1.0), (h * scale).max(1.0))
}

/// Renders the floating OSC 8 media preview card when active, inside a pane of size `pane`.
/// Pictures are no larger than `max`.
#[must_use]
pub fn media_preview_card(
    state: &MediaPreviewState,
    max: (f32, f32),
    pane: (f32, f32),
    key_prefix: &str,
    kit: &Kit,
) -> Option<El> {
    let uri = state.active_uri.as_deref()?;
    let kind = state.kind?;
    let tok = boxxy_tokens(kit);
    let max = (
        max.0.min(pane.0 - 32.0).max(MIN_W),
        max.1.min(pane.1 - 64.0).max(40.0),
    );
    let picture = match kind {
        MediaKind::Image => lookup(uri, PREVIEW_SPEC, LinkSafetyPolicy::LocalAndWeb),
        MediaKind::Video => MediaState::Failed,
    };
    let (pic_w, pic_h) = match &picture {
        MediaState::Ready(image) => fit_size([image.original_width, image.original_height], max),
        _ => (max.0, max.1.min(120.0)),
    };
    let card_w = pic_w.max(MIN_W) + 16.0;
    let card_h = pic_h + 52.0;

    let file_name = uri
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(uri);

    let badge_label = match kind {
        MediaKind::Image => "IMAGE",
        MediaKind::Video => "VIDEO",
    };

    let mut content = col()
        .key(format!("{key_prefix}-card"))
        .w(card_w)
        .px(8.0)
        .py(8.0)
        .gap(6.0)
        .radius(10.0)
        .fill(tok.popover_bg)
        .border(tok.border_width, tok.ink_border)
        .box_shadow(tok.shadow_popover)
        .label("Media Preview");

    if let MediaState::Ready(image) = &picture {
        content = content.child(
            row().w_full().justify_center().child(
                el().key(format!("{key_prefix}-img"))
                    .size(pic_w, pic_h)
                    .radius(6.0)
                    .pixels(&image.pixels),
            ),
        );
    } else {
        content = content.child(
            el().key(format!("{key_prefix}-placeholder"))
                .w_full()
                .h(pic_h)
                .radius(6.0)
                .fill(tok.window_bg)
                .border(tok.thin_border, tok.ink_border)
                .items_center()
                .justify_center()
                .child(
                    text(match (kind, &picture) {
                        (MediaKind::Video, _) => "Video Preview",
                        (_, MediaState::Loading) => "Loading…",
                        _ => "Cannot show this image",
                    })
                    .font(type_scale::CAPTION_HEADING)
                    .color(tok.card_fg.alpha(0.7)),
                ),
        );
    }

    content = content.child(
        row()
            .key(format!("{key_prefix}-meta"))
            .w_full()
            .gap(6.0)
            .items_center()
            .child(
                el().px(6.0)
                    .py(2.0)
                    .radius(4.0)
                    .fill(tok.secondary_subtle)
                    .border(1.0, tok.secondary_readable)
                    .child(
                        text(badge_label)
                            .font(type_scale::em(0.72, 700.0))
                            .color(tok.secondary_readable),
                    ),
            )
            .child(
                text(file_name)
                    .shrink()
                    .truncate()
                    .font(type_scale::CAPTION)
                    .color(tok.popover_fg),
            ),
    );

    Some(
        el().key(format!("{key_prefix}-pos"))
            .absolute(
                state.anchor_pos.0.min(pane.0 - card_w - 8.0).max(8.0),
                state.anchor_pos.1.min(pane.1 - card_h - 8.0).max(8.0),
            )
            .child(content),
    )
}

/// Strips an optional hostname authority from `file://hostname/path` URIs
/// (as emitted by OSC 8 producers like `ls --hyperlink` or `eza`) so local openers
/// treat them as local `file:///path` URIs.
#[must_use]
pub fn normalize_file_uri(uri: &str) -> String {
    if let Some(after_scheme) = uri.strip_prefix("file://")
        && !after_scheme.starts_with('/')
        && let Some(slash_idx) = after_scheme.find('/')
    {
        return format!("file://{}", &after_scheme[slash_idx..]);
    }
    uri.to_string()
}

/// Resolves a matched terminal path (supporting `~`, `~/`, `./`, `../`, `/`, relative
/// paths, and optional `:line` or `:line:col` suffixes) against `working_dir`
/// (and its ancestor directories or `$HOME`) if the target exists on disk.
///
/// Must **never** be called during `view` or pointer hover motion — strictly on explicit
/// `Ctrl+Click` or right-click menu construction (0 Hz / zero-I/O hover discipline).
#[must_use]
pub fn resolve_local_path(
    raw_match: &str,
    working_dir: Option<&str>,
) -> Option<std::path::PathBuf> {
    use std::path::{Path, PathBuf};

    fn strip_line_col(s: &str) -> &str {
        if let Some((before, last)) = s.rsplit_once(':')
            && !last.is_empty()
            && last.bytes().all(|b| b.is_ascii_digit())
        {
            if let Some((before2, mid)) = before.rsplit_once(':')
                && !mid.is_empty()
                && mid.bytes().all(|b| b.is_ascii_digit())
            {
                return before2;
            }
            return before;
        }
        s
    }

    let path_str = if Path::new(raw_match).exists() {
        raw_match
    } else {
        strip_line_col(raw_match)
    };
    if path_str.is_empty() {
        return None;
    }

    let canonicalize_existing = |candidate: PathBuf| -> Option<PathBuf> {
        candidate
            .exists()
            .then(|| candidate.canonicalize().unwrap_or(candidate))
    };

    if path_str == "~" || path_str == "~/" {
        let home = std::env::var("HOME").ok()?;
        return canonicalize_existing(PathBuf::from(home));
    }

    if let Some(rest) = path_str.strip_prefix("~/") {
        let home = std::env::var("HOME").ok()?;
        return canonicalize_existing(PathBuf::from(home).join(rest));
    }

    if path_str.starts_with('/') {
        return canonicalize_existing(PathBuf::from(path_str));
    }

    if let Some(cwd) = working_dir {
        let normalized_cwd = normalize_file_uri(cwd);
        let clean_cwd = normalized_cwd
            .strip_prefix("file://")
            .unwrap_or(&normalized_cwd);
        if !clean_cwd.is_empty() {
            let cwd_path = Path::new(clean_cwd);
            for ancestor in cwd_path.ancestors() {
                if let Some(found) = canonicalize_existing(ancestor.join(path_str)) {
                    return Some(found);
                }
            }
        }
    }

    if let Ok(home) = std::env::var("HOME")
        && !home.is_empty()
        && let Some(found) = canonicalize_existing(PathBuf::from(home).join(path_str))
    {
        return Some(found);
    }

    canonicalize_existing(PathBuf::from(path_str))
}

#[cfg(test)]
mod tests {
    use super::fit_size;

    #[test]
    fn pictures_shrink_to_the_limits_and_never_grow() {
        assert_eq!(fit_size([1200, 600], (300.0, 200.0)), (300.0, 150.0));
        assert_eq!(fit_size([400, 800], (300.0, 200.0)), (100.0, 200.0));
        assert_eq!(fit_size([64, 32], (300.0, 200.0)), (64.0, 32.0));
    }
}
