use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::json;
use tokio::time::Instant;

use super::*;

#[path = "core_compact_tests.rs"]
mod compact;
#[path = "core_review_tests.rs"]
mod review;
use minicode_harness::api::{InteractionReply, QuestionDecision, UserQuestionReply};
use minicode_protocol::sessions::{TaskStatus, UserQuestion};

const NOW: i64 = 1_000_000;

fn bound(mode: RuntimeMode) -> Core {
    bound_in(mode, Path::new("/nonexistent-workspace"))
}

fn bound_in(mode: RuntimeMode, workspace: &Path) -> Core {
    let mut core = Core::new(mode, workspace.to_path_buf());
    core.bind("s1".into(), Some("gemini".into()), None);
    core.take_outbox();
    core
}

fn update(kind: &str, body: Value) -> Value {
    let mut update = body;
    update["sessionUpdate"] = Value::from(kind);
    json!({"sessionId": "s1", "update": update})
}

fn text(kind: &str, text: &str) -> Value {
    update(kind, json!({"content": {"type": "text", "text": text}}))
}

fn events(core: &mut Core) -> Vec<HarnessSignal> {
    core.take_outbox()
}

fn settled(signals: &[HarnessSignal]) -> Vec<&TurnOutcome> {
    signals
        .iter()
        .filter_map(|signal| match signal {
            HarnessSignal::TurnSettled { outcome } => Some(outcome),
            _ => None,
        })
        .collect()
}

#[test]
fn bound_is_the_first_signal_and_a_lost_resume_leaves_a_notice() {
    let mut core = Core::new(RuntimeMode::Supervised, PathBuf::from("/w"));
    core.push(HarnessSignal::Event(HarnessEvent::ContextUnknown));
    core.bind("s2".into(), None, Some("new conversation".into()));
    let out = events(&mut core);
    assert!(matches!(&out[0], HarnessSignal::Bound { resume, .. } if resume.0 == "s2"));
    assert!(out.iter().any(|signal| matches!(
        signal,
        HarnessSignal::Event(HarnessEvent::Error {
            continues: true,
            ..
        })
    )));
}

#[test]
fn streamed_text_and_thoughts_alternate_with_completions_and_the_turn_settles_once() {
    let mut core = bound(RuntimeMode::Supervised);
    let seq = core.begin();
    assert_eq!(core.state(seq), TurnState::Waiting);
    core.update(&text("agent_thought_chunk", "Thinking"), NOW);
    assert_eq!(core.state(seq), TurnState::Acked);
    core.update(&text("agent_message_chunk", "Hello"), NOW);
    core.update(&text("agent_message_chunk", ", world"), NOW);
    core.prompt_done(seq, Ok(json!({"stopReason": "end_turn"})), NOW);
    core.prompt_done(seq, Ok(json!({"stopReason": "end_turn"})), NOW);
    let out = events(&mut core);
    let kinds: Vec<_> = out
        .iter()
        .map(|signal| match signal {
            HarnessSignal::Event(HarnessEvent::ReasoningDelta { .. }) => "reasoning",
            HarnessSignal::Event(HarnessEvent::ReasoningCompleted) => "reasoning_done",
            HarnessSignal::Event(HarnessEvent::MessageDelta { .. }) => "message",
            HarnessSignal::Event(HarnessEvent::MessageCompleted) => "message_done",
            HarnessSignal::TurnSettled { .. } => "settled",
            HarnessSignal::ExecutionState { known: true, .. } => "idle",
            _ => "other",
        })
        .collect();
    assert_eq!(
        kinds,
        [
            "reasoning",
            "reasoning_done",
            "message",
            "message",
            "message_done",
            "settled",
            "idle"
        ]
    );
    assert_eq!(settled(&out), [&TurnOutcome::Completed]);
    assert!(!core.busy());
}

#[test]
fn updates_for_another_session_or_outside_a_turn_emit_nothing() {
    let mut core = bound(RuntimeMode::Supervised);
    core.update(&text("agent_message_chunk", "stray"), NOW);
    let seq = core.begin();
    let mut foreign = text("agent_message_chunk", "foreign");
    foreign["sessionId"] = Value::from("other");
    core.update(&foreign, NOW);
    assert_eq!(core.state(seq), TurnState::Waiting);
    assert!(events(&mut core).is_empty());
}

#[test]
fn a_prompt_refused_before_any_update_is_a_rejection_without_a_settled_turn() {
    let mut core = bound(RuntimeMode::Supervised);
    let seq = core.begin();
    let refused = RpcError::Remote {
        method: "session/prompt".into(),
        code: Some(acp::AUTH_REQUIRED),
        message: "Authentication required".into(),
        data: None,
    };
    core.prompt_done(seq, Err(refused), NOW);
    assert!(matches!(
        core.state(seq),
        TurnState::Refused(HarnessError::NotAuthenticated { .. })
    ));
    assert!(settled(&events(&mut core)).is_empty());
    assert!(!core.busy());
}

#[test]
fn a_process_that_dies_before_acknowledging_settles_nothing_and_admission_sees_it_gone() {
    let mut core = bound(RuntimeMode::Supervised);
    let seq = core.begin();
    core.exited(TurnOutcome::Cancelled);
    assert_eq!(core.state(seq), TurnState::Gone);
    assert!(settled(&events(&mut core)).is_empty());
}

#[test]
fn death_after_acknowledgement_fails_the_turn() {
    let mut core = bound(RuntimeMode::Supervised);
    let seq = core.begin();
    core.update(&text("agent_message_chunk", "partial"), NOW);
    let failed = TurnOutcome::Failed {
        message: "agy exited".into(),
        auth_required: false,
        unavailable: None,
    };
    core.exited(failed.clone());
    assert_eq!(settled(&events(&mut core)), [&failed]);
    assert_eq!(core.state(seq), TurnState::Acked);
}

fn permission(core: &mut Core, kind: &str) -> PermissionReply {
    tool_permission(
        core,
        json!({"toolCallId": "call-1", "title": "Run git status", "kind": kind}),
    )
}

fn tool_permission(core: &mut Core, tool: Value) -> PermissionReply {
    core.permission(
        RpcId::Num(7),
        &json!({
            "sessionId": "s1",
            "toolCall": tool,
            "options": [
                {"optionId": "yes", "name": "Allow", "kind": "allow_once"},
                {"optionId": "always", "name": "Always allow", "kind": "allow_always"},
                {"optionId": "no", "name": "Deny", "kind": "reject_once"}
            ]
        }),
    )
}

#[test]
fn supervised_asks_and_the_answer_selects_the_matching_option() {
    let mut core = bound(RuntimeMode::Supervised);
    core.begin();
    assert_eq!(permission(&mut core, "execute"), PermissionReply::Asked);
    let asked = events(&mut core);
    let request_id = asked
        .iter()
        .find_map(|signal| match signal {
            HarnessSignal::Event(HarnessEvent::ApprovalRequested {
                request_id,
                call_id,
                ..
            }) => {
                assert_eq!(call_id.as_deref(), Some("call-1"));
                Some(request_id.clone())
            }
            _ => None,
        })
        .expect("approval requested");
    let (rpc, answer) = core
        .reply(
            &request_id,
            &InteractionReply::Approval(PermissionDecision::Deny { message: None }),
        )
        .expect("answer");
    assert_eq!(rpc, RpcId::Num(7));
    assert_eq!(answer, acp::selected("no"));
    assert!(
        core.reply(
            &request_id,
            &InteractionReply::Approval(PermissionDecision::Allow)
        )
        .is_err()
    );
}

#[test]
fn access_modes_answer_without_asking_only_what_they_allow() {
    let workspace = tempfile::tempdir().expect("workspace");
    let root = workspace.path();
    let inside = |name: &str| root.join(name).to_string_lossy().into_owned();
    let mut edits = bound_in(RuntimeMode::AutoAcceptEdits, root);
    edits.begin();
    assert_eq!(
        tool_permission(
            &mut edits,
            json!({"toolCallId": "e1", "title": "Edit", "kind": "edit", "locations": [{"path": inside("a.rs")}]})
        ),
        PermissionReply::Answer(acp::selected("yes"))
    );
    assert_eq!(
        tool_permission(
            &mut edits,
            json!({"toolCallId": "e2", "title": "Move", "kind": "move", "rawInput": {"source": inside("a.rs"), "destination": inside("src/b.rs")}})
        ),
        PermissionReply::Answer(acp::selected("yes"))
    );
    for outside in [
        json!({"toolCallId": "e3", "title": "Edit", "kind": "edit", "locations": [{"path": "/etc/hosts"}]}),
        json!({"toolCallId": "e4", "title": "Edit", "kind": "edit"}),
        json!({"toolCallId": "e5", "title": "Edit", "kind": "edit", "locations": [{"path": "a.rs"}]}),
        json!({"toolCallId": "e6", "title": "Edit", "kind": "edit", "locations": [{"path": inside("../escape.rs")}]}),
        json!({"toolCallId": "e7", "title": "Move", "kind": "move", "locations": [{"path": inside("a.rs")}]}),
        json!({"toolCallId": "e8", "title": "Move", "kind": "move", "rawInput": {"source": inside("a.rs"), "destination": "/tmp/b.rs"}}),
        json!({"toolCallId": "e9", "title": "Edit", "kind": "edit", "locations": [{"path": inside("a.rs")}], "content": [{"type": "diff", "path": "/etc/hosts", "newText": "x"}]}),
    ] {
        assert_eq!(
            tool_permission(&mut edits, outside.clone()),
            PermissionReply::Asked,
            "{outside}"
        );
    }
    assert_eq!(permission(&mut edits, "execute"), PermissionReply::Asked);
    let elsewhere = workspace.path().with_extension("elsewhere");
    std::os::unix::fs::symlink(elsewhere.join("created.rs"), root.join("link.rs"))
        .expect("dangling link");
    assert_eq!(
        tool_permission(
            &mut edits,
            json!({"toolCallId": "e10", "title": "Edit", "kind": "edit", "locations": [{"path": inside("link.rs")}]})
        ),
        PermissionReply::Asked
    );
    assert!(!elsewhere.exists());
    let mut full = bound(RuntimeMode::FullAccess);
    full.begin();
    assert_eq!(
        permission(&mut full, "execute"),
        PermissionReply::Answer(acp::selected("yes"))
    );
}

#[test]
fn a_permission_outside_a_turn_is_cancelled() {
    let mut core = bound(RuntimeMode::FullAccess);
    assert_eq!(
        permission(&mut core, "execute"),
        PermissionReply::Answer(acp::cancelled_outcome())
    );
}

#[test]
fn a_permission_after_stop_is_cancelled_even_in_full_access() {
    let mut core = bound(RuntimeMode::FullAccess);
    core.begin();
    core.cancel(Instant::now());
    events(&mut core);
    assert_eq!(
        permission(&mut core, "execute"),
        PermissionReply::Answer(acp::cancelled_outcome())
    );
    assert!(!events(&mut core).iter().any(|signal| matches!(
        signal,
        HarnessSignal::Event(HarnessEvent::ApprovalRequested { .. })
    )));
}

#[test]
fn a_request_offering_only_a_lasting_allow_is_refused_and_never_persisted() {
    for mode in [RuntimeMode::FullAccess, RuntimeMode::Supervised] {
        let mut core = bound(mode);
        core.begin();
        let reply = core.permission(
            RpcId::Num(8),
            &json!({
                "sessionId": "s1",
                "toolCall": {"toolCallId": "call-2", "title": "Run make", "kind": "execute"},
                "options": [
                    {"optionId": "always", "name": "Always allow", "kind": "allow_always"},
                    {"optionId": "never", "name": "Always deny", "kind": "reject_always"}
                ]
            }),
        );
        assert_eq!(reply, PermissionReply::Answer(acp::cancelled_outcome()));
        let out = events(&mut core);
        assert!(out.iter().any(|signal| matches!(
            signal,
            HarnessSignal::Event(HarnessEvent::Error { message, .. }) if message.contains("lasting")
        )));
        assert!(!out.iter().any(|signal| matches!(
            signal,
            HarnessSignal::Event(HarnessEvent::ApprovalRequested { .. })
        )));
    }
}

#[test]
fn answers_select_only_one_time_options() {
    let mut core = bound(RuntimeMode::Supervised);
    core.begin();
    assert_eq!(permission(&mut core, "execute"), PermissionReply::Asked);
    let request_id = events(&mut core)
        .iter()
        .find_map(|signal| match signal {
            HarnessSignal::Event(HarnessEvent::ApprovalRequested { request_id, .. }) => {
                Some(request_id.clone())
            }
            _ => None,
        })
        .expect("approval requested");
    let (_, answer) = core
        .reply(
            &request_id,
            &InteractionReply::Approval(PermissionDecision::Allow),
        )
        .expect("answer");
    assert_eq!(answer, acp::selected("yes"));
}

#[test]
fn stop_cancels_open_requests_and_the_cancelled_stop_reason_settles_cancelled() {
    let mut core = bound(RuntimeMode::Supervised);
    let seq = core.begin();
    permission(&mut core, "execute");
    let cancelled = core.cancel(Instant::now());
    assert_eq!(cancelled, [(RpcId::Num(7), acp::cancelled_outcome())]);
    core.prompt_done(seq, Ok(json!({"stopReason": "cancelled"})), NOW);
    let out = events(&mut core);
    assert!(out.iter().any(|signal| matches!(
        signal,
        HarnessSignal::Event(HarnessEvent::ApprovalResolved {
            decision: ApprovalDecision::Cancelled,
            ..
        })
    )));
    assert_eq!(settled(&out), [&TurnOutcome::Cancelled]);
}

#[test]
fn agys_quota_notice_is_a_usage_limit_with_a_reset_from_its_observation_time() {
    let mut core = bound(RuntimeMode::Supervised);
    let seq = core.begin();
    let notice = "\u{26a0} Individual quota reached. Please upgrade your subscription to increase your limits. Resets in 2h30m0s.";
    core.update(&text("agent_message_chunk", notice), NOW);
    core.update(&text("agent_message_chunk", notice), NOW);
    core.prompt_done(seq, Ok(json!({"stopReason": "end_turn"})), NOW);
    let out = events(&mut core);
    let limits: Vec<_> = out
        .iter()
        .filter_map(|signal| match signal {
            HarnessSignal::Event(HarnessEvent::UsageLimited { resets_at, .. }) => Some(*resets_at),
            _ => None,
        })
        .collect();
    assert_eq!(limits, [Some(NOW + 9_000_000)]);
    assert!(!out.iter().any(|signal| matches!(
        signal,
        HarnessSignal::Event(HarnessEvent::MessageDelta { .. })
    )));
}

#[test]
fn a_quota_failure_without_a_reset_stays_unknown_and_marks_the_usage_limit() {
    let mut core = bound(RuntimeMode::Supervised);
    let seq = core.begin();
    core.update(&text("agent_thought_chunk", "Working"), NOW);
    let refused = RpcError::Remote {
        method: "session/prompt".into(),
        code: Some(-32603),
        message: "429 RESOURCE_EXHAUSTED: quota exceeded for this model".into(),
        data: None,
    };
    core.prompt_done(seq, Err(refused), NOW);
    let out = events(&mut core);
    assert!(out.iter().any(|signal| matches!(
        signal,
        HarnessSignal::Event(HarnessEvent::UsageLimited {
            resets_at: None,
            ..
        })
    )));
    assert!(matches!(
        settled(&out)[..],
        [TurnOutcome::Failed {
            unavailable: Some(FallbackReason::UsageLimit),
            ..
        }]
    ));
}

#[test]
fn a_quota_refusal_as_the_first_frame_still_reports_the_usage_limit() {
    let mut core = bound(RuntimeMode::Supervised);
    let seq = core.begin();
    let refused = RpcError::Remote {
        method: "session/prompt".into(),
        code: Some(-32603),
        message: "429 RESOURCE_EXHAUSTED: quota exceeded for this model".into(),
        data: None,
    };
    core.prompt_done(seq, Err(refused), NOW);
    let out = events(&mut core);
    assert!(out.iter().any(|signal| matches!(
        signal,
        HarnessSignal::Event(HarnessEvent::UsageLimited {
            resets_at: None,
            ..
        })
    )));
    assert!(matches!(
        settled(&out)[..],
        [TurnOutcome::Failed {
            unavailable: Some(FallbackReason::UsageLimit),
            ..
        }]
    ));
}

#[test]
fn tools_start_once_then_update_and_plans_and_context_flow_through() {
    let mut core = bound(RuntimeMode::Supervised);
    core.begin();
    core.update(&update("tool_call", json!({"toolCallId": "t1", "title": "Read a.rs", "kind": "read", "status": "pending", "locations": [{"path": "/w/a.rs"}]})), NOW);
    core.update(&update("tool_call_update", json!({"toolCallId": "t1", "status": "completed", "content": [{"type": "content", "content": {"type": "text", "text": "done"}}]})), NOW);
    core.update(
        &update(
            "plan",
            json!({"entries": [{"content": "Step", "priority": "high", "status": "pending"}]}),
        ),
        NOW,
    );
    core.update(
        &update("usage_update", json!({"used": 1200, "size": 200000})),
        NOW,
    );
    let out = events(&mut core);
    assert!(
        matches!(&out[0], HarnessSignal::Event(HarnessEvent::ToolStarted { call_id, paths, .. }) if call_id == "t1" && paths == &["/w/a.rs"])
    );
    assert!(
        matches!(&out[1], HarnessSignal::Event(HarnessEvent::ToolUpdated { detail: Some(detail), status: Some(status), .. }) if detail == "done" && status == "completed")
    );
    assert!(
        matches!(&out[2], HarnessSignal::Event(HarnessEvent::TasksUpdated { items, .. }) if items.len() == 1)
    );
    assert!(matches!(
        &out[3],
        HarnessSignal::Event(HarnessEvent::Context {
            used: Some(1200),
            window: Some(200000)
        })
    ));
}

#[test]
fn replayed_history_while_loading_is_muted() {
    let mut core = bound(RuntimeMode::Supervised);
    core.begin();
    core.muted = true;
    core.update(&text("agent_message_chunk", "old reply"), NOW);
    assert!(events(&mut core).is_empty());
}

#[test]
fn agy_switching_to_a_mode_that_does_not_ask_stops_a_supervised_turn_once() {
    let mut core = bound(RuntimeMode::Supervised);
    core.config = SessionConfig::read(
        &json!({"modes": {"currentModeId": "default", "availableModes": [
            {"id": "default", "name": "Default"}, {"id": "auto", "name": "Auto"}
        ]}}),
    );
    let seq = core.begin();
    core.update(
        &update("current_mode_update", json!({"currentModeId": "default"})),
        NOW,
    );
    assert_eq!(core.stop_if_mode_unenforced(Instant::now()), None);
    core.update(
        &update("current_mode_update", json!({"currentModeId": "auto"})),
        NOW,
    );
    assert!(core.stop_if_mode_unenforced(Instant::now()).is_some());
    assert_eq!(
        core.stop_if_mode_unenforced(Instant::now()),
        None,
        "a stopped turn is not stopped again"
    );
    core.prompt_done(seq, Ok(json!({"stopReason": "cancelled"})), NOW);
    let out = events(&mut core);
    assert_eq!(settled(&out), [&TurnOutcome::Cancelled]);
    let mut full = bound(RuntimeMode::FullAccess);
    full.config = core.config.clone();
    full.begin();
    assert_eq!(full.stop_if_mode_unenforced(Instant::now()), None);
}

fn asked_approval(core: &mut Core) -> RequestId {
    events(core)
        .iter()
        .find_map(|signal| match signal {
            HarnessSignal::Event(HarnessEvent::ApprovalRequested { request_id, .. }) => {
                Some(request_id.clone())
            }
            _ => None,
        })
        .expect("approval requested")
}

#[test]
fn permission_request_ids_never_repeat_across_agy_processes() {
    let mut ids = Vec::new();
    for _process in 0..2 {
        let mut core = bound(RuntimeMode::Supervised);
        core.begin();
        assert_eq!(permission(&mut core, "execute"), PermissionReply::Asked);
        ids.push(asked_approval(&mut core));
    }
    assert_ne!(ids[0], ids[1], "a reopened agy reused a request id");
}

fn question(core: &mut Core) -> PermissionReply {
    core.permission(
        RpcId::Num(9),
        &json!({
            "sessionId": "s1",
            "toolCall": {"toolCallId": "interaction_1", "title": "Which branch?", "kind": "other"},
            "options": [
                {"optionId": "opt-main", "name": "main", "kind": "allow_once"},
                {"optionId": "opt-dev", "name": "dev", "kind": "allow_once"}
            ]
        }),
    )
}

fn asked_question(core: &mut Core) -> (RequestId, Vec<UserQuestion>) {
    let out = events(core);
    assert!(!out.iter().any(|signal| matches!(
        signal,
        HarnessSignal::Event(HarnessEvent::ApprovalRequested { .. })
    )));
    out.into_iter()
        .find_map(|signal| match signal {
            HarnessSignal::Event(HarnessEvent::QuestionAsked {
                request_id,
                questions,
                ..
            }) => Some((request_id, questions)),
            _ => None,
        })
        .expect("question asked")
}

fn answer(id: &str, options: &[&str]) -> InteractionReply {
    InteractionReply::Answer(UserQuestionReply::Answered {
        answers: [(
            id.to_owned(),
            options.iter().map(|option| (*option).to_owned()).collect(),
        )]
        .into(),
        custom: Default::default(),
    })
}

#[test]
fn agys_question_waits_for_the_users_exact_choice_in_every_mode() {
    for mode in [
        RuntimeMode::FullAccess,
        RuntimeMode::AutoAcceptEdits,
        RuntimeMode::Supervised,
    ] {
        let mut core = bound(mode);
        core.begin();
        assert_eq!(question(&mut core), PermissionReply::Asked, "{mode:?}");
        let (request_id, questions) = asked_question(&mut core);
        assert_eq!(questions.len(), 1);
        assert_eq!(questions[0].prompt, "Which branch?");
        assert!(!questions[0].allow_custom);
        let options: Vec<_> = questions[0]
            .options
            .iter()
            .map(|option| (option.id.as_str(), option.label.as_str()))
            .collect();
        assert_eq!(options, [("opt-main", "main"), ("opt-dev", "dev")]);
        let id = questions[0].id.clone();
        assert!(core.reply(&request_id, &answer(&id, &["nope"])).is_err());
        assert!(
            core.reply(
                &request_id,
                &InteractionReply::Approval(PermissionDecision::Allow)
            )
            .is_err(),
            "an Allow is not an answer"
        );
        let (rpc, reply) = core
            .reply(&request_id, &answer(&id, &["opt-dev"]))
            .expect("answered");
        assert_eq!((rpc, reply), (RpcId::Num(9), acp::selected("opt-dev")));
        assert!(events(&mut core).iter().any(|signal| matches!(
            signal,
            HarnessSignal::Event(HarnessEvent::QuestionResolved {
                decision: QuestionDecision::Answered,
                ..
            })
        )));
    }
}

#[test]
fn a_skipped_or_stopped_question_is_cancelled_never_answered() {
    let mut core = bound(RuntimeMode::FullAccess);
    core.begin();
    question(&mut core);
    let (request_id, _) = asked_question(&mut core);
    let (_, reply) = core
        .reply(
            &request_id,
            &InteractionReply::Answer(UserQuestionReply::Skipped),
        )
        .expect("skipped");
    assert_eq!(reply, acp::cancelled_outcome());
    question(&mut core);
    let _ = asked_question(&mut core);
    assert_eq!(
        core.cancel(Instant::now()),
        [(RpcId::Num(9), acp::cancelled_outcome())]
    );
    assert!(events(&mut core).iter().any(|signal| matches!(
        signal,
        HarnessSignal::Event(HarnessEvent::QuestionResolved {
            decision: QuestionDecision::Cancelled,
            ..
        })
    )));
}

#[test]
fn stop_without_agys_terminal_reply_fails_the_turn_once_at_the_stop_deadline() {
    let mut core = bound(RuntimeMode::Supervised);
    let seq = core.begin();
    core.update(&text("agent_message_chunk", "Working"), NOW);
    let now = Instant::now();
    core.cancel(now);
    assert_eq!(core.deadline(), Some(now + STOP_TIMEOUT));
    assert_eq!(
        core.tick(now + STOP_TIMEOUT - Duration::from_millis(1)),
        None
    );
    let Some(error) = core.tick(now + STOP_TIMEOUT) else {
        panic!("agy never answered the Stop, yet the turn keeps waiting");
    };
    assert!(matches!(error, HarnessError::TimedOut { after, .. } if after == STOP_TIMEOUT));
    assert_eq!(core.tick(now + STOP_TIMEOUT + STOP_TIMEOUT), None);
    core.exited(TurnOutcome::failed_by(error.clone()));
    let out = events(&mut core);
    assert_eq!(settled(&out), [&TurnOutcome::failed_by(error)]);
    assert!(!core.busy());
    assert_eq!(core.state(seq), TurnState::Acked);
}

#[test]
fn a_stop_agy_answers_in_time_clears_the_deadline() {
    let mut core = bound(RuntimeMode::Supervised);
    let seq = core.begin();
    core.update(&text("agent_message_chunk", "Working"), NOW);
    let now = Instant::now();
    core.cancel(now);
    core.prompt_done(seq, Ok(json!({"stopReason": "cancelled"})), NOW);
    assert_eq!(core.deadline(), None);
    assert_eq!(core.tick(now + STOP_TIMEOUT), None);
    assert_eq!(settled(&events(&mut core)), [&TurnOutcome::Cancelled]);
}

fn tool_events(out: &[HarnessSignal]) -> Vec<(&'static str, String)> {
    out.iter()
        .filter_map(|signal| match signal {
            HarnessSignal::Event(HarnessEvent::ToolStarted { call_id, .. }) => {
                Some(("started", call_id.clone()))
            }
            HarnessSignal::Event(HarnessEvent::ToolUpdated { call_id, .. }) => {
                Some(("updated", call_id.clone()))
            }
            _ => None,
        })
        .collect()
}

#[test]
fn a_late_update_for_an_earlier_turns_tool_updates_that_tool_not_the_next_turn() {
    let mut core = bound(RuntimeMode::FullAccess);
    let first = core.begin();
    core.update(&update("tool_call", json!({"toolCallId": "dev", "title": "npm run dev", "kind": "execute", "status": "in_progress"})), NOW);
    core.prompt_done(first, Ok(json!({"stopReason": "end_turn"})), NOW);
    events(&mut core);
    core.update(&update("tool_call_update", json!({"toolCallId": "dev", "status": "in_progress", "content": [{"type": "content", "content": {"type": "text", "text": "listening on 5173"}}]})), NOW);
    assert_eq!(
        tool_events(&events(&mut core)),
        [("updated", "dev".to_owned())],
        "an update after end_turn was dropped"
    );
    let second = core.begin();
    core.update(
        &update(
            "tool_call_update",
            json!({"toolCallId": "dev", "status": "completed"}),
        ),
        NOW,
    );
    core.update(
        &update(
            "tool_call",
            json!({"toolCallId": "ls", "title": "ls", "kind": "execute", "status": "completed"}),
        ),
        NOW,
    );
    core.prompt_done(second, Ok(json!({"stopReason": "end_turn"})), NOW);
    assert_eq!(
        tool_events(&events(&mut core)),
        [("updated", "dev".to_owned()), ("started", "ls".to_owned())]
    );
    core.update(
        &update(
            "tool_call_update",
            json!({"toolCallId": "dev", "status": "completed"}),
        ),
        NOW,
    );
    core.update(
        &update(
            "tool_call_update",
            json!({"toolCallId": "never-seen", "status": "completed"}),
        ),
        NOW,
    );
    assert!(tool_events(&events(&mut core)).is_empty());
}

fn rpc_failure(message: &str, details: Option<&str>) -> RpcError {
    RpcError::Remote {
        method: "session/prompt".into(),
        code: Some(-32603),
        message: message.into(),
        data: details.map(|details| Box::new(json!({"details": details}))),
    }
}

fn limits(out: &[HarnessSignal]) -> Vec<Option<i64>> {
    out.iter()
        .filter_map(|signal| match signal {
            HarnessSignal::Event(HarnessEvent::UsageLimited { resets_at, .. }) => Some(*resets_at),
            _ => None,
        })
        .collect()
}

#[test]
fn a_quota_named_only_in_an_internal_errors_details_is_a_usage_limit() {
    let mut core = bound(RuntimeMode::Supervised);
    let seq = core.begin();
    core.update(&text("agent_thought_chunk", "Working"), NOW);
    let details = r#"Cloud Code Assist API error (429): {"error":{"code":429,"message":"Individual quota reached. Resets in 1h.","status":"RESOURCE_EXHAUSTED"}}"#;
    core.prompt_done(seq, Err(rpc_failure("Internal error", Some(details))), NOW);
    let out = events(&mut core);
    assert_eq!(limits(&out), [Some(NOW + 3_600_000)]);
    assert!(matches!(
        settled(&out)[..],
        [TurnOutcome::Failed {
            unavailable: Some(FallbackReason::UsageLimit),
            ..
        }]
    ));
    let mut first = bound(RuntimeMode::Supervised);
    let seq = first.begin();
    first.prompt_done(seq, Err(rpc_failure("Internal error", Some(details))), NOW);
    assert_eq!(limits(&events(&mut first)), [Some(NOW + 3_600_000)]);
}

#[test]
fn agys_executor_quota_warning_is_a_usage_limit_and_other_warnings_and_prose_are_not() {
    let executor = "\u{26a0} agent executor error: generating and executing: Error 429, Message: You exceeded your current quota, please check your plan and billing details. Please retry in 56.5s., Status: RESOURCE_EXHAUSTED, Details: []";
    let mut core = bound(RuntimeMode::Supervised);
    let seq = core.begin();
    core.update(&text("agent_message_chunk", executor), NOW);
    core.prompt_done(seq, Ok(json!({"stopReason": "end_turn"})), NOW);
    let out = events(&mut core);
    assert_eq!(limits(&out), [Some(NOW + 56_500)]);
    assert!(!out.iter().any(|signal| matches!(
        signal,
        HarnessSignal::Event(HarnessEvent::MessageDelta { .. })
    )));
    for words in [
        "\u{26a0} agent executor error: open /tmp/x: disc quota exceeded, Status: INTERNAL",
        "Individual quota reached. Resets in 2h.",
        "\u{26a0} Your app got RESOURCE_EXHAUSTED; retry in 1m.",
    ] {
        let mut core = bound(RuntimeMode::Supervised);
        let seq = core.begin();
        core.update(&text("agent_message_chunk", words), NOW);
        core.prompt_done(seq, Ok(json!({"stopReason": "end_turn"})), NOW);
        assert!(limits(&events(&mut core)).is_empty(), "{words}");
    }
    let mut disk = bound(RuntimeMode::Supervised);
    let seq = disk.begin();
    disk.update(&text("agent_thought_chunk", "Working"), NOW);
    disk.prompt_done(
        seq,
        Err(rpc_failure(
            "Internal error",
            Some("open /tmp/x: disc quota exceeded"),
        )),
        NOW,
    );
    assert!(limits(&events(&mut disk)).is_empty());
}

const POISONED: &str = "\u{26a0} agent executor error: generating and executing: unknown model key MODEL_PLACEHOLDER_M532: model not found";

fn with_model(mode: RuntimeMode) -> Core {
    let mut core = bound(mode);
    core.config = SessionConfig::read(&json!({"configOptions": [{
        "id": "model", "category": "model", "type": "select", "currentValue": "gemini-3.5-pro",
        "options": [{"value": "gemini-3.5-pro"}, {"value": "gemini-3.5-flash"}]
    }]}));
    core
}

fn poisoned_failure(out: &[HarnessSignal]) -> bool {
    matches!(settled(out)[..], [TurnOutcome::FailedBy { cause: HarnessError::Failed { message }, .. }] if message.contains("lost its model setting") && message.contains("again"))
}

#[test]
fn a_poisoned_model_key_fails_the_turn_and_the_next_turn_sets_the_model_again() {
    let mut core = with_model(RuntimeMode::Supervised);
    let seq = core.begin();
    core.update(&text("agent_message_chunk", POISONED), NOW);
    core.prompt_done(seq, Ok(json!({"stopReason": "end_turn"})), NOW);
    let out = events(&mut core);
    assert!(poisoned_failure(&out), "{out:#?}");
    assert!(!out.iter().any(|signal| matches!(
        signal,
        HarnessSignal::Event(HarnessEvent::MessageDelta { .. })
    )));
    let model = core.config.model.as_ref().expect("model selector");
    assert_ne!(
        model.current, "gemini-3.5-pro",
        "the next turn would skip writing the model agy lost"
    );
    for (message, details) in [
        (
            "Internal error",
            Some(
                "failed to construct executor: unknown model key MODEL_PLACEHOLDER_M532: model not found",
            ),
        ),
        (
            "unknown model key MODEL_PLACEHOLDER_M532: model not found",
            None,
        ),
    ] {
        let mut core = with_model(RuntimeMode::Supervised);
        let seq = core.begin();
        core.update(&text("agent_thought_chunk", "Working"), NOW);
        core.prompt_done(seq, Err(rpc_failure(message, details)), NOW);
        assert!(poisoned_failure(&events(&mut core)), "{message}");
        let mut refused = with_model(RuntimeMode::Supervised);
        let seq = refused.begin();
        refused.prompt_done(seq, Err(rpc_failure(message, details)), NOW);
        assert!(
            matches!(refused.state(seq), TurnState::Refused(HarnessError::Failed { message }) if message.contains("lost its model setting")),
            "{message}"
        );
    }
}

fn steps(id: &str, status: &str, steps: Value) -> Value {
    update(
        "tool_call",
        json!({"toolCallId": id, "title": "Run update_steps", "kind": "other", "status": status, "rawInput": {"steps": steps}}),
    )
}

#[test]
fn agys_update_steps_calls_fill_the_task_list_instead_of_tool_rows() {
    let mut core = bound(RuntimeMode::FullAccess);
    core.begin();
    core.update(
        &steps(
            "steps-1",
            "in_progress",
            json!([{"title": "Create a.txt", "status": "in_progress"}, {"title": "Create b.txt", "status": "pending"}]),
        ),
        NOW,
    );
    core.update(
        &update(
            "tool_call_update",
            json!({"toolCallId": "steps-1", "status": "completed"}),
        ),
        NOW,
    );
    core.update(
        &steps(
            "steps-2",
            "in_progress",
            json!([{"title": "Create a.txt", "status": "done"}, {"title": "Create b.txt", "status": "in_progress"}]),
        ),
        NOW,
    );
    core.update(
        &update(
            "tool_call_update",
            json!({"toolCallId": "steps-2", "status": "completed"}),
        ),
        NOW,
    );
    let out = events(&mut core);
    assert!(tool_events(&out).is_empty(), "{out:#?}");
    let lists: Vec<Vec<(String, TaskStatus)>> = out
        .iter()
        .filter_map(|signal| match signal {
            HarnessSignal::Event(HarnessEvent::TasksUpdated {
                items,
                authoritative: true,
                merge: false,
                ..
            }) => Some(
                items
                    .iter()
                    .map(|item| (item.text.clone(), item.status))
                    .collect(),
            ),
            _ => None,
        })
        .collect();
    assert_eq!(
        lists,
        [
            vec![
                ("Create a.txt".to_owned(), TaskStatus::InProgress),
                ("Create b.txt".to_owned(), TaskStatus::Pending)
            ],
            vec![
                ("Create a.txt".to_owned(), TaskStatus::Completed),
                ("Create b.txt".to_owned(), TaskStatus::InProgress)
            ],
        ]
    );
    core.update(&update("tool_call", json!({"toolCallId": "other", "title": "Run update_steps", "kind": "execute", "status": "completed"})), NOW);
    assert_eq!(
        tool_events(&events(&mut core)),
        [("started", "other".to_owned())],
        "only agy's own checklist call becomes the task list"
    );
}
