//! What the rules of a project allow, and where.

use super::*;
use std::path::{Path, PathBuf};

/// A project with a folder next to it.
pub(super) struct World {
    _tmp: tempfile::TempDir,
    pub(super) root: PathBuf,
    pub(super) project: PathBuf,
}

impl World {
    pub(super) fn new() -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let world = Self {
            project: root.join("project"),
            _tmp: tmp,
            root,
        };
        for dir in [
            "project/.git/hooks",
            "project/crates/app",
            "project/tests",
            "project/scripts",
            "project/vendor/other/.git",
            "outside/.git",
        ] {
            std::fs::create_dir_all(world.root.join(dir)).unwrap();
        }
        for file in [
            "project/scripts/check.sh",
            "project/scripts/deploy.sh",
            "project/vendor/other/check.sh",
            "project/tests/test_app.py",
            "outside/check.sh",
        ] {
            std::fs::write(world.root.join(file), "").unwrap();
        }
        world
    }

    pub(super) fn allowing(&self, rules: &[&str]) -> Settings {
        let mut settings = Settings::default();
        for rule in rules {
            settings
                .allow_command(self.project.to_str().unwrap(), rule)
                .unwrap();
        }
        settings
    }
}

pub(super) fn ask(settings: &Settings, command: &str, cwd: &Path, place: Place) -> Decision {
    let request = CommandRequest {
        command,
        cwd: cwd.to_str().unwrap(),
        cwd_is_known: true,
        place,
        vibe: false,
    };
    decide_command(settings, request)
}

const BY_RULE: Decision = Decision::Allow(Reason::ProjectRule);

#[test]
fn a_command_suggests_its_rule() {
    let world = World::new();
    let nothing = Settings::default();
    for (command, rule) in [
        ("cargo test --workspace foo", "cargo test"),
        ("cargo test -p app --locked -- --nocapture", "cargo test"),
        ("cargo clippy --all-targets -- -D warnings", "cargo clippy"),
        ("cargo fmt --check", "cargo fmt"),
        ("cargo nextest run -E 'test(a)'", "cargo nextest run"),
        ("RUST_BACKTRACE=1 cargo test", "cargo test"),
        ("cargo test 2>&1 | tail -n 40", "cargo test"),
        ("cd crates/app && cargo test", "cargo test"),
        ("git status && cargo build", "cargo build"),
        ("npm run build", "npm run build"),
        ("npm run test:unit -- --run", "npm run test:unit"),
        ("npm test", "npm test"),
        ("pnpm run lint", "pnpm run lint"),
        ("pytest tests/x.py", "pytest"),
        ("pytest -xvs -k 'a and not b' tests/test_*.py", "pytest"),
        ("python3 -m pytest -q", "python3 -m pytest"),
        ("go test -race -run TestA ./...", "go test"),
        ("make -j8 check", "make check"),
        ("make", "make"),
        ("./scripts/check.sh", "./scripts/check.sh"),
        ("scripts/check.sh --fast", "./scripts/check.sh --fast"),
        ("cd scripts && ./check.sh", "./scripts/check.sh"),
    ] {
        let expected = Decision::Ask {
            rule: Some(CommandRule {
                project: world.project.display().to_string(),
                command: rule.to_string(),
            }),
        };
        for place in [Place::OwnShell, Place::Terminal] {
            let decision = ask(&nothing, command, &world.project, place);
            assert_eq!(decision, expected, "{command}");
            let settings = world.allowing(&[rule]);
            let decision = ask(&settings, command, &world.project, place);
            assert_eq!(decision, BY_RULE, "{command}");
        }
        let settings = world.allowing(&[rule]);
        let reply = ask(&settings, command, &world.project, Place::Reply);
        assert_eq!(reply, Decision::Ask { rule: None }, "{command}");
    }
}

#[test]
fn risky_commands_are_never_suggested() {
    let world = World::new();
    for command in [
        "rm -rf target",
        "sudo make install",
        "cargo publish",
        "cargo install ripgrep",
        "cargo run",
        "cargo clean",
        "cargo",
        "cargo +nightly test",
        "git push",
        "bash -c 'cargo test'",
        "bash scripts/check.sh",
        "python -c 'print(1)'",
        "python scripts/x.py",
        "node index.js",
        "npm install",
        "npm publish",
        "npm run deploy",
        "npx jest",
        "bun run rm",
        "make install",
        "make deploy",
        "./scripts/deploy.sh",
        "./scripts/missing.sh",
        "docker compose up",
        "unknown-tool",
        "cargo test && rm x",
        "cargo test & rm x",
        "",
    ] {
        for place in [Place::OwnShell, Place::Terminal] {
            let decision = ask(&Settings::default(), command, &world.project, place);
            assert_eq!(decision, Decision::Ask { rule: None }, "{command}");
        }
    }
}

#[test]
fn a_rule_is_compared_word_by_word() {
    let world = World::new();
    let settings = world.allowing(&["cargo test", "make check", "npm run build", "pytest"]);
    for command in [
        "cargo test-all",
        "cargo tests",
        "cargo build",
        "cargo publish",
        "make checkall",
        "make",
        "npm run build:prod",
        "npm run",
        "pytests",
        "pytest-watch",
        "echo cargo test",
        "'cargo test'",
        "cargo 'test --workspace'",
    ] {
        let decision = ask(&settings, command, &world.project, Place::OwnShell);
        assert_ne!(decision, BY_RULE, "{command}");
    }
    // Quotes do not change a word.
    let decision = ask(
        &settings,
        "'cargo' \"test\"",
        &world.project,
        Place::OwnShell,
    );
    assert_eq!(decision, BY_RULE);
}

/// A rule that somebody wrote into the settings by hand allows nothing the engine would not offer.
#[test]
fn rules_that_are_never_offered_do_nothing() {
    let world = World::new();
    let settings = world.allowing(&["cargo", "rm", "bash -c", "sudo", "cargo publish", "", "*"]);
    for command in [
        "cargo test",
        "rm x",
        "bash -c ls",
        "sudo ls",
        "cargo publish",
    ] {
        let decision = ask(&settings, command, &world.project, Place::OwnShell);
        assert!(!decision.is_allowed(), "{command}");
    }
}

#[test]
fn every_part_has_to_be_allowed() {
    let world = World::new();
    let both = "cargo fmt --check && cargo test";
    let decide = |rules: &[&str]| {
        ask(
            &world.allowing(rules),
            both,
            &world.project,
            Place::OwnShell,
        )
    };
    assert_eq!(decide(&[]), Decision::Ask { rule: None });
    let rule = decide(&["cargo fmt"]).into_rule().unwrap();
    assert_eq!(rule.command, "cargo test");
    assert_eq!(decide(&["cargo fmt", "cargo test"]), BY_RULE);
}

#[test]
fn a_rule_counts_only_in_its_project() {
    let world = World::new();
    let settings = world.allowing(&["cargo test", "./check.sh"]);
    let allowed =
        |cwd: &Path, command: &str| ask(&settings, command, cwd, Place::OwnShell).is_allowed();
    assert!(allowed(&world.project, "cargo test"));
    assert!(allowed(&world.project.join("crates/app"), "cargo test"));
    for other in ["", "outside", "project/vendor/other", "project/missing"] {
        assert!(!allowed(&world.root.join(other), "cargo test"), "{other}");
    }
    assert!(!allowed(&world.project.join("vendor/other"), "./check.sh"));
    for command in [
        "cd ../outside && cargo test",
        "cd vendor/other && cargo test",
        "cd vendor && cd other && cargo test",
        "cd && cargo test",
        "cd - && cargo test",
        "cd ~ && cargo test",
    ] {
        assert!(!allowed(&world.project, command), "{command}");
    }

    // Through a symlink, the real folder counts.
    let link = world.root.join("link");
    std::os::unix::fs::symlink(&world.project, &link).unwrap();
    assert!(allowed(&link, "cargo test"));
    std::os::unix::fs::symlink(world.root.join("outside"), world.project.join("out")).unwrap();
    assert!(!allowed(&world.project.join("out"), "cargo test"));
    assert!(!allowed(&world.project, "cd out && cargo test"));
}

#[test]
fn vibe_mode_works_in_trusted_folders_from_anywhere() {
    let world = World::new();
    let project = world.project.to_str().unwrap();
    let home = std::env::home_dir().unwrap();
    let home = home.to_str().unwrap();
    let mut settings = Settings::default();
    settings.vibe_trusted_dirs = vec![project.to_string()];
    let decide = |command: &str, cwd, vibe| {
        let command = command
            .replace("PROJECT", project)
            .replace("ROOT", world.root.to_str().unwrap());
        let request = CommandRequest {
            command: &command,
            cwd,
            cwd_is_known: true,
            place: Place::OwnShell,
            vibe,
        };
        decide_command(&settings, request).is_allowed()
    };
    for command in [
        "cd PROJECT && cargo build 2>&1 | tail -5",
        "cd PROJECT/crates && mkdir x; touch y",
        "cd 'PROJECT' && cd crates && make",
    ] {
        assert!(decide(command, home, true), "{command}");
        assert!(!decide(command, home, false), "{command}");
        assert!(decide(command, "/etc", true), "{command}");
    }
    for command in [
        "mkdir x",
        "cd PROJECT; mkdir x",
        "cd PROJECT & mkdir x",
        "cd PROJECT | mkdir x",
        "cd PROJECT || mkdir x",
        "cd PROJECT/missing && true; mkdir x",
        "cd ROOT/outside && mkdir x",
        "cd PROJECT/../outside && mkdir x",
        "cd -P PROJECT && mkdir x",
        "cd '~/x' && mkdir x",
        "mkdir x && cd PROJECT && mkdir x",
        "cd PROJECT && rm -rf crates",
        "cd PROJECT && sudo make install",
        "cd PROJECT && touch ../x",
        "cd PROJECT/crates/app && cd PROJECT && touch ../x",
        "cd PROJECT && cd -P /etc && touch x",
        "cd PROJECT && cd && touch x",
        "cd PROJECT && pushd crates && touch x",
    ] {
        assert!(!decide(command, home, true), "{command}");
        assert!(!decide(command, "/etc", true), "{command}");
    }

    let inside = world.project.join("new.rs").display().to_string();
    let outside = world.root.join("new.rs").display().to_string();
    assert!(may_write_file(&settings, &inside, home, true));
    assert!(!may_write_file(&settings, &inside, home, false));
    assert!(may_write_file(&settings, &inside, "/etc", true));
    for path in [outside.as_str(), "new.rs", "~/.bashrc"] {
        assert!(!may_write_file(&settings, path, home, true), "{path}");
    }
}

#[test]
fn a_folder_is_offered_only_if_trusting_it_helps() {
    let world = World::new();
    let project = world.project.to_str().unwrap();
    let home = std::env::home_dir().unwrap();
    let home = home.to_str().unwrap();
    let settings = Settings::default();
    let offer = |command: &str, cwd, vibe| {
        let command = command.replace("PROJECT", project);
        let request = CommandRequest {
            command: &command,
            cwd,
            cwd_is_known: true,
            place: Place::OwnShell,
            vibe,
        };
        offer_for_command(&settings, request)
    };
    let trust = (None, Some(project.to_string()));
    assert_eq!(offer("cd PROJECT && cargo test", home, true), trust);
    assert_eq!(offer("cd PROJECT/crates && mkdir x", home, true), trust);
    assert_eq!(offer("mkdir x", project, true), trust);
    let (rule, folder) = offer("cargo test", project, false);
    assert!(rule.is_some() && folder.is_none());
    for command in [
        "mkdir x",
        "cd PROJECT && rm -rf crates",
        "cd PROJECT && sudo make install",
        "cd PROJECT && touch ../x",
        "cd /etc && touch x",
        "cd /tmp && touch x",
        "cd PROJECT && ls",
    ] {
        assert_eq!(offer(command, home, true), (None, None), "{command}");
    }

    let file = |path: &str| folder_for_file(&settings, path, home, true);
    assert_eq!(file(&format!("{project}/crates/app/x.rs")), trust.1);
    assert_eq!(folder_for_file(&settings, project, home, false), None);
    for path in [
        "~/.bashrc",
        "~/notes.txt",
        "~/.config/app.conf",
        "~/.config/autostart/x.desktop",
        "~/.config/systemd/user/x.service",
        "~/.config/fish/conf.d/x.fish",
        "~/.ssh/config",
        "/etc/hosts",
        "/tmp/x",
    ] {
        assert_eq!(file(path), None, "{path}");
    }
}

/// The pane may be in one trusted folder while the character works in another project.
#[test]
fn a_folder_is_offered_from_inside_another_trusted_one() {
    let world = World::new();
    let project = world.project.to_str().unwrap().to_string();
    let outside = world.root.join("outside");
    let mut settings = Settings::default();
    settings.vibe_trusted_dirs = vec![outside.display().to_string()];
    let command = format!("cd {project} && just build");
    let request = CommandRequest {
        command: &command,
        cwd: outside.to_str().unwrap(),
        cwd_is_known: true,
        place: Place::OwnShell,
        vibe: true,
    };
    let offer = offer_for_command(&settings, request);
    assert_eq!(offer, (None, Some(project.clone())));
    settings.vibe_trusted_dirs.push(project);
    let decision = decide_command(&settings, request);
    assert_eq!(decision, Decision::Allow(Reason::Vibe));
}

#[test]
fn vibe_mode_types_commands_that_only_read() {
    let settings = Settings::default();
    let decide = |command, vibe| {
        let request = CommandRequest {
            command,
            cwd: "/tmp",
            cwd_is_known: true,
            place: Place::Terminal,
            vibe,
        };
        decide_command(&settings, request).is_allowed()
    };
    assert!(decide("grep PRETTY /etc/os-release", true));
    assert!(!decide("grep PRETTY /etc/os-release", false));
    assert!(!decide("cat /etc/shadow", true));
    assert!(!decide("ls \rrm x", true));
}

#[test]
fn startup_files_ask_even_in_a_trusted_folder() {
    let home = std::env::home_dir().unwrap();
    let home = home.to_str().unwrap();
    let mut settings = Settings::default();
    settings.vibe_trusted_dirs = ["systemd", "autostart", "fish"]
        .map(|dir| format!("{home}/.config/{dir}"))
        .to_vec();
    for path in [
        "~/.config/systemd/user/x.service",
        "~/.config/autostart/x.desktop",
        "~/.config/fish/conf.d/x.fish",
        "~/.config/fish/config.fish",
    ] {
        assert!(!may_write_file(&settings, path, home, true), "{path}");
    }
}

#[test]
fn a_guessed_folder_has_no_rules() {
    let world = World::new();
    let request = CommandRequest {
        command: "cargo test",
        cwd: world.project.to_str().unwrap(),
        cwd_is_known: false,
        place: Place::Terminal,
        vibe: false,
    };
    let decision = decide_command(&world.allowing(&["cargo test"]), request);
    assert_eq!(decision, Decision::Ask { rule: None });
}

#[test]
fn the_other_reasons_not_to_ask_still_count() {
    let world = World::new();
    let mut settings = Settings::default();
    let decide = |settings: &Settings, command, place, vibe| {
        let request = CommandRequest {
            command,
            cwd: world.project.to_str().unwrap(),
            cwd_is_known: true,
            place,
            vibe,
        };
        decide_command(settings, request)
    };
    let read_only = Decision::Allow(Reason::ReadOnly);
    assert_eq!(decide(&settings, "ls", Place::OwnShell, false), read_only);
    assert!(!decide(&settings, "ls", Place::Terminal, false).is_allowed());

    assert!(!decide(&settings, "mkdir x", Place::OwnShell, true).is_allowed());
    settings.vibe_trusted_dirs = vec![world.root.display().to_string()];
    for place in [Place::OwnShell, Place::Terminal, Place::Reply] {
        let vibe = Decision::Allow(Reason::Vibe);
        assert_eq!(decide(&settings, "mkdir x", place, true), vibe);
        assert!(!decide(&settings, "mkdir x", place, false).is_allowed());
    }

    settings.ask_before_shell = false;
    let never = Decision::Allow(Reason::NeverAsk);
    assert_eq!(decide(&settings, "rm x", Place::OwnShell, false), never);
    assert!(!decide(&settings, "rm x", Place::Terminal, false).is_allowed());
}
