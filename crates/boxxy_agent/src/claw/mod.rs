use crate::core::state::AgentState;
use crate::ipc::claw::AgentClawError;
use boxxy_claw_protocol::{ClawEnvironment, CommandInfo, CommandMark, ProcessSample};
use std::process::{ExitStatus, Stdio};
use std::time::Duration;
use tokio::process::Command;
use zbus::interface;

mod fs_ops;
mod jobs;
pub mod notifier;
pub mod registry;
pub mod sysinfo_sampler;

pub use registry::CharacterRegistry;
pub use sysinfo_sampler::SystemSampler;

#[derive(Clone)]
pub struct ClawSubsystem {
    state: AgentState,
    sampler: SystemSampler,
    jobs: jobs::Jobs,
}

impl ClawSubsystem {
    pub fn new(state: AgentState) -> Self {
        Self {
            state,
            sampler: SystemSampler::new(),
            jobs: jobs::Jobs::default(),
        }
    }

    /// Ends the commands of all conversations before the daemon ends or replaces itself.
    pub async fn stop_all_commands(&self) {
        self.jobs.stop_all().await;
    }
}

const EXEC_SHELL_TIMEOUT_SECS: u64 = 180;

/// Ensures an entire spawned process group (`-pgid`) is terminated with `SIGKILL`
/// if `exec_shell` times out, or its future or the reader of a started command is dropped,
/// preventing orphaned `cargo` / `rustc` / `pytest` child processes.
struct ProcessGroupKillGuard(Option<u32>);

impl ProcessGroupKillGuard {
    fn disarm(&mut self) {
        self.0 = None;
    }
}

impl Drop for ProcessGroupKillGuard {
    fn drop(&mut self) {
        if let Some(pid) = self.0.take() {
            let _ = crate::pty::registry::kill_process_group_safe(pid, libc::SIGKILL);
        }
    }
}

/// `bash -c` in its own process group, without input and without the daemon's open files.
fn bash_command(command: &str) -> Command {
    let mut bash = Command::new("bash");
    bash.arg("-c")
        .arg(command)
        .stdin(Stdio::null())
        .process_group(0)
        .kill_on_drop(true);
    unsafe {
        bash.pre_exec(|| {
            let _ = libc::syscall(
                libc::SYS_close_range,
                3 as libc::c_uint,
                libc::c_uint::MAX,
                libc::CLOSE_RANGE_CLOEXEC as libc::c_uint,
            );
            Ok(())
        });
    }
    bash
}

fn exit_code_of(status: ExitStatus) -> i32 {
    use std::os::unix::process::ExitStatusExt;
    status
        .code()
        .or_else(|| status.signal().map(|sig| 128 + sig))
        .unwrap_or(-1)
}

#[async_trait::async_trait]
impl ClawEnvironment for ClawSubsystem {
    async fn exec_shell(&self, command: String) -> anyhow::Result<(i32, String, String)> {
        let child = bash_command(&command)
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;

        let mut pg_guard = ProcessGroupKillGuard(child.id());

        match tokio::time::timeout(
            std::time::Duration::from_secs(EXEC_SHELL_TIMEOUT_SECS),
            child.wait_with_output(),
        )
        .await
        {
            Ok(Ok(output)) => {
                pg_guard.disarm();
                let stdout = fs_ops::truncate_head_tail(
                    &String::from_utf8_lossy(&output.stdout),
                    fs_ops::EXEC_SHELL_MAX_OUTPUT_BYTES,
                )
                .await;
                let stderr = fs_ops::truncate_head_tail(
                    &String::from_utf8_lossy(&output.stderr),
                    fs_ops::EXEC_SHELL_MAX_OUTPUT_BYTES,
                )
                .await;
                Ok((exit_code_of(output.status), stdout, stderr))
            }
            Ok(Err(e)) => Err(e.into()),
            Err(_) => Ok((
                124,
                String::new(),
                format!(
                    "[ERROR: Command timed out after {EXEC_SHELL_TIMEOUT_SECS} seconds and its process group was terminated.]"
                ),
            )),
        }
    }

    async fn spawn_detached(&self, command: String, cwd: String) -> anyhow::Result<u32> {
        use tokio::io::AsyncReadExt;

        if !std::path::Path::new(&cwd).exists() {
            return Err(anyhow::anyhow!("Working directory does not exist: {cwd}"));
        }

        let mut child = unsafe {
            Command::new("bash")
                .arg("-c")
                .arg(&command)
                .current_dir(&cwd)
                .stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .pre_exec(|| {
                    nix::unistd::setsid().map_err(std::io::Error::from)?;
                    let _ = libc::syscall(
                        libc::SYS_close_range,
                        3 as libc::c_uint,
                        libc::c_uint::MAX,
                        libc::CLOSE_RANGE_CLOEXEC as libc::c_uint,
                    );
                    Ok(())
                })
                .spawn()?
        };

        let pid = child.id().unwrap_or(0);
        let mut stderr = child.stderr.take();

        tokio::select! {
            result = child.wait() => {
                let status = result?;
                if !status.success() {
                    let mut err_bytes = Vec::new();
                    if let Some(ref mut err) = stderr {
                        let _ = err.take(8192).read_to_end(&mut err_bytes).await;
                    }
                    let stderr_str = String::from_utf8_lossy(&err_bytes).to_string();
                    return Err(anyhow::anyhow!("Process exited immediately: {stderr_str}"));
                }
                // Exited with code 0 immediately — launcher script pattern, still valid
                Ok(pid)
            }
            () = tokio::time::sleep(std::time::Duration::from_millis(250)) => {
                // Still running after 250ms. Drain stderr to `sink()` in the background
                // instead of dropping the pipe read-end (which would send SIGPIPE/EPIPE
                // to the detached process on its next stderr write), then reap on exit.
                tokio::spawn(async move {
                    if let Some(mut err) = stderr {
                        let _ = tokio::io::copy(&mut err, &mut tokio::io::sink()).await;
                    }
                    let _ = child.wait().await;
                });
                Ok(pid)
            }
        }
    }

    async fn read_file(
        &self,
        path: String,
        start_line: u32,
        end_line: u32,
    ) -> anyhow::Result<String> {
        fs_ops::read_file(path, start_line, end_line).await
    }

    async fn write_file(&self, path: String, content: String) -> anyhow::Result<()> {
        fs_ops::write_file(path, content).await
    }

    async fn list_directory(&self, path: String) -> anyhow::Result<Vec<(String, bool, u64)>> {
        fs_ops::list_directory(path).await
    }

    async fn delete_file(&self, path: String) -> anyhow::Result<()> {
        fs_ops::delete_file(path).await
    }

    async fn get_system_info(&self) -> anyhow::Result<String> {
        let sampler = self.sampler.clone();
        tokio::task::spawn_blocking(move || sampler.collect_system_info_json()).await?
    }

    async fn list_processes(&self) -> anyhow::Result<Vec<ProcessSample>> {
        let sampler = self.sampler.clone();
        tokio::task::spawn_blocking(move || sampler.collect_processes()).await?
    }

    async fn kill_process(&self, pid: u32, signal: i32) -> anyhow::Result<()> {
        let raw_pid = i32::try_from(pid)
            .map_err(|_| anyhow::anyhow!("Invalid PID {pid}: exceeds maximum positive pid_t"))?;
        // Guard against signaling process groups (pid <= 0), init (pid == 1),
        // kill(-1) (which signals every user process on the system), or the daemon itself.
        if raw_pid <= 1 || pid == std::process::id() {
            return Err(anyhow::anyhow!(
                "Refusing to signal protected or invalid PID {pid}"
            ));
        }
        if crate::pty::registry::validate_user_signal(signal).is_err() {
            return Err(anyhow::anyhow!("Invalid signal number: {signal}"));
        }

        crate::pty::registry::kill_process_safe(pid, signal)
            .map_err(|err| anyhow::anyhow!("Failed to kill process {pid}: {err}"))
    }

    async fn get_clipboard(&self) -> anyhow::Result<String> {
        tokio::task::spawn_blocking(|| {
            let mut clipboard = arboard::Clipboard::new()?;
            let text = clipboard.get_text()?;
            Ok(text)
        })
        .await?
    }

    async fn set_clipboard(&self, text: String) -> anyhow::Result<()> {
        tokio::task::spawn_blocking(move || {
            let mut clipboard = arboard::Clipboard::new()?;
            clipboard.set_text(text)?;
            Ok(())
        })
        .await?
    }

    async fn list_detached_shells(
        &self,
    ) -> anyhow::Result<Vec<(u32, String, u64, String, String, bool)>> {
        let list = crate::pty::query_detached_sessions_detailed(&self.state.pty_registry).await;
        Ok(list
            .into_iter()
            .map(|s| {
                (
                    s.pid,
                    s.pane_id,
                    s.idle_secs,
                    s.cwd,
                    s.foreground_process,
                    s.waiting_for_input,
                )
            })
            .collect())
    }

    async fn foreground_process(&self, pane_id: String) -> Option<String> {
        let (pid, _) = self
            .state
            .pty_registry
            .find_pid_by_pane_id(&pane_id)
            .await?;
        crate::pty::procfs::get_foreground_process(pid).ok()
    }

    async fn start_command(
        &self,
        session_id: String,
        command: String,
        cwd: String,
    ) -> anyhow::Result<CommandInfo> {
        self.jobs.start(session_id, command, cwd).await
    }

    async fn wait_command(
        &self,
        id: String,
        limit: Option<Duration>,
    ) -> anyhow::Result<CommandInfo> {
        self.jobs.wait(&id, limit).await
    }

    async fn command_output(&self, id: String, max_bytes: usize) -> anyhow::Result<String> {
        self.jobs.output(&id, max_bytes).await
    }

    async fn list_commands(&self, session_id: String) -> anyhow::Result<Vec<CommandInfo>> {
        Ok(self.jobs.list(&session_id))
    }

    async fn stop_command(&self, id: String) -> anyhow::Result<CommandInfo> {
        self.jobs.stop(&id).await
    }

    async fn mark_command(&self, id: String, mark: CommandMark) -> anyhow::Result<()> {
        self.jobs.mark(&id, mark)
    }
}

#[interface(name = "dev.boxxy.BoxxyTerminal.Agent.Claw")]
impl ClawSubsystem {
    async fn exec_shell(&self, command: String) -> Result<(i32, String, String), AgentClawError> {
        ClawEnvironment::exec_shell(self, command)
            .await
            .map_err(AgentClawError::from_anyhow)
    }

    async fn spawn_detached(&self, command: String, cwd: String) -> Result<u32, AgentClawError> {
        ClawEnvironment::spawn_detached(self, command, cwd)
            .await
            .map_err(AgentClawError::from_anyhow)
    }

    async fn read_file(
        &self,
        path: String,
        start_line: u32,
        end_line: u32,
    ) -> Result<String, AgentClawError> {
        ClawEnvironment::read_file(self, path, start_line, end_line)
            .await
            .map_err(AgentClawError::from_anyhow)
    }

    async fn write_file(&self, path: String, content: String) -> Result<(), AgentClawError> {
        ClawEnvironment::write_file(self, path, content)
            .await
            .map_err(AgentClawError::from_anyhow)
    }

    async fn list_directory(
        &self,
        path: String,
    ) -> Result<Vec<(String, bool, u64)>, AgentClawError> {
        ClawEnvironment::list_directory(self, path)
            .await
            .map_err(AgentClawError::from_anyhow)
    }

    async fn delete_file(&self, path: String) -> Result<(), AgentClawError> {
        ClawEnvironment::delete_file(self, path)
            .await
            .map_err(AgentClawError::from_anyhow)
    }

    async fn get_system_info(&self) -> Result<String, AgentClawError> {
        ClawEnvironment::get_system_info(self)
            .await
            .map_err(AgentClawError::from_anyhow)
    }

    async fn list_processes(&self) -> Result<String, AgentClawError> {
        let processes = ClawEnvironment::list_processes(self)
            .await
            .map_err(AgentClawError::from_anyhow)?;
        serde_json::to_string(&processes)
            .map_err(|e| AgentClawError::ExecutionFailed(e.to_string()))
    }

    async fn kill_process(&self, pid: u32, signal: i32) -> Result<(), AgentClawError> {
        ClawEnvironment::kill_process(self, pid, signal)
            .await
            .map_err(AgentClawError::from_anyhow)
    }

    async fn get_clipboard(&self) -> Result<String, AgentClawError> {
        ClawEnvironment::get_clipboard(self)
            .await
            .map_err(AgentClawError::from_anyhow)
    }

    async fn set_clipboard(&self, text: String) -> Result<(), AgentClawError> {
        ClawEnvironment::set_clipboard(self, text)
            .await
            .map_err(AgentClawError::from_anyhow)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn kill_process_rejects_dangerous_pids_and_signals() {
        let sub = ClawSubsystem::new(AgentState::new());
        // pid 0 (process group), pid 1 (init), u32::MAX (-1 = all user processes), and self PID
        assert!(
            ClawEnvironment::kill_process(&sub, 0, libc::SIGTERM)
                .await
                .is_err()
        );
        assert!(
            ClawEnvironment::kill_process(&sub, 1, libc::SIGTERM)
                .await
                .is_err()
        );
        assert!(
            ClawEnvironment::kill_process(&sub, u32::MAX, libc::SIGTERM)
                .await
                .is_err()
        );
        assert!(
            ClawEnvironment::kill_process(&sub, std::process::id(), libc::SIGTERM)
                .await
                .is_err()
        );
        assert!(ClawEnvironment::kill_process(&sub, 99999, 0).await.is_err());
        assert!(
            ClawEnvironment::kill_process(&sub, 99999, -9)
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn spawn_detached_survives_stderr_writes_after_window() {
        let sub = ClawSubsystem::new(AgentState::new());
        let tmp = tempfile::tempdir().unwrap();
        let marker = tmp.path().join("survived.txt");

        // Write to stderr AFTER the 250ms window (at 350ms), then create marker file.
        // Without background stderr draining, the write at 350ms receives EPIPE/SIGPIPE.
        let cmd = format!(
            "set -e; sleep 0.35; echo 'post-window stderr log' >&2; printf 'ok' > '{}'",
            marker.display()
        );
        let pid =
            ClawEnvironment::spawn_detached(&sub, cmd, tmp.path().to_string_lossy().into_owned())
                .await
                .expect("spawn_detached should succeed");
        assert!(pid > 0);

        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        let written = tokio::fs::read_to_string(&marker).await.unwrap_or_default();
        assert_eq!(written, "ok");
    }
}
