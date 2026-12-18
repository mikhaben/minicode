use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use futures::FutureExt;
use futures::future::BoxFuture;
use minicode_client::Step;
use minicode_harness::api::{Admission, HarnessEvent, HarnessSignal};
use minicode_kernel::{CommandId, ManualClock};
use minicode_protocol::accounts::{AccountProvider, UsageFailureReason};
use minicode_protocol::history::SessionsList;
use minicode_protocol::sessions::{
    Block, HostSession, KnownSession, SessionStatus, SessionSync, SessionTopic, SessionTopicParams,
    SessionUsageLimitUpdateParams, SessionView, SessionsCreate, SessionsListParams,
    SessionsListResume, SessionsListSnapshot, SessionsListTopic, SessionsSend,
    SessionsUsageLimitUpdate, TurnQuota, TurnQuotaReason, UsageLimit,
};
use minicode_protocol::{AppId, Method};
use minicode_sessions::core::usage_resume::RECHECK;
use minicode_sessions::ports::{ActiveCapacity, UsageResets};
use minicode_sessions::store::{SaveEvent, SessionStore};
use minicode_testkit::{ScriptStep, ScriptedHarness};
use serde_json::json;
use tokio::sync::watch;

use super::topics::step;
use super::{
    Fixture, Host, Wiring, completed, ctx, fields, next, next_upsert, submits, upserts_until,
};
use crate::client::SchemaCheck;

#[tokio::test]
async fn sessions_list_reopen_with_known_rows_sends_only_changed_and_removed_rows() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("known", &check).await;
    let rows: Vec<HostSession> = ["kept", "edited", "deleted"]
        .into_iter()
        .map(|id| host.fixture.session(id, vec![]))
        .collect();
    for row in &rows {
        host.fixture
            .save(row, None, fields(), SaveEvent::Changed)
            .await;
    }
    let params = SessionsListParams {
        project_id: host.fixture.project.id.clone(),
        ..Default::default()
    };
    let mut list = client
        .subscribe::<SessionsListTopic>(params.clone(), None)
        .await
        .unwrap();
    let Step::Snapshot {
        data: SessionsListSnapshot::List(held),
        ..
    } = step(&mut list).await
    else {
        panic!("a list opened without known rows sends them all");
    };
    assert_eq!(held.len(), 3);
    drop(list);
    let known: Vec<KnownSession> = held
        .iter()
        .map(|row| KnownSession {
            id: row.id.clone(),
            revision: row.revision,
        })
        .collect();
    let edited = next(&rows[1], |row| row.session.title = "edited".to_owned());
    host.fixture
        .save(&edited, Some(&rows[1]), fields(), SaveEvent::Changed)
        .await;
    host.fixture
        .sql("DELETE FROM sessions WHERE id = 'deleted'")
        .await;
    let mut resumed = client
        .subscribe::<SessionsListTopic>(
            SessionsListParams {
                known: Some(known),
                ..params
            },
            None,
        )
        .await
        .unwrap();
    let Step::Snapshot {
        data: SessionsListSnapshot::Resume(SessionsListResume::Changed { sessions, removed }),
        ..
    } = step(&mut resumed).await
    else {
        panic!("a reopen with known rows answers changed");
    };
    let sent: Vec<(&str, &str)> = sessions
        .iter()
        .map(|row| (row.id.as_str(), row.title.as_str()))
        .collect();
    assert_eq!(sent, [("edited", "edited")]);
    assert_eq!(removed, ["deleted"]);
    check.assert_clean();
}

#[tokio::test]
async fn unopened_main_rows_publish_an_armed_reset_and_clear_it_on_resume() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let client = host.client("list-only", &check).await;
    let at = 1_800_000_600_000;
    let mut main = host.fixture.session("main", vec![]);
    let limit = UsageLimit {
        resets_at: Some(at),
        resume_at_reset: true,
        ..UsageLimit::default()
    };
    main.session.usage_limit = Some(limit.clone());
    let mut child = host.fixture.session("child", vec![]);
    child.session.parent_session_id = Some(main.session.id.clone());
    child.session.usage_limit = Some(limit);
    for row in [&main, &child] {
        host.publish(row, None, fields()).await;
    }
    let params = SessionsListParams {
        project_id: host.fixture.project.id.clone(),
        ..Default::default()
    };
    let mut list = client
        .subscribe::<SessionsListTopic>(params.clone(), None)
        .await
        .unwrap();
    let Step::Snapshot {
        data: SessionsListSnapshot::List(rows),
        ..
    } = step(&mut list).await
    else {
        panic!("expected initial rows");
    };
    assert_eq!(rows.len(), 2);
    assert_eq!(
        rows.iter()
            .find(|row| row.id == "main")
            .unwrap()
            .scheduled_resume_at,
        Some(at)
    );
    assert_eq!(
        rows.iter()
            .find(|row| row.id == "child")
            .unwrap()
            .scheduled_resume_at,
        None
    );

    let disabled = next(&main, |row| {
        row.session.usage_limit.as_mut().unwrap().resume_at_reset = false;
    });
    host.publish(&disabled, Some(&main), fields()).await;
    let listed = next_upsert(&mut list).await;
    assert_eq!(listed.id, "main");
    assert_eq!(listed.scheduled_resume_at, None);
    drop(list);

    let rearmed = next(&disabled, |row| {
        row.session.usage_limit.as_mut().unwrap().resume_at_reset = true;
    });
    host.publish(&rearmed, Some(&disabled), fields()).await;
    let known = rows
        .into_iter()
        .map(|row| KnownSession {
            revision: if row.id == listed.id {
                listed.revision
            } else {
                row.revision
            },
            id: row.id,
        })
        .collect();
    let mut resumed = client
        .subscribe::<SessionsListTopic>(
            SessionsListParams {
                known: Some(known),
                ..params
            },
            None,
        )
        .await
        .unwrap();
    let Step::Snapshot {
        data: SessionsListSnapshot::Resume(SessionsListResume::Changed { sessions, removed }),
        ..
    } = step(&mut resumed).await
    else {
        panic!("expected the reset armed while the list was closed");
    };
    assert!(removed.is_empty());
    let [row] = sessions.as_slice() else {
        panic!("expected only the changed main row");
    };
    assert_eq!(row.id, "main");
    assert_eq!(row.scheduled_resume_at, Some(at));

    let running = next(&rearmed, |row| {
        row.status = SessionStatus::Running;
        row.session.usage_limit = None;
    });
    host.publish(&running, Some(&rearmed), fields()).await;
    let listed = next_upsert(&mut resumed).await;
    assert_eq!(listed.status, SessionStatus::Running);
    assert_eq!(listed.scheduled_resume_at, None);
    check.assert_clean();
}

#[tokio::test]
async fn the_list_keeps_the_reset_time_until_the_only_continuation_runs() {
    const RESETS_AT: i64 = 1_800_000_600_000;
    let clock = ManualClock::new(RESETS_AT - 600_000);
    let fixture = Fixture::new().await;
    let mut row = fixture.session("armed", vec![]);
    row.session.usage_limit = Some(UsageLimit {
        resets_at: Some(RESETS_AT),
        resume_at_reset: true,
        ..UsageLimit::default()
    });
    fixture.save(&row, None, fields(), SaveEvent::Changed).await;
    let harness = ScriptedHarness::new(vec![ScriptStep::Submit(Admission::Accepted), completed()]);
    let host = Host::on_clock(fixture, harness, Wiring::default(), clock.clock()).await;
    let check = SchemaCheck::default();
    let client = host.client("reset-boundary", &check).await;
    let params = SessionsListParams {
        project_id: host.fixture.project.id.clone(),
        ..Default::default()
    };
    let mut list = client
        .subscribe::<SessionsListTopic>(params.clone(), None)
        .await
        .unwrap();
    let Step::Snapshot {
        data: SessionsListSnapshot::List(rows),
        ..
    } = step(&mut list).await
    else {
        panic!("expected an initial list");
    };
    assert_eq!(rows[0].scheduled_resume_at, Some(RESETS_AT));

    let barrier = async || {
        let refused = host
            .module
            .core()
            .command(
                SessionsUsageLimitUpdate::NAME,
                json!({"sessionId":"absent", "resumeAtReset":true}),
                ctx("barrier"),
            )
            .await;
        assert!(refused.is_err());
    };
    barrier().await;
    let fire = async |at| {
        tokio::time::pause();
        clock.set_ms(at);
        tokio::time::sleep(RECHECK + Duration::from_millis(1)).await;
        barrier().await;
        tokio::time::resume();
    };
    fire(RESETS_AT + 59_999).await;
    assert!(submits(&host.harness.calls()).is_empty());
    let mut current = client
        .subscribe::<SessionsListTopic>(params, None)
        .await
        .unwrap();
    let Step::Snapshot {
        data: SessionsListSnapshot::List(rows),
        ..
    } = step(&mut current).await
    else {
        panic!("expected the list during the grace period");
    };
    assert_eq!(rows[0].scheduled_resume_at, Some(RESETS_AT));
    assert!(list.next().now_or_never().is_none());

    fire(RESETS_AT + 60_000).await;
    let running = next_upsert(&mut list).await;
    assert_eq!(running.id, "armed");
    assert_eq!(running.status, SessionStatus::Running);
    assert_eq!(running.scheduled_resume_at, None);
    let settled = super::upserts_until(&mut list, "resume settles", |row| {
        row.status == SessionStatus::Idle
    })
    .await;
    assert_eq!(settled.last().unwrap().scheduled_resume_at, None);
    fire(RESETS_AT + 180_000).await;
    let calls = host.harness.calls();
    let [continuation] = submits(&calls)
        .try_into()
        .expect("exactly one continuation");
    assert_eq!(continuation.text, "Continue from where you left off.");
    check.assert_clean();
}

struct RecoveryProbe {
    capacity: Mutex<Option<ActiveCapacity>>,
    changes: watch::Sender<()>,
}

impl RecoveryProbe {
    fn new() -> Arc<Self> {
        let (changes, _) = watch::channel(());
        Arc::new(Self {
            capacity: Mutex::default(),
            changes,
        })
    }

    fn set(&self, capacity: Option<ActiveCapacity>) {
        *self.capacity.lock().unwrap_or_else(PoisonError::into_inner) = capacity;
        self.changes.send_replace(());
    }
}

impl UsageResets for RecoveryProbe {
    fn exhausted_reset(
        &self,
        _provider: AccountProvider,
        _place: String,
    ) -> BoxFuture<'_, Option<i64>> {
        Box::pin(async { None })
    }

    fn active_capacity(
        &self,
        _provider: AccountProvider,
        _place: String,
        _model: String,
    ) -> BoxFuture<'_, Option<ActiveCapacity>> {
        let found = self
            .capacity
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        Box::pin(async move { found })
    }

    fn recovery_changes(&self) -> Option<watch::Receiver<()>> {
        Some(self.changes.subscribe())
    }
}

fn recorded_quota(value: &HostSession) -> Option<TurnQuota> {
    value
        .session
        .blocks
        .iter()
        .rev()
        .find_map(|block| match &**block {
            Block::User(user) => user.turn.as_ref().and_then(|turn| turn.quota.clone()),
            _ => None,
        })
}

#[tokio::test]
async fn unopened_main_rows_clear_recovered_usage_limit_while_keeping_turn_history() {
    const START: i64 = 1_800_000_000_000;
    const FUTURE_RESET: i64 = START + 3_600_000;
    let clock = ManualClock::new(START);
    let recovery = RecoveryProbe::new();
    let harness = ScriptedHarness::new(vec![
        ScriptStep::Submit(Admission::Accepted),
        ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::UsageLimited {
            resets_at: Some(FUTURE_RESET),
            window: None,
        })),
        completed(),
    ])
    .with_account_provider("claude");
    let wiring = Wiring {
        usage: Some(Arc::clone(&recovery) as Arc<dyn UsageResets>),
        ..Wiring::default()
    };
    let host = Host::on_clock(Fixture::new().await, harness, wiring, clock.clock()).await;
    let check = SchemaCheck::default();
    let client = host.client("list-only-recovery", &check).await;
    let list_params = SessionsListParams {
        project_id: host.fixture.project.id.clone(),
        ..Default::default()
    };
    let mut list = client
        .subscribe::<SessionsListTopic>(list_params.clone(), None)
        .await
        .unwrap();
    let Step::Snapshot { .. } = step(&mut list).await else {
        panic!("expected initial list snapshot");
    };

    let created = client
        .command::<SessionsCreate>(
            CommandId("create-main".to_owned()),
            serde_json::from_value(json!({
                "projectId": host.fixture.project.id,
                "harness": "claude",
                "model": "claude:sonnet-5",
                "runtimeMode": "supervised",
            }))
            .unwrap(),
        )
        .await
        .unwrap()
        .session_id;
    client
        .command::<SessionsSend>(
            CommandId("send-main".to_owned()),
            serde_json::from_value(json!({
                "sessionId": created,
                "text": "Run task",
            }))
            .unwrap(),
        )
        .await
        .unwrap();

    let expected_quota = TurnQuota {
        reason: TurnQuotaReason::UsageLimit,
        account_id: None,
        window: None,
        resets_at: Some(FUTURE_RESET),
        resume_at_reset: Some(false),
        account_block: None,
    };
    let rows = upserts_until(&mut list, "unscheduled usage limit is listed", |row| {
        row.id == created
            && row.status == SessionStatus::Idle
            && row
                .latest_turn
                .as_ref()
                .is_some_and(|turn| turn.quota == Some(expected_quota.clone()))
    })
    .await;
    let limited_row = rows.last().unwrap().clone();
    assert_eq!(limited_row.scheduled_resume_at, None);

    let listed_before = client
        .call::<SessionsList>(list_params.clone())
        .await
        .unwrap();
    let listed_before_row = listed_before
        .iter()
        .find(|row| row.id == created)
        .expect("listed before recovery");
    assert_eq!(
        listed_before_row
            .latest_turn
            .as_ref()
            .and_then(|turn| turn.quota.clone()),
        Some(expected_quota.clone())
    );

    clock.set_ms(START + 60_000);
    recovery.set(Some(ActiveCapacity {
        identity: "claude-fresh".to_owned(),
        fetched_at: START + 60_000,
    }));

    let recovered_rows = upserts_until(&mut list, "recovered usage limit leaves list", |row| {
        row.id == created && row.revision > limited_row.revision
    })
    .await;
    let recovered_row = recovered_rows.last().unwrap();
    assert_eq!(recovered_row.scheduled_resume_at, None);
    assert_eq!(
        recovered_row
            .latest_turn
            .as_ref()
            .and_then(|t| t.quota.clone()),
        None
    );

    let listed_after = client
        .call::<SessionsList>(list_params.clone())
        .await
        .unwrap();
    let listed_after_row = listed_after
        .iter()
        .find(|row| row.id == created)
        .expect("listed after recovery");
    assert_eq!(
        listed_after_row
            .latest_turn
            .as_ref()
            .and_then(|turn| turn.quota.clone()),
        None
    );

    let mut reopened = client
        .subscribe::<SessionsListTopic>(
            SessionsListParams {
                known: Some(vec![KnownSession {
                    id: created.clone(),
                    revision: limited_row.revision,
                }]),
                ..list_params
            },
            None,
        )
        .await
        .unwrap();
    let Step::Snapshot {
        data: SessionsListSnapshot::Resume(SessionsListResume::Changed { sessions, removed }),
        ..
    } = step(&mut reopened).await
    else {
        panic!("expected changed resume after recovery");
    };
    assert!(removed.is_empty());
    let [resumed_row] = sessions.as_slice() else {
        panic!("expected only the recovered main row");
    };
    assert_eq!(
        resumed_row
            .latest_turn
            .as_ref()
            .and_then(|turn| turn.quota.clone()),
        None
    );

    let mut detail = client
        .subscribe::<SessionTopic>(
            SessionTopicParams {
                session_id: created.clone(),
                view: SessionView::Full,
                window: None,
                app: None,
            },
            None,
        )
        .await
        .unwrap();
    let Step::Snapshot {
        data: SessionSync::Snapshot { value, .. },
        ..
    } = step(&mut detail).await
    else {
        panic!("expected full session detail snapshot");
    };
    assert_eq!(value.session.usage_limit, None);
    assert_eq!(recorded_quota(&value), Some(expected_quota.clone()));

    let id_for_store = created.clone();
    let historical_summary = SessionStore::read(&host.fixture.store, move |conn| {
        SessionStore::summary(conn, &id_for_store)
    })
    .await
    .unwrap()
    .expect("historical summary exists");
    assert_eq!(
        historical_summary
            .latest_turn
            .as_ref()
            .and_then(|turn| turn.quota.clone()),
        Some(expected_quota.clone())
    );
    assert_eq!(submits(&host.harness.calls()).len(), 1);
    check.assert_clean();
}

#[tokio::test]
async fn unopened_main_rows_clear_dismissed_usage_limit_but_preserve_other_scopes() {
    const FUTURE_RESET: i64 = 1_800_003_600_000;
    let harness = ScriptedHarness::new(vec![
        ScriptStep::Submit(Admission::Accepted),
        ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::UsageLimited {
            resets_at: Some(FUTURE_RESET),
            window: None,
        })),
        completed(),
    ]);
    let host = Host::with(harness).await;
    let check = SchemaCheck::default();
    let client = host.client("dismiss-and-scopes", &check).await;
    let list_params = SessionsListParams {
        project_id: host.fixture.project.id.clone(),
        ..Default::default()
    };
    let mut list = client
        .subscribe::<SessionsListTopic>(list_params.clone(), None)
        .await
        .unwrap();
    let Step::Snapshot { .. } = step(&mut list).await else {
        panic!("expected initial list snapshot");
    };

    let main_id = client
        .command::<SessionsCreate>(
            CommandId("create-dismiss-main".to_owned()),
            serde_json::from_value(json!({
                "projectId": host.fixture.project.id,
                "harness": "claude",
                "model": "claude:sonnet-5",
                "runtimeMode": "supervised",
            }))
            .unwrap(),
        )
        .await
        .unwrap()
        .session_id;
    client
        .command::<SessionsSend>(
            CommandId("send-dismiss-main".to_owned()),
            serde_json::from_value(json!({
                "sessionId": main_id,
                "text": "Dismiss me",
            }))
            .unwrap(),
        )
        .await
        .unwrap();

    let usage_quota = TurnQuota {
        reason: TurnQuotaReason::UsageLimit,
        account_id: None,
        window: None,
        resets_at: Some(FUTURE_RESET),
        resume_at_reset: Some(false),
        account_block: None,
    };
    let rows = upserts_until(&mut list, "dismiss target is limited", |row| {
        row.id == main_id
            && row.status == SessionStatus::Idle
            && row
                .latest_turn
                .as_ref()
                .is_some_and(|turn| turn.quota == Some(usage_quota.clone()))
    })
    .await;
    let limited_rev = rows.last().unwrap().revision;

    client
        .command::<SessionsUsageLimitUpdate>(
            CommandId("dismiss-main".to_owned()),
            SessionUsageLimitUpdateParams {
                session_id: main_id.clone(),
                dismiss: true,
                resume_at_reset: None,
                resets_at: None,
                app: None,
            },
        )
        .await
        .unwrap();
    let dismissed_rows = upserts_until(&mut list, "dismissed usage limit leaves list", |row| {
        row.id == main_id && row.revision > limited_rev
    })
    .await;
    assert_eq!(
        dismissed_rows
            .last()
            .unwrap()
            .latest_turn
            .as_ref()
            .and_then(|turn| turn.quota.clone()),
        None
    );

    let saved_main = host.fixture.find(&main_id).await.unwrap();
    assert_eq!(saved_main.session.usage_limit, None);
    assert_eq!(recorded_quota(&saved_main), Some(usage_quota.clone()));

    let blocked_quota = TurnQuota {
        reason: TurnQuotaReason::AccountBlocked,
        account_id: None,
        window: None,
        resets_at: None,
        resume_at_reset: Some(false),
        account_block: Some(UsageFailureReason::CreditsExhausted),
    };
    let mut blocked_main = saved_main.clone();
    blocked_main.session.id = "blocked-main".to_owned();
    blocked_main.revision = 1;
    blocked_main.session.usage_limit = None;
    for block in &mut blocked_main.session.blocks {
        if let Block::User(user) = std::sync::Arc::make_mut(block)
            && let Some(turn) = user.turn.as_mut()
        {
            turn.quota = Some(blocked_quota.clone());
        }
    }
    host.fixture
        .save(&blocked_main, None, fields(), SaveEvent::Changed)
        .await;

    let mut child = saved_main.clone();
    child.session.id = "child-cleared".to_owned();
    child.revision = 1;
    child.session.parent_session_id = Some(main_id.clone());
    child.session.usage_limit = None;
    host.fixture
        .save(&child, None, fields(), SaveEvent::Changed)
        .await;

    let minibot_app = AppId::new("minibot");
    let mut minibot = saved_main.clone();
    minibot.session.id = "minibot-cleared".to_owned();
    minibot.app = minibot_app;
    minibot.revision = 1;
    minibot.session.usage_limit = None;
    host.fixture
        .save(&minibot, None, fields(), SaveEvent::Changed)
        .await;

    let listed = client.call::<SessionsList>(list_params).await.unwrap();
    let quota_of = |id: &str| {
        listed
            .iter()
            .find(|row| row.id == id)
            .unwrap_or_else(|| panic!("{id} is listed"))
            .latest_turn
            .as_ref()
            .and_then(|turn| turn.quota.clone())
    };
    assert_eq!(quota_of(&main_id), None);
    assert_eq!(quota_of("blocked-main"), Some(blocked_quota.clone()));
    assert_eq!(quota_of("child-cleared"), Some(usage_quota.clone()));

    let project_id = host.fixture.project.id.clone();
    let minibot_rows = SessionStore::read(&host.fixture.store, move |conn| {
        SessionStore::summaries(conn, minibot_app, &project_id, false)
    })
    .await
    .unwrap();
    let minibot_row = minibot_rows
        .iter()
        .find(|row| row.id == "minibot-cleared")
        .expect("minibot session listed");
    assert_eq!(
        minibot_row
            .latest_turn
            .as_ref()
            .and_then(|turn| turn.quota.clone()),
        Some(usage_quota.clone())
    );
    check.assert_clean();
}
