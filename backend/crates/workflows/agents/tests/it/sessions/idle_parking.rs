use std::sync::Arc;
use std::time::Duration;

use futures::FutureExt;
use futures::future::BoxFuture;
use minicode_harness::admission::OccupantOwner;
use minicode_harness::api::{Harness, OpenRequest, ResumeRef};
use minicode_integrations::{claude, codex};
use minicode_kernel::error::BackendError;
use minicode_kernel::{ManualClock, SessionId};
use minicode_protocol::sessions::{HostSession, Session, SessionStatus, SessionsCreate};
use minicode_protocol::{HarnessId, Method};
use minicode_sessions::core::SessionLauncher;
use minicode_sessions::core::configure::AppliedConfig;
use minicode_testkit::ScriptedHarness;
use serde_json::{Value, json};

use super::engine::{parking_clock, parking_tick};
use super::idle_compaction::{native_paused, native_release, native_request};
use super::{Engine, Fixture, Wiring, notices, start_with};

const HOUR: Duration = Duration::from_secs(60 * 60);
const MINUTE: Duration = Duration::from_secs(60);

struct ParkingLauncher {
    request: OpenRequest,
    harnesses: Vec<Arc<dyn Harness>>,
}

impl SessionLauncher for ParkingLauncher {
    fn harness(&self, id: HarnessId) -> Option<Arc<dyn Harness>> {
        self.harnesses
            .iter()
            .find(|h| h.descriptor().id == id)
            .cloned()
    }

    fn registered(&self) -> Vec<Arc<dyn Harness>> {
        self.harnesses.clone()
    }

    fn open_request(
        &self,
        session: &Session,
        resume: Option<ResumeRef>,
        _: OccupantOwner,
    ) -> BoxFuture<'_, Result<OpenRequest, BackendError>> {
        let mut request = self.request.clone();
        request.session_id = SessionId(session.id.clone());
        request.cwd = session.cwd.clone().into();
        request.resume = resume;
        async move { Ok(request) }.boxed()
    }

    fn applied_config(&self, _: &Session) -> BoxFuture<'_, Result<AppliedConfig, BackendError>> {
        let applied = AppliedConfig::of(&self.request);
        async move { Ok(applied) }.boxed()
    }
}

fn notify(method: &str, params: Value) -> Value {
    json!({"emit":{"method":method,"params":params}})
}

fn child_started(thread: &str, parent: &str, turn: &str) -> Vec<Value> {
    vec![
        notify(
            "thread/started",
            json!({"thread":{"id":thread,"parentThreadId":parent}}),
        ),
        notify(
            "turn/started",
            json!({"threadId":thread,"turn":{"id":turn,"status":"inProgress"}}),
        ),
    ]
}

fn child_completed(thread: &str, turn: &str) -> Value {
    notify(
        "turn/completed",
        json!({"threadId":thread,"turn":{"id":turn,"status":"completed"}}),
    )
}

fn interrupt(thread: &str, turn: &str) -> Value {
    json!({"expect_stdin":{"method":"turn/interrupt","params":{"threadId":thread,"turnId":turn}}})
}

async fn start(work: Vec<Value>, later: Vec<Value>) -> (Engine, String) {
    let fixture = Fixture::new().await;
    let mut lines = vec![
        json!({"expect_stdin":{"method":"initialize"}}),
        json!({"respond":{"id":"$id","result":{}}}),
        json!({"expect_stdin":{"method":"initialized"}}),
        json!({"expect_stdin":{"method":"thread/start"}}),
        json!({"respond":{"id":"$id","result":{"thread":{"id":"root"}}}}),
        json!({"expect_stdin":{"method":"turn/start"}}),
        json!({"respond":{"id":"$id","result":{"turn":{"id":"root-turn","status":"inProgress"}}}}),
    ];
    lines.extend(work);
    lines.push(child_completed("root", "root-turn"));
    lines.push(json!({"pause":"parking.ready"}));
    lines.extend(later);
    let scenario = fixture.sandbox.root().join("native.jsonl");
    std::fs::write(
        &scenario,
        lines
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .unwrap();
    let log = fixture.sandbox.root().join("native.log");
    let mut request = native_request(&fixture, &scenario, &log);
    request.env.0.insert(
        "MINICODE_TEST_PAUSE".into(),
        lines
            .iter()
            .filter_map(|line| line["pause"].as_str())
            .collect::<Vec<_>>()
            .join(",")
            .into(),
    );
    let launcher = Arc::new(ParkingLauncher {
        request,
        harnesses: vec![Arc::from(codex::harness()), Arc::from(claude::harness())],
    });
    let started = start_with(
        &fixture,
        launcher,
        ManualClock::new(1_800_000_000_000).clock(),
        Wiring::default(),
    )
    .await;
    let engine = Engine {
        fixture,
        harness: ScriptedHarness::new(Vec::new()),
        fence: started.fence,
        clients: started.clients,
        paths: started.paths,
        module: started.module,
        organization: started.organization,
        workers: started.workers,
    };
    let id = engine.command(SessionsCreate::NAME, "create", json!({
        "projectId":engine.fixture.project.id,"harness":"codex","model":"codex:gpt-5.6","runtimeMode":"supervised"
    })).await.unwrap().session_id;
    engine.send(&id, "first", "Build").await.unwrap();
    native_paused(&engine, "parking.ready").await;
    engine
        .until(&id, "root settled", |value| {
            value.status == SessionStatus::Idle
        })
        .await;
    engine.core().rotation_pending().await.unwrap();
    (engine, id)
}

async fn switch(
    engine: &Engine,
    id: &str,
    command: &str,
) -> Result<minicode_protocol::sessions::CommandReceipt, BackendError> {
    engine.command("sessions.configure", command, json!({
        "sessionId":id,"harness":"claude","model":"claude:sonnet-5","runtimeMode":"supervised"
    })).await
}

#[tokio::test]
async fn codex_descendant_progress_renews_protection_after_root_settlement() {
    let (engine, id) = start(
        child_started("child", "root", "child-turn"),
        vec![
            notify(
                "item/started",
                json!({"threadId":"child","turnId":"child-turn","item":{
                    "id":"build","type":"commandExecution","command":"make","status":"inProgress"
                }}),
            ),
            json!({"pause":"parking.progress"}),
            child_completed("child", "child-turn"),
        ],
    )
    .await;
    assert_eq!(
        switch(&engine, &id, "blocked")
            .await
            .unwrap_err()
            .reason
            .as_deref(),
        Some("background_work_running")
    );
    tokio::time::pause();
    parking_clock(async {
        let start = tokio::time::Instant::now();
        parking_tick(&engine, start, 3 * HOUR).await;
        let mut events = engine.events();
        native_release(&engine, "parking.ready");
        events.recv().await.unwrap();
        native_paused(&engine, "parking.progress").await;
        for at in [4 * HOUR, 6 * HOUR + 59 * MINUTE] {
            parking_tick(&engine, start, at).await;
            let value = engine.fixture.find(&id).await.unwrap();
            assert!(
                !notices(&value)
                    .iter()
                    .any(|(text, _)| text.contains("background_park_cap=")),
                "active descendant was idle-parked"
            );
            assert_eq!(
                switch(&engine, &id, &format!("blocked-{at:?}"))
                    .await
                    .unwrap_err()
                    .reason
                    .as_deref(),
                Some("background_work_running")
            );
        }
    })
    .await;
    tokio::time::resume();
    native_release(&engine, "parking.progress");
    let mut changes = engine.module.api().rotation_changes();
    loop {
        changes.borrow_and_update();
        match switch(&engine, &id, "after-completion").await {
            Ok(_) => break,
            Err(error) => {
                assert_eq!(error.reason.as_deref(), Some("background_work_running"));
                changes.changed().await.unwrap();
            }
        }
    }
    engine.stop().await;
}

fn parked_silent(value: &HostSession) -> bool {
    notices(value)
        .iter()
        .any(|(text, _)| text.contains("background_park_cap="))
}

#[tokio::test]
async fn codex_descendant_output_keeps_protection_until_four_silent_hours() {
    let output = |thread: &str, turn: &str| {
        notify(
            "item/commandExecution/outputDelta",
            json!({"threadId":thread,"turnId":turn,"itemId":"build","delta":"compiling\n"}),
        )
    };
    let (engine, id) = start(
        child_started("child", "root", "child-turn"),
        vec![
            output("child", "child-turn"),
            json!({"pause":"parking.out1"}),
            output("child", "child-turn"),
            json!({"pause":"parking.out2"}),
            output("child", "old-turn"),
            output("other", "other-turn"),
            json!({"pause":"parking.stale"}),
        ],
    )
    .await;
    tokio::time::pause();
    parking_clock(async {
        let start = tokio::time::Instant::now();
        for (at, point, next) in [
            (3 * HOUR, "parking.ready", "parking.out1"),
            (6 * HOUR, "parking.out1", "parking.out2"),
        ] {
            parking_tick(&engine, start, at).await;
            assert!(!parked_silent(&engine.fixture.find(&id).await.unwrap()));
            let mut events = engine.events();
            native_release(&engine, point);
            events.recv().await.unwrap();
            native_paused(&engine, next).await;
        }
        for at in [7 * HOUR, 8 * HOUR, 9 * HOUR + 59 * MINUTE] {
            parking_tick(&engine, start, at).await;
            assert!(
                !parked_silent(&engine.fixture.find(&id).await.unwrap()),
                "printing descendant parked at {at:?}"
            );
            if at == 8 * HOUR {
                native_release(&engine, "parking.out2");
                native_paused(&engine, "parking.stale").await;
            }
        }
        parking_tick(&engine, start, 10 * HOUR + MINUTE).await;
        let value = engine.until(&id, "silence cap", parked_silent).await;
        let (text, _) = notices(&value).pop().unwrap();
        assert!(
            text.contains("background_park_cap=4h, asked for 4h"),
            "{text}"
        );
    })
    .await;
    tokio::time::resume();
    engine.stop().await;
}

#[tokio::test]
async fn codex_idle_stop_interrupts_all_descendants_and_suppresses_late_starts() {
    let mut children = child_started("child", "root", "child-turn");
    children.extend(child_started("grandchild", "child", "grandchild-turn"));
    let mut later = vec![
        interrupt("child", "child-turn"),
        interrupt("grandchild", "grandchild-turn"),
        json!({"pause":"parking.interrupted"}),
    ];
    later.extend(child_started("late", "grandchild", "late-turn"));
    later.extend([
        interrupt("late", "late-turn"),
        json!({"pause":"parking.late"}),
        child_completed("child", "child-turn"),
        child_completed("grandchild", "grandchild-turn"),
        child_completed("late", "late-turn"),
        json!({"expect_stdin":{"method":"turn/start"}}),
        json!({"respond":{"id":"$id","result":{"turn":{"id":"next","status":"inProgress"}}}}),
        child_completed("root", "next"),
    ]);
    let (engine, id) = start(children, later).await;
    native_release(&engine, "parking.ready");
    engine
        .command("sessions.cancel", "stop", json!({"sessionId":id}))
        .await
        .unwrap();
    native_paused(&engine, "parking.interrupted").await;
    assert_eq!(
        switch(&engine, &id, "still-running")
            .await
            .unwrap_err()
            .reason
            .as_deref(),
        Some("background_work_running")
    );
    native_release(&engine, "parking.interrupted");
    native_paused(&engine, "parking.late").await;
    engine
        .command("sessions.cancel", "stop-again", json!({"sessionId":id}))
        .await
        .unwrap();
    assert_eq!(
        switch(&engine, &id, "still-requested")
            .await
            .unwrap_err()
            .reason
            .as_deref(),
        Some("background_work_running")
    );
    native_release(&engine, "parking.late");
    engine.send(&id, "next", "Continue").await.unwrap();
    engine
        .until(&id, "next turn settled", |value| {
            value.status == SessionStatus::Idle && super::user_ids(value).len() == 2
        })
        .await;
    switch(&engine, &id, "completed").await.unwrap();
    engine.stop().await;
}

#[tokio::test]
async fn codex_confirmed_terminal_stop_releases_switch_without_completion_notification() {
    let terminal = notify(
        "item/started",
        json!({"threadId":"root","turnId":"root-turn", "item":{
            "id":"build","type":"commandExecution","processId":"4242","command":"make","status":"inProgress"
        }}),
    );
    let (engine, id) = start(vec![terminal], vec![
        json!({"expect_stdin":{"method":"thread/backgroundTerminals/terminate","params":{"threadId":"root","processId":"4242"}}}),
        json!({"respond":{"id":"$id","result":{"terminated":true}}}),
        json!({"pause":"parking.terminated"}),
    ]).await;
    assert_eq!(
        switch(&engine, &id, "blocked")
            .await
            .unwrap_err()
            .reason
            .as_deref(),
        Some("background_work_running")
    );
    native_release(&engine, "parking.ready");
    engine
        .command("sessions.cancel", "stop", json!({"sessionId":id}))
        .await
        .unwrap();
    native_paused(&engine, "parking.terminated").await;
    engine
        .until(&id, "background list cleared by acknowledgement", |value| {
            value.session.background_tasks.is_empty()
        })
        .await;
    engine.core().rotation_pending().await.unwrap();
    switch(&engine, &id, "after-termination").await.unwrap();
    native_release(&engine, "parking.terminated");
    engine.stop().await;
}
