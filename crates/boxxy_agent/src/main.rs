use anyhow::{Context, Result};
use boxxy_agent::{cli_ops, daemon};
use clap::{Parser, Subcommand};
use log::info;
use std::path::PathBuf;

#[derive(Parser, Debug)]
#[command(
    name = "boxxy-agent",
    version = concat!(env!("CARGO_PKG_VERSION"), "+", env!("GIT_HASH")),
    about = "Host-side privileged daemon for Boxxy Terminal",
    long_about = "Host-side privileged daemon for Boxxy Terminal.\n\n\
        Normally started and upgraded automatically by `boxxy-terminal`.\n\
        For everyday inspection and control from the CLI, prefer `boxxy-terminal +agent <subcommand>`."
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Commands>,

    /// Run headlessly: double-fork into the background and exit immediately.
    #[arg(long)]
    background: bool,

    /// Run as an isolated development instance (`dev.boxxy.BoxxyAgent.Devel`).
    #[arg(long, global = true)]
    dev: bool,

    /// Run as a named isolated instance (`dev.boxxy.BoxxyAgent.Devel.i_<slug>`).
    #[arg(long, global = true, value_name = "SLUG")]
    instance: Option<String>,

    /// Use a clean ephemeral configuration directory with factory defaults.
    #[arg(long, global = true)]
    ephemeral: bool,

    /// Refresh dev configuration files from the stable Boxxy installation before starting.
    #[arg(long, global = true)]
    sync_settings: bool,

    /// Override the active configuration and SQLite directory (must be an absolute path).
    #[arg(long, global = true, value_name = "ABS_PATH")]
    config_dir: Option<PathBuf>,

    /// Log what each LLM request adds on `model-context` (`BOXXY_DEBUG_CONTEXT=full` logs all of it).
    #[arg(long, global = true)]
    debug_context: bool,

    /// Skip the singleton check (for debugging only).
    #[arg(long, hide = true)]
    no_singleton: bool,
}

#[derive(Subcommand, Debug)]
enum Commands {
    /// Start the daemon in the foreground (default when no subcommand is given).
    Start,
    /// Stop the running daemon gracefully after flushing telemetry.
    Stop,
    /// Restart the running daemon in-place (`exec()`), preserving child shells.
    Restart,
    /// List detached PTY sessions kept alive in the background.
    #[command(visible_alias = "sessions")]
    ListSessions,
    /// Show daemon version, power state, Dream Cycle state, and active session counts.
    Status,
}

fn main() -> Result<()> {
    // Pin glibc mmap/trim thresholds to 512 KiB before any allocations, forks (`--background`),
    // or Tokio worker threads so large LLM/PTY buffers unmap immediately on drop.
    boxxy_sys_utils::memory::tune_allocator();

    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .filter_module("zbus", log::LevelFilter::Warn)
        .filter_module("tracing", log::LevelFilter::Warn)
        .filter_module("sqlx", log::LevelFilter::Warn)
        .filter_module("rig", log::LevelFilter::Warn)
        .filter_module("rig_core", log::LevelFilter::Warn)
        .filter_module("rig_core::driver", log::LevelFilter::Error)
        .filter_module("rmcp", log::LevelFilter::Warn)
        .init();

    let cli = Cli::parse();
    boxxy_sys_utils::configure_dev_options(boxxy_sys_utils::CliDevOverrides {
        dev: cli.dev,
        instance: cli.instance.clone(),
        ephemeral: cli.ephemeral,
        sync_settings: cli.sync_settings,
        config_dir: cli.config_dir.clone(),
        debug_context: cli.debug_context,
    });

    // Handle subcommands that talk to an already-running daemon over D-Bus
    if let Some(cmd) = &cli.command {
        match cmd {
            Commands::Stop => {
                return run_async(2, async {
                    info!(
                        "Requesting daemon stop ({})...",
                        boxxy_sys_utils::agent_bus_name()
                    );
                    cli_ops::request_stop().await
                });
            }
            Commands::Restart => {
                return run_async(2, async {
                    info!(
                        "Requesting daemon restart ({})...",
                        boxxy_sys_utils::agent_bus_name()
                    );
                    cli_ops::request_restart().await
                });
            }
            Commands::ListSessions => {
                return run_async(2, async {
                    let sessions = cli_ops::query_detached_sessions().await?;
                    cli_ops::print_sessions_human(&sessions);
                    Ok(())
                });
            }
            Commands::Status => {
                return run_async(2, async {
                    let report = cli_ops::query_status().await?;
                    cli_ops::print_status_human(&report);
                    Ok(())
                });
            }
            Commands::Start => {}
        }
    }

    if cli.background {
        info!("Entering background mode...");
        daemonize()?;
    }

    // Prepare isolated dev or ephemeral directory (if active) before hydrating Settings.
    boxxy_sys_utils::prepare_dev_environment();

    // Hydrate the settings cache from disk BEFORE starting the runtime —
    // the claw engine reads model selection from `Settings::load()`, which
    // is backed by a process-global cache.
    boxxy_settings::Settings::init();

    // Start the async runtime ONLY in the final daemon process (after any fork).
    boxxy_sys_utils::set_max_runtime_workers(8);
    run_async(8, async move {
        let resolved_config_dir = boxxy_sys_utils::get_config_dir();
        info!(
            "Boxxy Agent starting (v{}, bus={})...",
            env!("CARGO_PKG_VERSION"),
            boxxy_sys_utils::agent_bus_name()
        );
        info!("Using config directory: {resolved_config_dir:?}");

        if !cli.no_singleton {
            match daemon::singleton::try_claim_or_handoff().await? {
                daemon::singleton::ClaimResult::Claimed => {
                    info!("No conflicting daemon active — starting daemon");
                }
                daemon::singleton::ClaimResult::HandedOff => {
                    info!("Existing daemon is up-to-date — exiting");
                    return Ok(());
                }
                daemon::singleton::ClaimResult::Upgraded => {
                    info!("Upgraded running daemon — exiting launcher");
                    return Ok(());
                }
            }
        }

        daemon::DaemonCore::run_with_options(cli.no_singleton).await
    })
}

/// Helper to run a future to completion using a dedicated Tokio runtime.
fn run_async<F: std::future::Future<Output = Result<()>>>(max_workers: usize, f: F) -> Result<()> {
    let mut builder = tokio::runtime::Builder::new_multi_thread();
    builder
        .enable_all()
        .max_io_events_per_tick(256)
        .max_io_events_per_busy_tick(64)
        .thread_name("boxxy-agent-worker");
    if std::env::var_os("TOKIO_WORKER_THREADS").is_none() {
        let avail = std::thread::available_parallelism().map_or(4, usize::from);
        builder.worker_threads(boxxy_sys_utils::effective_worker_threads(
            avail,
            max_workers,
        ));
    }
    let rt = builder.build().context("Failed to build Tokio runtime")?;
    rt.block_on(f)
}

/// Double-fork + setsid so the process becomes a true daemon.
/// MUST be called before starting any threads (including Tokio runtime).
fn daemonize() -> Result<()> {
    use nix::fcntl::{FcntlArg, FdFlag, OFlag, fcntl, open};
    use nix::sys::stat::Mode;
    use nix::unistd::{ForkResult, dup2_stderr, dup2_stdin, dup2_stdout, fork, setsid};
    use std::os::fd::AsRawFd;

    match unsafe { fork()? } {
        // Use `_exit` in forked parent/intermediate processes so stdio buffers and
        // C `atexit` handlers are never flushed or invoked multiple times.
        ForkResult::Parent { .. } => unsafe { libc::_exit(0) },
        ForkResult::Child => {
            setsid()?;
            match unsafe { fork()? } {
                ForkResult::Parent { .. } => unsafe { libc::_exit(0) },
                ForkResult::Child => {
                    // Open `/dev/null` without `O_CLOEXEC` so that even if fd 0, 1, or 2 was
                    // closed on entry (causing `open` to allocate fd <= 2 directly and making
                    // `dup2(fd, fd)` a POSIX no-op), standard descriptors never carry
                    // `FD_CLOEXEC` across `request_reload` (`execvp`) or child spawns.
                    if let Ok(dev_null) = open("/dev/null", OFlag::O_RDWR, Mode::empty()) {
                        let _ = dup2_stdin(&dev_null);
                        let _ = dup2_stdout(&dev_null);
                        let _ = dup2_stderr(&dev_null);
                        if dev_null.as_raw_fd() <= libc::STDERR_FILENO {
                            let _ = fcntl(&dev_null, FcntlArg::F_SETFD(FdFlag::empty()));
                            std::mem::forget(dev_null);
                        }
                    }
                }
            }
        }
    }
    Ok(())
}
