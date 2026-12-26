//! Global multi-threaded Tokio runtime management.
//!
//! Initialized lazily via [`OnceLock`] so daemon processes (`boxxy-agent --background`)
//! can `fork()`/`setsid()` cleanly before any Tokio worker threads are spawned.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicUsize, Ordering};
use tokio::runtime::{Builder, Runtime};

static RUNTIME: OnceLock<Runtime> = OnceLock::new();
static MAX_RUNTIME_WORKERS: AtomicUsize = AtomicUsize::new(0);

/// Sets an upper bound on the number of async worker threads spawned when [`runtime()`]
/// initializes for the first time (`0` leaves it uncapped).
///
/// Must be called before the first [`runtime()`] call in the process (`4` in `boxxy-app`,
/// `8` in `boxxy-agent`) to prevent 32-thread CPUs from fragmenting glibc per-thread
/// `malloc` arenas across idle worker threads. Explicit `TOKIO_WORKER_THREADS` overrides
/// in the environment always take precedence.
pub fn set_max_runtime_workers(max: usize) {
    MAX_RUNTIME_WORKERS.store(max, Ordering::Release);
}

/// Computes the bounded Tokio worker thread count for `available` logical CPUs and `max_cap`.
fn effective_worker_threads(available: usize, max_cap: usize) -> usize {
    let base = available.max(2);
    if max_cap == 0 {
        base
    } else if max_cap == 1 {
        1
    } else {
        base.clamp(2, max_cap)
    }
}

/// Returns the builder of every multi-threaded runtime in Boxxy, with at most `max_workers`
/// worker threads (`0` leaves it uncapped). `TOKIO_WORKER_THREADS` takes precedence.
#[must_use]
pub fn runtime_builder(thread_name: &str, max_workers: usize) -> Builder {
    // Bound I/O events per tick to 256 (matching the per-worker local queue
    // capacity) and cap busy ticks at 64 (Tokio 1.54+) so bursts of PTY/D-Bus
    // readiness do not overflow a busy worker's local queue into the global
    // injection queue.
    let mut builder = Builder::new_multi_thread();
    builder
        .enable_all()
        .max_io_events_per_tick(256)
        .max_io_events_per_busy_tick(64)
        .thread_name(thread_name);

    if max_workers > 0 && std::env::var_os("TOKIO_WORKER_THREADS").is_none() {
        let available = std::thread::available_parallelism().map_or(4, usize::from);
        builder.worker_threads(effective_worker_threads(available, max_workers));
    }
    builder
}

/// Returns a reference to the global multi-threaded Tokio runtime.
///
/// Used for background tasks (I/O, D-Bus RPC, and `spawn_blocking` CPU work)
/// to keep them off the GTK main thread.
///
/// # Panics
///
/// Panics if the OS refuses to create worker threads or the async I/O driver.
#[must_use]
pub fn runtime() -> &'static Runtime {
    RUNTIME.get_or_init(|| {
        runtime_builder("boxxy-worker", MAX_RUNTIME_WORKERS.load(Ordering::Acquire))
            .build()
            .expect("Failed to create Tokio runtime")
    })
}

/// Returns the 0-based index of the current Tokio worker thread if called
/// from within a runtime worker thread (stabilized in Tokio 1.54).
#[must_use]
pub fn current_worker_index() -> Option<usize> {
    tokio::runtime::worker_index()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effective_worker_threads_clamps_high_core_counts_and_preserves_minimum() {
        assert_eq!(effective_worker_threads(1, 4), 2);
        assert_eq!(effective_worker_threads(4, 4), 4);
        assert_eq!(effective_worker_threads(32, 4), 4);
        assert_eq!(effective_worker_threads(32, 8), 8);
        assert_eq!(effective_worker_threads(16, 0), 16);
        assert_eq!(effective_worker_threads(16, 1), 1);
    }

    #[test]
    fn test_runtime_and_worker_index() {
        assert_eq!(
            current_worker_index(),
            None,
            "current_worker_index must be None outside a Tokio worker thread"
        );
        let (worker_idx, blocking_idx) = runtime().block_on(async {
            let w = runtime()
                .spawn(async { current_worker_index() })
                .await
                .expect("spawned worker task");
            let b = runtime()
                .spawn_blocking(current_worker_index)
                .await
                .expect("spawned blocking task");
            (w, b)
        });
        assert!(
            worker_idx.is_some(),
            "current_worker_index must be Some(_) inside a multi-thread runtime worker"
        );
        assert_eq!(
            blocking_idx, None,
            "blocking pool threads are not async worker threads"
        );
    }
}
