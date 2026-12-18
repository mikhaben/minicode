use minicode_client::{CallError, RawRequest, Step};
use minicode_kernel::error::{BackendError, ErrorCode};
use minicode_protocol::automations::{
    Automation, AutomationIdParams, AutomationRun, AutomationRunPath, AutomationRunStatus,
    AutomationRunTrigger, AutomationsRunNow, AutomationsRunsList, AutomationsTopic,
    AutomationsTopicParams, AutomationsUpsert,
};
use minicode_protocol::sessions::{
    Actor, Block, HostProject, HostSession, QueueStatus, SessionStatus, SessionsCancel,
    SessionsListParams, SessionsListSnapshot, SessionsListTopic, SessionsQueue,
    SessionsQueueRemove, SessionsQueueResume, UserBlock,
};
use minicode_protocol::settings::FollowUpBehavior;
use minicode_protocol::{AppId, Method};
use serde_json::{Value, json};

use crate::flow::{Flow, Follower, command, create, idle, send, summary, texts};
use crate::support::daemon::TestClient;
use crate::support::pause::wait_for;

mod native_input;
mod queued_runs;
mod restarts;

pub(crate) const DIRECT: (&str, &str) = ("MINICODE_TEST_FAULT", "automations.run_session.refused");
const FIRST_RUNNING: &str = "automations.first_running";

fn pause_file(flow: &Flow, kind: &str) -> std::path::PathBuf {
    flow.daemon
        .sandbox()
        .root()
        .join("pause")
        .join(format!("{FIRST_RUNNING}.{kind}"))
}

async fn reached(flow: &Flow) {
    wait_for(&pause_file(flow, "reached"), true).await;
}

fn release(flow: &Flow) {
    std::fs::write(pause_file(flow, "release"), b"").unwrap();
}

fn routine(name: &str, prompt: &str) -> String {
    format!("<minicode kind=\"automation\" name=\"{name}\" id=\"daily\">\n{prompt}\n</minicode>")
}

pub(super) fn definition(id: &str, name: &str, prompt: &str, cwd: &str, target: &str) -> Value {
    let minute = super::half_an_hour_from_now();
    json!({
        "id": id, "name": name, "prompt": prompt, "harness": "claude",
        "model": "claude:sonnet-5", "cwd": cwd, "workspaceMode": "current",
        "scheduleKind": "hourly", "minute": minute, "time": "09:00",
        "dayOfWeek": 1, "missedRunGraceMinutes": 0, "enabled": false,
        "triggers": [{ "id": "hourly", "kind": "time", "scheduleKind": "hourly", "minute": minute,
            "time": "09:00", "dayOfWeek": 1 }],
        "targetSessionId": target,
    })
}

pub(super) async fn upsert(client: &TestClient, automation: Value) -> Result<Value, CallError> {
    client
        .request(RawRequest {
            method: AutomationsUpsert::NAME.to_owned(),
            params: json!({ "automation": automation }),
            command_id: None,
            env: None,
        })
        .await
}

pub(super) async fn run_now(
    client: &TestClient,
    command_id: &str,
    id: &str,
) -> Result<AutomationRun, CallError> {
    command::<AutomationsRunNow>(client, command_id, json!({ "id": id })).await
}

pub(super) async fn until(
    client: &TestClient,
    id: &str,
    done: impl Fn(&Automation) -> bool,
) -> Automation {
    let mut topic = client
        .subscribe::<AutomationsTopic>(AutomationsTopicParams::default())
        .await
        .unwrap();
    loop {
        let list = match topic.next().await {
            Step::Snapshot { data, .. } | Step::Event { data, .. } => data,
            other => panic!("automations ended with {other:?}"),
        };
        if let Some(automation) = list
            .into_iter()
            .find(|automation| automation.definition.id == id)
            && done(&automation)
        {
            return automation;
        }
    }
}

pub(super) async fn ended(
    client: &TestClient,
    id: &str,
    status: AutomationRunStatus,
) -> AutomationRun {
    until(client, id, |automation| {
        automation.last_run_status == Some(status)
    })
    .await;
    let runs = client
        .call::<AutomationsRunsList>(AutomationIdParams {
            app: None,
            id: id.to_owned(),
        })
        .await
        .unwrap();
    assert_eq!(runs.len(), 1, "{runs:?}");
    runs.into_iter().next().unwrap()
}

pub(super) fn refused<T: std::fmt::Debug>(answer: Result<T, CallError>) -> BackendError {
    match answer {
        Err(CallError::Server(error)) => error,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

pub(super) const DAY: i64 = 24 * 60 * 60 * 1000;

pub(super) fn write_stopped(flow: &Flow, sql: &str, params: &[&str]) {
    let db = rusqlite::Connection::open(flow.daemon.data("db/host.db")).unwrap();
    db.busy_timeout(std::time::Duration::from_secs(5)).unwrap();
    db.execute(sql, rusqlite::params_from_iter(params)).unwrap();
}

pub(super) fn age(flow: &Flow, session: &str, age_ms: i64) {
    let at = (jiff::Timestamp::now().as_millisecond() - age_ms).to_string();
    write_stopped(
        flow,
        "UPDATE sessions SET has_user_message = 1, updated_at = CAST(?1 AS INTEGER), \
         body = json_set(body, '$.updatedAt', CAST(?1 AS INTEGER)) WHERE id = ?2",
        &[&at, session],
    );
}

const HOUR_MS: i64 = 3_600_000;

fn point_file(flow: &Flow, point: &str, kind: &str) -> std::path::PathBuf {
    flow.daemon
        .sandbox()
        .root()
        .join("pause")
        .join(format!("{point}.{kind}"))
}

fn due_at(flow: &Flow, at: i64) {
    let db = rusqlite::Connection::open(flow.daemon.data("db/host.db")).unwrap();
    db.execute(
        "UPDATE automations SET next_run_at = ?1, \
         definition = json_set(definition, '$.nextRunAt', ?1) WHERE id = 'daily'",
        [at],
    )
    .unwrap();
}

async fn runs(client: &TestClient) -> Vec<AutomationRun> {
    client
        .call::<AutomationsRunsList>(AutomationIdParams {
            app: None,
            id: "daily".to_owned(),
        })
        .await
        .unwrap()
}

fn routine_block(value: &HostSession) -> UserBlock {
    value
        .session
        .blocks
        .iter()
        .find_map(|block| match &**block {
            Block::User(user) if !user.agent_messages.is_empty() => Some(user.clone()),
            _ => None,
        })
        .unwrap()
}

fn finished_categories(flow: &Flow) -> Vec<String> {
    let db = rusqlite::Connection::open(flow.daemon.data("db/host.db")).unwrap();
    db.prepare("SELECT category FROM notifications WHERE kind = 'finished' ORDER BY rowid")
        .unwrap()
        .query_map([], |row| row.get(0))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
}

fn routines(value: &HostSession) -> usize {
    texts(value, "user")
        .into_iter()
        .filter(|text| *text == routine("Daily", "Say hello"))
        .count()
}
