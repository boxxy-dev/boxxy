//! The thread that all pane shells are started from.
//!
//! Shells ask for `SIGHUP` when their parent dies (`PR_SET_PDEATHSIG`), and to the kernel that is
//! the thread that started them. `exec()` ends every thread but the one that calls it, so the
//! daemon also has to reload itself from here: from any other thread it would hang up the shells.

use std::sync::LazyLock;
use std::sync::mpsc::{Sender, channel};

type Job = Box<dyn FnOnce() + Send>;

static JOBS: LazyLock<Sender<Job>> = LazyLock::new(|| {
    let (jobs, queue) = channel::<Job>();
    std::thread::Builder::new()
        .name("shell-parent".to_string())
        .spawn(move || {
            // The sender is static, so this thread lives as long as the process.
            for job in queue {
                job();
            }
        })
        .expect("start the shell-parent thread");
    jobs
});

/// Runs `job` on the thread, inside the caller's Tokio runtime. `None` if it panicked.
pub(crate) async fn run<T: Send + 'static>(job: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    let runtime = tokio::runtime::Handle::current();
    let (done, result) = tokio::sync::oneshot::channel();
    let job = move || {
        let _runtime = runtime.enter();
        if let Ok(value) = std::panic::catch_unwind(std::panic::AssertUnwindSafe(job)) {
            let _ = done.send(value);
        }
    };
    JOBS.send(Box::new(job)).ok()?;
    result.await.ok()
}

#[cfg(test)]
mod tests {
    use super::run;

    #[tokio::test(flavor = "multi_thread")]
    async fn every_job_runs_on_the_same_thread_also_after_a_panic() {
        let first = run(|| std::thread::current().id()).await.expect("runs");
        assert_ne!(first, std::thread::current().id());
        assert_eq!(run(|| panic!("a job failed")).await, None::<()>);
        let other = tokio::spawn(run(|| std::thread::current().id()));
        assert_eq!(other.await.expect("task"), Some(first));
        let child = run(|| tokio::process::Command::new("true").spawn()).await;
        let status = child.expect("runs").expect("spawns").wait().await;
        assert!(status.expect("exits").success());
    }
}
