//! Development commands, run through the aliases in `.cargo/config.toml`.

use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::{env, fs, io};

type Result<T> = std::result::Result<T, String>;

fn main() -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let result = match args.iter().map(String::as_str).collect::<Vec<_>>()[..] {
        ["install-app"] => install_app(),
        _ => Err("usage: cargo install-app".to_string()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("ERROR: {err}");
            ExitCode::FAILURE
        }
    }
}

/// Builds the archive of a release from this folder and has the installer that users run take it
/// instead of the nightly.
fn install_app() -> Result<()> {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let commit = git(&repo, &["rev-parse", "HEAD"])?;
    let changed = !git(&repo, &["status", "--porcelain"])?.is_empty();
    println!(
        "Building a release of {}{}. This takes a few minutes.",
        commit.get(..7).unwrap_or(&commit),
        if changed {
            " with uncommitted changes"
        } else {
            ""
        }
    );

    let archive = TempDir::new().map_err(|err| format!("no temporary folder: {err}"))?;
    run(Command::new(repo.join("scripts/build_release.sh"))
        .current_dir(&archive.0)
        .env("GIT_HASH", &commit)
        .env("BOXXY_LOCAL_BUILD", "1"))?;
    println!("Installing this build with scripts/install.sh");
    run(Command::new("sh").arg(repo.join("scripts/install.sh")).env(
        "BOXXY_RELEASE_URL",
        format!("file://{}", archive.0.display()),
    ))
}

fn git(repo: &Path, args: &[&str]) -> Result<String> {
    let output = Command::new("git")
        .current_dir(repo)
        .args(args)
        .output()
        .map_err(|err| format!("could not run git: {err}"))?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }
    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

fn run(command: &mut Command) -> Result<()> {
    let name = command.get_program().to_string_lossy().into_owned();
    match command.status() {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => Err(format!("{name} failed ({status})")),
        Err(err) => Err(format!("could not run {name}: {err}")),
    }
}

/// Deleted when dropped.
struct TempDir(PathBuf);

impl TempDir {
    fn new() -> io::Result<Self> {
        let dir = env::temp_dir().join(format!("boxxy-install-{}", std::process::id()));
        fs::create_dir(&dir)?;
        Ok(Self(dir))
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}
