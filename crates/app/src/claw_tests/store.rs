//! The Store's Characters and Themes tabs in the live window, against a store in a local folder.

use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use boxxy_claw_protocol::character_loader::get_characters_dir;
use boxxy_settings::Settings;
use boxxy_store::schema::LocalInstallState;
use boxxy_store::{CatalogLoad, StoreDialogState, StoreOpenRequest, sha256_hex};
use boxxy_themes::app_theme::get_app_themes_dir;
use boxxy_window::WindowAction;
use flate2::{Compression, write::GzEncoder};

use super::*;

const SLUG: &str = "synthetic-mentor";
const OTHER: &str = "synthetic-old-friend";

fn png(color: [u8; 4]) -> Vec<u8> {
    let mut out = std::io::Cursor::new(Vec::new());
    image::RgbaImage::from_pixel(64, 64, image::Rgba(color))
        .write_to(&mut out, image::ImageFormat::Png)
        .expect("png");
    out.into_inner()
}

/// Packs files the way the store does. Returns the archive, the checksum of each file and that of
/// the package.
pub(super) fn pack(
    slug: &str,
    files: &BTreeMap<&'static str, Vec<u8>>,
) -> (Vec<u8>, BTreeMap<&'static str, String>, String) {
    let mut tar = tar::Builder::new(GzEncoder::new(Vec::new(), Compression::default()));
    let mut hashes = BTreeMap::new();
    let mut package = String::new();
    for (file, data) in files {
        let sha = sha256_hex(data);
        package.push_str(&format!("{file}\0{sha}\n"));
        hashes.insert(*file, sha);
        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        tar.append_data(&mut header, format!("{slug}/{file}"), data.as_slice())
            .expect("append");
    }
    let bundle = tar.into_inner().expect("tar").finish().expect("gz");
    (bundle, hashes, sha256_hex(package.as_bytes()))
}

/// Writes an archive into the store. Returns its address.
pub(super) fn write_package(root: &Path, name: &str, bundle: &[u8]) -> String {
    std::fs::create_dir_all(root.join("files")).expect("dir");
    std::fs::write(root.join("files").join(name), bundle).expect("write");
    format!("files/{name}")
}

/// Puts a character's package and pictures into the store. Returns its catalog entry.
fn publish(root: &Path, slug: &str, name: &str, version: &str) -> serde_json::Value {
    let id = format!("7b1e4c52-0d3f-4a86-9c1e-{:012x}", slug.len());
    let files = BTreeMap::from([
        ("AVATAR.png", png([40, 120, 200, 255])),
        (
            "CHARACTER.toml",
            format!(
                "id = \"{id}\"\ndisplay_name = \"{name}\"\nduties = \"Mentor\"\npersonality = \"Calm, {version}.\"\ngreetings = [\"Ready.\"]\n"
            )
            .into_bytes(),
        ),
        (
            "manifest.toml",
            format!(
                "schema_version = 2\n\n[package]\nversion = \"{version}\"\nauthors = [\"tester\"]\ndescription = \"Test\"\nlicense = \"MIT\"\ntags = []\n\n[assets]\navatar = \"AVATAR.png\"\nportrait = \"portrait.png\"\n\n[theme]\naccent_color = \"#4E9A06\"\n"
            )
            .into_bytes(),
        ),
        ("portrait.png", png([200, 60, 40, 255])),
    ]);
    let (bundle, hashes, package) = pack(slug, &files);
    for dir in ["v1", "files"] {
        std::fs::create_dir_all(root.join(dir)).expect("dir");
    }
    let write = |name: &str, data: &[u8]| {
        std::fs::write(root.join("files").join(format!("{slug}-{name}")), data).expect("write");
        format!("files/{slug}-{name}")
    };
    let archive = write(&format!("{version}.tar.gz"), &bundle);
    let avatar = write("AVATAR.png", &files["AVATAR.png"]);
    let portrait = write("portrait.png", &files["portrait.png"]);
    serde_json::json!({
        "slug": slug, "id": id, "display_name": name, "duties": "Mentor",
        "description": "Test", "personality": format!("Calm, {version}."), "greetings": ["Ready."],
        "version": version, "package_sha256": package,
        "authors": ["tester"], "license": "MIT", "tags": [], "accent_color": "#4E9A06",
        "universe": "Tests", "universe_slug": "tests",
        "assets": {
            "avatar_url": avatar, "avatar_sha256": hashes["AVATAR.png"],
            "portrait_url": portrait, "portrait_sha256": hashes["portrait.png"],
        },
        "download": {
            "tar_gz_url": archive, "tar_gz_sha256": sha256_hex(&bundle),
            "tar_gz_size": bundle.len(), "files": files.keys().collect::<Vec<_>>(),
            "file_sha256": hashes,
        },
        "source_url": "https://example.com", "updated_at": "2026-12-10T00:00:00Z",
    })
}

fn publish_catalog(root: &Path, version: &str) {
    let items = [
        publish(root, SLUG, "Synthetic Mentor", version),
        publish(root, OTHER, "Synthetic Friend", "1.0.0"),
    ];
    let universes = serde_json::json!([
        {"slug": "tests", "name": "Tests", "description": "", "count": 2}
    ]);
    let catalog = serde_json::json!({
        "schema_version": 1, "generated_at": "2026-12-10T00:00:00Z", "catalog_sha256": version,
        "count": 2, "items": items, "universes": universes,
    });
    let index = serde_json::json!({
        "schema_version": 1, "generated_at": "2026-12-10T00:00:00Z",
        "categories": {"characters": {
            "status": "active", "count": 2, "index_url": "v1/characters.json", "sha256": version,
        }},
    });
    for (name, json) in [("characters", catalog), ("store", index)] {
        std::fs::write(root.join(format!("v1/{name}.json")), json.to_string()).expect("write");
    }
}

impl Harness {
    pub(super) fn store<T>(&self, read: impl FnOnce(&StoreDialogState) -> T) -> T {
        let win = self.rt.state.live.window.borrow();
        read(win.store_dialog.state().expect("open store"))
    }

    pub(super) fn wait_for_store(&mut self, what: &str, done: impl Fn(&StoreDialogState) -> bool) {
        let mut said = None;
        for _ in 0..500 {
            self.frame();
            said = self
                .store(|s| s.toast.as_ref().map(|t| t.text.clone()))
                .or(said);
            if self.store(&done) {
                self.frame();
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("timed out: {what} (last message: {said:?})");
    }

    fn open_store(&mut self) {
        self.rt.update(|s, _| {
            s.live
                .handle_window_action(WindowAction::OpenStore(StoreOpenRequest::Default));
        });
        self.frame();
    }

    pub(super) fn is_store_open(&self) -> bool {
        self.rt.state.live.window.borrow().store_dialog.is_open()
    }

    pub(super) fn use_store(&self, root: &Path) {
        *self.rt.state.live.store.client.borrow_mut() = Some(StoreClient::with_paths(
            format!("file://{}", root.join("store").display()),
            root.join("cache"),
        ));
    }
}

fn installed(store: &StoreDialogState) -> bool {
    matches!(
        store.characters.install_state(SLUG),
        LocalInstallState::Installed { .. }
    )
}

#[test]
fn characters_install_update_and_go_away() {
    let _serial = serial();
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().join("store");
    publish_catalog(&root, "1.0.0");
    let mut h = Harness::with_size("store-install", (1300.0, 900.0));
    let folder = get_characters_dir().expect("folder").join(SLUG);
    let _ = std::fs::remove_dir_all(&folder);
    h.use_store(tmp.path());

    h.open_store();
    h.wait_for_store("pictures", |s| {
        let c = &s.characters;
        c.items.len() == 2 && c.images.len() == 2
    });
    h.wait(0.6);
    let frame = h.rt.elements();
    let frame = frame
        .iter()
        .find(|e| e.key.as_deref() == Some("window-store-modal-frame"))
        .expect("frame");
    assert_eq!(
        (frame.rect[2], frame.rect[3]),
        (1100.0, 900.0 - 68.0 - 44.0)
    );

    h.click("store-char-install-btn");
    h.wait_for_store("install", |s| installed(s) && s.characters.busy.is_empty());
    assert!(folder.join(".store-receipt.json").is_file());
    assert!(h.shows("Installed Synthetic Mentor"));
    h.wait(3.5);
    assert!(
        !h.shows("Installed Synthetic Mentor"),
        "the message goes away"
    );

    // A new version, over local edits.
    publish_catalog(&root, "1.1.0");
    let toml = folder.join("CHARACTER.toml");
    let edited = std::fs::read_to_string(&toml)
        .expect("toml")
        .replace("Calm", "Loud");
    std::fs::write(&toml, edited).expect("edit");
    h.click("store-refresh-btn");
    h.wait_for_store("update", |s| {
        matches!(
            s.characters.install_state(SLUG),
            LocalInstallState::UpdateAvailable {
                modified_locally: true,
                ..
            }
        )
    });
    h.click("store-char-install-btn");
    h.wait(0.5);
    assert!(h.shows("Overwrite Local Edits to Synthetic Mentor?"));
    h.key(Key::Escape, PLAIN);
    assert!(h.is_store_open());
    assert!(h.store(|s| s.characters.question.is_none() && s.characters.busy.is_empty()));
    h.wait(0.5);
    h.click("store-char-install-btn");
    h.wait(0.5);
    h.click("store-question-confirm");
    h.wait_for_store("updated", installed);
    assert!(
        std::fs::read_to_string(&toml)
            .expect("toml")
            .contains("Calm, 1.1.0.")
    );

    h.wait(0.5);
    h.click("store-char-remove-btn");
    h.wait(0.5);
    h.click("store-question-confirm");
    h.wait_for_store("removal", |s| s.characters.busy.is_empty() && !installed(s));
    assert!(!folder.exists());
    h.wait(0.5);
    h.click("store-done-btn");
    assert!(!h.is_store_open());
    h.assert_pty_silent();
}

#[test]
fn the_search_filters_and_escape_clears_it_before_the_dialog() {
    let _serial = serial();
    let tmp = tempfile::tempdir().expect("tempdir");
    publish_catalog(&tmp.path().join("store"), "1.0.0");
    let mut h = Harness::with_size("store-search", (1300.0, 900.0));
    h.use_store(tmp.path());
    // The composer keeps no keys while the Store is open.
    h.open_drawer();
    h.open_store();
    h.wait_for_store("catalog", |s| s.characters.items.len() == 2);
    h.wait(0.6);
    h.type_str("x");
    assert_eq!(h.text(), "");

    h.click("store-char-search");
    h.type_str("friend");
    let shown = |h: &Harness| {
        h.store(|s| {
            let c = &s.characters;
            (c.filtered().len(), c.selected_slug.clone())
        })
    };
    assert_eq!(shown(&h), (1, Some(OTHER.to_string())));
    h.type_str("zz");
    assert!(h.shows("No characters match your current filter."));
    h.key(Key::Escape, PLAIN);
    assert!(h.is_store_open());
    assert_eq!(shown(&h).0, 2);

    h.type_str("mentor");
    h.click("store-char-universe-trigger");
    h.wait(0.3);
    assert!(h.store(|s| s.characters.universe_open));
    h.key(Key::Escape, PLAIN);
    assert!(h.is_store_open());
    assert!(h.store(|s| !s.characters.universe_open));

    h.click("store-done-btn");
    h.wait(0.5);
    h.open_store();
    h.wait_for_store("catalog", |s| s.characters.items.len() == 2);
    assert_eq!(h.rt.state.live_claw.store_search.text, "");
    h.key(Key::Escape, PLAIN);
    assert!(!h.is_store_open());
    h.assert_pty_silent();
}

#[test]
fn a_store_that_cannot_be_reached_says_so_and_can_be_tried_again() {
    let _serial = serial();
    let tmp = tempfile::tempdir().expect("tempdir");
    let mut h = Harness::with_size("store-offline", (1300.0, 900.0));
    h.use_store(tmp.path());
    h.open_store();
    h.wait_for_store("failure", |s| {
        matches!(s.characters.load, CatalogLoad::Failed(_))
    });
    h.wait(0.6);
    assert!(h.shows("Could Not Load Boxxy Store"));
    publish_catalog(&tmp.path().join("store"), "1.0.0");
    h.click("store-characters-try-again");
    h.wait_for_store("catalog", |s| s.characters.items.len() == 2);
}

const THEME: &str = "synthetic-slate";
const LIGHT_THEME: &str = "synthetic-paper";

fn publish_theme(root: &Path, slug: &str, mode: &str, version: &str) -> serde_json::Value {
    let id = format!(
        "7b1e4c52-0d3f-4a86-9c1e-{:012x}",
        slug.len() + mode.len() * 256
    );
    let (bg, fg) = match mode {
        "dark" => ("#1b2028", "#eef4f8"),
        _ => ("#fff5f8", "#1e1b24"),
    };
    let partner = if slug == THEME { LIGHT_THEME } else { THEME };
    let files = BTreeMap::from([
        (
            "THEME.toml",
            format!(
                "id = \"{id}\"\nname = \"{slug}\"\nmode = \"{mode}\"\n\n[colors]\nwindow_bg = \"{bg}\"\nwindow_fg = \"{fg}\"\naccent = \"#38bdf8\"\nsecondary = \"#a78bfa\"\nhighlight = \"#fbbf24\"\n"
            )
            .into_bytes(),
        ),
        (
            "manifest.toml",
            format!(
                "schema_version = 2\n\n[package]\nversion = \"{version}\"\nauthors = [\"tester\"]\ndescription = \"Test\"\nlicense = \"MIT\"\ntags = [\"{mode}\"]\n\n[pairing]\npartner_theme = \"{partner}\"\n"
            )
            .into_bytes(),
        ),
    ]);
    let (bundle, hashes, package) = pack(slug, &files);
    let archive = write_package(root, &format!("{slug}-{version}.tar.gz"), &bundle);
    serde_json::json!({
        "slug": slug, "id": id, "display_name": slug, "mode": mode, "description": "Test",
        "version": version, "package_sha256": package, "authors": ["tester"], "license": "MIT",
        "tags": [mode], "recommended_palette": "Catppuccin Mocha", "partner_theme": partner,
        "colors": {
            "window_bg": bg, "window_fg": fg, "sidebar_bg": bg, "sidebar_fg": fg,
            "card_bg": bg, "card_fg": fg, "headerbar_bg": bg, "headerbar_fg": fg,
            "popover_bg": bg, "popover_fg": fg, "accent": "#38bdf8", "accent_fg": "#111418",
            "secondary": "#a78bfa", "secondary_fg": "#111418", "highlight": "#fbbf24",
            "highlight_fg": "#111418", "ink_border": "#07080c", "shadow": "#07080c",
        },
        "download": {
            "tar_gz_url": archive, "tar_gz_sha256": sha256_hex(&bundle),
            "tar_gz_size": bundle.len(), "files": files.keys().collect::<Vec<_>>(),
            "file_sha256": hashes,
        },
    })
}

fn publish_themes(root: &Path, version: &str) {
    let items = [
        publish_theme(root, LIGHT_THEME, "light", "1.0.0"),
        publish_theme(root, THEME, "dark", version),
    ];
    let catalog = serde_json::json!({
        "schema_version": 1, "catalog_sha256": version, "items": items,
    });
    let index = serde_json::json!({
        "schema_version": 1, "generated_at": "2026-12-10T00:00:00Z",
        "categories": {"themes": {
            "status": "active", "count": 2, "index_url": "v1/themes.json", "sha256": version,
        }},
    });
    std::fs::create_dir_all(root.join("v1")).expect("dir");
    for (name, json) in [("themes", catalog), ("store", index)] {
        std::fs::write(root.join(format!("v1/{name}.json")), json.to_string()).expect("write");
    }
}

impl Harness {
    fn open_store_themes(&mut self) {
        self.rt.update(|s, _| {
            s.live
                .handle_window_action(WindowAction::OpenStore(StoreOpenRequest::Themes {
                    slug: None,
                }));
        });
        self.wait_for_store("themes", |s| s.themes.items.len() == 2);
        self.wait(0.6);
    }
}

#[test]
fn themes_install_apply_update_and_go_away() {
    let _serial = serial();
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().join("store");
    publish_themes(&root, "1.0.0");
    let mut h = Harness::with_size("store-themes", (1300.0, 900.0));
    let before = (*Settings::load()).clone();
    let folder = get_app_themes_dir().join(THEME);
    let _ = std::fs::remove_dir_all(&folder);
    h.use_store(tmp.path());
    h.open_store_themes();

    // The search field belongs to the tab on show.
    h.click("store-theme-search");
    h.type_str("slate");
    assert!(h.store(|s| {
        s.themes.selected_slug.as_deref() == Some(THEME) && s.characters.search.is_empty()
    }));
    h.key(Key::Escape, PLAIN);
    assert!(h.is_store_open());
    assert!(h.store(|s| s.themes.search.is_empty()));

    h.click("store-theme-primary-btn");
    h.wait_for_store("install", |s| {
        s.themes.is_active(THEME) && s.themes.busy.is_empty()
    });
    assert!(folder.join(".store-receipt.json").is_file());
    assert!(h.shows(&format!("Installed and applied {THEME}")));
    assert_eq!(Settings::load().app_theme_id, THEME);
    assert!(h.shows("Active Theme"));

    h.click("store-theme-apply-palette-btn");
    assert_eq!(Settings::load().theme, "Catppuccin Mocha");
    assert!(h.shows("Palette Active"));

    // A new version, over local edits.
    publish_themes(&root, "1.1.0");
    let toml = folder.join("THEME.toml");
    let edited = std::fs::read_to_string(&toml)
        .expect("toml")
        .replace("#38bdf8", "#ff0000");
    std::fs::write(&toml, edited).expect("edit");
    h.click("store-refresh-btn");
    h.wait_for_store("update", |s| s.themes.install_state(THEME).has_update());
    h.click("store-theme-primary-btn");
    h.wait(0.5);
    assert!(h.shows(&format!("Overwrite Local Edits to {THEME}?")));
    h.key(Key::Escape, PLAIN);
    assert!(h.is_store_open());
    h.wait(0.5);
    h.click("store-theme-primary-btn");
    h.wait(0.5);
    h.click("store-question-confirm");
    h.wait_for_store("updated", |s| {
        s.themes.busy.is_empty() && !s.themes.install_state(THEME).has_update()
    });
    assert!(
        std::fs::read_to_string(&toml)
            .expect("toml")
            .contains("#38bdf8")
    );

    // Removing the theme in use goes back to a built-in one.
    h.wait(0.5);
    h.click("store-theme-remove-btn");
    h.wait(0.5);
    assert!(h.shows("switch back to Boxxy Dark"));
    h.click("store-question-confirm");
    h.wait_for_store("removal", |s| {
        s.themes.busy.is_empty() && !s.themes.install_state(THEME).is_installed()
    });
    assert!(!folder.exists());
    assert_eq!(Settings::load().app_theme_id, "boxxy-dark");
    h.assert_pty_silent();
    let _ = Settings::update(|s| *s = before);
}

#[test]
fn a_clicked_row_takes_the_arrow_keys() {
    let _serial = serial();
    let tmp = tempfile::tempdir().expect("tempdir");
    publish_themes(&tmp.path().join("store"), "1.0.0");
    let mut h = Harness::with_size("store-theme-arrows", (1300.0, 900.0));
    h.use_store(tmp.path());
    h.open_store_themes();
    let slugs: Vec<String> = h.store(|s| {
        let shown = s.themes.filtered();
        shown.iter().map(|item| item.slug.clone()).collect()
    });
    let selected = |h: &Harness| h.store(|s| s.themes.selected_slug.clone());
    h.click(&format!("store-theme-row-{}", slugs[0]));
    assert_eq!(selected(&h).as_ref(), Some(&slugs[0]));
    h.key(Key::Down, PLAIN);
    assert_eq!(selected(&h).as_ref(), Some(&slugs[1]));
    h.key(Key::Up, PLAIN);
    assert_eq!(selected(&h).as_ref(), Some(&slugs[0]));
}

#[test]
fn a_theme_and_its_partner_follow_the_system() {
    let _serial = serial();
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().join("store");
    publish_themes(&root, "1.0.0");
    let mut h = Harness::with_size("store-theme-pair", (1300.0, 900.0));
    let before = (*Settings::load()).clone();
    let folders = [THEME, LIGHT_THEME].map(|slug| get_app_themes_dir().join(slug));
    for folder in &folders {
        let _ = std::fs::remove_dir_all(folder);
    }
    h.use_store(tmp.path());
    h.open_store_themes();

    let first = h.store(|s| s.themes.selected_slug.clone());
    h.click("store-theme-install-btn");
    h.wait_for_store("first install", |s| s.themes.busy.is_empty());
    h.click("store-theme-partner-btn");
    assert_ne!(h.store(|s| s.themes.selected_slug.clone()), first);
    h.click("store-theme-install-btn");
    h.wait_for_store("second install", |s| s.themes.busy.is_empty());
    h.wait(0.5);
    h.click("store-theme-partner-btn");
    assert!(h.shows("Following System"));
    assert!(h.store(|s| s.themes.is_active(THEME) && s.themes.is_active(LIGHT_THEME)));
    let settings = Settings::load();
    let effective = |system_dark| {
        boxxy_themes::effective_app_theme_id(
            &settings.app_theme_id,
            settings.follow_system_scheme,
            system_dark,
        )
    };
    assert_eq!(effective(true), THEME);
    assert_eq!(effective(false), LIGHT_THEME);

    let _ = Settings::update(|s| *s = before);
    for folder in &folders {
        let _ = std::fs::remove_dir_all(folder);
    }
}
