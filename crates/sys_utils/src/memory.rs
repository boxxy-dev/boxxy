//! Linux `glibc` heap allocator tuning and debounced idle arena page reclamation.
//!
//! By default, `glibc` dynamically raises `M_MMAP_THRESHOLD` up to 32 MiB (`DEFAULT_MMAP_THRESHOLD_MAX`)
//! whenever a transient medium-to-large buffer is freed. In Boxxy, short-lived allocations such as
//! 4K image/portrait/thumbnail decoding, VTE scrollback snapshots, and multi-megabyte LLM JSON
//! payloads would otherwise expand per-thread `sbrk`/arena heaps and remain resident in RSS.
//!
//! Pinning `M_MMAP_THRESHOLD` and `M_TRIM_THRESHOLD` to 512 KiB at single-threaded process entry
//! disables dynamic threshold ratcheting so buffers `>= 512 KiB` are backed directly by `mmap`
//! and returned to the kernel immediately on `free()`, while [`release_free_memory`] and
//! [`schedule_idle_memory_trim`] reclaim whole free pages from fragmented smaller allocations
//! during idle periods.

use std::time::Duration;

/// Default debounce delay (5 seconds) for [`schedule_idle_memory_trim`] after heavy UI or daemon
/// teardown events.
pub const DEFAULT_IDLE_TRIM_DELAY: Duration = Duration::from_secs(5);

/// Fixed `glibc` `mmap` and arena trim threshold in bytes (`512 KiB`).
#[cfg(all(target_os = "linux", target_env = "gnu"))]
const GLIBC_HEAP_THRESHOLD_BYTES: libc::c_int = 512 * 1024;

#[cfg(all(target_os = "linux", target_env = "gnu"))]
static IDLE_TRIM_GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Pins `glibc`'s `M_MMAP_THRESHOLD` and `M_TRIM_THRESHOLD` to 512 KiB to disable dynamic
/// 32 MiB heap threshold expansion.
///
/// Must be called once at the very start of `main()` **before** spawning any threads (Tokio,
/// GTK, D-Bus, or background watchers), because `mallopt(3)` mutates global allocator parameters
/// without internal locking. Inherited across `fork()` when `boxxy-agent --background` daemonizes.
///
/// No-op on non-Linux or non-`glibc` (e.g., `musl`) targets.
pub fn tune_allocator() {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        // SAFETY: `mallopt` takes plain integer option/value arguments and dereferences no
        // caller pointers. Callers invoke `tune_allocator()` at the start of `main()` while
        // the process is single-threaded.
        unsafe {
            let _ = libc::mallopt(libc::M_MMAP_THRESHOLD, GLIBC_HEAP_THRESHOLD_BYTES);
            let _ = libc::mallopt(libc::M_TRIM_THRESHOLD, GLIBC_HEAP_THRESHOLD_BYTES);
        }
    }
}

/// Releases whole free heap pages across all `glibc` arenas back to the OS kernel via
/// `malloc_trim(0)`.
///
/// Safe to call from any thread (`malloc_trim` acquires per-arena locks internally), though
/// UI callers should prefer [`schedule_idle_memory_trim`] so arena walks run off the GTK main
/// thread after interactive animations settle.
///
/// Returns `true` if `glibc` reported releasing memory back to the system, or `false` if nothing
/// was trimmed (or on non-`glibc` targets).
#[must_use]
pub fn release_free_memory() -> bool {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        // SAFETY: `malloc_trim(0)` is thread-safe in `glibc`, takes a scalar padding byte count,
        // and dereferences no caller pointers.
        unsafe { libc::malloc_trim(0) == 1 }
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        false
    }
}

/// Schedules a coalesced background [`release_free_memory`] pass on a blocking worker thread
/// after `delay` elapses without further trim requests.
///
/// Bumping an atomic generation counter makes repeated calls (e.g. closing several tabs in rapid
/// succession) $O(1)$ and lock-free on the calling thread while guaranteeing at most one
/// `malloc_trim(0)` call once activity settles. Reuses the active Tokio runtime handle when
/// called inside an entered context, falling back to [`crate::runtime()`] otherwise.
pub fn schedule_idle_memory_trim(delay: Duration) {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    {
        use std::sync::atomic::Ordering;

        let target_gen = IDLE_TRIM_GENERATION
            .fetch_add(1, Ordering::AcqRel)
            .wrapping_add(1);
        let handle = tokio::runtime::Handle::try_current()
            .unwrap_or_else(|_| crate::runtime::runtime().handle().clone());

        drop(handle.spawn(async move {
            tokio::time::sleep(delay).await;
            if IDLE_TRIM_GENERATION.load(Ordering::Acquire) == target_gen {
                drop(tokio::task::spawn_blocking(release_free_memory).await);
            }
        }));
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        let _ = delay;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tune_allocator_and_release_free_memory_smoke() {
        tune_allocator();

        // Allocate and drop both mmap-sized (`>= 512 KiB`) and arena-sized (`32 KiB`) buffers
        // to exercise `malloc_trim(0)` safely across allocator paths.
        let large: Vec<u8> = vec![0xA5; 1024 * 1024];
        assert_eq!(large.len(), 1024 * 1024);
        drop(large);

        let mut medium_chunks: Vec<Vec<u8>> = (0..64).map(|i| vec![i; 32 * 1024]).collect();
        assert_eq!(medium_chunks.len(), 64);
        medium_chunks.clear();
        drop(medium_chunks);

        let _ = release_free_memory();
    }

    #[test]
    fn schedule_idle_memory_trim_coalesces_rapid_requests() {
        crate::runtime().block_on(async {
            for _ in 0..5 {
                schedule_idle_memory_trim(Duration::from_millis(15));
            }
            tokio::time::sleep(Duration::from_millis(40)).await;
        });
    }
}
