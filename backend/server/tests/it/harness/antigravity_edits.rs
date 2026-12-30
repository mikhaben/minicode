use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use minicode_git::checkpoints::service::CheckpointService;
use minicode_git::git::GitService;
use minicode_harness::api::{
    Admission, CallEnd, EditGate, EditReceipt, GateCall, HarnessEvent, InteractionReply,
    OpenRequest, PermissionDecision, TurnConfig, TurnOutcome,
};
use minicode_protocol::checkpoints::FileSource;
use minicode_protocol::sessions::RuntimeMode;
use serde_json::{Value, json};
use tokio::sync::Notify;
use tokio_util::sync::CancellationToken;

use super::{Lab, MODEL, Run, approval, events, model_config, settled};
use crate::workspace::fixtures::Repository;

struct HookedGate {
    service: CheckpointService,
    session_id: String,
    cwd: PathBuf,
    log: Mutex<Vec<String>>,
    on_before: Mutex<HashMap<String, Box<dyn FnOnce() + Send>>>,
    after_before: Mutex<HashMap<String, Box<dyn FnOnce() + Send>>>,
    after_granted: Mutex<HashMap<String, Box<dyn FnOnce() + Send>>>,
    hold_before: Option<(CancellationToken, CancellationToken)>,
    notify: Notify,
}

impl std::fmt::Debug for HookedGate {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HookedGate")
            .field("session_id", &self.session_id)
            .finish_non_exhaustive()
    }
}

impl HookedGate {
    fn new(service: CheckpointService, session_id: &str, cwd: PathBuf) -> Arc<Self> {
        Arc::new(Self {
            service,
            session_id: session_id.to_owned(),
            cwd,
            log: Mutex::default(),
            on_before: Mutex::default(),
            after_before: Mutex::default(),
            after_granted: Mutex::default(),
            hold_before: None,
            notify: Notify::new(),
        })
    }

    fn with_hold(
        service: CheckpointService,
        session_id: &str,
        cwd: PathBuf,
        entered: CancellationToken,
        release: CancellationToken,
    ) -> Arc<Self> {
        Arc::new(Self {
            service,
            session_id: session_id.to_owned(),
            cwd,
            log: Mutex::default(),
            on_before: Mutex::default(),
            after_before: Mutex::default(),
            after_granted: Mutex::default(),
            hold_before: Some((entered, release)),
            notify: Notify::new(),
        })
    }

    fn write_before(&self, call_id: &str, work: impl FnOnce() + Send + 'static) {
        self.on_before
            .lock()
            .unwrap()
            .insert(call_id.to_owned(), Box::new(work));
    }

    fn write_after_before(&self, call_id: &str, work: impl FnOnce() + Send + 'static) {
        self.after_before
            .lock()
            .unwrap()
            .insert(call_id.to_owned(), Box::new(work));
    }

    fn write_after_granted(&self, call_id: &str, work: impl FnOnce() + Send + 'static) {
        self.after_granted
            .lock()
            .unwrap()
            .insert(call_id.to_owned(), Box::new(work));
    }

    fn ops(&self) -> Vec<String> {
        self.log.lock().unwrap().clone()
    }

    fn push(&self, entry: String) {
        self.log.lock().unwrap().push(entry);
        self.notify.notify_waiters();
    }

    async fn wait_op(&self, wanted: &str) {
        loop {
            let notified = self.notify.notified();
            if self.ops().iter().any(|op| op == wanted) {
                return;
            }
            notified.await;
        }
    }
}

#[async_trait]
impl EditGate for HookedGate {
    async fn before(&self, call: GateCall) {
        let id = call.call_id.clone();
        self.push(format!("before:{id}"));
        if let Some((entered, release)) = &self.hold_before {
            entered.cancel();
            release.cancelled().await;
        }
        if let Some(work) = self.on_before.lock().unwrap().remove(&id) {
            work();
        }
        self.service
            .gate_before(&self.session_id, &self.cwd, call)
            .await
            .expect("gate_before");
        if let Some(work) = self.after_before.lock().unwrap().remove(&id) {
            work();
        }
    }

    async fn granted(&self, call_id: &str) {
        self.push(format!("granted:{call_id}"));
        self.service
            .gate_granted(&self.session_id, &self.cwd, call_id)
            .await
            .expect("gate_granted");
        if let Some(work) = self.after_granted.lock().unwrap().remove(call_id) {
            work();
        }
    }

    async fn after(&self, call_id: &str, receipts: Vec<EditReceipt>) {
        self.push(format!("after:{call_id}"));
        self.service
            .gate_after(&self.session_id, &self.cwd, call_id, receipts)
            .await
            .expect("gate_after");
    }

    async fn closed(&self, call_id: &str, end: CallEnd) {
        self.push(format!("closed:{call_id}:{end:?}"));
        self.service
            .gate_closed(&self.session_id, &self.cwd, call_id, end)
            .await
            .expect("gate_closed");
    }

    async fn receipts(&self, receipts: Vec<EditReceipt>) {
        self.service
            .gate_receipts(&self.session_id, &self.cwd, receipts)
            .await
            .expect("gate_receipts");
    }
}

struct EditLab {
    lab: Lab,
    repo: Repository,
    service: CheckpointService,
}

impl EditLab {
    async fn new() -> Self {
        let lab = Lab::new();
        let repo = Repository::new().await;
        let data = lab.path("checkpoints-data");
        std::fs::create_dir_all(&data).expect("data");
        let home = lab.sandbox.home().to_owned();
        let service = CheckpointService::new(
            &data,
            GitService::new(repo.runner.clone(), home.clone()),
            home,
        );
        Self { lab, repo, service }
    }

    fn file(&self, name: &str) -> PathBuf {
        self.repo.root.as_path().join(name)
    }

    fn read(&self, name: &str) -> Option<String> {
        std::fs::read_to_string(self.file(name)).ok()
    }

    fn write(&self, name: &str, text: &str) {
        std::fs::write(self.file(name), text).expect("write");
    }

    async fn commit(&self, files: &[(&str, &str)]) {
        for (name, text) in files {
            self.write(name, text);
        }
        self.repo.git(&["add", "-A"]).await;
        self.repo.git(&["commit", "-m", "base"]).await;
    }

    fn scenario(&self, name: &str, body: Vec<Value>) -> PathBuf {
        let mut lines = vec![
            json!({"expect_args_contain": ["acp"]}),
            json!({"expect_stdin": {"jsonrpc": "2.0", "method": "initialize", "params": {"protocolVersion": 1}}}),
            json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {
                "protocolVersion": 1,
                "agentInfo": {"name": "Antigravity ACP Server", "version": "1.6.4"},
                "agentCapabilities": {"loadSession": true, "sessionCapabilities": {"resume": {}}},
                "authMethods": [{"id": "oauth-personal", "name": "Log in with Google"}]
            }}}),
            json!({"expect_stdin": {"method": "session/new", "params": {"mcpServers": []}}}),
            json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {
                "sessionId": "agy_1",
                "configOptions": [
                    {"id": "model", "name": "Model", "category": "model", "type": "select", "currentValue": MODEL, "options": [{"value": MODEL, "name": "Gemini 3.5 Pro"}]},
                    {"id": "mode", "name": "Mode", "category": "mode", "type": "select", "currentValue": "default", "options": [{"value": "default", "name": "Default"}, {"value": "accept-edits", "name": "Accept edits"}]}
                ]
            }}}),
            json!({"expect_stdin": {"method": "session/prompt", "params": {"sessionId": "agy_1"}}}),
        ];
        lines.extend(body);
        let text = lines
            .into_iter()
            .map(|v| v.to_string())
            .collect::<Vec<_>>()
            .join("\n");
        let path = self.lab.path(&format!("{name}.jsonl"));
        std::fs::write(&path, text).expect("scenario");
        path
    }

    fn request(
        &self,
        name: &str,
        scenario: &PathBuf,
        mode: RuntimeMode,
        gate: Arc<HookedGate>,
    ) -> OpenRequest {
        let mut req = self.lab.request_at(
            name,
            scenario,
            TurnConfig {
                runtime_mode: mode,
                ..model_config(MODEL)
            },
        );
        req.cwd = self.repo.root.as_path().to_owned();
        req.edits = Some(gate);
        req
    }
}

fn update_frame(update: Value) -> Value {
    json!({"emit": {"jsonrpc": "2.0", "method": "session/update", "params": {"sessionId": "agy_1", "update": update}}})
}

fn end_turn() -> Value {
    json!({"respond": {"jsonrpc": "2.0", "id": "$id", "result": {"stopReason": "end_turn"}}})
}

fn edit_call(id: &str, name: &str, path: &PathBuf) -> Value {
    update_frame(json!({
        "sessionUpdate": "tool_call",
        "toolCallId": id,
        "name": name,
        "status": "in_progress",
        "kind": "edit",
        "title": format!("File {}", path.file_name().unwrap().to_string_lossy()),
        "locations": [{"path": path}],
        "rawInput": {"Path": path}
    }))
}

fn edit_done(id: &str, name: &str, path: &PathBuf, diffs: Value) -> Value {
    update_frame(json!({
        "sessionUpdate": "tool_call_update",
        "toolCallId": id,
        "name": name,
        "status": "completed",
        "kind": "edit",
        "title": format!("File {}", path.file_name().unwrap().to_string_lossy()),
        "locations": [{"path": path}],
        "rawInput": {"Path": path},
        "content": diffs
    }))
}

#[tokio::test]
async fn no_permission_edits_are_undoable_for_early_and_late_snapshots() {
    for late in [false, true] {
        let env = EditLab::new().await;
        env.commit(&[("edit.txt", "one\ntwo"), ("over.txt", "old\n")])
            .await;
        let sid = if late { "late" } else { "early" };
        env.service
            .ensure(sid, env.repo.root.as_path())
            .await
            .unwrap();
        let edit_p = env.file("edit.txt");
        let new_p = env.file("created.txt");
        let over_p = env.file("over.txt");
        let gate = HookedGate::new(env.service.clone(), sid, env.repo.root.as_path().to_owned());
        let bind = |cid: &str, path: PathBuf, content: &'static str| {
            if late {
                gate.write_before(cid, move || std::fs::write(&path, content).unwrap());
            } else {
                gate.write_after_before(cid, move || std::fs::write(&path, content).unwrap());
            }
        };
        bind("c_edit", edit_p.clone(), "uno\ntwo");
        bind("c_new", new_p.clone(), "alpha\nbeta");
        bind("c_over", over_p.clone(), "fresh\n");
        let scenario = env.scenario(
            sid,
            vec![
                edit_call("c_edit", "edit_file", &edit_p),
                edit_done(
                    "c_edit",
                    "edit_file",
                    &edit_p,
                    json!([{"type": "diff", "path": edit_p, "oldText": "one\ntwo", "newText": "uno\ntwo"}]),
                ),
                edit_call("c_new", "write_file", &new_p),
                edit_done(
                    "c_new",
                    "write_file",
                    &new_p,
                    json!([{"type": "diff", "path": new_p, "newText": "alpha\nbeta"}]),
                ),
                edit_call("c_over", "write_file", &over_p),
                edit_done(
                    "c_over",
                    "write_file",
                    &over_p,
                    json!([{"type": "diff", "path": over_p, "oldText": "old\n", "newText": "fresh\n"}]),
                ),
                end_turn(),
            ],
        );
        let mut run =
            Run::open(env.request(sid, &scenario, RuntimeMode::FullAccess, Arc::clone(&gate)))
                .await
                .expect("open");
        assert_eq!(run.turn("Edit files").await, Admission::Accepted);
        assert_eq!(settled(&run.settled().await), [&TurnOutcome::Completed]);
        run.close().await;

        let edited = vec![
            edit_p.to_string_lossy().into_owned(),
            new_p.to_string_lossy().into_owned(),
            over_p.to_string_lossy().into_owned(),
        ];
        let notice = env
            .service
            .settle(sid, env.repo.root.as_path(), edited)
            .await
            .unwrap();
        assert_eq!(notice, None, "late={late}");
        let cwd = env.repo.root.as_path().to_string_lossy().into_owned();
        let status = env.service.status(sid, &cwd).await.unwrap();
        assert_eq!(status.files.len(), 3, "late={late}: {status:?}");
        assert!(
            status.files.iter().all(|f| f.exact && f.undoable),
            "late={late}: {:#?}",
            status.files
        );
        env.service.undo(sid, &cwd, None, None).await.unwrap();
        assert_eq!(
            env.read("edit.txt").as_deref(),
            Some("one\ntwo"),
            "late={late}"
        );
        assert_eq!(env.read("created.txt"), None, "late={late}");
        assert_eq!(
            env.read("over.txt").as_deref(),
            Some("old\n"),
            "late={late}"
        );
    }
}

#[tokio::test]
async fn two_edits_of_one_file_and_parallel_edits_restore_exact_originals() {
    let env = EditLab::new().await;
    env.commit(&[("a.txt", "a\nb"), ("p1.txt", "one"), ("p2.txt", "two")])
        .await;
    let sid = "multi";
    env.service
        .ensure(sid, env.repo.root.as_path())
        .await
        .unwrap();
    let a = env.file("a.txt");
    let p1 = env.file("p1.txt");
    let p2 = env.file("p2.txt");
    let gate = HookedGate::new(env.service.clone(), sid, env.repo.root.as_path().to_owned());
    let (a1, a2, p1w, p2w) = (a.clone(), a.clone(), p1.clone(), p2.clone());
    gate.write_after_before("c1", move || std::fs::write(&a1, "A\nb").unwrap());
    gate.write_after_before("c2", move || std::fs::write(&a2, "A\nB").unwrap());
    gate.write_after_before("p1", move || std::fs::write(&p1w, "ONE").unwrap());
    gate.write_after_before("p2", move || std::fs::write(&p2w, "TWO").unwrap());

    let scenario = env.scenario(
        sid,
        vec![
            edit_call("c1", "edit_file", &a),
            edit_done(
                "c1",
                "edit_file",
                &a,
                json!([{"type": "diff", "path": a, "oldText": "a\nb", "newText": "A\nb"}]),
            ),
            edit_call("c2", "edit_file", &a),
            edit_done(
                "c2",
                "edit_file",
                &a,
                json!([{"type": "diff", "path": a, "oldText": "A\nb", "newText": "A\nB"}]),
            ),
            edit_call("p1", "edit_file", &p1),
            edit_call("p2", "edit_file", &p2),
            edit_done(
                "p2",
                "edit_file",
                &p2,
                json!([{"type": "diff", "path": p2, "oldText": "two", "newText": "TWO"}]),
            ),
            edit_done(
                "p1",
                "edit_file",
                &p1,
                json!([{"type": "diff", "path": p1, "oldText": "one", "newText": "ONE"}]),
            ),
            end_turn(),
        ],
    );
    let mut run =
        Run::open(env.request(sid, &scenario, RuntimeMode::FullAccess, Arc::clone(&gate)))
            .await
            .expect("open");
    assert_eq!(run.turn("Multi").await, Admission::Accepted);
    assert_eq!(settled(&run.settled().await), [&TurnOutcome::Completed]);
    run.close().await;

    let notice = env
        .service
        .settle(
            sid,
            env.repo.root.as_path(),
            vec![
                a.to_string_lossy().into_owned(),
                p1.to_string_lossy().into_owned(),
                p2.to_string_lossy().into_owned(),
            ],
        )
        .await
        .unwrap();
    assert_eq!(notice, None);
    let cwd = env.repo.root.as_path().to_string_lossy().into_owned();
    env.service.undo(sid, &cwd, None, None).await.unwrap();
    assert_eq!(env.read("a.txt").as_deref(), Some("a\nb"));
    assert_eq!(env.read("p1.txt").as_deref(), Some("one"));
    assert_eq!(env.read("p2.txt").as_deref(), Some("two"));
}

#[tokio::test]
async fn hunk_diffs_rebuild_only_when_unambiguous_and_never_write_a_fragment() {
    let env = EditLab::new().await;
    let unique_orig = "header\nalpha_line\nmiddle\nomega_line\nfooter";
    let unique_next = "header\nALPHA_LINE\nmiddle\nOMEGA_LINE\nfooter";
    let ambig_orig = "dup\nmid\ndup\n";
    let ambig_next = "DUP\nmid\nDUP\n";
    let user_orig = "old";
    let user_next = "my new text";
    env.commit(&[
        ("unique.txt", unique_orig),
        ("ambig.txt", ambig_orig),
        ("user.txt", user_orig),
    ])
    .await;
    let sid = "hunks";
    env.service
        .ensure(sid, env.repo.root.as_path())
        .await
        .unwrap();
    let unique_p = env.file("unique.txt");
    let ambig_p = env.file("ambig.txt");
    let user_p = env.file("user.txt");
    let gate = HookedGate::new(env.service.clone(), sid, env.repo.root.as_path().to_owned());
    let (up, ap, usp) = (unique_p.clone(), ambig_p.clone(), user_p.clone());
    gate.write_after_before("c_unique", move || {
        std::fs::write(&up, unique_next).unwrap()
    });
    gate.write_before("c_ambig", move || std::fs::write(&ap, ambig_next).unwrap());
    gate.write_before("c_user", move || std::fs::write(&usp, user_next).unwrap());

    let scenario = env.scenario(
        sid,
        vec![
            edit_call("c_unique", "edit_file", &unique_p),
            edit_done(
                "c_unique",
                "edit_file",
                &unique_p,
                json!([
                    {"type": "diff", "path": unique_p, "oldText": "alpha_line", "newText": "ALPHA_LINE"},
                    {"type": "diff", "path": unique_p, "oldText": "omega_line", "newText": "OMEGA_LINE"}
                ]),
            ),
            edit_call("c_ambig", "edit_file", &ambig_p),
            edit_done(
                "c_ambig",
                "edit_file",
                &ambig_p,
                json!([{"type": "diff", "path": ambig_p, "oldText": "dup", "newText": "DUP"}]),
            ),
            edit_call("c_user", "edit_file", &user_p),
            edit_done(
                "c_user",
                "edit_file",
                &user_p,
                json!([{"type": "diff", "path": user_p, "oldText": "old", "newText": "new"}]),
            ),
            end_turn(),
        ],
    );
    let mut run =
        Run::open(env.request(sid, &scenario, RuntimeMode::FullAccess, Arc::clone(&gate)))
            .await
            .expect("open");
    assert_eq!(run.turn("Hunks").await, Admission::Accepted);
    assert_eq!(settled(&run.settled().await), [&TurnOutcome::Completed]);
    run.close().await;

    env.service
        .settle(
            sid,
            env.repo.root.as_path(),
            vec![
                unique_p.to_string_lossy().into_owned(),
                ambig_p.to_string_lossy().into_owned(),
                user_p.to_string_lossy().into_owned(),
            ],
        )
        .await
        .unwrap();
    let cwd = env.repo.root.as_path().to_string_lossy().into_owned();
    let status = env.service.status(sid, &cwd).await.unwrap();
    let unique_file = status
        .files
        .iter()
        .find(|f| f.relative == "unique.txt")
        .unwrap();
    let ambig_file = status
        .files
        .iter()
        .find(|f| f.relative == "ambig.txt")
        .unwrap();
    let user_file = status
        .files
        .iter()
        .find(|f| f.relative == "user.txt")
        .unwrap();
    assert!(unique_file.exact && unique_file.undoable, "{unique_file:?}");
    assert!(!ambig_file.undoable, "{ambig_file:?}");
    assert!(!user_file.undoable, "{user_file:?}");
    env.service
        .undo(sid, &cwd, Some("unique.txt"), None)
        .await
        .unwrap();
    assert_eq!(env.read("unique.txt").as_deref(), Some(unique_orig));
    assert_eq!(env.read("ambig.txt").as_deref(), Some(ambig_next));
    assert_eq!(env.read("user.txt").as_deref(), Some(user_next));
}

#[tokio::test]
async fn strict_mode_gates_allow_deny_failure_stop_and_shell_command_stays_unwatched() {
    let env = EditLab::new().await;
    env.commit(&[("a.txt", "before"), ("sh.txt", "shell-before\n")])
        .await;
    let a = env.file("a.txt");
    let sh = env.file("sh.txt");

    let sid = "strict-allow";
    env.service
        .ensure(sid, env.repo.root.as_path())
        .await
        .unwrap();
    let entered = CancellationToken::new();
    let release = CancellationToken::new();
    let gate = HookedGate::with_hold(
        env.service.clone(),
        sid,
        env.repo.root.as_path().to_owned(),
        entered.clone(),
        release.clone(),
    );
    let a_write = a.clone();
    gate.write_after_granted("c_allow", move || {
        std::fs::write(&a_write, "after").unwrap()
    });
    let perm_options = json!([
        {"optionId": "allow", "name": "Allow", "kind": "allow_once"},
        {"optionId": "deny", "name": "Deny", "kind": "reject_once"}
    ]);
    let scenario = env.scenario(
        sid,
        vec![
            edit_call("c_allow", "edit_file", &a),
            json!({"emit": {"jsonrpc": "2.0", "id": 10, "method": "session/request_permission", "params": {
                "sessionId": "agy_1",
                "toolCall": {"toolCallId": "c_allow", "name": "edit_file", "kind": "edit", "title": "File a.txt", "locations": [{"path": a}]},
                "options": perm_options
            }}}),
            json!({"expect_stdin": {"id": 10, "result": {"outcome": {"outcome": "selected", "optionId": "allow"}}}}),
            edit_done(
                "c_allow",
                "edit_file",
                &a,
                json!([{"type": "diff", "path": a, "oldText": "before", "newText": "after"}]),
            ),
            edit_call("c_deny", "edit_file", &a),
            json!({"emit": {"jsonrpc": "2.0", "id": 11, "method": "session/request_permission", "params": {
                "sessionId": "agy_1",
                "toolCall": {"toolCallId": "c_deny", "name": "edit_file", "kind": "edit", "title": "File a.txt", "locations": [{"path": a}]},
                "options": perm_options
            }}}),
            json!({"expect_stdin": {"id": 11, "result": {"outcome": {"outcome": "selected", "optionId": "deny"}}}}),
            edit_call("c_fail", "edit_file", &a),
            update_frame(json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": "c_fail",
                "name": "edit_file",
                "status": "failed",
                "kind": "edit",
                "title": "File a.txt",
                "locations": [{"path": a}]
            })),
            update_frame(json!({
                "sessionUpdate": "tool_call",
                "toolCallId": "c_shell",
                "name": "run_command",
                "status": "in_progress",
                "kind": "execute",
                "title": "Run shell",
                "rawInput": {"CommandLine": "echo hi > sh.txt"}
            })),
            update_frame(json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": "c_shell",
                "name": "run_command",
                "status": "completed",
                "kind": "execute",
                "title": "Run shell"
            })),
            json!({"respond": {"jsonrpc": "2.0", "id": 3, "result": {"stopReason": "end_turn"}}}),
        ],
    );
    let mut run =
        Run::open(env.request(sid, &scenario, RuntimeMode::Supervised, Arc::clone(&gate)))
            .await
            .expect("open");
    assert_eq!(run.turn("Strict").await, Admission::Accepted);
    tokio::time::timeout(Duration::from_secs(3), entered.cancelled())
        .await
        .expect("before() was never called for c_allow");
    let asked = run.until(|signals| approval(signals).is_some()).await;
    let req1 = approval(&asked).expect("first approval");
    run.session
        .respond(
            req1.clone(),
            InteractionReply::Approval(PermissionDecision::Allow),
        )
        .await
        .expect("allow");
    assert!(
        !gate.ops().iter().any(|op| op == "granted:c_allow"),
        "granted must wait for before()"
    );
    release.cancel();
    let asked2 = run
        .until(|signals| {
            events(signals)
                .into_iter()
                .filter_map(|e| match e {
                    HarnessEvent::ApprovalRequested { request_id, .. } if *request_id != req1 => {
                        Some(request_id.clone())
                    }
                    _ => None,
                })
                .next()
                .is_some()
        })
        .await;
    let req2 = events(&asked2)
        .into_iter()
        .find_map(|e| match e {
            HarnessEvent::ApprovalRequested { request_id, .. } if *request_id != req1 => {
                Some(request_id.clone())
            }
            _ => None,
        })
        .expect("second approval");
    run.session
        .respond(
            req2,
            InteractionReply::Approval(PermissionDecision::Deny { message: None }),
        )
        .await
        .expect("deny");
    env.write("sh.txt", "shell-after\n");
    assert_eq!(settled(&run.settled().await), [&TurnOutcome::Completed]);
    run.close().await;

    let ops = gate.ops();
    let pos = |name: &str| {
        ops.iter()
            .position(|op| op == name)
            .unwrap_or_else(|| panic!("missing {name} in {ops:?}"))
    };
    assert!(pos("before:c_allow") < pos("granted:c_allow"), "{ops:?}");
    assert!(pos("granted:c_allow") < pos("after:c_allow"), "{ops:?}");
    assert!(
        pos("before:c_deny") < pos("closed:c_deny:Denied"),
        "{ops:?}"
    );
    assert!(
        pos("before:c_fail") < pos("closed:c_fail:Failed"),
        "{ops:?}"
    );
    assert!(!ops.iter().any(|op| op.contains("c_shell")), "{ops:?}");
    env.service
        .settle(
            sid,
            env.repo.root.as_path(),
            vec![a.to_string_lossy().into_owned()],
        )
        .await
        .unwrap();
    let cwd = env.repo.root.as_path().to_string_lossy().into_owned();
    let status = env.service.status(sid, &cwd).await.unwrap();
    let sh_file = status
        .files
        .iter()
        .find(|f| f.relative == "sh.txt")
        .unwrap();
    assert_eq!(sh_file.source, FileSource::Turn, "{sh_file:?}");
    env.service
        .undo(sid, &cwd, Some("a.txt"), None)
        .await
        .unwrap();
    assert_eq!(env.read("a.txt").as_deref(), Some("before"));
    assert_eq!(sh.exists(), true);

    let stop_sid = "stop-gate";
    env.service
        .ensure(stop_sid, env.repo.root.as_path())
        .await
        .unwrap();
    let stop_entered = CancellationToken::new();
    let stop_release = CancellationToken::new();
    let stop_gate = HookedGate::with_hold(
        env.service.clone(),
        stop_sid,
        env.repo.root.as_path().to_owned(),
        stop_entered.clone(),
        stop_release.clone(),
    );
    let stop_scenario = env.scenario(
        stop_sid,
        vec![
            edit_call("c_stop", "edit_file", &a),
            json!({"emit": {"jsonrpc": "2.0", "id": 12, "method": "session/request_permission", "params": {
                "sessionId": "agy_1",
                "toolCall": {"toolCallId": "c_stop", "name": "edit_file", "kind": "edit", "title": "File a.txt", "locations": [{"path": a}]},
                "options": perm_options
            }}}),
            json!({"expect_stdin": {"id": 12, "result": {"outcome": {"outcome": "cancelled"}}}}),
            json!({"expect_stdin": {"method": "session/cancel", "params": {"sessionId": "agy_1"}}}),
            json!({"respond": {"jsonrpc": "2.0", "id": 3, "result": {"stopReason": "cancelled"}}}),
        ],
    );
    let mut run = Run::open(env.request(
        stop_sid,
        &stop_scenario,
        RuntimeMode::FullAccess,
        Arc::clone(&stop_gate),
    ))
    .await
    .expect("open stop");
    assert_eq!(run.turn("Stop me").await, Admission::Accepted);
    tokio::time::timeout(Duration::from_secs(3), stop_entered.cancelled())
        .await
        .expect("before() was never called for c_stop");
    run.session.interrupt().await.expect("interrupt");
    stop_release.cancel();
    assert_eq!(settled(&run.settled().await), [&TurnOutcome::Cancelled]);
    tokio::time::timeout(
        Duration::from_secs(3),
        stop_gate.wait_op("closed:c_stop:Failed"),
    )
    .await
    .expect("closed(Failed) was never called for c_stop");
    run.close().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn diff_without_old_text_proves_prior_from_git_and_refuses_unproven_or_contradicted_files() {
    let env = EditLab::new().await;
    env.commit(&[
        ("__init__.py", ""),
        ("tracked.txt", "keep me"),
        (".gitignore", "ignored.txt\n"),
    ])
    .await;
    env.write("pre_empty.txt", "");

    let init_py = env.file("__init__.py");
    let tracked = env.file("tracked.txt");
    let mid_create = env.file("mid_create.txt");
    let pre_empty = env.file("pre_empty.txt");
    let ignored = env.file("ignored.txt");

    let sid = "no-old-text-git";
    env.service
        .ensure(sid, env.repo.root.as_path())
        .await
        .unwrap();
    let gate = HookedGate::new(env.service.clone(), sid, env.repo.root.as_path().to_owned());

    let p_init = init_py.clone();
    gate.write_before("c_init", move || {
        std::fs::write(&p_init, "x = 1\n").unwrap();
    });
    let p_tracked = tracked.clone();
    gate.write_before("c_tracked", move || {
        std::fs::write(&p_tracked, "replaced").unwrap();
    });
    let p_mid = mid_create.clone();
    gate.write_before("c_mid", move || {
        std::fs::write(&p_mid, "").unwrap();
    });
    let p_mid_after = mid_create.clone();
    gate.write_after_before("c_mid", move || {
        std::fs::write(&p_mid_after, "hello").unwrap();
    });
    let p_pre = pre_empty.clone();
    gate.write_before("c_pre", move || {
        std::fs::write(&p_pre, "filled").unwrap();
    });
    let p_ign = ignored.clone();
    gate.write_before("c_ign", move || {
        std::fs::write(&p_ign, "hel").unwrap();
    });
    let p_ign_after = ignored.clone();
    gate.write_after_before("c_ign", move || {
        std::fs::write(&p_ign_after, "hello").unwrap();
    });

    let diff_new =
        |path: &PathBuf, text: &str| json!([{"type": "diff", "path": path, "newText": text}]);
    let scenario = env.scenario(
        sid,
        vec![
            edit_call("c_init", "write_file", &init_py),
            edit_done(
                "c_init",
                "write_file",
                &init_py,
                diff_new(&init_py, "x = 1\n"),
            ),
            edit_call("c_tracked", "write_file", &tracked),
            edit_done(
                "c_tracked",
                "write_file",
                &tracked,
                diff_new(&tracked, "replaced"),
            ),
            edit_call("c_mid", "write_file", &mid_create),
            edit_done(
                "c_mid",
                "write_file",
                &mid_create,
                diff_new(&mid_create, "hello"),
            ),
            edit_call("c_pre", "write_file", &pre_empty),
            edit_done(
                "c_pre",
                "write_file",
                &pre_empty,
                diff_new(&pre_empty, "filled"),
            ),
            edit_call("c_ign", "write_file", &ignored),
            edit_done("c_ign", "write_file", &ignored, diff_new(&ignored, "hello")),
            end_turn(),
        ],
    );
    let mut run =
        Run::open(env.request(sid, &scenario, RuntimeMode::FullAccess, Arc::clone(&gate)))
            .await
            .expect("open");
    assert_eq!(run.turn("Write all").await, Admission::Accepted);
    assert_eq!(settled(&run.settled().await), [&TurnOutcome::Completed]);
    run.close().await;

    env.service
        .settle(sid, env.repo.root.as_path(), Vec::new())
        .await
        .unwrap();
    let cwd = env.repo.root.as_path().to_string_lossy().into_owned();
    let status = env.service.status(sid, &cwd).await.unwrap();
    let by_name = |name: &str| {
        status
            .files
            .iter()
            .find(|f| f.relative == name)
            .unwrap_or_else(|| panic!("missing {name} in {status:#?}"))
    };
    assert!(by_name("__init__.py").undoable);
    assert!(!by_name("tracked.txt").undoable);
    assert!(by_name("mid_create.txt").undoable);
    assert!(by_name("pre_empty.txt").undoable);
    assert!(!by_name("ignored.txt").undoable);

    env.service
        .undo(sid, &cwd, Some("__init__.py"), None)
        .await
        .unwrap();
    assert_eq!(env.read("__init__.py").as_deref(), Some(""));

    env.service
        .undo(sid, &cwd, Some("mid_create.txt"), None)
        .await
        .unwrap();
    assert_eq!(env.read("mid_create.txt"), None);

    env.service
        .undo(sid, &cwd, Some("pre_empty.txt"), None)
        .await
        .unwrap();
    assert_eq!(env.read("pre_empty.txt").as_deref(), Some(""));

    let plain_dir = env.lab.path("non-git-folder");
    std::fs::create_dir_all(&plain_dir).unwrap();
    let plain_file = plain_dir.join("note.txt");
    let plain_sid = "no-old-text-plain";
    let plain_gate = HookedGate::new(env.service.clone(), plain_sid, plain_dir.clone());
    let p_plain = plain_file.clone();
    plain_gate.write_before("c_plain", move || {
        std::fs::write(&p_plain, "hello").unwrap();
    });
    let plain_scenario = env.scenario(
        plain_sid,
        vec![
            edit_call("c_plain", "write_file", &plain_file),
            edit_done(
                "c_plain",
                "write_file",
                &plain_file,
                diff_new(&plain_file, "hello"),
            ),
            end_turn(),
        ],
    );
    let mut plain_req = env.request(
        plain_sid,
        &plain_scenario,
        RuntimeMode::FullAccess,
        Arc::clone(&plain_gate),
    );
    plain_req.cwd = plain_dir.clone();
    let mut plain_run = Run::open(plain_req).await.expect("open plain");
    assert_eq!(plain_run.turn("Write plain").await, Admission::Accepted);
    assert_eq!(
        settled(&plain_run.settled().await),
        [&TurnOutcome::Completed]
    );
    plain_run.close().await;
    let plain_cwd = plain_dir.to_string_lossy().into_owned();
    let plain_status = env.service.status(plain_sid, &plain_cwd).await.unwrap();
    let plain_entry = plain_status
        .files
        .iter()
        .find(|f| f.relative == "note.txt")
        .unwrap_or_else(|| panic!("missing note.txt in {plain_status:#?}"));
    assert!(!plain_entry.undoable, "{plain_entry:?}");
}
