//! Tests of the updater, against a small HTTP server in place of GitHub.

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use super::*;

const OLD: &str = "aaaa111";
const NEW: &str = "bbbb2222cccc3333dddd4444eeee5555ffff6666";
const DATE: &str = "2026-12-24T10:00:00Z";
const RUNS: &str = "#!/bin/sh\nexit 0\n";

type Pages = Arc<Mutex<HashMap<String, Vec<(u16, Vec<u8>)>>>>;

/// Serves the answers of each path in turn, and the last one from then on.
fn serve(pages: Pages) -> String {
    let listener = TcpListener::bind("127.0.0.1:0").expect("listen");
    let url = format!("http://{}", listener.local_addr().expect("address"));
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut lines = BufReader::new(&stream).lines();
            let request = lines
                .next()
                .and_then(std::result::Result::ok)
                .unwrap_or_default();
            for line in lines {
                if line.is_ok_and(|l| l.is_empty()) {
                    break;
                }
            }
            let path = request.split(' ').nth(1).unwrap_or_default();
            let (status, body) = {
                let mut pages = pages.lock().unwrap();
                match pages.get_mut(path) {
                    Some(answers) if answers.len() > 1 => answers.remove(0),
                    Some(answers) => answers[0].clone(),
                    None => (404, Vec::new()),
                }
            };
            let head = format!(
                "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = (&stream).write_all(&[head.as_bytes(), &body].concat());
        }
    });
    url
}

/// An archive like that of the release workflow.
fn archive(app: &str, agent: Option<&str>) -> Vec<u8> {
    let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    let mut tar = tar::Builder::new(gz);
    let mut add = |path: &str, content: &str| {
        let mut header = tar::Header::new_gnu();
        header.set_size(content.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        let path = format!("boxxy-terminal-nightly-linux-x86_64/{path}");
        tar.append_data(&mut header, path, content.as_bytes())
            .unwrap();
    };
    add("bin/boxxy-terminal", app);
    if let Some(agent) = agent {
        add("bin/boxxy-agent", agent);
    }
    add(&format!("share/{}", SHARED_FILES[0]), "[Desktop Entry]");
    tar.into_inner().unwrap().finish().unwrap()
}

fn sha256(data: &[u8]) -> String {
    let mut hash = String::new();
    for byte in Sha256::digest(data) {
        let _ = write!(hash, "{byte:02x}");
    }
    hash
}

struct Fixture {
    home: tempfile::TempDir,
    updater: Updater,
    pages: Pages,
    url: String,
}

impl Fixture {
    /// An installed Boxxy, and a release with `archive`.
    fn new(archive: &[u8]) -> Self {
        let home = tempfile::tempdir().unwrap();
        let dir = home.path().join("boxxy-terminal");
        fs::create_dir_all(dir.join("bin")).unwrap();
        fs::write(dir.join("bin/boxxy-terminal"), "old app").unwrap();
        fs::write(dir.join("bin/boxxy-agent"), "old agent").unwrap();
        fs::write(dir.join("bin/boxxy-agent.old"), "older agent").unwrap();
        fs::write(dir.join(INSTALLED_DATE), "2026-12-01T00:00:00Z").unwrap();
        let pages = Pages::default();
        let url = serve(pages.clone());
        let fixture = Self {
            updater: Updater::new(&url, dir, OLD),
            home,
            pages,
            url,
        };
        fixture.page("/archive", vec![(200, archive.to_vec())]);
        fixture.release(Some(&sha256(archive)), false);
        fixture
    }

    fn page(&self, path: &str, answers: Vec<(u16, Vec<u8>)>) {
        self.pages.lock().unwrap().insert(path.to_string(), answers);
    }

    fn release(&self, digest: Option<&str>, checksum_file: bool) {
        let url = |path: &str| format!("{}{path}", self.url);
        let mut assets = vec![serde_json::json!({
            "name": archive_name(),
            "browser_download_url": url("/archive"),
            "digest": digest.map(|d| format!("sha256:{d}")),
        })];
        if checksum_file {
            assets.push(serde_json::json!({
                "name": format!("{}.sha256", archive_name()),
                "browser_download_url": url("/checksum"),
                "digest": null,
            }));
        }
        let release = serde_json::json!({
            "tag_name": "nightly",
            "target_commitish": NEW,
            "created_at": "2026-12-24T09:00:00Z",
            "published_at": DATE,
            "assets": assets,
        });
        let path = format!("/repos/{REPO}/releases/tags/nightly");
        self.page(&path, vec![(200, release.to_string().into_bytes())]);
    }

    fn read(&self, file: &str) -> String {
        fs::read_to_string(self.updater.dir.join(file)).unwrap_or_default()
    }

    async fn found(&self) -> UpdateInfo {
        self.updater.check().await.unwrap().expect("an update")
    }

    /// The old version is still there, and nothing of the new one.
    fn assert_untouched(&self) {
        assert_eq!(self.read("bin/boxxy-terminal"), "old app");
        assert_eq!(self.read("bin/boxxy-agent"), "old agent");
        assert!(!self.updater.pending().exists());
        assert!(self.updater.install().is_err());
    }
}

#[tokio::test]
async fn an_update_is_found_downloaded_and_installed_once() {
    let f = Fixture::new(&archive(RUNS, Some(RUNS)));
    let info = f.found().await;
    assert_eq!(
        (info.current_commit.as_str(), info.new_commit.as_str()),
        (OLD, "bbbb222")
    );
    assert!(!info.staged);
    assert!(info.compare_url().unwrap().ends_with("aaaa111...bbbb222"));

    f.updater.download(&info).await.unwrap();
    assert_eq!(
        f.read("bin/boxxy-terminal"),
        "old app",
        "not before the user says so"
    );
    assert!(f.found().await.staged, "it is not downloaded again");

    let app = f.updater.install().unwrap();
    assert_eq!(app, f.updater.dir.join("bin/boxxy-terminal"));
    assert_eq!(f.read("bin/boxxy-terminal"), RUNS);
    assert_eq!(f.read("bin/boxxy-agent"), RUNS);
    assert_eq!(f.read(INSTALLED_DATE), DATE);
    assert_eq!(
        f.read(&format!("share/{}", SHARED_FILES[0])),
        "[Desktop Entry]"
    );
    assert_eq!(fs::read_dir(f.updater.dir.join("bin")).unwrap().count(), 2);
    assert!(!f.updater.pending().exists());
    let config = f.home.path();
    assert_eq!(
        crate::whats_new::take_update_in(config, &f.updater.dir, NEW),
        Some(WhatsNewRange::new(OLD, NEW))
    );
    assert_eq!(f.updater.check().await.unwrap(), None);
}

#[tokio::test]
async fn a_build_of_the_release_itself_needs_no_update() {
    let mut f = Fixture::new(&archive(RUNS, Some(RUNS)));
    f.updater.running_commit = shorten_sha(NEW).to_string();
    assert_eq!(f.updater.check().await.unwrap(), None);
    assert_eq!(f.read(INSTALLED_DATE), DATE);
    // Asked again at once, it does not even look.
    f.pages.lock().unwrap().clear();
    f.updater.running_commit = OLD.to_string();
    assert_eq!(f.updater.check().await.unwrap(), None);
}

#[tokio::test]
async fn the_checksum_must_be_known_and_right() {
    let data = archive(RUNS, Some(RUNS));
    let f = Fixture::new(&data);
    f.release(None, false);
    let none = f.updater.check().await;
    assert!(matches!(none, Err(SelfUpdateError::NoChecksum)));

    f.release(None, true);
    let info = f.found().await;
    let failed = f.updater.download(&info).await;
    assert!(
        matches!(failed, Err(SelfUpdateError::Status(_))),
        "no checksum file"
    );
    f.assert_untouched();

    f.page(
        "/checksum",
        vec![(200, format!("{}  other\n", "0".repeat(64)).into())],
    );
    let failed = f.updater.download(&info).await;
    assert!(matches!(
        failed,
        Err(SelfUpdateError::ChecksumMismatch { .. })
    ));
    f.assert_untouched();

    // The workflow writes the bare checksum.
    f.page(
        "/checksum",
        vec![(200, format!("{}\n", sha256(&data)).into())],
    );
    f.updater.download(&info).await.unwrap();
}

#[tokio::test]
async fn a_version_that_does_not_run_here_is_never_installed() {
    let broken = "#!/bin/sh\necho 'libmissing.so.1: cannot open shared object' >&2\nexit 127\n";
    for (app, agent) in [(broken, Some(RUNS)), (RUNS, Some(broken))] {
        let f = Fixture::new(&archive(app, agent));
        let failed = f.updater.download(&f.found().await).await.unwrap_err();
        assert!(failed.to_string().contains("libmissing.so.1"), "{failed}");
        f.assert_untouched();
    }
    let f = Fixture::new(&archive(RUNS, None));
    let failed = f.updater.download(&f.found().await).await;
    assert!(matches!(failed, Err(SelfUpdateError::MissingBinary(_))));
    f.assert_untouched();
}

#[tokio::test]
async fn a_failed_download_is_tried_again() {
    let data = archive(RUNS, Some(RUNS));
    let f = Fixture::new(&data);
    f.page(
        "/archive",
        vec![(502, b"bad gateway".to_vec()), (200, data)],
    );
    f.updater.download(&f.found().await).await.unwrap();
}

#[test]
fn a_failed_swap_leaves_both_old_programs() {
    let dir = tempfile::tempdir().unwrap();
    let path = |name: &str| dir.path().join(name);
    let entry = |name: &str| BinarySwapEntry {
        staged: path(&format!("{name}.new")),
        target: path(name),
    };
    let entries = [entry("agent"), entry("app")];
    fs::write(path("agent"), "old agent").unwrap();
    fs::write(path("agent.new"), "new agent").unwrap();
    // A folder cannot be replaced by a file, so the second move fails after the first one.
    fs::create_dir(path("app")).unwrap();
    fs::write(path("app.new"), "new app").unwrap();
    assert!(transactional_move_all(&entries).is_err());
    assert_eq!(fs::read_to_string(path("agent")).unwrap(), "old agent");

    fs::remove_dir(path("app")).unwrap();
    fs::write(path("app"), "old app").unwrap();
    fs::write(path("agent.new"), "new agent").unwrap();
    transactional_move_all(&entries).unwrap();
    assert_eq!(fs::read_to_string(path("agent")).unwrap(), "new agent");
    assert_eq!(fs::read_to_string(path("app")).unwrap(), "new app");
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 2);
}
