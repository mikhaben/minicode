use std::path::Path;
use std::time::Duration;

use minicode_client::{ClientOptions, Endpoint, RawRequest, Step};
use minicode_kernel::CommandId;
use minicode_protocol::automations::{
    AutomationRunStatus, AutomationsRunNow, AutomationsRunsList, AutomationsUpsert,
};
use minicode_protocol::backend::NoParams;
use minicode_protocol::history::SessionsHistory;
use minicode_protocol::remote::{MachineConnection, MachinesTopic};
use minicode_protocol::sessions::{
    Block, SessionSync, SessionTopic, SessionsQueue, SessionsQueueHold,
};
use minicode_protocol::settings::{SettingKey, SettingsSet, SettingsSetParams};
use minicode_protocol::{AppId, ClientKind, GATEWAY_STREAM, Method, ServerFrame, Topic};
use minicode_testkit::fake::{BRIDGE_HOST_ENV, BRIDGE_ROOT_ENV};
use serde_json::{Value, json};

use crate::flow::{Flow, Follower, command, create, idle, send};
use crate::support::daemon::{Daemon, DaemonOptions, TestClient};
use crate::support::fake::Fake;
use crate::support::sandbox::Sandbox;
use crate::support::{FAKE, HOST};
use crate::transport::auth::{daemon_pair, device_raw, token_ticket};
use crate::transport::{Raw, hello, sub, to_env};

const MINIBOT: AppId = AppId::new("minibot");

#[tokio::test(flavor = "multi_thread")]
async fn a_departed_clients_remote_hold_is_released() {
    let remote = Flow::start(&["sessions/queue_hold.jsonl"]);
    let direct = remote.daemon.connect().await;
    let remote_env = direct.welcome().environment_id.clone();
    direct
        .call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::SessionsFollowUpBehavior,
            value: json!("queue"),
        })
        .await
        .unwrap();
    let project = remote.open_project(&direct).await;
    let session = create(&direct, "create-1", &project).await;
    let mut follower = Follower::new(&direct, &session).await;
    send(&direct, "send-1", &session, "List the files")
        .await
        .unwrap();
    follower
        .until("the permission request", |value| {
            value.session.blocks.iter().any(|block| {
                matches!(&**block, Block::Tool(tool)
                    if tool.approval.as_ref().is_some_and(|approval| approval.decided.is_none()))
            })
        })
        .await;
    let later = json!({ "sessionId": session, "text": "Then read the README" });
    command::<SessionsQueue>(&direct, "queue-1", later)
        .await
        .unwrap();

    let (_tools, local) = bridged_to(&remote.daemon, &remote_env);
    let desktop = local.connect_desktop(None).await;
    let holder = gateway_desktop(&local).await;
    let mut machines = desktop
        .subscribe::<MachinesTopic>(NoParams {})
        .await
        .unwrap();
    loop {
        let (Step::Snapshot { data, .. } | Step::Event { data, .. }) = machines.next().await else {
            panic!("the machines topic sent something else than its list");
        };
        if data[0].connection == MachineConnection::Connected {
            break;
        }
    }
    holder
        .request(RawRequest {
            method: SessionsQueueHold::NAME.to_owned(),
            params: json!({ "sessionId": session, "queueId": "queue-1" }),
            command_id: Some(CommandId("hold-1".to_owned())),
            env: Some(remote_env.clone()),
        })
        .await
        .unwrap();
    follower
        .until("the hold", |value| {
            value.session.editing_queued_message_id.as_deref() == Some("queue-1")
        })
        .await;

    drop(holder);
    follower
        .until("the release", |value| {
            value.session.editing_queued_message_id.is_none()
        })
        .await;
    drop(machines);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_remote_automation_runs_in_its_apps_session() {
    let remote = Flow::start(&["flow/turn.jsonl"]);
    let direct = remote.daemon.connect().await;
    let remote_env = direct.welcome().environment_id.clone();
    let project = remote.open_project(&direct).await;
    let (_tools, local) = bridged_to(&remote.daemon, &remote_env);
    let minibot = local.connect_app(MINIBOT).await;
    let mut machines = minibot
        .subscribe::<MachinesTopic>(NoParams {})
        .await
        .unwrap();
    loop {
        let (Step::Snapshot { data, .. } | Step::Event { data, .. }) = machines.next().await else {
            panic!("the machines topic sent something else than its list");
        };
        if data[0].connection == MachineConnection::Connected {
            break;
        }
    }
    let automation = json!({
        "id": "daily", "name": "Daily", "prompt": "Say hello", "harness": "claude",
        "model": "claude:sonnet-5", "cwd": format!("remote://{remote_env}{}", project.cwd),
        "workspaceMode": "current", "runtimeMode": "supervised", "scheduleKind": "hourly",
        "minute": 0, "time": "09:00", "dayOfWeek": 1, "missedRunGraceMinutes": 0,
        "enabled": false,
        "triggers": [{ "id": "hourly", "kind": "time", "scheduleKind": "hourly", "minute": 0,
            "time": "09:00", "dayOfWeek": 1 }]
    });
    minibot
        .request(RawRequest {
            method: AutomationsUpsert::NAME.to_owned(),
            params: json!({ "automation": automation }),
            command_id: None,
            env: None,
        })
        .await
        .unwrap();
    let run = command::<AutomationsRunNow>(&minibot, "run-1", json!({ "id": "daily" }))
        .await
        .unwrap();
    assert_ne!(run.status, AutomationRunStatus::Failed, "{:?}", run.error);
    let session = run.session_id.expect("the run's session");

    let there = remote.daemon.connect_app(MINIBOT).await;
    let mut follower = Follower::new(&there, &session).await;
    let value = follower.until("the turn settles", idle).await;
    assert_eq!(value.app, MINIBOT);
    drop(machines);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_remote_automation_is_refused_by_the_disk_of_the_machine_that_runs_it() {
    const GIB: u64 = 1 << 30;
    let root = tempfile::Builder::new()
        .prefix("mcdisk")
        .tempdir_in("/tmp")
        .unwrap();
    std::fs::write(
        root.path().join("free-space"),
        format!("{} {}", GIB + 450 * (1 << 20), 926 * GIB),
    )
    .unwrap();
    let remote = Flow::with_fake(
        Fake::new_in("claude", &["flow/turn.jsonl"], root.path()),
        &[],
    );
    let direct = remote.daemon.connect().await;
    let remote_env = direct.welcome().environment_id.clone();
    let project = remote.open_project(&direct).await;
    let (_tools, local) = bridged_to(&remote.daemon, &remote_env);
    let minibot = local.connect_app(MINIBOT).await;
    until_connected(&minibot).await;
    let automation = json!({
        "id": "daily", "name": "Daily", "prompt": "Say hello", "harness": "claude",
        "model": "claude:sonnet-5", "cwd": format!("remote://{remote_env}{}", project.cwd),
        "workspaceMode": "current", "runtimeMode": "supervised", "scheduleKind": "hourly",
        "minute": 0, "time": "09:00", "dayOfWeek": 1, "missedRunGraceMinutes": 0,
        "enabled": false,
        "triggers": [{ "id": "hourly", "kind": "time", "scheduleKind": "hourly", "minute": 0,
            "time": "09:00", "dayOfWeek": 1 }]
    });
    minibot
        .request(RawRequest {
            method: AutomationsUpsert::NAME.to_owned(),
            params: json!({ "automation": automation }),
            command_id: None,
            env: None,
        })
        .await
        .unwrap();
    let refused =
        match command::<AutomationsRunNow>(&minibot, "run-1", json!({ "id": "daily" })).await {
            Err(minicode_client::CallError::Server(error)) => error,
            other => panic!("expected a refusal, got {other:?}"),
        };
    assert_eq!(
        refused.reason.as_deref(),
        Some("storage_full"),
        "{refused:?}"
    );
    assert_eq!(
        refused.message,
        "Disk full on box: 1.4 GiB free, Minicode needs 2.0 GiB to start automation runs \
         (storage_critical=2.0 GiB, free=1.4 GiB). Free space, for example the build output in \
         ~/.minicode/worktrees/<project>/<worktree>/target, then retry."
    );
    let runs = minibot
        .request(RawRequest {
            method: AutomationsRunsList::NAME.to_owned(),
            params: json!({ "id": "daily" }),
            command_id: None,
            env: None,
        })
        .await
        .unwrap();
    assert_eq!(runs[0]["status"], "skipped", "{runs}");
    assert!(
        remote.fake.starts().is_empty(),
        "nothing started on the full machine"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn history_params_cross_the_bridge() {
    let remote = Flow::start(&["flow/turn.jsonl"]);
    let direct = remote.daemon.connect().await;
    let remote_env = direct.welcome().environment_id.clone();
    let project = remote.open_project(&direct).await;
    let session = create(&direct, "create-1", &project).await;
    let mut follower = Follower::new(&direct, &session).await;
    send(&direct, "send-1", &session, "Say hello")
        .await
        .unwrap();
    let value = follower
        .until("the turn settles", |value| {
            idle(value) && value.session.blocks.len() >= 2
        })
        .await;
    let last = value
        .session
        .blocks
        .last()
        .expect("the turn's blocks")
        .id()
        .to_owned();
    let params = json!({ "sessionId": session, "before": last, "limit": 1, "view": "chat" });
    let there = direct
        .request(RawRequest {
            method: SessionsHistory::NAME.to_owned(),
            params: params.clone(),
            command_id: None,
            env: None,
        })
        .await
        .unwrap();
    assert_eq!(there["blocks"].as_array().map(Vec::len), Some(1), "{there}");

    let (_tools, local) = bridged_to(&remote.daemon, &remote_env);
    let desktop = gateway_desktop(&local).await;
    until_connected(&desktop).await;
    let bridged = desktop
        .request(RawRequest {
            method: SessionsHistory::NAME.to_owned(),
            params,
            command_id: None,
            env: Some(remote_env.clone()),
        })
        .await
        .unwrap();
    assert_eq!(bridged, there);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_desktops_file_keeps_its_origin_across_the_bridge() {
    let remote = Flow::start(&["sessions/queue_hold.jsonl"]);
    let direct = remote.daemon.connect().await;
    let remote_env = direct.welcome().environment_id.clone();
    direct
        .call::<SettingsSet>(SettingsSetParams {
            key: SettingKey::SessionsFollowUpBehavior,
            value: json!("queue"),
        })
        .await
        .unwrap();
    let project = remote.open_project(&direct).await;
    let session = create(&direct, "create-1", &project).await;
    let mut follower = Follower::new(&direct, &session).await;
    send(&direct, "send-1", &session, "List the files")
        .await
        .unwrap();
    follower
        .until("the permission request", |value| {
            value.session.blocks.iter().any(|block| {
                matches!(&**block, Block::Tool(tool)
                    if tool.approval.as_ref().is_some_and(|approval| approval.decided.is_none()))
            })
        })
        .await;
    let queue = |name: &str| {
        let path = remote.project_dir.join(name);
        std::fs::write(&path, b"data").unwrap();
        let file = json!({ "path": path, "name": name, "mimeType": "text/plain", "kind": "file",
            "size": 4, "origin": { "kind": "web", "deviceId": "forged" } });
        json!({ "sessionId": session, "text": name, "attachments": [file] })
    };
    command::<SessionsQueue>(&direct, "direct-cli", queue("direct-cli.txt"))
        .await
        .unwrap();

    let (_tools, local) = bridged_to(&remote.daemon, &remote_env);
    let desktop = gateway_desktop(&local).await;
    until_connected(&desktop).await;
    let cli = local.connect_with(&[GATEWAY_STREAM], None).await;
    for (client, id) in [(&desktop, "from-desk"), (&cli, "bridged-cli")] {
        client
            .request(RawRequest {
                method: SessionsQueue::NAME.to_owned(),
                params: queue(&format!("{id}.txt")),
                command_id: Some(CommandId(id.to_owned())),
                env: Some(remote_env.clone()),
            })
            .await
            .unwrap();
    }

    let paired = daemon_pair(&remote.daemon).await;
    let port = remote.daemon.endpoint().port;
    let ticket = token_ticket(port, &paired.device_token).await;
    let mut phone = device_raw(port, &ticket.ticket, None).await;
    phone.hello("phone").await;
    phone
        .send(&sub(
            1,
            SessionTopic::NAME,
            json!({ "sessionId": session }),
            None,
        ))
        .await;
    let ServerFrame::Snap { data, .. } = phone.frame().await else {
        panic!("the phone's session subscription opened with something else");
    };
    let SessionSync::Snapshot { value, .. } = serde_json::from_value(data).unwrap() else {
        panic!("a fresh session subscription opens with a snapshot");
    };
    let origins: Vec<(String, Value)> = value
        .session
        .queued_messages
        .iter()
        .map(|message| {
            let [file] = message.attachments.as_slice() else {
                panic!("{} holds one file", message.id);
            };
            (message.id.clone(), json!(file.origin))
        })
        .collect();
    assert_eq!(
        origins,
        [
            ("direct-cli".to_owned(), Value::Null),
            ("from-desk".to_owned(), json!({ "kind": "desktop" })),
            ("bridged-cli".to_owned(), Value::Null),
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn a_list_reopened_with_known_rows_across_the_bridge_gets_exactly_the_changed_and_removed_rows()
 {
    use minicode_protocol::ClientFrame;
    use minicode_protocol::sessions::{SessionMarkSeenParams, SessionsDelete, SessionsMarkSeen};

    let remote = Flow::start(&[]);
    let direct = remote.daemon.connect().await;
    let remote_env = direct.welcome().environment_id.clone();
    let project = remote.open_project(&direct).await;
    let kept = create(&direct, "create-kept", &project).await;
    let edited = create(&direct, "create-edited", &project).await;
    let deleted = create(&direct, "create-deleted", &project).await;

    let (_tools, local) = bridged_to(&remote.daemon, &remote_env);
    let desktop = gateway_desktop(&local).await;
    until_connected(&desktop).await;
    let socket = tokio::net::UnixStream::connect(local.endpoint().socket)
        .await
        .unwrap();
    let mut raw = Raw::over(Box::new(socket)).await;
    let ClientFrame::Hello(mut greeting) = hello("bridged-list") else {
        unreachable!();
    };
    greeting.features.push(GATEWAY_STREAM.to_owned());
    raw.send(&ClientFrame::Hello(greeting)).await;
    raw.frame().await;
    let list = |id, params: Value| to_env(sub(id, "sessions.list", params, None), &remote_env);

    raw.send(&list(1, json!({ "projectId": project.id }))).await;
    let ServerFrame::Snap { id: 1, data, .. } = raw.frame().await else {
        panic!("a bridged list opens with its rows");
    };
    let known: Vec<Value> = data
        .as_array()
        .expect("a list opened without known rows sends them all")
        .iter()
        .map(|row| json!({ "id": row["id"], "revision": row["revision"] }))
        .collect();
    assert_eq!(known.len(), 3);
    raw.send(&ClientFrame::Unsub { id: 1 }).await;
    while !matches!(raw.frame().await, ServerFrame::End { id: 1, .. }) {}

    let seen = direct
        .call::<SessionsMarkSeen>(SessionMarkSeenParams {
            project_id: project.id.clone(),
            session_id: edited.clone(),
            app: None,
        })
        .await
        .unwrap();
    let delete = json!({ "projectId": project.id, "sessionId": deleted });
    command::<SessionsDelete>(&direct, "delete-1", delete)
        .await
        .unwrap();

    raw.send(&list(2, json!({ "projectId": project.id, "known": known })))
        .await;
    let ServerFrame::Snap { id: 2, data, .. } = raw.frame().await else {
        panic!("a bridged reopen with known rows answers with a snapshot");
    };
    assert_eq!(data["kind"], "changed", "{data}");
    let sent: Vec<(&Value, &Value)> = data["sessions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|row| (&row["id"], &row["seenAt"]))
        .collect();
    assert_eq!(sent, [(&json!(edited), &json!(seen.seen_at))]);
    assert_eq!(data["removed"], json!([deleted]));
    assert!(!sent.iter().any(|(id, _)| **id == json!(kept)));
}

pub(crate) fn bridged_to(remote: &Daemon, remote_env: &str) -> (Sandbox, Daemon) {
    let tools = Sandbox::new();
    let ssh = tools.root().join("ssh");
    std::os::unix::fs::symlink(FAKE, &ssh).unwrap();
    let path = |path: &Path| path.to_str().unwrap().to_owned();
    let mut local = Daemon::start(DaemonOptions {
        env: vec![
            ("MINICODE_SSH_BINARY".to_owned(), path(&ssh)),
            (BRIDGE_HOST_ENV.to_owned(), HOST.to_owned()),
            (BRIDGE_ROOT_ENV.to_owned(), path(remote.sandbox().root())),
        ],
    });
    local.stop();
    {
        let db = rusqlite::Connection::open(local.data("db/host.db")).unwrap();
        db.busy_timeout(Duration::from_secs(5)).unwrap();
        db.execute(
            "INSERT INTO machines (id, name, ssh_target, ssh_port, environment_id, target, \
             created_at) VALUES ('m1', 'box', 'user@box', NULL, ?1, 'aarch64-apple-darwin', 1)",
            [remote_env],
        )
        .unwrap();
    }
    local.restart();
    (tools, local)
}

pub(crate) async fn until_connected(client: &TestClient) {
    let mut machines = client
        .subscribe::<MachinesTopic>(NoParams {})
        .await
        .unwrap();
    loop {
        let (Step::Snapshot { data, .. } | Step::Event { data, .. }) = machines.next().await else {
            panic!("the machines topic sent something else than its list");
        };
        if data[0].connection == MachineConnection::Connected {
            return;
        }
    }
}

pub(crate) async fn gateway_desktop(daemon: &Daemon) -> TestClient {
    TestClient::connect(
        Endpoint::Socket(daemon.endpoint().socket),
        ClientOptions {
            id: "gateway-desktop".to_owned(),
            kind: ClientKind::Desktop,
            name: "gateway desktop".to_owned(),
            app: Some(AppId::MINICODE),
            device: None,
            version: None,
            stamp: None,
            grant: None,
            features: vec![GATEWAY_STREAM.to_owned()],
            observer: None,
        },
    )
    .await
    .unwrap()
}
