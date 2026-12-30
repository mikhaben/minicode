use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};

use serde_json::Value;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use super::acp::{self, str_field};
use minicode_harness::api::{CallEnd, DiffHunk, EditGate, EditReceipt, GateCall, Written};
use minicode_harness::shared::gate_ops::{GateOp, run};
use minicode_harness::shared::jsonrpc::{RpcClient, RpcId};
use minicode_kernel::lock;

const EDIT_PATH_KEYS: [&str; 12] = [
    "path",
    "file_path",
    "filepath",
    "file",
    "target_file",
    "targetfile",
    "source",
    "destination",
    "from",
    "to",
    "src",
    "dst",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ReplyState {
    Pending,
    Sent,
}

enum Job {
    Before {
        call: GateCall,
    },
    Allow {
        call_id: String,
        rpc: RpcId,
        answer: Value,
        granted: bool,
        state: Arc<Mutex<ReplyState>>,
        cancel: CancellationToken,
    },
    After {
        call_id: String,
        receipts: Vec<EditReceipt>,
    },
    Closed {
        call_id: String,
        end: CallEnd,
    },
    Barrier(oneshot::Sender<()>),
}

struct PendingReply {
    rpc: RpcId,
    state: Arc<Mutex<ReplyState>>,
}

struct OpenCall {
    paths: Vec<String>,
    waiting_permission: bool,
    pending_reply: Option<PendingReply>,
    cancel: CancellationToken,
}

pub(super) struct GateTracker {
    tx: Option<mpsc::UnboundedSender<Job>>,
    rpc: RpcClient,
    open: HashMap<String, OpenCall>,
    finished: HashSet<String>,
}

impl GateTracker {
    pub(super) fn new(edits: Option<Arc<dyn EditGate>>, rpc: RpcClient) -> Self {
        let tx = edits.map(|edits| {
            let (tx, rx) = mpsc::unbounded_channel();
            tokio::spawn(worker(edits, rpc.clone(), rx));
            tx
        });
        Self {
            tx,
            rpc,
            open: HashMap::new(),
            finished: HashSet::new(),
        }
    }

    fn enqueue(&self, job: Job) {
        if let Some(tx) = &self.tx {
            let _ = tx.send(job);
        }
    }

    pub(super) fn on_tool_update(&mut self, update: &Value) {
        if self.tx.is_none() {
            return;
        }
        let Some(call_id) = str_field(update, "toolCallId") else {
            return;
        };
        let status = str_field(update, "status");
        if is_edit_tool(update)
            && !self.open.contains_key(call_id)
            && !self.finished.contains(call_id)
        {
            let paths = edit_paths(update);
            if !paths.is_empty() {
                self.ensure_open(call_id, paths);
            }
        }
        match status {
            Some("completed") => {
                if let Some(call) = self.open.remove(call_id) {
                    self.finished.insert(call_id.to_owned());
                    let receipts = diff_receipts(update, &call.paths);
                    self.enqueue(Job::After {
                        call_id: call_id.to_owned(),
                        receipts,
                    });
                }
            }
            Some("failed") => {
                if let Some(call) = self.open.remove(call_id) {
                    self.finished.insert(call_id.to_owned());
                    call.cancel.cancel();
                    self.enqueue(Job::Closed {
                        call_id: call_id.to_owned(),
                        end: CallEnd::Failed,
                    });
                }
            }
            _ => {}
        }
    }

    pub(super) fn on_auto_allow(&mut self, tool: &Value, rpc: RpcId, answer: Value) {
        let Some(call_id) = str_field(tool, "toolCallId").filter(|_| self.tx.is_some()) else {
            let _ = self.rpc.respond(&rpc, answer);
            return;
        };
        if self.finished.contains(call_id) {
            let _ = self.rpc.respond(&rpc, acp::cancelled_outcome());
            return;
        }
        if !is_edit_tool(tool) {
            let _ = self.rpc.respond(&rpc, answer);
            return;
        }
        let paths = edit_paths(tool);
        if paths.is_empty() && !self.open.contains_key(call_id) {
            let _ = self.rpc.respond(&rpc, answer);
            return;
        }
        if !self.open.contains_key(call_id) {
            self.ensure_open(call_id, paths);
        }
        if let Some(call) = self.open.get_mut(call_id) {
            let state = Arc::new(Mutex::new(ReplyState::Pending));
            call.waiting_permission = false;
            call.pending_reply = Some(PendingReply {
                rpc: rpc.clone(),
                state: Arc::clone(&state),
            });
            let cancel = call.cancel.clone();
            self.enqueue(Job::Allow {
                call_id: call_id.to_owned(),
                rpc,
                answer,
                granted: false,
                state,
                cancel,
            });
        } else {
            let _ = self.rpc.respond(&rpc, answer);
        }
    }

    pub(super) fn on_ask_permission(&mut self, tool: &Value) {
        if self.tx.is_none() || !is_edit_tool(tool) {
            return;
        }
        let Some(call_id) = str_field(tool, "toolCallId") else {
            return;
        };
        if self.finished.contains(call_id) {
            return;
        }
        if let Some(call) = self.open.get_mut(call_id) {
            call.waiting_permission = true;
            return;
        }
        let paths = edit_paths(tool);
        if !paths.is_empty() {
            self.ensure_open(call_id, paths);
            if let Some(call) = self.open.get_mut(call_id) {
                call.waiting_permission = true;
            }
        }
    }

    pub(super) fn on_refused_permission(&mut self, tool: &Value, rpc: RpcId, answer: Value) {
        let _ = self.rpc.respond(&rpc, answer);
        if let Some(call_id) = str_field(tool, "toolCallId")
            && let Some(call) = self.open.remove(call_id)
        {
            self.finished.insert(call_id.to_owned());
            call.cancel.cancel();
            self.enqueue(Job::Closed {
                call_id: call_id.to_owned(),
                end: CallEnd::Denied,
            });
        }
    }

    pub(super) fn on_user_reply(
        &mut self,
        approval: Option<(String, bool)>,
        rpc: RpcId,
        answer: Value,
    ) -> Result<(), ()> {
        let Some((call_id, allow)) = approval else {
            return self.rpc.respond(&rpc, answer).map_err(|_| ());
        };
        if !allow {
            let sent = self.rpc.respond(&rpc, answer).map_err(|_| ());
            if let Some(call) = self.open.remove(&call_id) {
                self.finished.insert(call_id.clone());
                call.cancel.cancel();
                self.enqueue(Job::Closed {
                    call_id,
                    end: CallEnd::Denied,
                });
            }
            return sent;
        }
        if self.finished.contains(&call_id) {
            let _ = self.rpc.respond(&rpc, acp::cancelled_outcome());
            return Ok(());
        }
        if let Some(call) = self.open.get_mut(&call_id) {
            let state = Arc::new(Mutex::new(ReplyState::Pending));
            call.waiting_permission = false;
            call.pending_reply = Some(PendingReply {
                rpc: rpc.clone(),
                state: Arc::clone(&state),
            });
            let cancel = call.cancel.clone();
            self.enqueue(Job::Allow {
                call_id,
                rpc,
                answer,
                granted: true,
                state,
                cancel,
            });
            return Ok(());
        }
        self.rpc.respond(&rpc, answer).map_err(|_| ())
    }

    fn has_unsent_permission(call: &OpenCall) -> bool {
        call.waiting_permission
            || call
                .pending_reply
                .as_ref()
                .is_some_and(|pending| *lock(&pending.state) == ReplyState::Pending)
    }

    fn close_call(&mut self, call_id: String, call: OpenCall) {
        self.finished.insert(call_id.clone());
        call.cancel.cancel();
        if let Some(pending) = call.pending_reply {
            let mut state = lock(&pending.state);
            if *state == ReplyState::Pending
                && self
                    .rpc
                    .respond(&pending.rpc, acp::cancelled_outcome())
                    .is_ok()
            {
                *state = ReplyState::Sent;
            }
        }
        self.enqueue(Job::Closed {
            call_id,
            end: CallEnd::Failed,
        });
    }

    pub(super) fn cancel_open(&mut self) {
        let cancel_ids: Vec<String> = self
            .open
            .iter()
            .filter_map(|(id, call)| Self::has_unsent_permission(call).then(|| id.clone()))
            .collect();
        for call_id in cancel_ids {
            if let Some(call) = self.open.remove(&call_id) {
                self.close_call(call_id, call);
            }
        }
    }

    fn start_drain(&mut self) -> Option<oneshot::Receiver<()>> {
        let open = std::mem::take(&mut self.open);
        for (call_id, call) in open {
            self.close_call(call_id, call);
        }
        self.finished.clear();
        let tx = self.tx.as_ref()?;
        let (done, wait) = oneshot::channel();
        tx.send(Job::Barrier(done)).ok().map(|()| wait)
    }

    fn ensure_open(&mut self, call_id: &str, paths: Vec<String>) {
        if self.tx.is_none() {
            return;
        }
        self.enqueue(Job::Before {
            call: GateCall {
                call_id: call_id.to_owned(),
                paths: paths.clone(),
            },
        });
        self.open.insert(
            call_id.to_owned(),
            OpenCall {
                paths,
                waiting_permission: false,
                pending_reply: None,
                cancel: CancellationToken::new(),
            },
        );
    }
}

pub(super) async fn drain(tracker: &Mutex<GateTracker>) {
    let wait = lock(tracker).start_drain();
    if let Some(wait) = wait {
        let _ = wait.await;
    }
}

async fn worker(edits: Arc<dyn EditGate>, rpc: RpcClient, mut rx: mpsc::UnboundedReceiver<Job>) {
    while let Some(job) = rx.recv().await {
        match job {
            Job::Before { call } => run(&*edits, GateOp::Before(call)).await,
            Job::Allow {
                call_id,
                rpc: id,
                answer,
                granted,
                state,
                cancel,
            } => {
                if cancel.is_cancelled() {
                    continue;
                }
                if granted {
                    run(&*edits, GateOp::Granted(call_id)).await;
                }
                let mut reply = lock(&state);
                if !cancel.is_cancelled()
                    && *reply == ReplyState::Pending
                    && rpc.respond(&id, answer).is_ok()
                {
                    *reply = ReplyState::Sent;
                }
            }
            Job::After { call_id, receipts } => {
                run(&*edits, GateOp::After { call_id, receipts }).await;
            }
            Job::Closed { call_id, end } => {
                run(&*edits, GateOp::Closed { call_id, end }).await;
            }
            Job::Barrier(done) => {
                let _ = done.send(());
            }
        }
    }
}

pub(super) fn is_edit_tool(value: &Value) -> bool {
    matches!(str_field(value, "kind"), Some("edit" | "delete" | "move"))
        || matches!(str_field(value, "name"), Some("edit_file" | "write_file"))
        || value
            .get("content")
            .and_then(Value::as_array)
            .is_some_and(|items| {
                items
                    .iter()
                    .any(|item| str_field(item, "type") == Some("diff"))
            })
}

pub(super) fn edit_paths(value: &Value) -> Vec<String> {
    let mut found = acp::tool_paths(value);
    for item in value
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if str_field(item, "type") == Some("diff")
            && let Some(path) = str_field(item, "path")
        {
            found.push(path.to_owned());
        }
    }
    for key in ["rawInput", "args"] {
        if let Some(input) = value.get(key) {
            collect_input_paths(input, &mut found);
        }
    }
    found.retain(|path| !path.trim().is_empty());
    found.sort();
    found.dedup();
    found
}

fn collect_input_paths(value: &Value, found: &mut Vec<String>) {
    let Some(fields) = value.as_object() else {
        return;
    };
    for (key, val) in fields {
        let lower = key.to_ascii_lowercase();
        if EDIT_PATH_KEYS.contains(&lower.as_str())
            && let Some(path) = val.as_str()
        {
            found.push(path.to_owned());
        }
    }
}

pub(super) fn diff_receipts(update: &Value, fallback_paths: &[String]) -> Vec<EditReceipt> {
    let mut by_path: BTreeMap<String, Vec<DiffHunk>> = BTreeMap::new();
    for item in update
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if str_field(item, "type") != Some("diff") {
            continue;
        }
        let Some(path) = str_field(item, "path") else {
            continue;
        };
        let Some(new) = str_field(item, "newText") else {
            continue;
        };
        let old = str_field(item, "oldText").map(str::to_owned);
        by_path.entry(path.to_owned()).or_default().push(DiffHunk {
            old,
            new: new.to_owned(),
        });
    }
    if by_path.is_empty() {
        return fallback_paths
            .iter()
            .map(|path| EditReceipt {
                path: path.clone(),
                original: None,
                written: Written::Unknown,
            })
            .collect();
    }
    by_path
        .into_iter()
        .map(|(path, diffs)| EditReceipt {
            path,
            original: None,
            written: Written::AcpDiff { diffs },
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use async_trait::async_trait;
    use minicode_harness::shared::jsonrpc::RpcOptions;
    use serde_json::json;
    use std::sync::Mutex as StdMutex;
    use tokio::io::AsyncReadExt;

    use super::*;

    #[derive(Debug, Default)]
    struct SpyGate {
        ops: StdMutex<Vec<String>>,
    }

    #[async_trait]
    impl EditGate for SpyGate {
        async fn before(&self, call: GateCall) {
            self.ops
                .lock()
                .unwrap()
                .push(format!("before:{}", call.call_id));
        }
        async fn granted(&self, call_id: &str) {
            self.ops.lock().unwrap().push(format!("granted:{call_id}"));
        }
        async fn after(&self, call_id: &str, receipts: Vec<EditReceipt>) {
            self.ops
                .lock()
                .unwrap()
                .push(format!("after:{call_id}:{}", receipts.len()));
        }
        async fn closed(&self, call_id: &str, end: CallEnd) {
            self.ops
                .lock()
                .unwrap()
                .push(format!("closed:{call_id}:{end:?}"));
        }
        async fn receipts(&self, _receipts: Vec<EditReceipt>) {}
    }

    fn test_rpc(buf: usize) -> (RpcClient, tokio::io::DuplexStream, tokio::io::DuplexStream) {
        let (stdin_w, stdin_r) = tokio::io::duplex(buf);
        let (stdout_w, stdout_r) = tokio::io::duplex(64);
        let (rpc, _incoming) = RpcClient::start(
            stdin_w,
            stdout_r,
            RpcOptions {
                header: false,
                label: "agy-test",
                incoming_capacity: 64,
            },
        );
        (rpc, stdin_r, stdout_w)
    }

    async fn read_written(mut reader: tokio::io::DuplexStream) -> Vec<Value> {
        let mut buf = Vec::new();
        let _ = reader.read_to_end(&mut buf).await;
        String::from_utf8_lossy(&buf)
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect()
    }

    #[tokio::test]
    async fn cancelled_call_is_never_reopened_or_answered_with_allow() {
        let spy = Arc::new(SpyGate::default());
        let (rpc, reader, stdout) = test_rpc(16_384);
        let tracker = Mutex::new(GateTracker::new(Some(spy.clone()), rpc.clone()));

        let auto_tool = json!({
            "toolCallId": "c_auto",
            "name": "edit_file",
            "kind": "edit",
            "status": "in_progress",
            "locations": [{"path": "/repo/a.txt"}]
        });
        {
            let mut gates = lock(&tracker);
            gates.on_tool_update(&auto_tool);
            gates.on_ask_permission(&auto_tool);
            gates.cancel_open();
            gates.on_auto_allow(&auto_tool, RpcId::Num(10), acp::selected("once"));
        }

        let sup_tool = json!({
            "toolCallId": "c_sup",
            "name": "edit_file",
            "kind": "edit",
            "status": "in_progress",
            "locations": [{"path": "/repo/b.txt"}]
        });
        {
            let mut gates = lock(&tracker);
            gates.on_ask_permission(&sup_tool);
            gates.cancel_open();
            let _ = gates.on_user_reply(
                Some(("c_sup".into(), true)),
                RpcId::Num(11),
                acp::selected("once"),
            );
        }

        drain(&tracker).await;
        drop(tracker);
        rpc.close();
        drop(rpc);
        drop(stdout);
        let frames = tokio::time::timeout(std::time::Duration::from_secs(2), read_written(reader))
            .await
            .expect("rpc stdin closed");
        assert!(
            !frames.iter().any(
                |f| f.pointer("/result/outcome/outcome").and_then(Value::as_str)
                    == Some("selected")
            ),
            "cancelled edit calls were answered with Allow: {frames:#?}"
        );
    }

    #[tokio::test]
    async fn stop_keeps_running_edit_open_for_in_transit_receipt_while_cancelling_waiting_permission()
     {
        let spy = Arc::new(SpyGate::default());
        let (rpc, _reader, _stdout) = test_rpc(16_384);
        let tracker = Mutex::new(GateTracker::new(Some(spy.clone()), rpc.clone()));

        let running_edit = json!({
            "toolCallId": "c_run",
            "name": "edit_file",
            "kind": "edit",
            "status": "in_progress",
            "locations": [{"path": "/repo/a.txt"}]
        });
        let running_done = json!({
            "toolCallId": "c_run",
            "name": "edit_file",
            "kind": "edit",
            "status": "completed",
            "locations": [{"path": "/repo/a.txt"}],
            "content": [{"type": "diff", "path": "/repo/a.txt", "oldText": "a", "newText": "b"}]
        });
        let waiting_edit = json!({
            "toolCallId": "c_wait",
            "name": "edit_file",
            "kind": "edit",
            "status": "in_progress",
            "locations": [{"path": "/repo/b.txt"}]
        });
        {
            let mut gates = lock(&tracker);
            gates.on_tool_update(&running_edit);
            gates.on_ask_permission(&waiting_edit);
            gates.cancel_open();
            gates.on_tool_update(&running_done);
        }
        drain(&tracker).await;
        let ops = spy.ops.lock().unwrap().clone();
        assert!(
            ops.iter().any(|op| op == "after:c_run:1"),
            "in-transit receipt for running edit was discarded on Stop: {ops:?}"
        );
        assert!(
            ops.iter().any(|op| op == "closed:c_wait:Failed"),
            "waiting permission was not closed on Stop: {ops:?}"
        );
    }

    #[tokio::test]
    async fn failed_rpc_enqueue_keeps_reply_unmarked_so_cancel_still_owns_it() {
        let spy = Arc::new(SpyGate::default());
        let (rpc, mut reader, stdout) = test_rpc(16);
        let tracker = Mutex::new(GateTracker::new(Some(spy.clone()), rpc.clone()));

        let tool = json!({
            "toolCallId": "c_full",
            "name": "edit_file",
            "kind": "edit",
            "status": "in_progress",
            "locations": [{"path": "/repo/a.txt"}]
        });
        rpc.notify(
            "filler",
            Some(json!({"p": "0123456789abcdef0123456789abcdef"})),
        )
        .expect("first filler");
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        let mut filled = 0;
        for _ in 0..300 {
            if rpc.notify("filler", Some(json!({"p": "x"}))).is_err() {
                break;
            }
            filled += 1;
        }
        assert!(
            filled > 0 && filled < 300,
            "expected full queue, filled={filled}"
        );
        let (barrier_tx, barrier_rx) = oneshot::channel();
        {
            let mut gates = lock(&tracker);
            gates.on_auto_allow(&tool, RpcId::Num(42), acp::selected("once"));
            gates.enqueue(Job::Barrier(barrier_tx));
        }
        let _ = barrier_rx.await;

        let read_task = tokio::spawn(async move {
            let mut buf = Vec::new();
            let _ = reader.read_to_end(&mut buf).await;
            buf
        });
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        {
            let mut gates = lock(&tracker);
            gates.cancel_open();
        }
        drain(&tracker).await;
        drop(tracker);
        rpc.close();
        drop(rpc);
        drop(stdout);
        let raw = tokio::time::timeout(std::time::Duration::from_secs(2), read_task)
            .await
            .expect("reader finished")
            .unwrap();
        let frames: Vec<Value> = String::from_utf8_lossy(&raw)
            .lines()
            .filter_map(|line| serde_json::from_str(line).ok())
            .collect();
        assert!(
            frames.iter().any(|f| {
                f.get("id") == Some(&json!(42))
                    && f.pointer("/result/outcome/outcome").and_then(Value::as_str)
                        == Some("cancelled")
            }),
            "failed Allow enqueue wrongly marked reply sent, leaving id 42 unanswered on cancel: {:?}",
            frames
                .iter()
                .filter(|f| f.get("id").is_some())
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn edit_paths_ignores_edit_file_target_text() {
        let update = json!({
            "name": "edit_file",
            "kind": "edit",
            "rawInput": {
                "Path": "/repo/a.txt",
                "Target": "one",
                "Replacement": "uno"
            }
        });
        assert_eq!(edit_paths(&update), ["/repo/a.txt"]);
    }

    #[test]
    fn diff_receipts_groups_multiple_hunks_per_file_in_order() {
        let update = json!({
            "content": [
                {"type": "diff", "path": "/repo/a.txt", "oldText": "a", "newText": "A"},
                {"type": "diff", "path": "/repo/a.txt", "oldText": "b", "newText": "B"},
                {"type": "diff", "path": "/repo/new.txt", "newText": "hello"}
            ]
        });
        let receipts = diff_receipts(&update, &[]);
        assert_eq!(
            receipts,
            vec![
                EditReceipt {
                    path: "/repo/a.txt".into(),
                    original: None,
                    written: Written::AcpDiff {
                        diffs: vec![
                            DiffHunk {
                                old: Some("a".into()),
                                new: "A".into()
                            },
                            DiffHunk {
                                old: Some("b".into()),
                                new: "B".into()
                            },
                        ]
                    },
                },
                EditReceipt {
                    path: "/repo/new.txt".into(),
                    original: None,
                    written: Written::AcpDiff {
                        diffs: vec![DiffHunk {
                            old: None,
                            new: "hello".into()
                        }]
                    },
                },
            ]
        );
    }
}
