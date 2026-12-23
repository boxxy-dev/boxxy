//! Pictures in views: a view asks for one with [`lookup`], which reads memory only. A missing one
//! is loaded on the runtime, and the app is told when it is ready or cannot be shown.

use std::collections::HashMap;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use boxxy_assets::image::{MAX_THUMBNAIL_INPUT_BYTES, ThumbnailSpec, generate_thumbnail};
use parking_lot::Mutex;
use tokio::sync::Semaphore;

use crate::cache::{
    CachedThumbnail, MediaKind, ThumbnailCacheKey, compute_disk_cache_key, detect_media_kind,
    extract_ffmpeg_cover, get_cached_thumbnail, get_or_load_thumbnail_dedup, is_allowed_media_url,
    is_remote_url, load_disk_cached_thumbnail, local_media_path, metadata_signature,
    remove_cached_thumbnail, save_disk_cached_thumbnail,
};
use crate::parser::blocks::LinkSafetyPolicy;

/// A picture as the lightbox shows it.
pub const FULL_SPEC: ThumbnailSpec = ThumbnailSpec::new(4096, 4096);
/// A picture in a card of its own or in a table.
pub const CARD_SPEC: ThumbnailSpec = ThumbnailSpec::new(640, 400);
/// A picture in a gallery.
pub const GALLERY_SPEC: ThumbnailSpec = ThumbnailSpec::new(560, 350);
/// A small square beside a prompt.
pub const ATTACHMENT_SPEC: ThumbnailSpec = ThumbnailSpec::new(224, 224);

const HTTP_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a failed load is not tried again.
const RETRY_AFTER: Duration = Duration::from_secs(30);
/// Pictures decoded at the same time.
const MAX_LOADS: usize = 4;
/// Sizes remembered of pictures that were dropped from memory.
const MAX_SIZES: usize = 4096;

/// What a view can show of a picture now.
#[derive(Debug, Clone)]
pub enum MediaState {
    Loading,
    Ready(CachedThumbnail),
    Failed,
}

enum Status {
    Loading,
    Failed { at: Instant, retrying: bool },
}

type Notifier = Arc<dyn Fn() + Send + Sync>;

#[derive(Default)]
struct Registry {
    status: HashMap<ThumbnailCacheKey, Status>,
    /// Sizes outlive the pictures, so a row keeps its height while one loads again.
    sizes: HashMap<ThumbnailCacheKey, [u32; 2]>,
    notifier: Option<Notifier>,
}

static REGISTRY: LazyLock<Mutex<Registry>> = LazyLock::new(Mutex::default);
static REVISION: AtomicU64 = AtomicU64::new(0);
static LOADS: Semaphore = Semaphore::const_new(MAX_LOADS);

/// Changes when a picture arrives or fails.
#[must_use]
pub fn media_revision() -> u64 {
    REVISION.load(Ordering::Relaxed)
}

/// Sets what is called after each load. Nothing loads without it, so headless scenes show only
/// the pictures they put in the cache.
pub fn set_media_notifier(notify: impl Fn() + Send + Sync + 'static) {
    REGISTRY.lock().notifier = Some(Arc::new(notify));
}

/// Finds a picture in memory, or starts loading it. The caller checks the link policy first.
#[must_use]
pub fn lookup(url: &str, spec: ThumbnailSpec, policy: LinkSafetyPolicy) -> MediaState {
    let key = ThumbnailCacheKey {
        url: url.to_string(),
        spec,
    };
    if let Some(thumb) = get_cached_thumbnail(&key) {
        return MediaState::Ready(thumb);
    }
    let mut registry = REGISTRY.lock();
    let notifier = registry.notifier.clone();
    let shown = match registry.status.get_mut(&key) {
        Some(Status::Loading) => return MediaState::Loading,
        Some(Status::Failed { at, retrying }) => {
            if *retrying || at.elapsed() < RETRY_AFTER {
                return MediaState::Failed;
            }
            *retrying = notifier.is_some();
            MediaState::Failed
        }
        None => MediaState::Loading,
    };
    let Some(notify) = notifier else {
        return shown;
    };
    if matches!(shown, MediaState::Loading) {
        registry.status.insert(key.clone(), Status::Loading);
    }
    drop(registry);
    boxxy_sys_utils::runtime().spawn(async move {
        let loaded = load(key.clone(), policy).await;
        note_loaded(key, loaded.as_ref());
        notify();
    });
    shown
}

fn note_loaded(key: ThumbnailCacheKey, loaded: Option<&CachedThumbnail>) {
    let mut registry = REGISTRY.lock();
    if let Some(thumb) = loaded {
        registry.status.remove(&key);
        if registry.sizes.len() >= MAX_SIZES {
            registry.sizes.clear();
        }
        registry.sizes.insert(key, [thumb.width, thumb.height]);
    } else {
        let failed = Status::Failed {
            at: Instant::now(),
            retrying: false,
        };
        registry.status.insert(key, failed);
    }
    REVISION.fetch_add(1, Ordering::Relaxed);
}

/// Any size of a picture that is in memory, to show while another size loads.
#[must_use]
pub fn peek(url: &str) -> Option<CachedThumbnail> {
    [CARD_SPEC, GALLERY_SPEC, ATTACHMENT_SPEC]
        .into_iter()
        .find_map(|spec| {
            get_cached_thumbnail(&ThumbnailCacheKey {
                url: url.to_string(),
                spec,
            })
        })
}

/// The size a picture had when it was last loaded.
#[must_use]
pub fn known_size(url: &str, spec: ThumbnailSpec) -> Option<[u32; 2]> {
    let key = ThumbnailCacheKey {
        url: url.to_string(),
        spec,
    };
    REGISTRY.lock().sizes.get(&key).copied()
}

/// Drops the full-size copy of a picture.
pub fn release_full(url: &str) {
    remove_cached_thumbnail(&ThumbnailCacheKey {
        url: url.to_string(),
        spec: FULL_SPEC,
    });
}

/// Puts a decoded picture in memory, for scenes and tests.
pub fn insert_media(url: &str, spec: ThumbnailSpec, thumb: CachedThumbnail) {
    let key = ThumbnailCacheKey {
        url: url.to_string(),
        spec,
    };
    crate::cache::insert_cached_thumbnail(key.clone(), thumb.clone());
    note_loaded(key, Some(&thumb));
}

/// Loads a picture, sharing the work with anyone already loading it.
pub async fn load(key: ThumbnailCacheKey, policy: LinkSafetyPolicy) -> Option<CachedThumbnail> {
    let (url, spec) = (key.url.clone(), key.spec);
    get_or_load_thumbnail_dedup(key, move || async move {
        if !is_allowed_media_url(&url, policy) {
            return None;
        }
        let _permit = LOADS.acquire().await.ok()?;
        if is_remote_url(&url) {
            load_remote(url.trim(), spec, policy, MAX_THUMBNAIL_INPUT_BYTES).await
        } else {
            load_local(&url, spec, policy, MAX_THUMBNAIL_INPUT_BYTES).await
        }
    })
    .await
}

/// Decodes `bytes` and keeps small results on disk.
async fn decode(bytes: Vec<u8>, spec: ThumbnailSpec, disk_key: &str) -> Option<CachedThumbnail> {
    let decoded = tokio::task::spawn_blocking(move || generate_thumbnail(&bytes, spec)).await;
    let thumb = match decoded {
        Ok(Ok(thumb)) => thumb,
        Ok(Err(err)) => {
            log::warn!("Cannot show a picture: {err}");
            return None;
        }
        Err(err) => {
            log::error!("Decoding a picture failed: {err}");
            return None;
        }
    };
    if spec != FULL_SPEC {
        save_disk_cached_thumbnail(disk_key, &thumb).await;
    }
    Some(thumb.into())
}

pub(crate) async fn load_local(
    url: &str,
    spec: ThumbnailSpec,
    policy: LinkSafetyPolicy,
    max_bytes: usize,
) -> Option<CachedThumbnail> {
    let path = local_media_path(url);
    let meta = tokio::fs::metadata(&path).await.ok()?;
    let is_image = detect_media_kind(&path) == MediaKind::Image;
    if !meta.is_file() || (is_image && meta.len() > max_bytes as u64) {
        log::warn!("Cannot show {path}: not a file, or larger than {max_bytes} bytes");
        return None;
    }
    let (mtime, len) = metadata_signature(&meta);
    let disk_key = compute_disk_cache_key(&path, mtime, len, spec);
    if let Some(cached) = load_disk_cached_thumbnail(&disk_key).await {
        return Some(cached.into());
    }
    let bytes = if is_image {
        tokio::fs::read(Path::new(&path)).await.ok()?
    } else {
        extract_ffmpeg_cover(&path, policy).await?
    };
    decode(bytes, spec, &disk_key).await
}

fn http_client(policy: LinkSafetyPolicy) -> Option<&'static reqwest::Client> {
    fn build(redirects: reqwest::redirect::Policy) -> Option<reqwest::Client> {
        reqwest::Client::builder()
            .timeout(HTTP_TIMEOUT)
            .redirect(redirects)
            .user_agent(concat!(
                "Mozilla/5.0 (X11; Linux x86_64) BoxxyTerminal/",
                env!("CARGO_PKG_VERSION")
            ))
            .build()
            .ok()
    }
    static OPEN: LazyLock<Option<reqwest::Client>> =
        LazyLock::new(|| build(reqwest::redirect::Policy::default()));
    // A redirect must not lead from an allowed site to another one.
    static RESTRICTED: LazyLock<Option<reqwest::Client>> = LazyLock::new(|| {
        build(reqwest::redirect::Policy::custom(|attempt| {
            let allowed = attempt.previous().len() < 5
                && is_allowed_media_url(attempt.url().as_str(), LinkSafetyPolicy::RemoteHttpsOnly);
            if allowed {
                attempt.follow()
            } else {
                attempt.stop()
            }
        }))
    });
    match policy {
        LinkSafetyPolicy::LocalAndWeb => OPEN.as_ref(),
        LinkSafetyPolicy::RemoteHttpsOnly => RESTRICTED.as_ref(),
    }
}

pub(crate) async fn load_remote(
    url: &str,
    spec: ThumbnailSpec,
    policy: LinkSafetyPolicy,
    max_bytes: usize,
) -> Option<CachedThumbnail> {
    if detect_media_kind(url) != MediaKind::Image {
        return None;
    }
    let disk_key = compute_disk_cache_key(url, 0, 0, spec);
    if let Some(cached) = load_disk_cached_thumbnail(&disk_key).await {
        return Some(cached.into());
    }
    let mut response = http_client(policy)?.get(url).send().await.ok()?;
    if !response.status().is_success() {
        log::warn!("Cannot fetch a picture: HTTP {}", response.status());
        return None;
    }
    if response
        .content_length()
        .is_some_and(|len| len > max_bytes as u64)
    {
        log::warn!("Cannot fetch a picture larger than {max_bytes} bytes");
        return None;
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.ok()? {
        // Servers may leave the length out, or get it wrong.
        if bytes.len() + chunk.len() > max_bytes {
            log::warn!("Cannot fetch a picture larger than {max_bytes} bytes");
            return None;
        }
        bytes.extend_from_slice(&chunk);
    }
    decode(bytes, spec, &disk_key).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{Read, Write};

    const SPEC: ThumbnailSpec = ThumbnailSpec::new(64, 64);

    fn png(color: u8) -> Vec<u8> {
        let mut out = std::io::Cursor::new(Vec::new());
        image::RgbaImage::from_raw(8, 4, [color, 0, 0, 255].repeat(8 * 4))
            .expect("image")
            .write_to(&mut out, image::ImageFormat::Png)
            .expect("png");
        out.into_inner()
    }

    async fn local(url: &str, max: usize) -> Option<CachedThumbnail> {
        load_local(url, SPEC, LinkSafetyPolicy::LocalAndWeb, max).await
    }

    #[tokio::test]
    async fn local_pictures_load_within_the_limit() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("a b.png");
        std::fs::write(&path, png(1)).expect("write");
        let plain = path.to_str().expect("path");
        let url = format!("file://{}", plain.replace(' ', "%20"));

        assert!(local(&url, 10).await.is_none(), "oversized");
        let thumb = local(&url, 10_000).await.expect("picture");
        assert_eq!((thumb.original_width, thumb.original_height), (8, 4));
        assert!(local(plain, 10_000).await.is_some());
        assert!(local("/no/such/file.png", 10_000).await.is_none());
        assert!(
            local(dir.path().to_str().expect("dir"), 10_000)
                .await
                .is_none()
        );
    }

    #[tokio::test]
    async fn the_policy_blocks_before_anything_is_read() {
        let dir = tempfile::tempdir().expect("dir");
        let path = dir.path().join("secret.png");
        std::fs::write(&path, png(2)).expect("write");
        let key = |url: &str| ThumbnailCacheKey {
            url: url.to_string(),
            spec: SPEC,
        };
        let path = path.to_str().expect("path");
        let policy = LinkSafetyPolicy::RemoteHttpsOnly;
        assert!(load(key(path), policy).await.is_none());
        assert!(load(key(&format!("file://{path}")), policy).await.is_none());
        assert!(
            load(key("https://example.com/a.png"), policy)
                .await
                .is_none()
        );
        assert!(
            load(key(path), LinkSafetyPolicy::LocalAndWeb)
                .await
                .is_some()
        );
    }

    /// Serves one response and returns its address.
    fn serve(head: &str, body: Vec<u8>) -> String {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").expect("bind");
        let port = listener.local_addr().expect("address").port();
        let head = format!("HTTP/1.1 {head}\r\nConnection: close\r\n\r\n");
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().expect("accept");
            let _ = stream.read(&mut [0; 4096]);
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&body);
        });
        format!("http://127.0.0.1:{port}/{}.png", uuid())
    }

    /// Keeps the disk cache of an earlier run out of the way.
    fn uuid() -> String {
        format!("{:?}{}", Instant::now(), std::process::id()).replace([' ', ':', '{', '}'], "")
    }

    #[tokio::test]
    async fn remote_pictures_are_limited_with_and_without_a_length() {
        let policy = LinkSafetyPolicy::LocalAndWeb;
        let url = serve("200 OK", png(3));
        assert!(load_remote(&url, SPEC, policy, 10_000).await.is_some());
        let url = serve("200 OK\r\nContent-Length: 99999", Vec::new());
        assert!(load_remote(&url, SPEC, policy, 10_000).await.is_none());
        let url = serve("200 OK", vec![0; 20_000]);
        assert!(load_remote(&url, SPEC, policy, 10_000).await.is_none());
        let url = serve("404 Not Found", png(3));
        assert!(load_remote(&url, SPEC, policy, 10_000).await.is_none());
        assert!(
            load_remote("https://boxxy.dev/a.mp4", SPEC, policy, 10)
                .await
                .is_none()
        );
    }

    #[test]
    fn a_failure_is_remembered_and_a_picture_is_loaded_once() {
        let dir = tempfile::tempdir().expect("dir");
        let good = dir.path().join("good.png");
        std::fs::write(&good, png(4)).expect("write");
        let (good, bad) = (good.to_str().expect("path"), "/no/such/picture.png");
        let look = |url| lookup(url, SPEC, LinkSafetyPolicy::LocalAndWeb);

        // Without a listener nothing loads.
        assert!(matches!(look(good), MediaState::Loading));
        assert!(REGISTRY.lock().status.is_empty());

        let (tx, rx) = std::sync::mpsc::channel();
        set_media_notifier(move || {
            let _ = tx.send(());
        });
        assert!(matches!(look(good), MediaState::Loading));
        assert!(matches!(look(good), MediaState::Loading));
        rx.recv_timeout(Duration::from_secs(20)).expect("loaded");
        assert!(matches!(look(good), MediaState::Ready(_)));
        assert_eq!(known_size(good, SPEC), Some([8, 4]));

        assert!(matches!(look(bad), MediaState::Loading));
        rx.recv_timeout(Duration::from_secs(20)).expect("failed");
        for _ in 0..3 {
            assert!(matches!(look(bad), MediaState::Failed));
        }
        assert!(
            rx.recv_timeout(Duration::from_millis(200)).is_err(),
            "no retry"
        );
        REGISTRY.lock().notifier = None;
    }
}
