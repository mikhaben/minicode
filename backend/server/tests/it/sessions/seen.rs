use minicode_client::{Client, Step, Subscription};
use minicode_harness::api::{Admission, HarnessEvent, HarnessSignal};
use minicode_kernel::error::ErrorCode;
use minicode_kernel::{CommandId, ManualClock, SessionId};
use minicode_organization::OrganizationModule;
use minicode_platform::store::Store;
use minicode_protocol::AppId;
use minicode_protocol::Method;
use minicode_protocol::sessions::{
    HostSessionSummary, SessionMarkSeenParams, SessionStatus, SessionsCreate, SessionsListParams,
    SessionsListSnapshot, SessionsListTopic, SessionsMarkSeen, SessionsSend, SessionsUpdate,
    TurnState,
};
use minicode_runtime::Module;
use minicode_runtime::backend::SCHEMA as BACKEND_SCHEMA;
use minicode_runtime::settings::SCHEMA as SETTINGS_SCHEMA;
use minicode_runtime::{CallContext, ClientInfo, Handler, Registry, Running, Via};
use minicode_sessions::SCHEMA as SESSIONS_SCHEMA;
use minicode_sessions::api::SessionEvent;
use minicode_sessions::metadata::SessionPatch;
use minicode_sessions::store::SessionStore;
use minicode_testkit::{ScriptStep, ScriptedHarness};
use serde_json::json;

use super::{Engine, Fixture, Host, completed, fields, next_upsert, upserts_until};
use crate::client::SchemaCheck;
use crate::support::server_error;
use crate::support::test_module::WAIT;

async fn create(host: &Host, client: &Client, id: &str) -> String {
    let params = serde_json::from_value(json!({ "projectId": host.fixture.project.id,
        "harness": "claude", "model": "claude:sonnet-5", "runtimeMode": "supervised" }))
    .unwrap();
    client
        .command::<SessionsCreate>(CommandId(id.to_owned()), params)
        .await
        .unwrap()
        .session_id
}

async fn list(
    host: &Host,
    client: &Client,
    session: &str,
) -> (Subscription<SessionsListTopic>, HostSessionSummary) {
    let params = SessionsListParams {
        app: None,
        project_id: host.fixture.project.id.clone(),
        accept_unchanged: None,
        filter: None,
        known: None,
    };
    let mut list = client
        .subscribe::<SessionsListTopic>(params, None)
        .await
        .unwrap();
    let Some(Ok(Step::Snapshot {
        data: SessionsListSnapshot::List(data),
        ..
    })) = list.next().await
    else {
        panic!("the list opens with a snapshot");
    };
    let summary = data
        .into_iter()
        .find(|summary| summary.id == session)
        .expect("the session is listed");
    (list, summary)
}

fn mark(host: &Host, session: &str) -> SessionMarkSeenParams {
    SessionMarkSeenParams {
        app: None,
        project_id: host.fixture.project.id.clone(),
        session_id: session.to_owned(),
    }
}

async fn mark_engine(
    engine: &Engine,
    session: &str,
) -> minicode_protocol::sessions::SessionMarkSeenResult {
    let mut registry = Registry::new();
    std::sync::Arc::clone(&engine.module).bind(&mut registry);
    let Handler::Plain(handler) = registry
        .method_entry(SessionsMarkSeen::NAME)
        .unwrap()
        .handler
        .clone()
    else {
        panic!("markSeen is a plain method");
    };
    let context = CallContext {
        client: ClientInfo {
            id: minicode_kernel::ClientId("phone".into()),
            kind: minicode_protocol::ClientKind::Desktop,
            name: "Phone".into(),
            app: Some(minicode_protocol::AppId::MINICODE),
            features: Vec::new(),
            connected_at: 0,
            focused_at: None,
            window: None,
            via: Via::Socket,
            device: None,
        },
        connection: 0,
        env: None,
        grant: None,
        command_id: None,
        cancel: tokio_util::sync::CancellationToken::new(),
    };
    let result = handler(
        context,
        json!({"projectId":engine.fixture.project.id,"sessionId":session}),
    )
    .await
    .unwrap();
    serde_json::from_value(result).unwrap()
}

#[tokio::test]
async fn mark_seen_persists_and_emits() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("phone", &check).await;
    let session = create(&host, &client, "create").await;
    let (mut list, before) = list(&host, &client, &session).await;
    assert_eq!(before.seen_at, None);

    let seen = client
        .call::<SessionsMarkSeen>(mark(&host, &session))
        .await
        .unwrap();
    let upserted = next_upsert(&mut list).await;
    assert_eq!(upserted.id, session);
    assert_eq!(upserted.seen_at, Some(seen.seen_at));
    assert_eq!(upserted.revision, before.revision + 1);

    let reopened = Store::open(
        &host.fixture.sandbox.root().join("host.db"),
        &[
            minicode_platform::store::ModuleSchema {
                id: "backend",
                schema: BACKEND_SCHEMA,
                migrations: &[],
            },
            minicode_platform::store::ModuleSchema {
                id: "settings",
                schema: SETTINGS_SCHEMA,
                migrations: &[],
            },
            minicode_platform::store::ModuleSchema {
                id: OrganizationModule::ID,
                schema: OrganizationModule::SCHEMA,
                migrations: &[],
            },
            minicode_platform::store::ModuleSchema {
                id: "sessions",
                schema: SESSIONS_SCHEMA,
                migrations: &[],
            },
        ],
    )
    .unwrap();
    let id = session.clone();
    let stored = SessionStore::read(&reopened, move |conn| SessionStore::find(conn, &id))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(stored.seen_at, Some(seen.seen_at));
    let id = session.clone();
    let summary = SessionStore::read(&reopened, move |conn| SessionStore::summary(conn, &id))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(summary, upserted);
    check.assert_clean();
}

#[tokio::test]
async fn mark_seen_keeps_updated_at() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("phone", &check).await;
    let session = create(&host, &client, "create").await;
    let (mut list, before) = list(&host, &client, &session).await;
    for _ in 0..2 {
        let seen = client
            .call::<SessionsMarkSeen>(mark(&host, &session))
            .await
            .unwrap();
        let upserted = next_upsert(&mut list).await;
        assert_eq!(
            (upserted.created_at, upserted.updated_at),
            (before.created_at, before.updated_at)
        );
        assert_eq!(upserted.seen_at, Some(seen.seen_at));
        assert!(seen.seen_at >= upserted.updated_at);
    }
    check.assert_clean();
}

#[tokio::test]
async fn a_cold_large_session_is_marked_without_accessing_block_rows() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("phone", &check).await;
    let mut value = host.fixture.session(
        "cold",
        (0..400)
            .map(|n| super::assistant(&format!("b{n}"), &"x".repeat(800)))
            .collect(),
    );
    value.archived = true;
    value.run_id = Some("previous-run".into());
    value.session.branch = Some("mc/history".into());
    let mut turn = super::user("last-turn", "Previous work");
    let minicode_protocol::sessions::Block::User(user) = &mut turn else {
        unreachable!()
    };
    user.turn = Some(minicode_protocol::sessions::LatestTurn {
        run_id: "previous-run".into(),
        state: TurnState::Failed,
        error: Some("previous failure".into()),
        dispatched_at: Some(90),
        accepted_at: Some(95),
        ..minicode_protocol::sessions::LatestTurn::default()
    });
    value.session.blocks[0] = std::sync::Arc::new(turn);
    host.publish(&value, None, fields()).await;
    let (mut list, before) = list(&host, &client, "cold").await;
    let mut events = host.events();
    host.fixture
        .sql(
            "
        CREATE TABLE block_writes (kind TEXT);
        CREATE TRIGGER log_insert AFTER INSERT ON session_blocks
            BEGIN INSERT INTO block_writes VALUES ('insert'); END;
        CREATE TRIGGER log_update AFTER UPDATE ON session_blocks
            BEGIN INSERT INTO block_writes VALUES ('update'); END;
        CREATE TRIGGER log_delete AFTER DELETE ON session_blocks
            BEGIN INSERT INTO block_writes VALUES ('delete'); END;
        ALTER TABLE session_blocks RENAME TO stored_blocks;
        CREATE VIEW session_blocks AS SELECT * FROM stored_blocks
            WHERE abs(-9223372036854775808) = 0;
    ",
        )
        .await;
    let error = host
        .fixture
        .store
        .read(|conn| {
            Ok(
                conn.query_row("SELECT count(*) FROM session_blocks", [], |row| {
                    row.get::<_, i64>(0)
                })?,
            )
        })
        .await
        .unwrap_err();
    assert!(error.to_string().contains("integer overflow"), "{error}");

    for revision in [2, 3] {
        let seen = client
            .call::<SessionsMarkSeen>(mark(&host, "cold"))
            .await
            .unwrap();
        let mut expected = before.clone();
        expected.revision = revision;
        expected.seen_at = Some(seen.seen_at);
        assert_eq!(next_upsert(&mut list).await, expected);
        assert_eq!(
            events.recv().await.unwrap(),
            SessionEvent::Changed {
                session_id: SessionId("cold".into()),
                app: AppId::MINICODE,
                revision,
            }
        );
        assert_eq!(
            events.recv().await.unwrap(),
            SessionEvent::ListChanged {
                project_id: host.fixture.project.id.clone(),
                session: Some(SessionId("cold".into())),
            }
        );
        assert_eq!(
            host.module
                .api()
                .summary_any_app(&SessionId("cold".into()))
                .await
                .unwrap(),
            Some(expected)
        );
        value.revision = revision;
        value.seen_at = Some(seen.seen_at);
    }
    assert!(
        host.fixture
            .rows("SELECT kind FROM block_writes")
            .await
            .is_empty()
    );
    host.fixture
        .sql("DROP VIEW session_blocks; ALTER TABLE stored_blocks RENAME TO session_blocks;")
        .await;
    assert_eq!(host.fixture.find("cold").await.unwrap(), value);
    check.assert_clean();
}

#[tokio::test]
async fn repeated_cold_marks_and_a_turn_start_keep_dense_ordered_revisions() {
    let fixture = Fixture::new().await;
    let value = fixture.session("cold", Vec::new());
    fixture
        .save(
            &value,
            None,
            fields(),
            minicode_sessions::store::SaveEvent::Changed,
        )
        .await;
    let clock = ManualClock::new(200);
    let harness = ScriptedHarness::new(vec![
        ScriptStep::Submit(Admission::Accepted),
        ScriptStep::Interrupt,
        completed(),
    ]);
    let engine = Engine::boot(fixture, harness, clock.clock()).await;
    let mut events = engine.events();
    for (now, revision) in [(200, 2), (300, 3)] {
        clock.set_ms(now);
        assert_eq!(mark_engine(&engine, "cold").await.seen_at, now);
        let summary = engine
            .module
            .api()
            .summary_any_app(&SessionId("cold".into()))
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            (summary.revision, summary.seen_at, summary.updated_at),
            (revision, Some(now), 100)
        );
        assert_eq!(
            events.recv().await.unwrap(),
            SessionEvent::Changed {
                session_id: SessionId("cold".into()),
                app: AppId::MINICODE,
                revision
            }
        );
        assert!(matches!(
            events.recv().await.unwrap(),
            SessionEvent::ListChanged { .. }
        ));
    }
    clock.set_ms(400);
    let (seen, sent) = {
        let mut seen = std::pin::pin!(mark_engine(&engine, "cold"));
        assert!(futures::poll!(&mut seen).is_pending());
        let mut sent = std::pin::pin!(engine.send("cold", "send", "Work"));
        assert!(futures::poll!(&mut sent).is_pending());
        tokio::join!(seen, sent)
    };
    assert_eq!(seen.seen_at, 400);
    assert_eq!(sent.unwrap().revision, 5);
    assert_eq!(
        events.recv().await.unwrap(),
        SessionEvent::Changed {
            session_id: SessionId("cold".into()),
            app: AppId::MINICODE,
            revision: 4
        }
    );
    assert!(matches!(
        events.recv().await.unwrap(),
        SessionEvent::ListChanged { .. }
    ));
    assert_eq!(
        events.recv().await.unwrap(),
        SessionEvent::Changed {
            session_id: SessionId("cold".into()),
            app: AppId::MINICODE,
            revision: 5
        }
    );
    let stored = engine.fixture.find("cold").await.unwrap();
    assert_eq!(stored.seen_at, Some(400));
    assert_eq!(stored.status, SessionStatus::Running);
    engine.stop().await;
}

#[tokio::test]
async fn a_failed_cold_mark_does_not_change_or_publish_the_session() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("phone", &check).await;
    let value = host
        .fixture
        .session("cold", vec![super::assistant("a", "history")]);
    host.publish(&value, None, fields()).await;
    let mut events = host.events();
    host.fixture.sql("CREATE TRIGGER fail_seen BEFORE UPDATE ON sessions BEGIN SELECT RAISE(ABORT, 'seen write failed'); END;").await;
    let error = server_error(client.call::<SessionsMarkSeen>(mark(&host, "cold")).await);
    assert_eq!(error.code, ErrorCode::Internal);
    assert!(error.message.contains("seen write failed"), "{error:?}");
    assert_eq!(host.fixture.find("cold").await.unwrap(), value);
    host.fixture.sql("DROP TRIGGER fail_seen").await;
    client
        .call::<SessionsMarkSeen>(mark(&host, "cold"))
        .await
        .unwrap();
    assert_eq!(
        events.recv().await.unwrap(),
        SessionEvent::Changed {
            session_id: SessionId("cold".into()),
            app: AppId::MINICODE,
            revision: 2
        }
    );
    assert!(matches!(
        events.recv().await.unwrap(),
        SessionEvent::ListChanged { .. }
    ));
    assert!(matches!(
        events.try_recv(),
        Err(tokio::sync::broadcast::error::TryRecvError::Empty)
    ));
    check.assert_clean();
}

#[tokio::test]
async fn a_cold_mark_still_looks_up_a_missing_usage_reset_without_reading_blocks() {
    struct Usage(tokio::sync::mpsc::UnboundedSender<String>);
    impl minicode_sessions::ports::UsageResets for Usage {
        fn exhausted_reset(
            &self,
            _provider: minicode_protocol::accounts::AccountProvider,
            place: String,
        ) -> futures::future::BoxFuture<'_, Option<i64>> {
            self.0.send(place).unwrap();
            Box::pin(async { None })
        }
    }

    let (called, mut calls) = tokio::sync::mpsc::unbounded_channel();
    let host = Host::wired(
        ScriptedHarness::new(Vec::new()).with_account_provider("claude"),
        super::Wiring {
            usage: Some(std::sync::Arc::new(Usage(called))),
            ..super::Wiring::default()
        },
    )
    .await;
    let check = SchemaCheck::default();
    let client = host.client("phone", &check).await;
    let mut value = host
        .fixture
        .session("cold", vec![super::assistant("a", "history")]);
    value.session.usage_limit = Some(minicode_protocol::sessions::UsageLimit::default());
    host.publish(&value, None, fields()).await;
    host.fixture.sql("ALTER TABLE session_blocks RENAME TO stored_blocks;
        CREATE VIEW session_blocks AS SELECT * FROM stored_blocks WHERE abs(-9223372036854775808) = 0;").await;
    client
        .call::<SessionsMarkSeen>(mark(&host, "cold"))
        .await
        .unwrap();
    assert_eq!(
        tokio::time::timeout(WAIT, calls.recv())
            .await
            .expect("the usage reset wasn't requested"),
        Some("default".to_owned())
    );
    client
        .call::<SessionsMarkSeen>(mark(&host, "cold"))
        .await
        .unwrap();
    assert!(matches!(
        calls.try_recv(),
        Err(tokio::sync::mpsc::error::TryRecvError::Empty)
    ));
    host.fixture
        .sql("DROP VIEW session_blocks; ALTER TABLE stored_blocks RENAME TO session_blocks;")
        .await;
    check.assert_clean();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_loaded_mark_flushes_pending_output_before_recording_seen() {
    const PROBE: &str = "MINICODE_SEEN_PROBE";
    const POINT: &str = "sessions.output.after_apply";
    if std::env::var_os(PROBE).is_none() {
        return crate::support::pause::run_alone(
            module_path!(),
            PROBE,
            "a_loaded_mark_flushes_pending_output_before_recording_seen",
            POINT,
        );
    }
    let clock = ManualClock::new(200);
    let harness = ScriptedHarness::new(vec![
        ScriptStep::Submit(Admission::Accepted),
        ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::MessageDelta {
            text: "Pending output".into(),
        })),
        ScriptStep::Interrupt,
        completed(),
    ]);
    let gate = harness.gate_submits();
    let fixture = Fixture::new().await;
    let value = fixture.session("running", Vec::new());
    fixture
        .save(
            &value,
            None,
            fields(),
            minicode_sessions::store::SaveEvent::Changed,
        )
        .await;
    let engine = Engine::boot(fixture, harness, clock.clock()).await;
    engine.send("running", "send", "Work").await.unwrap();
    crate::support::pause::reached(POINT).await;
    let before = engine.fixture.find("running").await.unwrap();
    clock.set_ms(300);
    let marked = {
        let mut marked = std::pin::pin!(mark_engine(&engine, "running"));
        let pending = futures::poll!(&mut marked).is_pending();
        crate::support::pause::release(POINT);
        assert!(pending);
        marked.await
    };
    assert_eq!(super::said(&before), "");
    assert_eq!(marked.seen_at, 300);
    let after = engine.fixture.find("running").await.unwrap();
    assert_eq!(super::said(&after), "Pending output");
    assert_eq!(
        (after.revision, after.seen_at),
        (before.revision + 2, Some(300))
    );
    assert_eq!(after.status, SessionStatus::Running);
    let rows = engine
        .fixture
        .rows(
            "SELECT revision FROM session_blocks WHERE json_extract(body, '$.role') = 'assistant'",
        )
        .await;
    assert_eq!(rows, [[Some((before.revision + 1).to_string())]]);
    gate.release();
    engine.stop().await;
}

#[tokio::test]
async fn unknown_session_is_not_found() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("phone", &check).await;
    let session = create(&host, &client, "create").await;
    let error = server_error(
        client
            .call::<SessionsMarkSeen>(mark(&host, "no-such-session"))
            .await,
    );
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::NotFound, Some("session_not_found"))
    );
    let foreign = SessionMarkSeenParams {
        project_id: "another-project".to_owned(),
        ..mark(&host, &session)
    };
    let error = server_error(client.call::<SessionsMarkSeen>(foreign).await);
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::BadRequest, Some("session_in_other_project"))
    );
    assert_eq!(host.fixture.find(&session).await.unwrap().seen_at, None);
    check.assert_clean();
}

#[tokio::test]
async fn a_watched_settle_stays_seen() {
    let harness = ScriptedHarness::new(vec![
        ScriptStep::Submit(Admission::Accepted),
        ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::MessageDelta {
            text: "Done.".to_owned(),
        })),
        completed(),
    ]);
    let host = Host::with(harness).await;
    let check = SchemaCheck::default();
    let client = host.client("phone", &check).await;
    let session = create(&host, &client, "create").await;
    let (mut list, _) = list(&host, &client, &session).await;
    let params = serde_json::from_value(json!({ "sessionId": session, "text": "Work" })).unwrap();
    client
        .command::<SessionsSend>(CommandId("send".to_owned()), params)
        .await
        .unwrap();
    let settled = |summary: &HostSessionSummary| {
        summary.status == SessionStatus::Idle
            && summary
                .latest_turn
                .as_ref()
                .is_some_and(|turn| turn.state == TurnState::Settled)
    };
    let upserts = upserts_until(&mut list, "the turn settles", settled).await;
    let settle = upserts.last().unwrap().clone();

    let seen = client
        .call::<SessionsMarkSeen>(mark(&host, &session))
        .await
        .unwrap();
    assert!(seen.seen_at >= settle.updated_at);
    let params = serde_json::from_value(json!({ "projectId": host.fixture.project.id,
        "sessionId": session, "archived": true }))
    .unwrap();
    client
        .command::<SessionsUpdate>(CommandId("archive".to_owned()), params)
        .await
        .unwrap();
    let later = upserts_until(&mut list, "the archive is listed", |summary| {
        summary.archived
    })
    .await;
    assert!(
        later
            .iter()
            .any(|summary| summary.seen_at == Some(seen.seen_at)),
        "{later:#?}"
    );
    for summary in &later {
        assert!(
            summary.updated_at <= seen.seen_at,
            "updatedAt {} moved past seenAt {}: {summary:#?}",
            summary.updated_at,
            seen.seen_at
        );
    }
    check.assert_clean();
}

#[tokio::test]
async fn a_late_branch_name_keeps_a_watched_settle_seen() {
    let fixture = Fixture::new().await;
    let mut value = fixture.session("watched", Vec::new());
    value.auto_worktree_branch = Some("mc/abcdefgh".to_owned());
    value.session.branch = value.auto_worktree_branch.clone();
    fixture
        .save(
            &value,
            None,
            fields(),
            minicode_sessions::store::SaveEvent::Changed,
        )
        .await;
    let clock = ManualClock::new(200);
    let harness = ScriptedHarness::new(vec![
        ScriptStep::Submit(Admission::Accepted),
        completed(),
        ScriptStep::Submit(Admission::Accepted),
        completed(),
    ]);
    let engine = Engine::boot(fixture, harness, clock.clock()).await;
    engine.send("watched", "send", "Work").await.unwrap();
    let settled = engine
        .until("watched", "the turn settles", |value| {
            value.status == SessionStatus::Idle
        })
        .await;
    clock.set_ms(300);
    let id = SessionId("watched".to_owned());
    let seen = engine
        .module
        .api()
        .update_session(
            AppId::MINICODE,
            &id,
            SessionPatch {
                seen_at: Some(300),
                ..SessionPatch::default()
            },
        )
        .await
        .unwrap();
    assert_eq!(seen.updated_at, settled.updated_at);
    assert_eq!(seen.latest_turn.as_ref().unwrap().state, TurnState::Settled);

    clock.set_ms(400);
    let mut events = engine.events();
    engine
        .module
        .api()
        .branch_named(&id, "mc/abcdefgh".to_owned(), "mc/feature".to_owned())
        .await
        .unwrap();
    tokio::time::timeout(WAIT, async {
        loop {
            if matches!(events.recv().await.unwrap(), SessionEvent::ListChanged {
                session: Some(session), ..
            } if session == id)
            {
                break;
            }
        }
    })
    .await
    .expect("the named branch wakes the list");
    let named = engine
        .module
        .api()
        .summary_any_app(&id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(named.branch.as_deref(), Some("mc/feature"));
    assert_eq!(named.seen_at, seen.seen_at);
    assert_eq!(named.updated_at, seen.updated_at);
    assert!(named.updated_at <= named.seen_at.unwrap());

    clock.set_ms(500);
    engine
        .send("watched", "send-again", "More work")
        .await
        .unwrap();
    engine
        .until("watched", "the next turn settles", |value| {
            value.status == SessionStatus::Idle
        })
        .await;
    let later = engine
        .module
        .api()
        .summary_any_app(&id)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(
        later.latest_turn.as_ref().unwrap().state,
        TurnState::Settled
    );
    assert_eq!(later.seen_at, seen.seen_at);
    assert!(later.updated_at > later.seen_at.unwrap());
    engine.stop().await;
}
