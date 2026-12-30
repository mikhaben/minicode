use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use minicode_git::checkpoints::service::CheckpointService;
use minicode_git::git::GitService;
use minicode_harness::api::{
    Admission, CallEnd, EditGate, EditReceipt, GateCall, HarnessEvent, OpenRequest, TurnConfig,
    TurnOutcome,
};
use minicode_protocol::sessions::RuntimeMode;
use serde_json::{Value, json};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use super::{Lab, MODEL, Run, events, model_config, settled};
use crate::workspace::fixtures::Repository;

struct StopGate {
    service: CheckpointService,
    session_id: String,
    cwd: PathBuf,
    log: Mutex<Vec<String>>,
    after_before: Mutex<HashMap<String, Box<dyn FnOnce() + Send>>>,
    hold_before: Option<(CancellationToken, CancellationToken)>,
    notify: Notify,
}

impl std::fmt::Debug for StopGate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("StopGate").finish_non_exhaustive()
    }
}

impl StopGate {
    fn new(
        service: CheckpointService,
        session_id: &str,
        cwd: PathBuf,
        hold_before: Option<(CancellationToken, CancellationToken)>,
    ) -> Arc<Self> {
        Arc::new(Self {
            service,
            session_id: session_id.to_owned(),
            cwd,
            log: Mutex::default(),
            after_before: Mutex::default(),
            hold_before,
            notify: Notify::new(),
        })
    }

    fn write_after_before(&self, call_id: &str, work: impl FnOnce() + Send + 'static) {
        self.after_before
            .lock()
            .unwrap()
            .insert(call_id.to_owned(), Box::new(work));
    }

    fn push(&self, entry: String) {
        self.log.lock().unwrap().push(entry);
        self.notify.notify_waiters();
    }

    fn ops(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    async fn wait_op(&self, wanted: &str) {
        loop {
            let notified = self.notify.notified();
            tokio::pin!(notified);
            notified.as_mut().enable();
            if self.ops().iter().any(|op| op == wanted) {
                return;
            }
            notified.await;
        }
    }
}

#[async_trait]
impl EditGate for StopGate {
    async fn before(&self, call: GateCall) {
        let id = call.call_id.clone();
        self.push(format!("before:{id}"));
        if let Some((entered, release)) = &self.hold_before {
            entered.cancel();
            release.cancelled().await;
        }
        self.service
            .gate_before(&self.session_id, &self.cwd, call)
            .await
            .expect("gate_before");
        if let Some(work) = self.after_before.lock().unwrap().remove(&id) {
            work();
        }
        self.push(format!("before_done:{id}"));
    }

    async fn granted(&self, call_id: &str) {
        self.service
            .gate_granted(&self.session_id, &self.cwd, call_id)
            .await
            .expect("gate_granted");
    }

    async fn after(&self, call_id: &str, receipts: Vec<EditReceipt>) {
        self.service
            .gate_after(&self.session_id, &self.cwd, call_id, receipts)
            .await
            .expect("gate_after");
        self.push(format!("after:{call_id}"));
    }

    async fn closed(&self, call_id: &str, end: CallEnd) {
        self.service
            .gate_closed(&self.session_id, &self.cwd, call_id, end)
            .await
            .expect("gate_closed");
        self.push(format!("closed:{call_id}:{end:?}"));
    }

    async fn receipts(&self, receipts: Vec<EditReceipt>) {
        self.service
            .gate_receipts(&self.session_id, &self.cwd, receipts)
            .await
            .expect("gate_receipts");
    }
}

fn update_frame(update: Value) -> Value {
    json!({"emit": {"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "agy_1", "update": update}}})
}

fn scenario(lab: &Lab, name: &str, body: Vec<Value>) -> PathBuf {
    let mut lines = vec![
        json!({"expect_args_contain": ["acp"]}),
        json!({"expect_stdin": {"jsonrpc": "2.0", "method": "initialize", "params": {"protocolVersion": 1}}}),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {
            "protocolVersion": 1,
            "agentCapabilities": {"loadSession": true, "sessionCapabilities": {"resume": {}, "close": {}}},
            "authMethods": [{"id": "oauth-personal", "name": "Log in with Google"}]
        }}}),
        json!({"expect_stdin": {"method": "session/new", "params": {"mcpServers": []}}}),
        json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {
            "sessionId": "agy_1",
            "configOptions": [
                {"id": "model", "category": "model", "type": "select", "currentValue": MODEL, "options": [{"value": MODEL, "name": "Gemini"}]},
                {"id": "mode", "category": "mode", "type": "select", "currentValue": "default", "options": [{"value": "default", "name": "Default"}]}
            ]
        }}}),
        json!({"expect_stdin": {"method": "session/prompt", "params": {"sessionId": "agy_1"}}}),
    ];
    lines.extend(body);
    let path = lab.path(&format!("{name}.jsonl"));
    let text: String = lines.into_iter().map(|line| format!("{line}\n")).collect();
    std::fs::write(&path, text).expect("scenario");
    path
}

fn open_req(
    lab: &Lab,
    cwd: PathBuf,
    name: &str,
    scenario: &Path,
    gate: Arc<dyn EditGate>,
) -> OpenRequest {
    let mut req = lab.request_at(name, scenario, model_config(MODEL));
    req.cwd = cwd;
    req.config = TurnConfig {
        runtime_mode: RuntimeMode::FullAccess,
        ..model_config(MODEL)
    };
    req.edits = Some(gate);
    req
}

#[tokio::test(flavor = "multi_thread")]
async fn stop_preserves_in_transit_edit_receipt_and_forced_exit_drains_queued_after_before_settle()
{
    let lab = Lab::new();
    let repo = Repository::new().await;
    let data = lab.path("checkpoints-stop");
    std::fs::create_dir_all(&data).unwrap();
    let home = lab.sandbox.home().to_owned();
    let service = CheckpointService::new(
        &data,
        GitService::new(repo.runner.clone(), home.clone()),
        home,
    );

    let file = repo.root.as_path().join("edit.txt");
    std::fs::write(&file, "original\n").unwrap();
    repo.git(&["add", "-A"]).await;
    repo.git(&["commit", "-m", "base"]).await;

    let sid = "stop-in-transit";
    service.ensure(sid, repo.root.as_path()).await.unwrap();
    let gate = StopGate::new(service.clone(), sid, repo.root.as_path().to_owned(), None);
    let p_write = file.clone();
    gate.write_after_before("c_edit", move || {
        std::fs::write(&p_write, "changed\n").unwrap();
    });
    let sc = scenario(
        &lab,
        sid,
        vec![
            update_frame(json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "c_edit",
                "name": "edit_file",
                "status": "in_progress",
                "kind": "edit",
                "title": "File edit.txt",
                "locations": [{"path": file}],
                "rawInput": {"Path": file}
            })),
            json!({"expect_stdin": {"method": "session/cancel", "params": {"sessionId": "agy_1"}}}),
            update_frame(json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": "c_edit",
                "name": "edit_file",
                "status": "completed",
                "kind": "edit",
                "title": "File edit.txt",
                "locations": [{"path": file}],
                "content": [{"type": "diff", "path": file, "oldText": "original\n", "newText": "changed\n"}]
            })),
            json!({"respond": {"jsonrpc": "2.0", "id": 3, "result": {"stopReason": "cancelled"}}}),
        ],
    );
    let mut run = Run::open(open_req(
        &lab,
        repo.root.as_path().to_owned(),
        sid,
        &sc,
        gate.clone(),
    ))
    .await
    .expect("open");
    assert_eq!(run.turn("Edit").await, Admission::Accepted);
    tokio::time::timeout(Duration::from_secs(3), gate.wait_op("before_done:c_edit"))
        .await
        .expect("before finished");
    run.session.interrupt().await.expect("stop");
    assert_eq!(settled(&run.settled().await), [&TurnOutcome::Cancelled]);
    run.close().await;

    service
        .settle(sid, repo.root.as_path(), Vec::new())
        .await
        .unwrap();
    let cwd = repo.root.as_path().to_string_lossy().into_owned();
    let status = service.status(sid, &cwd).await.unwrap();
    let entry = status
        .files
        .iter()
        .find(|f| f.relative == "edit.txt")
        .unwrap();
    assert!(
        entry.exact && entry.undoable,
        "in-transit receipt lost on Stop: {entry:?}"
    );
    service
        .undo(sid, &cwd, Some("edit.txt"), None)
        .await
        .unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "original\n");

    let forced_sid = "forced-exit-drain";
    service
        .ensure(forced_sid, repo.root.as_path())
        .await
        .unwrap();
    let entered = CancellationToken::new();
    let release = CancellationToken::new();
    let forced_gate = StopGate::new(
        service.clone(),
        forced_sid,
        repo.root.as_path().to_owned(),
        Some((entered.clone(), release.clone())),
    );
    let p_forced = file.clone();
    forced_gate.write_after_before("c_forced", move || {
        std::fs::write(&p_forced, "forced\n").unwrap();
    });
    let forced_sc = scenario(
        &lab,
        forced_sid,
        vec![
            update_frame(json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "c_forced",
                "name": "edit_file",
                "status": "in_progress",
                "kind": "edit",
                "title": "File edit.txt",
                "locations": [{"path": file}],
                "rawInput": {"Path": file}
            })),
            update_frame(json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": "c_forced",
                "name": "edit_file",
                "status": "completed",
                "kind": "edit",
                "title": "File edit.txt",
                "locations": [{"path": file}],
                "content": [{"type": "diff", "path": file, "oldText": "original\n", "newText": "forced\n"}]
            })),
            json!({"expect_stdin": {"method": "session/close", "params": {"sessionId": "agy_1"}}}),
            json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {}}}),
            json!({"pause": "antigravity.forced_close_hold"}),
        ],
    );
    let mut forced_req = open_req(
        &lab,
        repo.root.as_path().to_owned(),
        forced_sid,
        &forced_sc,
        forced_gate.clone(),
    );
    forced_req.env.0.insert(
        "MINICODE_TEST_PAUSE".into(),
        "antigravity.forced_close_hold".into(),
    );
    let mut forced_run = Run::open(forced_req).await.expect("open forced");
    assert_eq!(forced_run.turn("Forced").await, Admission::Accepted);
    tokio::time::timeout(Duration::from_secs(3), entered.cancelled())
        .await
        .expect("before entered");
    forced_run
        .until(|signals| {
            events(signals).iter().any(|event| {
                matches!(
                    event,
                    HarnessEvent::ToolUpdated {
                        call_id,
                        status: Some(status),
                        ..
                    } if call_id == "c_forced" && status == "completed"
                )
            })
        })
        .await;
    let close_task = tokio::spawn({
        let session = Arc::clone(&forced_run.session);
        async move { session.close().await }
    });
    let pause_dir = lab.sandbox.root().join("pause");
    crate::support::daemon::wait_for_file(&pause_dir.join("antigravity.forced_close_hold.reached"));
    release.cancel();
    let signals = forced_run.settled().await;
    assert!(!settled(&signals).is_empty());
    assert!(
        forced_gate.ops().iter().any(|op| op == "after:c_forced"),
        "forced close settled turn before queued after() finished: {:?}",
        forced_gate.ops()
    );
    let _ = close_task.await;
}
