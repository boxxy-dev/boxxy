//! Makes sure that a `boxxy-agent` of this build runs before the first shell opens. After an
//! update, the one of the previous version is replaced.

#![forbid(unsafe_code)]

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use boxxy_agent::daemon::singleton::AGENT_VERSION;
use boxxy_agent::ipc::{connect_agent_proxy, connect_control_session, wait_for_bus_name_released};
use boxxy_sys_utils::{agent_bus_name, get_config_dir, is_flatpak};
use tokio::process::Command;
use zbus::Connection;

const STOP_TIMEOUT: Duration = Duration::from_secs(2);
const READY_TIMEOUT: Duration = Duration::from_secs(5);
const READY_POLL: Duration = Duration::from_millis(25);

/// The agent inside the Flatpak, which has to be copied to the host to run there.
const FLATPAK_AGENT: &str = "/app/libexec/boxxy-agent";

#[derive(Debug, PartialEq, Eq)]
enum Plan {
    Keep,
    Start,
    Replace,
}

/// The daemon that answers on the bus.
#[derive(Debug)]
struct Running {
    version: String,
    config_dir: PathBuf,
}

/// A daemon is only stopped when there is another one to start.
fn plan(running: Option<&Running>, config_dir: &Path, binary_exists: bool) -> Result<Plan> {
    match running {
        Some(r) if r.version == AGENT_VERSION && r.config_dir == config_dir => Ok(Plan::Keep),
        Some(_) if binary_exists => Ok(Plan::Replace),
        Some(r) if r.config_dir == config_dir => {
            log::warn!(
                "boxxy-agent {} runs instead of {AGENT_VERSION}, whose binary is missing",
                r.version
            );
            Ok(Plan::Keep)
        }
        None if binary_exists => Ok(Plan::Start),
        _ => bail!("its program file is missing"),
    }
}

/// Where the agent's binary is on the host.
fn agent_path() -> Result<PathBuf> {
    if is_flatpak() {
        let home = std::env::var_os("HOME").context("HOME is not set")?;
        return Ok(PathBuf::from(home).join(".local/boxxy-terminal/boxxy-agent"));
    }
    let exe = std::env::current_exe().context("could not find the path of Boxxy")?;
    Ok(exe.with_file_name("boxxy-agent"))
}

async fn running_agent(conn: &Connection) -> Option<Running> {
    let proxy = connect_agent_proxy(conn).await.ok()?;
    let (version, dir) = tokio::try_join!(proxy.get_version(), proxy.get_config_dir()).ok()?;
    Some(Running {
        version,
        config_dir: dir.into(),
    })
}

/// Returns once the agent of this build answers on the bus.
pub(crate) async fn ensure_agent_running() -> Result<()> {
    let conn = connect_control_session()
        .await
        .context("could not reach the session bus")?;
    let path = agent_path()?;
    // The sandbox may not see the host's files, but brings its own copy.
    let source = if is_flatpak() {
        Path::new(FLATPAK_AGENT)
    } else {
        &path
    };
    let binary_exists = tokio::fs::try_exists(source).await.unwrap_or(false);
    let running = running_agent(&conn).await;
    let plan = plan(running.as_ref(), &get_config_dir(), binary_exists)
        .with_context(|| format!("could not start {}", source.display()))?;
    match plan {
        Plan::Keep => return Ok(()),
        Plan::Start => log::info!("Starting boxxy-agent {AGENT_VERSION}"),
        Plan::Replace => {
            log::info!("Replacing {running:?} with boxxy-agent {AGENT_VERSION}");
            let _ = connect_agent_proxy(&conn).await?.request_stop().await;
            wait_for_bus_name_released(&conn, agent_bus_name(), STOP_TIMEOUT).await;
        }
    }
    if is_flatpak() {
        copy_to_host(&path).await?;
    }
    start(&path).await?;
    wait_until_ready(&conn).await
}

async fn start(path: &Path) -> Result<()> {
    let env = boxxy_sys_utils::env::daemon_spawn_env(&get_config_dir());
    let mut cmd = if is_flatpak() {
        let mut cmd = Command::new("flatpak-spawn");
        cmd.args(env.iter().map(|(k, v)| format!("--env={k}={v}")));
        cmd.arg("--host").arg(path);
        cmd
    } else {
        let mut cmd = Command::new(path);
        cmd.envs(env);
        cmd
    };
    // It detaches itself, so this ends at once.
    run(cmd.arg("--background")).await
}

async fn wait_until_ready(conn: &Connection) -> Result<()> {
    let deadline = Instant::now() + READY_TIMEOUT;
    while running_agent(conn).await.is_none() {
        if Instant::now() >= deadline {
            bail!("boxxy-agent did not answer within {READY_TIMEOUT:?}");
        }
        tokio::time::sleep(READY_POLL).await;
    }
    Ok(())
}

async fn run(cmd: &mut Command) -> Result<()> {
    let program = cmd.as_std().get_program().to_string_lossy().into_owned();
    let status = cmd
        .stdin(Stdio::null())
        .status()
        .await
        .with_context(|| format!("could not run {program}"))?;
    if !status.success() {
        bail!("{program} failed ({status})");
    }
    Ok(())
}

/// Puts the agent of the Flatpak at `dest` on the host.
async fn copy_to_host(dest: &Path) -> Result<()> {
    const SCRIPT: &str =
        r#"mkdir -p "${1%/*}" && cat > "$1.tmp" && chmod +x "$1.tmp" && mv -f "$1.tmp" "$1""#;
    let source = std::fs::File::open(FLATPAK_AGENT)
        .with_context(|| format!("could not read {FLATPAK_AGENT}"))?;
    let status = Command::new("flatpak-spawn")
        .args(["--host", "sh", "-c", SCRIPT, "sh"])
        .arg(dest)
        .stdin(source)
        .status()
        .await
        .context("could not run flatpak-spawn")?;
    if !status.success() {
        bail!("could not copy boxxy-agent to {}", dest.display());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn running(version: &str, dir: &str) -> Running {
        Running {
            version: version.to_string(),
            config_dir: dir.into(),
        }
    }

    #[test]
    fn replaces_an_agent_of_another_build_or_config() {
        let dir = Path::new("/config");
        let same = running(AGENT_VERSION, "/config");
        let gtk = running("1.0.0+a1b2c3d", "/config");
        let elsewhere = running(AGENT_VERSION, "/other");
        assert_eq!(plan(None, dir, true).unwrap(), Plan::Start);
        assert_eq!(plan(Some(&same), dir, true).unwrap(), Plan::Keep);
        assert_eq!(plan(Some(&gtk), dir, true).unwrap(), Plan::Replace);
        assert_eq!(plan(Some(&elsewhere), dir, true).unwrap(), Plan::Replace);
    }

    #[test]
    fn never_stops_an_agent_that_it_cannot_replace() {
        let dir = Path::new("/config");
        let gtk = running("1.0.0+a1b2c3d", "/config");
        let elsewhere = running(AGENT_VERSION, "/other");
        assert_eq!(plan(Some(&gtk), dir, false).unwrap(), Plan::Keep);
        assert!(plan(Some(&elsewhere), dir, false).is_err());
        assert!(plan(None, dir, false).is_err());
    }

    /// Needs `boxxy-agent` next to the test binary, and a session bus and `HOME` of its own.
    #[tokio::test]
    #[ignore = "starts a real agent"]
    async fn starts_the_agent_on_the_session_bus() {
        ensure_agent_running().await.unwrap();
        let conn = connect_control_session().await.unwrap();
        let agent = running_agent(&conn).await.unwrap();
        assert_eq!(agent.version, AGENT_VERSION);
        assert_eq!(agent.config_dir, get_config_dir());
    }
}
