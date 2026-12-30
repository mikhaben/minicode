use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use serde_json::json;
use tokio::sync::watch;

use super::*;
use minicode_harness::api::{CallEnd, EditGate, EditReceipt, GateCall, HarnessSignal};
use minicode_harness::shared::jsonrpc::{RpcClient, RpcOptions};
use minicode_harness::shared::output_tail::Tail;
use minicode_platform::process::ExitInfo;
use minicode_protocol::sessions::RuntimeMode;

#[tokio::test(start_paused = true)]
async fn forced_exit_drains_two_slow_edits_past_five_seconds_before_settlement() {
    #[derive(Debug)]
    struct SlowGate {
        delay: Duration,
        ops: Mutex<Vec<String>>,
    }

    #[async_trait]
    impl EditGate for SlowGate {
        async fn before(&self, call: GateCall) {
            self.ops
                .lock()
                .unwrap()
                .push(format!("before:{}", call.call_id));
            tokio::time::sleep(self.delay).await;
        }

        async fn granted(&self, call_id: &str) {
            self.ops.lock().unwrap().push(format!("granted:{call_id}"));
        }

        async fn after(&self, call_id: &str, _receipts: Vec<EditReceipt>) {
            self.ops.lock().unwrap().push(format!("after:{call_id}"));
        }

        async fn closed(&self, call_id: &str, end: CallEnd) {
            self.ops
                .lock()
                .unwrap()
                .push(format!("closed:{call_id}:{end:?}"));
        }

        async fn receipts(&self, _receipts: Vec<EditReceipt>) {}
    }

    let gate = Arc::new(SlowGate {
        delay: Duration::from_secs(3),
        ops: Mutex::new(Vec::new()),
    });
    let (stdin_w, _stdin_r) = tokio::io::duplex(4096);
    let (_stdout_w, stdout_r) = tokio::io::duplex(4096);
    let (rpc, incoming) = RpcClient::start(
        stdin_w,
        stdout_r,
        RpcOptions {
            header: true,
            label: "drain-test",
            incoming_capacity: 16,
        },
    );
    let (exit_tx, exit_rx) = watch::channel(None);
    let mut core = Core::new(RuntimeMode::FullAccess, PathBuf::from("/work"));
    core.bind("agy_1".into(), None, None);
    let _ = core.take_outbox();
    let _seq = core.begin();
    core.update(
        &json!({
            "sessionId": "agy_1",
            "update": {
                "sessionUpdate": "agent_thought_chunk",
                "content": {"type": "text", "text": "Editing"}
            }
        }),
        1_000,
    );
    let _ = core.take_outbox();

    let shared = Arc::new(Shared {
        core: Mutex::new(core),
        gates: Mutex::new(GateTracker::new(Some(gate.clone()), rpc.clone())),
        rpc,
        wake: Notify::new(),
        progress: Notify::new(),
        stop: CancellationToken::new(),
        exit: exit_rx,
        last_output: Mutex::new(None),
        capabilities: Mutex::new(AgentCapabilities::default()),
        running: Mutex::new(Running {
            instructions: None,
            instructions_due: false,
            has_cli: false,
            auto_cli_hint_active: false,
        }),
        objectives: Mutex::new(Objectives::seeded(None)),
        commands: Mutex::new(HashMap::new()),
        last_commands: LastCommands::default(),
        images: ImageTracker::new(
            &EnvMap::default(),
            None,
            minicode_kernel::SessionId("s1".into()),
        ),
        configuring: Mutex::new(HashMap::new()),
        env: EnvMap::default(),
        app_dir: ".gemini/antigravity-cli",
        login: Login::ApiKey,
        poisoned: PoisonedConversations::default(),
    });

    {
        let mut gates = lock(&shared.gates);
        for (id, file) in [("c1", "/work/a.txt"), ("c2", "/work/b.txt")] {
            gates.on_tool_update(&json!({
                "sessionUpdate": "tool_call",
                "toolCallId": id,
                "name": "edit_file",
                "kind": "edit",
                "status": "in_progress",
                "locations": [{"path": file}]
            }));
            gates.on_tool_update(&json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": id,
                "name": "edit_file",
                "kind": "edit",
                "status": "completed",
                "locations": [{"path": file}],
                "content": [{"type": "diff", "path": file, "oldText": "old", "newText": "new"}]
            }));
        }
    }

    let mut codec = AcpCodec {
        failure: None,
        shared: Arc::clone(&shared),
        copy: None,
        incoming,
        incoming_open: false,
        exit: exit_tx,
    };
    codec.draining().await;
    let signals = codec
        .exited(
            ExitInfo {
                code: Some(137),
                signal: Some(9),
            },
            true,
            &Tail::default(),
        )
        .unwrap_or_default();
    if signals
        .iter()
        .any(|signal| matches!(signal, HarnessSignal::TurnSettled { .. }))
    {
        gate.ops.lock().unwrap().push("settled".to_owned());
    }

    let ops = gate.ops.lock().unwrap().clone();
    let after1 = ops
        .iter()
        .position(|op| op == "after:c1")
        .unwrap_or_else(|| panic!("after:c1 missing before settlement: {ops:?}"));
    let after2 = ops
        .iter()
        .position(|op| op == "after:c2")
        .unwrap_or_else(|| panic!("after:c2 missing before settlement: {ops:?}"));
    let settled = ops
        .iter()
        .position(|op| op == "settled")
        .unwrap_or_else(|| panic!("settled missing: {ops:?}"));
    assert!(
        after1 < settled && after2 < settled,
        "settlement ran before all queued receipts finished: {ops:?}"
    );
}
