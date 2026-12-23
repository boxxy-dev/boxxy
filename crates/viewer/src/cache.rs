//! Collision-safe LRU caches (`AST_CACHE`, `HIGHLIGHT_CACHE`), two-tier thumbnail caching
//! (Tier-1 memory LRU + Tier-2 `<config_dir>/cache/thumbnails/<sha256>.bxt` disk cache),
//! in-flight thumbnail deduplication, URL/media safety validation, and bounded `ffmpeg` cover extraction.

use crate::highlight::HighlightedCode;
use crate::parser::blocks::{ContentBlock, LinkSafetyPolicy};
use crate::parser::markdown::parse_markdown;
use boxxy_assets::image::{
    ThumbnailOutput, ThumbnailSpec, decode_rgba_from_png, encode_rgba_to_png,
};
use parking_lot::Mutex;
use rune::Pixels;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, VecDeque};
use std::fmt::Write as _;
use std::hash::{Hash, Hasher};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant, UNIX_EPOCH};

/// Memory for decoded pictures. Pictures used within [`THUMB_KEEP`] may exceed it.
const THUMB_MEMORY_BUDGET: usize = 64 * 1024 * 1024;
/// A picture looked up this recently is on screen. Dropping it would load it again at once.
const THUMB_KEEP: Duration = Duration::from_secs(10);
const AST_CACHE_CAPACITY: usize = 512;
const HIGHLIGHT_CACHE_CAPACITY: usize = 512;
const DISK_CACHE_MAGIC: &[u8; 4] = b"BXT1";

/// Compact bounded LRU cache backed by `VecDeque`, supporting zero-allocation borrowed lookups.
pub(crate) struct SimpleLru<K, V> {
    capacity: usize,
    entries: VecDeque<(K, V)>,
}

impl<K: Eq, V: Clone> SimpleLru<K, V> {
    pub(crate) fn new(capacity: usize) -> Self {
        Self {
            capacity,
            entries: VecDeque::with_capacity(capacity),
        }
    }

    pub(crate) fn get_by(&mut self, mut pred: impl FnMut(&K) -> bool) -> Option<V> {
        let pos = self.entries.iter().position(|(k, _)| pred(k))?;
        if pos == 0 {
            return Some(self.entries[0].1.clone());
        }
        let (k, v) = self.entries.remove(pos)?;
        let out = v.clone();
        self.entries.push_front((k, v));
        Some(out)
    }

    pub(crate) fn insert(&mut self, key: K, val: V) {
        if let Some(pos) = self.entries.iter().position(|(k, _)| k == &key) {
            self.entries.remove(pos);
        } else if self.entries.len() >= self.capacity {
            self.entries.pop_back();
        }
        self.entries.push_front((key, val));
    }
}

// ---------------------------------------------------------------------------
// Media Kind & Link / Media Safety Policies
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Image,
    Video,
    Audio,
}

#[must_use]
pub fn clean_local_path(url: &str) -> &str {
    let trimmed = url.trim();
    trimmed
        .strip_prefix("file://")
        .unwrap_or(trimmed)
        .split(['?', '#'])
        .next()
        .unwrap_or(trimmed)
}

/// The file a local media URL names. `file://` URLs are percent-encoded; plain paths are not.
#[must_use]
pub fn local_media_path(url: &str) -> String {
    let trimmed = url.trim();
    let Some(rest) = trimmed.strip_prefix("file://") else {
        return trimmed.to_string();
    };
    let rest = rest.strip_prefix("localhost").unwrap_or(rest);
    let bytes = rest.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let escaped = (bytes[i] == b'%')
            .then(|| rest.get(i + 1..i + 3))
            .flatten()
            .filter(|hex| hex.bytes().all(|b| b.is_ascii_hexdigit()))
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        out.push(escaped.unwrap_or(bytes[i]));
        i += if escaped.is_some() { 3 } else { 1 };
    }
    String::from_utf8(out).unwrap_or_else(|_| rest.to_string())
}

#[must_use]
pub fn is_remote_url(url: &str) -> bool {
    let url = url.trim();
    url.starts_with("https://") || url.starts_with("http://")
}

#[must_use]
pub fn detect_media_kind(url: &str) -> MediaKind {
    let lower = clean_local_path(url).to_ascii_lowercase();
    if lower.ends_with(".mp4")
        || lower.ends_with(".webm")
        || lower.ends_with(".mkv")
        || lower.ends_with(".mov")
        || lower.ends_with(".avi")
    {
        MediaKind::Video
    } else if lower.ends_with(".mp3")
        || lower.ends_with(".flac")
        || lower.ends_with(".wav")
        || lower.ends_with(".ogg")
        || lower.ends_with(".m4a")
        || lower.ends_with(".opus")
        || lower.ends_with(".aac")
    {
        MediaKind::Audio
    } else {
        MediaKind::Image
    }
}

/// Checks whether a hyperlink URI is permitted under `policy`.
///
/// In [`LinkSafetyPolicy::RemoteHttpsOnly`], only `https://` links without control characters
/// or whitespace are permitted (no `http://`, `file://`, `javascript:`, or local paths).
#[must_use]
pub fn is_allowed_link(href: &str, policy: LinkSafetyPolicy) -> bool {
    let trimmed = href.trim();
    if trimmed.is_empty() || trimmed.chars().any(|c| c.is_control()) {
        return false;
    }
    match policy {
        LinkSafetyPolicy::LocalAndWeb => {
            trimmed.starts_with("https://")
                || trimmed.starts_with("http://")
                || trimmed.starts_with("mailto:")
                || trimmed.starts_with("file://")
                || trimmed.starts_with('/')
        }
        LinkSafetyPolicy::RemoteHttpsOnly => {
            if trimmed.chars().any(char::is_whitespace) {
                return false;
            }
            let Some(rest) = trimmed.strip_prefix("https://") else {
                return false;
            };
            let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
            !authority.is_empty() && !authority.contains('@')
        }
    }
}

/// Checks whether a Markdown media URL is allowed under `policy`.
///
/// In [`LinkSafetyPolicy::RemoteHttpsOnly`], local paths, `file://`, `http://`, audio/video
/// extensions (never invoking `ffmpeg`), and third-party tracking domains are rejected; only
/// static `https://` images hosted on `boxxy.dev` (`*.boxxy.dev`) or Boxxy's Supabase storage
/// (`qfwhesnmixgmczkdnvsu.supabase.co`) are permitted.
#[must_use]
pub fn is_allowed_media_url(url: &str, policy: LinkSafetyPolicy) -> bool {
    match policy {
        LinkSafetyPolicy::LocalAndWeb => !url.trim().is_empty(),
        LinkSafetyPolicy::RemoteHttpsOnly => {
            let trimmed = url.trim();
            if trimmed.chars().any(|c| c.is_whitespace() || c.is_control()) {
                return false;
            }
            let Some(rest) = trimmed.strip_prefix("https://") else {
                return false;
            };
            if detect_media_kind(trimmed) != MediaKind::Image {
                return false;
            }
            let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
            if authority.is_empty() || authority.contains('@') {
                return false;
            }
            let host = authority
                .split(':')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase();
            host == "boxxy.dev"
                || host.ends_with(".boxxy.dev")
                || host == "qfwhesnmixgmczkdnvsu.supabase.co"
        }
    }
}

// ---------------------------------------------------------------------------
// Tier-1: In-Memory RGBA Thumbnail LRU Cache + In-Flight Deduplication
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ThumbnailCacheKey {
    pub url: String,
    pub spec: ThumbnailSpec,
}

/// A decoded picture. Every element that shows it shares one GPU upload.
#[derive(Debug, Clone)]
pub struct CachedThumbnail {
    pub pixels: Pixels,
    pub width: u32,
    pub height: u32,
    pub original_width: u32,
    pub original_height: u32,
}

impl From<ThumbnailOutput> for CachedThumbnail {
    fn from(thumb: ThumbnailOutput) -> Self {
        Self {
            pixels: Pixels::from_shared(
                thumb.thumb_width,
                thumb.thumb_height,
                thumb.rgba_bytes.into(),
            ),
            width: thumb.thumb_width,
            height: thumb.thumb_height,
            original_width: thumb.original_width,
            original_height: thumb.original_height,
        }
    }
}

impl CachedThumbnail {
    const fn bytes(&self) -> usize {
        self.width as usize * self.height as usize * 4
    }
}

struct ThumbEntry {
    thumb: CachedThumbnail,
    used: Instant,
}

/// Decoded pictures within a byte budget.
#[derive(Default)]
struct ThumbCache {
    entries: HashMap<ThumbnailCacheKey, ThumbEntry>,
    bytes: usize,
}

impl ThumbCache {
    fn get(&mut self, key: &ThumbnailCacheKey, now: Instant) -> Option<CachedThumbnail> {
        let entry = self.entries.get_mut(key)?;
        entry.used = now;
        Some(entry.thumb.clone())
    }

    fn remove(&mut self, key: &ThumbnailCacheKey) {
        if let Some(old) = self.entries.remove(key) {
            self.bytes -= old.thumb.bytes();
        }
    }

    fn insert(
        &mut self,
        key: ThumbnailCacheKey,
        thumb: CachedThumbnail,
        now: Instant,
        budget: usize,
    ) {
        self.remove(&key);
        self.bytes += thumb.bytes();
        self.entries.insert(key, ThumbEntry { thumb, used: now });
        while self.bytes > budget {
            let oldest = self
                .entries
                .iter()
                .filter(|(_, e)| now.duration_since(e.used) > THUMB_KEEP)
                .min_by_key(|(_, e)| e.used)
                .map(|(k, _)| k.clone());
            let Some(oldest) = oldest else { break };
            self.remove(&oldest);
        }
    }
}

static TIER1_THUMB_CACHE: LazyLock<Mutex<ThumbCache>> = LazyLock::new(Mutex::default);

type InFlightEntry = tokio::sync::watch::Receiver<Option<Option<CachedThumbnail>>>;

static IN_FLIGHT_THUMBS: LazyLock<Mutex<HashMap<ThumbnailCacheKey, InFlightEntry>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// Synchronously queries the Tier-1 in-memory RGBA thumbnail cache.
#[must_use]
pub fn get_cached_thumbnail(key: &ThumbnailCacheKey) -> Option<CachedThumbnail> {
    TIER1_THUMB_CACHE.lock().get(key, Instant::now())
}

/// Inserts a ready-to-render RGBA thumbnail into the Tier-1 in-memory LRU cache.
pub fn insert_cached_thumbnail(key: ThumbnailCacheKey, entry: CachedThumbnail) {
    TIER1_THUMB_CACHE
        .lock()
        .insert(key, entry, Instant::now(), THUMB_MEMORY_BUDGET);
}

/// Drops a picture that is no longer needed, such as a full-size one.
pub fn remove_cached_thumbnail(key: &ThumbnailCacheKey) {
    TIER1_THUMB_CACHE.lock().remove(key);
}

/// Removes an in-flight entry even when its load is cancelled or panics.
struct InFlightCleanup(ThumbnailCacheKey);

impl Drop for InFlightCleanup {
    fn drop(&mut self) {
        IN_FLIGHT_THUMBS.lock().remove(&self.0);
    }
}

/// Deduplicates concurrent async thumbnail decodes for the same `(url, spec)` key.
pub async fn get_or_load_thumbnail_dedup<F, Fut>(
    key: ThumbnailCacheKey,
    loader: F,
) -> Option<CachedThumbnail>
where
    F: FnOnce() -> Fut,
    Fut: std::future::Future<Output = Option<CachedThumbnail>>,
{
    if let Some(hit) = get_cached_thumbnail(&key) {
        return Some(hit);
    }

    let started = {
        let mut map = IN_FLIGHT_THUMBS.lock();
        match map.get(&key) {
            Some(rx) => Err(rx.clone()),
            None => {
                let (tx, rx) = tokio::sync::watch::channel(None);
                map.insert(key.clone(), rx);
                Ok(tx)
            }
        }
    };
    let tx = match started {
        Ok(tx) => tx,
        Err(mut rx) => {
            let result = rx.wait_for(Option::is_some).await.ok()?;
            return result.clone().flatten();
        }
    };

    let cleanup = InFlightCleanup(key);
    let result = loader().await;
    if let Some(ref thumb) = result {
        insert_cached_thumbnail(cleanup.0.clone(), thumb.clone());
    }
    let _ = tx.send(Some(result.clone()));
    result
}

// ---------------------------------------------------------------------------
// Tier-2: Persistent Disk Thumbnail Cache (<config_dir>/cache/thumbnails/)
// ---------------------------------------------------------------------------

fn disk_cache_dir() -> PathBuf {
    boxxy_sys_utils::get_config_dir()
        .join("cache")
        .join("thumbnails")
}

/// Computes the deterministic SHA-256 disk cache filename for a local or remote image.
#[must_use]
pub fn compute_disk_cache_key(
    url_or_path: &str,
    mtime_secs: u64,
    file_len: u64,
    spec: ThumbnailSpec,
) -> String {
    let mut hasher = Sha256::new();
    hasher.update(url_or_path.as_bytes());
    hasher.update(mtime_secs.to_le_bytes());
    hasher.update(file_len.to_le_bytes());
    hasher.update(spec.max_width.to_le_bytes());
    hasher.update(spec.max_height.to_le_bytes());
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(68);
    for b in digest {
        let _ = write!(&mut hex, "{b:02x}");
    }
    hex.push_str(".bxt");
    hex
}

/// Attempts to load a pre-scaled thumbnail from the Tier-2 disk cache.
/// Binary format: `[b"BXT1" (4B), orig_w: u32 LE (4B), orig_h: u32 LE (4B), png_bytes...]`.
pub async fn load_disk_cached_thumbnail(cache_filename: &str) -> Option<ThumbnailOutput> {
    let path = disk_cache_dir().join(cache_filename);
    let bytes = tokio::fs::read(&path).await.ok()?;
    tokio::task::spawn_blocking(move || decode_disk_cache_blob(&bytes))
        .await
        .ok()
        .flatten()
}

/// Writes a generated thumbnail to the Tier-2 disk cache atomically.
pub async fn save_disk_cached_thumbnail(cache_filename: &str, thumb: &ThumbnailOutput) {
    let dir = disk_cache_dir();
    if tokio::fs::create_dir_all(&dir).await.is_err() {
        return;
    }

    let rgba = thumb.rgba_bytes.clone();
    let tw = thumb.thumb_width;
    let th = thumb.thumb_height;
    let orig_w = thumb.original_width;
    let orig_h = thumb.original_height;

    let Ok(Some(blob)) =
        tokio::task::spawn_blocking(move || encode_disk_cache_blob(&rgba, tw, th, orig_w, orig_h))
            .await
    else {
        return;
    };

    let final_path = dir.join(cache_filename);
    let tmp_path = dir.join(format!("{cache_filename}.tmp"));
    if tokio::fs::write(&tmp_path, &blob).await.is_ok() {
        let _ = tokio::fs::rename(&tmp_path, &final_path).await;
    }
}

#[must_use]
pub fn encode_disk_cache_blob(
    rgba: &[u8],
    thumb_w: u32,
    thumb_h: u32,
    orig_w: u32,
    orig_h: u32,
) -> Option<Vec<u8>> {
    let png = encode_rgba_to_png(rgba, thumb_w, thumb_h).ok()?;
    let mut out = Vec::with_capacity(12 + png.len());
    out.extend_from_slice(DISK_CACHE_MAGIC);
    out.extend_from_slice(&orig_w.to_le_bytes());
    out.extend_from_slice(&orig_h.to_le_bytes());
    out.extend_from_slice(&png);
    Some(out)
}

#[must_use]
pub fn decode_disk_cache_blob(blob: &[u8]) -> Option<ThumbnailOutput> {
    if blob.len() <= 12 || &blob[0..4] != DISK_CACHE_MAGIC {
        return None;
    }
    let orig_w = u32::from_le_bytes(blob[4..8].try_into().ok()?);
    let orig_h = u32::from_le_bytes(blob[8..12].try_into().ok()?);
    let (thumb_w, thumb_h, rgba_bytes) = decode_rgba_from_png(&blob[12..]).ok()?;
    Some(ThumbnailOutput {
        rgba_bytes,
        thumb_width: thumb_w,
        thumb_height: thumb_h,
        original_width: orig_w,
        original_height: orig_h,
    })
}

/// Extracts `(mtime_secs, len)` from `std::fs::Metadata` for cache invalidation when local files change.
#[must_use]
pub fn metadata_signature(meta: &std::fs::Metadata) -> (u64, u64) {
    let mtime = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    (mtime, meta.len())
}

/// Extracts one frame of a local video, or the cover of an audio file, with `ffmpeg`. Each run is
/// limited to 5 seconds. Always returns `None` under `RemoteHttpsOnly`.
pub async fn extract_ffmpeg_cover(local_path: &str, policy: LinkSafetyPolicy) -> Option<Vec<u8>> {
    if policy == LinkSafetyPolicy::RemoteHttpsOnly {
        return None;
    }
    if detect_media_kind(local_path) == MediaKind::Audio {
        return run_ffmpeg_frame(local_path, &["-an"], None).await;
    }
    // Clips shorter than a second have no frame there.
    for seek in ["1", "0"] {
        if let Some(frame) = run_ffmpeg_frame(local_path, &[], Some(seek)).await {
            return Some(frame);
        }
    }
    None
}

async fn run_ffmpeg_frame(path: &str, extra: &[&str], seek: Option<&str>) -> Option<Vec<u8>> {
    let mut cmd = tokio::process::Command::new("ffmpeg");
    cmd.args(["-hide_banner", "-v", "error"]);
    if let Some(seek) = seek {
        cmd.args(["-ss", seek]);
    }
    // `file:` keeps a path from being read as an option or as another ffmpeg protocol.
    cmd.arg("-i").arg(format!("file:{path}"));
    cmd.args(extra)
        .args(["-frames:v", "1", "-vf", "scale=640:-1"])
        .args(["-f", "image2pipe", "-vcodec", "png", "pipe:1"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let output = tokio::time::timeout(Duration::from_secs(5), cmd.output())
        .await
        .ok()?
        .ok()?;
    (output.status.success() && !output.stdout.is_empty()).then_some(output.stdout)
}

// ---------------------------------------------------------------------------
// Collision-Safe Parsed Markdown AST Cache & Syntax Highlight Cache
// ---------------------------------------------------------------------------

#[derive(PartialEq, Eq)]
struct AstCacheKey {
    hash: u64,
    raw: Box<str>,
}

#[derive(PartialEq, Eq)]
struct HighlightCacheKey {
    hash: u64,
    is_dark: bool,
    lang: Box<str>,
    code: Box<str>,
}

static AST_CACHE: LazyLock<Mutex<SimpleLru<AstCacheKey, Arc<Vec<ContentBlock>>>>> =
    LazyLock::new(|| Mutex::new(SimpleLru::new(AST_CACHE_CAPACITY)));

static HIGHLIGHT_CACHE: LazyLock<Mutex<SimpleLru<HighlightCacheKey, Arc<HighlightedCode>>>> =
    LazyLock::new(|| Mutex::new(SimpleLru::new(HIGHLIGHT_CACHE_CAPACITY)));

fn hash_str(s: &str) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut hasher);
    hasher.finish()
}

fn hash_highlight(lang: &str, code: &str, is_dark: bool) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    lang.hash(&mut hasher);
    code.hash(&mut hasher);
    is_dark.hash(&mut hasher);
    hasher.finish()
}

/// Returns cached parsed `ContentBlock`s for `input`, or parses and caches them on miss.
/// Lookup compares the 64-bit hash first and verifies exact `&str` equality on match.
#[must_use]
pub fn get_or_parse_markdown(input: &str) -> Arc<Vec<ContentBlock>> {
    let h = hash_str(input);
    if let Some(cached) = AST_CACHE.lock().get_by(|k| k.hash == h && &*k.raw == input) {
        return cached;
    }
    let parsed: Arc<Vec<ContentBlock>> = Arc::new(parse_markdown(input));
    AST_CACHE.lock().insert(
        AstCacheKey {
            hash: h,
            raw: input.into(),
        },
        parsed.clone(),
    );
    parsed
}

/// Synchronously looks up cached `HighlightedCode` spans for a `(lang, display_code, is_dark)` tuple.
#[must_use]
pub fn get_cached_highlight(
    lang: &str,
    display_code: &str,
    is_dark: bool,
) -> Option<Arc<HighlightedCode>> {
    let h = hash_highlight(lang, display_code, is_dark);
    HIGHLIGHT_CACHE.lock().get_by(|k| {
        k.hash == h && k.is_dark == is_dark && &*k.lang == lang && &*k.code == display_code
    })
}

/// Stores `HighlightedCode` spans in the highlight LRU cache.
pub fn insert_cached_highlight(
    lang: &str,
    display_code: &str,
    is_dark: bool,
    highlighted: Arc<HighlightedCode>,
) {
    let h = hash_highlight(lang, display_code, is_dark);
    HIGHLIGHT_CACHE.lock().insert(
        HighlightCacheKey {
            hash: h,
            is_dark,
            lang: lang.into(),
            code: display_code.into(),
        },
        highlighted,
    );
}
