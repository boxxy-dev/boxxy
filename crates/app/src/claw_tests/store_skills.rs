//! The Store's Skills and Asset Updates tabs in the live window, against a store in a local folder.

use boxxy_asset_updater::{
    AssetUpdateRegistry, AssetUpdateService, AssetUpdateStateStore, GitHubReleaseClient,
};
use boxxy_claw_protocol::skill_loader::get_skills_dir;
use boxxy_settings::Settings;
use boxxy_store::schema::LocalInstallState;
use boxxy_store::{StoreOpenRequest, StoreSkillsProvider, UpdateStage};
use boxxy_window::WindowAction;

use super::store::{pack, write_package};
use super::*;

const SKILL: &str = "synthetic-search";
const NAME: &str = "Synthetic Search";

fn publish_skill(root: &std::path::Path, version: &str) {
    let id = "7b1e4c52-0d3f-4a86-9c1e-0000000000aa";
    let files = std::collections::BTreeMap::from([
        (
            "SKILL.md",
            format!(
                "---\nname: {SKILL}\ndescription: Searches things.\ntriggers: [\"find\"]\n---\n\n# Search {version}\n\nLook through every file of the project.\n"
            )
            .into_bytes(),
        ),
        (
            "manifest.toml",
            format!(
                "schema_version = 2\n\n[package]\nid = \"{id}\"\ndisplay_name = \"{NAME}\"\ncategory = \"development\"\nversion = \"{version}\"\nauthors = [\"tester\"]\ndescription = \"Test\"\nlicense = \"MIT\"\ntags = [\"search\"]\n"
            )
            .into_bytes(),
        ),
    ]);
    let (bundle, hashes, package) = pack(SKILL, &files);
    let archive = write_package(root, &format!("{SKILL}-{version}.tar.gz"), &bundle);
    let item = serde_json::json!({
        "slug": SKILL, "id": id, "display_name": NAME, "name": SKILL,
        "category": "development", "category_name": "Development", "description": "Test",
        "skill_description": "Searches things.", "triggers": ["find"],
        "instructions_preview": format!("# Search {version}"), "instructions_lines": 1,
        "version": version, "package_sha256": package, "authors": ["tester"], "license": "MIT",
        "tags": ["search"],
        "download": {
            "tar_gz_url": archive, "tar_gz_sha256": boxxy_store::sha256_hex(&bundle),
            "tar_gz_size": bundle.len(), "files": files.keys().collect::<Vec<_>>(),
            "file_sha256": hashes,
        },
    });
    let catalog = serde_json::json!({
        "schema_version": 1, "catalog_sha256": version, "items": [item],
        "categories": [{"slug": "development", "name": "Development", "count": 1}],
    });
    let index = serde_json::json!({
        "schema_version": 1, "generated_at": "2026-12-10T00:00:00Z",
        "categories": {"skills": {
            "status": "active", "count": 1, "index_url": "v1/skills.json", "sha256": version,
        }},
    });
    std::fs::create_dir_all(root.join("v1")).expect("dir");
    for (name, json) in [("skills", catalog), ("store", index)] {
        std::fs::write(root.join(format!("v1/{name}.json")), json.to_string()).expect("write");
    }
}

impl Harness {
    fn open_store_at(&mut self, request: StoreOpenRequest) {
        self.rt.update(|s, _| {
            s.live
                .handle_window_action(WindowAction::OpenStore(request));
        });
        self.frame();
    }
}

#[test]
fn skills_install_turn_off_and_go_away() {
    let _serial = serial();
    let tmp = tempfile::tempdir().expect("tempdir");
    publish_skill(&tmp.path().join("store"), "1.0.0");
    let mut h = Harness::with_size("store-skills", (1300.0, 900.0));
    let before = (*Settings::load()).clone();
    let folder = get_skills_dir().join(SKILL);
    let _ = std::fs::remove_dir_all(&folder);
    // Left over from an earlier install, under the skill's name.
    let _ = Settings::update(|s| s.disabled_skills.push(NAME.to_string()));
    h.use_store(tmp.path());
    h.open_store_at(StoreOpenRequest::Skills { slug: None });
    h.wait_for_store("skills", |s| s.skills.items.len() == 1);
    h.wait(0.6);

    h.click("store-skill-search");
    h.type_str("find");
    assert!(h.store(|s| s.skills.filtered().len() == 1 && s.themes.search.is_empty()));
    h.type_str("zz");
    assert!(h.shows("No skills match your current filter."));
    h.key(Key::Escape, PLAIN);
    assert!(h.is_store_open());

    let installed = |s: &boxxy_store::StoreDialogState| {
        s.skills.busy.is_empty() && s.skills.install_state(SKILL).is_installed()
    };
    h.click("store-skill-primary-btn");
    h.wait_for_store("install", installed);
    assert!(folder.join(".store-receipt.json").is_file());
    assert!(h.shows(&format!("Installed {NAME}")));
    assert!(h.shows("Enabled · Ready for Claw agents when relevant."));

    h.click("store-skill-primary-btn");
    assert!(h.shows("Enable Skill"));
    assert!(Settings::load().disabled_skills.iter().any(|d| d == SKILL));

    h.click("store-skill-remove-btn");
    h.wait(0.5);
    h.click("store-question-confirm");
    h.wait_for_store("removal", |s| {
        s.skills.busy.is_empty()
            && *s.skills.install_state(SKILL) == LocalInstallState::NotInstalled
    });
    assert!(!folder.exists());
    assert!(!Settings::load().disabled_skills.iter().any(|d| d == SKILL));
    h.assert_pty_silent();
    let _ = Settings::update(|s| *s = before);
}

#[test]
fn asset_updates_install_and_reach_the_other_tabs() {
    let _serial = serial();
    let tmp = tempfile::tempdir().expect("tempdir");
    let root = tmp.path().join("store");
    publish_skill(&root, "1.0.0");
    let mut h = Harness::with_size("store-updates", (1300.0, 900.0));
    let folder = get_skills_dir().join(SKILL);
    let _ = std::fs::remove_dir_all(&folder);
    h.use_store(tmp.path());

    let client =
        h.rt.state
            .live
            .store
            .client
            .borrow()
            .clone()
            .expect("client");
    let state = AssetUpdateStateStore::with_path(tmp.path().join("updates.json"));
    let github = GitHubReleaseClient::with_api_base("http://127.0.0.1:9", state.clone());
    let provider = StoreSkillsProvider::with_client_and_dir(client, get_skills_dir());
    let registry = AssetUpdateRegistry::builder().register(provider).build();
    let service = AssetUpdateService::with_dependencies(registry, state, github);
    *h.rt.state.live.store.service.borrow_mut() = Some(service.clone());
    h.frame();

    h.open_store_at(StoreOpenRequest::Skills { slug: None });
    h.wait_for_store("skills", |s| s.skills.items.len() == 1);
    h.wait(0.6);
    h.click("store-skill-primary-btn");
    h.wait_for_store("install", |s| s.skills.install_state(SKILL).is_installed());

    // Opening the tab looks for updates on its own the first time.
    publish_skill(&root, "1.1.0");
    h.click("store-tab-btn-updates");
    h.wait_for_store("check", |s| {
        !s.updates.checking && s.updates.rows.len() == 1
    });
    assert!(h.shows("1 asset update available."));
    h.wait(0.5);
    h.click("store-updates-apply-btn");
    h.wait_for_store("update", |s| {
        s.updates.rows[0].stage == UpdateStage::Applied("1.1.0".to_string())
    });
    let skill = std::fs::read_to_string(folder.join("SKILL.md")).expect("skill");
    assert!(skill.contains("# Search 1.1.0"));
    h.wait_for_store("snapshot", |s| s.updates.pending() == 0);
    assert!(h.shows("All updates installed successfully."));

    // An update that is seen is not announced again.
    publish_skill(&root, "1.2.0");
    h.click("store-refresh-btn");
    h.wait_for_store("second check", |s| {
        !s.updates.checking && s.updates.pending() == 1
    });
    assert_eq!(service.snapshot().unacknowledged_count(), 1);
    h.wait(0.5);
    h.click(&format!("store-update-manage-store.skills::{SKILL}"));
    assert!(h.store(|s| s.skills.selected_slug.as_deref() == Some(SKILL)));
    h.wait(0.5);
    h.click("store-done-btn");
    for _ in 0..200 {
        h.frame();
        if service.snapshot().unacknowledged_count() == 0 {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(service.snapshot().unacknowledged_count(), 0);
    h.assert_pty_silent();
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn managing_a_desktop_integration_opens_its_preferences() {
    let _serial = serial();
    let mut h = Harness::with_size("store-manage", (1300.0, 900.0));
    h.open_store_at(StoreOpenRequest::Updates);
    // The result of the check that opening starts would replace the rows below.
    h.wait_for_store("check", |s| !s.updates.checking);
    h.rt.update(|s, _| {
        let mut win = s.live.window.borrow_mut();
        *win.store_dialog.state_mut().expect("store") =
            boxxy_store::demo_store_state(boxxy_store::StoreTab::Updates);
    });
    h.wait(0.6);
    let key = "integration.gnome-shell-companion::gnome-shell-companion";
    h.click(&format!("store-update-manage-{key}"));
    assert!(!h.is_store_open());
    let prefs = h.rt.state.live.prefs.borrow();
    let state = prefs.inner.as_deref().expect("preferences");
    assert_eq!(state.active_category.page_name(), "integrations");
}
