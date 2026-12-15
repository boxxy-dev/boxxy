//! [`AssetUpdateProvider`] adapters connecting Boxxy Store community characters, themes, and skills
//! to the unified `boxxy-asset-updater` factory.

use crate::client::StoreClient;
use crate::installer::{
    classify_catalog_items_in, classify_skill_catalog_items_in, classify_theme_catalog_items_in,
    has_any_non_reserved_installed_character_in, has_any_non_reserved_installed_skill_in,
    has_any_non_reserved_installed_theme_in, install_character_tarball_in,
    install_skill_tarball_in, install_theme_tarball_in,
};
use crate::schema::{
    CharacterCatalogItem, LocalInstallState, SkillCatalogItem, ThemeCatalogItem,
    format_changed_aspects,
};
use async_trait::async_trait;
use boxxy_asset_updater::{
    ApplyOutcome, AssetCategory, AssetIcon, AssetKey, AssetUpdateProvider, AvailableAssetUpdate,
    CheckContext, ManualManageTarget, PostUpdateAction, ProgressSink, UpdateError,
};
use boxxy_claw_protocol::character_loader::{
    get_characters_dir, load_characters, validate_relative_asset_path,
};
use boxxy_claw_protocol::characters::{CharacterManifest, update_catalog_preserving_claims};
use boxxy_claw_protocol::skill_loader::get_skills_dir;
use boxxy_themes::app_theme::get_app_themes_dir;
use std::path::PathBuf;

/// Canonical provider identifier for Boxxy Store community characters.
pub const STORE_CHARACTERS_PROVIDER_ID: &str = "store.characters";

/// Canonical provider identifier for Boxxy Store community themes.
pub const STORE_THEMES_PROVIDER_ID: &str = "store.themes";

/// Canonical provider identifier for Boxxy Store community skills.
pub const STORE_SKILLS_PROVIDER_ID: &str = "store.skills";

/// Pluggable [`AssetUpdateProvider`] for community characters installed from Boxxy Store.
pub struct StoreCharactersProvider {
    client: StoreClient,
    override_characters_dir: Option<PathBuf>,
}

impl Default for StoreCharactersProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl StoreCharactersProvider {
    #[must_use]
    pub fn new() -> Self {
        Self {
            client: StoreClient::new(),
            override_characters_dir: None,
        }
    }

    #[must_use]
    pub const fn with_client_and_dir(client: StoreClient, characters_dir: PathBuf) -> Self {
        Self {
            client,
            override_characters_dir: Some(characters_dir),
        }
    }

    #[must_use]
    pub fn asset_key(slug: &str) -> AssetKey {
        AssetKey::new(STORE_CHARACTERS_PROVIDER_ID, slug)
    }

    fn resolve_characters_dir(&self) -> Result<PathBuf, UpdateError> {
        if let Some(ref dir) = self.override_characters_dir {
            return Ok(dir.clone());
        }
        get_characters_dir().map_err(|e| UpdateError::Install(e.to_string()))
    }
}

#[async_trait]
impl AssetUpdateProvider for StoreCharactersProvider {
    fn id(&self) -> &'static str {
        STORE_CHARACTERS_PROVIDER_ID
    }

    fn category(&self) -> AssetCategory {
        AssetCategory::StoreCharacters
    }

    async fn has_installed_assets(&self) -> bool {
        let Ok(chars_dir) = self.resolve_characters_dir() else {
            return false;
        };
        boxxy_sys_utils::runtime()
            .spawn_blocking(move || has_any_non_reserved_installed_character_in(&chars_dir))
            .await
            .unwrap_or(false)
    }

    async fn check_updates(
        &self,
        ctx: &CheckContext,
    ) -> Result<Vec<AvailableAssetUpdate>, UpdateError> {
        let chars_dir = self.resolve_characters_dir()?;
        let fetched = self
            .client
            .fetch_characters_catalog(ctx.force_refresh)
            .await
            .map_err(|e| UpdateError::Network(e.to_string()))?;

        let items = fetched.catalog.items;
        boxxy_sys_utils::runtime()
            .spawn_blocking(move || build_available_character_updates(&chars_dir, &items))
            .await
            .map_err(|e| UpdateError::Install(format!("Character scan worker panicked: {e}")))
    }

    async fn apply_update(
        &self,
        update: &AvailableAssetUpdate,
        progress: ProgressSink,
    ) -> Result<ApplyOutcome, UpdateError> {
        let item: CharacterCatalogItem = serde_json::from_value(update.provider_payload.clone())
            .map_err(|e| {
                UpdateError::Verification(format!("Invalid character update payload: {e}"))
            })?;

        progress.report("Downloading character package…");
        let tar_bytes = self
            .client
            .download_tarball_verified(
                &item.download.tar_gz_url,
                &item.download.tar_gz_sha256,
                item.download.tar_gz_size,
            )
            .await
            .map_err(|e| UpdateError::Network(e.to_string()))?;

        progress.report("Verifying and installing character…");
        let chars_dir = self.resolve_characters_dir()?;
        let uses_default_dir = self.override_characters_dir.is_none();

        let (outcome, reloaded) = boxxy_sys_utils::runtime()
            .spawn_blocking(move || {
                let res = install_character_tarball_in(
                    &chars_dir,
                    &item,
                    &tar_bytes,
                    env!("CARGO_PKG_VERSION"),
                )?;
                let reloaded = if uses_default_dir {
                    load_characters().ok()
                } else {
                    None
                };
                Ok::<_, crate::client::StoreError>((res, reloaded))
            })
            .await
            .map_err(|e| UpdateError::Install(format!("Character install worker panicked: {e}")))?
            .map_err(|e| UpdateError::Install(e.to_string()))?;

        if let Some(chars) = reloaded {
            update_catalog_preserving_claims(chars);
        }

        Ok(ApplyOutcome {
            installed_version: outcome.version,
            post_action: PostUpdateAction::None,
        })
    }
}

/// Pluggable [`AssetUpdateProvider`] for community Themes v2 packages installed from Boxxy Store.
pub struct StoreThemesProvider {
    client: StoreClient,
    override_themes_dir: Option<PathBuf>,
}

impl Default for StoreThemesProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl StoreThemesProvider {
    #[must_use]
    pub fn new() -> Self {
        Self {
            client: StoreClient::new(),
            override_themes_dir: None,
        }
    }

    #[must_use]
    pub const fn with_client_and_dir(client: StoreClient, themes_dir: PathBuf) -> Self {
        Self {
            client,
            override_themes_dir: Some(themes_dir),
        }
    }

    #[must_use]
    pub fn asset_key(slug: &str) -> AssetKey {
        AssetKey::new(STORE_THEMES_PROVIDER_ID, slug)
    }

    fn resolve_themes_dir(&self) -> PathBuf {
        self.override_themes_dir
            .clone()
            .unwrap_or_else(get_app_themes_dir)
    }
}

#[async_trait]
impl AssetUpdateProvider for StoreThemesProvider {
    fn id(&self) -> &'static str {
        STORE_THEMES_PROVIDER_ID
    }

    fn category(&self) -> AssetCategory {
        AssetCategory::StoreThemes
    }

    async fn has_installed_assets(&self) -> bool {
        let themes_dir = self.resolve_themes_dir();
        boxxy_sys_utils::runtime()
            .spawn_blocking(move || has_any_non_reserved_installed_theme_in(&themes_dir))
            .await
            .unwrap_or(false)
    }

    async fn check_updates(
        &self,
        ctx: &CheckContext,
    ) -> Result<Vec<AvailableAssetUpdate>, UpdateError> {
        let themes_dir = self.resolve_themes_dir();
        let fetched = self
            .client
            .fetch_themes_catalog(ctx.force_refresh)
            .await
            .map_err(|e| UpdateError::Network(e.to_string()))?;

        let items = fetched.catalog.items;
        boxxy_sys_utils::runtime()
            .spawn_blocking(move || build_available_theme_updates(&themes_dir, &items))
            .await
            .map_err(|e| UpdateError::Install(format!("Theme scan worker panicked: {e}")))
    }

    async fn apply_update(
        &self,
        update: &AvailableAssetUpdate,
        progress: ProgressSink,
    ) -> Result<ApplyOutcome, UpdateError> {
        let item: ThemeCatalogItem = serde_json::from_value(update.provider_payload.clone())
            .map_err(|e| UpdateError::Verification(format!("Invalid theme update payload: {e}")))?;

        progress.report("Downloading theme package…");
        let tar_bytes = self
            .client
            .download_theme_tarball_verified(
                &item.download.tar_gz_url,
                &item.download.tar_gz_sha256,
                item.download.tar_gz_size,
            )
            .await
            .map_err(|e| UpdateError::Network(e.to_string()))?;

        progress.report("Verifying and installing theme…");
        let themes_dir = self.resolve_themes_dir();

        let outcome = boxxy_sys_utils::runtime()
            .spawn_blocking(move || {
                install_theme_tarball_in(&themes_dir, &item, &tar_bytes, env!("CARGO_PKG_VERSION"))
            })
            .await
            .map_err(|e| UpdateError::Install(format!("Theme install worker panicked: {e}")))?
            .map_err(|e| UpdateError::Install(e.to_string()))?;

        Ok(ApplyOutcome {
            installed_version: outcome.version,
            post_action: PostUpdateAction::None,
        })
    }
}

/// Pluggable [`AssetUpdateProvider`] for community Skills v2 packages installed from Boxxy Store.
pub struct StoreSkillsProvider {
    client: StoreClient,
    override_skills_dir: Option<PathBuf>,
}

impl Default for StoreSkillsProvider {
    fn default() -> Self {
        Self::new()
    }
}

impl StoreSkillsProvider {
    #[must_use]
    pub fn new() -> Self {
        Self {
            client: StoreClient::new(),
            override_skills_dir: None,
        }
    }

    #[must_use]
    pub const fn with_client_and_dir(client: StoreClient, skills_dir: PathBuf) -> Self {
        Self {
            client,
            override_skills_dir: Some(skills_dir),
        }
    }

    #[must_use]
    pub fn asset_key(slug: &str) -> AssetKey {
        AssetKey::new(STORE_SKILLS_PROVIDER_ID, slug)
    }

    fn resolve_skills_dir(&self) -> PathBuf {
        self.override_skills_dir
            .clone()
            .unwrap_or_else(get_skills_dir)
    }
}

#[async_trait]
impl AssetUpdateProvider for StoreSkillsProvider {
    fn id(&self) -> &'static str {
        STORE_SKILLS_PROVIDER_ID
    }

    fn category(&self) -> AssetCategory {
        AssetCategory::StoreSkills
    }

    async fn has_installed_assets(&self) -> bool {
        let skills_dir = self.resolve_skills_dir();
        boxxy_sys_utils::runtime()
            .spawn_blocking(move || has_any_non_reserved_installed_skill_in(&skills_dir))
            .await
            .unwrap_or(false)
    }

    async fn check_updates(
        &self,
        ctx: &CheckContext,
    ) -> Result<Vec<AvailableAssetUpdate>, UpdateError> {
        let skills_dir = self.resolve_skills_dir();
        let fetched = self
            .client
            .fetch_skills_catalog(ctx.force_refresh)
            .await
            .map_err(|e| UpdateError::Network(e.to_string()))?;

        let items = fetched.catalog.items;
        boxxy_sys_utils::runtime()
            .spawn_blocking(move || build_available_skill_updates(&skills_dir, &items))
            .await
            .map_err(|e| UpdateError::Install(format!("Skill scan worker panicked: {e}")))
    }

    async fn apply_update(
        &self,
        update: &AvailableAssetUpdate,
        progress: ProgressSink,
    ) -> Result<ApplyOutcome, UpdateError> {
        let item: SkillCatalogItem = serde_json::from_value(update.provider_payload.clone())
            .map_err(|e| UpdateError::Verification(format!("Invalid skill update payload: {e}")))?;

        progress.report("Downloading skill package…");
        let tar_bytes = self
            .client
            .download_skill_tarball_verified(
                &item.download.tar_gz_url,
                &item.download.tar_gz_sha256,
                item.download.tar_gz_size,
            )
            .await
            .map_err(|e| UpdateError::Network(e.to_string()))?;

        progress.report("Verifying and installing skill…");
        let skills_dir = self.resolve_skills_dir();

        let outcome = boxxy_sys_utils::runtime()
            .spawn_blocking(move || {
                install_skill_tarball_in(&skills_dir, &item, &tar_bytes, env!("CARGO_PKG_VERSION"))
            })
            .await
            .map_err(|e| UpdateError::Install(format!("Skill install worker panicked: {e}")))?
            .map_err(|e| UpdateError::Install(e.to_string()))?;

        Ok(ApplyOutcome {
            installed_version: outcome.version,
            post_action: PostUpdateAction::None,
        })
    }
}

fn format_target_version_and_summary(
    installed_version: &str,
    new_version: &str,
    package_sha256: &str,
    changed_aspects: &[crate::schema::ChangedAspect],
    raw_commit_summary: Option<&str>,
) -> (String, Option<String>) {
    let target_version = if installed_version == new_version && package_sha256.len() >= 7 {
        format!("{new_version} ({})", &package_sha256[..7])
    } else {
        new_version.to_string()
    };

    let aspects_text = format_changed_aspects(changed_aspects);
    let change_summary = match raw_commit_summary.map(str::trim).filter(|s| !s.is_empty()) {
        Some(commit_subject) if !changed_aspects.is_empty() => {
            Some(format!("{commit_subject} · {aspects_text}"))
        }
        Some(commit_subject) => Some(commit_subject.to_string()),
        None => Some(aspects_text),
    };

    (target_version, change_summary)
}

fn build_available_character_updates(
    chars_dir: &std::path::Path,
    items: &[CharacterCatalogItem],
) -> Vec<AvailableAssetUpdate> {
    let states = classify_catalog_items_in(chars_dir, items, env!("CARGO_PKG_VERSION"));
    let mut updates = Vec::new();

    for item in items {
        let Some(LocalInstallState::UpdateAvailable {
            local_slug,
            installed_version,
            new_version,
            changed_aspects,
            modified_locally,
        }) = states.get(&item.slug)
        else {
            continue;
        };

        let Ok(payload) = serde_json::to_value(item) else {
            continue;
        };

        let local_char_dir = chars_dir.join(local_slug);
        let icon = find_local_character_avatar(&local_char_dir).map_or(
            AssetIcon::Symbolic("boxxy-boxxyclaw-symbolic"),
            AssetIcon::LocalFile,
        );

        let (target_version, change_summary) = format_target_version_and_summary(
            installed_version,
            new_version,
            &item.package_sha256,
            changed_aspects,
            item.change_summary.as_deref(),
        );
        let download_size_bytes =
            (item.download.tar_gz_size > 0).then_some(item.download.tar_gz_size);

        updates.push(AvailableAssetUpdate {
            key: StoreCharactersProvider::asset_key(&item.slug),
            category: AssetCategory::StoreCharacters,
            display_name: item.display_name.clone(),
            icon,
            current_version: installed_version.clone(),
            target_version,
            target_revision_id: item.package_sha256.clone(),
            change_summary,
            details_url: Some(item.web_detail_url()),
            download_size_bytes,
            has_local_modifications: *modified_locally,
            manage_target: ManualManageTarget::BoxxyStoreCharacters {
                slug: item.slug.clone(),
            },
            provider_payload: payload,
        });
    }

    updates
}

fn build_available_theme_updates(
    themes_dir: &std::path::Path,
    items: &[ThemeCatalogItem],
) -> Vec<AvailableAssetUpdate> {
    let states = classify_theme_catalog_items_in(themes_dir, items, env!("CARGO_PKG_VERSION"));
    let mut updates = Vec::new();

    for item in items {
        let Some(LocalInstallState::UpdateAvailable {
            installed_version,
            new_version,
            changed_aspects,
            modified_locally,
            ..
        }) = states.get(&item.slug)
        else {
            continue;
        };

        let Ok(payload) = serde_json::to_value(item) else {
            continue;
        };

        let (target_version, change_summary) = format_target_version_and_summary(
            installed_version,
            new_version,
            &item.package_sha256,
            changed_aspects,
            item.change_summary.as_deref(),
        );
        let download_size_bytes =
            (item.download.tar_gz_size > 0).then_some(item.download.tar_gz_size);

        updates.push(AvailableAssetUpdate {
            key: StoreThemesProvider::asset_key(&item.slug),
            category: AssetCategory::StoreThemes,
            display_name: item.effective_name().to_string(),
            icon: AssetIcon::Symbolic("boxxy-appearance-symbolic"),
            current_version: installed_version.clone(),
            target_version,
            target_revision_id: item.package_sha256.clone(),
            change_summary,
            details_url: Some(item.web_detail_url()),
            download_size_bytes,
            has_local_modifications: *modified_locally,
            manage_target: ManualManageTarget::BoxxyStoreThemes {
                slug: item.slug.clone(),
            },
            provider_payload: payload,
        });
    }

    updates
}

fn build_available_skill_updates(
    skills_dir: &std::path::Path,
    items: &[SkillCatalogItem],
) -> Vec<AvailableAssetUpdate> {
    let states = classify_skill_catalog_items_in(skills_dir, items, env!("CARGO_PKG_VERSION"));
    let mut updates = Vec::new();

    for item in items {
        let Some(LocalInstallState::UpdateAvailable {
            installed_version,
            new_version,
            changed_aspects,
            modified_locally,
            ..
        }) = states.get(&item.slug)
        else {
            continue;
        };

        let Ok(payload) = serde_json::to_value(item) else {
            continue;
        };

        let (target_version, change_summary) = format_target_version_and_summary(
            installed_version,
            new_version,
            &item.package_sha256,
            changed_aspects,
            item.change_summary.as_deref(),
        );
        let download_size_bytes =
            (item.download.tar_gz_size > 0).then_some(item.download.tar_gz_size);

        updates.push(AvailableAssetUpdate {
            key: StoreSkillsProvider::asset_key(&item.slug),
            category: AssetCategory::StoreSkills,
            display_name: item.effective_name().to_string(),
            icon: AssetIcon::Symbolic("boxxy-brain-symbolic"),
            current_version: installed_version.clone(),
            target_version,
            target_revision_id: item.package_sha256.clone(),
            change_summary,
            details_url: Some(item.web_detail_url()),
            download_size_bytes,
            has_local_modifications: *modified_locally,
            manage_target: ManualManageTarget::BoxxyStoreSkills {
                slug: item.slug.clone(),
            },
            provider_payload: payload,
        });
    }

    updates
}

fn find_local_character_avatar(char_dir: &std::path::Path) -> Option<PathBuf> {
    for override_name in ["custom_avatar.png", "custom_avatar.webp"] {
        let p = char_dir.join(override_name);
        if p.is_file() {
            return Some(p);
        }
    }
    if let Ok(man_raw) = std::fs::read_to_string(char_dir.join("manifest.toml"))
        && let Ok(man) = toml::from_str::<CharacterManifest>(&man_raw)
        && let Some(ref rel) = man.assets.avatar
        && let Ok(clean) = validate_relative_asset_path(rel, true)
    {
        let p = char_dir.join(clean);
        if p.is_file() {
            return Some(p);
        }
    }
    for fallback in ["AVATAR.png", "AVATAR.webp"] {
        let p = char_dir.join(fallback);
        if p.is_file() {
            return Some(p);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::receipt::sha256_hex;
    use boxxy_asset_updater::{
        AssetUpdateRegistry, AssetUpdateService, AssetUpdateStateStore, CheckTrigger,
        GitHubReleaseClient,
    };
    use flate2::Compression;
    use flate2::write::GzEncoder;
    use image::{Rgba, RgbaImage};
    use std::collections::BTreeMap;
    use std::fs;
    use std::io::Cursor;

    fn synthetic_png_bytes(width: u32, height: u32) -> Vec<u8> {
        let img = RgbaImage::from_pixel(width, height, Rgba([40, 120, 220, 255]));
        let mut buf = Cursor::new(Vec::new());
        img.write_to(&mut buf, image::ImageFormat::Png).unwrap();
        buf.into_inner()
    }

    fn build_character_tar_gz(
        slug: &str,
        id: &str,
        version: &str,
        personality: &str,
    ) -> (Vec<u8>, String, BTreeMap<String, String>) {
        let char_toml = format!(
            "id = \"{id}\"\nname = \"{slug}\"\ndisplay_name = \"Alpha\"\ncolor = \"#4E9A06\"\nduties = \"Mentor\"\npersonality = \"{personality}\"\n"
        );
        let manifest_toml = format!(
            "schema_version = 2\n[package]\nversion = \"{version}\"\nauthors = [\"tester\"]\nlicense = \"MIT\"\n[assets]\navatar = \"AVATAR.png\"\nportrait = \"portrait.png\"\n"
        );
        let avatar = synthetic_png_bytes(256, 256);
        let portrait = synthetic_png_bytes(768, 432);

        let files: [(&str, Vec<u8>); 4] = [
            ("AVATAR.png", avatar),
            ("CHARACTER.toml", char_toml.into_bytes()),
            ("manifest.toml", manifest_toml.into_bytes()),
            ("portrait.png", portrait),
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

    fn build_theme_tar_gz(
        slug: &str,
        id: &str,
        version: &str,
        accent: &str,
    ) -> (Vec<u8>, String, BTreeMap<String, String>) {
        let theme_toml = format!(
            "id = \"{id}\"\nname = \"Slate Ocean\"\nmode = \"dark\"\n[colors]\nwindow_bg = \"#202326\"\nwindow_fg = \"#fcfcfc\"\naccent = \"{accent}\"\nsecondary = \"#9b59b6\"\nhighlight = \"#fdbc4b\"\n"
        );
        let manifest_toml = format!(
            "schema_version = 2\n[package]\nversion = \"{version}\"\nauthors = [\"tester\"]\ndescription = \"Synthetic theme.\"\nlicense = \"MIT\"\ntags = [\"dark\"]\n"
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
    async fn provider_detects_character_updates_respects_local_edits_and_applies_atomically() {
        let tmp = tempfile::tempdir().unwrap();
        let mirror_dir = tmp.path().join("mirror");
        let cache_dir = tmp.path().join("cache");
        let chars_dir = tmp.path().join("characters");
        fs::create_dir_all(mirror_dir.join("v1")).unwrap();
        fs::create_dir_all(mirror_dir.join("bundles/characters")).unwrap();
        fs::create_dir_all(&chars_dir).unwrap();

        let slug = "alpha-mentor";
        let char_id = "11111111-2222-4333-8444-555555555555";

        let client = StoreClient::with_paths(format!("file://{}", mirror_dir.display()), cache_dir);
        let provider = StoreCharactersProvider::with_client_and_dir(client, chars_dir.clone());

        fs::create_dir_all(chars_dir.join("niko-una")).unwrap();
        fs::write(
            chars_dir.join("niko-una/CHARACTER.toml"),
            b"id = \"00000001-0000-4000-8000-000000000001\"\n",
        )
        .unwrap();
        assert!(!provider.has_installed_assets().await);

        let (v1_tar, v1_pkg_sha, v1_files) =
            build_character_tar_gz(slug, char_id, "1.0.0", "Calm v1.");
        let (v2_tar, v2_pkg_sha, v2_files) =
            build_character_tar_gz(slug, char_id, "1.1.0", "Refined v2.");
        let v1_tar_sha = sha256_hex(&v1_tar);
        let v2_tar_sha = sha256_hex(&v2_tar);

        let make_item = |ver: &str,
                         pkg_sha: &str,
                         tar_sha: &str,
                         tar_len: usize,
                         files_map: &BTreeMap<String, String>| {
            serde_json::json!({
                "slug": slug,
                "id": char_id,
                "display_name": "Alpha",
                "duties": "Mentor",
                "description": "Synthetic mentor.",
                "personality": "Refined.",
                "version": ver,
                "package_sha256": pkg_sha,
                "change_summary": "Tighten code review guidelines",
                "assets": {
                    "avatar_url": "https://example.com/AVATAR.png",
                    "avatar_sha256": v1_tar_sha,
                    "portrait_url": "https://example.com/portrait.png",
                    "portrait_sha256": v1_tar_sha
                },
                "download": {
                    "tar_gz_url": format!("bundles/characters/{slug}-{ver}.tar.gz"),
                    "tar_gz_sha256": tar_sha,
                    "tar_gz_size": tar_len,
                    "files": files_map.keys().collect::<Vec<_>>(),
                    "file_sha256": files_map
                }
            })
        };

        let v1_item: CharacterCatalogItem = serde_json::from_value(make_item(
            "1.0.0",
            &v1_pkg_sha,
            &v1_tar_sha,
            v1_tar.len(),
            &v1_files,
        ))
        .unwrap();
        install_character_tarball_in(&chars_dir, &v1_item, &v1_tar, "1.0.0").unwrap();
        assert!(provider.has_installed_assets().await);

        fs::write(
            mirror_dir.join(format!("bundles/characters/{slug}-1.1.0.tar.gz")),
            &v2_tar,
        )
        .unwrap();
        let catalog_bytes = serde_json::to_vec_pretty(&serde_json::json!({
            "schema_version": 1,
            "catalog_sha256": v2_pkg_sha,
            "universes": [],
            "items": [make_item("1.1.0", &v2_pkg_sha, &v2_tar_sha, v2_tar.len(), &v2_files)]
        }))
        .unwrap();
        fs::write(mirror_dir.join("v1/characters.json"), &catalog_bytes).unwrap();
        fs::write(
            mirror_dir.join("v1/store.json"),
            serde_json::to_vec_pretty(&serde_json::json!({
                "schema_version": 1,
                "categories": {
                    "characters": {
                        "status": "active",
                        "count": 1,
                        "index_url": "v1/characters.json",
                        "sha256": v2_pkg_sha
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let store = AssetUpdateStateStore::with_path(tmp.path().join("state.json"));
        let gh = GitHubReleaseClient::with_api_base("http://127.0.0.1:9", store.clone());
        let svc = AssetUpdateService::with_dependencies(
            AssetUpdateRegistry::builder().register(provider).build(),
            store,
            gh,
        );

        let snap = svc.check_all(CheckTrigger::Background).await;
        assert_eq!(snap.available.len(), 1);
        let upd = &snap.available[0];
        assert_eq!(upd.current_version, "1.0.0");
        assert_eq!(upd.target_version, "1.1.0");
        assert!(!upd.has_local_modifications);

        let outcome = svc
            .apply_one(&StoreCharactersProvider::asset_key(slug))
            .await
            .unwrap();
        assert_eq!(outcome.installed_version, "1.1.0");
        assert!(svc.snapshot().is_empty());
    }

    #[tokio::test]
    #[allow(clippy::too_many_lines)]
    async fn theme_provider_detects_theme_updates_preserves_custom_toml_and_applies_atomically() {
        let tmp = tempfile::tempdir().unwrap();
        let mirror_dir = tmp.path().join("mirror");
        let cache_dir = tmp.path().join("cache");
        let themes_dir = tmp.path().join("themes");
        fs::create_dir_all(mirror_dir.join("v1")).unwrap();
        fs::create_dir_all(mirror_dir.join("bundles/themes")).unwrap();
        fs::create_dir_all(&themes_dir).unwrap();

        let slug = "slate-ocean";
        let theme_id = "e9b5c624-1f8d-4a37-b54c-3c4d5e6f7a03";

        let client = StoreClient::with_paths(format!("file://{}", mirror_dir.display()), cache_dir);
        let provider = StoreThemesProvider::with_client_and_dir(client, themes_dir.clone());
        assert!(!provider.has_installed_assets().await);

        let (v1_tar, v1_pkg_sha, v1_files) = build_theme_tar_gz(slug, theme_id, "1.0.0", "#3daee9");
        let (v2_tar, v2_pkg_sha, v2_files) = build_theme_tar_gz(slug, theme_id, "1.1.0", "#00acc1");
        let v1_tar_sha = sha256_hex(&v1_tar);
        let v2_tar_sha = sha256_hex(&v2_tar);

        let make_theme_item = |ver: &str,
                               accent: &str,
                               pkg_sha: &str,
                               tar_sha: &str,
                               tar_len: usize,
                               files_map: &BTreeMap<String, String>| {
            serde_json::json!({
                "slug": slug,
                "id": theme_id,
                "display_name": "Slate Ocean",
                "name": "Slate Ocean",
                "mode": "dark",
                "description": "Synthetic theme.",
                "version": ver,
                "package_sha256": pkg_sha,
                "change_summary": "Refine accent contrast",
                "colors": {
                    "window_bg": "#202326",
                    "window_fg": "#fcfcfc",
                    "sidebar_bg": "#202326",
                    "sidebar_fg": "#fcfcfc",
                    "card_bg": "#202326",
                    "card_fg": "#fcfcfc",
                    "headerbar_bg": "#202326",
                    "headerbar_fg": "#fcfcfc",
                    "popover_bg": "#202326",
                    "popover_fg": "#fcfcfc",
                    "accent": accent,
                    "accent_fg": "#111418",
                    "secondary": "#9b59b6",
                    "secondary_fg": "#ffffff",
                    "highlight": "#fdbc4b",
                    "highlight_fg": "#111418",
                    "ink_border": "#07080c",
                    "shadow": "#07080c"
                },
                "preview_dots": ["#202326", accent, "#9b59b6", "#fdbc4b"],
                "download": {
                    "tar_gz_url": format!("bundles/themes/{slug}-{ver}.tar.gz"),
                    "tar_gz_sha256": tar_sha,
                    "tar_gz_size": tar_len,
                    "files": files_map.keys().collect::<Vec<_>>(),
                    "file_sha256": files_map
                }
            })
        };

        let v1_item: ThemeCatalogItem = serde_json::from_value(make_theme_item(
            "1.0.0",
            "#3daee9",
            &v1_pkg_sha,
            &v1_tar_sha,
            v1_tar.len(),
            &v1_files,
        ))
        .unwrap();
        install_theme_tarball_in(&themes_dir, &v1_item, &v1_tar, "1.0.0").unwrap();
        fs::write(
            themes_dir.join(slug).join("custom.toml"),
            "[colors]\nhighlight = \"#ffe066\"\n",
        )
        .unwrap();
        assert!(provider.has_installed_assets().await);

        fs::write(
            mirror_dir.join(format!("bundles/themes/{slug}-1.1.0.tar.gz")),
            &v2_tar,
        )
        .unwrap();
        let catalog_bytes = serde_json::to_vec_pretty(&serde_json::json!({
            "schema_version": 1,
            "catalog_sha256": v2_pkg_sha,
            "items": [make_theme_item("1.1.0", "#00acc1", &v2_pkg_sha, &v2_tar_sha, v2_tar.len(), &v2_files)]
        }))
        .unwrap();
        fs::write(mirror_dir.join("v1/themes.json"), &catalog_bytes).unwrap();
        fs::write(
            mirror_dir.join("v1/store.json"),
            serde_json::to_vec_pretty(&serde_json::json!({
                "schema_version": 1,
                "categories": {
                    "themes": {
                        "status": "active",
                        "count": 1,
                        "index_url": "v1/themes.json",
                        "sha256": v2_pkg_sha
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let store = AssetUpdateStateStore::with_path(tmp.path().join("state.json"));
        let gh = GitHubReleaseClient::with_api_base("http://127.0.0.1:9", store.clone());
        let svc = AssetUpdateService::with_dependencies(
            AssetUpdateRegistry::builder().register(provider).build(),
            store,
            gh,
        );

        let snap = svc.check_all(CheckTrigger::Background).await;
        assert_eq!(snap.available.len(), 1);
        let upd = &snap.available[0];
        assert_eq!(upd.category, AssetCategory::StoreThemes);
        assert_eq!(upd.current_version, "1.0.0");
        assert_eq!(upd.target_version, "1.1.0");
        assert!(!upd.has_local_modifications);
        assert_eq!(
            upd.manage_target,
            ManualManageTarget::BoxxyStoreThemes {
                slug: slug.to_string()
            }
        );

        let outcome = svc
            .apply_one(&StoreThemesProvider::asset_key(slug))
            .await
            .unwrap();
        assert_eq!(outcome.installed_version, "1.1.0");
        assert_eq!(
            fs::read_to_string(themes_dir.join(slug).join("custom.toml")).unwrap(),
            "[colors]\nhighlight = \"#ffe066\"\n"
        );
        assert!(svc.snapshot().is_empty());
    }

    fn build_skill_tar_gz(
        slug: &str,
        id: &str,
        version: &str,
        body: &str,
    ) -> (Vec<u8>, String, BTreeMap<String, String>) {
        let skill_md = format!(
            "---\nname: Git Commit Coach\ndescription: Guides clear conventional commits.\ntriggers:\n  - git commit\n---\n{body}\n"
        );
        let manifest_toml = format!(
            "schema_version = 2\n[package]\nid = \"{id}\"\nversion = \"{version}\"\nauthors = [\"tester\"]\ndescription = \"Synthetic skill.\"\nlicense = \"MIT\"\ncategory = \"development\"\ntags = [\"git\"]\n"
        );

        let files: [(&str, Vec<u8>); 2] = [
            ("SKILL.md", skill_md.into_bytes()),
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
    async fn skill_provider_detects_skill_updates_summarizes_changes_and_applies_atomically() {
        let tmp = tempfile::tempdir().unwrap();
        let mirror_dir = tmp.path().join("mirror");
        let cache_dir = tmp.path().join("cache");
        let skills_dir = tmp.path().join("skills");
        fs::create_dir_all(mirror_dir.join("v1")).unwrap();
        fs::create_dir_all(mirror_dir.join("bundles/skills")).unwrap();
        fs::create_dir_all(&skills_dir).unwrap();

        let slug = "git-commit-coach";
        let skill_id = "550e8400-e29b-41d4-a716-446655440000";

        let client = StoreClient::with_paths(format!("file://{}", mirror_dir.display()), cache_dir);
        let provider = StoreSkillsProvider::with_client_and_dir(client, skills_dir.clone());
        assert!(!provider.has_installed_assets().await);

        let (v1_tar, v1_pkg_sha, v1_files) = build_skill_tar_gz(
            slug,
            skill_id,
            "1.0.0",
            "# Git Commit Coach\nInspect staged hunks before drafting commit titles.",
        );
        let (v2_tar, v2_pkg_sha, v2_files) = build_skill_tar_gz(
            slug,
            skill_id,
            "1.1.0",
            "# Git Commit Coach v1.1\nInspect staged hunks, verify tests, and write conventional titles.",
        );
        let v1_tar_sha = sha256_hex(&v1_tar);
        let v2_tar_sha = sha256_hex(&v2_tar);

        let make_skill_item = |ver: &str,
                               pkg_sha: &str,
                               tar_sha: &str,
                               tar_len: usize,
                               files_map: &BTreeMap<String, String>| {
            serde_json::json!({
                "slug": slug,
                "id": skill_id,
                "display_name": "Git Commit Coach",
                "name": "Git Commit Coach",
                "category": "development",
                "category_name": "Development",
                "description": "Synthetic skill.",
                "skill_description": "Guides clear conventional commits.",
                "triggers": ["git commit"],
                "version": ver,
                "package_sha256": pkg_sha,
                "change_summary": "Add pre-commit test guidance",
                "download": {
                    "tar_gz_url": format!("bundles/skills/{slug}-{ver}.tar.gz"),
                    "tar_gz_sha256": tar_sha,
                    "tar_gz_size": tar_len,
                    "files": files_map.keys().collect::<Vec<_>>(),
                    "file_sha256": files_map
                }
            })
        };

        let v1_item: SkillCatalogItem = serde_json::from_value(make_skill_item(
            "1.0.0",
            &v1_pkg_sha,
            &v1_tar_sha,
            v1_tar.len(),
            &v1_files,
        ))
        .unwrap();
        install_skill_tarball_in(&skills_dir, &v1_item, &v1_tar, "1.0.0").unwrap();
        assert!(provider.has_installed_assets().await);

        fs::write(
            mirror_dir.join(format!("bundles/skills/{slug}-1.1.0.tar.gz")),
            &v2_tar,
        )
        .unwrap();
        let catalog_bytes = serde_json::to_vec_pretty(&serde_json::json!({
            "schema_version": 1,
            "catalog_sha256": v2_pkg_sha,
            "categories": [{ "slug": "development", "name": "Development", "count": 1 }],
            "items": [make_skill_item("1.1.0", &v2_pkg_sha, &v2_tar_sha, v2_tar.len(), &v2_files)]
        }))
        .unwrap();
        fs::write(mirror_dir.join("v1/skills.json"), &catalog_bytes).unwrap();
        fs::write(
            mirror_dir.join("v1/store.json"),
            serde_json::to_vec_pretty(&serde_json::json!({
                "schema_version": 1,
                "categories": {
                    "skills": {
                        "status": "active",
                        "count": 1,
                        "index_url": "v1/skills.json",
                        "sha256": v2_pkg_sha
                    }
                }
            }))
            .unwrap(),
        )
        .unwrap();

        let store = AssetUpdateStateStore::with_path(tmp.path().join("state.json"));
        let gh = GitHubReleaseClient::with_api_base("http://127.0.0.1:9", store.clone());
        let svc = AssetUpdateService::with_dependencies(
            AssetUpdateRegistry::builder().register(provider).build(),
            store,
            gh,
        );

        let snap = svc.check_all(CheckTrigger::Background).await;
        assert_eq!(snap.available.len(), 1);
        let upd = &snap.available[0];
        assert_eq!(upd.category, AssetCategory::StoreSkills);
        assert_eq!(upd.current_version, "1.0.0");
        assert_eq!(upd.target_version, "1.1.0");
        assert!(
            upd.change_summary
                .as_deref()
                .unwrap()
                .contains("Instructions and metadata updated")
        );
        assert_eq!(
            upd.manage_target,
            ManualManageTarget::BoxxyStoreSkills {
                slug: slug.to_string()
            }
        );

        let outcome = svc
            .apply_one(&StoreSkillsProvider::asset_key(slug))
            .await
            .unwrap();
        assert_eq!(outcome.installed_version, "1.1.0");
        assert!(
            fs::read_to_string(skills_dir.join(slug).join("SKILL.md"))
                .unwrap()
                .contains("Git Commit Coach v1.1")
        );
        assert!(svc.snapshot().is_empty());
    }
}
