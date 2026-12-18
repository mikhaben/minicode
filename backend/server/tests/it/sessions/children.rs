use std::collections::BTreeSet;
use std::sync::Arc;

use minicode_agents::ledger::Ledger;
use minicode_client::Step;
use minicode_integrations::claude;
use minicode_kernel::CommandId;
use minicode_protocol::AppId;
use minicode_protocol::Method;
use minicode_protocol::sessions::{
    HostSession, QueueStatus, SessionDeleteParams, SessionStatus, SessionUpdateParams,
    SessionsCreate, SessionsDelete, SessionsListEvent, SessionsListParams, SessionsListSnapshot,
    SessionsListTopic, SessionsSend, SessionsUpdate,
};
use minicode_sessions::agents::{CreationKind, NewCreation};
use minicode_sessions::decide::CommandContext;
use minicode_testkit::{Call, ScriptStep, ScriptedHarness};
use serde_json::json;

use super::{Fixture, Host, Wiring, ctx};
use crate::client::SchemaCheck;
use crate::support::test_module::WAIT;

pub(super) async fn agents_host(harness: ScriptedHarness) -> Host {
    let wiring = Wiring {
        agents: Some(Arc::new(Ledger::new())),
        ..Wiring::default()
    };
    Host::on(Fixture::with_agents().await, harness, wiring).await
}

pub(super) async fn create(host: &Host, id: &str, mode: Option<&str>) -> String {
    let mut params = json!({ "projectId": host.fixture.project.id, "harness": "claude",
        "model": "claude:sonnet-5", "runtimeMode": "supervised" });
    if let Some(mode) = mode {
        params["agentMode"] = json!(mode);
    }
    let receipt = host
        .module
        .core()
        .command(SessionsCreate::NAME, params, ctx(id))
        .await
        .unwrap();
    receipt.session_id
}

pub(super) async fn start(
    host: &Host,
    id: &str,
    creator: &str,
    kind: CreationKind,
    depth: u32,
) -> String {
    let params = json!({ "projectId": host.fixture.project.id, "harness": "claude",
        "model": "claude:sonnet-5", "runtimeMode": "supervised" });
    let context = CommandContext {
        creation: Some(NewCreation {
            creator_id: creator.to_owned(),
            creator_harness: claude::ID,
            kind,
            depth,
            may_orchestrate: kind == CreationKind::Attached,
            reports_at_creation: true,
        }),
        ..CommandContext::system(CommandId(id.to_owned()), AppId::MINICODE)
    };
    let receipt = host
        .module
        .core()
        .command(SessionsCreate::NAME, params, context)
        .await
        .unwrap();
    receipt.session_id
}

pub(super) async fn until(
    host: &Host,
    session: &str,
    what: &str,
    done: impl Fn(&HostSession) -> bool,
) {
    let mut events = host.events();
    let deadline = tokio::time::Instant::now() + WAIT;
    loop {
        if host.fixture.find(session).await.as_ref().is_some_and(&done) {
            return;
        }
        if tokio::time::timeout_at(deadline, events.recv())
            .await
            .is_err()
        {
            panic!("{what}: not within {WAIT:?}");
        }
    }
}

async fn listed(client: &minicode_client::Client, host: &Host) -> BTreeSet<String> {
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
    match list.next().await.unwrap().unwrap() {
        Step::Snapshot {
            data: SessionsListSnapshot::List(data),
            ..
        } => data.into_iter().map(|row| row.id).collect(),
        other => panic!("expected the list's snapshot, got {other:?}"),
    }
}

fn ids(ids: &[&String]) -> BTreeSet<String> {
    ids.iter().map(|id| (*id).clone()).collect()
}

async fn count(host: &Host, sql: &str) -> u64 {
    host.fixture.rows(sql).await[0][0]
        .as_deref()
        .unwrap()
        .parse()
        .unwrap()
}

fn delete(host: &Host, session: &str) -> SessionDeleteParams {
    SessionDeleteParams {
        app: None,
        project_id: host.fixture.project.id.clone(),
        session_id: session.to_owned(),
    }
}

fn archive(host: &Host, session: &str, archived: bool) -> SessionUpdateParams {
    serde_json::from_value(
        json!({ "projectId": host.fixture.project.id, "sessionId": session,
        "archived": archived }),
    )
    .unwrap()
}

async fn archived(host: &Host, session: &str) -> bool {
    host.fixture.find(session).await.unwrap().archived
}

#[tokio::test]
async fn an_archive_of_a_working_tree_stops_it_only_when_approved() {
    let accepted = || ScriptStep::Submit(minicode_harness::api::Admission::Accepted);
    let harness = ScriptedHarness::new(Vec::new()).then(vec![accepted()]);
    let host = agents_host(harness).await;
    let check = SchemaCheck::default();
    let client = host.client("client-a", &check).await;
    let parent = create(&host, "create-parent", None).await;
    let child = start(&host, "start-child", &parent, CreationKind::Attached, 1).await;
    let params = json!({ "sessionId": child, "text": "Check the tests" });
    host.module
        .core()
        .command(SessionsSend::NAME, params, ctx("send-child"))
        .await
        .unwrap();
    until(&host, &child, "the child's turn runs", |value| {
        value.status == SessionStatus::Running
    })
    .await;

    let params = json!({ "sessionId": child, "text": "Then this", "followUp": "queue" });
    host.module
        .core()
        .command("sessions.queue", params, ctx("queue-child"))
        .await
        .unwrap();

    let refused = client
        .command::<SessionsUpdate>(
            CommandId("archive-unapproved".to_owned()),
            archive(&host, &parent, true),
        )
        .await
        .unwrap_err();
    assert!(
        format!("{refused:?}").contains("session_working"),
        "{refused:?}"
    );
    assert!(!archived(&host, &parent).await);
    assert!(!archived(&host, &child).await);
    assert_eq!(
        host.fixture.find(&child).await.unwrap().status,
        SessionStatus::Running,
        "a refused archive stopped the turn"
    );

    let mut approved = archive(&host, &parent, true);
    approved.stop_working = Some(true);
    let summary = client
        .command::<SessionsUpdate>(CommandId("archive-approved".to_owned()), approved.clone())
        .await
        .unwrap();
    assert!(summary.session.archived);
    assert!(archived(&host, &child).await);
    let stopped = host.fixture.find(&child).await.unwrap();
    assert_ne!(stopped.status, SessionStatus::Running);
    assert!(
        !host
            .module
            .core()
            .is_retiring(&minicode_kernel::SessionId(parent.clone()))
    );
    assert!(
        !host
            .module
            .core()
            .is_retiring(&minicode_kernel::SessionId(child.clone()))
    );

    let parks = || {
        host.harness
            .calls()
            .iter()
            .filter(|call| matches!(call, Call::Park { .. }))
            .count()
    };
    let before = parks();
    let replay = client
        .command::<SessionsUpdate>(CommandId("archive-approved".to_owned()), approved)
        .await
        .unwrap();
    assert!(replay.session.archived);
    assert_eq!(parks(), before, "a replay stopped something");

    let waiting = host.fixture.find(&child).await.unwrap();
    assert_eq!(waiting.session.queued_messages.len(), 1);
    assert_eq!(
        super::submits(&host.harness.calls()).len(),
        1,
        "a turn ran on the way to the archive"
    );
    client
        .command::<SessionsUpdate>(
            CommandId("unarchive-parent".to_owned()),
            archive(&host, &parent, false),
        )
        .await
        .unwrap();
    let back = host.fixture.find(&child).await.unwrap();
    assert_eq!(back.session.queued_messages.len(), 1);
    assert_eq!(back.session.queue_status, Some(QueueStatus::Paused));
}

#[tokio::test]
async fn deleting_a_session_deletes_the_agents_it_started_below_it() {
    let harness = ScriptedHarness::new(Vec::new()).then(vec![ScriptStep::Submit(
        minicode_harness::api::Admission::Accepted,
    )]);
    let host = agents_host(harness).await;
    let check = SchemaCheck::default();
    let client = host.client("client-a", &check).await;
    let parent = create(&host, "create-parent", None).await;
    let child = start(&host, "start-child", &parent, CreationKind::Attached, 1).await;
    let grandchild = start(&host, "start-grandchild", &child, CreationKind::Attached, 2).await;
    let operator = create(&host, "create-operator", Some("operator")).await;
    let opened = start(&host, "start-opened", &operator, CreationKind::Tab, 0).await;
    let other = create(&host, "create-other", None).await;
    let parent_of = async |id: &str| {
        host.fixture
            .find(id)
            .await
            .unwrap()
            .session
            .parent_session_id
    };
    assert_eq!(parent_of(&child).await.as_deref(), Some(parent.as_str()));
    assert_eq!(
        parent_of(&grandchild).await.as_deref(),
        Some(child.as_str())
    );
    assert_eq!(parent_of(&opened).await, None);
    let params = json!({ "sessionId": child, "text": "Check the tests" });
    host.module
        .core()
        .command(SessionsSend::NAME, params, ctx("send-child"))
        .await
        .unwrap();
    until(&host, &child, "the child's turn runs", |value| {
        value.status == SessionStatus::Running
    })
    .await;
    let mut list = client
        .subscribe::<SessionsListTopic>(
            SessionsListParams {
                app: None,
                project_id: host.fixture.project.id.clone(),
                accept_unchanged: None,
                filter: None,
                known: None,
            },
            None,
        )
        .await
        .unwrap();
    assert!(matches!(
        list.next().await.unwrap().unwrap(),
        Step::Snapshot { .. }
    ));

    client
        .command::<SessionsDelete>(
            CommandId("delete-parent".to_owned()),
            delete(&host, &parent),
        )
        .await
        .unwrap();
    let gone = ids(&[&parent, &child, &grandchild]);
    let mut removed = BTreeSet::new();
    while removed != gone {
        let step = tokio::time::timeout(WAIT, list.next())
            .await
            .unwrap_or_else(|_| panic!("the list removed only {removed:?} of {gone:?}"))
            .unwrap()
            .unwrap();
        if let Step::Event {
            data: SessionsListEvent::Remove { session_id },
            ..
        } = step
        {
            assert!(gone.contains(&session_id), "the list removed {session_id}");
            removed.insert(session_id);
        }
    }
    for id in &gone {
        assert!(host.fixture.find(id).await.is_none(), "{id} outlived it");
    }
    assert!(
        host.harness
            .calls()
            .iter()
            .any(|call| matches!(call, Call::Park { .. })),
        "the running child's process wasn't stopped"
    );
    let creations = format!(
        "SELECT COUNT(*) FROM agent_creations WHERE session_id IN ('{child}', '{grandchild}')"
    );
    assert_eq!(count(&host, &creations).await, 0);
    let watches = format!("SELECT COUNT(*) FROM agent_watches WHERE watcher_id = '{parent}'");
    assert_eq!(count(&host, &watches).await, 0);
    assert_eq!(
        listed(&client, &host).await,
        ids(&[&operator, &opened, &other])
    );

    client
        .command::<SessionsDelete>(
            CommandId("delete-operator".to_owned()),
            delete(&host, &operator),
        )
        .await
        .unwrap();
    assert_eq!(listed(&client, &host).await, ids(&[&opened, &other]));
    assert_eq!(parent_of(&opened).await, None);
    check.assert_clean();
}

#[tokio::test]
async fn archiving_a_session_archives_the_agents_it_started_below_it() {
    let host = agents_host(ScriptedHarness::new(Vec::new())).await;
    let check = SchemaCheck::default();
    let client = host.client("client-a", &check).await;
    let parent = create(&host, "create-parent", None).await;
    let child = start(&host, "start-child", &parent, CreationKind::Attached, 1).await;
    let grandchild = start(&host, "start-grandchild", &child, CreationKind::Attached, 2).await;
    let operator = create(&host, "create-operator", Some("operator")).await;
    let opened = start(&host, "start-opened", &operator, CreationKind::Tab, 0).await;

    let summary = client
        .command::<SessionsUpdate>(
            CommandId("archive-parent".to_owned()),
            archive(&host, &parent, true),
        )
        .await
        .unwrap();
    assert!(summary.session.archived);
    assert!(archived(&host, &child).await && archived(&host, &grandchild).await);
    assert!(!archived(&host, &operator).await && !archived(&host, &opened).await);

    client
        .command::<SessionsUpdate>(
            CommandId("unarchive-parent".to_owned()),
            archive(&host, &parent, false),
        )
        .await
        .unwrap();
    assert!(!archived(&host, &parent).await);
    assert!(!archived(&host, &child).await && !archived(&host, &grandchild).await);

    client
        .command::<SessionsUpdate>(
            CommandId("archive-operator".to_owned()),
            archive(&host, &operator, true),
        )
        .await
        .unwrap();
    assert!(archived(&host, &operator).await);
    assert!(!archived(&host, &opened).await);
    check.assert_clean();
}
