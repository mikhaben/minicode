use super::*;
use minicode_app_client::rules::agent_tree::AgentTreeRow;

fn idle(id: &str, created_at: i64) -> ChildAgent {
    let summary = json!({
        "id": id, "projectId": "p1", "app": "minicode", "harness": "claude", "title": format!("Agent {id}"),
        "cwd": "/tmp/p1", "status": "idle", "createdAt": created_at, "updatedAt": created_at, "revision": 1,
        "model": "claude:opus", "runtimeMode": "supervised", "parentSessionId": "s1",
    });
    let summary = serde_json::from_value(summary).expect("a child summary");
    ChildAgent {
        row: AgentTreeRow::of_summary(id.to_owned(), &summary),
    }
}

fn report_from(from: &str) -> Value {
    json!({ "version": 1, "kind": "outcome", "status": "settled", "from": from, "to": "s1", "body": format!("{from} finished the work") })
}

fn reports(froms: &[&str]) -> HostSession {
    let messages: Vec<Value> = froms.iter().map(|from| report_from(from)).collect();
    session(json!([
        { "role": "user", "id": "u1", "text": "Start", "startedAt": 1000 },
        { "role": "assistant", "id": "a1", "text": "Started" },
        { "role": "user", "id": "r1", "text": "report", "startedAt": 2000, "agentMessages": messages },
        { "role": "assistant", "id": "a2", "text": "Read the report" }
    ]))
}

#[gpui::test]
fn reports_whose_senders_all_have_rows_draw_nothing(cx: &mut TestAppContext) {
    let mut transcript = Transcript::default();
    transcript.sync(&reports(&["rowed"]));
    transcript.set_child_agents(vec![idle("rowed", 1500)]);
    let (_, cx) = mount_host(transcript, cx);
    assert!(cx.debug_bounds("user:r1-report-0").is_none());
    assert!(cx.debug_bounds("bubble-user:r1").is_none());
    cx.debug_bounds("reply-a2")
        .expect("the reply to the reports keeps its own run");
}

#[gpui::test]
fn an_agent_delivery_stays_outlined_until_the_harness_acknowledges_its_input(
    cx: &mut TestAppContext,
) {
    let delivery = json!({
        "version": 1, "kind": "task", "deliveryId": "queued-task",
        "from": "parent", "to": "s1", "body": "Check the retry path."
    });
    let queued_turn = |turn: Value| {
        json!({
            "role": "user", "id": "dequeued", "text": "raw harness envelope",
            "startedAt": 1000, "agentMessages": [delivery], "turn": turn
        })
    };
    let direct = |accepted_at: Option<i64>| {
        let mut steer = delivery.clone();
        steer["kind"] = json!("message");
        json!({
            "role": "user", "id": "steer", "text": "raw harness envelope",
            "dispatchedAt": 1100, "acceptedAt": accepted_at, "agentMessages": [steer]
        })
    };
    let before_dispatch = queued_turn(json!({"runId":"run-task","state":"running"}));
    let submitted = queued_turn(json!({"runId":"run-task","state":"running","dispatchedAt":1010}));
    let refused = queued_turn(json!({
        "runId":"run-task", "state":"failed", "error":"startup refused",
        "dispatchedAt":1010, "endedAt":1020
    }));
    let acknowledged = queued_turn(json!({
        "runId":"run-task", "state":"running", "dispatchedAt":1010, "acceptedAt":1030
    }));
    let mut legacy = queued_turn(json!({"runId":"old-run","state":"settled"}));
    legacy["agentMessages"][0]
        .as_object_mut()
        .expect("legacy packet")
        .remove("deliveryId");

    let mut transcript = Transcript::default();
    transcript.sync(&session(json!([before_dispatch])));
    let (host, cx) = mount_host(transcript, cx);
    let ghost = "bubble-agent-message:queued-task-pending";
    let before_dispatch_bounds = cx.debug_bounds(ghost);
    let before_dispatch_outline = before_dispatch_bounds.is_some();
    let render = |block, cx: &mut VisualTestContext| {
        host.update(cx, |host, cx| {
            host.transcript.sync(&session(json!([block])));
            cx.notify();
        });
        minicode_launch::testing::render_frame(cx);
    };
    render(submitted, cx);
    let submitted_outline = cx.debug_bounds(ghost).is_some();
    render(refused, cx);
    let refused_outline = cx.debug_bounds(ghost).is_some();
    assert_eq!(
        (before_dispatch_outline, submitted_outline, refused_outline),
        (true, true, true),
        "a dequeued turn's start time is present before admission and survives refusal"
    );

    render(acknowledged, cx);
    assert!(cx.debug_bounds(ghost).is_none());
    let accepted_bounds = cx
        .debug_bounds("bubble-agent-message:queued-task")
        .expect("acknowledged agent bubble");
    assert_eq!(
        accepted_bounds.left(),
        before_dispatch_bounds.expect("pending agent bubble").left()
    );
    let accepted_sender = cx
        .debug_bounds("agent-message:queued-task-sender")
        .expect("acknowledged agent sender");
    assert_eq!(accepted_sender.left(), accepted_bounds.left());
    render(direct(None), cx);
    assert!(cx.debug_bounds(ghost).is_some());
    render(direct(Some(1130)), cx);
    assert!(cx.debug_bounds(ghost).is_none());
    assert!(
        cx.debug_bounds("bubble-agent-message:queued-task")
            .is_some()
    );
    render(legacy, cx);
    assert!(cx.debug_bounds("bubble-user:dequeued").is_some());
    assert!(cx.debug_bounds("bubble-user:dequeued-pending").is_none());
}

#[gpui::test]
fn a_grouped_coordination_turn_keeps_each_sender_and_copies_only_their_own_message(
    cx: &mut TestAppContext,
) {
    let host = session(json!([
        { "role": "user", "id": "earlier", "text": "A user message" },
        { "role": "assistant", "id": "reply", "text": "Understood" },
        { "role": "user", "id": "batch", "text": "raw harness envelope", "acceptedAt": 2000,
          "agentMessages": [
            { "version": 1, "kind": "notice", "coordination": "finding", "deliveryId": "finding-1", "from": "reviewer", "to": "s1", "body": "An untracked edge case" },
            { "version": 1, "kind": "notice", "coordination": "question", "deliveryId": "question-1", "from": "tester", "to": "s1", "body": "Which target should I use?" },
            report_from("reviewer")
          ] },
        { "role": "assistant", "id": "after", "text": "I read both" }
    ]));
    let mut transcript = Transcript::default();
    transcript.sync(&host);
    transcript.set_child_agents(vec![idle("reviewer", 1500)]);
    transcript.set_senders(HashMap::from([
        (
            "reviewer".to_owned(),
            AgentSender {
                title: "Reviewer".into(),
                harness: "claude".parse().expect("a harness"),
                row_id: "reviewer".into(),
                running: false,
            },
        ),
        (
            "tester".to_owned(),
            AgentSender {
                title: "Tester".into(),
                harness: "claude".parse().expect("a harness"),
                row_id: "tester".into(),
                running: false,
            },
        ),
    ]));
    let (host, cx) = mount_host(transcript, cx);
    let user = cx.debug_bounds("bubble-user:earlier").expect("user bubble");
    let mut left = None;
    for (bubble, sender, copy, from) in [
        (
            "bubble-agent-message:finding-1",
            "agent-message:finding-1-sender",
            "agent-message:finding-1-copy",
            "reviewer",
        ),
        (
            "bubble-agent-message:question-1",
            "agent-message:question-1-sender",
            "agent-message:question-1-copy",
            "tester",
        ),
    ] {
        let bubble = cx.debug_bounds(bubble).expect("agent bubble");
        let sender = cx.debug_bounds(sender).expect("sender pill");
        assert!(bubble.left() < user.left());
        assert_eq!(sender.left(), bubble.left());
        assert_eq!(bubble.left(), *left.get_or_insert(bubble.left()));
        assert!(sender.bottom() <= bubble.top());
        cx.simulate_click(sender.center(), Modifiers::none());
        assert_eq!(
            host.read_with(cx, |host, _| host.opened.last().cloned()),
            Some(from.into())
        );
        let copy = cx.debug_bounds(copy).expect("copy action");
        cx.simulate_click(copy.center(), Modifiers::none());
    }
    assert_eq!(
        host.read_with(cx, |host, _| host
            .seen
            .turn_copies
            .borrow()
            .iter()
            .map(|(_, text)| text.clone())
            .collect::<Vec<_>>()),
        vec!["An untracked edge case", "Which target should I use?"]
    );
    assert!(cx.debug_bounds("bubble-user:batch").is_none());
}

#[gpui::test]
fn terminal_unknown_passive_report_shows_delivery_uncertain_and_invalidates_when_turn_settles(
    cx: &mut TestAppContext,
) {
    let passive_finding = json!({
        "version": 1, "kind": "notice", "coordination": "finding", "policy": "passive",
        "deliveryId": "passive-unknown", "from": "worker", "to": "s1",
        "body": "Passive finding on unknown admission."
    });
    let live_steer = json!({
        "version": 1, "kind": "message", "coordination": "finding",
        "deliveryId": "steer-unacked", "from": "worker", "to": "s1",
        "body": "In-flight steer before turn settles."
    });
    let running = session(json!([
        {
            "role": "user", "id": "u1", "text": "Run check", "startedAt": 1000,
            "turn": { "runId": "run-1", "state": "running", "dispatchedAt": 1000, "acceptedAt": 1000 }
        },
        {
            "role": "user", "id": "steer-live", "text": "raw", "dispatchedAt": 1500,
            "actor": { "kind": "agent", "sessionId": "worker" },
            "agentMessages": [live_steer]
        }
    ]));
    let mut transcript = Transcript::default();
    transcript.sync(&running);
    let (host, view) = mount_host(transcript, cx);
    view.simulate_a11y_activation();
    view.update(|window, _| window.refresh());
    view.run_until_parked();

    let status_names = |view: &mut VisualTestContext| -> Vec<String> {
        view.update(|window, _| {
            minicode_ui::a11y::Tree::read(window)
                .expect("a11y tree")
                .controls()
                .into_iter()
                .filter(|control| control.role.eq_ignore_ascii_case("status"))
                .map(|control| control.name)
                .collect()
        })
    };
    assert_eq!(
        status_names(view),
        vec!["Awaiting acceptance".to_owned()],
        "in-flight unacknowledged steer on running turn stays Awaiting acceptance"
    );

    let settled_unknown = session(json!([
        {
            "role": "user", "id": "u1", "text": "Run check", "startedAt": 1000,
            "turn": { "runId": "run-1", "state": "failed", "error": "unknown admission", "dispatchedAt": 1000 }
        },
        {
            "role": "user", "id": "run-1:context", "text": "raw", "dispatchedAt": 1200,
            "actor": { "kind": "agent", "sessionId": "worker" },
            "agentMessages": [passive_finding]
        },
        {
            "role": "user", "id": "steer-live", "text": "raw", "dispatchedAt": 1500,
            "actor": { "kind": "agent", "sessionId": "worker" },
            "agentMessages": [live_steer]
        }
    ]));
    host.update(view, |host, cx| {
        host.transcript.sync(&settled_unknown);
        cx.notify();
    });
    view.update(|window, _| window.refresh());
    view.run_until_parked();
    assert_eq!(
        status_names(view),
        vec![
            "Delivery uncertain".to_owned(),
            "Delivery uncertain".to_owned(),
        ],
        "terminal unknown passive context block and settled unacked steer must show Delivery uncertain"
    );
}
