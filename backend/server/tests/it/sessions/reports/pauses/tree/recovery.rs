use super::*;
use minicode_kernel::ManualClock;
use minicode_protocol::sessions::SessionsUsageLimitUpdate;
use minicode_sessions::core::usage_resume::RECHECK;

#[tokio::test]
async fn pause_quota_reset_is_unspent_until_release_on_either_side_of_restart() {
    for overdue in [false, true] {
        let start_ms = 1_800_000_000_000;
        let reset = start_ms + 600_000;
        let clock = ManualClock::new(start_ms);
        let done = Gate::default();
        let harness = ScriptedHarness::new(vec![])
            .then(vec![submit(), ScriptStep::Wait(done.clone()), completed()])
            .then(vec![
                submit(),
                ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::UsageLimited {
                    resets_at: Some(reset),
                    window: None,
                })),
                completed(),
            ]);
        let mut descriptor = harness.descriptor().clone();
        descriptor.capabilities.steer = false;
        let engine = boot(
            Fixture::with_agents().await,
            harness.with_descriptor(descriptor),
            clock.clock(),
        )
        .await;
        let parent = engine.create("parent").await;
        let child = attached(&engine, &parent, 1, "child").await;
        let grant = start(&engine, &parent, 1).await;
        delegate(&engine, &parent, &child, "task", "Review").await;
        engine
            .until(&child, "limited", |v| {
                !v.session.busy && v.session.usage_limit.is_some()
            })
            .await;
        engine
            .command(
                SessionsUsageLimitUpdate::NAME,
                "arm",
                json!({"sessionId":child,"resumeAtReset":true}),
            )
            .await
            .unwrap();
        engine
            .module
            .api()
            .pause_tree(grant, |_, _| Ok(()))
            .await
            .unwrap();
        done.release();
        engine.until(&parent, "settled", |v| !v.session.busy).await;
        let fixture = engine.stop().await;
        if overdue {
            clock.set_ms(reset + 60_000);
        }
        let harness = ScriptedHarness::new(vec![submit(), completed(), submit(), completed()])
            .then(vec![submit(), completed(), submit(), completed()])
            .then(vec![submit(), completed()]);
        let engine = boot(fixture, harness, clock.clock()).await;
        barrier(&engine).await;
        tokio::time::pause();
        clock.set_ms(reset + 60_000);
        tokio::time::advance(RECHECK + Duration::from_millis(1)).await;
        tokio::task::yield_now().await;
        barrier(&engine).await;
        tokio::time::resume();
        let saved = engine.fixture.find(&child).await.unwrap();
        assert!(
            saved
                .session
                .usage_limit
                .is_some_and(|limit| limit.resume_at_reset),
            "pause spent the quota intent"
        );
        assert!(submits(&engine.harness.calls()).is_empty());
        engine.send(&parent, "resume", "Resume").await.unwrap();
        engine
            .until(&child, "automatic continuation", |v| {
                !v.session.busy && v.session.usage_limit.is_none()
            })
            .await;
        barrier(&engine).await;
        assert_eq!(
            submits(&engine.harness.calls())
                .iter()
                .filter(|input| input.text.contains("Continue from where you left off."))
                .count(),
            1
        );
        engine.stop().await;
    }
}
