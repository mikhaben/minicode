use std::path::PathBuf;

use serde_json::{Value, json};
use tokio::time::Instant;

use super::*;
use minicode_harness::api::{HarnessEvent, HarnessSignal, InteractionReply, PermissionDecision};
use minicode_harness::shared::jsonrpc::{RpcError, RpcId};
use minicode_protocol::sessions::{RequestId, RuntimeMode};

fn ready_core(mode: RuntimeMode) -> (Core, u64) {
    let mut core = Core::new(mode, PathBuf::from("/work"));
    core.bind("51e56653-d939-475f-8c08-a0420be065e0".into(), None, None);
    let _ = core.take_outbox();
    let seq = core.begin();
    (core, seq)
}

fn update(core: &mut Core, body: Value) {
    core.update(
        &json!({
            "sessionId": "51e56653-d939-475f-8c08-a0420be065e0",
            "update": body,
        }),
        1_000,
    );
}

fn events(signals: &[HarnessSignal]) -> Vec<&HarnessEvent> {
    signals
        .iter()
        .filter_map(|signal| match signal {
            HarnessSignal::Event(event) => Some(event),
            _ => None,
        })
        .collect()
}

fn invoke_call(id: &str, status: &str, session_update: &str) -> Value {
    json!({
        "sessionUpdate": session_update,
        "toolCallId": id,
        "name": "invoke_subagent",
        "args": {
            "Prompt": "Read a.txt and answer with its first line.",
            "Role": "File Reader",
            "TypeName": "research"
        },
        "status": status,
        "kind": "other",
        "title": "Run invoke_subagent",
        "rawInput": {
            "Prompt": "Read a.txt and answer with its first line.",
            "Role": "File Reader",
            "TypeName": "research"
        }
    })
}

#[test]
fn invoke_subagent_renders_as_running_agent_card_until_turn_completes() {
    let (mut core, seq) = ready_core(RuntimeMode::FullAccess);
    update(
        &mut core,
        invoke_call("call_sub_1", "in_progress", "tool_call"),
    );
    let started = core.take_outbox();
    assert!(
        events(&started).iter().any(|event| matches!(
            event,
            HarnessEvent::ToolStarted {
                call_id,
                title,
                kind,
                status,
                ..
            } if call_id == "call_sub_1"
                && title == "File Reader"
                && kind.as_deref() == Some("agent")
                && status.as_deref() == Some("in_progress")
        )),
        "{started:#?}"
    );
    assert!(
        events(&started).iter().any(|event| matches!(
            event,
            HarnessEvent::AgentPrompt { call_id, prompt }
                if call_id == "call_sub_1" && prompt == "Read a.txt and answer with its first line."
        )),
        "{started:#?}"
    );

    update(
        &mut core,
        invoke_call("call_sub_1", "completed", "tool_call_update"),
    );
    let immediate = core.take_outbox();
    assert!(
        !events(&immediate).iter().any(|event| matches!(
            event,
            HarnessEvent::ToolUpdated {
                call_id,
                status: Some(status),
                ..
            } if call_id == "call_sub_1" && status == "completed"
        )),
        "immediate completed update only means subagent started: {immediate:#?}"
    );

    let _ = core.prompt_done(seq, Ok(json!({"stopReason": "end_turn"})), 2_000);
    let finished = core.take_outbox();
    let updated_pos = finished
        .iter()
        .position(|signal| {
            matches!(
                signal,
                HarnessSignal::Event(HarnessEvent::ToolUpdated {
                    call_id,
                    status: Some(status),
                    ..
                }) if call_id == "call_sub_1" && status == "completed"
            )
        })
        .unwrap_or_else(|| panic!("subagent not completed at turn end: {finished:#?}"));
    let settled_pos = finished
        .iter()
        .position(|signal| matches!(signal, HarnessSignal::TurnSettled { .. }))
        .expect("settled");
    assert!(updated_pos < settled_pos);
}

#[test]
fn invoke_subagent_settles_failed_immediately_and_settles_on_cancel_failure_and_exit() {
    let (mut core, seq) = ready_core(RuntimeMode::FullAccess);
    update(
        &mut core,
        invoke_call("call_fail", "in_progress", "tool_call"),
    );
    let _ = core.take_outbox();
    update(
        &mut core,
        invoke_call("call_fail", "failed", "tool_call_update"),
    );
    let failed_now = core.take_outbox();
    assert!(
        events(&failed_now).iter().any(|event| matches!(
            event,
            HarnessEvent::ToolUpdated {
                call_id,
                status: Some(status),
                ..
            } if call_id == "call_fail" && status == "failed"
        )),
        "{failed_now:#?}"
    );
    let _ = core.prompt_done(seq, Ok(json!({"stopReason": "end_turn"})), 2_000);
    let after_end = core.take_outbox();
    assert!(
        !events(&after_end).iter().any(|event| matches!(
            event,
            HarnessEvent::ToolUpdated { call_id, .. } if call_id == "call_fail"
        )),
        "already-failed subagent must not settle again: {after_end:#?}"
    );

    let (mut cancel_core, cancel_seq) = ready_core(RuntimeMode::FullAccess);
    update(
        &mut cancel_core,
        invoke_call("call_stop", "in_progress", "tool_call"),
    );
    let _ = cancel_core.take_outbox();
    let _ = cancel_core.cancel(Instant::now());
    let _ = cancel_core.prompt_done(cancel_seq, Ok(json!({"stopReason": "cancelled"})), 2_000);
    let cancelled = cancel_core.take_outbox();
    assert!(
        events(&cancelled).iter().any(|event| matches!(
            event,
            HarnessEvent::ToolUpdated {
                call_id,
                status: Some(status),
                ..
            } if call_id == "call_stop" && status == "cancelled"
        )),
        "{cancelled:#?}"
    );

    let (mut err_core, err_seq) = ready_core(RuntimeMode::FullAccess);
    update(
        &mut err_core,
        invoke_call("call_err", "in_progress", "tool_call"),
    );
    let _ = err_core.take_outbox();
    let _ = err_core.prompt_done(
        err_seq,
        Err(RpcError::Remote {
            method: "session/prompt".into(),
            code: Some(-32000),
            message: "boom".into(),
            data: None,
        }),
        2_000,
    );
    let errored = err_core.take_outbox();
    assert!(
        events(&errored).iter().any(|event| matches!(
            event,
            HarnessEvent::ToolUpdated {
                call_id,
                status: Some(status),
                ..
            } if call_id == "call_err" && status == "failed"
        )),
        "{errored:#?}"
    );

    let (mut exit_core, _) = ready_core(RuntimeMode::FullAccess);
    update(
        &mut exit_core,
        invoke_call("call_exit", "in_progress", "tool_call"),
    );
    let _ = exit_core.take_outbox();
    exit_core.exited(TurnOutcome::failed("process ended".into()));
    let exited = exit_core.take_outbox();
    assert!(
        events(&exited).iter().any(|event| matches!(
            event,
            HarnessEvent::ToolUpdated {
                call_id,
                status: Some(status),
                ..
            } if call_id == "call_exit" && status == "failed"
        )),
        "{exited:#?}"
    );
}

#[test]
fn child_prefixed_frames_stay_out_of_parent_rows_while_permissions_stay_answerable() {
    let (mut core, _) = ready_core(RuntimeMode::Supervised);
    let child_id = "af41bb6c-c675-4bd8-96e3-6e485b54fc36:call_1";
    update(
        &mut core,
        json!({
            "sessionUpdate": "tool_call",
            "toolCallId": child_id,
            "name": "read_file",
            "status": "in_progress",
            "kind": "read",
            "title": "File a.txt",
            "locations": [{"path": "/work/a.txt"}]
        }),
    );
    update(
        &mut core,
        json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": child_id,
            "name": "read_file",
            "status": "completed",
            "kind": "read",
            "title": "File a.txt"
        }),
    );
    let seen = core.take_outbox();
    assert!(
        events(&seen).iter().all(|event| !matches!(
            event,
            HarnessEvent::ToolStarted { .. } | HarnessEvent::ToolUpdated { .. }
        )),
        "child-prefixed tool frames leaked into parent rows: {seen:#?}"
    );

    let child_perm_id = "af41bb6c-c675-4bd8-96e3-6e485b54fc36:call_2";
    let reply = core.permission(
        RpcId::Num(7),
        &json!({
            "sessionId": "51e56653-d939-475f-8c08-a0420be065e0",
            "toolCall": {
                "toolCallId": child_perm_id,
                "title": "Run check",
                "kind": "execute"
            },
            "options": [
                {"optionId": "allow", "name": "Allow", "kind": "allow_once"},
                {"optionId": "deny", "name": "Deny", "kind": "reject_once"}
            ]
        }),
    );
    assert_eq!(reply, PermissionReply::Asked);
    let asked = core.take_outbox();
    let request_id: RequestId = events(&asked)
        .into_iter()
        .find_map(|event| match event {
            HarnessEvent::ApprovalRequested { request_id, .. } => Some(request_id.clone()),
            _ => None,
        })
        .expect("child approval requested");
    let (rpc, answer) = core
        .reply(
            &request_id,
            &InteractionReply::Approval(PermissionDecision::Allow),
        )
        .expect("answer child permission");
    assert_eq!(rpc, RpcId::Num(7));
    assert_eq!(answer, acp::selected("allow"));
}
