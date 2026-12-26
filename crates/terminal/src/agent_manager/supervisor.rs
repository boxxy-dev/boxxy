//! Keeps a signal subscription alive for as long as its connection is open.

use std::time::Duration;

use futures_util::{Stream, StreamExt};

const RESUBSCRIBE_DELAY: Duration = Duration::from_millis(250);

/// Passes every signal of `subscribe`'s stream to `on_signal`, and subscribes again whenever the
/// stream ends or cannot be opened, until `is_closed`.
///
/// `reconcile` runs before each new subscription, to catch up on what was missed meanwhile.
pub(super) async fn supervise<S, Subscribe, Reconcile>(
    is_closed: impl Fn() -> bool,
    subscribe: impl Fn() -> Subscribe,
    on_signal: impl Fn(S::Item),
    reconcile: impl Fn() -> Reconcile,
) where
    S: Stream + Unpin,
    Subscribe: Future<Output = zbus::Result<S>>,
    Reconcile: Future<Output = ()>,
{
    while !is_closed() {
        if let Ok(mut signals) = subscribe().await {
            while let Some(signal) = signals.next().await {
                on_signal(signal);
            }
        }
        if is_closed() {
            break;
        }
        tokio::time::sleep(RESUBSCRIBE_DELAY).await;
        reconcile().await;
    }
}
