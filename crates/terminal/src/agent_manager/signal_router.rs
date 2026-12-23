//! Thread-safe, lock-free-await `SignalRouter<K, V>` for $O(1)$ D-Bus signal multiplexing.

#![forbid(unsafe_code)]

use std::collections::HashMap;
use std::hash::Hash;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use parking_lot::Mutex;

static NEXT_SUBSCRIPTION_ID: AtomicU64 = AtomicU64::new(1);

const MAX_CAPTURE_EVENTS: usize = 256;

/// RAII guard that removes a registered listener from its [`SignalRouter`]
/// as soon as the owning pane or subscriber is dropped.
pub struct SubscriptionGuard {
    cleanup: Option<Box<dyn FnOnce() + Send>>,
}

impl SubscriptionGuard {
    pub fn new(cleanup: impl FnOnce() + Send + 'static) -> Self {
        Self {
            cleanup: Some(Box::new(cleanup)),
        }
    }
}

impl Drop for SubscriptionGuard {
    fn drop(&mut self) {
        if let Some(cleanup) = self.cleanup.take() {
            cleanup();
        }
    }
}

struct RouterInner<K, V> {
    subscribers: HashMap<K, Vec<(u64, async_channel::Sender<V>)>>,
    captures: HashMap<u64, Vec<(K, V)>>,
}

/// Short-lived RAII capture handle created before an async D-Bus claim/reattach RPC
/// whose target `session_id` is returned by the RPC itself. Any unmatched signals
/// arriving while the RPC is in flight are buffered and atomically replayed in FIFO
/// order when [`Self::subscribe_with_sender`] completes (or discarded if dropped on error).
pub struct PendingCaptureGuard<K, V>
where
    K: Eq + Hash + Clone + Send + 'static,
    V: Clone + Send + 'static,
{
    capture_id: u64,
    inner: Arc<Mutex<RouterInner<K, V>>>,
    consumed: bool,
}

impl<K, V> PendingCaptureGuard<K, V>
where
    K: Eq + Hash + Clone + Send + 'static,
    V: Clone + Send + 'static,
{
    pub fn subscribe_with_sender(
        mut self,
        key: K,
        tx: async_channel::Sender<V>,
    ) -> SubscriptionGuard {
        self.consumed = true;
        let sub_id = NEXT_SUBSCRIPTION_ID.fetch_add(1, Ordering::Relaxed);
        {
            let mut state = self.inner.lock();
            if let Some(buffered) = state.captures.remove(&self.capture_id) {
                for (k, v) in buffered {
                    if k == key {
                        let _ = tx.try_send(v);
                    }
                }
            }
            state
                .subscribers
                .entry(key.clone())
                .or_default()
                .push((sub_id, tx));
        }

        let inner = self.inner.clone();
        SubscriptionGuard::new(move || {
            let mut state = inner.lock();
            if let Some(list) = state.subscribers.get_mut(&key) {
                list.retain(|(id, _)| *id != sub_id);
                if list.is_empty() {
                    state.subscribers.remove(&key);
                }
            }
        })
    }
}

impl<K, V> Drop for PendingCaptureGuard<K, V>
where
    K: Eq + Hash + Clone + Send + 'static,
    V: Clone + Send + 'static,
{
    fn drop(&mut self) {
        if !self.consumed {
            self.inner.lock().captures.remove(&self.capture_id);
        }
    }
}

/// Thread-safe, lock-free-await signal router that multiplexes a single D-Bus
/// signal stream to keyed per-pane channels.
pub struct SignalRouter<K, V> {
    inner: Arc<Mutex<RouterInner<K, V>>>,
}

impl<K, V> Clone for SignalRouter<K, V> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
        }
    }
}

impl<K, V> Default for SignalRouter<K, V>
where
    K: Eq + Hash + Clone + Send + 'static,
    V: Clone + Send + 'static,
{
    fn default() -> Self {
        Self::new()
    }
}

impl<K, V> SignalRouter<K, V>
where
    K: Eq + Hash + Clone + Send + 'static,
    V: Clone + Send + 'static,
{
    #[must_use]
    pub fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(RouterInner {
                subscribers: HashMap::new(),
                captures: HashMap::new(),
            })),
        }
    }

    /// Starts buffering unmatched signals while an async claim/reattach RPC is in flight
    /// so signals overtaking the method reply are replayed losslessly upon subscription.
    #[must_use]
    pub fn begin_capture(&self) -> PendingCaptureGuard<K, V> {
        let capture_id = NEXT_SUBSCRIPTION_ID.fetch_add(1, Ordering::Relaxed);
        self.inner.lock().captures.insert(capture_id, Vec::new());
        PendingCaptureGuard {
            capture_id,
            inner: self.inner.clone(),
            consumed: false,
        }
    }

    /// Registers an existing `Sender<V>` under `key` and returns an RAII
    /// [`SubscriptionGuard`] that removes it on drop.
    #[must_use]
    pub fn subscribe_with_sender(&self, key: K, tx: async_channel::Sender<V>) -> SubscriptionGuard {
        let sub_id = NEXT_SUBSCRIPTION_ID.fetch_add(1, Ordering::Relaxed);
        {
            let mut state = self.inner.lock();
            state
                .subscribers
                .entry(key.clone())
                .or_default()
                .push((sub_id, tx));
        }

        let inner = self.inner.clone();
        SubscriptionGuard::new(move || {
            let mut state = inner.lock();
            if let Some(list) = state.subscribers.get_mut(&key) {
                list.retain(|(id, _)| *id != sub_id);
                if list.is_empty() {
                    state.subscribers.remove(&key);
                }
            }
        })
    }

    /// Creates a new unbounded channel, registers its `Sender` under `key`,
    /// and returns `(Receiver<V>, SubscriptionGuard)`.
    #[must_use]
    pub fn subscribe(&self, key: K) -> (async_channel::Receiver<V>, SubscriptionGuard) {
        let (tx, rx) = async_channel::unbounded();
        let guard = self.subscribe_with_sender(key, tx);
        (rx, guard)
    }

    /// Dispatches `value` to all active subscribers for `key`, purging any closed
    /// channels, or buffers it into active pending captures if no live subscriber
    /// is registered yet.
    pub fn dispatch(&self, key: &K, value: V) {
        let mut state = self.inner.lock();
        let mut delivered = false;
        if let Some(list) = state.subscribers.get_mut(key) {
            list.retain(|(_, tx)| {
                if !tx.is_closed() && tx.try_send(value.clone()).is_ok() {
                    delivered = true;
                    true
                } else {
                    false
                }
            });
            if list.is_empty() {
                state.subscribers.remove(key);
            }
        }
        if !delivered && !state.captures.is_empty() {
            for buf in state.captures.values_mut() {
                if buf.len() < MAX_CAPTURE_EVENTS {
                    buf.push((key.clone(), value.clone()));
                }
            }
        }
    }

    /// Dispatches `value` once and removes all subscribers for `key` (e.g. `Exited`).
    pub fn dispatch_once(&self, key: &K, value: V) {
        let removed = self.inner.lock().subscribers.remove(key);
        if let Some(list) = removed {
            for (_, tx) in list {
                let _ = tx.try_send(value.clone());
            }
        }
    }

    /// Removes all subscribers for `key` (dropping their `Sender`s).
    pub fn remove_key(&self, key: &K) {
        self.inner.lock().subscribers.remove(key);
    }

    /// Returns a snapshot of keys that currently have at least one live subscriber.
    #[must_use]
    pub fn active_keys(&self) -> Vec<K> {
        let mut state = self.inner.lock();
        state.subscribers.retain(|_, list| {
            list.retain(|(_, tx)| !tx.is_closed());
            !list.is_empty()
        });
        state.subscribers.keys().cloned().collect()
    }

    #[cfg(test)]
    #[must_use]
    pub fn subscriber_count(&self, key: &K) -> usize {
        self.inner.lock().subscribers.get(key).map_or(0, Vec::len)
    }
}
