use std::sync::atomic::{AtomicUsize, Ordering};

use super::*;

const HELD_FOR: Duration = Duration::from_millis(3500);

struct CountedPasses {
    passes: AtomicUsize,
    passed: tokio::sync::Notify,
    finished: tokio::sync::Notify,
    changes: watch::Sender<()>,
}

impl minicode_harness::admission::RotationSessions for CountedPasses {
    fn changes(&self) -> watch::Receiver<()> {
        self.changes.subscribe()
    }
    fn pending(
        &self,
    ) -> futures::future::BoxFuture<
        '_,
        Result<Vec<RotationRequest>, minicode_kernel::error::BackendError>,
    > {
        async { Ok(Vec::new()) }.boxed()
    }
    fn prepare(
        &self,
        _: RotationRequest,
    ) -> futures::future::BoxFuture<
        '_,
        Result<
            minicode_harness::admission::RotationPreparation,
            minicode_kernel::error::BackendError,
        >,
    > {
        async {
            Ok(minicode_harness::admission::RotationPreparation {
                ready: true,
                ..Default::default()
            })
        }
        .boxed()
    }
    fn finish(
        &self,
        _: RotationRequest,
        outcome: minicode_harness::admission::RotationOutcome,
    ) -> futures::future::BoxFuture<
        '_,
        Result<
            minicode_harness::admission::RotationPreparation,
            minicode_kernel::error::BackendError,
        >,
    > {
        async move {
            if outcome == minicode_harness::admission::RotationOutcome::Switched {
                self.finished.notify_one();
            }
            Ok(minicode_harness::admission::RotationPreparation {
                ready: true,
                ..Default::default()
            })
        }
        .boxed()
    }
    fn refusals(
        &self,
        _: minicode_protocol::accounts::AccountProvider,
        _: String,
        _: String,
    ) -> futures::future::BoxFuture<'_, Result<Vec<String>, minicode_kernel::error::BackendError>>
    {
        async { Ok(Vec::new()) }.boxed()
    }
    fn explain(
        &self,
        _: minicode_protocol::accounts::AccountProvider,
        _: Vec<(String, String)>,
    ) -> futures::future::BoxFuture<'_, Result<(), minicode_kernel::error::BackendError>> {
        async {
            self.passes.fetch_add(1, Ordering::SeqCst);
            self.passed.notify_one();
            Ok(())
        }
        .boxed()
    }
    fn rotation_off(
        &self,
        _: minicode_protocol::accounts::AccountProvider,
    ) -> futures::future::BoxFuture<'_, Result<(), minicode_kernel::error::BackendError>> {
        async { Ok(()) }.boxed()
    }
}

#[test]
fn a_non_session_consumer_is_waited_out_on_the_lease_table_not_with_full_passes() {
    if !rooted(
        "tests::rotation::consumer_wait::a_non_session_consumer_is_waited_out_on_the_lease_table_not_with_full_passes",
    ) {
        return;
    }
    let paused = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .start_paused(true)
        .build()
        .unwrap();
    paused.block_on(async {
        let (f, ops, settings, manager, _, usage) = services().await;
        let lease = f.lease(&f.native()).unwrap().unwrap();
        let sessions = Arc::new(CountedPasses {
            passes: AtomicUsize::new(0),
            passed: tokio::sync::Notify::new(),
            finished: tokio::sync::Notify::new(),
            changes: watch::channel(()).0,
        });
        let service =
            crate::rotation::RotationService::new(ops, usage.clone(), settings, sessions.clone());
        let stop = tokio_util::sync::CancellationToken::new();
        let task = tokio::spawn(service.run(stop.clone()));
        tokio::time::timeout(WAIT, sessions.passed.notified())
            .await
            .unwrap();
        let blocked = sessions.passes.load(Ordering::SeqCst);

        tokio::time::sleep(HELD_FOR).await;
        let while_held = sessions.passes.load(Ordering::SeqCst) - blocked;
        assert!(
            while_held <= 1,
            "{while_held} full rotation passes ran in {HELD_FOR:?} while a non-session consumer held the place"
        );
        assert!(
            std::fs::read_to_string(f.native().join("auth.json"))
                .unwrap()
                .contains("access-A"),
            "rotation switched under a non-session consumer"
        );

        drop(lease);
        tokio::time::timeout(WAIT, sessions.finished.notified())
            .await
            .expect("rotation never switched once the consumer left");
        assert!(
            std::fs::read_to_string(f.native().join("auth.json"))
                .unwrap()
                .contains("access-B")
        );
        stop.cancel();
        task.await.unwrap();
        usage.stop().await;
        manager.stop().await;
    });
}
