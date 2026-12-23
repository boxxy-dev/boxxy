//! Headless Rune `Runtime` & local `file://` synthetic Store fixture tests for
//! [`BoxxyStoreDialog`], `ThemeMiniPreview`, `Install & Apply`, Skills and Asset Updates.

use super::*;
use crate::client::StoreClient;
use crate::installer::{classify_theme_catalog_items_in, install_theme_tarball_in};
use crate::receipt::sha256_hex;
use crate::updater::StoreThemesProvider;
use boxxy_asset_updater::{
    ApplyOutcome, AssetUpdateRegistry, AssetUpdateService, AssetUpdateStateStore, CheckTrigger,
    GitHubReleaseClient, PostUpdateAction, UpdateSnapshot,
};
use boxxy_themes::build_boxxy_kit;
use flate2::Compression;
use flate2::write::GzEncoder;
use parking_lot::Mutex;
use rune::{Env, Runtime};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::sync::Arc;

struct MockThemeHost {
    active_theme: Mutex<String>,
    active_palette: Mutex<String>,
}

impl MockThemeHost {
    fn new() -> Self {
        Self {
            active_theme: Mutex::new("boxxy-dark".to_string()),
            active_palette: Mutex::new("Boxxy Dark".to_string()),
        }
    }
}

impl StoreThemeHost for MockThemeHost {
    fn active_theme_ids(&self) -> Vec<String> {
        vec![self.active_theme.lock().clone()]
    }

    fn active_palette_name(&self) -> String {
        self.active_palette.lock().clone()
    }

    fn apply_theme(&self, slug: &str) {
        *self.active_theme.lock() = slug.to_string();
    }

    fn follow_system(&self, _slug: &str) {}

    fn apply_palette(&self, palette_name: &str) {
        *self.active_palette.lock() = palette_name.to_string();
    }
}

struct MockSkillHost {
    disabled: Mutex<HashSet<String>>,
}

impl MockSkillHost {
    fn new() -> Self {
        Self {
            disabled: Mutex::new(HashSet::new()),
        }
    }
}

impl StoreSkillHost for MockSkillHost {
    fn is_skill_enabled(&self, slug: &str, _name: &str) -> bool {
        !self.disabled.lock().contains(slug)
    }

    fn set_skill_enabled(&self, slug: &str, _name: &str, enabled: bool) {
        if enabled {
            self.disabled.lock().remove(slug);
        } else {
            self.disabled.lock().insert(slug.to_string());
        }
    }
}

fn click_key(rt: &mut Runtime<StoreDialogState>, key: &str) {
    let (x, y) = rt
        .find(key)
        .unwrap_or_else(|| panic!("expected key `{key}` in Store UI tree"));
    rt.pointer_down(x, y);
    rt.pointer_up(x, y);
    rt.frame(1.0 / 60.0);
}

fn build_theme_tar_gz(
    slug: &str,
    id: &str,
    version: &str,
    accent: &str,
) -> (Vec<u8>, String, BTreeMap<String, String>) {
    let theme_toml = format!(
        "id = \"{id}\"\nname = \"Slate Ocean\"\nmode = \"dark\"\n[colors]\nwindow_bg = \"#1b2028\"\nwindow_fg = \"#eef4f8\"\naccent = \"{accent}\"\nsecondary = \"#a78bfa\"\nhighlight = \"#fbbf24\"\n"
    );
    let manifest_toml = format!(
        "schema_version = 2\n[package]\nversion = \"{version}\"\nauthors = [\"tester\"]\ndescription = \"Synthetic theme.\"\nlicense = \"MIT\"\ntags = [\"dark\"]\n[pairing]\nrecommended_palette = \"Catppuccin Mocha\"\n"
    );
    let files: [(&str, Vec<u8>); 2] = [
        ("THEME.toml", theme_toml.into_bytes()),
        ("manifest.toml", manifest_toml.into_bytes()),
    ];

    let mut file_sha256 = BTreeMap::new();
    let mut pkg_concat = Vec::new();
    let enc = GzEncoder::new(Vec::new(), Compression::default());
    let mut tar_builder = tar::Builder::new(enc);

    for (name, data) in &files {
        let sha = sha256_hex(data);
        pkg_concat.extend_from_slice(name.as_bytes());
        pkg_concat.push(0);
        pkg_concat.extend_from_slice(sha.as_bytes());
        pkg_concat.push(b'\n');
        file_sha256.insert((*name).to_string(), sha);

        let mut header = tar::Header::new_gnu();
        header.set_size(data.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        tar_builder
            .append_data(&mut header, format!("{slug}/{name}"), data.as_slice())
            .unwrap();
    }

    let gz = tar_builder.into_inner().unwrap();
    let tar_bytes = gz.finish().unwrap();
    let package_sha256 = sha256_hex(&pkg_concat);
    (tar_bytes, package_sha256, file_sha256)
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn file_mirror_theme_preview_install_and_apply_and_asset_updates_flow() {
    let tmp = tempfile::tempdir().unwrap();
    let mirror_dir = tmp.path().join("mirror");
    let cache_dir = tmp.path().join("cache");
    let themes_dir = tmp.path().join("themes");
    fs::create_dir_all(mirror_dir.join("v1")).unwrap();
    fs::create_dir_all(mirror_dir.join("bundles/themes")).unwrap();
    fs::create_dir_all(&themes_dir).unwrap();

    let slug = "slate-ocean";
    let theme_id = "e9b5c624-1f8d-4a37-b54c-3c4d5e6f7a03";
    let (v1_tar, v1_pkg_sha, v1_files) = build_theme_tar_gz(slug, theme_id, "1.0.0", "#38bdf8");
    let (v2_tar, v2_pkg_sha, v2_files) = build_theme_tar_gz(slug, theme_id, "1.1.0", "#00acc1");
    let v1_tar_sha = sha256_hex(&v1_tar);
    let v2_tar_sha = sha256_hex(&v2_tar);

    let write_mirror = |ver: &str,
                        accent: &str,
                        tar_bytes: &[u8],
                        pkg_sha: &str,
                        tar_sha: &str,
                        files_map: &BTreeMap<String, String>| {
        fs::write(
            mirror_dir.join(format!("bundles/themes/{slug}-{ver}.tar.gz")),
            tar_bytes,
        )
        .unwrap();
        let item_json = serde_json::json!({
            "slug": slug,
            "id": theme_id,
            "display_name": "Slate Ocean",
            "name": "Slate Ocean",
            "mode": "dark",
            "description": "Deep slate surfaces.",
            "version": ver,
            "package_sha256": pkg_sha,
            "recommended_palette": "Catppuccin Mocha",
            "colors": {
                "window_bg": "#1b2028",
                "window_fg": "#eef4f8",
                "sidebar_bg": "#151920",
                "sidebar_fg": "#eef4f8",
                "card_bg": "#232a35",
                "card_fg": "#eef4f8",
                "headerbar_bg": "#151920",
                "headerbar_fg": "#eef4f8",
                "popover_bg": "#151920",
                "popover_fg": "#eef4f8",
                "accent": accent,
                "accent_fg": "#0a1118",
                "secondary": "#a78bfa",
                "secondary_fg": "#0f0a1a",
                "highlight": "#fbbf24",
                "highlight_fg": "#1a1204",
                "ink_border": "#090c10",
                "shadow": "#090c10"
            },
            "preview_dots": ["#1b2028", accent, "#a78bfa", "#fbbf24"],
            "download": {
                "tar_gz_url": format!("bundles/themes/{slug}-{ver}.tar.gz"),
                "tar_gz_sha256": tar_sha,
                "tar_gz_size": tar_bytes.len(),
                "files": files_map.keys().collect::<Vec<_>>(),
                "file_sha256": files_map
            }
        });
        fs::write(
            mirror_dir.join("v1/themes.json"),
            serde_json::to_vec_pretty(&serde_json::json!({
                "schema_version": 1,
                "catalog_sha256": pkg_sha,
                "items": [item_json]
            }))
            .unwrap(),
        )
        .unwrap();
        fs::write(
            mirror_dir.join("v1/store.json"),
            serde_json::to_vec_pretty(&serde_json::json!({
                "schema_version": 1,
                "categories": {
                    "themes": {
                        "status": "active",
                        "count": 1,
                        "index_url": "v1/themes.json",
                        "sha256": pkg_sha
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();
    };

    write_mirror(
        "1.0.0",
        "#38bdf8",
        &v1_tar,
        &v1_pkg_sha,
        &v1_tar_sha,
        &v1_files,
    );

    let client = StoreClient::with_paths(format!("file://{}", mirror_dir.display()), cache_dir);
    let fetched = client.fetch_themes_catalog(true).await.unwrap();

    let theme_host = Arc::new(MockThemeHost::new());
    let skill_host = Arc::new(MockSkillHost::new());

    let mut state = StoreDialogState::new();
    state.set_hosts(Some(theme_host.clone()), Some(skill_host));
    state.apply_open_request(StoreOpenRequest::Themes { slug: None });
    let classify =
        |items: &[ThemeCatalogItem]| classify_theme_catalog_items_in(&themes_dir, items, "1.0.0");
    state.show_themes(
        fetched.catalog.clone(),
        &fetched.source,
        classify(&fetched.catalog.items),
    );

    let env = Env {
        system_dark: true,
        scale: 1.0,
    };
    let mut rt = Runtime::new(
        state,
        |s: &StoreDialogState, _cx| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, true);
            store_dialog_view(s, &kit, |st: &mut StoreDialogState, act| {
                st.apply(act);
            })
        },
        (1040.0, 720.0),
        env,
    );

    rt.frame(0.0);
    assert!(rt.find("store-theme-hero-slate-ocean").is_some());
    assert!(rt.find("store-theme-swatch-slate-ocean-accent").is_some());
    assert!(rt.find("store-theme-primary-btn").is_some());

    // A click on a swatch copies its color and says so.
    click_key(&mut rt, "store-theme-swatch-slate-ocean-accent");
    assert_eq!(
        rt.state.toast.as_ref().map(|t| t.text.as_str()),
        Some("Copied #38bdf8 (accent)")
    );

    // Click "Install & Apply".
    click_key(&mut rt, "store-theme-primary-btn");
    let signals = rt.state.drain_signals();
    assert!(signals.iter().any(|sig| matches!(
        sig,
        StoreHostSignal::InstallTheme { slug: s, apply_after: true } if s == "slate-ocean"
    )));

    // Perform the real verified install from file:// mirror and apply via host.
    let item = &fetched.catalog.items[0];
    let tar_bytes = client
        .download_theme_tarball_verified(
            &item.download.tar_gz_url,
            &item.download.tar_gz_sha256,
            item.download.tar_gz_size,
        )
        .await
        .unwrap();
    install_theme_tarball_in(&themes_dir, item, &tar_bytes, "1.0.0").unwrap();
    let states = classify(&fetched.catalog.items);
    rt.state
        .theme_done(slug, states.get(slug).cloned(), "Installed".to_string());
    rt.state.apply(StoreAction::ApplyTheme(slug.to_string()));
    rt.frame(1.0 / 60.0);
    assert_eq!(theme_host.active_theme_ids(), ["slate-ocean"]);
    assert!(themes_dir.join(slug).join(".store-receipt.json").is_file());

    // Click 1-click recommended terminal ANSI palette pairing.
    click_key(&mut rt, "store-theme-apply-palette-btn");
    assert_eq!(theme_host.active_palette_name(), "Catppuccin Mocha");

    // Publish v2 to mirror and verify Asset Updates tab + Update All.
    write_mirror(
        "1.1.0",
        "#00acc1",
        &v2_tar,
        &v2_pkg_sha,
        &v2_tar_sha,
        &v2_files,
    );
    let provider = StoreThemesProvider::with_client_and_dir(client, themes_dir.clone());
    let store = AssetUpdateStateStore::with_path(tmp.path().join("asset-state.json"));
    let gh = GitHubReleaseClient::with_api_base("http://127.0.0.1:9", store.clone());
    let svc = AssetUpdateService::with_dependencies(
        AssetUpdateRegistry::builder().register(provider).build(),
        store,
        gh,
    );
    let snap = svc.check_all(CheckTrigger::Manual).await;
    assert_eq!(snap.available.len(), 1);

    rt.state.show_updates(snap, &HashSet::new());
    click_key(&mut rt, "store-tab-btn-updates");
    assert!(rt.find("store-updates-apply-btn").is_some());

    click_key(&mut rt, "store-updates-apply-btn");
    let upd_signals = rt.state.drain_signals();
    assert!(upd_signals.iter().any(|s| matches!(
        s,
        StoreHostSignal::ApplyAssetUpdates(keys) if keys.len() == 1
    )));

    let outcome = svc
        .apply_one(&StoreThemesProvider::asset_key(slug))
        .await
        .unwrap();
    assert_eq!(outcome.installed_version, "1.1.0");
    assert!(svc.snapshot().is_empty());
}

fn runtime(state: StoreDialogState) -> Runtime<StoreDialogState> {
    let mut rt = Runtime::new(
        state,
        |s: &StoreDialogState, _cx| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, true);
            let act = |st: &mut StoreDialogState, act| {
                st.apply(act);
            };
            rune::el()
                .size(1040.0, 720.0)
                .child(store_dialog_view(s, &kit, act))
                .children(store_question_view(s, &kit, act))
        },
        (1040.0, 720.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt
}

fn shows(rt: &Runtime<StoreDialogState>, text: &str) -> bool {
    rt.elements()
        .iter()
        .any(|e| e.text.as_deref().is_some_and(|t| t.contains(text)))
}

#[test]
fn updates_with_local_edits_stay_out_of_the_batch_and_ask_first() {
    let mut rt = runtime(demo_store_state(StoreTab::Updates));
    let edited = AssetKey::new("store.characters", "nova-architect");
    assert!(shows(&rt, "3 asset updates available."));
    assert!(shows(&rt, "2 of 3 selected"));
    assert!(shows(&rt, "Update Selected (2)"));
    assert!(!rt.state.updates.row(&edited).unwrap().checked);
    assert!(
        rt.find("store-update-local-edit-store.characters::nova-architect")
            .is_some()
    );

    click_key(
        &mut rt,
        "store-update-check-store.characters::nova-architect",
    );
    assert!(shows(&rt, "Update All (3)"));
    click_key(
        &mut rt,
        "store-update-check-store.characters::nova-architect",
    );

    click_key(
        &mut rt,
        "store-update-apply-store.characters::nova-architect",
    );
    assert!(rt.state.takes_escape());
    assert!(shows(&rt, "Overwrite Local Edits to Nova?"));
    rt.state.drain_signals();
    rt.state.apply(StoreAction::ConfirmUpdateQuestion);
    assert_eq!(
        rt.state.drain_signals(),
        [StoreHostSignal::ApplyAssetUpdates(vec![edited])]
    );
}

#[test]
fn update_rows_follow_their_jobs() {
    let mut rt = runtime(demo_store_state(StoreTab::Updates));
    let companion = AssetKey::new("integration.gnome-shell-companion", "gnome-shell-companion");
    let theme = AssetKey::new("store.themes", "slate-ocean");
    rt.state.drain_signals();
    click_key(&mut rt, "store-updates-apply-btn");
    assert!(shows(&rt, "Updating 2 assets…"));
    // A second press starts nothing.
    rt.state.apply(StoreAction::ApplyCheckedUpdates);
    rt.state.apply(StoreAction::ApplyUpdate(theme.clone()));
    assert_eq!(rt.state.drain_signals().len(), 1);

    rt.state
        .update_progress(&companion, "Downloading…".to_string());
    rt.state.update_failed(&theme, "no network".to_string());
    let reason = "Log out and back in to load the new version.".to_string();
    rt.state.update_applied(
        &companion,
        ApplyOutcome {
            installed_version: "nightly+e4f5a6b".to_string(),
            post_action: PostUpdateAction::WaylandReloginRecommended { reason },
        },
    );
    // The service has forgotten the installed one.
    let mut snapshot = UpdateSnapshot {
        available: rt
            .state
            .updates
            .rows
            .iter()
            .map(|r| r.update.clone())
            .collect(),
        has_completed_check: true,
        ..UpdateSnapshot::default()
    };
    snapshot.available.retain(|u| u.key != companion);
    rt.update(|s, _| s.show_updates(snapshot.clone(), &HashSet::new()));
    rt.frame(1.0 / 60.0);
    assert!(shows(&rt, "Updated to nightly+e4f5a6b"));
    assert!(shows(&rt, "Update failed — no network"));
    assert!(shows(&rt, "Retry"));
    assert!(shows(&rt, "1 updated · 2 remaining"));
    assert!(shows(&rt, "Log out and back in"));
    assert_eq!(rt.state.updates.pending(), 2);

    // A new check starts over.
    rt.update(|s, _| {
        s.apply(StoreAction::RefreshActiveTab);
    });
    rt.frame(1.0 / 60.0);
    assert!(rt.find("store-updates-checking").is_some());
    rt.state
        .updates_checked(snapshot, &HashSet::from([theme.clone()]));
    assert!(rt.state.updates.row(&companion).is_none());
    assert!(matches!(
        rt.state.updates.row(&theme).unwrap().stage,
        UpdateStage::Applying(_)
    ));
}

#[test]
fn the_updates_tab_checks_once_when_there_was_no_check() {
    let mut state = StoreDialogState::new();
    state.apply_open_request(StoreOpenRequest::Updates);
    assert_eq!(state.drain_signals(), [StoreHostSignal::LoadAssetUpdates]);
    state.show_updates(UpdateSnapshot::default(), &HashSet::new());
    state.apply(StoreAction::CheckAssetUpdates);
    assert_eq!(state.drain_signals(), [StoreHostSignal::CheckAssetUpdates]);
    state.updates_checked(UpdateSnapshot::default(), &HashSet::new());
    let rt = runtime(state);
    assert!(rt.find("store-updates-empty").is_some());
    assert!(rt.find("store-updates-apply-btn").is_none());
}

#[test]
fn skills_show_their_instructions_and_turn_on_and_off() {
    let skill_host = Arc::new(MockSkillHost::new());
    let mut state = demo_store_state(StoreTab::Skills);
    state.set_hosts(None, Some(skill_host.clone()));
    let mut rt = runtime(state);
    assert!(rt.find("store-skill-instructions").is_some());
    assert!(shows(&rt, "Agent Toolbox Description"));
    assert!(shows(&rt, "SKILL.md Instructions (5 lines)"));
    assert!(shows(&rt, "Enabled · Ready for Claw agents when relevant."));

    click_key(&mut rt, "store-skill-primary-btn");
    assert!(!skill_host.is_skill_enabled("git-commit-coach", ""));
    assert!(shows(&rt, "Enable Skill"));
    assert!(shows(&rt, "Disabled Git Commit Coach"));

    click_key(&mut rt, "store-skill-category-trigger");
    assert!(rt.state.takes_escape());
    click_key(&mut rt, "store-skill-category-option-development");
    assert_eq!(rt.state.skills.category.as_deref(), Some("development"));
    assert_eq!(rt.state.skills.filtered().len(), 1);
}

#[test]
fn skill_jobs_start_once_ask_before_edits_go_and_outlive_the_dialog() {
    let mut host = BoxxyStoreDialog::new();
    host.open(StoreOpenRequest::Skills { slug: None }, None, None);
    let state = host.state_mut().unwrap();
    assert!(
        state
            .drain_signals()
            .contains(&StoreHostSignal::FetchSkills { force: false })
    );
    *state = demo_store_state(StoreTab::Skills);
    let slug = state.skills.items[0].slug.clone();
    let mut set = |edited| {
        let states = &mut state.skills.install_states;
        states.insert(slug.clone(), updatable(edited));
    };
    set(true);
    state.drain_signals();
    state.apply(StoreAction::UpdateAllSkills);
    assert!(state.skills.busy.is_empty());
    state.apply(StoreAction::InstallSkill(slug.clone()));
    let question = SkillQuestion::Overwrite { slug: slug.clone() };
    assert_eq!(state.skills.question, Some(question));
    state.apply(StoreAction::ConfirmSkillQuestion);
    state.apply(StoreAction::ConfirmSkillQuestion);
    state.start_skill_install(slug.clone());
    assert_eq!(
        state.drain_signals(),
        [StoreHostSignal::InstallSkill(slug.clone())]
    );

    host.close();
    assert!(!host.take_saw_updates());
    host.open(StoreOpenRequest::Updates, None, None);
    assert!(host.state().unwrap().skills.busy.contains(&slug));
    host.close();
    assert!(host.take_saw_updates());
    assert!(!host.take_saw_updates());
    let failed = host.skill_done(&slug, None, "Failed".to_string());
    assert_eq!(failed.as_deref(), Some("Failed"));
}

#[test]
fn themes_tab_unified_toolbar_quad_rows_popover_preview_and_14_inspectable_swatches() {
    let mut state = demo_store_state(StoreTab::Themes);
    if let Some(first) = state.themes.items.first_mut() {
        if first.tags.is_empty() {
            first.tags = vec!["dark".to_string(), "slate".to_string()];
        }
    }
    let slug = state.themes.items[0].slug.clone();

    let mut rt = Runtime::new(
        state,
        |s: &StoreDialogState, _cx| {
            let kit = build_boxxy_kit("boxxy-dark", false, None, true);
            store_dialog_view(s, &kit, |st: &mut StoreDialogState, act| {
                st.apply(act);
            })
        },
        (1140.0, 820.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);

    // 1. Unified top filter toolbar (`[All | Installed | Updates]` + search + `[All Modes (N) ▾]`)
    assert!(rt.find("store-themes-toolbar").is_some());
    assert!(rt.find("store-theme-filter-All").is_some());
    assert!(rt.find("store-theme-search").is_some());
    assert!(rt.find("store-theme-mode-select-trigger").is_some());

    // 2. Compact master-list row with 2x2 triad ColorDot quad
    assert!(rt.find(&format!("store-quad-bg-{slug}")).is_some());
    assert!(rt.find(&format!("store-quad-acc-{slug}")).is_some());
    assert!(rt.find(&format!("store-quad-sec-{slug}")).is_some());
    assert!(rt.find(&format!("store-quad-hi-{slug}")).is_some());

    // 3. Full-width ThemeMiniPreview includes floating popover card, #tag pills, web link,
    // and all 14 canonical `inspectable_tokens()` swatches (including accent_fg / secondary_fg / highlight_fg).
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.key.as_deref() == Some(&format!("store-theme-hero-{slug}-popover"))),
        "hero ThemeMiniPreview must mount floating bottom-right popover card"
    );
    assert!(rt.find(&format!("store-theme-tags-{slug}")).is_some());
    assert!(rt.find("store-theme-web-btn").is_some());
    for role in [
        "window_bg",
        "window_fg",
        "headerbar_bg",
        "sidebar_bg",
        "card_bg",
        "popover_bg",
        "accent",
        "accent_fg",
        "secondary",
        "secondary_fg",
        "highlight",
        "highlight_fg",
        "ink_border",
        "shadow",
    ] {
        assert!(
            rt.find(&format!("store-theme-swatch-{slug}-{role}"))
                .is_some(),
            "missing inspectable swatch `{role}`"
        );
    }

    // 4. Open `[All Modes (N) ▾]` BoxxySelect dropdown and filter to Dark mode
    click_key(&mut rt, "store-theme-mode-select-trigger");
    assert!(rt.state.themes.mode_open);
    click_key(&mut rt, "store-theme-mode-select-option-dark");
    assert!(!rt.state.themes.mode_open);
    assert_eq!(rt.state.themes.mode, ThemeModeFilter::Dark);
}

fn updatable(edited: bool) -> LocalInstallState {
    LocalInstallState::UpdateAvailable {
        local_slug: "x".to_string(),
        installed_version: "1.0.0".to_string(),
        new_version: "1.1.0".to_string(),
        changed_aspects: Vec::new(),
        modified_locally: edited,
    }
}

#[test]
fn a_character_job_starts_once_and_outlives_the_dialog() {
    let mut host = BoxxyStoreDialog::new();
    host.open(StoreOpenRequest::Default, None, None);
    let state = host.state_mut().unwrap();
    assert!(
        state
            .drain_signals()
            .contains(&StoreHostSignal::FetchCharacters { force: false })
    );
    *state = demo_store_state(StoreTab::Characters);
    state.drain_signals();
    let slug = state.characters.items[1].slug.clone();
    state.apply(StoreAction::InstallCharacter(slug.clone()));
    state.apply(StoreAction::InstallCharacter(slug.clone()));
    let installs = |signals: &[StoreHostSignal]| {
        let install = |s: &&StoreHostSignal| matches!(s, StoreHostSignal::InstallCharacter(_));
        signals.iter().filter(install).count()
    };
    assert_eq!(installs(&state.drain_signals()), 1);

    host.close();
    host.open(StoreOpenRequest::Default, None, None);
    assert!(host.state().unwrap().characters.busy.contains(&slug));
    host.close();
    assert_eq!(
        host.character_done(&slug, None, "Failed".to_string())
            .as_deref(),
        Some("Failed")
    );
    host.open(StoreOpenRequest::Default, None, None);
    assert!(host.state().unwrap().characters.busy.is_empty());
}

#[test]
fn update_all_leaves_edited_characters_alone() {
    let mut state = demo_store_state(StoreTab::Characters);
    let slugs: Vec<String> = state
        .characters
        .items
        .iter()
        .map(|i| i.slug.clone())
        .collect();
    for (slug, edited) in slugs.iter().zip([true, false]) {
        state
            .characters
            .install_states
            .insert(slug.clone(), updatable(edited));
    }
    state.apply(StoreAction::UpdateAllCharacters);
    assert!(state.characters.question.is_none());
    assert_eq!(state.characters.busy, HashSet::from([slugs[1].clone()]));

    // On its own, the edited one asks first.
    state.apply(StoreAction::InstallCharacter(slugs[0].clone()));
    assert_eq!(
        state.characters.question,
        Some(CharacterQuestion::Overwrite {
            slug: slugs[0].clone()
        })
    );
}

#[test]
fn a_link_to_a_character_clears_the_filters() {
    let mut state = demo_store_state(StoreTab::Characters);
    let slug = state.characters.items[1].slug.clone();
    state.apply(StoreAction::SetCharacterSearch(
        "nothing like it".to_string(),
    ));
    state.apply(StoreAction::SetCharacterStatus(StatusFilter::Installed));
    state.apply_open_request(StoreOpenRequest::Characters {
        slug: Some(slug.clone()),
    });
    assert_eq!(state.characters.selected_slug, Some(slug));
    assert_eq!(state.characters.filtered().len(), 2);
}

#[test]
fn a_message_stays_for_three_seconds() {
    let mut state = StoreDialogState::new();
    state.show_toast("Installed".to_string());
    assert!(!state.tick(10.0));
    assert_eq!(state.due(), Some(13.0));
    assert!(!state.tick(12.9));
    assert!(state.tick(13.0));
    assert!(state.toast.is_none());
}

#[test]
fn theme_jobs_start_once_ask_before_edits_go_and_outlive_the_dialog() {
    let mut host = BoxxyStoreDialog::new();
    host.open(StoreOpenRequest::Themes { slug: None }, None, None);
    let state = host.state_mut().unwrap();
    assert!(
        state
            .drain_signals()
            .contains(&StoreHostSignal::FetchThemes { force: false })
    );
    *state = demo_store_state(StoreTab::Themes);
    let slugs: Vec<String> = state.themes.items.iter().map(|i| i.slug.clone()).collect();
    for (slug, edited) in slugs.iter().zip([true, false]) {
        state
            .themes
            .install_states
            .insert(slug.clone(), updatable(edited));
    }
    state.drain_signals();
    state.apply(StoreAction::UpdateAllThemes);
    state.apply(StoreAction::UpdateAllThemes);
    assert_eq!(state.themes.busy, HashSet::from([slugs[1].clone()]));
    assert_eq!(state.drain_signals().len(), 1);

    state.apply(StoreAction::InstallTheme {
        slug: slugs[0].clone(),
        apply_after: false,
    });
    let question = ThemeQuestion::Overwrite {
        slug: slugs[0].clone(),
    };
    assert_eq!(state.themes.question, Some(question));
    assert!(state.takes_escape());

    host.close();
    let failed = host.theme_done(&slugs[1], None, "Failed".to_string());
    assert_eq!(failed.as_deref(), Some("Failed"));
    host.open(StoreOpenRequest::Themes { slug: None }, None, None);
    assert!(host.state().unwrap().themes.busy.is_empty());
}

#[test]
fn a_link_to_a_theme_clears_the_filters() {
    let mut state = demo_store_state(StoreTab::Themes);
    let slug = state.themes.items[1].slug.clone();
    state.apply(StoreAction::SetThemeSearch("nothing like it".to_string()));
    state.apply(StoreAction::SetThemeMode(ThemeModeFilter::Dark));
    state.apply_open_request(StoreOpenRequest::Themes {
        slug: Some(slug.clone()),
    });
    assert_eq!(state.themes.selected_slug, Some(slug));
    assert_eq!(state.themes.filtered().len(), 2);
}
