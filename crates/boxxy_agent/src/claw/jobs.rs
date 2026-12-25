//! Commands that may outlive the turn that started them: start, wait, read, stop.

mod log;
#[cfg(test)]
mod tests;

use self::log::CommandLog;
use super::{ProcessGroupKillGuard, bash_command, exit_code_of, fs_ops};
use boxxy_claw_protocol::{CommandInfo, CommandMark, CommandState};
use chrono::Utc;
use nix::sys::signal::{Signal, killpg};
use nix::unistd::Pid;
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::os::fd::OwnedFd;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;
use tokio::io::AsyncReadExt;
use tokio::net::unix::pipe;
use tokio::process::Child;
use tokio::sync::{Notify, watch};

const MAX_RUNNING_PER_SESSION: usize = 8;
const STOP_GRACE: Duration = Duration::from_secs(3);
const STOP_CHECK: Duration = Duration::from_millis(25);
/// How often to look for leftovers of a shell that ended while something still holds its output.
const LEFTOVER_CHECK: Duration = Duration::from_secs(5);
const KEEP_FINISHED: chrono::TimeDelta = chrono::TimeDelta::hours(1);
/// Results nobody has seen yet, for example of a sleeping character. As long as their logs.
const KEEP_UNREPORTED: chrono::TimeDelta = chrono::TimeDelta::hours(24);
const READ_BUFFER_BYTES: usize = 64 * 1024;
/// Output still in the pipe when a command is gone. More can only come from a stray process.
const MAX_LAST_READS: usize = 32;

static LIVE_LOGS: Mutex<Option<HashSet<PathBuf>>> = Mutex::new(None);

/// Whether a running command writes to this file.
pub(super) fn is_live_log(path: &Path) -> bool {
    LIVE_LOGS.lock().as_ref().is_some_and(|l| l.contains(path))
}

struct LiveLog(PathBuf);

impl LiveLog {
    fn new(path: PathBuf) -> Self {
        LIVE_LOGS
            .lock()
            .get_or_insert_default()
            .insert(path.clone());
        Self(path)
    }
}

impl Drop for LiveLog {
    fn drop(&mut self) {
        if let Some(logs) = LIVE_LOGS.lock().as_mut() {
            logs.remove(&self.0);
        }
    }
}

struct Job {
    pid: u32,
    /// `last_line` is empty here and filled in by `snapshot`.
    info: Mutex<CommandInfo>,
    /// The latest output, for `last_line`.
    recent: Mutex<String>,
    finished: watch::Sender<bool>,
    stop_requested: AtomicBool,
    killed: AtomicBool,
    /// Tells the reader to look whether the processes are gone.
    look: Notify,
    output_was_cut: AtomicBool,
}

impl Job {
    fn snapshot(&self) -> CommandInfo {
        let mut info = self.info.lock().clone();
        info.last_line = log::last_line(&self.recent.lock());
        info
    }

    async fn wait(&self) {
        let _ = self.finished.subscribe().wait_for(|done| *done).await;
    }
}

#[derive(Default)]
struct Table {
    jobs: HashMap<String, Arc<Job>>,
    /// The daemon is about to end.
    closed: bool,
}

impl Table {
    fn forget_old(&mut self) {
        let now = Utc::now();
        self.jobs.retain(|_, job| {
            let info = job.info.lock();
            let keep = if info.needs_report() {
                KEEP_UNREPORTED
            } else {
                KEEP_FINISHED
            };
            info.finished_at.is_none_or(|at| now - at < keep)
        });
    }
}

#[derive(Clone, Default)]
pub(super) struct Jobs {
    table: Arc<Mutex<Table>>,
    /// Replaces the shared log folder in tests.
    log_dir: Option<PathBuf>,
}

impl Jobs {
    pub(super) async fn start(
        &self,
        session_id: String,
        command: String,
        cwd: String,
    ) -> anyhow::Result<CommandInfo> {
        if !cwd.is_empty() && !Path::new(&cwd).is_dir() {
            anyhow::bail!("Working directory does not exist: {cwd}");
        }
        let dir = self
            .log_dir
            .clone()
            .unwrap_or_else(boxxy_sys_utils::tool_output_dir);
        let (file, path) =
            tokio::task::spawn_blocking(move || fs_ops::create_log_file(&dir)).await??;
        let live_log = LiveLog::new(path.clone());

        let started = self.spawn(session_id, command, cwd, &path);
        let (job, child, output) = match started {
            Ok(started) => started,
            Err(e) => {
                let _ = std::fs::remove_file(&path);
                return Err(e);
            }
        };
        let info = job.snapshot();
        let log = CommandLog::new(file);
        tokio::spawn(follow(job, child, output, log, live_log));
        Ok(info)
    }

    fn spawn(
        &self,
        session_id: String,
        command: String,
        cwd: String,
        log_path: &Path,
    ) -> anyhow::Result<(Arc<Job>, Child, pipe::Receiver)> {
        let mut table = self.table.lock();
        if table.closed {
            anyhow::bail!("The agent is shutting down");
        }
        table.forget_old();
        let running = table
            .jobs
            .values()
            .filter(|job| {
                let info = job.info.lock();
                info.is_running() && info.session_id == session_id
            })
            .count();
        if running >= MAX_RUNNING_PER_SESSION {
            anyhow::bail!(
                "{MAX_RUNNING_PER_SESSION} commands are already running in this conversation. Stop one first."
            );
        }

        let (reader, writer) = std::io::pipe()?;
        let output = pipe::Receiver::from_owned_fd(OwnedFd::from(reader))?;
        let child = {
            let mut bash = bash_command(&command);
            bash.stdout(writer.try_clone()?).stderr(writer);
            if !cwd.is_empty() {
                bash.current_dir(&cwd);
            }
            bash.spawn()?
        };
        let pid = child
            .id()
            .ok_or_else(|| anyhow::anyhow!("The command has no process"))?;

        let id = format!("cmd-{}", &uuid::Uuid::new_v4().simple().to_string()[..8]);
        let job = Arc::new(Job {
            pid,
            info: Mutex::new(CommandInfo {
                id: id.clone(),
                session_id,
                command,
                cwd,
                state: CommandState::Running,
                exit_code: None,
                started_at: Utc::now(),
                finished_at: None,
                log_path: log_path.to_string_lossy().into_owned(),
                last_line: String::new(),
                background: false,
                reported: false,
                hidden: false,
            }),
            recent: Mutex::default(),
            finished: watch::Sender::new(false),
            stop_requested: AtomicBool::new(false),
            killed: AtomicBool::new(false),
            look: Notify::new(),
            output_was_cut: AtomicBool::new(false),
        });
        table.jobs.insert(id, job.clone());
        Ok((job, child, output))
    }

    fn get(&self, id: &str) -> anyhow::Result<Arc<Job>> {
        self.table
            .lock()
            .jobs
            .get(id)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("There is no command `{id}`"))
    }

    pub(super) async fn wait(
        &self,
        id: &str,
        limit: Option<Duration>,
    ) -> anyhow::Result<CommandInfo> {
        let job = self.get(id)?;
        match limit {
            Some(limit) => drop(tokio::time::timeout(limit, job.wait()).await),
            None => job.wait().await,
        }
        Ok(job.snapshot())
    }

    pub(super) async fn output(&self, id: &str, max_bytes: usize) -> anyhow::Result<String> {
        let job = self.get(id)?;
        let path = job.info.lock().log_path.clone();
        let text = String::from_utf8_lossy(&tokio::fs::read(&path).await?).into_owned();
        Ok(match fs_ops::cut_head_tail(&text, max_bytes) {
            Some((head, omitted, tail)) => {
                job.output_was_cut.store(true, Ordering::Relaxed);
                fs_ops::join_head_tail(head, omitted, tail, Some(&path))
            }
            None => text,
        })
    }

    pub(super) fn list(&self, session_id: &str) -> Vec<CommandInfo> {
        let mut table = self.table.lock();
        table.forget_old();
        let mut commands: Vec<CommandInfo> = table
            .jobs
            .values()
            .filter(|job| job.info.lock().session_id == session_id)
            .map(|job| job.snapshot())
            .collect();
        drop(table);
        commands.sort_by_key(|c| c.started_at);
        commands
    }

    pub(super) async fn stop(&self, id: &str) -> anyhow::Result<CommandInfo> {
        let job = self.get(id)?;
        // Goes on if the caller gives up, or the command would escape its `SIGKILL`.
        tokio::spawn(stop_job(job.clone())).await?;
        Ok(job.snapshot())
    }

    /// Ends everything and starts nothing more.
    pub(super) async fn stop_all(&self) {
        let jobs: Vec<Arc<Job>> = {
            let mut table = self.table.lock();
            table.closed = true;
            table.jobs.values().cloned().collect()
        };
        futures_util::future::join_all(jobs.into_iter().map(stop_job)).await;
    }

    pub(super) fn mark(&self, id: &str, mark: CommandMark) -> anyhow::Result<()> {
        let job = self.get(id)?;
        let mut info = job.info.lock();
        match mark {
            CommandMark::Background => info.background = true,
            CommandMark::Reported => info.reported = true,
            CommandMark::Hidden => info.hidden = true,
            CommandMark::Dismissed => {
                if info.is_running() {
                    anyhow::bail!("`{id}` is still running");
                }
                if !job.output_was_cut.load(Ordering::Relaxed) {
                    let _ = std::fs::remove_file(&info.log_path);
                }
                drop(info);
                self.table.lock().jobs.remove(id);
            }
        }
        Ok(())
    }
}

fn group_is_alive(pid: u32) -> bool {
    i32::try_from(pid).is_ok_and(|pid| killpg(Pid::from_raw(pid), None).is_ok())
}

fn signal_group(pid: u32, signal: Signal) {
    let _ = crate::pty::registry::kill_process_group_safe(pid, signal as i32);
}

async fn stop_job(job: Arc<Job>) {
    if *job.finished.borrow() {
        return;
    }
    job.stop_requested.store(true, Ordering::Relaxed);
    signal_group(job.pid, Signal::SIGTERM);
    let deadline = tokio::time::Instant::now() + STOP_GRACE;
    while group_is_alive(job.pid) {
        if tokio::time::Instant::now() >= deadline {
            signal_group(job.pid, Signal::SIGKILL);
            job.killed.store(true, Ordering::Relaxed);
            break;
        }
        tokio::time::sleep(STOP_CHECK).await;
    }
    job.look.notify_one();
    job.wait().await;
}

/// Writes the output to the log until the command and everything it left behind are done.
async fn follow(
    job: Arc<Job>,
    mut child: Child,
    mut output: pipe::Receiver,
    mut log: CommandLog,
    live_log: LiveLog,
) {
    let mut kill_guard = ProcessGroupKillGuard(Some(job.pid));
    let mut buffer = vec![0; READ_BUFFER_BYTES];
    let mut status = None;
    let mut look = tokio::time::interval(LEFTOVER_CHECK);
    look.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    // `make &` ends its shell at once but keeps the output open: still running. A process that
    // left the group and holds the output is not waited for.
    loop {
        let gone = tokio::select! {
            read = output.read(&mut buffer) => match read {
                Ok(n) if n > 0 => {
                    write_output(&job, &mut log, &buffer[..n]).await;
                    false
                }
                _ => break,
            },
            exit = child.wait(), if status.is_none() => {
                status = Some(exit);
                false
            }
            _ = look.tick(), if status.is_some() => true,
            () = job.look.notified() => true,
        };
        if gone
            && status.is_some()
            && (job.killed.load(Ordering::Relaxed) || !group_is_alive(job.pid))
        {
            for _ in 0..MAX_LAST_READS {
                match output.try_read(&mut buffer) {
                    Ok(n) if n > 0 => write_output(&job, &mut log, &buffer[..n]).await,
                    _ => break,
                }
            }
            break;
        }
    }
    // A command may close its output and go on.
    let status = match status {
        Some(status) => status,
        None => child.wait().await,
    };
    kill_guard.disarm();
    if let Err(e) = log.finish().await {
        ::log::warn!("Could not finish the log of a command: {e}");
    }
    drop(live_log);

    {
        let mut info = job.info.lock();
        info.exit_code = Some(status.map_or(-1, exit_code_of));
        info.finished_at = Some(Utc::now());
        info.state = if job.stop_requested.load(Ordering::Relaxed) {
            CommandState::Stopped
        } else {
            CommandState::Exited
        };
    }
    job.finished.send_replace(true);
}

/// A full disk must not block the command, so the output is read on without a log.
async fn write_output(job: &Job, log: &mut CommandLog, bytes: &[u8]) {
    match log.push(bytes).await {
        Ok(text) => log::keep_recent(&mut job.recent.lock(), &text),
        Err(e) => ::log::warn!("Could not write the log of a command: {e}"),
    }
}
