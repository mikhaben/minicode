use minicode_harness::api::{
    Admission, HarnessEvent, HarnessSignal, NativeAction, NativeAdmission, NativeAgentObservation,
    NativeExecutionObservation, NativeInteractionObservation,
};
use minicode_kernel::CommandId;
use minicode_kernel::error::ErrorCode;
use minicode_protocol::AppId;
use minicode_protocol::Method;
use minicode_protocol::sessions::{
    Actor, Block, HostSession, NativeAdmissionState, NativeAgent, NativeAvailability,
    NativeControlProfile, NativeExecutionState, NativeInteractionKind, NativeOperationKind,
    NativeReporter, RequestId, SessionsNativeAgentsAnswer, SessionsNativeAgentsApprove,
    SessionsNativeAgentsMessage, SessionsNativeAgentsStop, UserQuestion,
};
use minicode_sessions::decide::CommandContext;
use minicode_testkit::{Call, Gate, ScriptStep, ScriptedHarness};
use serde_json::json;

use super::{Engine, completed, refused};

mod reporting;

fn submit() -> ScriptStep {
    ScriptStep::Submit(Admission::Accepted)
}

fn tool(call: &str) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::Event(HarnessEvent::ToolStarted {
        call_id: call.into(),
        title: "Agent".into(),
        kind: Some("task".into()),
        status: Some("in_progress".into()),
        background: false,
        preview: None,
        paths: Vec::new(),
        agent_model: None,
    }))
}

fn observed(key: &str, call: &str, profile: NativeControlProfile) -> NativeAgentObservation {
    NativeAgentObservation {
        key: key.into(),
        parent_key: None,
        call_id: Some(call.into()),
        name: Some(format!("Agent {key}")),
        agent_type: Some("general-purpose".into()),
        model: None,
        effort: None,
        profile,
        execution: None,
        interactions: Vec::new(),
    }
}

fn running(obs: NativeAgentObservation, execution: &str) -> NativeAgentObservation {
    in_state(obs, execution, NativeExecutionState::Running)
}

fn in_state(
    obs: NativeAgentObservation,
    execution: &str,
    state: NativeExecutionState,
) -> NativeAgentObservation {
    NativeAgentObservation {
        execution: Some(NativeExecutionObservation {
            key: execution.into(),
            state,
        }),
        ..obs
    }
}

fn emit(obs: NativeAgentObservation) -> ScriptStep {
    ScriptStep::Emit(HarnessSignal::NativeAgent(obs))
}

fn native(value: &HostSession) -> &[NativeAgent] {
    &value.session.native_agents
}

fn named<'a>(value: &'a HostSession, name: &str) -> &'a NativeAgent {
    native(value)
        .iter()
        .find(|agent| agent.name == name)
        .unwrap_or_else(|| panic!("no native subagent {name}: {:#?}", native(value)))
}

fn execution(agent: &NativeAgent) -> &str {
    &agent.execution.as_ref().expect("an execution").id
}

fn native_calls(calls: &[Call]) -> Vec<&minicode_harness::api::NativeAgentOperation> {
    calls
        .iter()
        .filter_map(|call| match call {
            Call::Native { op, .. } => Some(op),
            _ => None,
        })
        .collect()
}

async fn stop(
    engine: &Engine,
    id: &str,
    session: &str,
    agent: &str,
    execution: &str,
) -> Result<minicode_protocol::sessions::CommandReceipt, minicode_kernel::error::BackendError> {
    let params = json!({ "sessionId": session, "agentId": agent, "executionId": execution });
    engine
        .command(SessionsNativeAgentsStop::NAME, id, params)
        .await
}

async fn started(
    keys: &[(&str, NativeControlProfile)],
    then: Vec<ScriptStep>,
) -> (Engine, String, HostSession) {
    let mut script = vec![submit(), tool("call-1")];
    script.extend(
        keys.iter()
            .map(|(key, profile)| emit(running(observed(key, "call-1", *profile), "run-1"))),
    );
    script.push(completed());
    script.extend(then);
    let engine = Engine::start(ScriptedHarness::new(Vec::new()).then(script)).await;
    let session = engine.create("create").await;
    engine.send(&session, "send", "Fan out").await.unwrap();
    let count = keys.len();
    let value = engine
        .until(&session, "the turn settles with its subagents", |value| {
            value.run_id.is_some()
                && value.status == minicode_protocol::sessions::SessionStatus::Idle
                && native(value).len() == count
        })
        .await;
    (engine, session, value)
}

#[tokio::test]
async fn subagents_of_one_call_keep_their_own_ids_past_the_turn() {
    let gate = Gate::default();
    let (engine, session, value) = started(
        &[
            ("task-a", NativeControlProfile::StopOnly),
            ("task-b", NativeControlProfile::StopOnly),
        ],
        vec![
            ScriptStep::Wait(gate.clone()),
            emit(in_state(
                observed("task-a", "call-1", NativeControlProfile::StopOnly),
                "run-1",
                NativeExecutionState::Settled,
            )),
        ],
    )
    .await;
    let (a, b) = (named(&value, "Agent task-a"), named(&value, "Agent task-b"));
    assert_ne!(a.id, b.id);
    assert!(a.id.starts_with("na-") && b.id.starts_with("na-"), "{a:?}");
    assert_ne!(a.id, "call-1");
    assert_eq!(a.source_call_ids, ["call-1"]);
    assert_eq!(a.availability, NativeAvailability::Addressable);
    assert_eq!(a.profile, NativeControlProfile::StopOnly);
    assert_eq!(
        a.execution.as_ref().map(|execution| execution.state),
        Some(NativeExecutionState::Running)
    );
    let linked = value
        .session
        .blocks
        .iter()
        .find_map(|block| match &**block {
            Block::Tool(tool) if tool.call_id.as_deref() == Some("call-1") => {
                tool.agent_run.as_ref().map(|run| run.agent_ids.clone())
            }
            _ => None,
        })
        .expect("the call's row links its subagents");
    assert_eq!(linked, [a.id.clone(), b.id.clone()]);

    let (a_id, a_execution) = (a.id.clone(), execution(a).to_owned());
    gate.release();
    let value = engine
        .until(&session, "the idle root's subagent settles", |value| {
            named(value, "Agent task-a")
                .execution
                .as_ref()
                .is_some_and(|execution| execution.state == NativeExecutionState::Settled)
        })
        .await;
    let a = named(&value, "Agent task-a");
    assert_eq!(native(&value).len(), 2);
    assert_eq!(
        (a.id.as_str(), execution(a)),
        (a_id.as_str(), a_execution.as_str())
    );
    assert!(a.execution.as_ref().unwrap().ended_at.is_some());
}

#[tokio::test]
async fn an_edit_keeps_a_subagents_record_and_id() {
    let (engine, session, value) = started(
        &[("task-a", NativeControlProfile::StopOnly)],
        vec![
            ScriptStep::Control(Ok(minicode_harness::api::ControlOutcome::Rewound {
                resume: None,
            })),
            submit(),
            emit(in_state(
                observed("task-a", "call-1", NativeControlProfile::StopOnly),
                "run-1",
                NativeExecutionState::Settled,
            )),
            completed(),
        ],
    )
    .await;
    let id = named(&value, "Agent task-a").id.clone();
    engine
        .command(
            "sessions.editLastTurn",
            "edit",
            json!({ "sessionId": session, "text": "Fan out again" }),
        )
        .await
        .unwrap();
    let edited = engine
        .until(&session, "the edited turn settles", |value| {
            value.status == minicode_protocol::sessions::SessionStatus::Idle
                && value
                    .session
                    .blocks
                    .iter()
                    .any(|block| block.id() == "edit")
                && named(value, "Agent task-a")
                    .execution
                    .as_ref()
                    .is_some_and(|execution| execution.state == NativeExecutionState::Settled)
        })
        .await;
    assert_eq!(native(&edited).len(), 1, "{:#?}", native(&edited));
    assert_eq!(named(&edited, "Agent task-a").id, id);
}

#[tokio::test]
async fn a_subagent_whose_process_ended_is_unreachable() {
    let (engine, session, _) = started(
        &[("task-a", NativeControlProfile::StopOnly)],
        vec![ScriptStep::Exit {
            code: Some(0),
            signal: None,
        }],
    )
    .await;
    let value = engine
        .until(&session, "the record loses its process", |value| {
            native(value)[0].availability == NativeAvailability::ProcessGone
        })
        .await;
    let agent = &native(&value)[0];
    let ended = agent.execution.as_ref().unwrap();
    assert_eq!(ended.state, NativeExecutionState::Interrupted);
    assert!(ended.ended_at.is_some());
    let result = stop(&engine, "stop", &session, &agent.id, &ended.id).await;
    assert_eq!(
        refused(result),
        (ErrorCode::Unavailable, Some("native_unavailable".into()))
    );
    assert!(native_calls(&engine.harness.calls()).is_empty());
}

#[tokio::test]
async fn a_stop_reaches_only_the_execution_it_names() {
    let (engine, session, value) = started(
        &[
            ("task-a", NativeControlProfile::StopOnly),
            ("task-b", NativeControlProfile::StopOnly),
        ],
        vec![
            ScriptStep::Native(NativeAdmission::Accepted),
            emit(in_state(
                observed("task-a", "call-1", NativeControlProfile::StopOnly),
                "run-1",
                NativeExecutionState::Stopped,
            )),
        ],
    )
    .await;
    let a = named(&value, "Agent task-a");
    let receipt = stop(&engine, "stop-a", &session, &a.id, execution(a))
        .await
        .unwrap();
    let value = engine
        .until(&session, "the subagent stops", |value| {
            named(value, "Agent task-a")
                .execution
                .as_ref()
                .is_some_and(|execution| execution.state == NativeExecutionState::Stopped)
        })
        .await;
    assert!(receipt.revision <= value.revision);
    let calls = engine.harness.calls();
    let ops = native_calls(&calls);
    assert_eq!(ops.len(), 1);
    assert_eq!(
        (ops[0].agent_key.as_str(), ops[0].execution_key.as_str()),
        ("task-a", "run-1")
    );
    assert_eq!(ops[0].action, NativeAction::Stop);
    assert_eq!(ops[0].operation_id, "stop-a");
    assert!(
        !calls
            .iter()
            .any(|call| matches!(call, Call::Interrupt { .. }))
    );
    let a = named(&value, "Agent task-a");
    let operation = a.last_operation.as_ref().unwrap();
    assert_eq!(operation.action, NativeOperationKind::Stop);
    assert_eq!(operation.admission, NativeAdmissionState::Accepted);
    assert_eq!(operation.actor, Actor::user());
    assert_eq!(operation.reported_by, NativeReporter::Harness);
    assert_eq!(
        a.execution.as_ref().unwrap().stopped_by,
        Some(Actor::user())
    );
    let b = named(&value, "Agent task-b");
    assert_eq!(
        b.execution.as_ref().map(|execution| execution.state),
        Some(NativeExecutionState::Running)
    );
    assert!(b.last_operation.is_none());
}

#[tokio::test]
async fn a_stop_the_daemon_reports_reaches_the_sessions_agent_once() {
    let script = vec![
        submit(),
        tool("call-1"),
        emit(running(
            observed("task-a", "call-1", NativeControlProfile::StopOnly),
            "run-1",
        )),
        completed(),
        ScriptStep::Native(NativeAdmission::Accepted),
        emit(in_state(
            observed("task-a", "call-1", NativeControlProfile::StopOnly),
            "run-1",
            NativeExecutionState::Stopped,
        )),
        submit(),
        completed(),
    ];
    let harness = ScriptedHarness::new(Vec::new())
        .with_daemon_reported_stops()
        .then(script);
    let engine = Engine::wired(
        super::Fixture::with_agents().await,
        harness,
        minicode_kernel::Clock::system(),
        super::Wiring {
            agents: Some(std::sync::Arc::new(minicode_agents::ledger::Ledger::new())),
            ..super::Wiring::default()
        },
    )
    .await;
    let session = engine.create("create").await;
    engine.send(&session, "send", "Fan out").await.unwrap();
    let value = engine
        .until(&session, "the turn settles with its subagent", |value| {
            value.run_id.is_some()
                && value.status == minicode_protocol::sessions::SessionStatus::Idle
                && native(value).len() == 1
        })
        .await;
    let a = named(&value, "Agent task-a").clone();
    stop(&engine, "stop-a", &session, &a.id, execution(&a))
        .await
        .unwrap();
    let value = engine
        .until(&session, "the harness takes the Stop", |value| {
            named(value, "Agent task-a")
                .last_operation
                .as_ref()
                .is_some_and(|operation| operation.admission == NativeAdmissionState::Accepted)
        })
        .await;
    let operation = named(&value, "Agent task-a")
        .last_operation
        .clone()
        .unwrap();
    assert_eq!(operation.reported_by, NativeReporter::Daemon);
    stop(&engine, "stop-a", &session, &a.id, execution(&a))
        .await
        .unwrap();
    assert_eq!(
        engine
            .fixture
            .rows("SELECT watcher_id, target_id, policy, route, state FROM agent_batches")
            .await,
        [[
            Some(session.clone()),
            Some(session.clone()),
            Some("passive".to_owned()),
            Some("native".to_owned()),
            Some("pending".to_owned()),
        ]]
    );
    let idle = engine.fixture.find(&session).await.unwrap();
    assert!(!idle.session.busy);
    let submits = |calls: &[Call]| {
        calls
            .iter()
            .filter(|call| matches!(call, Call::Submit { .. }))
            .count()
    };
    assert_eq!(
        submits(&engine.harness.calls()),
        1,
        "the notice woke the session"
    );
    engine.send(&session, "next", "Go on").await.unwrap();
    let heard = engine
        .until(&session, "the notice rode the user's next turn", |value| {
            !value.session.busy
                && value.session.blocks.iter().any(|block| {
                    matches!(&**block, Block::User(user) if !user.agent_messages.is_empty())
                })
        })
        .await;
    let messages: Vec<_> = heard
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::User(user) => Some(&user.agent_messages),
            _ => None,
        })
        .flatten()
        .collect();
    assert_eq!(messages.len(), 1, "{messages:#?}");
    assert_eq!(messages[0].stopped_by, Some(Actor::user()));
    assert!(
        messages[0].body.starts_with(&format!(
            "The user stopped your subagent Agent task-a ({})",
            a.id
        )),
        "{}",
        messages[0].body
    );
    assert_eq!(submits(&engine.harness.calls()), 2);
    let calls = engine.harness.calls();
    let inputs: Vec<&str> = calls
        .iter()
        .filter_map(|call| match call {
            Call::Submit { input, .. } => Some(input.text.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        inputs[1].contains("The user stopped your subagent Agent task-a")
            && inputs[1].ends_with("Go on"),
        "{}",
        inputs[1]
    );
    assert!(!calls.iter().any(|call| matches!(call, Call::Steer { .. })));
}

#[tokio::test]
async fn a_stop_never_reaches_a_replaced_execution_and_replays_by_id() {
    let gate = Gate::default();
    let (engine, session, value) = started(
        &[("task-a", NativeControlProfile::StopOnly)],
        vec![
            ScriptStep::Native(NativeAdmission::Accepted),
            ScriptStep::Wait(gate.clone()),
            emit(running(
                observed("task-a", "call-1", NativeControlProfile::StopOnly),
                "run-2",
            )),
        ],
    )
    .await;
    let first = named(&value, "Agent task-a").clone();
    let first_execution = execution(&first).to_owned();
    let receipt = stop(&engine, "stop-1", &session, &first.id, &first_execution)
        .await
        .unwrap();
    engine
        .until(&session, "the harness takes the Stop", |value| {
            named(value, "Agent task-a")
                .last_operation
                .as_ref()
                .is_some_and(|operation| operation.admission == NativeAdmissionState::Accepted)
        })
        .await;
    let replay = stop(&engine, "stop-1", &session, &first.id, &first_execution)
        .await
        .unwrap();
    assert_eq!(replay, receipt);
    let other = stop(&engine, "stop-1", &session, &first.id, "ne-other").await;
    assert_eq!(refused(other).0, ErrorCode::Conflict);

    gate.release();
    let value = engine
        .until(&session, "the subagent runs again", |value| {
            execution(named(value, "Agent task-a")) != first_execution
        })
        .await;
    let stale = stop(&engine, "stop-2", &session, &first.id, &first_execution).await;
    assert_eq!(
        refused(stale),
        (ErrorCode::Conflict, Some("native_stale".into()))
    );
    let current = named(&value, "Agent task-a");
    assert_eq!(current.id, first.id);
    assert_eq!(
        current.execution.as_ref().unwrap().state,
        NativeExecutionState::Running
    );
    assert_eq!(native_calls(&engine.harness.calls()).len(), 1);
}

#[tokio::test]
async fn an_uncertain_stop_stays_uncertain() {
    let (engine, session, value) = started(
        &[("task-a", NativeControlProfile::StopOnly)],
        vec![ScriptStep::Native(NativeAdmission::Uncertain {
            message: "the write timed out".into(),
        })],
    )
    .await;
    let a = named(&value, "Agent task-a");
    stop(&engine, "stop", &session, &a.id, execution(a))
        .await
        .unwrap();
    let value = engine
        .until(&session, "the Stop's admission is known", |value| {
            named(value, "Agent task-a")
                .last_operation
                .as_ref()
                .is_some_and(|operation| operation.admission != NativeAdmissionState::Requested)
        })
        .await;
    let operation = named(&value, "Agent task-a")
        .last_operation
        .clone()
        .unwrap();
    assert_eq!(operation.admission, NativeAdmissionState::Uncertain);
    assert_eq!(operation.reason.as_deref(), Some("the write timed out"));
    assert_eq!(native_calls(&engine.harness.calls()).len(), 1);
}

#[tokio::test]
async fn only_the_user_controls_a_subagent_its_profile_offers() {
    let (engine, session, value) = started(
        &[
            ("task-a", NativeControlProfile::StopOnly),
            ("task-r", NativeControlProfile::ReadOnly),
            ("task-u", NativeControlProfile::Unknown),
        ],
        Vec::new(),
    )
    .await;
    let a = named(&value, "Agent task-a");
    let params = json!({ "sessionId": session, "agentId": a.id, "executionId": execution(a) });
    let agent = engine
        .core()
        .command(
            SessionsNativeAgentsStop::NAME,
            params,
            CommandContext::system(CommandId("agent-stop".into()), AppId::MINICODE),
        )
        .await;
    assert_eq!(
        refused(agent),
        (ErrorCode::Forbidden, Some("native_user_only".into()))
    );
    for name in ["Agent task-r", "Agent task-u"] {
        let record = named(&value, name);
        assert_eq!(record.profile, NativeControlProfile::ReadOnly);
        let result = stop(&engine, name, &session, &record.id, execution(record)).await;
        assert_eq!(
            refused(result),
            (ErrorCode::Unsupported, Some("native_unsupported".into()))
        );
    }
    let missing = stop(&engine, "missing", &session, "na-missing", execution(a)).await;
    assert_eq!(
        refused(missing),
        (ErrorCode::NotFound, Some("native_agent_not_found".into()))
    );
    assert!(native_calls(&engine.harness.calls()).is_empty());
}

#[tokio::test]
async fn a_steer_never_starts_and_a_start_never_steers() {
    let gate = Gate::default();
    let (engine, session, value) = started(
        &[
            ("task-s", NativeControlProfile::RunningSteer),
            ("task-d", NativeControlProfile::DirectConversation),
        ],
        vec![
            ScriptStep::Native(NativeAdmission::Accepted),
            ScriptStep::Wait(gate.clone()),
            emit(in_state(
                observed("task-d", "call-1", NativeControlProfile::DirectConversation),
                "run-1",
                NativeExecutionState::Settled,
            )),
            ScriptStep::Native(NativeAdmission::Accepted),
        ],
    )
    .await;
    let message = |id: &'static str, agent: &NativeAgent, intent: &str| {
        let params = json!({ "sessionId": session, "agentId": agent.id,
            "executionId": execution(agent), "intent": intent, "text": "Check the tests too" });
        engine.command(SessionsNativeAgentsMessage::NAME, id, params)
    };
    let steering = named(&value, "Agent task-s").clone();
    let direct = named(&value, "Agent task-d").clone();
    assert_eq!(
        refused(message("start-running", &direct, "start").await),
        (ErrorCode::Conflict, Some("native_stale".into()))
    );
    assert_eq!(
        refused(message("start-steer-only", &steering, "start").await),
        (ErrorCode::Unsupported, Some("native_unsupported".into()))
    );
    message("steer", &steering, "steer").await.unwrap();
    engine
        .calls_until("the steer reaches the harness", |calls| {
            native_calls(calls).len() == 1
        })
        .await;

    gate.release();
    let value = engine
        .until(&session, "the direct subagent ends", |value| {
            !named(value, "Agent task-d")
                .execution
                .as_ref()
                .unwrap()
                .state
                .live()
        })
        .await;
    let direct = named(&value, "Agent task-d").clone();
    assert_eq!(
        refused(message("steer-ended", &direct, "steer").await),
        (ErrorCode::Conflict, Some("native_stale".into()))
    );
    message("start", &direct, "start").await.unwrap();
    let calls = engine
        .calls_until("the start reaches the harness", |calls| {
            native_calls(calls).len() == 2
        })
        .await;
    let ops = native_calls(&calls);
    assert_eq!(
        ops[0].action,
        NativeAction::Steer {
            text: "Check the tests too".into()
        }
    );
    assert_eq!(ops[0].agent_key, "task-s");
    assert_eq!(
        ops[1].action,
        NativeAction::Start {
            text: "Check the tests too".into()
        }
    );
    assert_eq!(ops[1].agent_key, "task-d");
}

#[tokio::test]
async fn the_user_answers_a_subagent_while_its_owner_is_idle() {
    let gate = Gate::default();
    let asking = |request: &str, kind| NativeInteractionObservation {
        request_id: RequestId(request.into()),
        kind,
        title: "Run npm test?".into(),
        command: (kind == NativeInteractionKind::Approval)
            .then(|| "find /work -name '*.md' -delete".into()),
        questions: match kind {
            NativeInteractionKind::Question => vec![UserQuestion {
                id: "q1".into(),
                header: None,
                prompt: "Which tests?".into(),
                multi_select: false,
                allow_custom: true,
                options: Vec::new(),
            }],
            _ => Vec::new(),
        },
    };
    let waiting = NativeAgentObservation {
        interactions: vec![
            asking("req-approve", NativeInteractionKind::Approval),
            asking("req-ask", NativeInteractionKind::Question),
        ],
        ..running(
            observed("thread-a", "call-1", NativeControlProfile::StopOnly),
            "turn-1",
        )
    };
    let (engine, session, _) = started(
        &[("thread-a", NativeControlProfile::StopOnly)],
        vec![
            ScriptStep::Wait(gate.clone()),
            emit(waiting),
            ScriptStep::Respond,
            ScriptStep::Respond,
        ],
    )
    .await;
    gate.release();
    let value = engine
        .until(&session, "the idle root's subagent asks", |value| {
            native(value)[0].interactions.len() == 2
        })
        .await;
    assert!(value.status == minicode_protocol::sessions::SessionStatus::Idle);
    let agent = native(&value)[0].clone();
    let interaction = &agent.interactions[0];
    assert_eq!(interaction.execution_id, execution(&agent));
    assert_eq!(
        interaction.command.as_deref(),
        Some("find /work -name '*.md' -delete")
    );
    let approve = |decision: &str| {
        json!({ "sessionId": session, "agentId": agent.id, "executionId": execution(&agent),
            "requestId": "req-approve", "decision": decision })
    };
    let by_agent = engine
        .core()
        .command(
            SessionsNativeAgentsApprove::NAME,
            approve("allow"),
            CommandContext::system(CommandId("agent-approve".into()), AppId::MINICODE),
        )
        .await;
    assert_eq!(refused(by_agent).0, ErrorCode::Forbidden);
    let first = engine
        .command(
            SessionsNativeAgentsApprove::NAME,
            "approve",
            approve("allow"),
        )
        .await
        .unwrap();
    let replay = engine
        .command(
            SessionsNativeAgentsApprove::NAME,
            "approve",
            approve("allow"),
        )
        .await
        .unwrap();
    assert_eq!(replay, first);
    let second = engine
        .command(
            SessionsNativeAgentsApprove::NAME,
            "approve-again",
            approve("deny"),
        )
        .await;
    assert_eq!(
        refused(second),
        (ErrorCode::Conflict, Some("already_resolved".into()))
    );
    let answer = json!({ "sessionId": session, "agentId": agent.id,
        "executionId": execution(&agent), "requestId": "req-ask",
        "reply": { "kind": "answered", "answers": {}, "custom": { "q1": "Only unit tests" } } });
    engine
        .command(SessionsNativeAgentsAnswer::NAME, "answer", answer)
        .await
        .unwrap();
    let calls = engine
        .calls_until("both answers reach the harness", |calls| {
            calls
                .iter()
                .filter(|call| matches!(call, Call::Respond { .. }))
                .count()
                == 2
        })
        .await;
    let requests: Vec<_> = calls
        .iter()
        .filter_map(|call| match call {
            Call::Respond { request, .. } => Some(request.0.as_str()),
            _ => None,
        })
        .collect();
    assert_eq!(requests, ["req-approve", "req-ask"]);
    let value = engine
        .until(&session, "the harness took the answer", |value| {
            native(value)[0].interactions.is_empty()
                && native(value)[0]
                    .last_operation
                    .as_ref()
                    .is_some_and(|operation| operation.admission != NativeAdmissionState::Requested)
        })
        .await;
    let operation = native(&value)[0].last_operation.clone().unwrap();
    assert_eq!(operation.action, NativeOperationKind::Answer);
    assert_eq!(operation.admission, NativeAdmissionState::Accepted);
    let qa_blocks: Vec<_> = value
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::System(system) if system.question_answer.is_some() => Some(system),
            _ => None,
        })
        .collect();
    assert_eq!(qa_blocks.len(), 1, "expected persisted native Q&A block");
    let qa = qa_blocks[0].question_answer.as_ref().unwrap();
    assert_eq!(qa.agent_id.as_deref(), Some(agent.id.as_str()));
    assert_eq!(qa.agent_name.as_deref(), Some(agent.name.as_str()));
    assert_eq!(qa.items.len(), 1);
    assert_eq!(qa.items[0].custom.as_deref(), Some("Only unit tests"));
    let reopened = engine.fixture.find(&session).await.unwrap();
    let persisted_qa: Vec<_> = reopened
        .session
        .blocks
        .iter()
        .filter_map(|block| match &**block {
            Block::System(system) if system.question_answer.is_some() => Some(system),
            _ => None,
        })
        .collect();
    assert_eq!(persisted_qa.len(), 1);
    assert_eq!(persisted_qa[0].question_answer.as_ref(), Some(qa));
}

#[tokio::test]
async fn refused_native_answer_persists_no_question_answer_block() {
    let keep_alive = Gate::default();
    let waiting = NativeAgentObservation {
        interactions: vec![NativeInteractionObservation {
            request_id: RequestId("req-ask".into()),
            kind: NativeInteractionKind::Question,
            title: "Clarify".into(),
            command: None,
            questions: vec![UserQuestion {
                id: "q1".into(),
                header: None,
                prompt: "Which tests?".into(),
                multi_select: false,
                allow_custom: true,
                options: Vec::new(),
            }],
        }],
        ..running(
            observed("task-a", "call-1", NativeControlProfile::StopOnly),
            "turn-1",
        )
    };
    let script = vec![
        submit(),
        tool("call-1"),
        emit(running(
            observed("task-a", "call-1", NativeControlProfile::StopOnly),
            "run-1",
        )),
        completed(),
        emit(waiting),
        ScriptStep::Wait(keep_alive.clone()),
    ];
    let engine = Engine::start(
        ScriptedHarness::new(Vec::new())
            .with_respond_error(minicode_harness::api::HarnessError::Closed)
            .then(script),
    )
    .await;
    let session = engine.create("create").await;
    engine.send(&session, "send", "Fan out").await.unwrap();
    let asked = engine
        .until(&session, "native question pending", |v| {
            native(v).iter().any(|a| !a.interactions.is_empty())
        })
        .await;
    let agent = named(&asked, "Agent task-a").clone();
    engine
        .command(
            SessionsNativeAgentsAnswer::NAME,
            "answer-refused",
            json!({
                "sessionId": session,
                "agentId": agent.id,
                "executionId": execution(&agent),
                "requestId": "req-ask",
                "reply": { "kind": "answered", "answers": {}, "custom": { "q1": "Never accepted" } }
            }),
        )
        .await
        .unwrap();
    let final_state = engine
        .until(&session, "native answer refused", |v| {
            native(v).iter().any(|a| {
                a.last_operation
                    .as_ref()
                    .is_some_and(|op| op.admission == NativeAdmissionState::Refused)
            })
        })
        .await;
    assert!(final_state.session.blocks.iter().all(|block| !matches!(
        &**block,
        Block::System(system) if system.question_answer.is_some()
    )));
    let stored = engine.fixture.find(&session).await.unwrap();
    assert!(stored.session.blocks.iter().all(|block| !matches!(
        &**block,
        Block::System(system) if system.question_answer.is_some()
    )));
    keep_alive.release();
    engine.stop().await;
}

#[tokio::test]
async fn an_unanswered_operation_reads_uncertain_after_a_restart() {
    let gate = Gate::default();
    let (engine, session, value) = started(
        &[("task-a", NativeControlProfile::StopOnly)],
        vec![ScriptStep::Wait(gate.clone())],
    )
    .await;
    let a = named(&value, "Agent task-a");
    stop(&engine, "stop", &session, &a.id, execution(a))
        .await
        .unwrap();
    engine
        .calls_until("the Stop reaches the harness", |calls| {
            native_calls(calls).len() == 1
        })
        .await;
    let fixture = engine.stop().await;
    let engine = Engine::boot(
        fixture,
        ScriptedHarness::new(Vec::new()),
        minicode_kernel::Clock::system(),
    )
    .await;
    let value = engine.fixture.find(&session).await.unwrap();
    let a = named(&value, "Agent task-a");
    assert_eq!(a.availability, NativeAvailability::ProcessGone);
    assert_eq!(
        a.execution.as_ref().unwrap().state,
        NativeExecutionState::Interrupted
    );
    let operation = a.last_operation.as_ref().unwrap();
    assert_eq!(operation.admission, NativeAdmissionState::Uncertain);
    drop(gate);
}
