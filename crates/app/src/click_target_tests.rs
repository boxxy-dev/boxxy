use rune::{A11yAuditRule, Env};

use super::{AppScene, build_app};

/// Controls below 24 x 24 pt that stay so.
fn may_be_small(role: &str, key: &str) -> bool {
    // Clicks around a text field reach it, and sliders are wide.
    role.ends_with("text-input")
        || role == "slider"
        // Rows with so little space between them that the next one would lose clicks.
        || (key.starts_with("sb-models-") && key.ends_with("-row"))
        || key.starts_with("sb-rule-")
        || (key.starts_with("claw-row-") && key.ends_with("-trace"))
        // Only in the widget gallery, and Rune's own.
        || key.starts_with("gal-dot-")
        || key == "playground-open"
}

#[test]
fn small_controls_are_easy_to_click() {
    let mut small = Vec::new();
    for scene in [
        AppScene::Live,
        AppScene::SplitTree,
        AppScene::ContextMenu,
        AppScene::WindowShell,
        AppScene::TabMenu,
        AppScene::TabOverview,
        AppScene::CloseDialog,
        AppScene::UpdateDialog,
        AppScene::BackgroundShells,
        AppScene::ViewerSplit,
        AppScene::ViewerCompact,
        AppScene::ClawPicker,
        AppScene::ClawOverlay,
        AppScene::ClawUi,
        AppScene::CommandPalette { dark: true },
        AppScene::ModelSelector,
        AppScene::Preferences,
        AppScene::PreferencesThemes,
        AppScene::StoreCharacters,
        AppScene::StoreThemes,
        AppScene::StoreSkills,
        AppScene::StoreUpdates,
        AppScene::WelcomeDialog,
        AppScene::WhatsNewDialog,
        AppScene::BoxxyNewsDialog,
        AppScene::ToastRegion,
    ] {
        let mut rt = build_app(None).headless_runtime((1200.0, 900.0), Env::new(true, 1.0));
        rt.update(move |s, _| s.scene = scene);
        for _ in 0..40 {
            rt.frame(0.016);
        }
        for issue in rt.a11y_audit() {
            let key = issue.key.as_deref().unwrap_or_default();
            if issue.rule == A11yAuditRule::SmallTarget && !may_be_small(&issue.role, key) {
                small.push(format!("{scene:?}: {key}: {}", issue.detail));
            }
        }
    }
    assert!(small.is_empty(), "{}", small.join("\n"));
}
