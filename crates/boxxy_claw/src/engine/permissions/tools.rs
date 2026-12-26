//! The tools that can always be allowed, and which rule covers one of their commands.
//!
//! This is a list of what is known. Add a subcommand only if it builds, checks or tests the
//! project, and an option only if no value of it runs something else, loads code or settings from
//! elsewhere, or picks a file to overwrite. An unknown option makes the command ask.

use super::project_rules::project_of;
use crate::engine::vibe_guard::{ALWAYS_ASK_PROGRAMS, is_safe_vibe_path};
use std::path::{Path, PathBuf};

const INTERPRETERS: &[&str] = &[
    "sh", "bash", "zsh", "fish", "dash", "ksh", "csh", "env", "python", "python3", "node", "bun",
    "deno", "perl", "ruby", "php", "lua", "awk", "npx", "bunx", "uvx",
];

/// Targets and scripts named like this reach further than the project.
const RISKY_NAMES: &[&str] = &["deploy", "install", "publish", "push", "release", "upload"];

/// Options by name, without dashes. One-letter names are short options.
struct Options {
    flags: &'static [&'static str],
    /// Take a value, attached or as the next word.
    values: &'static [&'static str],
}

const CARGO: Options = Options {
    flags: &[
        "all",
        "all-features",
        "all-targets",
        "benches",
        "bins",
        "document-private-items",
        "examples",
        "frozen",
        "keep-going",
        "lib",
        "locked",
        "no-default-features",
        "no-deps",
        "no-fail-fast",
        "no-run",
        "offline",
        "quiet",
        "release",
        "tests",
        "verbose",
        "workspace",
        "q",
        "r",
        "v",
    ],
    values: &[
        "bench",
        "bin",
        "color",
        "example",
        "exclude",
        "features",
        "jobs",
        "manifest-path",
        "message-format",
        "package",
        "profile",
        "test",
        "F",
        "j",
        "p",
    ],
};

/// After `--` of `cargo test`.
const LIBTEST: Options = Options {
    flags: &[
        "exact",
        "ignored",
        "include-ignored",
        "list",
        "no-capture",
        "nocapture",
        "quiet",
        "show-output",
        "q",
    ],
    values: &["color", "skip", "test-threads"],
};

const NEXTEST: Options = Options {
    flags: &[
        "all-features",
        "all-targets",
        "lib",
        "locked",
        "no-capture",
        "no-default-features",
        "no-fail-fast",
        "nocapture",
        "offline",
        "release",
        "tests",
        "workspace",
        "r",
    ],
    values: &[
        "exclude",
        "features",
        "package",
        "retries",
        "run-ignored",
        "test",
        "test-threads",
        "E",
        "F",
        "j",
        "p",
    ],
};

/// After `--` of `cargo clippy`.
const LINTS: Options = Options {
    flags: &[],
    values: &["A", "D", "F", "W"],
};

const FMT: Options = Options {
    flags: &["all", "check", "quiet", "verbose", "q", "v"],
    values: &["package", "p"],
};

const GO: Options = Options {
    flags: &[
        "benchmem", "cover", "failfast", "json", "race", "short", "v",
    ],
    values: &[
        "bench", "count", "cpu", "p", "parallel", "run", "skip", "tags", "timeout",
    ],
};

const PYTEST: Options = Options {
    flags: &[
        "co",
        "collect-only",
        "disable-warnings",
        "exitfirst",
        "failed-first",
        "ff",
        "last-failed",
        "lf",
        "no-cov",
        "no-header",
        "no-summary",
        "quiet",
        "showlocals",
        "stepwise",
        "strict-markers",
        "sw",
        "verbose",
        "l",
        "q",
        "s",
        "v",
        "x",
    ],
    values: &[
        "capture",
        "color",
        "durations",
        "maxfail",
        "numprocesses",
        "tb",
        "timeout",
        "k",
        "m",
        "n",
        "r",
    ],
};

const RUFF: Options = Options {
    flags: &[
        "check",
        "diff",
        "no-cache",
        "preview",
        "quiet",
        "statistics",
        "verbose",
        "q",
        "v",
    ],
    values: &[
        "ignore",
        "line-length",
        "output-format",
        "select",
        "target-version",
    ],
};

const MYPY: Options = Options {
    flags: &[
        "ignore-missing-imports",
        "no-error-summary",
        "pretty",
        "show-error-codes",
        "strict",
        "v",
    ],
    values: &[],
};

/// Of npm itself, before `--`.
const NPM: Options = Options {
    flags: &["if-present", "silent", "workspaces", "s"],
    values: &["workspace", "w"],
};

/// For a script in `package.json`, whatever program it starts.
const SCRIPT: Options = Options {
    flags: &[
        "bail",
        "check",
        "ci",
        "coverage",
        "no-color",
        "no-watch",
        "passWithNoTests",
        "quiet",
        "run",
        "runInBand",
        "silent",
        "verbose",
    ],
    values: &[
        "filter",
        "grep",
        "max-warnings",
        "maxWorkers",
        "testNamePattern",
        "t",
    ],
};

/// The rule that covers `program` with `args` in all of `dirs`, or `None` if there can be none.
pub(super) fn rule_for(
    program: &str,
    args: &[String],
    dirs: &[PathBuf],
    project: &Path,
) -> Option<String> {
    let words: Vec<&str> = args.iter().map(String::as_str).collect();
    let words = words.as_slice();
    if !words.iter().all(|word| stays_inside(word, dirs, project)) {
        return None;
    }
    if program.contains('/') {
        return script_rule(program, words, dirs, project);
    }
    let covered = match (program, words) {
        ("cargo", ["nextest", "run", rest @ ..]) => {
            return NEXTEST.accept(rest).map(|_| "cargo nextest run".into());
        }
        ("cargo", [verb, rest @ ..]) => is_cargo(verb, rest),
        ("npm" | "pnpm" | "yarn" | "bun", _) => return package_script(program, words),
        ("make", _) => return make_rule(words),
        ("just", [recipe]) if is_target(recipe) => true,
        ("go", ["build" | "test" | "vet", rest @ ..]) => GO
            .accept_go(rest)
            .is_some_and(|paths| paths.iter().all(|p| *p == "." || p.starts_with("./"))),
        ("ruff", ["check" | "format", rest @ ..]) => RUFF.accept_files(rest),
        ("pytest", rest) => return PYTEST.accept_files(rest).then(|| "pytest".into()),
        ("mypy", rest) => return MYPY.accept_files(rest).then(|| "mypy".into()),
        ("python" | "python3", ["-m", "pytest", rest @ ..]) => {
            return PYTEST
                .accept_files(rest)
                .then(|| format!("{program} -m pytest"));
        }
        _ => false,
    };
    covered.then(|| format!("{program} {}", words[0]))
}

fn is_cargo(verb: &str, args: &[&str]) -> bool {
    let (own, passed) = split_at_dashes(args);
    let passed_on = |options: &Options| options.accept(passed).is_some();
    match verb {
        "test" => CARGO.accept(own).is_some() && passed_on(&LIBTEST),
        "clippy" => CARGO.accept(own).is_some() && passed_on(&LINTS),
        "build" | "check" | "doc" => CARGO.accept(own).is_some() && passed.is_empty(),
        "fmt" => {
            FMT.accept(own).is_some_and(|files| files.is_empty())
                && matches!(passed, [] | ["--check"])
        }
        _ => false,
    }
}

fn package_script(program: &str, words: &[&str]) -> Option<String> {
    let (rule, args) = match words {
        ["test", rest @ ..] => (format!("{program} test"), rest),
        ["run", script, rest @ ..] if is_target(script) => {
            (format!("{program} run {script}"), rest)
        }
        _ => return None,
    };
    // Old versions of npm and yarn give these to a shell again.
    let is_plain = |arg: &&str| {
        arg.chars()
            .all(|c| c.is_alphanumeric() || " _-./:=@,+".contains(c))
    };
    let (own, passed) = split_at_dashes(args);
    // Only npm keeps the options before `--` for itself.
    let own_options = if program == "npm" { &NPM } else { &SCRIPT };
    (args.iter().all(is_plain)
        && own_options.accept(own).is_some()
        && SCRIPT.accept(passed).is_some())
    .then_some(rule)
}

fn make_rule(words: &[&str]) -> Option<String> {
    const FLAGS: &[&str] = &[
        "-B",
        "-k",
        "-n",
        "-s",
        "--always-make",
        "--keep-going",
        "--no-print-directory",
        "--silent",
    ];
    let is_jobs = |word: &str| {
        word.strip_prefix("--jobs=")
            .or_else(|| word.strip_prefix("-j"))
            .is_some_and(|n| n.chars().all(|c| c.is_ascii_digit()))
    };
    let targets: Vec<&str> = words
        .iter()
        .filter(|word| !FLAGS.contains(word) && !is_jobs(word))
        .copied()
        .collect();
    match targets[..] {
        [] => Some("make".into()),
        [target] if is_target(target) => Some(format!("make {target}")),
        _ => None,
    }
}

/// A script of the project counts only with exactly these arguments: nobody knows what others do.
fn script_rule(program: &str, words: &[&str], dirs: &[PathBuf], project: &Path) -> Option<String> {
    let is_plain = |word: &&str| {
        !word.is_empty()
            && word
                .chars()
                .all(|c| c.is_alphanumeric() || "_-./:=@,+".contains(c))
            && !names_risk(word)
    };
    let mut files: Vec<PathBuf> = dirs
        .iter()
        .filter_map(|dir| dir.join(program).canonicalize().ok())
        .filter(|file| file.is_file())
        .collect();
    files.dedup();
    let [file] = files.as_slice() else {
        return None;
    };
    let path = file.strip_prefix(project).ok()?.to_str()?;
    if project_of(file)? != project || !is_plain(&path) || !words.iter().all(is_plain) {
        return None;
    }
    Some([&[format!("./{path}").as_str()], words].concat().join(" "))
}

fn is_target(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_-:".contains(c))
        && !names_risk(name)
}

fn names_risk(word: &str) -> bool {
    let word = word.to_lowercase();
    word.split(|c: char| !c.is_alphanumeric())
        .any(|part| RISKY_NAMES.contains(&part))
        || ALWAYS_ASK_PROGRAMS.contains(&word.as_str())
        || INTERPRETERS.contains(&word.as_str())
}

fn split_at_dashes<'a, 'b>(args: &'b [&'a str]) -> (&'b [&'a str], &'b [&'a str]) {
    match args.iter().position(|arg| *arg == "--") {
        Some(at) => (&args[..at], &args[at + 1..]),
        None => (args, &[]),
    }
}

/// Whether nothing `word` names is outside the project or in another one nested in it.
fn stays_inside(word: &str, dirs: &[PathBuf], project: &Path) -> bool {
    let trusted = [project.display().to_string()];
    // `-C/path` and `--option=name=/path` hide a path from a look at the whole word.
    let attached = word
        .strip_prefix('-')
        .filter(|rest| !rest.starts_with('-'))
        .and_then(|rest| rest.char_indices().nth(1))
        .map(|(at, _)| &word[at + 1..]);
    let parts = word
        .split(['=', ':', ',', ';', ' '])
        .chain(attached)
        .filter(|part| !part.is_empty());
    for part in parts {
        if part.starts_with('~') {
            return false;
        }
        let part = match part.find(['*', '?', '[']) {
            None => part,
            // It could become an option.
            Some(0) if word.starts_with(part) => return false,
            Some(at) if part[at..].contains('/') => return false,
            Some(at) => part[..at].rfind('/').map_or("", |end| &part[..=end]),
        };
        if part.is_empty() {
            continue;
        }
        let is_path = part.contains('/') || part == "..";
        let is_fine = dirs.iter().all(|dir| {
            let real = dir.join(part).canonicalize().ok();
            if real.is_none() && !is_path {
                return true;
            }
            real.is_none_or(|real| project_of(&real).as_deref() == Some(project))
                && is_safe_vibe_path(part, &dir.to_string_lossy(), &trusted)
        });
        if !is_fine {
            return false;
        }
    }
    true
}

impl Options {
    /// The words that are not options, or `None` if an option is unknown.
    fn accept<'a>(&self, args: &[&'a str]) -> Option<Vec<&'a str>> {
        let mut others = Vec::new();
        let mut args = args.iter().copied();
        while let Some(arg) = args.next() {
            if let Some(long) = arg.strip_prefix("--") {
                self.accept_name(long, &mut args)?;
            } else if let Some(short) = arg.strip_prefix('-').filter(|s| !s.is_empty()) {
                self.accept_letters(short, &mut args)?;
            } else {
                others.push(arg);
            }
        }
        Some(others)
    }

    /// Go writes long options with one dash.
    fn accept_go<'a>(&self, args: &[&'a str]) -> Option<Vec<&'a str>> {
        let mut others = Vec::new();
        let mut args = args.iter().copied();
        while let Some(arg) = args.next() {
            match arg.strip_prefix('-') {
                Some(name) => {
                    self.accept_name(name.strip_prefix('-').unwrap_or(name), &mut args)?;
                }
                None => others.push(arg),
            }
        }
        Some(others)
    }

    /// `@file` would hold more options.
    fn accept_files(&self, args: &[&str]) -> bool {
        self.accept(args)
            .is_some_and(|files| !files.iter().any(|file| file.starts_with('@')))
    }

    fn accept_name<'a>(&self, name: &str, rest: &mut impl Iterator<Item = &'a str>) -> Option<()> {
        let (name, value) = match name.split_once('=') {
            Some((name, value)) => (name, Some(value)),
            None => (name, None),
        };
        if self.values.contains(&name) {
            return value.map_or_else(|| next_value(rest), |_| Some(()));
        }
        (value.is_none() && self.flags.contains(&name)).then_some(())
    }

    fn accept_letters<'a>(
        &self,
        letters: &str,
        rest: &mut impl Iterator<Item = &'a str>,
    ) -> Option<()> {
        for (at, letter) in letters.char_indices() {
            let end = at + letter.len_utf8();
            let name = &letters[at..end];
            if self.values.contains(&name) {
                return if end == letters.len() {
                    next_value(rest)
                } else {
                    Some(())
                };
            }
            if !self.flags.contains(&name) {
                return None;
            }
        }
        Some(())
    }
}

fn next_value<'a>(rest: &mut impl Iterator<Item = &'a str>) -> Option<()> {
    rest.next()
        .filter(|value| !value.starts_with('-'))
        .map(|_| ())
}
