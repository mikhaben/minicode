use super::*;
use minicode_harness::api::{NativeAction, NativeAdmission};
use minicode_protocol::sessions::{NativeControlProfile, NativeExecutionState};

const ID: &str = "msg_minicode_native_61";
const CHILD: &str = "ses_child";
const GATE: &str = "opencode.child-recovery";

fn opening(direct: &Direct, running: bool) -> Vec<Value> {
    let path = direct.lab.scenario("43-idle-stop-background");
    let mut steps = safe_input::qualify_safe_input_scenario(&path);
    let end = steps.pop().unwrap();
    steps.truncate(steps.len() - 2);
    if !running {
        steps.push(end);
    }
    steps.extend([
        child_prompt(direct, ID, "check"),
        child_admission(ID),
        json!({"sse_close":{}}),
        json!({"sse_wait":{"path":"/api/event"}}),
    ]);
    steps
}

async fn ready(
    direct: &Direct,
    steps: &[Value],
    running: bool,
) -> (
    Arc<dyn HarnessSession>,
    watch::Receiver<Vec<HarnessSignal>>,
    String,
) {
    let (session, mut seen) = gap_session(direct, steps, GATE).await;
    let key = tokio::time::timeout(
        TIMEOUT,
        seen.wait_for(|signals| {
            !settled(signals).is_empty()
                && native_seen(signals, CHILD)
                    .and_then(|child| child.execution.as_ref())
                    .is_some_and(|run| run.state.live() == running)
        }),
    )
    .await
    .unwrap()
    .unwrap()
    .clone();
    let run = native_seen(&key, CHILD)
        .unwrap()
        .execution
        .as_ref()
        .unwrap();
    (session, seen, run.key.clone())
}

fn stop(direct: &Direct, steps: &mut Vec<Value>) {
    steps.extend([
        child_post(direct, "interrupt", None),
        json!({"http_respond":{"status":200,"body":{"interrupted":true}}}),
        child_frame("execution.interrupted", 35, json!({})),
    ]);
}

async fn stopped(
    direct: &Direct,
    session: &dyn HarnessSession,
    seen: &mut watch::Receiver<Vec<HarnessSignal>>,
) {
    session.interrupt().await.unwrap();
    let signals = tokio::time::timeout(
        TIMEOUT,
        seen.wait_for(|signals| {
            native_seen(signals, CHILD)
                .and_then(|child| child.execution.as_ref())
                .is_some_and(|run| run.state == NativeExecutionState::Stopped)
        }),
    )
    .await
    .expect("tree Stop reached the active child")
    .unwrap()
    .clone();
    assert_eq!(settled(&signals), [&TurnOutcome::Completed]);
    assert_eq!(
        requests(&direct.log())
            .iter()
            .filter(|r| r.path == "/api/session/ses_child/interrupt")
            .count(),
        1
    );
}

#[tokio::test]
async fn an_active_child_survives_exhausted_permission_reads_for_tree_stop() {
    let direct = Direct::new();
    let mut steps = opening(&direct, false);
    steps.extend(gap_active(&direct, json!({"ses_child":{"type":"running"}})));
    for _ in 0..3 {
        steps.extend(gap_http(
            &direct,
            "/api/session/ses_1/permission",
            503,
            json!({}),
        ));
    }
    steps.push(json!({"pause":GATE}));
    stop(&direct, &mut steps);
    steps.insert(
        steps.len() - 1,
        child_frame("inbox.delivered", 34, json!({"inboxID":ID})),
    );
    let (session, mut seen, key) = ready(&direct, &steps, false).await;
    let submitted = session.native_agents().unwrap().execute(child_op(
        "a",
        &key,
        NativeAction::Start {
            text: "check".into(),
        },
    ));
    let check = async {
        let reached = direct.lab.path(&format!("pause/{GATE}.reached"));
        tokio::task::spawn_blocking(move || crate::support::daemon::wait_for_file(&reached))
            .await
            .unwrap();
        let signals = seen.borrow().clone();
        gap_release(&direct, GATE);
        let child = native_seen(&signals, CHILD).unwrap();
        assert_eq!(child.profile, NativeControlProfile::ReadOnly);
        assert_eq!(
            child.execution.as_ref().unwrap().state,
            NativeExecutionState::Unknown
        );
        assert!(
            signals
                .iter()
                .rev()
                .find_map(|signal| match signal {
                    HarnessSignal::ExecutionState { agents, .. } => Some(agents),
                    _ => None,
                })
                .is_some_and(|agents| agents == &["ses_1:call_agent"])
        );
        stopped(&direct, session.as_ref(), &mut seen).await;
    };
    let (result, ()) = tokio::time::timeout(TIMEOUT, async { tokio::join!(submitted, check) })
        .await
        .unwrap();
    assert_eq!(
        result,
        NativeAdmission::Delivered {
            agent_key: CHILD.into(),
            execution_key: None
        }
    );
    session.close().await;
}

#[tokio::test]
async fn an_idle_root_rereads_a_stale_absence_without_losing_the_new_child_from_tree_stop() {
    let direct = Direct::new();
    let mut steps = opening(&direct, true);
    steps.extend(gap_active(&direct, json!({})));
    let mut lists = gap_none(&direct);
    let last = lists.pop().unwrap();
    steps.extend(lists);
    steps.extend([
        child_frame("execution.started", 33, json!({})),
        child_frame("inbox.delivered", 34, json!({"inboxID":ID})),
        json!({"pause":GATE}),
        last,
    ]);
    steps.extend(gap_active(&direct, json!({"ses_child":{"type":"running"}})));
    steps.extend(gap_none(&direct));
    steps.extend(gap_lists(&direct, CHILD, json!([]), json!([])));
    stop(&direct, &mut steps);
    let (session, mut seen, key) = ready(&direct, &steps, true).await;
    let op = child_op(
        "a",
        &key,
        NativeAction::Steer {
            text: "check".into(),
        },
    );
    let sent = tokio::time::timeout(TIMEOUT, session.native_agents().unwrap().execute(op))
        .await
        .unwrap();
    let newer = "ses_child:execution:33";
    assert_eq!(
        sent,
        NativeAdmission::Delivered {
            agent_key: CHILD.into(),
            execution_key: Some(newer.into())
        }
    );
    gap_release(&direct, GATE);
    let signals = known_again(&mut seen).await;
    assert!(
        !lost_row(&signals),
        "the old absence interrupted a newer execution"
    );
    let running = native_seen(&signals, CHILD)
        .unwrap()
        .execution
        .as_ref()
        .unwrap();
    assert_eq!(running.key, newer);
    assert_eq!(running.state, NativeExecutionState::Running);
    assert_eq!(
        requests(&direct.log())
            .iter()
            .filter(|r| r.path == "/api/session/active")
            .count(),
        2
    );
    stopped(&direct, session.as_ref(), &mut seen).await;
    session.close().await;
}

#[tokio::test]
async fn streaming_root_text_does_not_repeat_history_or_hide_another_childs_permission() {
    let direct = Direct::new();
    let mut frames = background_agent();
    for mut frame in background_agent() {
        let data = &mut frame["sse_emit"]["data"];
        if data["sessionID"] == CHILD {
            data["sessionID"] = json!("ses_waiting");
        } else {
            data["id"] = json!("call_waiting");
            if let Some(metadata) = data.get_mut("metadata") {
                metadata["sessionID"] = json!("ses_waiting");
            }
        }
        frames.push(frame);
    }
    let mut steps = gap_opening_after(&direct, frames);
    let active = json!({"ses_1":{"type":"running"},"ses_waiting":{"type":"running"}});
    steps.extend(gap_active(&direct, active.clone()));
    let delta = |text| {
        json!({"sse_emit":{"type":"session.text.delta","data":{
            "sessionID":"ses_1","assistantMessageID":"msg_a","ordinal":0,"delta":text
        }}})
    };
    let mut page = gap_page(&direct, first_page(), &[the_prompt()], Some("c2"));
    page.insert(1, delta("Still "));
    steps.extend(page);
    steps.extend(gap_none(&direct));
    let mut lists = gap_lists(
        &direct,
        "ses_waiting",
        json!([permission_asked("ses_waiting", "per_wait")]),
        json!([]),
    );
    let answer = lists.pop().unwrap();
    steps.extend(lists);
    steps.extend([delta("working"), json!({"pause":GATE}), answer]);
    let mut status = gap_active(&direct, active);
    status.insert(1, delta("..."));
    status.insert(2, json!({"pause":"opencode.status-race"}));
    steps.extend(status);
    let mut reply = gap_http(
        &direct,
        "/api/session/ses_waiting/permission/per_wait/reply",
        200,
        json!(true),
    );
    reply[0]["expect_http"]["method"] = json!("POST");
    reply[0]["expect_http"]["body"] = json!({"decision":"once"});
    steps.extend(reply);
    steps.push(live_end());
    let (session, mut seen) = gap_session(
        &direct,
        &steps,
        "opencode.child-recovery,opencode.status-race",
    )
    .await;
    tokio::time::timeout(
        TIMEOUT,
        seen.wait_for(|signals| said(signals) == "Still working"),
    )
    .await
    .unwrap()
    .unwrap();
    gap_release(&direct, GATE);
    let signals = tokio::time::timeout(
        TIMEOUT,
        seen.wait_for(|signals| said(signals) == "Still working..."),
    )
    .await
    .expect("fresh root text reached the status read")
    .unwrap()
    .clone();
    gap_release(&direct, "opencode.status-race");
    assert!(lost_row(&signals), "root text deferred the lost child");
    assert!(signals.iter().any(|signal| matches!(signal,
        HarnessSignal::Event(HarnessEvent::ApprovalRequested { request_id, .. }) if request_id.0 == "per_wait")),
        "root text deferred the surviving child's permission");
    assert!(
        native_seen(&signals, "ses_waiting")
            .unwrap()
            .execution
            .as_ref()
            .unwrap()
            .state
            .live()
    );
    session
        .respond(
            RequestId("per_wait".into()),
            InteractionReply::Approval(PermissionDecision::Allow),
        )
        .await
        .unwrap();
    let ended = gap_settled(&mut seen).await;
    assert_eq!(settled(&ended), [&TurnOutcome::Completed]);
    let log = direct.log();
    let reads = |route: &str| {
        requests(&log)
            .into_iter()
            .filter(|r| r.path == route)
            .count()
    };
    assert_eq!(reads("/api/session/active"), 2);
    assert_eq!(reads("/api/session/ses_1/message"), 1);
    assert_eq!(reads("/api/session/ses_waiting/permission"), 1);
    session.close().await;
}
