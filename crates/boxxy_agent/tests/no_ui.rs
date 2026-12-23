use std::process::Command;

const FORBIDDEN: &[&str] = &[
    "naga",
    "gtk4",
    "libadwaita",
    "boxxy-themes",
    "boxxy-gpa",
    "boxxy-core-widgets",
    "boxxy-shaders",
    "boxxy-preferences",
    "boxxy-model-selection",
    "boxxy-viewer",
    "boxxy-terminal",
    "boxxy-window",
];

fn is_ui_crate(name: &str) -> bool {
    name == "rune" || name.starts_with("rune-") || FORBIDDEN.contains(&name)
}

#[test]
fn the_agent_depends_on_no_ui_crate() {
    let output = Command::new(env!("CARGO"))
        .args(["tree", "--locked", "--offline", "-p", "boxxy-agent"])
        .args(["-e", "normal", "--prefix", "none"])
        .current_dir(env!("CARGO_MANIFEST_DIR"))
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "cargo tree failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );

    // Only the first word is the crate: the path after it can contain "rune" too.
    let tree = String::from_utf8(output.stdout).unwrap();
    let mut crates: Vec<&str> = tree
        .lines()
        .filter_map(|line| line.split_whitespace().next())
        .collect();
    crates.sort_unstable();
    crates.dedup();
    assert!(crates.contains(&"boxxy-agent") && crates.contains(&"boxxy-settings"));

    let ui: Vec<&str> = crates.into_iter().filter(|c| is_ui_crate(c)).collect();
    assert!(
        ui.is_empty(),
        "boxxy-agent now depends on {ui:?}. See \"No UI in the Agent\" in \
         crates/boxxy_agent/AGENTS.md; `cargo tree -p boxxy-agent -i <crate>` shows where it \
         comes from."
    );
}
