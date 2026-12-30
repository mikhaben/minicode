use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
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

enum Job {
    Before {
        call: GateCall,
    },
    Allow {
        call_id: String,
        rpc: RpcId,
        answer: Value,
        granted: bool,
        replied: Arc<AtomicBool>,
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
    replied: Arc<AtomicBool>,
}

struct OpenCall {
    paths: Vec<String>,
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
            let replied = Arc::new(AtomicBool::new(false));
            call.pending_reply = Some(PendingReply {
                rpc: rpc.clone(),
                replied: Arc::clone(&replied),
            });
            let cancel = call.cancel.clone();
            self.enqueue(Job::Allow {
                call_id: call_id.to_owned(),
                rpc,
                answer,
                granted: false,
                replied,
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
        if self.open.contains_key(call_id) || self.finished.contains(call_id) {
            return;
        }
        let paths = edit_paths(tool);
        if !paths.is_empty() {
            self.ensure_open(call_id, paths);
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
        if let Some(call) = self.open.get_mut(&call_id) {
            let replied = Arc::new(AtomicBool::new(false));
            call.pending_reply = Some(PendingReply {
                rpc: rpc.clone(),
                replied: Arc::clone(&replied),
            });
            let cancel = call.cancel.clone();
            self.enqueue(Job::Allow {
                call_id,
                rpc,
                answer,
                granted: true,
                replied,
                cancel,
            });
            return Ok(());
        }
        self.rpc.respond(&rpc, answer).map_err(|_| ())
    }

    pub(super) fn cancel_open(&mut self) {
        let open = std::mem::take(&mut self.open);
        for (call_id, call) in open {
            self.finished.insert(call_id.clone());
            call.cancel.cancel();
            if let Some(pending) = call.pending_reply
                && !pending.replied.swap(true, Ordering::SeqCst)
            {
                let _ = self.rpc.respond(&pending.rpc, acp::cancelled_outcome());
            }
            self.enqueue(Job::Closed {
                call_id,
                end: CallEnd::Failed,
            });
        }
    }

    fn start_drain(&mut self) -> Option<oneshot::Receiver<()>> {
        self.cancel_open();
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
                replied,
                cancel,
            } => {
                if cancel.is_cancelled() {
                    continue;
                }
                if granted {
                    run(&*edits, GateOp::Granted(call_id)).await;
                }
                if !cancel.is_cancelled() && !replied.swap(true, Ordering::SeqCst) {
                    let _ = rpc.respond(&id, answer);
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
    use serde_json::json;

    use super::*;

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
