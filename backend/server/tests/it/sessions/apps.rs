use std::path::PathBuf;
use std::sync::Arc;

use minicode_agents::ledger::Ledger;
use minicode_client::{CallError, Client, RawRequest, Step};
use minicode_harness::api::{Admission, HarnessSignal, TurnOutcome};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_kernel::{Clock, CommandId, SessionId};
use minicode_protocol::AppId;
use minicode_protocol::history::{
    SessionSearchParams, SessionsArchive, SessionsArchiveParams, SessionsList, SessionsListLinked,
    SessionsListLinkedParams, SessionsSearch,
};
use minicode_protocol::sessions::{
    Block, HostSession, LinkedWorkItem, SessionDeleteParams, SessionTopic, SessionTopicParams,
    SessionUpdateParams, SessionView, SessionsDelete, SessionsListParams, SessionsListSnapshot,
    SessionsListTopic, SessionsUpdate, WorkItemKind,
};
use minicode_sessions::agents::{AgentCli, AgentEndpoint};
use minicode_sessions::decide::CommandContext;
use minicode_sessions::metadata::SessionPatch;
use minicode_sessions::store::SaveEvent;
use minicode_testkit::{Call, Gate, ScriptStep, ScriptedHarness};
use serde_json::{Value, json};

use super::child_agents::{child, engine, submit, task};
use super::{Engine, Fixture, Host, Wiring, completed, fields, user};
use crate::client::SchemaCheck;
use crate::support::server_error;

const MINIBOT: AppId = AppId::new("minibot");
const OWNED: &str = "owned-by-minicode";
const MISSING: &str = "missing-session";

async fn save(fixture: &Fixture, value: &HostSession) {
    fixture
        .save(value, None, fields(), SaveEvent::Changed)
        .await;
}

async fn seed(fixture: &Fixture, id: &str, app: AppId) {
    let mut value = fixture.session(id, vec![user("u", "find the needle")]);
    value.app = app;
    value.session.linked_work_item = Some(LinkedWorkItem {
        kind: WorkItemKind::Issue,
        repo: "fixture/repo".to_owned(),
        number: 1,
        url: "https://github.com/fixture/repo/issues/1".to_owned(),
    });
    save(fixture, &value).await;
}

fn params(method: &str, id: &str, project: &str) -> Option<Value> {
    let reply = json!({ "kind": "skipped" });
    Some(match method {
        "sessions.send"
        | "sessions.queue"
        | "sessions.steer"
        | "sessions.draft"
        | "sessions.addObjective"
        | "sessions.editLastTurn" => {
            json!({ "sessionId": id, "text": "hi" })
        }
        "sessions.cancel" | "sessions.compact" | "sessions.queue.resume" => {
            json!({ "sessionId": id })
        }
        "sessions.usageLimit.update" => json!({ "sessionId": id, "dismiss": true }),
        "sessions.approve" => {
            json!({ "sessionId": id, "runId": "r", "requestId": "q", "decision": "allow" })
        }
        "sessions.answer" => {
            json!({ "sessionId": id, "runId": "r", "requestId": "q", "reply": reply })
        }
        "sessions.keepQuestionOpen" => json!({ "sessionId": id, "runId": "r", "requestId": "q" }),
        "sessions.nativeAgents.stop" => {
            json!({ "sessionId": id, "agentId": "a", "executionId": "e" })
        }
        "sessions.nativeAgents.message" => json!({ "sessionId": id, "agentId": "a",
            "executionId": "e", "intent": "steer", "text": "hi" }),
        "sessions.nativeAgents.approve" => json!({ "sessionId": id, "agentId": "a",
            "executionId": "e", "requestId": "q", "decision": "allow" }),
        "sessions.nativeAgents.answer" => json!({ "sessionId": id, "agentId": "a",
            "executionId": "e", "requestId": "q", "reply": reply }),
        "sessions.configure" => {
            json!({ "sessionId": id, "model": "claude:test", "runtimeMode": "supervised" })
        }
        "sessions.setAgentMode" => json!({ "sessionId": id, "mode": "off" }),
        "sessions.updateObjective" => {
            json!({ "sessionId": id, "objectiveId": "o", "text": "hi" })
        }
        "sessions.removeObjective" => json!({ "sessionId": id, "objectiveId": "o" }),
        "sessions.removeDraft" => json!({ "sessionId": id, "draftBlockId": "d" }),
        "sessions.queue.update" => json!({ "sessionId": id, "queueId": "m", "text": "hi" }),
        "sessions.queue.move"
        | "sessions.queue.remove"
        | "sessions.queue.hold"
        | "sessions.queue.release"
        | "sessions.queue.steer"
        | "sessions.queue.forceSteer" => json!({ "sessionId": id, "queueId": "m" }),
        "sessions.undoSend" => json!({ "sessionId": id, "messageId": "m" }),
        "sessions.history" => json!({ "sessionId": id, "before": "b", "limit": 1 }),
        "sessions.reset" | "sessions.fork" => json!({ "sessionId": id }),
        "sessions.update" => json!({ "projectId": project, "sessionId": id, "title": "Taken" }),
        "sessions.markSeen" | "sessions.delete" => {
            json!({ "projectId": project, "sessionId": id })
        }
        _ => return None,
    })
}

const UNSCOPED: [&str; 6] = [
    "sessions.create",
    "sessions.selectWorktree",
    "sessions.list",
    "sessions.archive",
    "sessions.listLinked",
    "sessions.search",
];

async fn request(client: &Client, method: &str, id: &str, params: Value) -> BackendError {
    let command_id = (method != "sessions.markSeen").then(|| CommandId(format!("{id}-{method}")));
    let answer = client
        .request(RawRequest {
            method: method.to_owned(),
            params,
            command_id,
            env: None,
        })
        .await;
    server_error(answer)
}

async fn topic_end(client: &Client, id: &str) -> String {
    let params = SessionTopicParams {
        app: None,
        session_id: id.to_owned(),
        view: SessionView::Full,
        window: None,
    };
    let mut subscription = client
        .subscribe::<SessionTopic>(params, None)
        .await
        .unwrap();
    match subscription.next().await.unwrap().unwrap() {
        Step::End { reason, .. } => format!("{reason:?}"),
        _ => panic!("another app's session opened"),
    }
}

#[tokio::test]
async fn another_apps_session_is_not_found_on_every_method() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let project = host.fixture.project.id.clone();
    seed(&host.fixture, OWNED, AppId::MINICODE).await;
    let before = host.fixture.find(OWNED).await.unwrap();
    let minibot = host.client_of("bot", &check, MINIBOT).await;
    let methods: Vec<String> = minibot
        .welcome()
        .methods
        .iter()
        .filter(|name| name.starts_with("sessions.") && !UNSCOPED.contains(&name.as_str()))
        .cloned()
        .collect();
    assert!(methods.len() > 30, "{methods:?}");
    for method in &methods {
        let foreign = params(method, OWNED, &project)
            .unwrap_or_else(|| panic!("{method} needs a row in this test's params table"));
        let missing = params(method, MISSING, &project).unwrap();
        let refused = request(&minibot, method, "foreign", foreign).await;
        let absent = request(&minibot, method, "absent", missing).await;
        assert_eq!(refused.code, ErrorCode::NotFound, "{method}: {refused:?}");
        assert_eq!(
            (
                refused.code,
                &refused.reason,
                refused.message.replace(OWNED, MISSING)
            ),
            (absent.code, &absent.reason, absent.message),
            "{method}"
        );
    }
    assert_eq!(
        topic_end(&minibot, OWNED).await,
        topic_end(&minibot, MISSING).await
    );
    assert_eq!(topic_end(&minibot, OWNED).await, "NotFound");
    assert_eq!(host.fixture.find(OWNED).await.unwrap(), before);
}

#[tokio::test]
async fn lists_and_search_answer_only_the_callers_app() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let project = host.fixture.project.id.clone();
    seed(&host.fixture, "s1", AppId::MINICODE).await;
    seed(&host.fixture, "s2", MINIBOT).await;
    for (client, own) in [
        (host.client("desk", &check).await, "s1"),
        (host.client_of("bot", &check, MINIBOT).await, "s2"),
    ] {
        let list = SessionsListParams {
            app: None,
            project_id: project.clone(),
            accept_unchanged: None,
            filter: None,
            known: None,
        };
        let listed = client.call::<SessionsList>(list.clone()).await.unwrap();
        assert_eq!(ids(&listed), [own]);
        let mut topic = client
            .subscribe::<SessionsListTopic>(list, None)
            .await
            .unwrap();
        let Some(Ok(Step::Snapshot {
            data: SessionsListSnapshot::List(rows),
            ..
        })) = topic.next().await
        else {
            panic!("a new list subscription needs the list");
        };
        assert_eq!(ids(&rows), [own]);
        let found = client
            .call::<SessionsSearch>(SessionSearchParams {
                app: None,
                query: "needle".to_owned(),
                project_id: None,
                include_archived: false,
                per_session: false,
                limit: 80,
            })
            .await
            .unwrap();
        let hits: Vec<&str> = found
            .hits
            .iter()
            .map(|hit| hit.session_id.as_str())
            .collect();
        assert!(
            !hits.is_empty() && hits.iter().all(|id| *id == own),
            "{hits:?}"
        );
        let linked = client
            .call::<SessionsListLinked>(SessionsListLinkedParams::default())
            .await
            .unwrap();
        assert_eq!(ids(&linked), [own]);
    }
    for (id, app) in [
        ("archived-minicode-1", AppId::MINICODE),
        ("archived-minicode-2", AppId::MINICODE),
        ("archived-minibot", MINIBOT),
    ] {
        let mut value = host
            .fixture
            .session(id, vec![user("u", "archived message")]);
        value.app = app;
        value.archived = true;
        save(&host.fixture, &value).await;
    }
    for (client, own, total) in [
        (
            host.client("desk-archive", &check).await,
            vec!["archived-minicode-1", "archived-minicode-2"],
            2,
        ),
        (
            host.client_of("bot-archive", &check, MINIBOT).await,
            vec!["archived-minibot"],
            1,
        ),
    ] {
        let page = client
            .call::<SessionsArchive>(SessionsArchiveParams {
                offset: 0,
                limit: 25,
                app: None,
            })
            .await
            .unwrap();
        assert_eq!(ids(&page.sessions), own);
        assert_eq!(page.total, total);
    }
    check.assert_clean();
}

fn ids(summaries: &[minicode_protocol::sessions::HostSessionSummary]) -> Vec<&str> {
    summaries
        .iter()
        .map(|summary| summary.id.as_str())
        .collect()
}

fn delete(project: &str, app: Option<AppId>) -> SessionDeleteParams {
    SessionDeleteParams {
        project_id: project.to_owned(),
        session_id: OWNED.to_owned(),
        app,
    }
}

fn rename(project: &str, app: Option<AppId>) -> SessionUpdateParams {
    SessionUpdateParams {
        project_id: project.to_owned(),
        session_id: OWNED.to_owned(),
        title: Some("Renamed".to_owned()),
        archived: None,
        stop_working: None,
        linked_work_item: None,
        fallback_models: None,
        attributes: Default::default(),
        expected_revision: None,
        app,
    }
}

const SIGNED: [&str; 2] = ["sessions.update", "sessions.draft"];

fn signed(method: &str, project: &str, app: Option<AppId>) -> Value {
    let mut params = match method {
        "sessions.update" => {
            json!({ "projectId": project, "sessionId": OWNED, "title": "Renamed" })
        }
        _ => json!({ "sessionId": OWNED, "text": "later" }),
    };
    if let Some(app) = app {
        params["app"] = json!(app);
    }
    params
}

async fn command(client: &Client, method: &str, params: Value) -> Result<Value, CallError> {
    client
        .request(RawRequest {
            method: method.to_owned(),
            params,
            command_id: Some(CommandId(format!("sign-{method}"))),
            env: None,
        })
        .await
}

#[tokio::test]
async fn a_replayed_delete_answers_after_the_session_is_gone() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let project = host.fixture.project.id.clone();
    seed(&host.fixture, OWNED, AppId::MINICODE).await;
    let client = host.client("desk", &check).await;
    let id = CommandId("delete-owned".to_owned());
    let params = delete(&project, Some(AppId::MINICODE));
    let first = client
        .command::<SessionsDelete>(id.clone(), params.clone())
        .await
        .unwrap();
    assert!(host.fixture.find(OWNED).await.is_none());
    let replayed = client.command::<SessionsDelete>(id, params).await.unwrap();
    assert_eq!(replayed, first);
}

#[tokio::test]
async fn the_same_command_id_from_another_app_is_a_signature_mismatch() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let project = host.fixture.project.id.clone();
    seed(&host.fixture, OWNED, AppId::MINICODE).await;
    let desk = host.client("desk", &check).await;
    let minibot = host.client_of("bot", &check, MINIBOT).await;
    for method in SIGNED {
        let params = signed(method, &project, None);
        command(&desk, method, params.clone()).await.unwrap();
        let error = server_error(command(&minibot, method, params).await);
        assert_eq!(
            (error.code, error.reason.as_deref()),
            (ErrorCode::Conflict, Some("command_signature_mismatch")),
            "{method}"
        );
    }
}

#[tokio::test]
async fn a_ui_connection_cannot_act_for_another_app() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let project = host.fixture.project.id.clone();
    seed(&host.fixture, OWNED, AppId::MINICODE).await;
    let minibot = host.client_of("bot", &check, MINIBOT).await;
    let error = server_error(
        minibot
            .command::<SessionsUpdate>(
                CommandId("rename-as-minicode".to_owned()),
                rename(&project, Some(AppId::MINICODE)),
            )
            .await,
    );
    assert_eq!(
        (error.code, error.reason.as_deref()),
        (ErrorCode::Forbidden, Some("app_mismatch"))
    );
    assert_eq!(
        host.fixture.find(OWNED).await.unwrap().session.title,
        "Title"
    );
}

#[tokio::test]
async fn an_explicit_app_signs_like_the_connections() {
    let host = Host::start().await;
    let check = SchemaCheck::default();
    let project = host.fixture.project.id.clone();
    seed(&host.fixture, OWNED, AppId::MINICODE).await;
    let client = host.client("desk", &check).await;
    for method in SIGNED {
        let first = command(&client, method, signed(method, &project, None))
            .await
            .unwrap();
        let replayed = command(
            &client,
            method,
            signed(method, &project, Some(AppId::MINICODE)),
        )
        .await
        .unwrap();
        assert_eq!(replayed, first, "{method}");
    }
}

#[tokio::test]
async fn another_apps_stop_all_is_not_found_and_touches_nothing() {
    let built = Gate::default();
    let harness = ScriptedHarness::new(Vec::new()).then(vec![
        submit(),
        ScriptStep::Wait(built.clone()),
        completed(),
    ]);
    let engine = engine(harness).await;
    let parent = engine.create("create-parent").await;
    let child = child(&engine, &parent, "create-child").await;
    task(&engine, &parent, &child, "build", "Build it").await;
    engine
        .until(&child, "child's turn accepted", |value| {
            value.session.blocks.iter().any(|block| {
                matches!(&**block, Block::User(user)
                    if user.turn.as_ref().is_some_and(|turn| turn.accepted_at.is_some()))
            })
        })
        .await;
    let before = [
        engine.fixture.find(&parent).await.unwrap(),
        engine.fixture.find(&child).await.unwrap(),
    ];
    let stop_all = |id: &str, session: &str| {
        engine.core().command(
            "sessions.cancel",
            json!({ "sessionId": session, "agents": true }),
            CommandContext::system(CommandId(id.to_owned()), MINIBOT),
        )
    };
    let refused = stop_all("stop-foreign", &parent).await.unwrap_err();
    let absent = stop_all("stop-absent", MISSING).await.unwrap_err();
    assert_eq!(refused.code, ErrorCode::NotFound);
    assert_eq!(
        (
            refused.reason.clone(),
            refused.message.replace(&parent, MISSING)
        ),
        (absent.reason, absent.message)
    );
    let calls = engine.harness.calls();
    assert!(
        !calls
            .iter()
            .any(|call| matches!(call, Call::Interrupt { .. })),
        "{calls:?}"
    );
    let after = [
        engine.fixture.find(&parent).await.unwrap(),
        engine.fixture.find(&child).await.unwrap(),
    ];
    assert_eq!(after, before);
    built.release();
    engine
        .until(&child, "child done", |value| !value.session.busy)
        .await;
}

#[tokio::test]
async fn an_agent_grant_renames_and_stops_only_its_own_apps_sessions() {
    let fixture = Fixture::with_agents().await;
    seed(&fixture, "minibot-session", MINIBOT).await;
    let before = fixture.find("minibot-session").await.unwrap();
    let endpoint = AgentEndpoint {
        socket: fixture.sandbox.root().join("agent.sock"),
        cli: AgentCli::link(
            fixture.sandbox.root().join("agent-bin"),
            PathBuf::from(crate::support::HOST),
        ),
    };
    let harness = ScriptedHarness::new(Vec::new()).then(vec![
        ScriptStep::Submit(Admission::Accepted),
        ScriptStep::Interrupt,
        ScriptStep::Emit(HarnessSignal::TurnSettled {
            outcome: TurnOutcome::Cancelled,
        }),
    ]);
    let engine = Engine::wired(
        fixture,
        harness,
        Clock::system(),
        Wiring {
            agents: Some(Arc::new(Ledger::new())),
            agent_endpoint: Some(endpoint),
            ..Wiring::default()
        },
    )
    .await;
    let own = engine.create("create-own").await;
    engine.send(&own, "own-turn", "Work").await.unwrap();
    engine
        .until(&own, "own running", |value| value.session.busy)
        .await;
    let calls = engine
        .calls_until("the session's submit", |calls| {
            calls.iter().any(|call| matches!(call, Call::Submit { .. }))
        })
        .await;
    let token = calls
        .iter()
        .find_map(|call| match call {
            Call::Open(request) => request.grant.as_ref().map(|grant| grant.token.clone()),
            _ => None,
        })
        .expect("the session's process got a grant");
    let grant = engine
        .core()
        .grants()
        .resolve(&token)
        .expect("a live grant");
    let refusal = |error: BackendError| (error.code, error.reason);
    let rename = || SessionPatch {
        title: Some("Taken".to_owned()),
        ..SessionPatch::default()
    };
    let target = |id: &str| SessionId(id.to_owned());

    let foreign = engine
        .core()
        .update_session_as(&target("minibot-session"), rename(), grant.clone())
        .await
        .unwrap_err();
    let missing = engine
        .core()
        .update_session_as(&target(MISSING), rename(), grant.clone())
        .await
        .unwrap_err();
    assert_eq!(refusal(foreign), refusal(missing.clone()));
    assert_eq!(missing.code, ErrorCode::NotFound);
    let fallback = engine
        .core()
        .update_session_as(
            &target(&own),
            SessionPatch {
                fallback_models: Some(Some(Vec::new())),
                ..SessionPatch::default()
            },
            grant.clone(),
        )
        .await
        .unwrap_err();
    assert_eq!(
        refusal(fallback),
        (ErrorCode::Forbidden, Some("fallback_user_only".to_owned()))
    );
    let foreign = engine
        .core()
        .stop_session_as(&target("minibot-session"), grant.clone())
        .await
        .unwrap_err();
    let missing = engine
        .core()
        .stop_session_as(&target(MISSING), grant.clone())
        .await
        .unwrap_err();
    assert_eq!(refusal(foreign), refusal(missing));
    assert!(
        engine
            .core()
            .stop_session_as(&target(&own), grant)
            .await
            .unwrap()
    );
    engine
        .until(&own, "own stopped", |value| !value.session.busy)
        .await;

    let fixture = engine.stop().await;
    let after = fixture.find("minibot-session").await.unwrap();
    assert_eq!(after.session.title, before.session.title);
    assert_eq!(after.revision, before.revision);
}
