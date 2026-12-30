use std::path::PathBuf;

use serde_json::{Value, json};
use tokio::time::Instant;

use super::*;
use minicode_harness::api::{HarnessEvent, HarnessSignal, TurnOutcome};
use minicode_protocol::sessions::{PreviewKind, RuntimeMode};

const SESSION: &str = "51e56653-d939-475f-8c08-a0420be065e0";

fn ready_core() -> (Core, u64) {
    let mut core = Core::new(RuntimeMode::FullAccess, PathBuf::from("/work"));
    core.bind(SESSION.into(), None, None);
    let _ = core.take_outbox();
    let seq = core.begin();
    (core, seq)
}

fn update(core: &mut Core, body: Value) {
    core.update(&json!({"sessionId": SESSION, "update": body}), 1_000);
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

#[test]
fn manage_task_schedule_mcp_and_capitalized_args_get_honest_kinds_titles_and_previews() {
    let (mut core, _) = ready_core();
    let task_id = format!("{SESSION}/task-264");
    for (call_id, action, expected_title) in [
        ("c_list", "list", "List tasks"),
        ("c_status", "status", "Check task-264"),
        ("c_kill", "kill", "Stop task-264"),
        ("c_input", "send_input", "Send input to task-264"),
    ] {
        update(
            &mut core,
            json!({
                "sessionUpdate": "tool_call",
                "toolCallId": call_id,
                "name": "manage_task",
                "title": "Run manage_task",
                "kind": "other",
                "status": "in_progress",
                "rawInput": { "Action": action, "TaskId": task_id }
            }),
        );
        let out = core.take_outbox();
        assert!(
            events(&out).iter().any(|event| matches!(
                event,
                HarnessEvent::ToolStarted {
                    call_id: id,
                    title,
                    kind,
                    preview,
                    ..
                } if id == call_id
                    && title == expected_title
                    && kind.as_deref() == Some("execute")
                    && preview.is_none()
            )),
            "manage_task({action}): {out:#?}"
        );
    }

    update(
        &mut core,
        json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "c_wait",
            "name": "schedule",
            "title": "Run schedule",
            "kind": "other",
            "status": "in_progress",
            "rawInput": { "DurationSeconds": 15, "Prompt": "check/status" }
        }),
    );
    let wait_out = core.take_outbox();
    assert!(
        events(&wait_out).iter().any(|event| matches!(
            event,
            HarnessEvent::ToolStarted {
                call_id,
                title,
                kind,
                preview,
                ..
            } if call_id == "c_wait"
                && title == "Wait 15s"
                && kind.as_deref() == Some("wait")
                && preview.is_none()
        )),
        "{wait_out:#?}"
    );

    update(
        &mut core,
        json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "c_cron",
            "name": "schedule",
            "title": "Run schedule",
            "kind": "other",
            "status": "in_progress",
            "rawInput": { "CronExpression": "*/5 * * * *", "Prompt": "poll" }
        }),
    );
    let cron_out = core.take_outbox();
    assert!(
        events(&cron_out).iter().any(|event| matches!(
            event,
            HarnessEvent::ToolStarted {
                call_id,
                title,
                kind,
                preview,
                ..
            } if call_id == "c_cron"
                && title == "Schedule */5 * * * *"
                && kind.as_deref() == Some("schedule")
                && preview.is_none()
        )),
        "{cron_out:#?}"
    );

    update(
        &mut core,
        json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "c_mcp1",
            "name": "call_mcp_tool",
            "title": "Run call_mcp_tool",
            "kind": "other",
            "status": "in_progress",
            "rawInput": { "ServerName": "docs", "ToolName": "search_api" }
        }),
    );
    let mcp1 = core.take_outbox();
    assert!(
        events(&mcp1).iter().any(|event| matches!(
            event,
            HarnessEvent::ToolStarted {
                call_id,
                title,
                kind,
                ..
            } if call_id == "c_mcp1"
                && title == "docs:search_api"
                && kind.as_deref() == Some("mcp")
        )),
        "{mcp1:#?}"
    );

    update(
        &mut core,
        json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "c_mcp2",
            "title": "Run mcp_github_list_issues",
            "kind": "other",
            "status": "in_progress",
            "rawInput": {}
        }),
    );
    let mcp2 = core.take_outbox();
    assert!(
        events(&mcp2).iter().any(|event| matches!(
            event,
            HarnessEvent::ToolStarted {
                call_id,
                title,
                kind,
                ..
            } if call_id == "c_mcp2"
                && title == "github:list_issues"
                && kind.as_deref() == Some("mcp")
        )),
        "{mcp2:#?}"
    );

    update(
        &mut core,
        json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "c_cmd",
            "name": "run_command",
            "title": "Run run_command",
            "kind": "execute",
            "status": "in_progress",
            "rawInput": { "CommandLine": "cargo test -p foo", "toolSummary": "Unit tests" }
        }),
    );
    let cmd = core.take_outbox();
    assert!(
        events(&cmd).iter().any(|event| matches!(
            event,
            HarnessEvent::ToolStarted {
                call_id,
                title,
                preview: Some(preview),
                ..
            } if call_id == "c_cmd"
                && title == "Unit tests"
                && preview.kind == PreviewKind::Shell
                && preview.command.as_deref() == Some("cargo test -p foo")
        )),
        "{cmd:#?}"
    );
}

#[test]
fn open_non_daemon_tools_settle_at_turn_end_while_late_updates_still_correct_them() {
    let (mut core, seq) = ready_core();
    update(
        &mut core,
        json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call_lldb",
            "title": "lldb -b -o run",
            "kind": "execute",
            "status": "in_progress",
            "rawInput": { "CommandLine": "lldb -b -o run" }
        }),
    );
    let _ = core.take_outbox();

    let _ = core.prompt_done(seq, Ok(json!({"stopReason": "end_turn"})), 2_000);
    let end = core.take_outbox();
    let updated_pos = end
        .iter()
        .position(|signal| {
            matches!(
                signal,
                HarnessSignal::Event(HarnessEvent::ToolUpdated {
                    call_id,
                    status: Some(status),
                    ..
                }) if call_id == "call_lldb" && status == "completed"
            )
        })
        .unwrap_or_else(|| panic!("open tool row was not settled on end_turn: {end:#?}"));
    let settled_pos = end
        .iter()
        .position(|signal| matches!(signal, HarnessSignal::TurnSettled { .. }))
        .expect("settled");
    assert!(updated_pos < settled_pos);

    update(
        &mut core,
        json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call_lldb",
            "status": "failed",
            "content": [{"type": "content", "content": {"type": "text", "text": "exited 1"}}]
        }),
    );
    let late = core.take_outbox();
    assert!(
        events(&late).iter().any(|event| matches!(
            event,
            HarnessEvent::ToolUpdated {
                call_id,
                status: Some(status),
                detail: Some(detail),
                ..
            } if call_id == "call_lldb" && status == "failed" && detail == "exited 1"
        )),
        "late failure did not correct provisionally settled row: {late:#?}"
    );
}

#[test]
fn backgrounded_command_sets_background_and_settles_with_turn() {
    let (mut core, seq) = ready_core();
    let bg_text = format!(
        "Tool is running as a background task with task id: {SESSION}/task-12\nTask logs are available at: file:///tmp/task-12.log"
    );
    update(
        &mut core,
        json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call_bg",
            "title": "cargo build",
            "kind": "execute",
            "status": "in_progress",
            "rawInput": { "CommandLine": "cargo build", "WaitMsBeforeAsync": 500 }
        }),
    );
    let _ = core.take_outbox();

    update(
        &mut core,
        json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call_bg",
            "status": "completed",
            "content": [{"type": "content", "content": {"type": "text", "text": bg_text}}]
        }),
    );
    let promoted = core.take_outbox();
    assert!(
        events(&promoted).iter().any(|event| matches!(
            event,
            HarnessEvent::ToolStarted {
                call_id,
                background: true,
                status: Some(status),
                ..
            } if call_id == "call_bg" && status == "in_progress"
        )),
        "backgrounded command was not promoted with background=true: {promoted:#?}"
    );
    assert!(
        !events(&promoted).iter().any(|event| matches!(
            event,
            HarnessEvent::ToolUpdated {
                call_id,
                status: Some(status),
                ..
            } if call_id == "call_bg" && status == "completed"
        )),
        "backgrounded command should not finish while still running: {promoted:#?}"
    );

    let _ = core.cancel(Instant::now());
    let _ = core.prompt_done(seq, Ok(json!({"stopReason": "cancelled"})), 2_000);
    let cancelled = core.take_outbox();
    assert!(
        events(&cancelled).iter().any(|event| matches!(
            event,
            HarnessEvent::ToolUpdated {
                call_id,
                status: Some(status),
                ..
            } if call_id == "call_bg" && status == "cancelled"
        )),
        "{cancelled:#?}"
    );
}

#[test]
fn running_daemon_sets_background_tracks_like_claude_and_codex_and_never_marks_completed_while_running()
 {
    let (mut core, seq) = ready_core();
    let task_id = format!("{SESSION}/task-504");
    update(
        &mut core,
        json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call_daemon",
            "title": "python3 -m http.server 8742",
            "kind": "execute",
            "status": "in_progress",
            "rawInput": {
                "CommandLine": "python3 -m http.server 8742",
                "IsDaemon": true,
                "WaitMsBeforeAsync": 1500
            }
        }),
    );
    let started = core.take_outbox();
    assert!(
        events(&started).iter().any(|event| matches!(
            event,
            HarnessEvent::ToolStarted {
                call_id,
                background: true,
                status: Some(status),
                ..
            } if call_id == "call_daemon" && status == "in_progress"
        )),
        "{started:#?}"
    );

    update(
        &mut core,
        json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call_daemon",
            "status": "completed",
            "content": [{"type": "content", "content": {"type": "text", "text": format!("Tool is running as a background task with task id: {task_id}")}}]
        }),
    );
    let launched = core.take_outbox();
    assert!(
        !events(&launched).iter().any(|event| matches!(
            event,
            HarnessEvent::ToolUpdated {
                call_id,
                status: Some(status),
                ..
            } if call_id == "call_daemon" && status == "completed"
        )),
        "daemon must not be marked completed while running: {launched:#?}"
    );

    let _ = core.prompt_done(seq, Ok(json!({"stopReason": "end_turn"})), 2_000);
    let idle = core.take_outbox();
    assert!(
        !events(&idle).iter().any(|event| matches!(
            event,
            HarnessEvent::ToolUpdated {
                call_id,
                status: Some(status),
                ..
            } if call_id == "call_daemon" && status == "completed"
        )),
        "daemon must not be marked completed at turn end: {idle:#?}"
    );
    assert!(
        !events(&idle)
            .iter()
            .any(|event| matches!(event, HarnessEvent::BackgroundUpdated { .. })),
        "running daemon must not emit BackgroundUpdated: {idle:#?}"
    );
    assert!(
        idle.iter().any(|signal| matches!(
            signal,
            HarnessSignal::ExecutionState { running, agents, known: true }
                if running == &[task_id.clone()] && agents.is_empty()
        )),
        "running daemon must report ExecutionState: {idle:#?}"
    );

    let seq2 = core.begin();
    update(
        &mut core,
        json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call_kill",
            "name": "manage_task",
            "title": "Run manage_task",
            "kind": "other",
            "status": "completed",
            "rawInput": { "Action": "kill", "TaskId": task_id }
        }),
    );
    let _ = core.prompt_done(seq2, Ok(json!({"stopReason": "end_turn"})), 3_000);
    let after_kill = core.take_outbox();
    assert!(
        events(&after_kill).iter().any(|event| matches!(
            event,
            HarnessEvent::ToolUpdated {
                call_id,
                status: Some(status),
                ..
            } if call_id == "call_daemon" && status == "cancelled"
        )),
        "killed daemon must settle as cancelled: {after_kill:#?}"
    );
    assert!(
        !events(&after_kill)
            .iter()
            .any(|event| matches!(event, HarnessEvent::BackgroundUpdated { .. })),
        "{after_kill:#?}"
    );
    assert!(
        after_kill.iter().any(|signal| matches!(
            signal,
            HarnessSignal::ExecutionState { running, agents, known: true }
                if running.is_empty() && agents.is_empty()
        )),
        "{after_kill:#?}"
    );

    let (mut exit_core, exit_seq) = ready_core();
    update(
        &mut exit_core,
        json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call_daemon_2",
            "title": "npm run dev",
            "kind": "execute",
            "status": "in_progress",
            "rawInput": { "CommandLine": "npm run dev", "IsDaemon": true }
        }),
    );
    let _ = exit_core.prompt_done(exit_seq, Ok(json!({"stopReason": "end_turn"})), 2_000);
    let _ = exit_core.take_outbox();
    exit_core.exited(TurnOutcome::Completed);
    let after_exit = exit_core.take_outbox();
    assert!(
        events(&after_exit).iter().any(|event| matches!(
            event,
            HarnessEvent::ToolUpdated {
                call_id,
                status: Some(status),
                ..
            } if call_id == "call_daemon_2" && status == "cancelled"
        )),
        "process exit must settle running daemon as cancelled: {after_exit:#?}"
    );
    assert!(
        !events(&after_exit)
            .iter()
            .any(|event| matches!(event, HarnessEvent::BackgroundUpdated { .. })),
        "{after_exit:#?}"
    );
}

#[test]
fn late_in_progress_update_preserves_detail_without_reopening_settled_foreground_call() {
    let (mut core, seq) = ready_core();
    update(
        &mut core,
        json!({
            "sessionUpdate": "tool_call",
            "toolCallId": "call_late",
            "title": "cargo check",
            "kind": "execute",
            "status": "in_progress",
            "rawInput": { "CommandLine": "cargo check" }
        }),
    );
    let _ = core.take_outbox();
    let _ = core.prompt_done(seq, Ok(json!({"stopReason": "end_turn"})), 2_000);
    let _ = core.take_outbox();

    update(
        &mut core,
        json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call_late",
            "status": "in_progress",
            "content": [{"type": "content", "content": {"type": "text", "text": "still compiling"}}]
        }),
    );
    let late_progress = core.take_outbox();
    assert!(
        events(&late_progress).iter().any(|event| matches!(
            event,
            HarnessEvent::ToolUpdated {
                call_id,
                status: None,
                detail: Some(detail),
                ..
            } if call_id == "call_late" && detail == "still compiling"
        )),
        "late in_progress must preserve detail without reopening status: {late_progress:#?}"
    );
    assert!(
        !events(&late_progress).iter().any(|event| matches!(
            event,
            HarnessEvent::ToolUpdated {
                status: Some(_),
                ..
            }
        )),
        "settled call must not get a non-terminal status update: {late_progress:#?}"
    );

    update(
        &mut core,
        json!({
            "sessionUpdate": "tool_call_update",
            "toolCallId": "call_late",
            "status": "failed",
            "content": [{"type": "content", "content": {"type": "text", "text": "exited 1"}}]
        }),
    );
    let late_fail = core.take_outbox();
    assert!(
        events(&late_fail).iter().any(|event| matches!(
            event,
            HarnessEvent::ToolUpdated {
                call_id,
                status: Some(status),
                detail: Some(detail),
                ..
            } if call_id == "call_late" && status == "failed" && detail == "exited 1"
        )),
        "late terminal correction must still update status: {late_fail:#?}"
    );
}
