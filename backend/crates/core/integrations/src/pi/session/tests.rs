use std::sync::Arc;

use minicode_harness::shared::line_client::RPC_WRITE_QUEUE;
use minicode_kernel::LimitExceeded;
use tokio::io::{AsyncBufReadExt, BufReader};

use super::*;

#[tokio::test]
async fn a_full_write_queue_fails_the_process_with_the_limit() {
    let (stdin, _reader) = tokio::io::duplex(16);
    let rpc = PiRpc::start(stdin);
    let lines = (0..=RPC_WRITE_QUEUE)
        .map(|n| json!({"type": "extension_ui_response", "id": n, "confirmed": false}));
    assert_eq!(
        write_all(&rpc, lines),
        Err(HarnessError::LimitExceeded(LimitExceeded {
            name: "rpc_write_queue",
            limit: RPC_WRITE_QUEUE as u64,
            actual: RPC_WRITE_QUEUE as u64 + 1,
        })),
        "a Pi that stopped reading stdin fails with the write-queue limit, not a protocol error"
    );
}

#[tokio::test]
async fn idle_stop_requires_the_subagent_tools_terminal_receipt() {
    for failed in [Some(false), Some(true), None] {
        let (stdin, reader) = tokio::io::duplex(4096);
        let rpc = PiRpc::start(stdin);
        let request_rpc = rpc.clone();
        let core = Arc::new(Mutex::new(Core::new()));
        let request_core = core.clone();
        let request = tokio::spawn(async move {
            stop_background_runs(&request_rpc, &request_core, &["run-1".to_owned()]).await
        });

        let mut line = String::new();
        BufReader::new(reader).read_line(&mut line).await.unwrap();
        let command: Value = serde_json::from_str(line.trim()).unwrap();
        assert_eq!(
            command.get("type").and_then(Value::as_str),
            Some("prompt"),
            "Pi's RPC has no background-stop command, so idle Stop goes through pi-subagents' slash command"
        );
        assert_eq!(
            command.get("message").and_then(Value::as_str),
            Some("/subagents-stop run-1")
        );
        let mut fx = Effects::default();
        lock(&core).frame(
            &json!({"type": "message_start", "message": {"role": "custom",
                "customType": "subagent-slash-result", "content": "Stopping", "details": {
                    "requestId": "slash-1", "result": {"content": [], "details": {
                        "mode": "single", "results": [{"exitCode": 0,
                            "progress": {"status": "running"}}]}}}}}),
            &mut fx,
        );
        if let Some(failed) = failed {
            lock(&core).frame(
                &json!({"type": "message_start", "message": {"role": "custom",
                    "customType": "subagent-slash-result", "content": "Stopped", "details": {
                        "requestId": "slash-1", "result": {
                            "content": [{"type": "text", "text": if failed {
                                "Async run was not found"
                            } else {
                                "Stop requested for async run run-1."
                            }}],
                            "isError": failed, "details": {"mode": "management", "results": []}}}}}),
                &mut fx,
            );
        }
        let id = command.get("id").and_then(Value::as_str).unwrap();
        assert!(
            rpc.route(json!({"type": "response", "id": id, "command": "prompt",
                "success": true, "data": {"disposition": "handled"}}))
                .is_none()
        );
        let outcome = request.await.unwrap();
        match failed {
            Some(true) => assert!(matches!(outcome, Err(HarnessError::Protocol { message })
                    if message == "Async run was not found")),
            Some(false) => assert_eq!(outcome, Ok(())),
            None => assert!(matches!(outcome, Err(HarnessError::Protocol { message })
                    if message.contains("no terminal stop receipt"))),
        }
    }
}
