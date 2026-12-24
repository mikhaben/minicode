use std::time::Duration;

use super::*;
use crate::core::sending::retry_after;

fn transient(message: &str) -> BackendError {
    BackendError::new(ErrorCode::Unavailable, message).retryable()
}

#[tokio::test(start_paused = true)]
async fn account_change_makes_cold_readers_wait_for_the_new_catalog_instead_of_an_old_error() {
    for error in [
        BackendError::new(ErrorCode::Unavailable, "not signed in"),
        transient("timed out"),
    ] {
        let fx = Fixture::new();
        fx.source.answer().send(Err(error)).unwrap();
        assert!(fx.list().await.catalog.errors.contains_key(&HARNESS));
        fx.accounts.publish(HARNESS);
        let recovery = fx.source.answer();
        let mut first = std::pin::pin!(fx.list());
        let mut second = std::pin::pin!(fx.list());
        assert!(poll!(&mut first).is_pending());
        assert!(poll!(&mut second).is_pending());
        assert_eq!(fx.calls(), 2);
        recovery.send(Ok(found("signed-in"))).unwrap();
        assert_model(&first.await, "signed-in");
        assert_model(&second.await, "signed-in");
    }
}

#[tokio::test(start_paused = true)]
async fn transient_discovery_failure_reprobes_after_backoff_without_blocking_healthy_providers() {
    let failed = Fixture::new();
    let healthy = Fixture::new();
    let source = TwoSources(&failed.source, &healthy.source);
    failed
        .source
        .answer()
        .send(Err(transient("timed out")))
        .unwrap();
    healthy
        .source
        .answer()
        .send(Ok(other("healthy-v1")))
        .unwrap();
    let initial = failed
        .catalogs
        .list(&source, failed.root.path(), None)
        .await;
    assert_eq!(initial.catalog.models[&OTHER], other("healthy-v1").listed);
    assert_eq!(initial.catalog.errors[&HARNESS], "timed out");
    assert_eq!(failed.calls(), 1);
    assert_eq!(healthy.calls(), 1);

    let immediate = failed
        .catalogs
        .list(&source, failed.root.path(), None)
        .await;
    assert_eq!(immediate.catalog.errors[&HARNESS], "timed out");
    assert_eq!(failed.calls(), 1);

    let mut events = failed.catalogs.subscribe();
    events.borrow_and_update();
    tokio::time::advance(retry_after(0)).await;
    let recovery = failed.source.answer();
    let during = failed
        .catalogs
        .list(&source, failed.root.path(), None)
        .await;
    assert_eq!(during.catalog.models[&OTHER], other("healthy-v1").listed);
    assert_eq!(during.catalog.errors[&HARNESS], "timed out");
    assert_eq!(failed.calls(), 2);
    assert_eq!(healthy.calls(), 1);

    let coalesced = failed
        .catalogs
        .list(&source, failed.root.path(), None)
        .await;
    assert_eq!(coalesced.catalog.models[&OTHER], other("healthy-v1").listed);
    assert_eq!(coalesced.catalog.errors[&HARNESS], "timed out");
    assert_eq!(failed.calls(), 2);

    let finished = failed.refreshing();
    recovery.send(Ok(found("recovered"))).unwrap();
    finished.await.unwrap();
    assert!(events.has_changed().unwrap());

    let after = failed
        .catalogs
        .list(&source, failed.root.path(), None)
        .await;
    assert!(after.catalog.errors.is_empty());
    assert_eq!(after.catalog.models[&HARNESS], found("recovered").listed);
    assert_eq!(after.catalog.models[&OTHER], other("healthy-v1").listed);
    assert_eq!(failed.calls(), 2);
    assert_eq!(healthy.calls(), 1);
}

#[tokio::test(start_paused = true)]
async fn transient_failure_with_changing_messages_backs_off_and_never_loops_on_models_changed() {
    let fx = Fixture::new();
    fx.prime().await;
    let mut events = fx.catalogs.subscribe();
    events.borrow_and_update();

    let first_err = fx.source.answer();
    fx.refresh().await;
    let finished = fx.refreshing();
    first_err.send(Err(transient("err-1"))).unwrap();
    let _ = finished.await;
    assert!(events.has_changed().unwrap());
    events.borrow_and_update();
    let calls = fx.calls();

    let retained = fx.list().await;
    assert_eq!(retained.catalog.models[&HARNESS], found("old").listed);
    assert_eq!(retained.catalog.errors[&HARNESS], "err-1");
    assert_eq!(fx.calls(), calls);

    tokio::time::advance(retry_after(0)).await;
    let second_err = fx.source.answer();
    let while_probing = fx.list().await;
    assert_eq!(while_probing.catalog.models[&HARNESS], found("old").listed);
    assert_eq!(while_probing.catalog.errors[&HARNESS], "err-1");
    assert_eq!(fx.calls(), calls + 1);

    let finished = fx.refreshing();
    second_err.send(Err(transient("err-2"))).unwrap();
    let _ = finished.await;
    assert!(events.has_changed().unwrap());
    events.borrow_and_update();

    let after_event = fx.list().await;
    assert_eq!(after_event.catalog.models[&HARNESS], found("old").listed);
    assert_eq!(after_event.catalog.errors[&HARNESS], "err-2");
    assert_eq!(fx.calls(), calls + 1);

    tokio::time::advance(retry_after(0)).await;
    let still_cooling = fx.list().await;
    assert_eq!(still_cooling.catalog.errors[&HARNESS], "err-2");
    assert_eq!(fx.calls(), calls + 1);

    tokio::time::advance(retry_after(1) - retry_after(0)).await;
    let recovery = fx.source.answer();
    let second_probe = fx.list().await;
    assert_eq!(second_probe.catalog.models[&HARNESS], found("old").listed);
    assert_eq!(second_probe.catalog.errors[&HARNESS], "err-2");
    assert_eq!(fx.calls(), calls + 2);

    let finished = fx.refreshing();
    recovery.send(Ok(found("recovered"))).unwrap();
    finished.await.unwrap();
    assert!(events.has_changed().unwrap());
    assert_model(&fx.list().await, "recovered");
}

#[tokio::test(start_paused = true)]
async fn non_retryable_and_auth_discovery_refusals_stay_cached_without_reprobing() {
    for error in [
        BackendError::new(ErrorCode::Unavailable, "not signed in"),
        BackendError::new(ErrorCode::Unavailable, "version 1.0 not supported"),
        BackendError::new(ErrorCode::Unavailable, "harness failed"),
    ] {
        let fx = Fixture::new();
        let message = error.message.clone();
        fx.source.answer().send(Err(error)).unwrap();
        let initial = fx.list().await;
        assert_eq!(initial.catalog.errors[&HARNESS], message);
        assert_eq!(fx.calls(), 1);

        tokio::time::advance(Duration::from_secs(600)).await;
        let later = fx.list().await;
        assert_eq!(later.catalog.errors[&HARNESS], message);
        assert_eq!(fx.calls(), 1);
    }
}
