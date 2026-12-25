use super::*;
use std::fs;

#[test]
fn sanitize_hex_color_valid_and_invalid() {
    assert_eq!(sanitize_hex_color("#00ACC1"), Some("#00acc1".to_string()));
    assert_eq!(sanitize_hex_color(" #ff7eb6 "), Some("#ff7eb6".to_string()));
    assert_eq!(sanitize_hex_color("#112233ff"), Some("#112233".to_string()));

    assert_eq!(sanitize_hex_color("#11223300"), None);
    assert_eq!(sanitize_hex_color("#11223380"), None);
    assert_eq!(sanitize_hex_color("red; } * { padding: 999px"), None);
    assert_eq!(sanitize_hex_color("#12345"), None);
    assert_eq!(sanitize_hex_color("#12345g"), None);
    assert_eq!(sanitize_hex_color("00acc1"), None);
}

#[test]
fn wcag_contrast_fg_selection() {
    assert_eq!(contrast_fg_for_hex("#1d1d20"), "#ffffff");
    assert_eq!(contrast_fg_for_hex("#1d4ed8"), "#ffffff");
    assert_eq!(contrast_fg_for_hex("#e63946"), "#ffffff");

    assert_eq!(contrast_fg_for_hex("#00acc1"), "#111418");
    assert_eq!(contrast_fg_for_hex("#7ec868"), "#111418");
    assert_eq!(contrast_fg_for_hex("#ffe066"), "#111418");
    assert_eq!(contrast_fg_for_hex("#ff7eb6"), "#111418");
}

#[test]
fn oklch_roundtrip() {
    let orig = "#7ec868";
    let lch = hex_to_oklch(orig).expect("valid hex");
    let rt = oklch_to_hex(lch);
    assert_eq!(rt, orig);
}

#[test]
fn readable_color_on_surface_clamps_light_and_dark() {
    let clamped_light = readable_color_on_surface("#ffe066", false);
    let l_light = hex_to_oklch(&clamped_light).unwrap().l;
    assert!(
        l_light <= 0.53,
        "expected L <= 0.53 on light card, got {l_light}"
    );

    let clamped_dark = readable_color_on_surface("#1d4ed8", true);
    let l_dark = hex_to_oklch(&clamped_dark).unwrap().l;
    assert!(
        l_dark >= 0.73,
        "expected L >= 0.73 on dark card, got {l_dark}"
    );
}

#[test]
fn builtin_boxxy_dark_and_light_presets_and_token_tables() {
    let builtins = builtin_app_themes();
    assert_eq!(builtins.len(), 2);
    assert_eq!(builtins[0].id, "boxxy-dark");
    assert!(builtins[0].is_dark);
    assert_eq!(builtins[1].id, "boxxy-light");
    assert!(!builtins[1].is_dark);

    let overridden = builtins[0].colors.with_accent_override("#ff7eb6");
    assert_eq!(overridden.accent, "#ff7eb6");
    assert_eq!(overridden.accent_fg, "#111418");
    assert_eq!(overridden.secondary, builtins[0].colors.secondary);
    assert_eq!(overridden.highlight, builtins[0].colors.highlight);

    let inspectable = builtins[0].colors.inspectable_tokens();
    assert_eq!(inspectable.len(), 14);
    assert_eq!(inspectable[0], ("window_bg", "#1d1d20"));
    assert_eq!(inspectable[5], ("popover_bg", "#2e2e32"));
    assert_eq!(inspectable[6], ("accent", "#7ec868"));
    assert_eq!(inspectable[7], ("accent_fg", "#0d140a"));
    assert_eq!(inspectable[8], ("secondary", "#7dc4e4"));
    assert_eq!(inspectable[9], ("secondary_fg", "#0b1620"));
    assert_eq!(inspectable[10], ("highlight", "#f5b971"));
    assert_eq!(inspectable[11], ("highlight_fg", "#201407"));
    assert_eq!(inspectable[12], ("ink_border", "#050505"));
    assert_eq!(inspectable[13], ("shadow", "#050505"));

    let all = builtins[0].colors.all_tokens();
    assert_eq!(all.len(), 18);
    assert_eq!(all[0], ("window_bg", "#1d1d20"));
    assert_eq!(all[17], ("shadow", "#050505"));
}

#[test]
fn resolve_effective_app_theme_honors_follow_system_and_empty_fallback() {
    let eff_sys_dark = resolve_effective_app_theme("boxxy-light", true, true);
    assert_eq!(eff_sys_dark.id, "boxxy-dark");

    let eff_sys_light = resolve_effective_app_theme("boxxy-dark", true, false);
    assert_eq!(eff_sys_light.id, "boxxy-light");

    let eff_explicit = resolve_effective_app_theme("boxxy-light", false, true);
    assert_eq!(eff_explicit.id, "boxxy-light");

    let eff_empty = resolve_effective_app_theme("   ", false, false);
    assert_eq!(eff_empty.id, "boxxy-dark");
}

#[test]
fn parse_minimal_community_theme_derives_defaults() {
    let toml_src = r##"
[meta]
name = "Synthetic Pastel"
author = "tester"
description = "Minimal synthetic test theme"
mode = "light"
tags = ["pastel", "test"]

[colors]
window_bg = "#fff5f8"
window_fg = "#1e1b24"
accent = "#ff7eb6"
secondary = "#7cc6fe"
highlight = "#ffe066"
"##;

    let parsed = parse_community_theme_toml("synthetic-pastel", toml_src)
        .expect("minimal community theme should parse");
    assert_eq!(parsed.id, "synthetic-pastel");
    assert_eq!(parsed.name, "Synthetic Pastel");
    assert_eq!(parsed.author, "tester");
    assert!(!parsed.is_dark);
    assert!(!parsed.is_builtin);
    assert!(!parsed.is_v2_package);
    assert_eq!(parsed.schema_version, 1);
    assert_eq!(parsed.colors.window_bg, "#fff5f8");
    assert_eq!(parsed.colors.sidebar_bg, "#fff5f8");
    assert_eq!(parsed.colors.card_bg, "#fff5f8");
    assert_eq!(parsed.colors.popover_bg, "#fff5f8");
    assert_eq!(parsed.colors.accent, "#ff7eb6");
    assert_eq!(parsed.colors.secondary, "#7cc6fe");
    assert_eq!(parsed.colors.highlight, "#ffe066");
    assert_eq!(parsed.colors.ink_border, "#111418");
}

#[test]
fn parse_explicit_secondary_and_highlight_tokens() {
    let toml_src = r##"
[meta]
name = "Explicit Triad"
author = "tester"
mode = "dark"

[colors]
window_bg = "#1d1d20"
window_fg = "#f2f4f2"
accent = "#7ec868"
secondary = "#91baff"
secondary_fg = "#101828"
highlight = "#f5b971"
highlight_fg = "#20160a"
"##;

    let parsed = parse_community_theme_toml("explicit-triad", toml_src)
        .expect("explicit triad theme should parse");
    assert_eq!(parsed.colors.secondary, "#91baff");
    assert_eq!(parsed.colors.secondary_fg, "#101828");
    assert_eq!(parsed.colors.highlight, "#f5b971");
    assert_eq!(parsed.colors.highlight_fg, "#20160a");
    assert_eq!(
        parsed.colors.preview_dots(),
        ["#1d1d20", "#7ec868", "#91baff", "#f5b971"]
    );
}

#[test]
fn parse_community_theme_rejects_malicious_or_non_opaque_hex() {
    let malicious = r##"
[meta]
name = "Bad Theme"

[colors]
window_bg = "#ffffff; @import url('https://example.com/evil.css');"
window_fg = "#000000"
accent = "#00acc1"
secondary = "#7dc4e4"
highlight = "#f5b971"
"##;
    assert!(parse_community_theme_toml("bad-theme", malicious).is_none());
}

#[test]
fn discover_community_themes_in_tempdir() {
    let dir = tempfile::tempdir().expect("tempdir");
    let valid_toml = r##"
[meta]
name = "Sunset Glow"
author = "synth"
mode = "dark"

[colors]
window_bg = "#1a1423"
window_fg = "#f8f0fb"
accent = "#f77f00"
secondary = "#7aa2f7"
highlight = "#fcbf49"
"##;
    fs::write(dir.path().join("sunset-glow.toml"), valid_toml).unwrap();
    fs::write(dir.path().join("ignored.txt"), "not a toml file").unwrap();

    let themes = discover_community_themes_in(dir.path());
    assert_eq!(themes.len(), 1);
    assert_eq!(themes[0].id, "sunset-glow");
    assert_eq!(themes[0].name, "Sunset Glow");
    assert!(themes[0].is_dark);
}

#[test]
fn themes_v2_package_precedence_custom_overrides_and_diagnostics() {
    let dir = tempfile::tempdir().expect("tempdir");

    let pkg_dir = dir.path().join("nordic-slate");
    fs::create_dir_all(&pkg_dir).unwrap();
    fs::write(
        pkg_dir.join("manifest.toml"),
        r#"
schema_version = 2

[package]
version = "1.2.0"
authors = ["alpha", "beta"]
description = "Cool slate surfaces with glacier cyan."
license = "MIT"
homepage = "https://example.com/nordic-slate"
tags = ["dark", "slate"]

[pairing]
recommended_palette = "Dracula"
"#,
    )
    .unwrap();
    fs::write(
        pkg_dir.join("THEME.toml"),
        r##"
id = "e9b5c624-1f8d-4a37-b54c-3c4d5e6f7a03"
name = "Nordic Slate"
mode = "dark"

[colors]
window_bg = "#1c2026"
window_fg = "#eef2f6"
accent = "#1d4ed8"
secondary = "#7aa2f7"
highlight = "#f5b971"
"##,
    )
    .unwrap();
    // Pre-derivation custom.toml override: bright pink accent must auto-derive dark `#111418` accent_fg!
    fs::write(
        pkg_dir.join("custom.toml"),
        r##"
[colors]
accent = "#ff7eb6"
"##,
    )
    .unwrap();

    // Shadowed legacy v1 file with the same slug
    fs::write(
        dir.path().join("nordic-slate.toml"),
        r##"
[meta]
name = "Old Nordic V1"
mode = "dark"

[colors]
window_bg = "#000000"
window_fg = "#ffffff"
accent = "#111111"
secondary = "#222222"
highlight = "#333333"
"##,
    )
    .unwrap();

    // Standalone legacy v1 file
    fs::write(
        dir.path().join("vintage-paper.toml"),
        r##"
[meta]
name = "Vintage Paper"
mode = "light"

[colors]
window_bg = "#faf6ee"
window_fg = "#1d1a16"
accent = "#b5651d"
secondary = "#5b8e7d"
highlight = "#f4a261"
"##,
    )
    .unwrap();

    let themes = discover_community_themes_in(dir.path());
    assert_eq!(themes.len(), 2);

    let v2 = themes.iter().find(|t| t.id == "nordic-slate").unwrap();
    assert!(v2.is_v2_package);
    assert_eq!(v2.schema_version, 2);
    assert_eq!(
        v2.uuid.as_deref(),
        Some("e9b5c624-1f8d-4a37-b54c-3c4d5e6f7a03")
    );
    assert_eq!(v2.version.as_deref(), Some("1.2.0"));
    assert_eq!(v2.author, "alpha, beta");
    assert_eq!(v2.recommended_palette.as_deref(), Some("Dracula"));
    assert_eq!(v2.colors.accent, "#ff7eb6");
    assert_eq!(v2.colors.accent_fg, "#111418");

    let v1 = themes.iter().find(|t| t.id == "vintage-paper").unwrap();
    assert!(!v1.is_v2_package);
    assert_eq!(v1.schema_version, 1);

    let diags = diagnose_themes_dir(dir.path());
    assert_eq!(diags.len(), 3);
    let v2_diag = diags
        .iter()
        .find(|d| d.slug == "nordic-slate" && !d.is_legacy_v1)
        .unwrap();
    assert!(v2_diag.error.is_none());
    assert!(
        v2_diag.warnings.is_empty(),
        "got warnings: {:?}",
        v2_diag.warnings
    );

    let shadowed_diag = diags
        .iter()
        .find(|d| d.slug == "nordic-slate" && d.is_legacy_v1)
        .unwrap();
    assert!(shadowed_diag.error.is_none());
    assert!(shadowed_diag.warnings[0].contains("shadowed by Themes v2 folder"));

    let legacy_diag = diags
        .iter()
        .find(|d| d.slug == "vintage-paper" && d.is_legacy_v1)
        .unwrap();
    assert!(legacy_diag.error.is_none());
    assert!(legacy_diag.warnings[0].contains("legacy v1"));
}

#[test]
fn validate_theme_package_dir_catches_reserved_slugs_and_duplicate_uuids() {
    let dir = tempfile::tempdir().expect("tempdir");

    let reserved = dir.path().join("boxxy-dark");
    fs::create_dir_all(&reserved).unwrap();
    assert!(validate_theme_package_dir(&reserved).error.is_some());

    let dup_a = dir.path().join("alpha-theme");
    let dup_b = dir.path().join("beta-theme");
    for p in [&dup_a, &dup_b] {
        fs::create_dir_all(p).unwrap();
        fs::write(
            p.join("manifest.toml"),
            "schema_version = 2\n[package]\nversion = \"1.0.0\"\nauthors = [\"tester\"]\ndescription = \"Synthetic\"\nlicense = \"MIT\"\ntags = [\"dark\"]\n",
        )
        .unwrap();
        fs::write(
            p.join("THEME.toml"),
            "id = \"11111111-2222-4333-8444-555555555555\"\nname = \"Dup\"\nmode = \"dark\"\n[colors]\nwindow_bg = \"#1d1d20\"\nwindow_fg = \"#f2f4f2\"\naccent = \"#7ec868\"\nsecondary = \"#7dc4e4\"\nhighlight = \"#f5b971\"\n",
        )
        .unwrap();
    }

    let diags = diagnose_themes_dir(dir.path());
    assert_eq!(
        diags.iter().filter(|d| d.error.is_some()).count(),
        2,
        "reserved slug + duplicate UUID should both report errors: {diags:?}"
    );
}

#[test]
fn remove_community_theme_handles_v2_dirs_legacy_toml_reserved_and_symlinks() {
    let tmp = tempfile::tempdir().unwrap();
    let themes_dir = tmp.path().join("themes");
    fs::create_dir_all(&themes_dir).unwrap();

    // Reject unsafe and reserved slugs
    assert!(remove_community_theme_in(&themes_dir, "").is_err());
    assert!(remove_community_theme_in(&themes_dir, ".hidden").is_err());
    assert!(remove_community_theme_in(&themes_dir, "../escape").is_err());
    assert!(remove_community_theme_in(&themes_dir, "boxxy-dark").is_err());
    assert!(remove_community_theme_in(&themes_dir, "boxxy-light").is_err());

    // Missing slug is a no-op
    remove_community_theme_in(&themes_dir, "nonexistent-theme").unwrap();

    // V2 theme directory
    let v2_dir = themes_dir.join("synth-dusk");
    fs::create_dir_all(&v2_dir).unwrap();
    fs::write(v2_dir.join("THEME.toml"), "[colors]\n").unwrap();
    remove_community_theme_in(&themes_dir, "synth-dusk").unwrap();
    assert!(!v2_dir.exists());

    // Legacy v1 flat .toml file
    let v1_file = themes_dir.join("pastel-mint.toml");
    fs::write(&v1_file, "[colors]\n").unwrap();
    remove_community_theme_in(&themes_dir, "pastel-mint").unwrap();
    assert!(!v1_file.exists());

    // Symlinked theme directory is unlinked without deleting target contents
    #[cfg(unix)]
    {
        let external_dir = tmp.path().join("external-theme");
        fs::create_dir_all(&external_dir).unwrap();
        fs::write(external_dir.join("THEME.toml"), "[colors]\n").unwrap();
        let linked = themes_dir.join("linked-theme");
        std::os::unix::fs::symlink(&external_dir, &linked).unwrap();

        remove_community_theme_in(&themes_dir, "linked-theme").unwrap();
        assert!(!linked.exists());
        assert!(external_dir.join("THEME.toml").is_file());
    }
}

/// Writes a theme package. `extra` goes to the end of `THEME.toml`.
fn write_package(dir: &std::path::Path, slug: &str, mode: &str, partner: &str, extra: &str) {
    let (bg, fg) = match mode {
        "dark" => ("#1c2026", "#eef2f6"),
        _ => ("#fff5f8", "#1e1b24"),
    };
    let pkg = dir.join(slug);
    fs::create_dir_all(&pkg).unwrap();
    fs::write(
        pkg.join("manifest.toml"),
        format!(
            "schema_version = 2\n[package]\nversion = \"1.0.0\"\nauthors = [\"a\"]\ndescription = \"d\"\nlicense = \"MIT\"\n[pairing]\npartner_theme = \"{partner}\"\n"
        ),
    )
    .unwrap();
    fs::write(
        pkg.join("THEME.toml"),
        format!(
            "name = \"{slug}\"\nmode = \"{mode}\"\n[colors]\nwindow_bg = \"{bg}\"\nwindow_fg = \"{fg}\"\naccent = \"#38bdf8\"\nsecondary = \"#a78bfa\"\nhighlight = \"#fbbf24\"\n{extra}"
        ),
    )
    .unwrap();
}

#[test]
fn follow_system_uses_a_theme_and_its_partner_when_both_are_there() {
    let dir = tempfile::tempdir().unwrap();
    write_package(dir.path(), "slate-dark", "dark", "slate-light", "");
    write_package(dir.path(), "slate-light", "light", "slate-dark", "");
    write_package(dir.path(), "lonely", "dark", "missing", "");
    write_package(dir.path(), "confused", "dark", "slate-dark", "");
    let themes = discover_community_themes_in(dir.path());
    let follow = |id, dark| effective_app_theme_id_in(id, true, dark, &themes).to_string();

    for chosen in ["slate-dark", "slate-light"] {
        assert_eq!(follow(chosen, true), "slate-dark");
        assert_eq!(follow(chosen, false), "slate-light");
    }
    // Without a partner in the other mode, Boxxy's own themes follow the system.
    for chosen in ["lonely", "confused", "boxxy-light", ""] {
        assert_eq!(follow(chosen, true), "boxxy-dark");
        assert_eq!(follow(chosen, false), "boxxy-light");
    }
    let chosen = effective_app_theme_id_in("slate-light", false, true, &themes);
    assert_eq!(chosen, "slate-light");
}

#[test]
fn status_colors_are_optional_validated_and_overridable() {
    let dir = tempfile::tempdir().unwrap();
    let status = "[status]\ndanger = \"#AA0000\"\nsuccess = \"#00aa00\"\n";
    write_package(dir.path(), "slate", "dark", "slate", status);
    let pkg = dir.path().join("slate");
    fs::write(pkg.join("custom.toml"), "[status]\nsuccess = \"#11bb11\"\n").unwrap();
    let theme = load_theme_package_dir(&pkg, "slate").unwrap();
    assert_eq!(
        theme.status,
        ThemeStatusColors {
            danger: Some("#aa0000".to_string()),
            warning: None,
            success: Some("#11bb11".to_string()),
        }
    );
    let report = validate_theme_package_dir(&pkg);
    assert_eq!(report.error, None);
    assert!(report.warnings.iter().any(|w| w.contains("partner_theme")));

    let bad = "[status]\ndanger = \"red\"\nalarm = \"#ffffff\"\n";
    write_package(dir.path(), "bad", "dark", "slate", bad);
    let report = validate_theme_package_dir(&dir.path().join("bad"));
    assert!(report.error.is_some_and(|e| e.contains("[status].danger")));
}

#[test]
fn style_is_optional_overridable_and_checked() {
    let dir = tempfile::tempdir().unwrap();
    write_package(dir.path(), "slate", "dark", "slate", "");
    let pkg = dir.path().join("slate");
    let style = || load_theme_package_dir(&pkg, "slate").unwrap().style;
    assert_eq!(style(), ThemeStyle::Tactile);

    fs::write(pkg.join("custom.toml"), "style = \"soft\"\n").unwrap();
    assert_eq!(style(), ThemeStyle::Soft);

    fs::write(pkg.join("custom.toml"), "style = \"glass\"\n").unwrap();
    assert_eq!(style(), ThemeStyle::Tactile);
    let report = validate_theme_package_dir(&pkg);
    assert_eq!(report.error, None);
    assert!(report.warnings.iter().any(|w| w.contains("'glass'")));
}
