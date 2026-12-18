use super::*;

struct ReleaseOpen;

impl Drop for ReleaseOpen {
    fn drop(&mut self) {
        let path = pause::pause_file("sessions.open.before_report", "release");
        let _ = std::fs::create_dir_all(path.parent().unwrap());
        let _ = std::fs::write(path, "");
    }
}

async fn open_held() {
    let path = pause::pause_file("sessions.open.before_report", "reached");
    tokio::task::spawn_blocking(move || crate::support::daemon::wait_for_file(&path))
        .await
        .unwrap();
}

#[tokio::test(start_paused = true)]
async fn stopped_turns_opening_late_park_or_serve_a_new_kickoff() {
    const TEST: &str = "stopped_turns_opening_late_park_or_serve_a_new_kickoff";
    const POINT: &str = "sessions.open.before_report";
    if std::env::var_os("MINICODE_LATE_OPEN").is_none() {
        pause::run_alone(module_path!(), "MINICODE_LATE_OPEN", TEST, POINT);
        return;
    }
    parking_clock(async {
        let _release = ReleaseOpen;
        let prepare = Gate::default();
        let engine = late_open_engine(prepare.clone(), false).await;
        let id = engine.create("create").await;
        engine.send(&id, "first", "First").await.unwrap();
        open_held().await;
        let running = engine
            .until(&id, "first runs", |value| value.run_id.is_some())
            .await;
        engine
            .command(
                SessionsCancel::NAME,
                "stop",
                json!({"sessionId": id, "runId": running.run_id.unwrap()}),
            )
            .await
            .unwrap();
        prepare.release();
        engine.until(&id, "first stopped", idle).await;
        release(POINT);
        engine
            .until(&id, "late process bound", |value| {
                value.session.provider_session_id.is_some()
            })
            .await;
        let start = tokio::time::Instant::now();
        parking_tick(&engine, start, HARNESS_IDLE_PARK).await;
        parking_finished(&engine).await;
        assert!(submits(&engine.harness.calls()).is_empty());
        engine.stop().await;

        for before_open in [true, false] {
            std::fs::remove_file(pause::pause_file(POINT, "release")).unwrap();
            std::fs::remove_file(pause::pause_file(POINT, "reached")).unwrap();
            let prepare = Gate::default();
            let engine = late_open_engine(prepare.clone(), false).await;
            let id = engine.create("create").await;
            engine.send(&id, "first", "First").await.unwrap();
            open_held().await;
            let running = engine
                .until(&id, "first runs", |value| value.run_id.is_some())
                .await;
            engine
                .command(
                    SessionsCancel::NAME,
                    "stop",
                    json!({"sessionId": id, "runId": running.run_id.unwrap()}),
                )
                .await
                .unwrap();
            prepare.release();
            engine.until(&id, "first stopped", idle).await;
            if before_open {
                engine.send(&id, "next", "Next").await.unwrap();
                release(POINT);
            } else {
                release(POINT);
                engine
                    .until(&id, "late process bound", |value| {
                        value.session.provider_session_id.is_some()
                    })
                    .await;
                engine.send(&id, "next", "Next").await.unwrap();
            }
            engine
                .until(&id, "replacement settles", |value| {
                    idle(value) && user_ids(value).len() == 2
                })
                .await;
            let calls = engine.harness.calls();
            assert_eq!(opens(&calls).len(), 1);
            assert_eq!(submits(&calls).len(), 1);
            assert_eq!(stopped(&calls), 0);
            engine.stop().await;
        }
    })
    .await;
}

struct GatedPreparation(Gate, bool);

#[async_trait::async_trait]
impl minicode_sessions::ports::PromptPreparer for GatedPreparation {
    async fn prepare(
        &self,
        _: &minicode_kernel::SessionId,
        text: &str,
        _: &minicode_sessions::ports::PromptContext,
    ) -> Result<String, BackendError> {
        self.0.released().await;
        if self.1 {
            Err(BackendError::new(ErrorCode::Internal, "preparation failed"))
        } else {
            Ok(text.to_owned())
        }
    }
}

async fn late_open_engine(gate: Gate, fail: bool) -> Engine {
    Engine::wired(
        Fixture::new().await,
        ScriptedHarness::new(vec![submit(), completed()]),
        minicode_kernel::Clock::system(),
        super::super::Wiring {
            preparer: Some(std::sync::Arc::new(GatedPreparation(gate, fail))),
            ..super::super::Wiring::default()
        },
    )
    .await
}

#[tokio::test(start_paused = true)]
async fn failed_turns_opening_late_park_immediately() {
    const TEST: &str = "failed_turns_opening_late_park_immediately";
    const POINT: &str = "sessions.open.before_report";
    if std::env::var_os("MINICODE_FAILED_LATE_OPEN").is_none() {
        pause::run_alone(module_path!(), "MINICODE_FAILED_LATE_OPEN", TEST, POINT);
        return;
    }
    parking_clock(async {
        let _release = ReleaseOpen;
        let fail = Gate::default();
        let engine = late_open_engine(fail.clone(), true).await;
        let id = engine.create("create").await;
        engine.send(&id, "first", "First").await.unwrap();
        open_held().await;
        fail.release();
        engine
            .until(&id, "preparation failed", |value| {
                idle(value) && !notices(value).is_empty()
            })
            .await;
        release(POINT);
        parking_finished(&engine).await;
        assert!(submits(&engine.harness.calls()).is_empty());
        engine.send(&id, "next", "Next").await.unwrap();
        parking_count(&engine, 2).await;
        assert_eq!(opens(&engine.harness.calls()).len(), 2);
        engine.stop().await;
    })
    .await;
}
