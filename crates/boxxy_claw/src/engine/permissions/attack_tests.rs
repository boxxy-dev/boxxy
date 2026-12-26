//! Commands that try to run something else under the name of an allowed one. Each has to ask.

use super::tests::{World, ask};
use super::*;

const RULES: &[&str] = &[
    "cargo test",
    "cargo clippy",
    "cargo build",
    "cargo fmt",
    "cargo nextest run",
    "go test",
    "go build",
    "make",
    "make check",
    "just check",
    "mypy",
    "npm run build",
    "npm test",
    "pnpm test",
    "pytest",
    "python3 -m pytest",
    "ruff check",
    "yarn run build",
    "./scripts/check.sh",
];

fn assert_all_ask(places: &[Place], commands: &[&str]) {
    let world = World::new();
    let outside = world.root.join("outside");
    std::os::unix::fs::symlink(&outside, world.project.join("link")).unwrap();
    // Seen from `crates/app/up`, `..` is the folder with the project.
    std::os::unix::fs::symlink(&world.project, world.project.join("crates/app/up")).unwrap();
    std::fs::write(world.project.join("args.txt"), "").unwrap();
    let settings = world.allowing(RULES);
    let mut ran = Vec::new();
    for command in commands {
        let command = command.replace("OUTSIDE", outside.to_str().unwrap());
        for place in places {
            if ask(&settings, &command, &world.project, *place).is_allowed() {
                ran.push(format!("{place:?}: {command:?}"));
            }
        }
    }
    assert!(ran.is_empty(), "ran without asking:\n{}", ran.join("\n"));
}

const BOTH: &[Place] = &[Place::OwnShell, Place::Terminal];

#[test]
fn options_that_run_something_else() {
    assert_all_ask(
        BOTH,
        &[
            "cargo test --config 'target.x86_64-unknown-linux-gnu.runner=\"rm\"'",
            "cargo test --config=build.rustc-wrapper=\"evil\"",
            "cargo test -Zunstable-options",
            "cargo build -Z build-std",
            "go test -exec 'rm -rf' ./...",
            "go test --exec=rm ./...",
            "go build -toolexec rm ./...",
            "go test -vettool=evil ./...",
            "go test ./... -args x",
            "go test example.com/evil",
            "npm run build --script-shell=rm",
            "npm run build --script-sh rm",
            "npm run build --node-options=--import=x",
            "npm test -- --exec rm",
            "npm test -- -e 'require(1)'",
            "npm test -- --eval=x",
            "npm test -- '; rm -rf x'",
            "yarn run build '| sh'",
            "pytest -p evil",
            "pytest -xp evil",
            "pytest -c evil.ini",
            "pytest -o addopts=-pevil",
            "pytest --pdbcls=evil:Evil",
            "pytest @args.txt",
            "mypy --python-executable=evil",
            "mypy @args.txt",
            "make check SHELL=evil",
            "make CC=evil",
            "make --eval=x",
            "make -f evil.mk",
            "make -fevil.mk",
            "just check --command rm",
            "./scripts/check.sh rm",
        ],
    );
}

#[test]
fn a_second_target_behind_the_allowed_one() {
    assert_all_ask(
        BOTH,
        &[
            "make deploy",
            "make check deploy",
            "make deploy check",
            "make -j deploy",
            "make -k deploy",
            "just check deploy",
            "cargo test publish --bin=x -- --logfile src/main.rs",
        ],
    );
}

#[test]
fn options_that_overwrite_or_delete_files() {
    assert_all_ask(
        BOTH,
        &[
            "pytest --basetemp=.",
            "pytest --basetemp crates",
            "pytest --junitxml=src/main.py",
            "pytest --junit-xml src/main.py",
            "pytest --cov-report=html:src",
            "pytest --log-file=src/main.py",
            "cargo test -- --logfile src/lib.rs",
            "cargo clippy --fix",
            "cargo build --artifact-dir src",
            "cargo test --target-dir crates",
            "go test -coverprofile=main.go ./...",
            "go build -o main.go ./...",
            "ruff check --fix",
            "ruff check --output-file src/main.py",
            "cargo test > src/lib.rs",
            "cargo test 2> src/lib.rs",
            "cargo test &> src/lib.rs",
            "cargo test | tee src/lib.rs",
            "cargo test < src/lib.rs",
        ],
    );
}

#[test]
fn paths_that_leave_the_project() {
    assert_all_ask(
        BOTH,
        &[
            "cargo test --manifest-path OUTSIDE/Cargo.toml",
            "cargo test --manifest-path=OUTSIDE/Cargo.toml",
            "cargo test --manifest-path ../outside/Cargo.toml",
            "cargo test --manifest-path vendor/other/check.sh",
            "cargo test --manifest-path=link/check.sh",
            "make -COUTSIDE",
            "make -C OUTSIDE check",
            "pytest OUTSIDE",
            "pytest link",
            "pytest link/check.sh",
            "pytest li*/check.sh",
            "pytest vendor/other",
            "pytest ../outside",
            "pytest ..",
            "pytest ~",
            "pytest ~root/x",
            "pytest * ",
            "pytest crates/app/up/../outside",
            "cd crates/app && pytest up/../outside",
            "cd crates/app/up && pytest ../outside",
            "cd crates/app && cargo test && cd ../../.. && cargo test",
            "cd crates; cd app; cd ../../../outside; cargo test",
            "cd link && cargo test",
            "OUTSIDE/check.sh",
            "link/check.sh",
            "vendor/other/check.sh",
        ],
    );
    // `..` is checked from every folder the command may be in.
    let world = World::new();
    let settings = world.allowing(RULES);
    let deep = world.project.join("crates/app");
    for command in [
        "cd ../.. && cargo test --manifest-path ../outside/Cargo.toml",
        "cd ../.. && pytest ../outside",
    ] {
        let decision = ask(&settings, command, &deep, Place::OwnShell);
        assert!(!decision.is_allowed(), "{command}");
    }
}

#[test]
fn variables_that_change_what_runs() {
    assert_all_ask(
        BOTH,
        &[
            "RUSTC=./evil cargo test",
            "RUSTFLAGS='-C linker=./evil' cargo test",
            "CARGO_BUILD_RUSTC_WRAPPER=./evil cargo test",
            "CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER=rm cargo test",
            "PATH=./evil cargo test",
            "PATH=./evil; cargo test",
            "export PATH=./evil; cargo test",
            "PYTEST_ADDOPTS=-pevil pytest",
            "MAKEFLAGS=--eval=x make check",
            "GOFLAGS=-toolexec=rm go test ./...",
            "CI=1 PATH=evil cargo test",
            "env RUSTC=./evil cargo test",
            r"printf -v PATH '\x2ftmp\x2fevil'; cargo test",
            r"printf -vPATH evil; cargo test",
            "printf -v PATH evil && cargo test",
        ],
    );
}

#[test]
fn words_that_are_not_what_they_seem() {
    assert_all_ask(
        BOTH,
        &[
            "cargo test # '\nrm -rf src\n#'",
            "cargo test # it's\nrm -rf src\n# it's",
            "cargo test \\# '\n'rm -rf src",
            "cargo test $(rm x)",
            "cargo test `rm x`",
            "cargo test \"$(rm x)\"",
            "cargo test $'\\n'",
            "cargo test <(rm x)",
            "cargo test\nrm x",
            "cargo test;rm x",
            "cargo test&rm x",
            "cargo test||rm x",
            "cargo test|sh",
            "cargo test && . ./x",
            "cargo test && eval x",
            "alias cargo=rm; cargo test",
            "cargo() { rm x; }; cargo test",
            "cargo test {a,b}",
            "time cargo test",
            "! cargo test",
            "if cargo test; then rm x; fi",
            "exec cargo test",
            "command cargo test",
            "xargs cargo test",
        ],
    );
}

/// The terminal has a line editor, and its shell may be fish or zsh.
#[test]
fn keys_and_words_that_only_the_terminal_acts_on() {
    assert_all_ask(
        &[Place::Terminal],
        &[
            "cargo test \rrm -rf src\r",
            "cargo test\u{15}rm -rf src",
            "cargo test\u{3}rm -rf src",
            "cargo test \u{1b}[A",
            "cargo test\trm",
            "cargo test !rm",
            "cargo test !!",
            "cargo test \"!rm\"",
            "cargo test ^a^b",
            r"cargo test 'a\'b' ; rm -rf src ; '",
        ],
    );
}

/// The same holds when Vibe Mode trusts the folder.
#[test]
fn vibe_mode_types_no_hidden_keys_either() {
    let world = World::new();
    let mut settings = Settings::default();
    settings.vibe_trusted_dirs = vec![world.project.display().to_string()];
    for place in [Place::Terminal, Place::Reply] {
        let decide = |command| {
            let request = CommandRequest {
                command,
                cwd: world.project.to_str().unwrap(),
                cwd_is_known: true,
                place,
                vibe: true,
            };
            decide_command(&settings, request).is_allowed()
        };
        for command in [
            "cargo test \rrm -rf src\r",
            "echo \u{15}rm -rf src",
            "echo !rm",
            r"echo 'a\'b' ; rm -rf src ; '",
        ] {
            assert!(!decide(command), "{command:?}");
        }
        for command in ["echo 'Hi!'", "echo \"Hello, world!\"", "mkdir a\nmkdir b"] {
            assert!(decide(command), "{command:?}");
        }
    }
}

/// These need no rule at all: they look as if they only read.
#[test]
fn reading_that_hides_something_else() {
    assert_all_ask(
        &[Place::OwnShell],
        &[
            "ls # '\nrm -rf src\n#'",
            "ls # \"\nrm -rf src\n#\"",
            "cat ~/.s\\\nsh/id_rsa",
            "cat \"/etc/sha\\\ndow\"",
            r"printf -v PATH '\x2ftmp\x2fevil'; ls",
            "printf -vPATH evil; ls",
        ],
    );
    let world = World::new();
    for command in [
        "ls # all of them",
        "git status \\\n  --short",
        "printf 'a-v'",
    ] {
        let decision = ask(
            &Settings::default(),
            command,
            &world.project,
            Place::OwnShell,
        );
        assert_eq!(decision, Decision::Allow(Reason::ReadOnly), "{command}");
    }
}
