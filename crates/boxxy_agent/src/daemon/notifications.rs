//! Bounded, edge-triggered daemon notification hub (`boxxy-agent` → `boxxy-window`).
//!
//! Ensures background daemon faults (character hot-reload syntax errors, MCP permanent
//! config/auth challenges, Ghost-Mode Dream Cycle credential errors, OS file-watcher
//! exhaustion, and legacy `< v15` database `.bak` resets) surface cleanly in the UI:
//! - **Edge-triggered latching:** Identical repeated faults under the same `dedup_key`
//!   never spam D-Bus or stack duplicate toasts.
//! - **Ghost-Mode / Startup queuing:** When no UI window is attached (`is_ghost == true`),
//!   notifications are coalesced in-place in a bounded 16-slot FIFO queue and drained via
//!   `take_pending_notifications()` once a window connects.
//! - **Self-healing recovery:** Calling `clear_fault` (or `retain_faults_with_prefix`)
//!   removes both the latch and any still-undrained Ghost-Mode entry so transient problems
//!   that resolved before the user opened a window never show stale warnings.

use boxxy_claw_protocol::{DaemonNotification, DaemonNotificationLevel, DaemonNotificationTarget};
use parking_lot::Mutex;
use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use zbus::Connection;

pub const MAX_PENDING_NOTIFICATIONS: usize = 16;

const MAX_MESSAGE_CHARS: usize = 180;

#[derive(Default)]
struct HubInner {
    /// Active fault latches mapping `dedup_key -> (title, message)` so steady-state
    /// polling loops only emit when a fault first appears or its message changes.
    active_faults: HashMap<String, (String, String)>,
    /// Notifications queued while `is_ghost` was true (startup or Ghost Mode),
    /// coalesced in-place by `dedup_key` and bounded at [`MAX_PENDING_NOTIFICATIONS`].
    pending: VecDeque<DaemonNotification>,
}

#[derive(Clone, Default)]
pub struct NotificationHub {
    inner: Arc<Mutex<HubInner>>,
}

impl NotificationHub {
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Records an edge-triggered fault or one-shot notice.
    ///
    /// Returns `Some(DaemonNotification)` strictly when a UI client is currently attached
    /// (`!is_ghost`) and the notification is new or changed; returns `None` when suppressed
    /// as a duplicate or queued for Ghost Mode / startup drain.
    pub fn record_fault(
        &self,
        is_ghost: bool,
        mut notif: DaemonNotification,
    ) -> Option<DaemonNotification> {
        notif.message = truncate_notification_message(&notif.message);
        let fingerprint = (notif.title.clone(), notif.message.clone());

        let mut inner = self.inner.lock();
        if inner.active_faults.get(&notif.dedup_key) == Some(&fingerprint) {
            return None;
        }
        inner
            .active_faults
            .insert(notif.dedup_key.clone(), fingerprint);

        if is_ghost {
            upsert_bounded(&mut inner.pending, notif);
            None
        } else {
            inner.pending.retain(|n| n.dedup_key != notif.dedup_key);
            Some(notif)
        }
    }

    /// Clears a previously latched fault (and drops any undrained Ghost-Mode notification
    /// with the same `dedup_key`) when the underlying subsystem recovers.
    pub fn clear_fault(&self, dedup_key: &str) {
        let mut inner = self.inner.lock();
        inner.active_faults.remove(dedup_key);
        inner.pending.retain(|n| n.dedup_key != dedup_key);
    }

    /// Clears any latched or queued faults starting with `prefix` whose key is no longer
    /// in `still_failing_keys` (used to reconcile multi-server MCP fault states).
    pub fn retain_faults_with_prefix(&self, prefix: &str, still_failing_keys: &HashSet<String>) {
        let mut inner = self.inner.lock();
        inner
            .active_faults
            .retain(|k, _| !k.starts_with(prefix) || still_failing_keys.contains(k));
        inner.pending.retain(|n| {
            !n.dedup_key.starts_with(prefix) || still_failing_keys.contains(&n.dedup_key)
        });
    }

    /// Drains all notifications queued before a UI window attached.
    /// Keeps `active_faults` intact so ongoing faults do not immediately re-fire.
    #[must_use]
    pub fn take_pending(&self) -> Vec<DaemonNotification> {
        let mut inner = self.inner.lock();
        inner.pending.drain(..).collect()
    }

    /// Records `notif` and emits `DaemonNotification` on `/dev/boxxy/Agent` when a UI
    /// client is attached (`!is_ghost` and `conn.is_some()`), or queues it otherwise.
    pub async fn notify_fault(
        &self,
        conn: Option<&Connection>,
        is_ghost: bool,
        notif: DaemonNotification,
    ) {
        let treat_as_ghost = is_ghost || conn.is_none_or(Connection::is_closed);
        let Some(to_emit) = self.record_fault(treat_as_ghost, notif) else {
            return;
        };
        if let Some(conn) = conn
            && let Ok(json) = serde_json::to_string(&to_emit)
        {
            let _ = conn
                .emit_signal(
                    Option::<zbus::names::BusName<'_>>::None,
                    "/dev/boxxy/Agent",
                    "dev.boxxy.BoxxyTerminal.Agent",
                    "DaemonNotification",
                    &(json,),
                )
                .await;
        }
    }
}

fn upsert_bounded(queue: &mut VecDeque<DaemonNotification>, notif: DaemonNotification) {
    if let Some(existing) = queue.iter_mut().find(|n| n.dedup_key == notif.dedup_key) {
        *existing = notif;
        return;
    }
    if queue.len() >= MAX_PENDING_NOTIFICATIONS {
        queue.pop_front();
    }
    queue.push_back(notif);
}

#[must_use]
pub fn truncate_notification_message(raw: &str) -> String {
    let single_line = raw
        .lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
    if single_line.chars().count() <= MAX_MESSAGE_CHARS {
        return single_line;
    }
    let truncated: String = single_line.chars().take(MAX_MESSAGE_CHARS - 1).collect();
    format!("{}…", truncated.trim_end())
}

/// Synchronizes MCP permanent config/auth fault notifications with `McpClientManager`.
pub async fn sync_mcp_fault_notifications(
    hub: &NotificationHub,
    conn: Option<&Connection>,
    is_ghost: bool,
) {
    let permanent = boxxy_claw::permanent_mcp_failures().await;
    let active_keys: HashSet<String> = permanent
        .iter()
        .map(|(name, _)| format!("mcp:fault:{name}"))
        .collect();

    hub.retain_faults_with_prefix("mcp:fault:", &active_keys);

    for (server_name, err_msg) in permanent {
        let notif = DaemonNotification::new(
            format!("mcp:fault:{server_name}"),
            DaemonNotificationLevel::Error,
            format!("MCP '{server_name}' Error"),
            err_msg,
        )
        .with_action(
            "MCP Settings",
            DaemonNotificationTarget::OpenPreferencesPage("mcp".to_string()),
        );
        hub.notify_fault(conn, is_ghost, notif).await;
    }
}

/// Checks whether the `SkillRegistry` watcher hit OS `inotify` limits and emits once if so.
pub async fn check_skill_watcher_limit_notification(
    hub: &NotificationHub,
    conn: Option<&Connection>,
    is_ghost: bool,
) {
    if boxxy_claw::registry::skills::take_skill_watch_limit_exhausted() {
        let notif = DaemonNotification::new(
            "watcher:skills-limit",
            DaemonNotificationLevel::Warning,
            "Skill Auto-Reload Paused",
            "Reached Linux file watch limit (fs.inotify.max_user_watches).",
        );
        hub.notify_fault(conn, is_ghost, notif).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_notif(key: &str, msg: &str) -> DaemonNotification {
        DaemonNotification::new(key, DaemonNotificationLevel::Warning, "Alert", msg)
    }

    #[test]
    fn edge_latch_suppresses_duplicates_until_changed_or_cleared() {
        let hub = NotificationHub::new();

        // First live fault emits immediately.
        let first = hub.record_fault(false, sample_notif("char:reload", "invalid TOML at line 3"));
        assert!(first.is_some());

        // Identical repeat is suppressed.
        let dup = hub.record_fault(false, sample_notif("char:reload", "invalid TOML at line 3"));
        assert!(dup.is_none());

        // Different error message under the same key emits the updated diagnostic.
        let updated =
            hub.record_fault(false, sample_notif("char:reload", "invalid TOML at line 9"));
        assert!(updated.is_some());

        // Clearing the fault allows the original message to emit again if re-introduced.
        hub.clear_fault("char:reload");
        let after_clear =
            hub.record_fault(false, sample_notif("char:reload", "invalid TOML at line 9"));
        assert!(after_clear.is_some());
    }

    #[test]
    fn ghost_mode_coalesces_by_key_bounds_capacity_and_self_heals_on_recovery() {
        let hub = NotificationHub::new();

        // Fault occurs in Ghost Mode, updates in-place, then recovers before UI opens.
        assert!(
            hub.record_fault(true, sample_notif("dream:auth", "401 v1"))
                .is_none()
        );
        assert!(
            hub.record_fault(true, sample_notif("dream:auth", "401 v2"))
                .is_none()
        );
        hub.clear_fault("dream:auth");
        assert!(
            hub.take_pending().is_empty(),
            "recovered Ghost-Mode fault must not bother the user on next launch"
        );

        // Queue bounds at MAX_PENDING_NOTIFICATIONS (16), evicting oldest FIFO while preserving order.
        for idx in 0..20 {
            let _ = hub.record_fault(
                true,
                sample_notif(&format!("fault:{idx}"), &format!("msg {idx}")),
            );
        }
        let drained = hub.take_pending();
        assert_eq!(drained.len(), MAX_PENDING_NOTIFICATIONS);
        assert_eq!(drained.first().unwrap().dedup_key, "fault:4");
        assert_eq!(drained.last().unwrap().dedup_key, "fault:19");

        // Ongoing fault whose startup notice was already drained must not immediately re-fire.
        assert!(
            hub.record_fault(false, sample_notif("fault:19", "msg 19"))
                .is_none()
        );
    }

    #[test]
    fn retain_faults_with_prefix_clears_resolved_servers_only() {
        let hub = NotificationHub::new();
        let _ = hub.record_fault(true, sample_notif("mcp:fault:alpha", "401"));
        let _ = hub.record_fault(true, sample_notif("mcp:fault:beta", "403"));
        let _ = hub.record_fault(true, sample_notif("char:reload", "syntax error"));

        let mut keep = HashSet::new();
        keep.insert("mcp:fault:beta".to_string());
        hub.retain_faults_with_prefix("mcp:fault:", &keep);

        let drained = hub.take_pending();
        let keys: Vec<&str> = drained.iter().map(|n| n.dedup_key.as_str()).collect();
        assert_eq!(keys, vec!["mcp:fault:beta", "char:reload"]);
    }
}
