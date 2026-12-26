use std::cell::{Cell, RefCell};
use std::future::ready;

use futures_util::stream;

use super::SignalRouter;
use super::supervisor::supervise;

#[tokio::test]
async fn signal_router_guard_drop_removes_subscriber_and_closes_receiver() {
    let router = SignalRouter::<u32, String>::new();
    let (rx, guard) = router.subscribe(1001);
    assert_eq!(router.subscriber_count(&1001), 1);

    router.dispatch(&1001, "nvim".to_string());
    assert_eq!(rx.recv().await.unwrap(), "nvim");

    drop(guard);
    assert_eq!(router.subscriber_count(&1001), 0);
    assert!(rx.recv().await.is_err());
}

#[tokio::test]
async fn signal_router_purges_closed_receiver_on_dispatch() {
    let router = SignalRouter::<String, i32>::new();
    let (tx, rx) = async_channel::unbounded();
    let _guard = router.subscribe_with_sender("session-1".to_string(), tx);
    assert_eq!(router.subscriber_count(&"session-1".to_string()), 1);

    rx.close();
    router.dispatch(&"session-1".to_string(), 42);
    assert_eq!(router.subscriber_count(&"session-1".to_string()), 0);
}

#[tokio::test]
async fn signal_router_dispatch_once_delivers_and_clears_key() {
    let router = SignalRouter::<u32, i32>::new();
    let (rx1, _g1) = router.subscribe(77);
    let (rx2, _g2) = router.subscribe(77);
    assert_eq!(router.subscriber_count(&77), 2);

    router.dispatch_once(&77, 0);
    assert_eq!(router.subscriber_count(&77), 0);
    assert_eq!(rx1.recv().await.unwrap(), 0);
    assert_eq!(rx2.recv().await.unwrap(), 0);
}

#[tokio::test]
async fn signal_router_capture_replays_events_arriving_before_rpc_return() {
    let router = SignalRouter::<String, i32>::new();
    let capture = router.begin_capture();

    router.dispatch(&"sess-target".to_string(), 10);
    router.dispatch(&"sess-unrelated".to_string(), 99);
    router.dispatch(&"sess-target".to_string(), 20);

    let (tx, rx) = async_channel::unbounded();
    let _guard = capture.subscribe_with_sender("sess-target".to_string(), tx);

    router.dispatch(&"sess-target".to_string(), 30);

    assert_eq!(rx.recv().await.unwrap(), 10);
    assert_eq!(rx.recv().await.unwrap(), 20);
    assert_eq!(rx.recv().await.unwrap(), 30);
}

#[tokio::test(start_paused = true)]
async fn supervise_reconciles_and_resubscribes_until_the_connection_closes() {
    let subscriptions = Cell::new(0);
    let log = RefCell::new(Vec::new());
    supervise(
        || subscriptions.get() == 3,
        || async {
            subscriptions.set(subscriptions.get() + 1);
            match subscriptions.get() {
                2 => Err(zbus::Error::InvalidReply),
                n => Ok(stream::iter([
                    format!("signal {n}a"),
                    format!("signal {n}b"),
                ])),
            }
        },
        |signal| log.borrow_mut().push(signal),
        || async { log.borrow_mut().push("reconcile".to_string()) },
    )
    .await;

    assert_eq!(
        log.into_inner(),
        [
            "signal 1a",
            "signal 1b",
            "reconcile",
            "reconcile",
            "signal 3a",
            "signal 3b",
        ]
    );
}

#[tokio::test]
async fn supervise_does_not_subscribe_on_a_closed_connection() {
    let subscriptions = Cell::new(0);
    supervise(
        || true,
        || {
            subscriptions.set(subscriptions.get() + 1);
            ready(Ok(stream::empty::<()>()))
        },
        |()| {},
        || ready(()),
    )
    .await;

    assert_eq!(subscriptions.get(), 0);
}
