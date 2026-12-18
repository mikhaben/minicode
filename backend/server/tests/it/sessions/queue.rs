use std::path::{Path, PathBuf};

use minicode_harness::api::{
    Admission, Harness, HarnessEvent, HarnessSignal, SteerInput, TurnOutcome,
};
use minicode_kernel::error::ErrorCode;
use minicode_kernel::{ClientId, Clock};
use minicode_protocol::Method;
use minicode_protocol::sessions::{
    Attachment, Block, HostSession, QueueStatus, QueuedMessage, SessionStatus, SessionsAnswer,
    SessionsApprove, SessionsCancel, SessionsCompact, SessionsQueue, SessionsQueueForceSteer,
    SessionsQueueHold, SessionsQueueRelease, SessionsQueueRemove, SessionsQueueResume,
    SessionsQueueSteer, SessionsQueueUpdate, SessionsSend, SessionsSteer, SessionsUsageLimitUpdate,
    UsageLimit,
};
use minicode_protocol::settings::{
    FollowUpBehavior, SettingChange, SettingKey, SettingsSet, SettingsSetParams,
};
use minicode_protocol::{AppId, ClientKind};
use minicode_runtime::{ClientInfo, Via};
use minicode_sessions::decide::CommandContext;
use minicode_testkit::{Call, Gate, ScriptStep, ScriptedHarness};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::{Engine, Fixture, assistant, fields, user};
use super::{ask_approval, completed, refused, run, submits, user_ids};
use crate::flow::{Flow, Follower, command, create, idle, send, texts};
use crate::support::daemon::TestClient;
use crate::support::fake::{stdin, user_texts};
use crate::support::pending_approval;

mod claude_input;
mod drain;
mod edits;
mod files;
mod follow_ups;
mod holds;
mod pi_steering;
mod safe_input;
mod settlement;
mod steers;

fn from(kind: ClientKind, device: Option<&str>, id: &str) -> CommandContext {
    CommandContext {
        client: Some(ClientInfo {
            id: ClientId(format!("{}-client", kind.as_str())),
            kind,
            name: kind.as_str().to_owned(),
            app: Some(AppId::MINICODE),
            features: Vec::new(),
            connected_at: 0,
            focused_at: None,
            window: None,
            via: Via::Socket,
            device: device.map(str::to_owned),
        }),
        ..super::ctx(id)
    }
}

fn scenario_steps(source: &str) -> Vec<Value> {
    source
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn queue_turn(harness: &str) -> (Vec<Value>, Vec<Value>, Vec<Value>, &'static str) {
    match harness {
        "claude" => {
            let source = scenario_steps(include_str!(
                "../../scenarios/sessions/queue_safe_tool.jsonl"
            ));
            let prefix = source
                .iter()
                .take_while(|s| s["expect_stdin"]["priority"] != "next")
                .cloned()
                .collect();
            let finish = vec![source[15].clone(), source[28].clone(), source[29].clone()];
            let next = vec![
                json!({"expect_stdin":{"type":"user"}}),
                source[5].clone(),
                source[28].clone(),
                source[29].clone(),
            ];
            (prefix, finish, next, "claude:claude-sonnet-5")
        }
        "opencode" => {
            let source = scenario_steps(include_str!("../../scenarios/opencode/safe-input.jsonl"));
            let prefix = source
                .iter()
                .take_while(|s| s["expect_http"]["body"]["delivery"] != "steer")
                .cloned()
                .collect();
            let finish = vec![source[26].clone(), source.last().unwrap().clone()];
            let next = vec![
                source[18].clone(),
                source[19].clone(),
                source.last().unwrap().clone(),
            ];
            (prefix, finish, next, "opencode:openai/fixture-model")
        }
        "codex" => {
            let source = scenario_steps(include_str!(
                "../../scenarios/codex/02-approved-command.jsonl"
            ));
            let prefix = source[..10].to_vec();
            let finish = vec![source[12].clone(), source.last().unwrap().clone()];
            let mut next = source[6..9].to_vec();
            next.push(source.last().unwrap().clone());
            (prefix, finish, next, "codex:gpt-5.6")
        }
        "pi" => {
            let source = scenario_steps(include_str!("../../scenarios/pi/tools.jsonl"));
            let prefix = source[..8].to_vec();
            let finish = vec![
                source[8].clone(),
                json!({"emit":{"type":"agent_end","willRetry":false}}),
                json!({"emit":{"type":"agent_settled"}}),
                source[0].clone(),
                source[1].clone(),
                source[15].clone(),
                source[16].clone(),
            ];
            let mut next = source[2..4].to_vec();
            next.extend(finish[1..].iter().cloned());
            (prefix, finish, next, "pi:anthropic/claude-sonnet-5")
        }
        _ => unreachable!(),
    }
}

async fn queue_waits_for_settlement(harness: &str, machine_queue: bool, native_first: bool) {
    let (mut steps, mut finish, next, model) = queue_turn(harness);
    if native_first {
        steps.extend([
            json!({"expect_stdin":{"type":"user","priority":"next"}}),
            json!({"pause":"queue.native.admit"}),
            json!({"respond":{"type":"command_lifecycle","command_uuid":"$uuid","state":"queued"}}),
            json!({"emit":{"type":"stream_event","event":{"type":"content_block_delta","index":0,"delta":{"type":"text_delta","text":"Admitted"}}}}),
        ]);
        finish.insert(1, json!({"respond":{"type":"command_lifecycle","command_uuid":"$uuid","state":"started"}}));
    }
    finish.insert(
        if native_first { 2 } else { 1 },
        json!({"pause":"queue.tool.finished"}),
    );
    steps.push(json!({"pause":"queue.turn.finish"}));
    steps.extend(finish);
    steps.extend(next.iter().cloned());
    steps.extend(next);
    let fake = crate::support::fake::Fake::new(harness, &[]);
    std::fs::write(
        fake.scenario_path(1),
        steps
            .iter()
            .map(Value::to_string)
            .collect::<Vec<_>>()
            .join("\n"),
    )
    .unwrap();
    minicode_testkit::scenario::load(&fake.scenario_path(1)).unwrap();
    let flow = Flow::with_fake(
        fake,
        &[
            (
                "MINICODE_TEST_PAUSE",
                "queue.native.admit,queue.turn.finish,queue.tool.finished",
            ),
            ("MINICODE_FAKE_VERSION_OPENCODE", "opencode 2.0.32"),
        ],
    );
    let client = flow.daemon.connect().await;
    if machine_queue {
        command::<SettingsSet>(
            &client,
            "default-queue",
            json!({"key":"sessions.followUpBehavior","value":"queue"}),
        )
        .await
        .unwrap();
    }
    let project = flow.open_project(&client).await;
    let session = command::<minicode_protocol::sessions::SessionsCreate>(
        &client,
        "create",
        json!({"projectId":project.id,"harness":harness,"model":model,"runtimeMode":"supervised"}),
    )
    .await
    .unwrap()
    .session_id;
    let mut follower = Follower::new(&client, &session).await;
    send(&client, "first", &session, "hello").await.unwrap();
    follower
        .until("running tool", |v| {
            v.session
                .blocks
                .iter()
                .any(|b| matches!(&**b, Block::Tool(t) if matches!(t.status.as_deref(), Some("running" | "pending" | "in_progress"))))
        })
        .await;
    let pause = flow.daemon.sandbox().root().join("pause");
    if native_first {
        command::<SessionsSteer>(
            &client,
            "native",
            json!({"sessionId":session,"text":"Native"}),
        )
        .await
        .unwrap();
        crate::support::daemon::wait_for_file(&pause.join("queue.native.admit.reached"));
    } else {
        crate::support::daemon::wait_for_file(&pause.join("queue.turn.finish.reached"));
    }
    let before = flow.fake.log();
    let mut params = json!({"sessionId":session,"text":"hello","followUp":"queue"});
    if machine_queue {
        params.as_object_mut().unwrap().remove("followUp");
    }
    command::<SessionsQueue>(&client, "queued", params)
        .await
        .unwrap();
    if native_first {
        std::fs::write(pause.join("queue.native.admit.release"), b"").unwrap();
        follower
            .until("native admission pumped", |v| {
                texts(v, "assistant").iter().any(|s| s.contains("Admitted"))
            })
            .await;
        crate::support::daemon::wait_for_file(&pause.join("queue.turn.finish.reached"));
    }
    command::<SessionsQueue>(
        &client,
        "behind",
        json!({"sessionId":session,"text":"hello","followUp":"steer"}),
    )
    .await
    .unwrap();
    command::<SessionsQueueHold>(
        &client,
        "hold-behind",
        json!({"sessionId":session,"queueId":"behind"}),
    )
    .await
    .unwrap();
    command::<SessionsQueueHold>(
        &client,
        "hold",
        json!({"sessionId":session,"queueId":"queued"}),
    )
    .await
    .unwrap();
    let waiting = follower
        .until("both rows still queued", |v| {
            v.session.queued_messages.len() == if native_first { 3 } else { 2 }
        })
        .await;
    assert_eq!(
        queued(waiting),
        if native_first {
            vec!["Native", "hello", "hello"]
        } else {
            vec!["hello", "hello"]
        }
    );
    assert_eq!(texts(waiting, "user"), ["hello"]);
    assert_eq!(stdin(&flow.fake.log()), stdin(&before));
    let http = |log: Vec<minicode_testkit::scenario::FakeLogRecord>| {
        log.into_iter()
            .filter_map(|r| match r {
                minicode_testkit::scenario::FakeLogRecord::Http { http, .. } => {
                    Some(serde_json::to_value(http).unwrap())
                }
                _ => None,
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(http(flow.fake.log()), http(before.clone()));
    command::<SessionsQueueRelease>(
        &client,
        "release",
        json!({"sessionId":session,"queueId":"queued"}),
    )
    .await
    .unwrap();
    std::fs::write(pause.join("queue.turn.finish.release"), b"").unwrap();
    follower
        .until("tool finished, turn still running", |v| {
            v.session
                .blocks
                .iter()
                .any(|b| matches!(&**b, Block::Tool(t) if t.status.as_deref() == Some("completed")))
        })
        .await;
    crate::support::daemon::wait_for_file(&pause.join("queue.tool.finished.reached"));
    command::<SessionsQueueHold>(
        &client,
        "hold-after-tool",
        json!({"sessionId":session,"queueId":"queued"}),
    )
    .await
    .unwrap();
    let waiting = Follower::new(&client, &session).await.value;
    assert!(waiting.session.busy);
    assert_eq!(queued(&waiting), ["hello", "hello"]);
    assert_eq!(stdin(&flow.fake.log()), stdin(&before));
    assert_eq!(http(flow.fake.log()), http(before));
    command::<SessionsQueueRelease>(
        &client,
        "release-after-tool",
        json!({"sessionId":session,"queueId":"queued"}),
    )
    .await
    .unwrap();
    std::fs::write(pause.join("queue.tool.finished.release"), b"").unwrap();
    let settled = follower
        .until("two following turns settled", |v| {
            idle(v) && texts(v, "user").len() == if native_first { 4 } else { 3 }
        })
        .await;
    assert!(queued(settled).is_empty());
    let mut ids = vec!["first".to_owned()];
    if native_first {
        ids.push("native".to_owned());
    }
    ids.extend([drain_id(&session, "queued"), drain_id(&session, "behind")]);
    assert_eq!(user_ids(settled), ids);
    assert!(
        settled
            .session
            .blocks
            .iter()
            .any(|b| matches!(&**b, Block::Tool(t) if t.status.as_deref() == Some("completed")))
    );
    let lines = stdin(&flow.fake.log());
    assert!(
        lines
            .iter()
            .filter(|l| l["message"]["content"][0]["text"] != "Native")
            .all(|l| l["priority"].is_null()
                && l["streamingBehavior"].is_null()
                && l["method"] != "turn/steer"
                && l["method"] != "turn/interrupt"
                && l.pointer("/request/subtype") != Some(&json!("interrupt")))
    );
    assert!(
        http(flow.fake.log())
            .iter()
            .all(|r| r["body"]["delivery"] != "steer"
                && !r["path"].as_str().unwrap().ends_with("/interrupt"))
    );
}

fn submit() -> ScriptStep {
    ScriptStep::Submit(Admission::Accepted)
}

fn emit(event: HarnessEvent) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::Event(event))
}

fn settle(outcome: TurnOutcome) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::TurnSettled { outcome })
}

fn steer_taken() -> ScriptStep {
    ScriptStep::Steer(Admission::Accepted)
}

fn steers(calls: &[Call]) -> Vec<&SteerInput> {
    calls
        .iter()
        .filter_map(|call| match call {
            Call::Steer { input, .. } => Some(input),
            _ => None,
        })
        .collect()
}

fn submitted_texts(engine: &Engine) -> Vec<String> {
    submits(&engine.harness.calls())
        .iter()
        .map(|input| input.text.clone())
        .collect()
}

fn users(value: &HostSession) -> Vec<String> {
    value
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::User(user) if !user.draft => Some(user.text.clone()),
            _ => None,
        })
        .collect()
}

fn queued(value: &HostSession) -> Vec<String> {
    value
        .session
        .queued_messages
        .iter()
        .map(|message| message.text.clone())
        .collect()
}

fn awaits_approval(value: &HostSession) -> bool {
    pending_approval(value).is_some()
}

fn drain_id(session: &str, queue_id: &str) -> String {
    hex::encode(Sha256::digest(format!("queue:{session}:{queue_id}")))
}

async fn queue_follow_ups(engine: &Engine) {
    engine
        .fixture
        .settings()
        .set(SettingChange::SessionsFollowUpBehavior(
            FollowUpBehavior::Queue,
        ))
        .await
        .unwrap();
}

async fn approve(engine: &Engine, session: &str, request: &str) {
    let run_id = engine.fixture.find(session).await.unwrap().run_id.unwrap();
    let params = json!({ "sessionId": session, "runId": run_id, "requestId": request,
        "decision": "allow" });
    engine
        .command(SessionsApprove::NAME, &format!("approve-{request}"), params)
        .await
        .unwrap();
}

fn folder(fixture: &Fixture) -> (PathBuf, Value) {
    let path = Path::new(&fixture.project.cwd).join("sources");
    std::fs::create_dir_all(&path).unwrap();
    std::fs::write(path.join("file.txt"), "source").unwrap();
    let attachment = json!({ "path": path, "name": "sources", "mimeType": "inode/directory",
        "kind": "file", "size": 4096 });
    (path, attachment)
}

async fn queue_follow_ups_over(client: &TestClient) {
    let params = SettingsSetParams {
        key: SettingKey::SessionsFollowUpBehavior,
        value: json!("queue"),
    };
    client.call::<SettingsSet>(params).await.unwrap();
}

fn code_of<T: std::fmt::Debug>(result: Result<T, minicode_client::CallError>) -> ErrorCode {
    match result.expect_err("the command was admitted") {
        minicode_client::CallError::Server(error) => error.code,
        other => panic!("not a server error: {other:?}"),
    }
}
