use std::collections::BTreeMap;
use std::path::Path;

use minicode_client::{CallError, RawRequest, Step};
use minicode_kernel::error::ErrorCode;
use minicode_protocol::agent::{
    ActiveSessions, AgentsActive, AgentsActiveParams, AgentsWatching, AgentsWatchingParams,
    WatchRelation, WatchedSessions,
};
use minicode_protocol::artifacts::{
    ArtifactIdParams, ArtifactKind, ArtifactsGet, ArtifactsList, ArtifactsListParams,
    ArtifactsRevisionParams, ArtifactsRevisionTopic,
};
use minicode_protocol::automations::{
    AutomationIdParams, AutomationRunStatus, AutomationsDelete, AutomationsRunNow,
    AutomationsRunsList, AutomationsTopic, AutomationsTopicParams, AutomationsUpsert,
    AutomationsUpsertParams,
};
use minicode_protocol::backend::{BackendReserveUpdate, ReserveUpdateParams};
use minicode_protocol::history::{
    FoldersTopic, FoldersTopicParams, FoldersUpsert, FoldersUpsertParams,
};
use minicode_protocol::notifications::{
    Notification, NotificationKind, NotificationsTopic, NotificationsTopicParams,
};
use minicode_protocol::sessions::{
    AgentMessageKind, AgentMessageStatus, AgentModeReceipt, AgentModeSetting, AttrValue, Block,
    HostSession, ProjectsAdd, ProjectsList, ProjectsListParams, ProjectsOpen, ProjectsOpenParams,
    SessionStatus, SessionsApprove, SessionsCreate, SessionsListParams, SessionsListSnapshot,
    SessionsListTopic, SessionsSend, SessionsSetAgentMode, SessionsUpdate, UserBlock,
};
use minicode_protocol::settings::{SettingKey, SettingsSet, SettingsSetParams};
use minicode_protocol::{AppId, Method};
use minicode_testkit::scenario::{FakeLogRecord, LOG_CWD_ENV};
use serde_json::{Value, json};

use super::{Flow, Follower, command, create, idle, mascot, send, summary};
use crate::support::HOST;
use crate::support::daemon::{TestClient, wait_for_file};
use crate::support::fake::Fake;
use crate::support::pause::wait_for;
use crate::support::pending_approval;
use crate::workspace::fixtures::Repository;

mod account_usage;
mod antigravity_children;
mod archiving;
mod automation_limits;
mod automations;
mod badges;
mod child_checkouts;
mod coordination;
mod coordination_delivery;
mod coordination_limits;
mod coordination_pause;
mod coordination_quota;
mod coordination_recovery_journey;
mod coordination_status;
mod coordination_team;
mod coordination_team_revocation;
mod coordination_waiting;
mod finishes;
mod machines;
mod operator;
mod sticky;
mod storage_full;

pub(crate) async fn cli(
    flow: &Flow,
    env: &BTreeMap<String, String>,
    action: &str,
    input: Value,
    request_id: Option<&str>,
) -> (Value, bool) {
    let input = input.to_string();
    let mut args = vec![action, "--json", &input];
    if let Some(id) = request_id {
        args.extend(["--request-id", id]);
    }
    cli_args(flow, env, &args).await
}

pub(super) async fn cli_args(
    flow: &Flow,
    env: &BTreeMap<String, String>,
    args: &[&str],
) -> (Value, bool) {
    let mut command = flow
        .daemon
        .sandbox()
        .command(flow.daemon.data("agent-cli/minicode-cli"));
    for key in ["MINICODE_CLI_ENDPOINT", "MINICODE_CLI_TOKEN"] {
        command.env(key, &env[key]);
    }
    command.args(args);
    let output = tokio::process::Command::from(command)
        .output()
        .await
        .expect("run minicode-cli");
    let stdout = String::from_utf8(output.stdout).expect("UTF-8 output");
    assert_eq!(stdout.lines().count(), 1, "one JSON line: {stdout}");
    let reply: Value = serde_json::from_str(&stdout).expect("a JSON reply");
    let ok = output.status.success();
    assert_eq!(ok, reply["ok"] == true, "exit 0 only for ok:true: {reply}");
    (reply, ok)
}

pub(super) fn agent_blocks(value: &HostSession) -> Vec<UserBlock> {
    value
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::User(user) if !user.agent_messages.is_empty() => Some(user.clone()),
            _ => None,
        })
        .collect()
}

pub(crate) fn release(flow: &Flow, point: &str) {
    let pause = flow.daemon.sandbox().root().join("pause");
    std::fs::write(pause.join(format!("{point}.release")), b"").unwrap();
}

pub(crate) fn reached(flow: &Flow, point: &str) {
    let pause = flow.daemon.sandbox().root().join("pause");
    wait_for_file(&pause.join(format!("{point}.reached")));
}

const MINIBOT: AppId = AppId::new("minibot");

fn listed(reply: &Value) -> Vec<String> {
    reply["result"]["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["sessionId"].as_str().unwrap().to_owned())
        .collect()
}

async fn bot_turn(
    flow: &Flow,
    project: &minicode_protocol::sessions::HostProject,
    mode: &str,
) -> (String, BTreeMap<String, String>) {
    let bot = flow.daemon.connect_app(MINIBOT).await;
    let params = json!({ "projectId": project.id, "harness": "claude",
        "model": "claude:sonnet-5", "runtimeMode": "supervised", "agentMode": mode,
        "initialMessage": { "text": "Tidy every project" } });
    let session = command::<SessionsCreate>(&bot, "create-bot", params)
        .await
        .unwrap()
        .session_id;
    reached(flow, "agents.operator_turn");
    (session, flow.fake.starts()[0].env.clone())
}

pub(crate) async fn operator_turn(
    flow: &Flow,
    client: &crate::support::daemon::TestClient,
    project: &minicode_protocol::sessions::HostProject,
) -> (String, BTreeMap<String, String>) {
    let params = json!({ "projectId": project.id, "harness": "claude",
        "model": "claude:sonnet-5", "runtimeMode": "supervised", "agentMode": "operator",
        "initialMessage": { "text": "Tidy every project" } });
    let session = command::<SessionsCreate>(client, "create-1", params)
        .await
        .unwrap()
        .session_id;
    reached(flow, "agents.operator_turn");
    (session, flow.fake.starts()[0].env.clone())
}

pub(crate) const HELD_TURNS: [&str; 2] = ["agents.operator_turn", "agents.second_turn"];

async fn held_turn(
    flow: &Flow,
    client: &TestClient,
    project: &minicode_protocol::sessions::HostProject,
    command_id: &str,
    mode: &str,
    start: usize,
) -> (String, BTreeMap<String, String>) {
    let params = json!({ "projectId": project.id, "harness": "claude",
        "model": "claude:sonnet-5", "runtimeMode": "supervised", "agentMode": mode,
        "initialMessage": { "text": "Tidy every project" } });
    let session = command::<SessionsCreate>(client, command_id, params)
        .await
        .unwrap()
        .session_id;
    reached(flow, HELD_TURNS[start - 1]);
    (session, flow.fake.starts()[start - 1].env.clone())
}

fn routine_definition(id: &str, name: &str, cwd: &str, target: Option<&str>) -> Value {
    let mut automation = json!({
        "id": id, "name": name, "prompt": "Check the news", "harness": "claude",
        "model": "claude:sonnet-5", "cwd": cwd, "workspaceMode": "current",
        "runtimeMode": "supervised", "scheduleKind": "daily", "minute": 0, "time": "09:00",
        "dayOfWeek": 1, "missedRunGraceMinutes": 0, "enabled": false,
        "triggers": [{ "id": "daily", "kind": "time", "scheduleKind": "daily", "minute": 0,
            "time": "09:00", "dayOfWeek": 1 }],
    });
    if let Some(target) = target {
        automation["targetSessionId"] = json!(target);
    }
    automation
}

async fn save_routine(client: &TestClient, id: &str, name: &str, cwd: &str, target: Option<&str>) {
    client
        .call::<AutomationsUpsert>(AutomationsUpsertParams {
            automation: serde_json::from_value(routine_definition(id, name, cwd, target)).unwrap(),
            must_exist: false,
            app: None,
        })
        .await
        .unwrap();
}

async fn cli_ok(
    flow: &Flow,
    env: &BTreeMap<String, String>,
    action: &str,
    input: Value,
    request: Option<&str>,
) -> Value {
    let (reply, ok) = cli(flow, env, action, input, request).await;
    assert!(ok, "{action}: {reply}");
    reply["result"].clone()
}

async fn cli_refused(
    flow: &Flow,
    env: &BTreeMap<String, String>,
    action: &str,
    input: Value,
    request: Option<&str>,
    code: &str,
) -> Value {
    let (reply, ok) = cli(flow, env, action, input.clone(), request).await;
    assert!(!ok, "{action} {input}: {reply}");
    assert_eq!(reply["code"], code, "{action} {input}: {reply}");
    reply
}

fn daily(name: &str) -> Value {
    json!({ "name": name, "prompt": "Check the news", "scheduleKind": "daily" })
}

fn with(mut input: Value, fields: Value) -> Value {
    for (key, value) in fields.as_object().unwrap() {
        input[key] = value.clone();
    }
    input
}

async fn snapshot(client: &TestClient, session: &str) -> HostSession {
    Follower::new(client, session).await.value
}

fn shown(text: &str) -> AttrValue {
    AttrValue::Text(text.to_owned())
}
