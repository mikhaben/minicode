use std::sync::Arc;

use minicode_automations::AutomationsModule;
use minicode_automations::service::{
    AutomationDeps, AutomationOutcomes, AutomationsService, Reach,
};
use minicode_harness::api::{Admission, HarnessRegistry};
use minicode_kernel::{Clock, CommandId};
use minicode_platform::process::{LoginEnvironment, git::GitRunner};
use minicode_protocol::automations::{AutomationIdParams, AutomationRunStatus};
use minicode_protocol::sessions::{SessionStatus, SessionsQueue, SessionsQueueRemove};
use minicode_protocol::{AppId, Method, Namespace};
use minicode_runtime::backend::{blobs::Blobs, presentation::Presentation};
use minicode_runtime::{
    Admitted, ClientRequests, DesktopPresence, Module, ModuleContext, ModuleWorkers, Registry,
    Running, start_modules,
};
use minicode_sessions::ports::SettledTurns;
use minicode_testkit::{Call, Gate, ScriptStep, ScriptedHarness};
use serde_json::json;
use tokio_util::sync::CancellationToken;

use crate::sessions::{Engine, Fixture, Wiring, completed, submits};
use crate::support::test_module::WAIT;

const ROUTINE: &str =
    "<minicode kind=\"automation\" name=\"Daily\" id=\"daily\">\nSay hello\n</minicode>";
const HOUR_MS: i64 = 3_600_000;

struct NoTerminals;
impl minicode_runtime::paths::TerminalsInPath for NoTerminals {
    fn terminals_in_path<'a>(
        &'a self,
        _: &'a std::path::Path,
    ) -> futures::future::BoxFuture<'a, Vec<String>> {
        use futures::FutureExt;
        async { Vec::new() }.boxed()
    }
}

struct Daemon {
    engine: Engine,
    automations: AutomationsService,
    workers: ModuleWorkers,
}

async fn boot(fixture: Fixture, harness: ScriptedHarness) -> Daemon {
    let outcomes = Arc::new(AutomationOutcomes::new());
    let wiring = Wiring {
        settled: vec![Arc::clone(&outcomes) as Arc<dyn SettledTurns>],
        ..Wiring::default()
    };
    let engine = Engine::wired(fixture, harness, Clock::system(), wiring).await;
    let git = GitRunner::with_user_umask(
        Arc::new(LoginEnvironment::new(None, true).with_inherited(engine.fixture.sandbox.env())),
        crate::support::guard(),
        0o022,
    )
    .unwrap();
    let store = engine.fixture.store.clone();
    let notifications = minicode_notifications::service::NotificationService::new(
        store.clone(),
        Clock::system(),
        engine.fixture.settings(),
        HarnessRegistry::new([]),
    );
    let automations =
        AutomationsService::new(
            AutomationDeps {
                store: store.clone(),
                clock: Clock::system(),
                zone: Arc::new(jiff::tz::TimeZone::UTC),
                sessions: engine.module.api(),
                organization: engine.organization.clone(),
                workspace: minicode_git::automation::AutomationWorkspace::new(
                    engine.worktree_service(git, None, Arc::new(NoTerminals)),
                ),
                notifications,
                settings: engine.fixture.settings(),
                remote: None,
                presentation: Presentation::new(),
                forges: minicode_forges::Forges::new(Vec::new(), CancellationToken::new()),
                known: crate::support::known_ids(),
                storage: minicode_runtime::storage::Storage::unmeasured(),
            },
            &outcomes,
        );
    let module = AutomationsModule::new(automations.clone());
    let mut registry = Registry::new();
    Arc::clone(&module).bind(&mut registry);
    let ctx = ModuleContext {
        store: store.clone(),
        fence: engine.fence.clone(),
        clock: Clock::system(),
        data_dir: engine.fixture.sandbox.root().to_owned(),
        namespace: Namespace::Prod,
        desktops: DesktopPresence::watch(&engine.clients),
        requests: ClientRequests::new(engine.clients.clone(), Clock::system()),
        blobs: Blobs::new(store, engine.fixture.sandbox.root(), Clock::system()),
    };
    let workers = start_modules(
        vec![module as Arc<dyn Running>],
        registry.take_jobs(),
        ctx,
        engine.clients.on_attach(),
    )
    .await
    .unwrap();
    Daemon {
        engine,
        automations,
        workers,
    }
}

async fn runs(fixture: &Fixture) -> Vec<(String, AutomationRunStatus)> {
    fixture
        .rows("SELECT id, status FROM automation_runs WHERE automation_id = 'daily' ORDER BY created_at DESC, id")
        .await
        .into_iter()
        .map(|row| {
            let status = serde_json::from_value(json!(row[1].clone().unwrap())).unwrap();
            (row[0].clone().unwrap(), status)
        })
        .collect()
}

async fn status_of(fixture: &Fixture, id: &str) -> Option<AutomationRunStatus> {
    runs(fixture)
        .await
        .into_iter()
        .find(|(run, _)| run == id)
        .map(|(_, status)| status)
}

async fn runs_until(
    engine: &Engine,
    what: &str,
    done: impl Fn(&[(String, AutomationRunStatus)]) -> bool,
) -> Vec<(String, AutomationRunStatus)> {
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        let runs = runs(&engine.fixture).await;
        if done(&runs) {
            return runs;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "{what}: not within {WAIT:?}; daily's runs are {runs:?}"
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
}

async fn booted(harness: ScriptedHarness) -> Daemon {
    let fixture = Fixture::new().await;
    fixture
        .store
        .write(|tx| {
            tx.execute_batch(minicode_notifications::NotificationsModule::SCHEMA)?;
            tx.execute_batch(AutomationsModule::SCHEMA)?;
            Ok(())
        })
        .await
        .unwrap();
    boot(fixture, harness).await
}

async fn saved_daily(daemon: &Daemon, session: &str) -> i64 {
    let minute = super::half_an_hour_from_now();
    let definition = json!({
        "id": "daily", "name": "Daily", "prompt": "Say hello", "harness": "codex",
        "model": "codex:gpt-5", "cwd": daemon.engine.fixture.project.cwd,
        "workspaceMode": "current", "runtimeMode": "supervised", "scheduleKind": "hourly",
        "minute": minute, "time": "09:00", "dayOfWeek": 1, "missedRunGraceMinutes": 720,
        "enabled": true,
        "triggers": [{ "id": "hourly", "kind": "time", "scheduleKind": "hourly", "minute": minute,
            "time": "09:00", "dayOfWeek": 1 }],
        "targetSessionId": session,
    });
    let saved = daemon
        .automations
        .upsert(
            serde_json::from_value(json!({ "automation": definition })).unwrap(),
            AppId::MINICODE,
            false,
            Reach::Any,
        )
        .await
        .unwrap();
    saved.next_run_at.unwrap()
}

async fn run_daily(daemon: &Daemon) -> String {
    let admitted = daemon
        .automations
        .run_now(
            CommandId("run-1".to_owned()),
            AutomationIdParams {
                app: None,
                id: "daily".to_owned(),
            },
            AppId::MINICODE,
            false,
            Reach::Any,
        )
        .await
        .unwrap();
    match admitted {
        Admitted::Done(run) => run,
        Admitted::Effect(launch) => launch.await.unwrap(),
    }
    .id
}

#[derive(Clone, Copy)]
enum Refusal {
    WhileRunning,
    AfterSettling,
}

async fn routine_refused_while_stopping(refusal: Refusal, newer: usize) {
    let harness = ScriptedHarness::new(vec![ScriptStep::Submit(Admission::Rejected {
        reason: "busy".to_owned(),
        cause: None,
    })]);
    let admission = harness.gate_submits();
    let parking = matches!(refusal, Refusal::WhileRunning).then(|| harness.gate_parks());
    let daemon = booted(harness).await;
    let session = daemon.engine.create("create").await;
    let next = saved_daily(&daemon, &session).await;
    let run = run_daily(&daemon).await;
    daemon
        .engine
        .calls_until("the harness takes the routine", |calls| {
            submits(calls).iter().any(|input| input.text == ROUTINE)
        })
        .await;
    for index in 0..newer {
        let params = json!({ "sessionId": session, "text": "Later", "followUp": "queue" });
        let command = format!("queue-newer-{index}");
        daemon
            .engine
            .command(SessionsQueue::NAME, &command, params)
            .await
            .unwrap();
    }
    let queued = daemon.engine.fixture.find(&session).await.unwrap();
    assert_eq!(queued.session.queued_messages.len(), newer);
    for message in &queued.session.queued_messages {
        let params = json!({ "sessionId": session, "queueId": message.id });
        let command = format!("remove-{}", message.id);
        daemon
            .engine
            .command(SessionsQueueRemove::NAME, &command, params)
            .await
            .unwrap();
    }

    let Daemon {
        engine, workers, ..
    } = daemon;
    let mut events = engine.events();
    let Engine {
        fixture,
        workers: sessions,
        harness,
        ..
    } = engine;
    workers.stop().await;
    let stopping = tokio::spawn(async move { sessions.stop().await });
    let deadline = tokio::time::Instant::now() + WAIT;
    match refusal {
        Refusal::WhileRunning => {
            while !harness
                .calls()
                .iter()
                .any(|call| matches!(call, Call::Park { .. }))
            {
                assert!(
                    tokio::time::Instant::now() < deadline,
                    "the stop never began"
                );
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            admission.release();
        }
        Refusal::AfterSettling => {
            loop {
                if fixture
                    .find(&session)
                    .await
                    .is_some_and(|value| value.status == SessionStatus::Interrupted)
                {
                    break;
                }
                assert!(
                    tokio::time::timeout_at(deadline, events.recv())
                        .await
                        .is_ok(),
                    "the turn never settled interrupted: {:#?}",
                    fixture.find(&session).await
                );
            }
            assert_eq!(
                status_of(&fixture, &run).await,
                Some(AutomationRunStatus::Running),
                "the stop's interruption leaves its run running"
            );
            admission.release();
        }
    }
    loop {
        if fixture.find(&session).await.is_some_and(|value| {
            value.status == SessionStatus::Idle
                && value
                    .session
                    .queued_messages
                    .first()
                    .is_some_and(|message| message.text == ROUTINE)
        }) {
            break;
        }
        assert!(
            tokio::time::timeout_at(deadline, events.recv())
                .await
                .is_ok(),
            "the refusal never put the routine back in the queue: {:#?}",
            fixture.find(&session).await
        );
    }
    if let Some(parking) = parking {
        parking.release();
    }
    stopping.await.unwrap();
    let stopped = runs(&fixture).await;
    assert_eq!(
        status_of(&fixture, &run).await,
        Some(AutomationRunStatus::Running),
        "{stopped:?}"
    );

    fixture
        .sql(&format!(
            "UPDATE automations SET next_run_at = {at}, \
             definition = json_set(definition, '$.nextRunAt', {at}) WHERE id = 'daily'",
            at = next - HOUR_MS
        ))
        .await;
    let running = Gate::default();
    let harness = ScriptedHarness::new(vec![
        ScriptStep::Submit(Admission::Accepted),
        ScriptStep::Wait(running.clone()),
        completed(),
    ]);
    let daemon = boot(fixture, harness).await;
    let recovered = runs_until(&daemon.engine, "the due occurrence is claimed", |runs| {
        runs.iter()
            .any(|(_, status)| *status == AutomationRunStatus::Skipped)
    })
    .await;
    assert_eq!(
        status_of(&daemon.engine.fixture, &run).await,
        Some(AutomationRunStatus::Running),
        "{recovered:?}"
    );
    daemon
        .engine
        .fixture
        .sql(
            "CREATE TABLE written_runs (id TEXT, status TEXT);
             CREATE TRIGGER run_written AFTER UPDATE OF status ON automation_runs
             BEGIN INSERT INTO written_runs VALUES (new.id, new.status); END;",
        )
        .await;
    running.release();
    let written = || async {
        daemon
            .engine
            .fixture
            .rows(&format!(
                "SELECT status FROM written_runs WHERE id = '{run}' ORDER BY rowid"
            ))
            .await
            .into_iter()
            .map(|row| row[0].clone().unwrap())
            .collect::<Vec<_>>()
    };
    let deadline = tokio::time::Instant::now() + WAIT;
    while written().await.is_empty() {
        assert!(
            tokio::time::Instant::now() < deadline,
            "the routine's turn never settled its run: {:?}",
            runs(&daemon.engine.fixture).await
        );
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(written().await, ["succeeded"]);
    let routines = submits(&daemon.engine.harness.calls())
        .iter()
        .filter(|input| input.text == ROUTINE)
        .count();
    assert_eq!(routines, 1);
    daemon.workers.stop().await;
    daemon.engine.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_routine_refused_while_stopping_keeps_its_run() {
    routine_refused_while_stopping(Refusal::WhileRunning, 0).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_routine_refused_after_the_stop_settled_it_keeps_its_run() {
    routine_refused_while_stopping(Refusal::AfterSettling, 100).await;
}

async fn routine_steered(steer: Admission) -> (Daemon, String, String, Gate) {
    let turn = Gate::default();
    let daemon = booted(ScriptedHarness::new(vec![
        ScriptStep::Submit(Admission::Accepted),
        ScriptStep::Steer(steer),
        ScriptStep::Wait(turn.clone()),
        completed(),
        ScriptStep::Submit(Admission::Accepted),
        completed(),
    ]))
    .await;
    let session = daemon.engine.create("create").await;
    saved_daily(&daemon, &session).await;
    daemon.engine.send(&session, "send", "First").await.unwrap();
    daemon
        .engine
        .calls_until("the first turn", |calls| submits(calls).len() == 1)
        .await;
    let run = run_daily(&daemon).await;
    daemon
        .engine
        .calls_until("the harness takes the steer", |calls| {
            calls.iter().any(|call| matches!(call, Call::Steer { .. }))
        })
        .await;
    (daemon, session, run, turn)
}

#[tokio::test(flavor = "multi_thread")]
async fn an_accepted_steer_ends_its_run_while_the_turn_it_joined_runs() {
    let (daemon, session, run, turn) = routine_steered(Admission::Accepted).await;
    runs_until(&daemon.engine, "the run ended", |runs| {
        runs.iter()
            .any(|(id, status)| *id == run && *status == AutomationRunStatus::Succeeded)
    })
    .await;
    let running = daemon.engine.fixture.find(&session).await.unwrap();
    assert_eq!(running.status, SessionStatus::Running);
    turn.release();
    daemon.workers.stop().await;
    daemon.engine.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_refused_steer_goes_as_its_own_turn_and_that_turn_ends_its_run() {
    let (daemon, session, run, turn) = routine_steered(Admission::rejected("busy")).await;
    assert_eq!(
        status_of(&daemon.engine.fixture, &run).await,
        Some(AutomationRunStatus::Running)
    );
    turn.release();
    daemon
        .engine
        .calls_until("the routine's own turn", |calls| {
            submits(calls).iter().any(|input| input.text == ROUTINE)
        })
        .await;
    runs_until(&daemon.engine, "its turn ended the run", |runs| {
        runs.iter()
            .any(|(id, status)| *id == run && *status == AutomationRunStatus::Succeeded)
    })
    .await;
    let value = daemon.engine.fixture.find(&session).await.unwrap();
    assert!(value.session.queued_messages.is_empty());
    daemon.workers.stop().await;
    daemon.engine.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_steer_refused_after_its_turn_ended_keeps_its_run() {
    let answer = Gate::default();
    let daemon = booted(ScriptedHarness::new(vec![
        ScriptStep::Submit(Admission::Accepted),
        ScriptStep::Wait(answer.clone()),
        completed(),
        ScriptStep::Steer(Admission::rejected("no running turn to steer")),
        ScriptStep::Submit(Admission::Accepted),
        completed(),
    ]))
    .await;
    let session = daemon.engine.create("create").await;
    saved_daily(&daemon, &session).await;
    daemon.engine.send(&session, "send", "First").await.unwrap();
    daemon
        .engine
        .calls_until("the first turn", |calls| submits(calls).len() == 1)
        .await;
    let run = run_daily(&daemon).await;
    daemon
        .engine
        .calls_until("the steer with the harness", |calls| {
            calls.iter().any(|call| matches!(call, Call::Steer { .. }))
        })
        .await;
    answer.release();
    daemon
        .engine
        .calls_until("the routine's own turn", |calls| {
            submits(calls).iter().any(|input| input.text == ROUTINE)
        })
        .await;
    runs_until(&daemon.engine, "its turn ended the run", |runs| {
        runs.iter()
            .any(|(id, status)| *id == run && *status == AutomationRunStatus::Succeeded)
    })
    .await;
    daemon.workers.stop().await;
    daemon.engine.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_steer_of_unknown_fate_outside_a_queue_fails_its_run() {
    let (daemon, _, run, turn) = routine_steered(Admission::Unknown {
        reason: "steer reply timed out".to_owned(),
    })
    .await;
    runs_until(&daemon.engine, "the run ended", |runs| {
        runs.iter()
            .any(|(id, status)| *id == run && *status == AutomationRunStatus::Failed)
    })
    .await;
    turn.release();
    daemon.workers.stop().await;
    daemon.engine.stop().await;
}
