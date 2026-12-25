//! Finds drawing code that ignores the styles, or decides itself what one looks like. It would look right in one style
//! and wrong in the other, without any error.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

struct Rule {
    /// Code without spaces and line breaks. `#` stands for a digit.
    pattern: &'static str,
    advice: &'static str,
    /// Files that may contain it, with how often.
    allowed: &'static [(&'static str, usize)],
}

const RULES: &[Rule] = &[
    Rule {
        pattern: ".border(#",
        advice: "use `tok.border_width` or `tok.thin_border` with `control_border`, `panel_border` \
                 or `field_border()`; a thin line in a color of its own may be allowed",
        allowed: &[
            ("app/src/main.rs", 1),
            ("boxxy_bookmarks/src/editor.rs", 1),
            ("boxxy_claw_ui/src/sidebar/mod.rs", 1),
            ("boxxy_claw_ui/src/timeline/rows.rs", 2),
            ("boxxy_claw_ui/src/timeline/user_row.rs", 1),
            ("boxxy_claw_widget/src/btw/view.rs", 1),
            ("boxxy_claw_widget/src/character_picker.rs", 1),
            ("boxxy_claw_widget/src/proposal/view.rs", 1),
            ("boxxy_store/src/ui/parts.rs", 2),
            ("boxxy_store/src/ui/updates.rs", 2),
            ("core_widgets/src/avatar_crop.rs", 3),
            ("core_widgets/src/tactile.rs", 1),
            ("model_selection/src/ui/dialog_view.rs", 4),
            ("model_selection/src/ui/dialog_widgets.rs", 1),
            ("preferences/src/ui/controls.rs", 1),
            ("preferences/src/ui/pages_shortcuts.rs", 2),
            ("preferences/src/ui/shortcut_recorder_view.rs", 2),
            ("terminal/src/pane/view.rs", 2),
            ("terminal/src/preview.rs", 1),
            ("window/src/shell_view.rs", 1),
            ("window/src/tab_bar.rs", 1),
            ("window/src/tab_menu.rs", 1),
            ("window/src/whats_new_view.rs", 1),
            ("window/src/widgets/sidebar_colors.rs", 3),
            ("window/src/widgets/tab_overview.rs", 1),
        ],
    },
    Rule {
        pattern: "BOXXY_BORDER_WIDTH",
        advice: "use `tok.border_width`",
        allowed: &[],
    },
    Rule {
        pattern: "hard_shadow(",
        advice: "use a `tok.shadow_*` or `tok.lift(x, y)`",
        allowed: &[],
    },
    Rule {
        pattern: "press_offset(#",
        advice: "use `tok.press_shift`",
        allowed: &[],
    },
    Rule {
        pattern: "control_border.alpha(",
        advice: "it is transparent in Soft, and `alpha` would make it visible",
        allowed: &[],
    },
    Rule {
        pattern: "panel_border.alpha(",
        advice: "it is transparent in Soft, and `alpha` would make it visible",
        allowed: &[],
    },
    Rule {
        pattern: "hover_fill(tok.accent)",
        advice: "use `tok.menu_hover` or `tok.hover_on(fill, fg)`",
        allowed: &[("core_widgets/src/dropdown.rs", 1)],
    },
    Rule {
        pattern: "press_fill(tok.accent)",
        advice: "use `tok.surface_press` or `tok.press_on(fill, fg)`",
        allowed: &[("core_widgets/src/dropdown.rs", 1)],
    },
    Rule {
        pattern: "group_color(tok.accent_fg)",
        advice: "use `tok.hover_fg`",
        allowed: &[("core_widgets/src/avatar.rs", 1)],
    },
    Rule {
        pattern: "focused{tok.accent}else{tok.ink_border}",
        advice: "use `tok.field_border(focused)` with `tok.field(fill, below)`",
        allowed: &[],
    },
    Rule {
        pattern: "tok.style",
        advice: "ask for what differs, like `tok.bare_header_buttons()`, and decide it in \
                 `themes/src/style_tokens.rs`",
        // Marks the style in use among all of them.
        allowed: &[("window/src/welcome_style.rs", 1)],
    },
    Rule {
        pattern: "==ThemeStyle::",
        advice: "decide what a style looks like in `themes/src/style_tokens.rs`",
        allowed: &[],
    },
    Rule {
        pattern: ".fill(tok.popover_bg)",
        advice: "use `.surface(&tok, Surface::Popup)` or another `Surface`",
        allowed: &[],
    },
    Rule {
        pattern: ".fill(tok.window_bg).border(tok.border_width",
        advice: "use `.surface(&tok, Surface::DialogFrame)` for a dialog; in Glass it would appear \
                 without its zoom",
        allowed: &[("boxxy_store/src/ui/character_detail.rs", 1)],
    },
    Rule {
        pattern: ".fill(tok.headerbar_bg)",
        advice: "use `.surface(&tok, Surface::Header)`",
        allowed: &[],
    },
    Rule {
        pattern: ".fill(tok.sidebar_bg)",
        advice: "use `.surface(&tok, Surface::Sidebar)`; the color alone is fine for parts of a card",
        allowed: &[
            ("viewer/src/view/diff/header.rs", 1),
            ("viewer/src/view/gallery.rs", 1),
            ("viewer/src/view/mermaid.rs", 1),
            ("viewer/src/view/processes.rs", 1),
            ("viewer/src/view/table.rs", 1),
        ],
    },
];

/// The styles themselves, Spotlight's glass look, and the terminal engine.
const SKIPPED_CRATES: &[&str] = &["themes", "spotlight", "boxxy_vte", "scenario_runner"];

fn count(code: &str, pattern: &str) -> usize {
    match pattern.strip_suffix('#') {
        Some(start) => code
            .match_indices(start)
            .filter(|(at, _)| code[at + start.len()..].starts_with(|c: char| c.is_ascii_digit()))
            .count(),
        None => code.matches(pattern).count(),
    }
}

/// `source` without line comments, spaces and line breaks, so that formatting doesn't matter.
fn squeeze(source: &str) -> String {
    source
        .lines()
        .map(|line| line.split("//").next().unwrap_or_default())
        .flat_map(str::chars)
        .filter(|c| !c.is_whitespace())
        .collect()
}

fn read_sources(dir: &Path, root: &Path, out: &mut BTreeMap<String, String>) {
    for entry in fs::read_dir(dir).expect("source directory") {
        let path = entry.expect("directory entry").path();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if path.is_dir() {
            if name != "tests" {
                read_sources(&path, root, out);
            }
        } else if name.ends_with(".rs") && !name.ends_with("tests.rs") {
            let source = fs::read_to_string(&path).expect("source file");
            let relative = path.strip_prefix(root).expect("path in crates");
            out.insert(relative.display().to_string(), squeeze(&source));
        }
    }
}

#[test]
fn ui_code_draws_with_the_style_tokens() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates");
    let mut sources = BTreeMap::new();
    for entry in fs::read_dir(root).expect("crates") {
        let dir = entry.expect("crate").path();
        let name = dir.file_name().unwrap_or_default().to_string_lossy();
        if !SKIPPED_CRATES.contains(&&*name) && dir.join("src").is_dir() {
            read_sources(&dir.join("src"), root, &mut sources);
        }
    }
    assert!(sources.len() > 100, "found only {} files", sources.len());

    let mut problems = Vec::new();
    for rule in RULES {
        for (file, _) in rule.allowed {
            if !sources.contains_key(*file) {
                problems.push(format!("{file} is allowed `{}` but is gone", rule.pattern));
            }
        }
        for (file, code) in &sources {
            let found = count(code, rule.pattern);
            let allowed = rule
                .allowed
                .iter()
                .find(|(name, _)| name == file)
                .map_or(0, |(_, n)| *n);
            if found > allowed {
                problems.push(format!(
                    "{file}: `{}` {found} times, {allowed} allowed: {}",
                    rule.pattern, rule.advice
                ));
            } else if found < allowed {
                problems.push(format!(
                    "{file}: `{}` only {found} times now, so lower the allowed {allowed}",
                    rule.pattern
                ));
            }
        }
    }
    assert!(
        problems.is_empty(),
        "Look at the screen in every style (`BOXXY_STYLE=soft`, `glass`), then fix these or change \
         `allowed`:\n{}",
        problems.join("\n")
    );
}

#[test]
fn patterns_match_whatever_the_formatting() {
    let code = squeeze("el()\n  .border(\n    1.5, // thin\n    ink,\n  )\n  .border(tok.w, ink)");
    assert_eq!(count(&code, ".border(#"), 1);
    assert_eq!(count(&code, "tok.w"), 1);
}
