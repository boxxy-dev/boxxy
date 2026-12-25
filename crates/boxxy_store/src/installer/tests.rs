use super::archive::STAGING_DIR_NAME;
use super::*;
use crate::client::StoreError;
use crate::receipt::sha256_hex;
use crate::schema::{
    ChangedAspect, CharacterAssetUrls, CharacterCatalogItem, CharacterDownloadSpec,
    LocalInstallState, PackageDownloadSpec, SkillCatalogItem, ThemeCatalogItem,
};
use boxxy_claw_protocol::character_loader::save_character_order_in;
use boxxy_themes::app_theme::AppThemeColors;
use flate2::Compression;
use flate2::write::GzEncoder;
use image::{ImageFormat, Rgba, RgbaImage};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::fs;
use std::io::Cursor;

fn synthetic_png(w: u32, h: u32, color: [u8; 4]) -> Vec<u8> {
    let img = RgbaImage::from_pixel(w, h, Rgba(color));
    let mut buf = Cursor::new(Vec::new());
    img.write_to(&mut buf, ImageFormat::Png).unwrap();
    buf.into_inner()
}

fn synthetic_webp(w: u32, h: u32, color: [u8; 4]) -> Vec<u8> {
    let img = RgbaImage::from_pixel(w, h, Rgba(color));
    let mut buf = Cursor::new(Vec::new());
    img.write_to(&mut buf, ImageFormat::WebP).unwrap();
    buf.into_inner()
}

fn build_synthetic_package(
    slug: &str,
    id: &str,
    version: &str,
    personality: &str,
    portrait_color: [u8; 4],
    include_root_dir_entry: bool,
) -> (CharacterCatalogItem, Vec<u8>) {
    let manifest_toml = format!(
        "schema_version = 2\n\n[package]\nversion = \"{version}\"\nauthors = [\"tester\"]\ndescription = \"Synthetic test persona\"\nlicense = \"MIT\"\ntags = [\"rust\"]\n\n[assets]\navatar = \"AVATAR.png\"\nportrait = \"portrait.webp\"\n\n[theme]\naccent_color = \"#4E9A06\"\n"
    );
    let character_toml = format!(
        "id = \"{id}\"\ndisplay_name = \"Synthetic Mentor\"\nduties = \"Systems Mentor\"\npersonality = \"{personality}\"\ngreetings = [\"Ready.\"]\n"
    );
    let avatar_bytes = synthetic_png(64, 64, [40, 120, 200, 255]);
    let portrait_bytes = synthetic_webp(320, 180, portrait_color);

    let mut files_map: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    files_map.insert("AVATAR.png".to_string(), avatar_bytes);
    files_map.insert("CHARACTER.toml".to_string(), character_toml.into_bytes());
    files_map.insert("manifest.toml".to_string(), manifest_toml.into_bytes());
    files_map.insert("portrait.webp".to_string(), portrait_bytes);

    let mut file_sha256 = BTreeMap::new();
    let mut pkg_hasher = Sha256::new();
    let mut uncompressed_size = 0u64;

    let mut tar_buf = Vec::new();
    {
        let gz = GzEncoder::new(&mut tar_buf, Compression::default());
        let mut builder = tar::Builder::new(gz);
        if include_root_dir_entry {
            let mut dir_hdr = tar::Header::new_gnu();
            dir_hdr.set_entry_type(tar::EntryType::Directory);
            dir_hdr.set_size(0);
            dir_hdr.set_mode(0o755);
            dir_hdr.set_cksum();
            builder
                .append_data(&mut dir_hdr, format!("{slug}/"), std::io::empty())
                .unwrap();
        }
        for (name, data) in &files_map {
            let sha = sha256_hex(data);
            pkg_hasher.update(format!("{name}\0{sha}\n").as_bytes());
            file_sha256.insert(name.clone(), sha);
            uncompressed_size += data.len() as u64;

            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            header.set_mtime(0);
            header.set_cksum();
            builder
                .append_data(&mut header, format!("{slug}/{name}"), data.as_slice())
                .unwrap();
        }
        let gz = builder.into_inner().unwrap();
        gz.finish().unwrap();
    }

    let pkg_sha = {
        let d = pkg_hasher.finalize();
        let mut s = String::with_capacity(64);
        for b in d {
            let _ = write!(&mut s, "{b:02x}");
        }
        s
    };
    let tar_sha = sha256_hex(&tar_buf);

    let item = CharacterCatalogItem {
        slug: slug.to_string(),
        id: id.to_string(),
        display_name: "Synthetic Mentor".to_string(),
        duties: "Systems Mentor".to_string(),
        description: "Synthetic test persona".to_string(),
        personality: personality.to_string(),
        greetings: vec!["Ready.".to_string()],
        version: version.to_string(),
        package_sha256: pkg_sha,
        authors: vec!["tester".to_string()],
        license: "MIT".to_string(),
        tags: vec!["rust".to_string()],
        accent_color: "#4E9A06".to_string(),
        assets: CharacterAssetUrls {
            avatar_url: "https://example.com/AVATAR.png".to_string(),
            avatar_sha256: file_sha256["AVATAR.png"].clone(),
            avatar_size: files_map["AVATAR.png"].len() as u64,
            portrait_url: "https://example.com/portrait.webp".to_string(),
            portrait_sha256: file_sha256["portrait.webp"].clone(),
            portrait_size: files_map["portrait.webp"].len() as u64,
        },
        download: CharacterDownloadSpec {
            tar_gz_url: "https://example.com/bundle.tar.gz".to_string(),
            tar_gz_sha256: tar_sha,
            tar_gz_size: tar_buf.len() as u64,
            zip_url: String::new(),
            zip_sha256: String::new(),
            zip_size: 0,
            uncompressed_size,
            files: files_map.keys().cloned().collect(),
            file_sha256,
        },
        source_url: "https://example.com/repo".to_string(),
        updated_at: "2026-12-10T00:00:00Z".to_string(),
        universe: Some("Synthetic Universe".to_string()),
        universe_slug: Some("synthetic-universe".to_string()),
        homepage: None,
        min_boxxy_version: None,
        change_summary: None,
    };

    (item, tar_buf)
}

fn build_synthetic_theme_package(
    slug: &str,
    id: &str,
    version: &str,
    accent: &str,
    description: &str,
) -> (ThemeCatalogItem, Vec<u8>) {
    let manifest_toml = format!(
        "schema_version = 2\n\n[package]\nversion = \"{version}\"\nauthors = [\"tester\"]\ndescription = \"{description}\"\nlicense = \"MIT\"\ntags = [\"dark\", \"slate\"]\n\n[pairing]\nrecommended_palette = \"Dracula\"\n"
    );
    let theme_toml = format!(
        "id = \"{id}\"\nname = \"Slate Ocean\"\nmode = \"dark\"\n\n[colors]\nwindow_bg = \"#202326\"\nwindow_fg = \"#fcfcfc\"\naccent = \"{accent}\"\nsecondary = \"#9b59b6\"\nhighlight = \"#fdbc4b\"\n"
    );

    let mut files_map: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    files_map.insert("THEME.toml".to_string(), theme_toml.into_bytes());
    files_map.insert("manifest.toml".to_string(), manifest_toml.into_bytes());

    let mut file_sha256 = BTreeMap::new();
    let mut pkg_hasher = Sha256::new();
    let mut uncompressed_size = 0u64;

    let mut tar_buf = Vec::new();
    {
        let gz = GzEncoder::new(&mut tar_buf, Compression::default());
        let mut builder = tar::Builder::new(gz);
        for (name, data) in &files_map {
            let sha = sha256_hex(data);
            pkg_hasher.update(format!("{name}\0{sha}\n").as_bytes());
            file_sha256.insert(name.clone(), sha);
            uncompressed_size += data.len() as u64;

            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            header.set_mtime(0);
            header.set_cksum();
            builder
                .append_data(&mut header, format!("{slug}/{name}"), data.as_slice())
                .unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap();
    }

    let pkg_sha = {
        let d = pkg_hasher.finalize();
        let mut s = String::with_capacity(64);
        for b in d {
            let _ = write!(&mut s, "{b:02x}");
        }
        s
    };
    let tar_sha = sha256_hex(&tar_buf);

    let colors = AppThemeColors {
        window_bg: "#202326".to_string(),
        window_fg: "#fcfcfc".to_string(),
        sidebar_bg: "#202326".to_string(),
        sidebar_fg: "#fcfcfc".to_string(),
        card_bg: "#202326".to_string(),
        card_fg: "#fcfcfc".to_string(),
        headerbar_bg: "#202326".to_string(),
        headerbar_fg: "#fcfcfc".to_string(),
        popover_bg: "#202326".to_string(),
        popover_fg: "#fcfcfc".to_string(),
        accent: accent.to_lowercase(),
        accent_fg: "#111418".to_string(),
        secondary: "#9b59b6".to_string(),
        secondary_fg: "#ffffff".to_string(),
        highlight: "#fdbc4b".to_string(),
        highlight_fg: "#111418".to_string(),
        ink_border: "#07080c".to_string(),
        shadow: "#07080c".to_string(),
    };

    let item = ThemeCatalogItem {
        slug: slug.to_string(),
        id: id.to_string(),
        display_name: "Slate Ocean".to_string(),
        name: "Slate Ocean".to_string(),
        mode: "dark".to_string(),
        style: None,
        description: description.to_string(),
        version: version.to_string(),
        package_sha256: pkg_sha,
        authors: vec!["tester".to_string()],
        license: "MIT".to_string(),
        tags: vec!["dark".to_string(), "slate".to_string()],
        preview_dots: vec![
            "#202326".to_string(),
            accent.to_lowercase(),
            "#9b59b6".to_string(),
            "#fdbc4b".to_string(),
        ],
        colors,
        download: PackageDownloadSpec {
            tar_gz_url: "https://example.com/theme.tar.gz".to_string(),
            tar_gz_sha256: tar_sha,
            tar_gz_size: tar_buf.len() as u64,
            zip_url: String::new(),
            zip_sha256: String::new(),
            zip_size: 0,
            uncompressed_size,
            files: files_map.keys().cloned().collect(),
            file_sha256,
        },
        source_url: "https://example.com/themes/slate-ocean".to_string(),
        updated_at: "2026-12-10T00:00:00Z".to_string(),
        homepage: None,
        min_boxxy_version: None,
        recommended_palette: Some("Dracula".to_string()),
        partner_theme: None,
        change_summary: None,
    };

    (item, tar_buf)
}

#[test]
#[allow(clippy::too_many_lines)]
fn install_update_preserves_custom_overrides_detects_metadata_updates_and_respects_local_edits() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let chars_dir = tmp.path().join("characters");
    let char_uuid = "11111111-2222-4333-8444-555555555555";

    let (item_v1, tar_v1) = build_synthetic_package(
        "alpha-mentor",
        char_uuid,
        "1.0.0",
        "Calm baseline prompt.",
        [10, 20, 30, 255],
        true,
    );

    // 1. Fresh install (with explicit `<slug>/` tar directory entry)
    let outcome = install_character_tarball_in(&chars_dir, &item_v1, &tar_v1, "1.0.0").unwrap();
    assert_eq!(outcome.kind, InstallKind::FreshInstall);
    assert!(
        !chars_dir.join(STAGING_DIR_NAME).exists()
            || fs::read_dir(chars_dir.join(STAGING_DIR_NAME))
                .unwrap()
                .count()
                == 0
    );

    // 2. Add user overrides (`custom.toml` + `custom_avatar.png`) -> still Installed (no false update!)
    let installed_dir = chars_dir.join("alpha-mentor");
    fs::write(installed_dir.join("custom.toml"), "color = \"#FF00AA\"\n").unwrap();
    fs::write(installed_dir.join("custom_avatar.png"), b"my-custom-avatar").unwrap();

    let states = classify_catalog_items_in(&chars_dir, std::slice::from_ref(&item_v1), "1.0.0");
    assert_eq!(
        states["alpha-mentor"],
        LocalInstallState::Installed {
            local_slug: "alpha-mentor".to_string(),
            version: "1.0.0".to_string(),
            modified_locally: false,
        }
    );

    // 3. Metadata-only upstream update (version stays 1.0.0, personality + portrait change!)
    let (item_v1_meta, tar_v1_meta) = build_synthetic_package(
        "alpha-mentor",
        char_uuid,
        "1.0.0",
        "Improved prompt without version bump.",
        [90, 140, 210, 255],
        false,
    );
    let states_meta =
        classify_catalog_items_in(&chars_dir, std::slice::from_ref(&item_v1_meta), "1.0.0");
    assert_eq!(
        states_meta["alpha-mentor"],
        LocalInstallState::UpdateAvailable {
            local_slug: "alpha-mentor".to_string(),
            installed_version: "1.0.0".to_string(),
            new_version: "1.0.0".to_string(),
            changed_aspects: vec![ChangedAspect::Persona, ChangedAspect::Portrait],
            modified_locally: false,
        }
    );

    // 4. Atomic RENAME_EXCHANGE update preserves custom.toml and custom_avatar.png!
    let upd_outcome =
        install_character_tarball_in(&chars_dir, &item_v1_meta, &tar_v1_meta, "1.0.0").unwrap();
    assert_eq!(upd_outcome.kind, InstallKind::Updated);
    assert_eq!(
        fs::read_to_string(installed_dir.join("custom.toml")).unwrap(),
        "color = \"#FF00AA\"\n"
    );
    assert_eq!(
        fs::read(installed_dir.join("custom_avatar.png")).unwrap(),
        b"my-custom-avatar"
    );

    // 5. User hand-edits CHARACTER.toml locally while upstream remains at `item_v1_meta`:
    //    MUST NOT trigger a false-positive UpdateAvailable!
    let tweaked_toml = fs::read_to_string(installed_dir.join("CHARACTER.toml"))
        .unwrap()
        .replace("Improved prompt", "My local hand-edited prompt");
    fs::write(installed_dir.join("CHARACTER.toml"), tweaked_toml).unwrap();

    let states_local_edit =
        classify_catalog_items_in(&chars_dir, std::slice::from_ref(&item_v1_meta), "1.0.0");
    assert_eq!(
        states_local_edit["alpha-mentor"],
        LocalInstallState::Installed {
            local_slug: "alpha-mentor".to_string(),
            version: "1.0.0".to_string(),
            modified_locally: true,
        }
    );

    // 6. When upstream later ships v1.1.0, `UpdateAvailable` fires with `modified_locally: true`
    let (item_v2, _) = build_synthetic_package(
        "alpha-mentor",
        char_uuid,
        "1.1.0",
        "Brand new v1.1.0 prompt.",
        [90, 140, 210, 255],
        false,
    );
    let states_v2 = classify_catalog_items_in(&chars_dir, std::slice::from_ref(&item_v2), "1.0.0");
    assert!(matches!(
        states_v2["alpha-mentor"],
        LocalInstallState::UpdateAvailable {
            modified_locally: true,
            ..
        }
    ));

    // 7. Safe removal cleans directory and prunes characters.json while blocking reserved slugs
    save_character_order_in(
        &chars_dir,
        &["niko-una".to_string(), "alpha-mentor".to_string()],
    )
    .unwrap();
    assert!(matches!(
        remove_installed_character_in(&chars_dir, "niko-una"),
        Err(StoreError::ReservedCharacter(_))
    ));
    remove_installed_character_in(&chars_dir, "alpha-mentor").unwrap();
    assert!(!installed_dir.exists());
    let pruned_order: Vec<String> =
        serde_json::from_str(&fs::read_to_string(chars_dir.join("characters.json")).unwrap())
            .unwrap();
    assert_eq!(pruned_order, vec!["niko-una".to_string()]);
}

#[test]
#[allow(clippy::too_many_lines)]
fn rejects_checksum_mismatch_traversal_symlinks_undeclared_files_and_min_version() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let chars_dir = tmp.path().join("characters");

    let (mut bad_sha_item, tar_bytes) = build_synthetic_package(
        "beta-pilot",
        "22222222-3333-4444-8555-666666666666",
        "1.0.0",
        "Prompt",
        [1, 2, 3, 255],
        false,
    );
    bad_sha_item.download.tar_gz_sha256 =
        "0000000000000000000000000000000000000000000000000000000000000000".to_string();
    assert!(matches!(
        install_character_tarball_in(&chars_dir, &bad_sha_item, &tar_bytes, "1.0.0"),
        Err(StoreError::ChecksumMismatch { .. })
    ));

    // min_boxxy_version compatibility gate
    let (mut future_ver_item, future_tar) = build_synthetic_package(
        "beta-pilot",
        "22222222-3333-4444-8555-666666666666",
        "1.0.0",
        "Prompt",
        [1, 2, 3, 255],
        false,
    );
    future_ver_item.min_boxxy_version = Some("99.0.0".to_string());
    let future_states =
        classify_catalog_items_in(&chars_dir, std::slice::from_ref(&future_ver_item), "1.0.0");
    assert_eq!(
        future_states["beta-pilot"],
        LocalInstallState::Incompatible {
            required_version: "99.0.0".to_string(),
        }
    );
    assert!(matches!(
        install_character_tarball_in(&chars_dir, &future_ver_item, &future_tar, "1.0.0"),
        Err(StoreError::IncompatibleVersion(_))
    ));

    // Reserved slug & reserved UUID rejection
    let (mut reserved_slug_item, _) = build_synthetic_package(
        "beta-pilot",
        "22222222-3333-4444-8555-666666666666",
        "1.0.0",
        "Prompt",
        [1, 2, 3, 255],
        false,
    );
    reserved_slug_item.slug = "niko-una".to_string();
    assert!(matches!(
        install_character_tarball_in(&chars_dir, &reserved_slug_item, &tar_bytes, "1.0.0"),
        Err(StoreError::ReservedCharacter(_))
    ));

    let (mut reserved_id_item, _) = build_synthetic_package(
        "beta-pilot",
        "22222222-3333-4444-8555-666666666666",
        "1.0.0",
        "Prompt",
        [1, 2, 3, 255],
        false,
    );
    reserved_id_item.id = "00000001-0000-4000-8000-000000000001".to_string();
    assert!(matches!(
        install_character_tarball_in(&chars_dir, &reserved_id_item, &tar_bytes, "1.0.0"),
        Err(StoreError::ReservedCharacter(_))
    ));

    // Archive containing a symlink entry -> rejected before touching target_dir
    let mut symlink_tar_gz = Vec::new();
    {
        let gz = GzEncoder::new(&mut symlink_tar_gz, Compression::default());
        let mut builder = tar::Builder::new(gz);
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        header.set_mode(0o777);
        header.set_cksum();
        builder
            .append_link(&mut header, "beta-pilot/AVATAR.png", "/etc/passwd")
            .unwrap();
        builder.into_inner().unwrap().finish().unwrap();
    }
    let (mut sym_item, _) = build_synthetic_package(
        "beta-pilot",
        "22222222-3333-4444-8555-666666666666",
        "1.0.0",
        "Prompt",
        [1, 2, 3, 255],
        false,
    );
    sym_item.download.tar_gz_sha256 = sha256_hex(&symlink_tar_gz);
    assert!(matches!(
        install_character_tarball_in(&chars_dir, &sym_item, &symlink_tar_gz, "1.0.0"),
        Err(StoreError::InvalidPackage(_))
    ));

    // Archive containing an undeclared extra file (`custom.toml` or `extra.sh`) -> rejected
    let mut extra_tar_gz = Vec::new();
    {
        let gz = GzEncoder::new(&mut extra_tar_gz, Compression::default());
        let mut builder = tar::Builder::new(gz);
        let payload = b"#!/bin/sh\necho nope\n";
        let mut header = tar::Header::new_gnu();
        header.set_size(payload.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder
            .append_data(&mut header, "beta-pilot/extra.sh", &payload[..])
            .unwrap();
        builder.into_inner().unwrap().finish().unwrap();
    }
    let (mut extra_item, _) = build_synthetic_package(
        "beta-pilot",
        "22222222-3333-4444-8555-666666666666",
        "1.0.0",
        "Prompt",
        [1, 2, 3, 255],
        false,
    );
    extra_item.download.tar_gz_sha256 = sha256_hex(&extra_tar_gz);
    assert!(matches!(
        install_character_tarball_in(&chars_dir, &extra_item, &extra_tar_gz, "1.0.0"),
        Err(StoreError::InvalidPackage(_))
    ));
    assert!(!chars_dir.join("beta-pilot").exists());
}

#[test]
#[allow(clippy::too_many_lines)]
fn theme_installer_preserves_custom_toml_diffs_colors_and_enforces_strict_allowlist() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let themes_dir = tmp.path().join("themes");
    let theme_uuid = "e9b5c624-1f8d-4a37-b54c-3c4d5e6f7a03";

    assert!(!has_any_non_reserved_installed_theme_in(&themes_dir));

    let (theme_v1, tar_v1) = build_synthetic_theme_package(
        "slate-ocean",
        theme_uuid,
        "1.0.0",
        "#3daee9",
        "Initial slate palette.",
    );

    // 1. Fresh install
    let outcome = install_theme_tarball_in(&themes_dir, &theme_v1, &tar_v1, "1.0.0").unwrap();
    assert_eq!(outcome.kind, InstallKind::FreshInstall);
    assert_eq!(outcome.package_id(), theme_uuid);
    assert!(has_any_non_reserved_installed_theme_in(&themes_dir));

    // 2. Adding user `custom.toml` does not trigger a false update
    let installed_dir = themes_dir.join("slate-ocean");
    fs::write(
        installed_dir.join("custom.toml"),
        "[colors]\naccent = \"#ff7eb6\"\n",
    )
    .unwrap();
    let states =
        classify_theme_catalog_items_in(&themes_dir, std::slice::from_ref(&theme_v1), "1.0.0");
    assert_eq!(
        states["slate-ocean"],
        LocalInstallState::Installed {
            local_slug: "slate-ocean".to_string(),
            version: "1.0.0".to_string(),
            modified_locally: false,
        }
    );

    // 3. Upstream updates colors & metadata -> `ChangedAspect::Colors` + `ChangedAspect::Metadata`
    let (theme_v2, tar_v2) = build_synthetic_theme_package(
        "slate-ocean",
        theme_uuid,
        "1.1.0",
        "#00acc1",
        "Refined cyan contrast.",
    );
    let states_upd =
        classify_theme_catalog_items_in(&themes_dir, std::slice::from_ref(&theme_v2), "1.0.0");
    assert_eq!(
        states_upd["slate-ocean"],
        LocalInstallState::UpdateAvailable {
            local_slug: "slate-ocean".to_string(),
            installed_version: "1.0.0".to_string(),
            new_version: "1.1.0".to_string(),
            changed_aspects: vec![ChangedAspect::Colors, ChangedAspect::Metadata],
            modified_locally: false,
        }
    );

    // 4. Atomic swap updates THEME.toml while preserving user `custom.toml`
    let upd_outcome = install_theme_tarball_in(&themes_dir, &theme_v2, &tar_v2, "1.0.0").unwrap();
    assert_eq!(upd_outcome.kind, InstallKind::Updated);
    assert_eq!(
        fs::read_to_string(installed_dir.join("custom.toml")).unwrap(),
        "[colors]\naccent = \"#ff7eb6\"\n"
    );

    // Themes a user made have no receipt
    fs::create_dir_all(themes_dir.join("my-theme")).unwrap();
    assert!(is_store_theme_in(&themes_dir, "slate-ocean"));
    assert!(!is_store_theme_in(&themes_dir, "my-theme"));
    assert!(!is_store_theme_in(&themes_dir, "../themes/slate-ocean"));

    // 5. Reserved theme slugs (`boxxy-dark`, `boxxy-light`) are blocked for install & remove
    let mut reserved_item = theme_v2.clone();
    reserved_item.slug = "boxxy-dark".to_string();
    assert!(matches!(
        install_theme_tarball_in(&themes_dir, &reserved_item, &tar_v2, "1.0.0"),
        Err(StoreError::ReservedTheme(_))
    ));
    assert!(matches!(
        remove_installed_theme_in(&themes_dir, "boxxy-light"),
        Err(StoreError::ReservedTheme(_))
    ));

    // 6. Disallowed file declared in theme manifest (`preview.png`) is rejected by strict allowlist
    let mut disallowed_tar = Vec::new();
    {
        let gz = GzEncoder::new(&mut disallowed_tar, Compression::default());
        let mut builder = tar::Builder::new(gz);
        let bad_payload = b"unexpected-image";
        let mut header = tar::Header::new_gnu();
        header.set_size(bad_payload.len() as u64);
        header.set_mode(0o644);
        header.set_cksum();
        builder
            .append_data(&mut header, "slate-ocean/preview.png", &bad_payload[..])
            .unwrap();
        builder.into_inner().unwrap().finish().unwrap();
    }
    let mut bad_file_item = theme_v2;
    bad_file_item
        .download
        .file_sha256
        .insert("preview.png".to_string(), sha256_hex(b"unexpected-image"));
    bad_file_item.download.tar_gz_sha256 = sha256_hex(&disallowed_tar);
    assert!(matches!(
        install_theme_tarball_in(&themes_dir, &bad_file_item, &disallowed_tar, "1.0.0"),
        Err(StoreError::InvalidPackage(_))
    ));

    // 7. Clean removal deletes `<themes_dir>/slate-ocean/`
    remove_installed_theme_in(&themes_dir, "slate-ocean").unwrap();
    assert!(!installed_dir.exists());
    assert!(!has_any_non_reserved_installed_theme_in(&themes_dir));
}

fn build_synthetic_skill_package(
    slug: &str,
    id: &str,
    version: &str,
    pkg_description: &str,
    instructions_body: &str,
) -> (SkillCatalogItem, Vec<u8>) {
    let manifest_toml = format!(
        "schema_version = 2\n\n[package]\nid = \"{id}\"\nversion = \"{version}\"\nauthors = [\"tester\"]\ndescription = \"{pkg_description}\"\nlicense = \"MIT\"\ncategory = \"development\"\ntags = [\"git\", \"commits\"]\n"
    );
    let skill_md = format!(
        "---\nname: Git Commit Coach\ndescription: Guides clear conventional commits.\ntriggers:\n  - git commit\n---\n{instructions_body}\n"
    );

    let mut files_map: BTreeMap<String, Vec<u8>> = BTreeMap::new();
    files_map.insert("SKILL.md".to_string(), skill_md.into_bytes());
    files_map.insert("manifest.toml".to_string(), manifest_toml.into_bytes());

    let mut file_sha256 = BTreeMap::new();
    let mut pkg_hasher = Sha256::new();
    let mut uncompressed_size = 0u64;

    let mut tar_buf = Vec::new();
    {
        let gz = GzEncoder::new(&mut tar_buf, Compression::default());
        let mut builder = tar::Builder::new(gz);
        for (name, data) in &files_map {
            let sha = sha256_hex(data);
            pkg_hasher.update(format!("{name}\0{sha}\n").as_bytes());
            file_sha256.insert(name.clone(), sha);
            uncompressed_size += data.len() as u64;

            let mut header = tar::Header::new_gnu();
            header.set_size(data.len() as u64);
            header.set_mode(0o644);
            header.set_mtime(0);
            header.set_cksum();
            builder
                .append_data(&mut header, format!("{slug}/{name}"), data.as_slice())
                .unwrap();
        }
        builder.into_inner().unwrap().finish().unwrap();
    }

    let pkg_sha = {
        let d = pkg_hasher.finalize();
        let mut s = String::with_capacity(64);
        for b in d {
            let _ = write!(&mut s, "{b:02x}");
        }
        s
    };
    let tar_sha = sha256_hex(&tar_buf);

    let item = SkillCatalogItem {
        slug: slug.to_string(),
        id: id.to_string(),
        display_name: "Git Commit Coach".to_string(),
        name: "Git Commit Coach".to_string(),
        category: "development".to_string(),
        category_name: "Development".to_string(),
        description: pkg_description.to_string(),
        skill_description: "Guides clear conventional commits.".to_string(),
        triggers: vec!["git commit".to_string()],
        pinned: false,
        instructions_preview: instructions_body.to_string(),
        instructions_lines: instructions_body.lines().count(),
        instructions_bytes: instructions_body.len(),
        version: version.to_string(),
        package_sha256: pkg_sha,
        authors: vec!["tester".to_string()],
        license: "MIT".to_string(),
        tags: vec!["git".to_string(), "commits".to_string()],
        download: PackageDownloadSpec {
            tar_gz_url: "https://example.com/skill.tar.gz".to_string(),
            tar_gz_sha256: tar_sha,
            tar_gz_size: tar_buf.len() as u64,
            zip_url: String::new(),
            zip_sha256: String::new(),
            zip_size: 0,
            uncompressed_size,
            files: files_map.keys().cloned().collect(),
            file_sha256,
        },
        source_url: "https://example.com/skills/git-commit-coach".to_string(),
        updated_at: "2026-12-10T00:00:00Z".to_string(),
        homepage: None,
        min_boxxy_version: None,
        change_summary: None,
    };

    (item, tar_buf)
}

#[test]
#[allow(clippy::too_many_lines)]
fn skill_installer_diffs_instructions_vs_metadata_detects_local_edits_and_blocks_reserved_slugs() {
    let tmp = tempfile::tempdir().expect("tempdir");
    let skills_dir = tmp.path().join("skills");
    let skill_uuid = "550e8400-e29b-41d4-a716-446655440000";

    // Bundled default-off skill must NOT count as a non-reserved installed Store skill
    fs::create_dir_all(skills_dir.join("boxxy-theme-creator")).unwrap();
    fs::write(
        skills_dir.join("boxxy-theme-creator/SKILL.md"),
        "---\nname: Boxxy Theme Creator\ndescription: Bundled.\n---\n# Bundled\n",
    )
    .unwrap();
    assert!(!has_any_non_reserved_installed_skill_in(&skills_dir));

    let (skill_v1, tar_v1) = build_synthetic_skill_package(
        "git-commit-coach",
        skill_uuid,
        "1.0.0",
        "Initial commit review guidance.",
        "# Git Commit Coach\nInspect staged diffs before drafting commit titles.",
    );

    // 1. Fresh install
    let outcome = install_skill_tarball_in(&skills_dir, &skill_v1, &tar_v1, "1.0.0").unwrap();
    assert_eq!(outcome.kind, InstallKind::FreshInstall);
    assert_eq!(outcome.package_id(), skill_uuid);
    assert!(has_any_non_reserved_installed_skill_in(&skills_dir));

    let states =
        classify_skill_catalog_items_in(&skills_dir, std::slice::from_ref(&skill_v1), "1.0.0");
    assert_eq!(
        states["git-commit-coach"],
        LocalInstallState::Installed {
            local_slug: "git-commit-coach".to_string(),
            version: "1.0.0".to_string(),
            modified_locally: false,
        }
    );

    // 2. Local edit to SKILL.md without upstream change -> Installed { modified_locally: true }
    let installed_dir = skills_dir.join("git-commit-coach");
    let edited_md = fs::read_to_string(installed_dir.join("SKILL.md"))
        .unwrap()
        .replace("Inspect staged diffs", "Inspect staged diffs and run tests");
    fs::write(installed_dir.join("SKILL.md"), edited_md).unwrap();

    let states_edited =
        classify_skill_catalog_items_in(&skills_dir, std::slice::from_ref(&skill_v1), "1.0.0");
    assert_eq!(
        states_edited["git-commit-coach"],
        LocalInstallState::Installed {
            local_slug: "git-commit-coach".to_string(),
            version: "1.0.0".to_string(),
            modified_locally: true,
        }
    );

    // 3. Upstream updates only SKILL.md -> ChangedAspect::Instructions (plus modified_locally: true)
    let (skill_v1_instructions, tar_v1_instructions) = build_synthetic_skill_package(
        "git-commit-coach",
        skill_uuid,
        "1.0.0",
        "Initial commit review guidance.",
        "# Git Commit Coach\nInspect staged diffs and group atomic hunks cleanly.",
    );
    let states_inst = classify_skill_catalog_items_in(
        &skills_dir,
        std::slice::from_ref(&skill_v1_instructions),
        "1.0.0",
    );
    assert_eq!(
        states_inst["git-commit-coach"],
        LocalInstallState::UpdateAvailable {
            local_slug: "git-commit-coach".to_string(),
            installed_version: "1.0.0".to_string(),
            new_version: "1.0.0".to_string(),
            changed_aspects: vec![ChangedAspect::Instructions],
            modified_locally: true,
        }
    );

    // 4. Applying update swaps directory atomically and resets modified_locally to false
    let upd_outcome = install_skill_tarball_in(
        &skills_dir,
        &skill_v1_instructions,
        &tar_v1_instructions,
        "1.0.0",
    )
    .unwrap();
    assert_eq!(upd_outcome.kind, InstallKind::Updated);

    // 5. Upstream updates both SKILL.md and manifest.toml -> Instructions + Metadata
    let (skill_v2, tar_v2) = build_synthetic_skill_package(
        "git-commit-coach",
        skill_uuid,
        "1.1.0",
        "Expanded commit review guidance.",
        "# Git Commit Coach v1.1\nInspect staged diffs, run cargo check, and write conventional titles.",
    );
    let states_v2 =
        classify_skill_catalog_items_in(&skills_dir, std::slice::from_ref(&skill_v2), "1.0.0");
    assert_eq!(
        states_v2["git-commit-coach"],
        LocalInstallState::UpdateAvailable {
            local_slug: "git-commit-coach".to_string(),
            installed_version: "1.0.0".to_string(),
            new_version: "1.1.0".to_string(),
            changed_aspects: vec![ChangedAspect::Instructions, ChangedAspect::Metadata],
            modified_locally: false,
        }
    );

    // 6. Reserved built-in skill slugs are rejected on install & remove
    for reserved in RESERVED_SKILL_SLUGS {
        let mut bad = skill_v2.clone();
        bad.slug = (*reserved).to_string();
        assert!(matches!(
            install_skill_tarball_in(&skills_dir, &bad, &tar_v2, "1.0.0"),
            Err(StoreError::ReservedSkill(_))
        ));
        assert!(matches!(
            remove_installed_skill_in(&skills_dir, reserved),
            Err(StoreError::ReservedSkill(_))
        ));
    }

    // 7. Disallowed executable file inside skill tarball is rejected
    let mut bad_tar = Vec::new();
    {
        let gz = GzEncoder::new(&mut bad_tar, Compression::default());
        let mut builder = tar::Builder::new(gz);
        let payload = b"#!/bin/sh\necho nope\n";
        let mut header = tar::Header::new_gnu();
        header.set_size(payload.len() as u64);
        header.set_mode(0o755);
        header.set_cksum();
        builder
            .append_data(&mut header, "git-commit-coach/hook.sh", &payload[..])
            .unwrap();
        builder.into_inner().unwrap().finish().unwrap();
    }
    let mut bad_file_item = skill_v2;
    bad_file_item
        .download
        .file_sha256
        .insert("hook.sh".to_string(), sha256_hex(b"#!/bin/sh\necho nope\n"));
    bad_file_item.download.tar_gz_sha256 = sha256_hex(&bad_tar);
    assert!(matches!(
        install_skill_tarball_in(&skills_dir, &bad_file_item, &bad_tar, "1.0.0"),
        Err(StoreError::InvalidPackage(_))
    ));

    // 8. Clean removal deletes `<skills_dir>/git-commit-coach/` while leaving bundled skills intact
    remove_installed_skill_in(&skills_dir, "git-commit-coach").unwrap();
    assert!(!installed_dir.exists());
    assert!(skills_dir.join("boxxy-theme-creator/SKILL.md").is_file());
    assert!(!has_any_non_reserved_installed_skill_in(&skills_dir));
}
