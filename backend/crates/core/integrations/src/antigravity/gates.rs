use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::{Arc, Mutex};

use serde_json::Value;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

use super::acp::{self, str_field};
use minicode_harness::api::{
    CallEnd, DiffHunk, EditGate, EditReceipt, GateCall, HarnessError, Written,
};
use minicode_harness::shared::driver::write_error;
use minicode_harness::shared::gate_ops::{GateOp, run};
use minicode_harness::shared::jsonrpc::{RpcClient, RpcError, RpcId};
use minicode_harness::shared::line_client::CallError;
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
    Cancelled,
}

fn call_error(error: &RpcError) -> CallError {
    match error {
        RpcError::QueueFull(limit) => CallError::QueueFull(*limit),
        RpcError::LimitExceeded(limit) => CallError::LimitExceeded(*limit),
        RpcError::WriteStalled { .. } => CallError::Stalled,
        _ => CallError::Closed,
    }
}

pub(super) fn respond_or_fail(
    rpc: &RpcClient,
    id: &RpcId,
    answer: Value,
) -> Result<(), HarnessError> {
    match rpc.respond(id, answer) {
        Ok(()) => Ok(()),
        Err(RpcError::Closed { .. }) => Err(HarnessError::Closed),
        Err(error) => {
            let failure = call_error(&error);
            rpc.fail_write(failure.clone());
            Err(write_error(failure))
        }
    }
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
    #[cfg(test)]
    after_cancel_check: Option<Box<dyn FnOnce() + Send>>,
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
            #[cfg(test)]
            after_cancel_check: None,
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
            let _ = respond_or_fail(&self.rpc, &rpc, answer);
            return;
        };
        if self.finished.contains(call_id) {
            let _ = respond_or_fail(&self.rpc, &rpc, acp::cancelled_outcome());
            return;
        }
        if !is_edit_tool(tool) {
            let _ = respond_or_fail(&self.rpc, &rpc, answer);
            return;
        }
        let paths = edit_paths(tool);
        if paths.is_empty() && !self.open.contains_key(call_id) {
            let _ = respond_or_fail(&self.rpc, &rpc, answer);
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
            let _ = respond_or_fail(&self.rpc, &rpc, answer);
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
        let _ = respond_or_fail(&self.rpc, &rpc, answer);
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
    ) -> Result<(), HarnessError> {
        let Some((call_id, allow)) = approval else {
            return respond_or_fail(&self.rpc, &rpc, answer);
        };
        if !allow {
            let sent = respond_or_fail(&self.rpc, &rpc, answer);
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
            return respond_or_fail(&self.rpc, &rpc, acp::cancelled_outcome());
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
        respond_or_fail(&self.rpc, &rpc, answer)
    }

    fn close_call(&mut self, call_id: String, call: OpenCall) {
        self.finished.insert(call_id.clone());
        call.cancel.cancel();
        if let Some(pending) = call.pending_reply {
            let mut state = lock(&pending.state);
            if *state == ReplyState::Pending {
                *state = ReplyState::Cancelled;
                drop(state);
                let _ = respond_or_fail(&self.rpc, &pending.rpc, acp::cancelled_outcome());
            }
        }
        self.enqueue(Job::Closed {
            call_id,
            end: CallEnd::Failed,
        });
    }

    pub(super) fn cancel_open(&mut self) {
        let mut to_close: Vec<(String, Option<RpcId>)> = Vec::new();
        for (call_id, call) in &self.open {
            if let Some(pending) = &call.pending_reply {
                let mut state = lock(&pending.state);
                if *state == ReplyState::Pending {
                    *state = ReplyState::Cancelled;
                    to_close.push((call_id.clone(), Some(pending.rpc.clone())));
                }
            } else if call.waiting_permission {
                to_close.push((call_id.clone(), None));
            }
        }
        #[cfg(test)]
        if let Some(hook) = self.after_cancel_check.take() {
            hook();
        }
        for (call_id, rpc) in to_close {
            if let Some(call) = self.open.remove(&call_id) {
                self.finished.insert(call_id.clone());
                call.cancel.cancel();
                if let Some(id) = rpc {
                    let _ = respond_or_fail(&self.rpc, &id, acp::cancelled_outcome());
                }
                self.enqueue(Job::Closed {
                    call_id,
                    end: CallEnd::Failed,
                });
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
                    && respond_or_fail(&rpc, &id, answer).is_ok()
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
    async fn stop_race_between_check_and_remove_never_sends_allow_and_discards_receipt() {
        #[derive(Debug)]
        struct BlockedGate {
            ops: Mutex<Vec<String>>,
            entered: Mutex<Option<oneshot::Sender<()>>>,
            release: Mutex<Option<oneshot::Receiver<()>>>,
        }

        #[async_trait::async_trait]
        impl EditGate for BlockedGate {
            async fn before(&self, call: GateCall) {
                self.ops
                    .lock()
                    .unwrap()
                    .push(format!("before:{}", call.call_id));
                if let Some(tx) = self.entered.lock().unwrap().take() {
                    let _ = tx.send(());
                }
                let rx = self.release.lock().unwrap().take();
                if let Some(rx) = rx {
                    let _ = rx.await;
                }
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

        let (entered_tx, entered_rx) = oneshot::channel();
        let (release_tx, release_rx) = oneshot::channel();
        let gate = Arc::new(BlockedGate {
            ops: Mutex::new(Vec::new()),
            entered: Mutex::new(Some(entered_tx)),
            release: Mutex::new(Some(release_rx)),
        });
        let (rpc, reader, stdout) = test_rpc(16_384);
        let tracker = Mutex::new(GateTracker::new(Some(gate.clone()), rpc.clone()));

        let edit = json!({
            "toolCallId": "c_race",
            "name": "edit_file",
            "kind": "edit",
            "status": "in_progress",
            "locations": [{"path": "/repo/a.txt"}]
        });
        let done = json!({
            "toolCallId": "c_race",
            "name": "edit_file",
            "kind": "edit",
            "status": "completed",
            "locations": [{"path": "/repo/a.txt"}],
            "content": [{"type": "diff", "path": "/repo/a.txt", "oldText": "a", "newText": "b"}]
        });
        let (after_allow_tx, after_allow_rx) = oneshot::channel();
        {
            let mut gates = lock(&tracker);
            gates.on_auto_allow(&edit, RpcId::Num(21), acp::selected("once"));
            gates.enqueue(Job::Barrier(after_allow_tx));
        }
        entered_rx.await.expect("before entered");

        let (hook_tx, hook_rx) = oneshot::channel();
        let (resume_tx, resume_rx) = oneshot::channel();
        {
            let mut gates = lock(&tracker);
            gates.after_cancel_check = Some(Box::new(move || {
                let _ = hook_tx.send(());
                let _ = resume_rx.blocking_recv();
            }));
        }
        let tracker = Arc::new(tracker);
        let cancel_tracker = Arc::clone(&tracker);
        let cancel_task = tokio::task::spawn_blocking(move || {
            lock(&cancel_tracker).cancel_open();
        });
        hook_rx.await.expect("cancel_open checked state");
        let _ = release_tx.send(());
        after_allow_rx.await.expect("worker finished Allow job");
        let _ = resume_tx.send(());
        cancel_task.await.expect("cancel_open finished");

        {
            lock(&tracker).on_tool_update(&done);
        }
        drain(&tracker).await;
        drop(tracker);
        rpc.close();
        drop(rpc);
        drop(stdout);
        let frames = tokio::time::timeout(std::time::Duration::from_secs(2), read_written(reader))
            .await
            .expect("reader closed");
        let sent_allow = frames.iter().any(|f| {
            f.get("id") == Some(&json!(21))
                && f.pointer("/result/outcome/outcome").and_then(Value::as_str) == Some("selected")
        });
        let ops = gate.ops.lock().unwrap().clone();
        if sent_allow {
            assert!(
                ops.iter().any(|op| op == "after:c_race:1"),
                "worker sent Allow before Stop removed call, yet completed receipt was discarded: {ops:?}"
            );
        } else {
            assert!(
                frames.iter().any(|f| {
                    f.get("id") == Some(&json!(21))
                        && f.pointer("/result/outcome/outcome").and_then(Value::as_str)
                            == Some("cancelled")
                }),
                "Stop claimed Pending without sending cancelled: {frames:#?}"
            );
            assert!(ops.iter().any(|op| op == "closed:c_race:Failed"), "{ops:?}");
        }
    }

    #[tokio::test]
    async fn unsendable_permission_answer_fails_transport_with_limit_without_stop() {
        let spy = Arc::new(SpyGate::default());
        let (rpc, _reader, _stdout) = test_rpc(16);
        let tracker = Mutex::new(GateTracker::new(Some(spy.clone()), rpc.clone()));

        let tool = json!({
            "toolCallId": "c_full",
            "name": "edit_file",
            "kind": "edit",
            "status": "in_progress",
            "locations": [{"path": "/repo/a.txt"}]
        });
        let mut filled = 0;
        for _ in 0..300 {
            if rpc
                .notify(
                    "filler",
                    Some(json!({"p": "0123456789abcdef0123456789abcdef"})),
                )
                .is_err()
            {
                break;
            }
            filled += 1;
        }
        assert!(
            filled > 0 && filled < 300,
            "expected full queue, filled={filled}"
        );

        {
            let mut gates = lock(&tracker);
            gates.on_auto_allow(&tool, RpcId::Num(42), acp::selected("once"));
        }

        let failure = tokio::time::timeout(std::time::Duration::from_millis(200), rpc.failure())
            .await
            .expect("unsendable permission answer must fail the transport without Stop");
        let error = minicode_harness::shared::driver::write_error(failure);
        assert!(
            matches!(
                &error,
                minicode_harness::api::HarnessError::LimitExceeded(limit)
                    if limit.name == "rpc_write_queue" && limit.limit == 256
            ),
            "expected rpc_write_queue LimitExceeded, got {error:?}"
        );
        assert!(
            rpc.is_closed(),
            "transport must close after unsendable answer"
        );
    }

    #[tokio::test(start_paused = true)]
    async fn answering_an_ended_connection_leaves_the_exit_as_the_reported_error() {
        let (rpc, _reader, _stdout) = test_rpc(64);
        rpc.close();

        let sent = respond_or_fail(&rpc, &RpcId::Num(7), acp::cancelled_outcome());

        assert!(matches!(sent, Err(HarnessError::Closed)), "{sent:?}");
        let failure = tokio::time::timeout(std::time::Duration::from_secs(1), rpc.failure()).await;
        assert!(
            failure.is_err(),
            "a write failure would hide agy's own exit error: {failure:?}"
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
