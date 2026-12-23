use super::SignalRouter;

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
