use minicode_protocol::automations::{Automation, AutomationsTopic, AutomationsTopicParams};
use minicode_protocol::backend::{BackendStatusTopic, NoParams, StorageLevel};
use minicode_protocol::worktrees::{WorktreesCreate, WorktreesCreateParams};

use super::*;
use crate::flow::texts;

const GIB: u64 = 1 << 30;
const TOTAL: u64 = 926 * GIB;

fn free_space(root: &tempfile::TempDir, available: u64) {
    std::fs::write(
        root.path().join("free-space"),
        format!("{available} {TOTAL}"),
    )
    .unwrap();
}

fn refusal<T: std::fmt::Debug>(
    answer: Result<T, CallError>,
) -> minicode_kernel::error::BackendError {
    match answer {
        Err(CallError::Server(error)) => error,
        other => panic!("expected a refusal, got {other:?}"),
    }
}

async fn automation(client: &TestClient, id: &str) -> Automation {
    let mut topic = client
        .subscribe::<AutomationsTopic>(AutomationsTopicParams::default())
        .await
        .unwrap();
    let Step::Snapshot { data, .. } = topic.next().await else {
        panic!("expected the automations snapshot");
    };
    data.into_iter()
        .find(|automation| automation.definition.id == id)
        .expect("the automation is listed")
}

async fn upload(client: &TestClient, id: &str) -> Result<Value, CallError> {
    client
        .request(RawRequest {
            method: "blobs.upload".to_owned(),
            params: json!({ "id": id, "offset": 0, "size": 3, "name": "a.txt",
                "mimeType": "text/plain", "data": "YWJj" }),
            command_id: None,
            env: None,
        })
        .await
}

fn disk_full(what: &str) -> String {
    format!(
        "Disk full on {host}: 1.4 GiB free, Minicode needs 2.0 GiB to {what} \
         (storage_critical=2.0 GiB, free=1.4 GiB). Free space, for example the build output in \
         ~/.minicode/worktrees/<project>/<worktree>/target, then retry.",
        host = minicode_platform::host_name()
    )
}

#[tokio::test(flavor = "multi_thread")]
async fn a_full_disk_refuses_unattended_writes_loudly_and_keeps_the_users_own_work_going() {
    let root = tempfile::Builder::new()
        .prefix("mcdisk")
        .tempdir_in("/tmp")
        .unwrap();
    let fake = Fake::new_in(
        "claude",
        &[
            "agents/operator.jsonl",
            "flow/turn.jsonl",
            "flow/turn.jsonl",
        ],
        root.path(),
    )
    .with_catalog("claude/22-catalog.jsonl");
    let flow = Flow::with_fake(fake, &[("MINICODE_TEST_PAUSE", HELD_TURNS[0])]);
    let client = flow.daemon.connect_desktop(None).await;
    let project = flow.open_project(&client).await;
    let mut status = client
        .subscribe::<BackendStatusTopic>(NoParams {})
        .await
        .unwrap();
    let Step::Snapshot { data, .. } = status.next().await else {
        panic!("expected the status snapshot");
    };
    assert_eq!(
        data.storage.map(|storage| storage.level),
        Some(StorageLevel::Ok)
    );
    let (_operator, env) =
        held_turn(&flow, &client, &project, "create-operator", "operator", 1).await;
    save_routine(&client, "nightly", "Nightly", &project.cwd, None).await;

    free_space(&root, GIB + 450 * (1 << 20));
    let started = cli_refused(
        &flow,
        &env,
        "sessions.start",
        json!({ "prompt": "Build it" }),
        Some("child"),
        "blocked",
    )
    .await;
    assert_eq!(started["data"]["reason"], "storage_full", "{started}");
    assert_eq!(started["error"], disk_full("start agent sessions").as_str());
    let tree = cli_refused(
        &flow,
        &env,
        "worktrees.create",
        json!({ "branch": "feature" }),
        Some("tree"),
        "blocked",
    )
    .await;
    assert_eq!(tree["data"]["reason"], "storage_full", "{tree}");
    assert_eq!(tree["error"], disk_full("create worktrees").as_str());

    let critical = tokio::time::timeout(crate::support::daemon::DAEMON_WAIT, async {
        loop {
            if let Step::Event { data, .. } = status.next().await
                && let Some(storage) = data.storage
                && storage.level == StorageLevel::Critical
            {
                return storage;
            }
        }
    })
    .await
    .expect("the status reports the full disk");
    assert_eq!(
        (
            critical.total_bytes,
            critical.low_bytes,
            critical.critical_bytes
        ),
        (TOTAL, 25 * GIB, 2 * GIB)
    );

    let created = client
        .call::<WorktreesCreate>(WorktreesCreateParams {
            project_id: project.id.clone(),
            branch: "feature".to_owned(),
            base: None,
            existing: None,
            cwd: None,
            app: None,
        })
        .await;
    let created = match created {
        Err(CallError::Server(error)) => error,
        other => panic!("expected a refusal, got {other:?}"),
    };
    assert_eq!(
        (
            created.code,
            created.reason.as_deref(),
            created.message.as_str()
        ),
        (
            ErrorCode::Unavailable,
            Some("storage_full"),
            disk_full("create worktrees").as_str()
        )
    );
    upload(&client, "bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb")
        .await
        .expect("a user's upload is never refused for the disk's level");
    for attempt in 0..3 {
        let run = command::<AutomationsRunNow>(
            &client,
            &format!("run-nightly-{attempt}"),
            json!({ "id": "nightly" }),
        )
        .await;
        let run = refusal(run);
        assert_eq!(
            (run.reason.as_deref(), run.message.as_str()),
            (
                Some("storage_full"),
                disk_full("start automation runs").as_str()
            )
        );
    }
    let runs = client
        .call::<AutomationsRunsList>(AutomationIdParams {
            app: None,
            id: "nightly".to_owned(),
        })
        .await
        .unwrap();
    assert_eq!(runs.len(), 3, "{runs:?}");
    for run in &runs {
        assert_eq!(
            (run.status, run.error.as_deref()),
            (
                AutomationRunStatus::Skipped,
                Some(disk_full("start automation runs").as_str())
            )
        );
    }
    let nightly = automation(&client, "nightly").await;
    assert_eq!(
        (
            nightly.failed_in_a_row,
            nightly.failure,
            nightly.pause_cause
        ),
        (0, None, None),
        "a refusal for the disk is not a failed run"
    );

    let mine = create(&client, "create-mine", &project).await;
    let mut follower = Follower::new(&client, &mine).await;
    send(&client, "send-mine", &mine, "Say hello")
        .await
        .unwrap();
    follower
        .until("the user's turn settles with its reply", |value| {
            idle(value) && texts(value, "assistant") == ["Hello, world."]
        })
        .await;
    command::<SessionsUpdate>(
        &client,
        "archive-mine",
        json!({ "projectId": project.id, "sessionId": mine, "archived": true }),
    )
    .await
    .unwrap();

    free_space(&root, 400 * GIB);
    let run = command::<AutomationsRunNow>(&client, "run-nightly-free", json!({ "id": "nightly" }))
        .await
        .unwrap();
    assert!(
        !matches!(
            run.status,
            AutomationRunStatus::Skipped | AutomationRunStatus::Failed
        ),
        "{run:?}"
    );
    assert!(run.session_id.is_some(), "{run:?}");
    tokio::time::timeout(crate::support::daemon::DAEMON_WAIT, async {
        loop {
            if let Step::Event { data, .. } = status.next().await
                && data
                    .storage
                    .is_some_and(|storage| storage.level == StorageLevel::Ok)
            {
                return;
            }
        }
    })
    .await
    .expect("the status clears once space is free");
    release(&flow, HELD_TURNS[0]);
}
