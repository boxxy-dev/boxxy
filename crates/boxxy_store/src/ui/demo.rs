//! A [`StoreDialogState`] with something in every tab, for scenes, stories and tests.

#![forbid(unsafe_code)]

use std::collections::{BTreeMap, HashSet};

use crate::schema::{
    CharacterAssetUrls, CharacterCatalogItem, LocalInstallState, PackageDownloadSpec,
    SkillCatalogItem, SkillCategoryMeta, ThemeCatalogItem, UniverseMeta,
};
use crate::ui::{StoreDialogState, StoreTab};
use boxxy_asset_updater::{
    AssetCategory, AssetIcon, AssetKey, AvailableAssetUpdate, ManualManageTarget, UpdateSnapshot,
};
use boxxy_themes::app_theme::AppThemeColors;

/// Builds a rich deterministic demo [`StoreDialogState`] for headless `--snap` scenes and stories.
#[must_use]
pub fn demo_store_state(initial_tab: StoreTab) -> StoreDialogState {
    let mut st = StoreDialogState::new();
    st.active_tab = initial_tab;

    let dummy_dl = PackageDownloadSpec {
        tar_gz_url: "bundles/demo.tar.gz".to_string(),
        tar_gz_sha256: "0".repeat(64),
        tar_gz_size: 42_500,
        zip_url: String::new(),
        zip_sha256: String::new(),
        zip_size: 0,
        uncompressed_size: 84_000,
        files: Vec::new(),
        file_sha256: BTreeMap::new(),
    };

    st.characters.items = vec![
        CharacterCatalogItem {
            slug: "nova-architect".to_string(),
            id: "11111111-1111-4111-8111-111111111111".to_string(),
            display_name: "Nova".to_string(),
            duties: "Systems Architect & Rust Reviewer".to_string(),
            description: "Crisp architectural feedback with zero boilerplate.".to_string(),
            personality: "Calm, direct systems engineer focused on invariants and clarity."
                .to_string(),
            greetings: vec![
                "Show me the diff and I'll point straight to the edge cases.".to_string(),
                "Ready to simplify this module?".to_string(),
            ],
            version: "1.2.0".to_string(),
            package_sha256: "a".repeat(64),
            authors: vec!["Boxxy Community".to_string()],
            license: "MIT".to_string(),
            tags: vec!["rust".to_string(), "architecture".to_string()],
            accent_color: "#7dc4e4".to_string(),
            assets: CharacterAssetUrls {
                avatar_url: String::new(),
                avatar_sha256: String::new(),
                avatar_size: 0,
                portrait_url: String::new(),
                portrait_sha256: String::new(),
                portrait_size: 0,
            },
            download: dummy_dl.clone(),
            source_url: String::new(),
            updated_at: "2026-11-01".to_string(),
            universe: Some("Core".to_string()),
            universe_slug: Some("core".to_string()),
            homepage: None,
            min_boxxy_version: None,
            change_summary: None,
        },
        CharacterCatalogItem {
            slug: "sage-devops".to_string(),
            id: "22222222-2222-4222-8222-222222222222".to_string(),
            display_name: "Sage".to_string(),
            duties: "Kubernetes & Linux SRE".to_string(),
            description: "Diagnoses systemd, containers, and networking pipelines.".to_string(),
            personality: "Methodical SRE who verifies hypotheses with read-only probes first."
                .to_string(),
            greetings: vec!["Let's check journalctl before restarting anything.".to_string()],
            version: "1.0.4".to_string(),
            package_sha256: "b".repeat(64),
            authors: vec!["Boxxy Community".to_string()],
            license: "MIT".to_string(),
            tags: vec!["devops".to_string(), "linux".to_string()],
            accent_color: "#7ec868".to_string(),
            assets: CharacterAssetUrls {
                avatar_url: String::new(),
                avatar_sha256: String::new(),
                avatar_size: 0,
                portrait_url: String::new(),
                portrait_sha256: String::new(),
                portrait_size: 0,
            },
            download: dummy_dl.clone(),
            source_url: String::new(),
            updated_at: "2026-10-18".to_string(),
            universe: None,
            universe_slug: None,
            homepage: None,
            min_boxxy_version: None,
            change_summary: None,
        },
    ];
    st.characters.install_states.insert(
        "nova-architect".to_string(),
        LocalInstallState::Installed {
            local_slug: "nova-architect".to_string(),
            version: "1.2.0".to_string(),
            modified_locally: false,
        },
    );
    st.characters.selected_slug = Some("nova-architect".to_string());
    st.characters.universes = vec![UniverseMeta {
        slug: "core".to_string(),
        name: "Core".to_string(),
        description: String::new(),
        count: 1,
    }];

    st.themes.items = vec![
        ThemeCatalogItem {
            slug: "slate-ocean".to_string(),
            id: "e9b5c624-1f8d-4a37-b54c-3c4d5e6f7a03".to_string(),
            display_name: "Slate Ocean".to_string(),
            name: "Slate Ocean".to_string(),
            mode: "dark".to_string(),
            style: None,
            description: "Deep slate surfaces paired with cyan accent and solar highlight."
                .to_string(),
            version: "1.1.0".to_string(),
            package_sha256: "c".repeat(64),
            authors: vec!["Boxxy Design".to_string()],
            license: "MIT".to_string(),
            tags: vec!["dark".to_string(), "slate".to_string()],
            colors: AppThemeColors {
                window_bg: "#1b2028".to_string(),
                window_fg: "#eef4f8".to_string(),
                sidebar_bg: "#151920".to_string(),
                sidebar_fg: "#eef4f8".to_string(),
                card_bg: "#232a35".to_string(),
                card_fg: "#eef4f8".to_string(),
                headerbar_bg: "#151920".to_string(),
                headerbar_fg: "#eef4f8".to_string(),
                popover_bg: "#151920".to_string(),
                popover_fg: "#eef4f8".to_string(),
                accent: "#38bdf8".to_string(),
                accent_fg: "#0a1118".to_string(),
                secondary: "#a78bfa".to_string(),
                secondary_fg: "#0f0a1a".to_string(),
                highlight: "#fbbf24".to_string(),
                highlight_fg: "#1a1204".to_string(),
                ink_border: "#090c10".to_string(),
                shadow: "#090c10".to_string(),
            },
            preview_dots: vec![
                "#1b2028".to_string(),
                "#38bdf8".to_string(),
                "#a78bfa".to_string(),
                "#fbbf24".to_string(),
            ],
            download: dummy_dl.clone(),
            source_url: String::new(),
            updated_at: "2026-11-10".to_string(),
            homepage: None,
            min_boxxy_version: None,
            recommended_palette: Some("Catppuccin Mocha".to_string()),
            partner_theme: Some("cotton-candy".to_string()),
            change_summary: None,
        },
        ThemeCatalogItem {
            slug: "cotton-candy".to_string(),
            id: "a1b4c720-8e3f-4d19-9c2a-5f6e7d8c9b05".to_string(),
            display_name: "Cotton Candy".to_string(),
            name: "Cotton Candy".to_string(),
            mode: "light".to_string(),
            style: None,
            description: "Playful pastel pink, sky blue, and lemon candy light theme.".to_string(),
            version: "1.0.0".to_string(),
            package_sha256: "d".repeat(64),
            authors: vec!["Community".to_string()],
            license: "MIT".to_string(),
            tags: vec!["light".to_string(), "pastel".to_string()],
            colors: AppThemeColors {
                window_bg: "#fff5f8".to_string(),
                window_fg: "#1e1b24".to_string(),
                sidebar_bg: "#fce8ef".to_string(),
                sidebar_fg: "#1e1b24".to_string(),
                card_bg: "#ffffff".to_string(),
                card_fg: "#1e1b24".to_string(),
                headerbar_bg: "#ffffff".to_string(),
                headerbar_fg: "#1e1b24".to_string(),
                popover_bg: "#fce8ef".to_string(),
                popover_fg: "#1e1b24".to_string(),
                accent: "#ff7eb6".to_string(),
                accent_fg: "#1e1b24".to_string(),
                secondary: "#7cc6fe".to_string(),
                secondary_fg: "#1e1b24".to_string(),
                highlight: "#ffe066".to_string(),
                highlight_fg: "#1e1b24".to_string(),
                ink_border: "#1e1b24".to_string(),
                shadow: "#1e1b24".to_string(),
            },
            preview_dots: vec![
                "#fff5f8".to_string(),
                "#ff7eb6".to_string(),
                "#7cc6fe".to_string(),
                "#ffe066".to_string(),
            ],
            download: dummy_dl.clone(),
            source_url: String::new(),
            updated_at: "2026-10-20".to_string(),
            homepage: None,
            min_boxxy_version: None,
            recommended_palette: Some("Catppuccin Latte".to_string()),
            partner_theme: None,
            change_summary: None,
        },
    ];
    st.themes
        .install_states
        .insert("slate-ocean".to_string(), LocalInstallState::NotInstalled);
    st.themes.selected_slug = Some("slate-ocean".to_string());

    st.skills.items = vec![SkillCatalogItem {
        slug: "git-commit-coach".to_string(),
        id: "550e8400-e29b-41d4-a716-446655440000".to_string(),
        display_name: "Git Commit Coach".to_string(),
        name: "Git Commit Coach".to_string(),
        category: "development".to_string(),
        category_name: "Development".to_string(),
        description: "Inspects staged hunks and writes crisp conventional commits.".to_string(),
        skill_description: "Guides clear conventional commits.".to_string(),
        triggers: vec!["git commit".to_string(), "conventional commit".to_string()],
        pinned: true,
        instructions_preview: "# Git Commit Coach\n\n1. Run `git diff --staged`.\n2. Group related hunks.\n3. Draft a concise imperative title.\n".to_string(),
        instructions_lines: 5,
        instructions_bytes: 112,
        version: "1.1.0".to_string(),
        package_sha256: "e".repeat(64),
        authors: vec!["Boxxy Community".to_string()],
        license: "MIT".to_string(),
        tags: vec!["git".to_string(), "workflow".to_string()],
        download: dummy_dl,
        source_url: String::new(),
        updated_at: "2026-11-12".to_string(),
        homepage: None,
        min_boxxy_version: None,
        change_summary: None,
    }];
    st.skills.install_states.insert(
        "git-commit-coach".to_string(),
        LocalInstallState::Installed {
            local_slug: "git-commit-coach".to_string(),
            version: "1.1.0".to_string(),
            modified_locally: false,
        },
    );
    st.skills.selected_slug = Some("git-commit-coach".to_string());
    st.skills.categories = vec![SkillCategoryMeta {
        slug: "development".to_string(),
        name: "Development".to_string(),
        count: 1,
    }];

    let mut snap = UpdateSnapshot {
        has_completed_check: true,
        ..UpdateSnapshot::default()
    };
    let k1 = AssetKey::new("store.themes", "slate-ocean");
    let k2 = AssetKey::new("store.characters", "nova-architect");
    let k3 = AssetKey::new("integration.gnome-shell-companion", "gnome-shell-companion");
    snap.unacknowledged_keys.insert(k1.clone());
    snap.unacknowledged_keys.insert(k2.clone());
    snap.unacknowledged_keys.insert(k3.clone());
    snap.available = vec![
        AvailableAssetUpdate {
            key: k1,
            category: AssetCategory::StoreThemes,
            display_name: "Slate Ocean".to_string(),
            icon: AssetIcon::Symbolic("boxxy-appearance-symbolic"),
            current_version: "1.0.0".to_string(),
            target_version: "1.1.0".to_string(),
            target_revision_id: "c".repeat(64),
            change_summary: Some("Refined accent contrast · Color tokens updated".to_string()),
            details_url: None,
            download_size_bytes: Some(12_400),
            has_local_modifications: false,
            manage_target: ManualManageTarget::BoxxyStoreThemes {
                slug: "slate-ocean".to_string(),
            },
            provider_payload: serde_json::Value::Null,
        },
        AvailableAssetUpdate {
            key: k2,
            category: AssetCategory::StoreCharacters,
            display_name: "Nova".to_string(),
            icon: AssetIcon::Symbolic("boxxy-boxxyclaw-symbolic"),
            current_version: "1.1.0".to_string(),
            target_version: "1.2.0".to_string(),
            target_revision_id: "a".repeat(64),
            change_summary: Some("Persona updated".to_string()),
            details_url: None,
            download_size_bytes: Some(184_000),
            has_local_modifications: true,
            manage_target: ManualManageTarget::BoxxyStoreCharacters {
                slug: "nova-architect".to_string(),
            },
            provider_payload: serde_json::Value::Null,
        },
        AvailableAssetUpdate {
            key: k3,
            category: AssetCategory::DesktopIntegrations,
            display_name: "GNOME Shell Companion".to_string(),
            icon: AssetIcon::Symbolic("boxxy-build-circle-symbolic"),
            current_version: "nightly+a1b2c3d".to_string(),
            target_version: "nightly+e4f5a6b".to_string(),
            target_revision_id: "e4f5a6b".to_string(),
            change_summary: Some("GNOME 48 compatibility fix".to_string()),
            details_url: None,
            download_size_bytes: Some(32_000),
            has_local_modifications: false,
            manage_target: ManualManageTarget::PreferencesPage {
                page_id: "integrations".to_string(),
            },
            provider_payload: serde_json::Value::Null,
        },
    ];
    st.show_updates(snap, &HashSet::new());
    st
}
