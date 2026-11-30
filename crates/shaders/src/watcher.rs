use notify_debouncer_mini::{
    Config, DebounceEventResult, DebouncedEventBatch, DebouncedEventKind, Debouncer,
    new_debouncer_opt,
    notify::{EventKindMask, RecommendedWatcher, RecursiveMode},
};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::sync::mpsc;

const SHADER_DEBOUNCE_TIMEOUT: Duration = Duration::from_millis(150);

/// Handle keeping the live `<config_dir>/shaders/` filesystem watcher active.
///
/// Dropping this handle cleanly stops the underlying `inotify` / `kqueue` watcher.
pub struct ShaderWatcherGuard {
    _debouncer: Debouncer<RecommendedWatcher>,
}

fn is_relevant_shader_event_path(shaders_dir: &Path, path: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(shaders_dir) else {
        return false;
    };
    if rel.as_os_str().is_empty() {
        return true;
    }
    for comp in rel.components() {
        let std::path::Component::Normal(seg) = comp else {
            return false;
        };
        let Some(s) = seg.to_str() else {
            return false;
        };
        if s.starts_with('.') || s.ends_with('~') {
            return false;
        }
    }
    path.extension()
        .and_then(OsStr::to_str)
        .is_some_and(|ext| {
            ext.eq_ignore_ascii_case("glsl")
                || ext.eq_ignore_ascii_case("png")
                || ext.eq_ignore_ascii_case("jpg")
                || ext.eq_ignore_ascii_case("jpeg")
                || ext.eq_ignore_ascii_case("webp")
        })
}

/// Spawns a 150 ms debounced watcher over `shaders_dir`, emitting settled batches of
/// changed relative paths on the returned channel.
#[must_use]
pub fn spawn_shader_watcher(
    shaders_dir: &Path,
) -> Option<(ShaderWatcherGuard, mpsc::UnboundedReceiver<Vec<PathBuf>>)> {
    let _ = crate::catalog::ensure_shaders_dir_in(shaders_dir);
    let (tx, rx) = mpsc::unbounded_channel::<Vec<PathBuf>>();
    let root_for_cb = shaders_dir.to_path_buf();

    let config = Config::default()
        .with_timeout(SHADER_DEBOUNCE_TIMEOUT)
        .with_notify_config(
            notify_debouncer_mini::notify::Config::default()
                .with_event_kinds(EventKindMask::CORE),
        );

    let mut debouncer = new_debouncer_opt(config, move |res: DebounceEventResult| {
        let Ok(batch) = res else {
            return;
        };
        match batch {
            DebouncedEventBatch::Rescan => {
                let _ = tx.send(Vec::new());
            }
            DebouncedEventBatch::Events(events) => {
                let mut changed = Vec::new();
                for ev in events {
                    if ev.kind == DebouncedEventKind::AnyContinuous {
                        continue;
                    }
                    if is_relevant_shader_event_path(&root_for_cb, &ev.path) {
                        if let Ok(rel) = ev.path.strip_prefix(&root_for_cb) {
                            changed.push(rel.to_path_buf());
                        } else {
                            changed.push(ev.path);
                        }
                    }
                }
                if !changed.is_empty() {
                    changed.sort();
                    changed.dedup();
                    let _ = tx.send(changed);
                }
            }
            _ => {}
        }
    })
    .ok()?;

    debouncer
        .watcher()
        .watch(shaders_dir, RecursiveMode::Recursive)
        .ok()?;

    Some((
        ShaderWatcherGuard {
            _debouncer: debouncer,
        },
        rx,
    ))
}
