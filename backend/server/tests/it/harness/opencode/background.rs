use super::*;

mod reconnect;

const NATIVE_PAUSE: &str = "opencode.native";

#[tokio::test]
async fn a_child_started_inside_an_sse_gap_recovers_ownership_before_its_approval() {
    use minicode_harness::api::{NativeAction, NativeAdmission};
    use minicode_protocol::sessions::{NativeControlProfile, NativeExecutionState};
    let direct = Direct::new();
    let path = direct.lab.scenario("43-idle-stop-background");
    let mut steps = safe_input::qualify_safe_input_scenario(&path);
    let end = steps.pop().unwrap();
    steps.truncate(steps.len() - 2);
    let id = "msg_minicode_native_61";
    steps.extend([
        end,
        child_prompt(&direct, id, "run in the gap"),
        child_admission(id),
        json!({"sse_close":{}}),
        json!({"sse_wait":{"path":"/api/event"}}),
    ]);
    steps.extend(gap_active(&direct, json!({"ses_child":{"type":"running"}})));
    steps.extend(gap_none(&direct));
    steps.extend(gap_lists(
        &direct,
        "ses_child",
        json!([{"id":"per_gap","sessionID":"ses_child","action":"shell","resources":["npm test"]}]),
        json!([]),
    ));
    steps.extend([
        child_frame("inbox.delivered", 34, json!({"inboxID":id})),
        json!({"sse_wait":{"path":"/api/experimental/session/ses_child/log"}}),
        json!({"sse_emit":{"type":"log.synced","aggregateID":"ses_child","seq":34}}),
        child_post(
            &direct,
            "permission/per_gap/reply",
            Some(json!({"decision":"once"})),
        ),
        json!({"http_respond":{"status":200,"body":{"data":true}}}),
        child_post(&direct, "interrupt", None),
        json!({"http_respond":{"status":200,"body":{"interrupted":true}}}),
        child_frame("execution.interrupted", 35, json!({})),
    ]);
    let (session, mut seen) = gap_session(&direct, &steps, "").await;
    let initial = seen
        .wait_for(|signals| {
            native_seen(signals, "ses_child")
                .is_some_and(|obs| obs.execution.as_ref().is_some_and(|r| !r.state.live()))
        })
        .await
        .unwrap()
        .clone();
    let prior = native_seen(&initial, "ses_child")
        .unwrap()
        .execution
        .as_ref()
        .unwrap();
    let control = session.native_agents().unwrap();
    let sent = tokio::time::timeout(
        TIMEOUT,
        control.execute(child_op(
            "a",
            &prior.key,
            NativeAction::Start {
                text: "run in the gap".into(),
            },
        )),
    )
    .await
    .unwrap();
    assert_eq!(
        sent,
        NativeAdmission::Delivered {
            agent_key: "ses_child".into(),
            execution_key: None
        }
    );
    let recovered = tokio::time::timeout(
        TIMEOUT,
        seen.wait_for(|signals| {
            native_seen(signals, "ses_child").is_some_and(|obs| !obs.interactions.is_empty())
        }),
    )
    .await
    .expect("the active child owns the approval even without its start")
    .unwrap()
    .clone();
    let child = native_seen(&recovered, "ses_child").unwrap();
    assert_eq!(child.profile, NativeControlProfile::ReadOnly);
    let run = child.execution.as_ref().unwrap();
    assert_ne!(run.key, prior.key);
    assert_eq!(run.state, NativeExecutionState::Unknown);
    assert!(matches!(
        control
            .execute(child_op("stale", &prior.key, NativeAction::Stop))
            .await,
        NativeAdmission::Refused { .. }
    ));
    session
        .respond(
            child.interactions[0].request_id.clone(),
            InteractionReply::Approval(PermissionDecision::Allow),
        )
        .await
        .unwrap();
    session.interrupt().await.unwrap();
    let ended = tokio::time::timeout(
        TIMEOUT,
        seen.wait_for(|signals| {
            native_seen(signals, "ses_child")
                .and_then(|obs| obs.execution.as_ref())
                .is_some_and(|r| r.state == NativeExecutionState::Stopped)
        }),
    )
    .await
    .unwrap()
    .unwrap()
    .clone();
    assert_eq!(settled(&ended), [&TurnOutcome::Completed]);
    assert_eq!(
        requests(&direct.log())
            .iter()
            .filter(|r| r.path == "/api/session/ses_child/interrupt")
            .count(),
        1
    );
    session.close().await;
}

fn child_frame(kind: &str, seq: u64, fields: Value) -> Value {
    let mut data = fields;
    data["sessionID"] = json!("ses_child");
    json!({"sse_emit":{"type":format!("session.{kind}"), "data":data,
        "durable":{"aggregateID":"ses_child","seq":seq,"version":1}}})
}

fn child_post(direct: &Direct, suffix: &str, body: Option<Value>) -> Value {
    let mut request = json!({"method":"POST", "path":format!("/api/session/ses_child/{suffix}"),
        "headers":{"x-opencode-directory":encode(&direct.lab.cwd().to_string_lossy())},
        "auth":{"basic_user":"opencode","password_env":"OPENCODE_SERVER_PASSWORD"}});
    if let Some(body) = body {
        request["body"] = body;
    }
    json!({"expect_http":request})
}

fn child_prompt(direct: &Direct, id: &str, text: &str) -> Value {
    child_post(
        direct,
        "prompt",
        Some(json!({"id":id,"text":text,"delivery":"steer"})),
    )
}

fn child_admission(id: &str) -> Value {
    json!({"http_respond":{"status":200,"body":{"data":{
        "sessionID":"ses_child","id":id,"type":"user","delivery":"steer"}}}})
}

fn child_op(
    id: &str,
    run: &str,
    action: minicode_harness::api::NativeAction,
) -> minicode_harness::api::NativeAgentOperation {
    minicode_harness::api::NativeAgentOperation {
        operation_id: id.into(),
        agent_key: "ses_child".into(),
        execution_key: run.into(),
        action,
    }
}

#[tokio::test]
async fn direct_child_deliveries_share_a_busy_period_with_approval_and_stop_while_the_root_is_idle()
{
    use minicode_harness::api::{NativeAction, NativeAdmission};
    use minicode_protocol::sessions::{NativeControlProfile, NativeExecutionState};
    let direct = Direct::new();
    let path = direct.lab.scenario("43-idle-stop-background");
    let mut steps = safe_input::qualify_safe_input_scenario(&path);
    let end = steps.pop().unwrap();
    steps.truncate(steps.len() - 2);
    let first = "msg_minicode_native_61";
    let second = "msg_minicode_native_62";
    steps.extend([
        end,
        child_prompt(&direct, first, "one"),
        child_frame("execution.started", 30, json!({})),
        json!({"sse_emit":{"type":"permission.asked","data":{"id":"per_child","sessionID":"ses_child","action":"shell","resources":["npm test"]}}}),
        child_frame("inbox.delivered", 31, json!({"inboxID":first})),
        child_admission(first),
        child_post(&direct,"permission/per_child/reply",Some(json!({"decision":"once"}))),
        json!({"http_respond":{"status":200,"body":{"data":true}}}),
        child_prompt(&direct,second,"two"),
        child_admission(second),
        child_frame("inbox.delivered",32,json!({"inboxID":second})),
        child_post(&direct,"interrupt",None),
        json!({"http_respond":{"status":200,"body":{"interrupted":true}}}),
        child_frame("execution.interrupted",33,json!({})),
    ]);
    safe_input::write_safe_input_scenario(&path, &steps);
    let opened = open(direct.lab.request("direct", &path, model(), Start::Fresh))
        .await
        .unwrap();
    let session = opened.session;
    let mut seen = collect(opened.signals);
    assert_eq!(
        session.submit(prompt("contract turn")).await,
        Admission::Accepted
    );
    let initial = seen
        .wait_for(|signals| {
            native_seen(signals, "ses_child")
                .and_then(|obs| obs.execution.as_ref())
                .is_some_and(|run| !run.state.live())
        })
        .await
        .unwrap()
        .clone();
    let child = native_seen(&initial, "ses_child").unwrap();
    assert_eq!(child.profile, NativeControlProfile::DirectConversation);
    let control = session.native_agents().unwrap();
    let result = control
        .execute(child_op(
            "a",
            &child.execution.as_ref().unwrap().key,
            NativeAction::Start { text: "one".into() },
        ))
        .await;
    let key = "ses_child:execution:30";
    let delivered = NativeAdmission::Delivered {
        agent_key: "ses_child".into(),
        execution_key: Some(key.into()),
    };
    assert_eq!(result, delivered);
    let running = seen
        .wait_for(|signals| {
            native_seen(signals, "ses_child").is_some_and(|obs| !obs.interactions.is_empty())
        })
        .await
        .unwrap()
        .clone();
    let child = native_seen(&running, "ses_child").unwrap();
    assert_eq!(child.execution.as_ref().unwrap().key, key);
    assert!(running.iter().any(
        |signal| matches!(signal,HarnessSignal::ExecutionState{agents,..} if !agents.is_empty())
    ));
    session
        .respond(
            child.interactions[0].request_id.clone(),
            InteractionReply::Approval(PermissionDecision::Allow),
        )
        .await
        .unwrap();
    assert_eq!(
        control
            .execute(child_op(
                "b",
                key,
                NativeAction::Steer { text: "two".into() }
            ))
            .await,
        delivered
    );
    session.interrupt().await.unwrap();
    let ended = seen
        .wait_for(|signals| {
            native_seen(signals, "ses_child")
                .and_then(|obs| obs.execution.as_ref())
                .is_some_and(|run| run.key == key && run.state == NativeExecutionState::Stopped)
        })
        .await
        .unwrap()
        .clone();
    assert_eq!(settled(&ended), [&TurnOutcome::Completed]);
    assert!(
        native_seen(&ended, "ses_child")
            .unwrap()
            .interactions
            .is_empty()
    );
    assert_eq!(
        requests(&direct.log())
            .iter()
            .filter(|request| request.path == "/api/session/ses_child/prompt")
            .count(),
        2
    );
    session.close().await;
}

#[tokio::test]
async fn an_unanswered_child_prompt_is_checked_by_its_original_id_and_never_reposted() {
    use minicode_harness::api::{NativeAction, NativeAdmission};
    for found in [true, false] {
        let direct = Direct::new();
        let path = direct.lab.scenario("43-idle-stop-background");
        let mut steps = safe_input::qualify_safe_input_scenario(&path);
        steps.truncate(steps.len() - 3);
        let id = "msg_minicode_native_61";
        steps.extend([
            child_prompt(&direct, id, "once"),
            json!({"http_respond":{"status":500,"body":{}}}),
        ]);
        steps.extend(gap_http(
            &direct,
            &format!("/api/session/ses_child/message/{id}"),
            200,
            json!({"type":"user","id":if found {id} else {"msg_other"}}),
        ));
        safe_input::write_safe_input_scenario(&path, &steps);
        let opened = open(direct.lab.request("direct", &path, model(), Start::Fresh))
            .await
            .unwrap();
        let session = opened.session;
        let mut seen = collect(opened.signals);
        assert_eq!(
            session.submit(prompt("contract turn")).await,
            Admission::Accepted
        );
        wait_for(&mut seen, is_settled).await;
        let admission = session
            .native_agents()
            .unwrap()
            .execute(child_op(
                "a",
                "ses_1:call_agent",
                NativeAction::Steer {
                    text: "once".into(),
                },
            ))
            .await;
        if found {
            assert_eq!(
                admission,
                NativeAdmission::Delivered {
                    agent_key: "ses_child".into(),
                    execution_key: None
                }
            );
        } else {
            assert!(
                matches!(admission, NativeAdmission::Uncertain { .. }),
                "{admission:?}"
            );
        }
        assert_eq!(
            requests(&direct.log())
                .iter()
                .filter(|request| request.path == "/api/session/ses_child/prompt")
                .count(),
            1
        );
        session.close().await;
    }
}

#[tokio::test]
async fn a_native_stop_and_approval_reach_one_background_subagent() {
    use minicode_harness::api::{
        NativeAction, NativeAdmission, NativeAgentOperation, NativeRefusal,
    };
    use minicode_protocol::sessions::{
        NativeControlProfile, NativeExecutionState, NativeInteractionKind,
    };
    let direct = Direct::new();
    let mut request = direct.request("42-native-subagent-stop", model(), Start::Fresh);
    request
        .env
        .0
        .insert("MINICODE_TEST_PAUSE".into(), NATIVE_PAUSE.into());
    let opened = open(request).await.expect("open");
    let mut seen = collect(opened.signals);
    let session = opened.session;
    assert_eq!(
        session.submit(prompt("contract turn")).await,
        Admission::Accepted
    );
    wait_for(&mut seen, is_settled).await;
    std::fs::write(
        direct.lab.path(&format!("pause/{NATIVE_PAUSE}.release")),
        b"",
    )
    .expect("release the fake");
    let signals = seen
        .wait_for(|signals| {
            native_seen(signals, "ses_child")
                .is_some_and(|observation| !observation.interactions.is_empty())
        })
        .await
        .expect("the stream")
        .clone();
    assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
    let child = native_seen(&signals, "ses_child").unwrap().clone();
    assert_eq!(child.call_id.as_deref(), Some("ses_1:call_agent"));
    assert_eq!(child.name.as_deref(), Some("Investigate auth"));
    assert_eq!(child.agent_type.as_deref(), Some("general"));
    assert_eq!(child.profile, NativeControlProfile::StopOnly);
    let run = child.execution.clone().unwrap();
    assert_eq!(
        (run.key.as_str(), run.state),
        ("ses_1:call_agent", NativeExecutionState::Running)
    );
    let asked = &child.interactions[0];
    assert_eq!(asked.kind, NativeInteractionKind::Approval);
    assert!(!signals.iter().any(|signal| matches!(
        signal,
        HarnessSignal::Event(HarnessEvent::ApprovalRequested { .. })
    )));
    session
        .respond(
            asked.request_id.clone(),
            InteractionReply::Approval(PermissionDecision::Allow),
        )
        .await
        .unwrap();
    let control = session
        .native_agents()
        .expect("OpenCode controls subagents");
    let op = |execution: &str, action| NativeAgentOperation {
        operation_id: "op-1".into(),
        agent_key: "ses_child".into(),
        execution_key: execution.into(),
        action,
    };
    assert!(matches!(
        control
            .execute(op(
                "ses_1:call_agent",
                NativeAction::Steer { text: "hi".into() }
            ))
            .await,
        NativeAdmission::Refused {
            reason: NativeRefusal::Unsupported,
            ..
        }
    ));
    assert!(matches!(
        control
            .execute(op("ses_1:old_call", NativeAction::Stop))
            .await,
        NativeAdmission::Refused {
            reason: NativeRefusal::Stale,
            ..
        }
    ));
    assert_eq!(
        control
            .execute(op("ses_1:call_agent", NativeAction::Stop))
            .await,
        NativeAdmission::Accepted
    );
    let signals = seen
        .wait_for(|signals| {
            native_seen(signals, "ses_child").is_some_and(|observation| {
                observation.execution.as_ref().map(|run| run.state)
                    == Some(NativeExecutionState::Stopped)
            })
        })
        .await
        .expect("the stream")
        .clone();
    assert!(
        native_seen(&signals, "ses_child")
            .unwrap()
            .interactions
            .is_empty()
    );
    let log = direct.log();
    let paths: Vec<&str> = requests(&log)
        .iter()
        .map(|request| request.path.as_str())
        .collect();
    assert!(!paths.contains(&ABORT_PATH), "{paths:?}");
    assert!(
        paths.contains(&"/api/session/ses_child/interrupt"),
        "{paths:?}"
    );
    session.close().await;
}

fn gap_opening_after(direct: &Direct, frames: Vec<Value>) -> Vec<Value> {
    let mut steps = gap_opening(direct);
    let close = steps.iter().position(is_sse_close).expect("the drop");
    steps.splice(close..close, frames);
    steps
}

fn child_created() -> Value {
    json!({"sse_emit": {"type": "session.created",
        "data": {"sessionID": "ses_child", "parentID": "ses_1"}}})
}

fn background_agent() -> Vec<Value> {
    let tool = |kind: &str, fields: Value| {
        let mut data = json!({"sessionID": "ses_1", "id": "call_agent"});
        data.as_object_mut()
            .expect("an object")
            .extend(fields.as_object().expect("an object").clone());
        json!({"sse_emit": {"type": format!("session.tool.{kind}"), "data": data}})
    };
    let running = json!({"sessionID": "ses_child", "status": "running"});
    vec![
        child_created(),
        tool("input.started", json!({"name": "subagent"})),
        tool(
            "called",
            json!({"name": "subagent", "input": {"agent": "general", "prompt": "Investigate",
                "description": "Investigate auth", "background": true}}),
        ),
        tool("progress", json!({"metadata": running})),
        tool(
            "success",
            json!({"content": [{"type": "text", "text": "In the background."}],
                "metadata": running}),
        ),
    ]
}

async fn known_again(seen: &mut watch::Receiver<Vec<HarnessSignal>>) -> Vec<HarnessSignal> {
    tokio::time::timeout(
        TIMEOUT,
        seen.wait_for(|signals| {
            last_known(signals) == Some(true)
                && signals.iter().any(|signal| {
                    matches!(signal, HarnessSignal::ExecutionState { known: false, .. })
                })
        }),
    )
    .await
    .expect("execution is known again")
    .expect("the stream")
    .clone()
}

fn resolved_cancelled(signal: &HarnessSignal, id: &str) -> bool {
    match signal {
        HarnessSignal::Event(HarnessEvent::ApprovalResolved {
            request_id,
            decision: ApprovalDecision::Cancelled,
        }) => request_id.0 == id,
        HarnessSignal::Event(HarnessEvent::QuestionResolved {
            request_id,
            decision: QuestionDecision::Cancelled,
        }) => request_id.0 == id,
        _ => false,
    }
}

fn lost_row(signals: &[HarnessSignal]) -> bool {
    events(signals).iter().any(|event| {
        matches!(event, HarnessEvent::ToolUpdated { call_id, status, detail, .. }
            if call_id == "ses_1:call_agent"
                && status.as_deref() == Some("failed")
                && detail.as_deref() == Some(LOST_BACKGROUND))
    })
}

const LOST_BACKGROUND: &str =
    "Minicode lost its connection to OpenCode while this subagent ran, so its result is not shown.";

#[tokio::test]
async fn an_idle_turn_that_left_no_marker_settles_interrupted() {
    let direct = Direct::new();
    let mut steps = gap_opening(&direct);
    steps.extend(gap_active(&direct, json!({})));
    steps.extend(gap_page(
        &direct,
        first_page(),
        &[assistant_said("msg_a", "Partly"), the_prompt()],
        Some("c2"),
    ));
    steps.extend(gap_none(&direct));
    let (session, mut seen) = gap_session(&direct, &steps, "").await;
    let signals = gap_settled(&mut seen).await;
    assert_eq!(settled(&signals), [&TurnOutcome::Cancelled]);
    assert_eq!(said(&signals), "Partly");
    session.close().await;
}

#[tokio::test]
async fn no_marker_after_a_partial_recovery_keeps_the_status_path() {
    for case in ["start not found", "list route missing"] {
        let direct = Direct::new();
        let mut steps = gap_opening(&direct);
        steps.extend(gap_active(&direct, json!({})));
        if case == "start not found" {
            steps.extend(gap_page(
                &direct,
                first_page(),
                &[assistant_said("msg_a", "Partly")],
                None,
            ));
            steps.extend(gap_none(&direct));
        } else {
            steps.extend(gap_page(
                &direct,
                first_page(),
                &[assistant_said("msg_a", "Partly"), the_prompt()],
                Some("c2"),
            ));
            steps.extend(gap_http(
                &direct,
                "/api/session/ses_1/permission",
                200,
                json!([]),
            ));
            steps.extend(gap_http(&direct, "/api/session/ses_1/form", 404, json!({})));
        }
        let (session, mut seen) = gap_session(&direct, &steps, "").await;
        let signals = gap_settled(&mut seen).await;
        assert_eq!(settled(&signals), [&TurnOutcome::Completed], "{case}");
        assert_eq!(last_known(&signals), Some(false), "{case}");
        session.close().await;
    }
}

#[tokio::test]
async fn a_request_no_longer_listed_is_withdrawn() {
    for (who, running) in [("ses_1", false), ("ses_child", true), ("ses_child", false)] {
        let direct = Direct::new();
        let asked =
            |kind: &str, request: Value| json!({"sse_emit": {"type": kind, "data": request}});
        let mut steps = gap_opening_after(
            &direct,
            vec![
                child_created(),
                asked("permission.asked", permission_asked(who, "per_old")),
                asked("form.created", json!({"form": form_asked(who, "frm_old")})),
            ],
        );
        let active = if running {
            json!({"ses_1": {"type": "running"}, "ses_child": {"type": "running"}})
        } else {
            json!({"ses_1": {"type": "running"}})
        };
        steps.extend(gap_active(&direct, active));
        steps.extend(gap_page(&direct, first_page(), &[the_prompt()], Some("c2")));
        steps.extend(gap_none(&direct));
        if running {
            steps.extend(gap_lists(&direct, "ses_child", json!([]), json!([])));
        }
        steps.extend([json!({"pause": "opencode.withdrawn"}), live_end()]);
        let (session, mut seen) = gap_session(&direct, &steps, "opencode.withdrawn").await;
        let signals = wait_for(&mut seen, |signal| resolved_cancelled(signal, "frm_old")).await;
        assert!(
            signals
                .iter()
                .any(|signal| resolved_cancelled(signal, "per_old")),
            "{who} {running}: {signals:#?}"
        );
        session
            .respond(
                RequestId("per_old".into()),
                InteractionReply::Approval(PermissionDecision::Allow),
            )
            .await
            .expect_err("nothing to answer");
        gap_release(&direct, "opencode.withdrawn");
        let signals = gap_settled(&mut seen).await;
        assert_eq!(settled(&signals), [&TurnOutcome::Completed], "{who}");
        let log = direct.log();
        assert!(
            !requests(&log)
                .iter()
                .any(|request| request.path.ends_with("/reply")),
            "{who} {running}: the withdrawn request got no reply"
        );
        session.close().await;
    }
}

#[tokio::test]
async fn a_request_opened_during_the_read_survives_it() {
    let direct = Direct::new();
    let mut steps = gap_opening_after(
        &direct,
        vec![json!({"sse_emit": {"type": "permission.asked",
            "data": permission_asked("ses_1", "per_old")}})],
    );
    steps.extend(gap_active(&direct, json!({"ses_1": {"type": "running"}})));
    steps.extend(gap_page(&direct, first_page(), &[the_prompt()], Some("c2")));
    let mut lists = gap_none(&direct);
    let answer = lists.remove(1);
    steps.push(lists.remove(0));
    steps.push(json!({"sse_emit": {"type": "permission.asked",
        "data": permission_asked("ses_1", "per_new")}}));
    steps.push(json!({"pause": "opencode.list-race"}));
    steps.push(answer);
    steps.extend(lists);
    steps.extend(gap_active(&direct, json!({"ses_1": {"type": "running"}})));
    let mut reply = gap_http(
        &direct,
        "/api/session/ses_1/permission/per_new/reply",
        200,
        json!(true),
    );
    reply[0]["expect_http"]["method"] = json!("POST");
    steps.extend(reply);
    steps.push(live_end());
    let (session, mut seen) = gap_session(&direct, &steps, "opencode.list-race").await;
    wait_for(&mut seen, |signal| {
        matches!(signal, HarnessSignal::Event(HarnessEvent::ApprovalRequested { request_id, .. })
            if request_id.0 == "per_new")
    })
    .await;
    gap_release(&direct, "opencode.list-race");
    wait_for(&mut seen, |signal| resolved_cancelled(signal, "per_old")).await;
    session
        .respond(
            RequestId("per_new".into()),
            InteractionReply::Approval(PermissionDecision::Allow),
        )
        .await
        .expect("the new request still waits");
    let signals = gap_settled(&mut seen).await;
    assert!(
        !signals
            .iter()
            .any(|signal| resolved_cancelled(signal, "per_new")),
        "{signals:#?}"
    );
    assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
    session.close().await;
}

#[tokio::test]
async fn a_background_subagents_request_no_longer_listed_leaves_its_record() {
    let direct = Direct::new();
    let mut frames = background_agent();
    frames.push(live_end());
    frames.push(json!({"pause": "opencode.turn-over"}));
    frames.push(json!({"sse_emit": {"type": "permission.asked",
        "data": permission_asked("ses_child", "per_child")}}));
    let mut steps = gap_opening_after(&direct, frames);
    steps.extend(gap_active(
        &direct,
        json!({"ses_child": {"type": "running"}}),
    ));
    steps.extend(gap_none(&direct));
    steps.extend(gap_lists(&direct, "ses_child", json!([]), json!([])));
    let (session, mut seen) = gap_session(&direct, &steps, "opencode.turn-over").await;
    gap_settled(&mut seen).await;
    gap_release(&direct, "opencode.turn-over");
    let signals = known_again(&mut seen).await;
    assert!(
        signals.iter().any(|signal| matches!(signal,
            HarnessSignal::NativeAgent(observation) if !observation.interactions.is_empty())),
        "the request showed first: {signals:#?}"
    );
    let child = native_seen(&signals, "ses_child").expect("the record");
    assert!(child.interactions.is_empty(), "{child:#?}");
    assert!(!lost_row(&signals), "it still runs: {signals:#?}");
    session.close().await;
}

#[tokio::test]
async fn a_background_subagent_gone_after_a_recovery_settles_lost() {
    use minicode_protocol::sessions::NativeExecutionState;
    for turn_over in [true, false] {
        let direct = Direct::new();
        let mut frames = background_agent();
        if turn_over {
            frames.push(live_end());
        }
        let mut steps = gap_opening_after(&direct, frames);
        if turn_over {
            steps.extend(gap_active(&direct, json!({})));
        } else {
            steps.extend(gap_active(&direct, json!({"ses_1": {"type": "running"}})));
            steps.extend(gap_page(&direct, first_page(), &[the_prompt()], Some("c2")));
        }
        steps.extend(gap_none(&direct));
        if !turn_over {
            steps.push(json!({"pause": "opencode.lost"}));
            steps.push(live_end());
        }
        let (session, mut seen) = gap_session(&direct, &steps, "opencode.lost").await;
        let signals = known_again(&mut seen).await;
        assert!(lost_row(&signals), "{turn_over}: {signals:#?}");
        let child = native_seen(&signals, "ses_child").expect("the record");
        assert_eq!(
            child.execution.as_ref().map(|run| run.state),
            Some(NativeExecutionState::Interrupted),
            "{turn_over}"
        );
        let running = signals.iter().rev().find_map(|signal| match signal {
            HarnessSignal::ExecutionState { running, .. } => Some(running.clone()),
            _ => None,
        });
        assert_eq!(running, Some(Vec::new()), "{turn_over}");
        if !turn_over {
            gap_release(&direct, "opencode.lost");
            let signals = gap_settled(&mut seen).await;
            assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
        }
        session.close().await;
    }
}

#[tokio::test]
async fn a_background_subagent_still_running_after_a_recovery_stays() {
    let direct = Direct::new();
    let mut frames = background_agent();
    frames.push(live_end());
    let mut steps = gap_opening_after(&direct, frames);
    steps.extend(gap_active(
        &direct,
        json!({"ses_child": {"type": "running"}}),
    ));
    steps.extend(gap_none(&direct));
    steps.extend(gap_lists(&direct, "ses_child", json!([]), json!([])));
    let (session, mut seen) = gap_session(&direct, &steps, "").await;
    let signals = known_again(&mut seen).await;
    assert!(!lost_row(&signals), "{signals:#?}");
    let running = signals.iter().rev().find_map(|signal| match signal {
        HarnessSignal::ExecutionState { running, .. } => Some(running.clone()),
        _ => None,
    });
    assert_eq!(running, Some(vec!["ses_1:call_agent".to_owned()]));
    session.close().await;
}

#[tokio::test]
async fn a_background_subagent_started_during_the_read_isnt_lost() {
    let direct = Direct::new();
    let mut steps = gap_opening(&direct);
    steps.extend(gap_active(&direct, json!({"ses_1": {"type": "running"}})));
    let mut page = gap_page(&direct, first_page(), &[the_prompt()], Some("c2"));
    let answer = page.pop().expect("the answer");
    steps.extend(page);
    steps.extend(background_agent());
    steps.push(json!({"pause": "opencode.agent-race"}));
    steps.push(answer);
    steps.extend(gap_none(&direct));
    steps.extend(gap_active(
        &direct,
        json!({"ses_1": {"type": "running"}, "ses_child": {"type":"running"}}),
    ));
    steps.extend(gap_page(&direct, first_page(), &[the_prompt()], Some("c2")));
    steps.extend(gap_none(&direct));
    steps.extend(gap_lists(&direct, "ses_child", json!([]), json!([])));
    steps.push(json!({"pause":"opencode.agent-refreshed"}));
    steps.push(live_end());
    let (session, mut seen) = gap_session(
        &direct,
        &steps,
        "opencode.agent-race,opencode.agent-refreshed",
    )
    .await;
    wait_for(&mut seen, |signal| {
        matches!(signal, HarnessSignal::NativeAgent(observation) if observation.key == "ses_child")
    })
    .await;
    gap_release(&direct, "opencode.agent-race");
    let refreshed = known_again(&mut seen).await;
    assert!(!lost_row(&refreshed));
    gap_release(&direct, "opencode.agent-refreshed");
    let signals = gap_settled(&mut seen).await;
    assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
    assert!(!lost_row(&signals), "{signals:#?}");
    session.close().await;
}
