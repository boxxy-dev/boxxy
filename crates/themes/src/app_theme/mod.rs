#[cfg(feature = "ui")]
pub mod cascade;
pub mod colors;
pub mod community;
pub mod manifest;
pub mod oklch;

#[cfg(feature = "ui")]
pub use cascade::{active_mention_colors, apply_app_theme};
pub use colors::{
    ACCENT_PRESETS, ADWAITA_DARK_HIGHLIGHT, ADWAITA_DARK_HIGHLIGHT_FG, ADWAITA_DARK_SECONDARY,
    ADWAITA_DARK_SECONDARY_FG, ADWAITA_DARK_WINDOW_BG, ADWAITA_LIGHT_HIGHLIGHT,
    ADWAITA_LIGHT_HIGHLIGHT_FG, ADWAITA_LIGHT_SECONDARY, ADWAITA_LIGHT_SECONDARY_FG,
    ADWAITA_LIGHT_WINDOW_BG, AppThemeColors, AppThemeDefinition, adwaita_extra_colors,
    adwaita_readable_secondary_and_highlight, builtin_app_themes, generate_accent_override_css,
    generate_adwaita_tokens_css,
};
pub use community::{
    diagnose_themes_dir, discover_community_themes, discover_community_themes_in,
    ensure_app_themes_dir, get_app_themes_dir, invalidate_community_theme_cache,
    parse_community_theme_toml, remove_community_theme, remove_community_theme_in,
    resolve_app_theme,
};
pub use manifest::{
    CUSTOM_THEME_OVERRIDES_FILE, RESERVED_THEME_SLUGS, RawThemeColorsToml,
    THEME_SCHEMA_VERSION_V2, ThemeCustomOverrides, ThemeDirDiagnostic, ThemeDocToml,
    ThemeManifest, ThemePackageMeta, ThemePairingMeta, is_reserved_theme_slug, is_valid_semver,
    is_valid_theme_slug, load_theme_package_dir, parse_uuid_v4, validate_theme_package_dir,
    validate_theme_relative_path,
};
pub use oklch::{
    Oklch, contrast_fg_for_hex, hex_to_oklch, is_hex_dark, oklch_to_hex,
    readable_color_on_surface, relative_luminance_hex, sanitize_hex_color,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::path::Path;

    #[test]
    fn test_sanitize_hex_color_valid_and_invalid() {
        assert_eq!(sanitize_hex_color("#00ACC1"), Some("#00acc1".to_string()));
        assert_eq!(sanitize_hex_color(" #ff7eb6 "), Some("#ff7eb6".to_string()));
        // Opaque 8-digit hex normalizes cleanly to 6-digit #rrggbb
        assert_eq!(
            sanitize_hex_color("#112233ff"),
            Some("#112233".to_string())
        );

        // Non-opaque 8-digit hex is rejected so surfaces can never turn invisible
        assert_eq!(sanitize_hex_color("#11223300"), None);
        assert_eq!(sanitize_hex_color("#11223380"), None);

        // Reject CSS injection attempts or malformed hex strings
        assert_eq!(sanitize_hex_color("red; } * { padding: 999px"), None);
        assert_eq!(sanitize_hex_color("#12345"), None);
        assert_eq!(sanitize_hex_color("#12345g"), None);
        assert_eq!(sanitize_hex_color("00acc1"), None);
    }

    #[test]
    fn test_wcag_contrast_fg_selection() {
        // Dark fills receive crisp white foreground
        assert_eq!(contrast_fg_for_hex("#1d1d20"), "#ffffff");
        assert_eq!(contrast_fg_for_hex("#1d4ed8"), "#ffffff");
        assert_eq!(contrast_fg_for_hex("#e63946"), "#ffffff");

        // Vibrant mid/bright fills receive high-contrast dark ink
        assert_eq!(contrast_fg_for_hex("#00acc1"), "#111418");
        assert_eq!(contrast_fg_for_hex("#7ec868"), "#111418");
        assert_eq!(contrast_fg_for_hex("#ffe066"), "#111418");
        assert_eq!(contrast_fg_for_hex("#ff7eb6"), "#111418");
    }

    #[test]
    fn test_oklch_roundtrip() {
        let orig = "#7ec868";
        let lch = hex_to_oklch(orig).expect("valid hex");
        let roundtripped = oklch_to_hex(lch);
        assert_eq!(roundtripped, orig);
    }

    #[test]
    fn test_readable_color_on_surface_clamps_light_and_dark() {
        // Pale yellow on a white card must darken to remain readable as standalone text
        let clamped_light = readable_color_on_surface("#ffe066", false);
        let l_light = hex_to_oklch(&clamped_light).unwrap().l;
        assert!(
            l_light <= 0.53,
            "expected L <= 0.53 on light card, got {l_light}"
        );

        // Deep cobalt blue on a dark card must lighten to remain readable as standalone text
        let clamped_dark = readable_color_on_surface("#1d4ed8", true);
        let l_dark = hex_to_oklch(&clamped_dark).unwrap().l;
        assert!(
            l_dark >= 0.73,
            "expected L >= 0.73 on dark card, got {l_dark}"
        );
    }

    #[test]
    fn test_parse_minimal_community_theme_derives_defaults() {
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
    fn test_parse_explicit_secondary_and_highlight_tokens() {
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

        let css = parsed.colors.to_gtk_css(true);
        assert!(css.contains("@define-color boxxy_secondary_bg_color #91baff;"));
        assert!(css.contains("@define-color boxxy_secondary_fg_color #101828;"));
        assert!(css.contains("@define-color boxxy_highlight_bg_color #f5b971;"));
        assert!(css.contains("@define-color boxxy_highlight_fg_color #20160a;"));
        assert!(
            css.contains("@define-color boxxy_search_match_bg alpha(@boxxy_highlight_bg_color, 0.32);")
        );
    }

    #[test]
    fn test_parse_community_theme_rejects_css_injection() {
        let malicious = r##"
[meta]
name = "Bad Theme"

[colors]
window_bg = "#ffffff; @import url('https://example.com/evil.css');"
window_fg = "#000000"
accent = "#00acc1"
"##;
        assert!(parse_community_theme_toml("bad-theme", malicious).is_none());
    }

    #[test]
    fn test_discover_community_themes_in_tempdir() {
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
    fn test_themes_v2_package_precedence_custom_overrides_and_diagnostics() {
        let dir = tempfile::tempdir().expect("tempdir");

        // 1. Valid Themes v2 package (`nordic-slate/`) + shadowed legacy v1 (`nordic-slate.toml`)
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
        // custom.toml accent override took precedence AND derived `#111418` contrast fg instead of `#ffffff`
        assert_eq!(v2.colors.accent, "#ff7eb6");
        assert_eq!(v2.colors.accent_fg, "#111418");

        let v1 = themes.iter().find(|t| t.id == "vintage-paper").unwrap();
        assert!(!v1.is_v2_package);
        assert_eq!(v1.schema_version, 1);

        // Verify `+doctor` diagnostics report v2 cleanly while warning on shadowed + standalone v1 files
        let diags = diagnose_themes_dir(dir.path());
        assert_eq!(diags.len(), 3);
        let v2_diag = diags
            .iter()
            .find(|d| d.slug == "nordic-slate" && !d.is_legacy_v1)
            .unwrap();
        assert!(v2_diag.error.is_none());
        assert!(v2_diag.warnings.is_empty(), "got warnings: {:?}", v2_diag.warnings);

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
    fn test_validate_theme_package_dir_catches_reserved_slugs_bad_hex_and_duplicate_uuids() {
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
    fn test_adwaita_tokens_css_preserves_system_accent_and_clamps_contrast() {
        for (is_dark, expected_hi) in [
            (true, ADWAITA_DARK_HIGHLIGHT),
            (false, ADWAITA_LIGHT_HIGHLIGHT),
        ] {
            let css = generate_adwaita_tokens_css(is_dark);
            assert!(css.contains(&format!(
                "@define-color boxxy_secondary_bg_color {ADWAITA_DARK_SECONDARY};"
            )));
            assert!(css.contains(&format!(
                "@define-color boxxy_highlight_bg_color {expected_hi};"
            )));
            assert!(css.contains(
                "@define-color boxxy_search_match_bg alpha(@boxxy_highlight_bg_color, 0.32);"
            ));
            // Must never override native OS accent or Adwaita surface variables
            assert!(!css.contains("accent_color"));
            assert!(!css.contains("accent_bg_color"));
            assert!(!css.contains("window_bg_color"));
            assert!(!css.contains("card_bg_color"));

            let (sec_readable, hi_readable) = adwaita_readable_secondary_and_highlight(is_dark);
            let l_sec = hex_to_oklch(&sec_readable).unwrap().l;
            let l_hi = hex_to_oklch(&hi_readable).unwrap().l;
            if is_dark {
                assert!(
                    l_sec >= 0.73,
                    "expected dark secondary L >= 0.73, got {l_sec}"
                );
                assert!(
                    l_hi >= 0.73,
                    "expected dark highlight L >= 0.73, got {l_hi}"
                );
            } else {
                assert!(
                    l_sec <= 0.53,
                    "expected light secondary L <= 0.53, got {l_sec}"
                );
                assert!(
                    l_hi <= 0.53,
                    "expected light highlight L <= 0.53, got {l_hi}"
                );
            }
        }
    }

    #[test]
    fn test_accent_override_css_generation() {
        let css = generate_accent_override_css("#00acc1").expect("valid hex");
        assert!(css.contains("@define-color accent_color #00acc1;"));
        assert!(css.contains("@define-color accent_bg_color #00acc1;"));
        assert!(css.contains("@define-color accent_fg_color #111418;"));
        // Accent override must NOT overwrite secondary or highlight tokens
        assert!(!css.contains("boxxy_secondary"));
        assert!(!css.contains("boxxy_highlight"));
    }

    #[test]
    fn test_boxxy_skeleton_imports_all_exist_and_registered() {
        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let themes_dir = repo_root.join("resources/themes");
        let skeleton_path = themes_dir.join("boxxy_skeleton.css");
        let skeleton_src =
            fs::read_to_string(&skeleton_path).expect("resources/themes/boxxy_skeleton.css exists");

        let mut imported_paths = Vec::new();
        for line in skeleton_src.lines() {
            let trimmed = line.trim();
            if let Some(rest) = trimmed.strip_prefix("@import \"")
                && let Some(rel_path) = rest.strip_suffix("\";")
            {
                imported_paths.push(rel_path.to_string());
            }
        }

        assert!(
            !imported_paths.is_empty(),
            "boxxy_skeleton.css must declare @import modules"
        );

        let gresource_xml = fs::read_to_string(repo_root.join("resources/resources.gresource.xml"))
            .expect("resources/resources.gresource.xml exists");

        for rel in &imported_paths {
            let module_path = themes_dir.join(rel);
            let content = fs::read_to_string(&module_path).unwrap_or_else(|_| {
                panic!("imported CSS module must exist: {}", module_path.display())
            });
            assert!(
                !content.trim().is_empty(),
                "imported CSS module must not be empty: {}",
                module_path.display()
            );
            let expected_alias = format!("alias=\"themes/{rel}\"");
            assert!(
                gresource_xml.contains(&expected_alias),
                "resources.gresource.xml must register imported module: {expected_alias}"
            );
        }
    }

    #[cfg(feature = "ui")]
    #[test]
    fn test_gtk_css_provider_parses_style_skeleton_and_tokens_without_errors() {
        use gtk::prelude::*;
        use gtk4 as gtk;
        use std::cell::RefCell;

        if gtk::init().is_err() {
            return;
        }

        let repo_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let style_path = repo_root.join("resources/style.css");
        let skeleton_path = repo_root.join("resources/themes/boxxy_skeleton.css");

        let errors: std::rc::Rc<RefCell<Vec<String>>> = std::rc::Rc::new(RefCell::new(Vec::new()));

        for css_path in [&style_path, &skeleton_path] {
            let provider = gtk::CssProvider::new();
            let err_sink = errors.clone();
            provider.connect_parsing_error(move |_prov, section, err| {
                let file_name = section
                    .file()
                    .and_then(|f| f.path())
                    .map(|p| p.display().to_string())
                    .unwrap_or_else(|| "<inline>".to_string());
                let line = section.start_location().lines() + 1;
                err_sink
                    .borrow_mut()
                    .push(format!("{file_name}:{line}: {err}"));
            });
            provider.load_from_path(css_path);
        }

        // Also validate generated Layer 3 token blocks for built-in and a synthetic community theme
        let mut all_themes = builtin_app_themes();
        all_themes.push(
            parse_community_theme_toml(
                "synthetic-light",
                r##"
[meta]
name = "Synthetic Light"
author = "tester"
mode = "light"

[colors]
window_bg = "#fafafa"
window_fg = "#1e1e1e"
accent = "#e63946"
secondary = "#1d4ed8"
highlight = "#f4b400"
"##,
            )
            .expect("synthetic community theme must be valid"),
        );

        for theme in all_themes {
            let provider = gtk::CssProvider::new();
            let err_sink = errors.clone();
            let id = theme.id.clone();
            provider.connect_parsing_error(move |_prov, section, err| {
                let line = section.start_location().lines() + 1;
                err_sink
                    .borrow_mut()
                    .push(format!("tokens({id}):{line}: {err}"));
            });
            provider.load_from_string(&theme.colors.to_gtk_css(theme.is_dark));
        }

        for (label, is_dark) in [("adwaita-dark", true), ("adwaita-light", false)] {
            let provider = gtk::CssProvider::new();
            let err_sink = errors.clone();
            provider.connect_parsing_error(move |_prov, section, err| {
                let line = section.start_location().lines() + 1;
                err_sink
                    .borrow_mut()
                    .push(format!("tokens({label}):{line}: {err}"));
            });
            provider.load_from_string(&generate_adwaita_tokens_css(is_dark));
        }

        let collected = errors.borrow();
        assert!(
            collected.is_empty(),
            "GTK CSS parser reported errors:\n{}",
            collected.join("\n")
        );
    }

    #[cfg(feature = "ui")]
    #[test]
    fn test_adw_viewswitcher_buttons_match_flat_toggle_contract() {
        use gtk::prelude::*;
        use gtk4 as gtk;

        if libadwaita::init().is_err() {
            return;
        }

        let stack = libadwaita::ViewStack::new();
        stack.add_titled(
            &gtk::Box::new(gtk::Orientation::Vertical, 0),
            Some("first"),
            "First",
        );
        stack.add_titled(
            &gtk::Box::new(gtk::Orientation::Vertical, 0),
            Some("second"),
            "Second",
        );

        let switcher = libadwaita::ViewSwitcher::builder()
            .stack(&stack)
            .policy(libadwaita::ViewSwitcherPolicy::Narrow)
            .build();

        assert_eq!(switcher.css_name().as_str(), "viewswitcher");

        let mut button_count = 0;
        let mut child = switcher.first_child();
        while let Some(widget) = child {
            if widget.css_name().as_str() == "button" {
                button_count += 1;
                assert!(
                    widget.has_css_class("flat") && widget.has_css_class("toggle"),
                    "AdwViewSwitcher child button must carry .flat.toggle for sidebar.css specificity"
                );
            }
            child = widget.next_sibling();
        }
        assert_eq!(
            button_count, 2,
            "expected 2 direct child buttons in ViewSwitcher"
        );
    }

    #[cfg(feature = "ui")]
    #[test]
    fn test_adw_toggle_group_nodes_match_inputs_css_contract() {
        use gtk4::prelude::*;

        if libadwaita::init().is_err() {
            return;
        }

        let group = libadwaita::ToggleGroup::new();
        for (name, label) in [
            ("always", "Always"),
            ("split_panes_only", "Split Panes"),
            ("never", "Never"),
        ] {
            let toggle = libadwaita::Toggle::new();
            toggle.set_name(Some(name));
            toggle.set_label(Some(label));
            group.add(toggle);
        }
        group.set_active_name(Some("split_panes_only"));

        assert_eq!(group.css_name().as_str(), "toggle-group");
        assert_eq!(group.active_name().as_deref(), Some("split_panes_only"));

        let mut toggle_count = 0;
        let mut child = group.first_child();
        while let Some(widget) = child {
            if widget.css_name().as_str() == "toggle" {
                toggle_count += 1;
            }
            child = widget.next_sibling();
        }
        assert_eq!(
            toggle_count, 3,
            "expected 3 direct toggle children in AdwToggleGroup"
        );
    }
}
