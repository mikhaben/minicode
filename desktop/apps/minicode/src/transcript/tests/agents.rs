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

fn sender(id: &str, title: &str) -> (String, AgentSender) {
    (
        id.to_owned(),
        AgentSender {
            title: title.to_owned(),
            harness: "claude".parse().expect("a harness"),
            row_id: id.to_owned(),
            running: false,
        },
    )
}

fn outcome(delivery: &str, from: &str, status: &str, body: &str) -> Value {
    json!({ "version": 1, "kind": "outcome", "status": status, "deliveryId": delivery,
        "from": from, "to": "s1", "body": body })
}

fn read_steer(id: &str, messages: Vec<Value>) -> Value {
    json!({ "role": "user", "id": id, "text": "raw", "dispatchedAt": 1100, "acceptedAt": 1200,
        "agentMessages": messages })
}

fn names(cx: &mut VisualTestContext, role: &str) -> Vec<String> {
    cx.update(|window, _| window.refresh());
    cx.run_until_parked();
    cx.update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("a11y tree")
        .controls()
        .into_iter()
        .filter(|control| control.role.eq_ignore_ascii_case(role))
        .map(|control| control.name)
        .collect()
}

#[gpui::test]
fn a_read_report_stays_as_one_line_and_expands_to_its_text(cx: &mut TestAppContext) {
    let mut host = reports(&[]);
    let body = "Status: DONE.\nAll nine moves are in.\n\nCommitted on **feat/moves**.";
    host.session.blocks[2] = Arc::new(
        serde_json::from_value(read_steer(
            "r1",
            vec![outcome("moves", "octopus", "settled", body)],
        ))
        .expect("a report block"),
    );
    let mut transcript = Transcript::default();
    transcript.sync(&host);
    transcript.set_child_agents(vec![idle("octopus", 1500)]);
    transcript.set_senders(HashMap::from([sender(
        "octopus",
        "Octopus moves (Opus High)",
    )]));
    let (host, cx) = mount_host(transcript, cx);
    let bubble = "bubble-agent-message:moves";
    let line = cx.debug_bounds(bubble).expect("the read report");
    assert_eq!(line.size.height, px(USER_LINE + 14.), "one line of text");
    assert!(
        cx.debug_bounds("bubble-agent-message:moves-pending")
            .is_none()
    );
    assert!(cx.debug_bounds("agent-talks-heading").is_none());

    let more = cx
        .debug_bounds("agent-message:moves-more")
        .expect("more text waits behind the line");
    assert!(line.contains(&more.center()), "more sits inside the bubble");
    cx.simulate_click(more.center(), Modifiers::none());
    minicode_launch::testing::render_frame(cx);
    let open = cx.debug_bounds(bubble).expect("the open report");
    assert!(open.size.height > line.size.height + px(USER_LINE));
    let less = cx
        .debug_bounds("agent-message:moves-more")
        .expect("less closes it");
    cx.simulate_click(less.center(), Modifiers::none());
    minicode_launch::testing::render_frame(cx);
    assert_eq!(cx.debug_bounds(bubble), Some(line));

    let copy = cx.debug_bounds("agent-message:moves-copy").expect("copy");
    cx.simulate_click(copy.center(), Modifiers::none());
    assert_eq!(
        host.read_with(cx, |host, _| host.seen.turn_copies.borrow()[0].1.clone()),
        body,
        "copy keeps the message as it was sent"
    );
}

#[gpui::test]
fn a_short_message_offers_no_more_and_a_long_line_does(cx: &mut TestAppContext) {
    let long = "The new walk start works on every pet in the shop ".repeat(8);
    let mut transcript = Transcript::default();
    transcript.sync(&session(json!([
        { "role": "user", "id": "u1", "text": "Start", "startedAt": 1000 },
        read_steer("r1", vec![outcome("short", "a", "settled", "Both pass.")]),
        read_steer("r2", vec![outcome("long", "b", "settled", long.trim())]),
    ])));
    let (_, cx) = mount_host(transcript, cx);
    minicode_launch::testing::render_frame(cx);
    let short = cx
        .debug_bounds("bubble-agent-message:short")
        .expect("short");
    let long = cx.debug_bounds("bubble-agent-message:long").expect("long");
    assert_eq!(short.size.height, long.size.height);
    assert!(long.size.width <= px(640.));
    assert!(short.size.width < px(200.));
    assert!(cx.debug_bounds("agent-message:short-more").is_none());
    assert!(cx.debug_bounds("agent-message:long-more").is_some());
}

#[cfg(target_os = "macos")]
#[test]
fn a_line_that_fits_offers_no_more_whatever_its_width_rounds_to() {
    use gpui::{PlatformTextSystem, TestDispatcher};
    use std::{borrow::Cow, sync::Arc};

    let text = gpui_apple::AppleTextSystem::new();
    text.add_fonts(vec![Cow::Borrowed(include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../crates/ui/tests/fixtures/inter-latin-opsz-normal.ttf"
    )))])
    .expect("Inter test font");
    let mut app =
        TestAppContext::build_with_text_system(TestDispatcher::new(0), None, Arc::new(text));
    let lines = [
        "Starting a walk now costs 0.4 ms.",
        "The Mac ran out of disk space during the optimised build.",
        "Small pets now land at half the volume.",
        "Both suites pass.",
        "The ember fox is in, with idle and walk.",
    ];
    let messages: Vec<Value> = lines
        .iter()
        .enumerate()
        .map(|(n, line)| outcome(&format!("fit-{n}"), &format!("a{n}"), "settled", line))
        .collect();
    let mut transcript = Transcript::default();
    transcript.sync(&session(json!([
        { "role": "user", "id": "u1", "text": "Start", "startedAt": 1000 },
        read_steer("r1", messages),
    ])));
    let (_, cx) = mount_host(transcript, &mut app);
    minicode_launch::testing::render_frame(cx);
    minicode_launch::testing::render_frame(cx);
    let offered: Vec<&str> = lines
        .iter()
        .enumerate()
        .filter(|(n, _)| {
            let more: &'static str = format!("agent-message:fit-{n}-more").leak();
            cx.debug_bounds(more).is_some()
        })
        .map(|(_, line)| *line)
        .collect();
    assert_eq!(offered, [""; 0]);
}

#[gpui::test]
fn updates_read_one_by_one_share_a_bubble_until_the_session_replies(cx: &mut TestAppContext) {
    let update = |n: usize| {
        read_steer(
            &format!("r{n}"),
            vec![outcome(
                &format!("up-{n}"),
                "magic",
                "settled",
                &format!("Pet {n} is in."),
            )],
        )
    };
    let work = |id: &str| {
        json!({ "role": "tool", "id": id, "title": "Bash", "kind": "execute",
            "status": "completed", "preview": { "kind": "shell", "command": "pnpm test" } })
    };
    let first = [
        json!({ "role": "user", "id": "u1", "text": "Start", "startedAt": 1000,
            "turn": { "runId": "run", "state": "settled", "dispatchedAt": 1000 } }),
        update(1),
        work("t1"),
        update(2),
        work("t2"),
    ];
    let mut transcript = Transcript::default();
    transcript.sync(&session(json!(first)));
    let (host, cx) = mount_host(transcript, cx);
    cx.simulate_a11y_activation();
    assert!(names(cx, "status").contains(&"2 updates".to_owned()));

    let mut blocks = first.to_vec();
    blocks.extend([
        update(3),
        json!({ "role": "assistant", "id": "a1", "text": "Three pets are in." }),
        update(4),
    ]);
    host.update(cx, |host, cx| {
        host.transcript.sync(&session(json!(blocks)));
        cx.notify();
    });
    let shown = names(cx, "status");
    assert!(shown.contains(&"3 updates".to_owned()), "{shown:?}");
    assert!(cx.debug_bounds("bubble-agent-message:up-2").is_none());
    assert!(cx.debug_bounds("bubble-agent-message:up-3").is_none());
    host.read_with(cx, |host, _| {
        let row = |id| host.transcript.row_of_block(id);
        assert!(row("r1").is_some());
        assert_eq!(
            [row("r2"), row("r3")],
            [row("r1"); 2],
            "Find and links go to the bubble that holds a joined update"
        );
        assert!(row("r4") > row("r1"));
    });
    let run = cx.debug_bounds("bubble-agent-message:up-1").expect("run");
    let reply = cx.debug_bounds("reply-a1").expect("the reply");
    let after = cx.debug_bounds("bubble-agent-message:up-4").expect("next");
    assert!(run.bottom() <= reply.top() && reply.bottom() <= after.top());

    let more = cx.debug_bounds("agent-message:up-1-more").expect("more");
    cx.simulate_click(more.center(), Modifiers::none());
    minicode_launch::testing::render_frame(cx);
    let earlier = cx
        .debug_bounds("agent-message:up-1-earlier")
        .expect("2 earlier");
    let newest = cx.debug_bounds("bubble-agent-message:up-1").expect("open");
    cx.simulate_click(earlier.center(), Modifiers::none());
    minicode_launch::testing::render_frame(cx);
    assert!(cx.debug_bounds("agent-message:up-1-earlier").is_none());
    let all = cx.debug_bounds("bubble-agent-message:up-1").expect("all");
    assert!(all.size.height > newest.size.height);
}

#[gpui::test]
fn a_failed_agent_leads_and_the_rest_fold_behind_one_button(cx: &mut TestAppContext) {
    let mut messages: Vec<Value> = (0..6)
        .map(|n| {
            outcome(
                &format!("ok-{n}"),
                &format!("a{n}"),
                "settled",
                "Done here.",
            )
        })
        .collect();
    messages.push(outcome("bad", "hats", "failed", "The disk is full."));
    let mut transcript = Transcript::default();
    transcript.sync(&session(json!([
        { "role": "user", "id": "u1", "text": "Start", "startedAt": 1000 },
        read_steer("r1", messages),
    ])));
    let (_, cx) = mount_host(transcript, cx);
    cx.simulate_a11y_activation();
    assert!(names(cx, "status").contains(&"Failed".to_owned()));
    assert!(names(cx, "button").contains(&"3 more agents".to_owned()));
    let failed = cx.debug_bounds("bubble-agent-message:bad").expect("failed");
    let first = cx.debug_bounds("bubble-agent-message:ok-0").expect("first");
    assert!(failed.bottom() <= first.top());
    assert!(cx.debug_bounds("bubble-agent-message:ok-3").is_none());
    let rest = cx
        .debug_bounds("agent-message:ok-0-more-senders")
        .expect("the folded agents");
    cx.simulate_click(rest.center(), Modifiers::none());
    minicode_launch::testing::render_frame(cx);
    assert!(cx.debug_bounds("bubble-agent-message:ok-5").is_some());
}

#[gpui::test]
fn find_opens_the_update_that_holds_the_match(cx: &mut TestAppContext) {
    let mut transcript = Transcript::default();
    transcript.sync(&session(json!([
        { "role": "user", "id": "u1", "text": "Start", "startedAt": 1000 },
        read_steer("r1", vec![outcome("one", "a", "settled", "First.\n\nThe lantern glows.")]),
        read_steer("r2", vec![outcome("two", "a", "settled", "Second.")]),
    ])));
    let (host, cx) = mount_host(transcript, cx);
    let closed = cx.debug_bounds("bubble-agent-message:one").expect("closed");
    host.update(cx, |host, cx| {
        host.find = Some(FindPaint {
            query: "lantern".into(),
            matched: gpui::red(),
            current: gpui::blue(),
            current_block: Some("r1".into()),
            unclaimed: Rc::new(Cell::new(true)),
        });
        cx.notify();
    });
    minicode_launch::testing::render_frame(cx);
    let open = cx.debug_bounds("bubble-agent-message:one").expect("open");
    assert!(open.size.height > closed.size.height * 2.);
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
            { "version": 1, "kind": "notice", "coordination": "question", "deliveryId": "question-1", "from": "tester", "to": "s1", "body": "Which target should I use?" }
          ] },
        { "role": "assistant", "id": "after", "text": "I read both" }
    ]));
    let mut transcript = Transcript::default();
    transcript.sync(&host);
    transcript.set_child_agents(vec![idle("reviewer", 1500)]);
    transcript.set_senders(HashMap::from([
        sender("reviewer", "Reviewer"),
        sender("tester", "Tester"),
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

#[gpui::test]
fn a_long_report_opens_in_its_own_space(cx: &mut TestAppContext) {
    let rows = (1..=12)
        .map(|row| format!("| Job number {row} | Top-right notice, `notices/updates.rs` | No, but it can't be dismissed while running | None | Yes; keep the dialog, since the result belongs there |\n"))
        .collect::<String>();
    let body = format!(
        "The round is ready.\n\n## Layouts\n- **One**: today\n- **Two**: rows\n\n| Job | Where | Blocks? | Progress | Code? |\n|---|---|---|---|---|\n{rows}\nThe size is sample data.\n\n## Decisions\n1. **Setup:** a question needs an answer partway through. I suggest a notice that asks for it, but it is not drawn.\n2. **Stop:** this is new.\n\n## Checks\nI rendered every layout."
    );
    let host = session(json!([
        { "role": "user", "id": "u1", "text": "Start", "startedAt": 1000 },
        { "role": "assistant", "id": "a1", "text": "Started" },
        read_steer("r1", vec![outcome("long", "octopus", "settled", &body)]),
        { "role": "assistant", "id": "a2", "text": "Waiting on the builds." },
        { "role": "user", "id": "u2", "text": "Next", "startedAt": 3000 },
        { "role": "assistant", "id": "a3", "text": "On it." },
    ]));
    let mut transcript = Transcript::default();
    transcript.sync(&host);
    transcript.set_senders(HashMap::from([sender("octopus", "Octopus")]));
    let (_, cx) = mount_host(transcript, cx);
    let more = cx.debug_bounds("agent-message:long-more").expect("more");
    cx.simulate_click(more.center(), Modifiers::none());
    minicode_launch::testing::render_frame(cx);
    let bubble = cx
        .debug_bounds("bubble-agent-message:long")
        .expect("the open report");
    let next = cx
        .debug_bounds("user-turn-user:u2")
        .expect("the message after it");
    assert!(bubble.bottom() <= next.top(), "{bubble:?} covers {next:?}");
}
