use minicode_ui::OrbState;

use super::*;
use crate::transcript::simple::{Signals, feed_orb, simple_ticked};

#[gpui::test]
fn completing_a_reply_before_the_turn_finishes_switches_the_live_status(app: &mut TestAppContext) {
    let reply = |streaming| {
        worked(
            "running",
            json!([{"role":"assistant","id":"reply","text":"The work is ready.","streaming":streaming}]),
        )
    };
    let mut transcript = Transcript::default();
    transcript.sync(&reply(true));
    let (host, cx) = mount_host(transcript, app);
    let labels = |cx: &mut VisualTestContext| {
        host.read_with(cx, |host, _| {
            let (_, status) = host
                .transcript
                .ticking_statuses()
                .pop()
                .expect("live status");
            let simple = simple_ticked(&Ticked::still(&status));
            (status.label, simple.current.label)
        })
    };
    assert_eq!(labels(cx), ("Writing…".to_owned(), "Writing…".to_owned()));
    assert!(cx.debug_bounds("head-orb-writing").is_some());

    host.update(cx, |host, cx| {
        host.transcript.sync(&reply(false));
        cx.notify();
    });
    cx.run_until_parked();

    assert_eq!(labels(cx), ("Working…".to_owned(), "Working…".to_owned()));
    cx.executor()
        .advance_clock(minicode_ui::orb::hold::STATUS_HOLD);
    cx.run_until_parked();
    assert!(cx.debug_bounds("reply-reply").is_some());
    assert!(cx.debug_bounds(LIVE_LINE).is_some());
    assert!(cx.debug_bounds("head-orb-working").is_some());
}

#[gpui::test]
fn a_wait_that_ends_keeps_the_reply_and_returns_to_working(app: &mut TestAppContext) {
    let waiting = |status| {
        worked(
            "running",
            json!([
                {"role":"assistant","id":"reply","text":"The work is ready."},
                {"role":"tool","id":"wait","title":"Wait","kind":"wait","status":status}
            ]),
        )
    };
    let mut transcript = Transcript::default();
    transcript.sync(&waiting("in_progress"));
    let (host, cx) = mount_host(transcript, app);
    let status = |cx: &mut VisualTestContext| {
        host.read_with(cx, |host, _| {
            host.transcript
                .ticking_statuses()
                .pop()
                .expect("live status")
                .1
        })
    };
    let before = status(cx);
    assert_eq!(before.label, "Waiting…");
    assert!(cx.debug_bounds("head-orb-working").is_some());
    host.update(cx, |host, cx| {
        host.transcript.sync(&waiting("completed"));
        cx.notify();
    });
    cx.executor()
        .advance_clock(minicode_ui::orb::hold::STATUS_HOLD);
    cx.run_until_parked();

    let after = status(cx);
    assert_eq!(after.key, before.key);
    assert_eq!(after.label, "Working…");
    assert!(cx.debug_bounds("reply-reply").is_some());
    assert!(cx.debug_bounds(LIVE_LINE).is_some());
    assert!(cx.debug_bounds("head-orb-working").is_some());
}

#[test]
fn a_foreground_call_after_a_reply_only_names_activity_while_it_runs() {
    let cases = [
        ("wait", "Wait", "in_progress", "Waiting…", OrbState::Working),
        ("wait", "Wait", "completed", "Working…", OrbState::Working),
        ("wait", "Wait", "failed", "Working…", OrbState::Working),
        ("wait", "Wait", "unknown", "Working…", OrbState::Working),
        (
            "execute",
            "Bash",
            "in_progress",
            "Running command…",
            OrbState::Running,
        ),
        (
            "execute",
            "Bash",
            "completed",
            "Working…",
            OrbState::Working,
        ),
        (
            "tasks",
            "TodoWrite",
            "completed",
            "Working…",
            OrbState::Working,
        ),
    ];
    let actual = cases.map(|(kind, title, status, _, _)| {
        let host = worked(
            "running",
            json!([
                {"role":"assistant","id":"reply","text":"The work is ready."},
                {"role":"tool","id":"next","title":title,"kind":kind,"status":status}
            ]),
        );
        let turn = agent_turns(&host).remove(0);
        let detailed = work_status_of(&turn, None, &Drawn::of(&turn, 0));
        let orb = feed_orb(OrbState::Working, &detailed, &turn, Signals::default());
        let simple = simple_ticked(&Ticked::still(&detailed));
        (kind, status, detailed.label, simple.current.label, orb)
    });
    let expected = cases.map(|(kind, _, status, label, orb)| {
        (kind, status, label.to_owned(), label.to_owned(), orb)
    });
    assert_eq!(actual, expected);
}

#[test]
fn background_work_remains_on_the_status_line_after_a_foreground_wait_ends() {
    let mut host = worked(
        "running",
        json!([
            {"role":"assistant","id":"reply","text":"I started the review."},
            {"role":"tool","id":"wait","title":"Wait","kind":"wait","status":"completed"}
        ]),
    );
    host.session.background_tasks = vec!["Reviewer".to_owned()];
    host.session.background_agents = 1;
    let turn = agent_turns(&host).remove(0);
    let detailed = work_status_of(&turn, None, &Drawn::of(&turn, 0));
    assert_eq!(detailed.label, "Background agent · Reviewer…");
    let simple = simple_ticked(&Ticked::still(&detailed));
    assert_eq!(simple.current.label, "Background agent…");
    assert_eq!(
        feed_orb(OrbState::Working, &detailed, &turn, Signals::default()),
        OrbState::Agents
    );
}

fn with_report(id: &str) -> Value {
    json!({ "role": "user", "id": id, "text": "Child finished",
        "agentMessages": [{ "version": 1, "kind": "outcome", "status": "settled",
            "from": "worker", "to": "s1", "body": "Child finished" }] })
}

#[gpui::test]
fn an_open_work_log_follows_the_running_turn_across_hidden_outcomes(app: &mut TestAppContext) {
    let mut before = reading(2);
    let native: Block = serde_json::from_value(json!({
        "role": "tool", "id": "spawn", "title": "Task: review", "kind": "task",
        "status": "completed", "callId": "call-a"
    }))
    .expect("recorded spawn");
    before.session.blocks.push(Arc::new(native));
    before.session.native_agents = serde_json::from_value(json!([
        { "id": "n1", "name": "Reviewer", "sourceCallIds": ["call-a"], "profile": "stop_only",
          "availability": "addressable", "execution": { "id": "exec-n1", "state": "running" } }
    ]))
    .expect("running native agent");
    let mut after = before.clone();
    after.session.blocks.extend(
        [
            with_report("outcome"),
            json!({"role": "assistant", "id": "writing", "text": "Summarizing", "streaming": true}),
            with_report("outcome2"),
        ]
        .into_iter()
        .map(|block| Arc::new(serde_json::from_value(block).expect("recorded block"))),
    );
    let mut transcript = Transcript::default();
    transcript.sync(&before);
    let (host, cx) = mount_history_host(transcript, app);
    assert!(cx.debug_bounds("phase-c0-live").is_some());
    host.update(cx, |host, cx| {
        host.transcript.sync(&after);
        assert!(host.transcript.sync_history());
        cx.notify();
    });
    cx.run_until_parked();

    assert!(cx.debug_bounds("phase-c0").is_some());
    assert!(cx.debug_bounds("phase-c0-live").is_none());
    assert!(cx.debug_bounds("tool-c0").is_none());
    assert!(
        cx.debug_bounds("ticker-current-subagent-spawn-n1-work")
            .is_some()
    );
    assert!(cx.debug_bounds("reply-writing").is_some());

    host.update(cx, |host, cx| {
        let history = &mut host.transcript;
        assert!(history.history_opener().is_some());
        assert!(history.history_is_open("agent:outcome2"));
        let native_row = (0..history.history_feed().rows().len())
            .filter_map(|row| history.history_row_turn(row))
            .any(|index| {
                history
                    .native_ticking(index)
                    .iter()
                    .any(|(key, _)| key == "subagent-spawn-n1")
            });
        assert!(
            native_row,
            "the running subagent keeps its own ticker source"
        );
        let index = history.history_index().expect("a running Work log");
        let (id, status) = history.ticking_status(index).expect("live status");
        assert_eq!(id, "agent:outcome2");
        assert_eq!(status.label, "Writing…");
        let Turn::Agent(turn) = &history.turns()[index] else {
            panic!("an agent turn");
        };
        assert_eq!(
            feed_orb(OrbState::Working, &status, turn, Signals::default()),
            OrbState::Writing
        );
        let focus = minicode_ui::focus::ButtonFocus::new(cx);
        assert!(!history.toggle_history("agent:outcome2", focus));
        assert!(history.history_turn().is_none());
    });
}

#[gpui::test]
fn a_failed_steered_turn_keeps_earlier_errors_beside_one_failure_card(cx: &mut TestAppContext) {
    let failed = session(json!([
        { "role": "user", "id": "u1", "text": "Build it", "durationMs": 5000,
          "turn": { "runId": "r1", "state": "failed", "dispatchedAt": 1, "error": "The turn failed" } },
        { "role": "system", "id": "first", "text": "First attempt timed out.", "notice": "error" },
        with_report("outcome"),
        { "role": "system", "id": "last", "text": "Final attempt was refused.", "notice": "error" }
    ]));
    let (_, cx) = mount(&failed, cx);
    let first = cx
        .debug_bounds("notice-agent:u1-0")
        .expect("the earlier error");
    let card = cx
        .debug_bounds("feed-failure-card-agent:outcome")
        .expect("the final failure");
    assert!(first.bottom() <= card.top());
    assert!(cx.debug_bounds("notice-agent:outcome-0").is_none());
    assert!(cx.debug_bounds("feed-failure-card-agent:u1").is_none());
}

#[gpui::test]
fn a_delegated_run_opens_onto_its_own_steps_drawn_as_the_main_agents_are(cx: &mut TestAppContext) {
    let running = delegated(
        "in_progress",
        json!({ "name": "Review the auth flow", "steps": [
            { "id": "s1", "kind": "tool", "text": "Read src/auth.ts", "toolKind": "read", "status": "completed",
              "preview": { "kind": "read", "path": "/tmp/p1/src/auth.ts" } },
            { "id": "s2", "kind": "tool", "text": "Bash", "toolKind": "execute", "status": "in_progress",
              "preview": { "kind": "shell", "command": "pnpm test" } }
        ] }),
        None,
    );
    let (_, cx) = mount_history(&running, cx);
    let line = cx
        .debug_bounds("subagent-g1")
        .expect("the run has its own line");
    assert!(cx.debug_bounds("subagent-g1-trail").is_none());
    cx.simulate_click(line.center(), Modifiers::none());
    assert!(cx.debug_bounds("subagent-g1-trail").is_some());
    assert!(
        cx.debug_bounds("tool-s1").is_some() && cx.debug_bounds("tool-s2").is_some(),
        "the run's steps are tool rows"
    );
    let line = cx.debug_bounds("subagent-g1").expect("the run's line");
    cx.simulate_click(line.center(), Modifiers::none());
    assert!(cx.debug_bounds("subagent-g1-trail").is_none());
}

#[gpui::test]
fn a_thought_opens_in_place_onto_its_whole_text_and_closes_again(cx: &mut TestAppContext) {
    let running = worked(
        "running",
        json!([{ "role": "reasoning", "id": "r2",
                 "text": "Checking the tokens.\n\nThe dark palette has no accent yet." }]),
    );
    let (_, cx) = mount_history(&running, cx);
    let row = cx.debug_bounds("row-r2").expect("the thought is a row");
    assert!(cx.debug_bounds("row-r2-open").is_none());
    cx.simulate_click(row.center(), Modifiers::none());
    let body = cx
        .debug_bounds("row-r2-open")
        .expect("clicking the thought shows its text");
    let row = cx.debug_bounds("row-r2").expect("the thought's row");
    assert!(row.bottom() <= body.top(), "{row:?} above {body:?}");
    cx.simulate_click(row.center(), Modifiers::none());
    assert!(cx.debug_bounds("row-r2-open").is_none());
}

#[gpui::test]
fn a_failed_call_opens_onto_the_error_it_reported(cx: &mut TestAppContext) {
    let running = worked(
        "running",
        json!([
            { "role": "tool", "id": "t4", "title": "Bash", "kind": "execute", "status": "failed",
              "detail": "exit 1: 3 tests failed",
              "preview": { "kind": "shell", "command": "pnpm test" } },
            { "role": "tool", "id": "t5", "title": "Bash", "kind": "execute", "status": "failed",
              "preview": { "kind": "shell", "command": "pnpm lint" } }
        ]),
    );
    let (_, cx) = mount_history(&running, cx);
    let silent = cx
        .debug_bounds("tool-t5")
        .expect("the call without a reason");
    cx.simulate_click(silent.center(), Modifiers::none());
    assert!(cx.debug_bounds("tool-t5-error").is_none());
    let call = cx.debug_bounds("tool-t4").expect("the failed call");
    cx.simulate_click(call.center(), Modifiers::none());
    assert!(
        cx.debug_bounds("tool-t4-error").is_some(),
        "the reason is one click away"
    );
}

#[gpui::test]
fn opening_a_phase_by_hand_shows_its_whole_headline_above_its_steps(cx: &mut TestAppContext) {
    let finished = delegated(
        "completed",
        json!({ "name": "Review the auth flow", "steps": [
            { "id": "s1", "kind": "reasoning", "text": "Plan the review" },
            { "id": "s2", "kind": "message", "text": "Found the bug.\n\nIt sits in the token parser." },
            { "id": "s3", "kind": "tool", "text": "Read src/auth.ts", "toolKind": "read", "status": "completed",
              "preview": { "kind": "read", "path": "/tmp/p1/src/auth.ts" } }
        ] }),
        None,
    );
    let (_, cx) = mount_history(&finished, cx);
    let line = cx.debug_bounds("subagent-g1").expect("the run's line");
    cx.simulate_click(line.center(), Modifiers::none());
    let header = cx.debug_bounds("phase-s1").expect("the run's phase");
    assert!(cx.debug_bounds("phase-s1-headline").is_none());
    cx.simulate_click(header.center(), Modifiers::none());
    let headline = cx
        .debug_bounds("phase-s1-headline")
        .expect("the headline's paragraphs are drawn");
    let step = cx.debug_bounds("tool-s3").expect("the phase's call");
    assert!(
        headline.bottom() <= step.top(),
        "{headline:?} above {step:?}"
    );
}

fn reading(calls: usize) -> HostSession {
    let mut blocks = vec![
        json!({ "role": "user", "id": "u1", "text": "Inspect the project",
        "turn": { "runId": "r1", "state": "running", "dispatchedAt": 1 } }),
    ];
    blocks.extend((0..calls).map(|index| {
        json!({ "role": "tool", "id": format!("c{index}"), "title": "Read", "kind": "read",
                "status": "completed",
                "preview": { "kind": "read", "path": format!("/tmp/p1/src/file-{index}.rs") } })
    }));
    session(Value::Array(blocks))
}

fn wheel(cx: &mut VisualTestContext, at: Point<Pixels>, delta: f32) {
    cx.simulate_event(ScrollWheelEvent {
        position: at,
        delta: ScrollDelta::Pixels(point(px(0.), px(delta))),
        modifiers: Modifiers::none(),
        touch_phase: TouchPhase::Moved,
    });
    cx.run_until_parked();
}

#[gpui::test]
fn a_live_phase_is_a_short_window_on_its_newest_call_that_leaves_a_reader_where_they_scrolled(
    cx: &mut TestAppContext,
) {
    let mut transcript = Transcript::default();
    transcript.sync(&reading(24));
    let (host, cx) = mount_history_host(transcript, cx);
    let append = |cx: &mut VisualTestContext, calls| {
        host.update(cx, |host, cx| {
            host.transcript.sync(&reading(calls));
            cx.notify();
        });
        cx.run_until_parked();
    };
    let step = px(28.);
    let window = cx
        .debug_bounds("phase-c0-live")
        .expect("the live phase draws its steps in a window");
    assert_eq!(window.size.height, px(280.));
    let newest = cx.debug_bounds("tool-c23").expect("the newest call");
    assert!(
        newest.bottom() <= window.bottom() && newest.bottom() > window.bottom() - step,
        "{newest:?} sits at the foot of {window:?}"
    );
    let header = cx.debug_bounds("phase-c0").expect("the phase header");
    wheel(cx, window.center(), 80.);
    let read = cx.debug_bounds("tool-c23").expect("the newest call");
    assert_eq!(read.top(), newest.top() + px(80.), "the window scrolled");
    assert_eq!(
        cx.debug_bounds("phase-c0"),
        Some(header),
        "the transcript did not"
    );
    append(cx, 25);
    assert_eq!(
        cx.debug_bounds("tool-c23"),
        Some(read),
        "a new call does not move a reader who scrolled up"
    );
    wheel(cx, window.center(), -10_000.);
    append(cx, 26);
    let newest = cx.debug_bounds("tool-c25").expect("the newest call");
    assert!(
        newest.bottom() <= window.bottom() && newest.bottom() > window.bottom() - step,
        "back at the foot, the window follows again: {newest:?} in {window:?}"
    );
}

#[gpui::test]
fn a_step_that_lands_while_you_watch_opens_its_slot_before_it_settles(cx: &mut TestAppContext) {
    let mut transcript = Transcript::default();
    transcript.sync(&reading(3));
    let (host, cx) = mount_history_host(transcript, cx);
    cx.update(|_, cx| cx.set_reduce_motion(false));
    let frame = |cx: &mut VisualTestContext, by: Duration| {
        cx.executor().advance_clock(by);
        cx.update(|window, _| window.refresh());
        cx.run_until_parked();
    };
    frame(cx, Duration::ZERO);
    let top = |cx: &mut VisualTestContext, selector| {
        cx.debug_bounds(selector)
            .unwrap_or_else(|| panic!("{selector} is drawn"))
            .top()
    };
    let step = px(28.);
    assert_eq!(
        top(cx, "tool-c1") - top(cx, "tool-c0"),
        step,
        "steps already there when the phase appeared do not enter again"
    );
    let header = top(cx, "phase-c0");
    let height = |cx: &mut VisualTestContext| {
        cx.debug_bounds("phase-c0-steps")
            .expect("the phase's steps are drawn")
            .size
            .height
    };
    let settled = height(cx);
    host.update(cx, |host, cx| {
        host.transcript.sync(&reading(4));
        cx.notify();
    });
    frame(cx, Duration::ZERO);
    assert_eq!(top(cx, "phase-c0"), header, "the phase header stays put");
    assert_eq!(height(cx), settled, "the new step's slot starts shut");
    frame(cx, Duration::from_millis(120));
    assert_eq!(
        top(cx, "phase-c0"),
        header,
        "a short feed stays top aligned"
    );
    let opening = height(cx);
    assert!(
        opening > settled && opening < settled + step,
        "the slot height {opening:?} is between {settled:?} and one more step"
    );
    frame(cx, Duration::from_millis(480));
    assert_eq!(top(cx, "phase-c0"), header, "the header stays put");
    assert_eq!(height(cx), settled + step, "the slot is open");
    assert_eq!(top(cx, "tool-c3") - top(cx, "tool-c2"), step);
}

#[gpui::test]
fn a_call_that_started_native_agents_draws_each_of_them_and_only_them(cx: &mut TestAppContext) {
    let mut started = delegated(
        "in_progress",
        json!({ "name": "Review the change", "steps": [
            { "id": "s1", "kind": "tool", "text": "Read src/auth.ts", "toolKind": "read", "status": "completed",
              "preview": { "kind": "read", "path": "/tmp/p1/src/auth.ts" } }
        ] }),
        None,
    );
    let blocks = &mut started.session.blocks;
    let mut call = blocks[1].as_ref().clone();
    if let Block::Tool(tool) = &mut call {
        tool.call_id = Some("call-a".to_owned());
    }
    blocks[1] = Arc::new(call);
    let agent = |id: &str, call: &str, state: &str| {
        json!({ "id": id, "name": format!("Reviewer {id}"), "sourceCallIds": [call],
                "profile": "stop_only", "availability": "addressable",
                "execution": { "id": format!("exec-{id}"), "state": state } })
    };
    started.session.native_agents = serde_json::from_value(json!([
        agent("n1", "call-a", "running"),
        agent("n2", "call-b", "running"),
        agent("n3", "call-a", "failed"),
        agent("n4", "call-a", "settled"),
    ]))
    .expect("native agents");
    let (_, cx) = mount_history(&started, cx);
    assert!(
        cx.debug_bounds("subagent-g1").is_none(),
        "the call is drawn as its agents"
    );
    let first = cx
        .debug_bounds("subagent-g1-n1")
        .expect("the first agent the call started");
    let second = cx
        .debug_bounds("subagent-g1-n3")
        .expect("the second agent the call started");
    assert!(first.bottom() <= second.top(), "in the session's order");
    assert!(
        cx.debug_bounds("subagent-g1-n2").is_none(),
        "another call's agent is not linked"
    );
    assert!(
        cx.debug_bounds("subagent-g1-n1-native").is_some(),
        "with the agent's own status"
    );
    assert!(cx.debug_bounds("subagent-g1-n3-native").is_some());
    assert!(cx.debug_bounds("subagent-g1-n4").is_some());
    assert!(
        cx.debug_bounds("subagent-g1-n4-native").is_none(),
        "a finished agent's row says nothing more"
    );
    cx.simulate_click(first.center(), Modifiers::none());
    assert!(cx.debug_bounds("subagent-g1-n1-trail").is_some());
    assert!(
        cx.debug_bounds("subagent-g1-n3-trail").is_none(),
        "each agent opens on its own"
    );
}

#[gpui::test]
fn a_running_native_agent_rolls_its_work_even_after_its_turn_has_passed(cx: &mut TestAppContext) {
    let agents = json!([
        { "id": "n1", "name": "Reviewer", "sourceCallIds": ["call-a"], "profile": "stop_only",
          "availability": "addressable", "execution": { "id": "exec-n1", "state": "running" } },
        { "id": "n3", "name": "Fixer", "sourceCallIds": ["call-a"], "profile": "stop_only",
          "availability": "addressable", "execution": { "id": "exec-n3", "state": "failed" } },
    ]);
    let steps = json!({ "name": "Review", "steps": [
        { "id": "s1", "kind": "tool", "text": "Read src/auth.ts", "toolKind": "read", "status": "in_progress",
          "preview": { "kind": "read", "path": "/tmp/p1/src/auth.ts" } }
    ] });
    let mut past = session(json!([
        { "role": "user", "id": "u1", "text": "Review it", "turn": { "runId": "r1", "state": "settled" } },
        { "role": "tool", "id": "g1", "title": "Task: review", "kind": "task", "status": "completed",
          "callId": "call-a", "agentRun": steps },
        { "role": "assistant", "id": "a1", "text": "Started a reviewer." },
        { "role": "user", "id": "u2", "text": "Thanks", "turn": { "runId": "r2", "state": "settled" } },
        { "role": "assistant", "id": "a2", "text": "Sure." },
    ]));
    past.session.native_agents = serde_json::from_value(agents.clone()).expect("native agents");
    let mut transcript = Transcript::default();
    transcript.sync(&past);
    let keys = transcript
        .ticking_statuses()
        .into_iter()
        .map(|(key, _)| key)
        .filter(|key| key.starts_with("subagent-"))
        .collect::<Vec<_>>();
    assert_eq!(keys, vec!["subagent-g1-n1".to_owned()]);

    let mut running = delegated("in_progress", steps, None);
    let blocks = &mut running.session.blocks;
    let mut call = blocks[1].as_ref().clone();
    if let Block::Tool(tool) = &mut call {
        tool.call_id = Some("call-a".to_owned());
    }
    blocks[1] = Arc::new(call);
    running.session.native_agents = serde_json::from_value(agents).expect("native agents");
    let (_, cx) = mount_history(&running, cx);
    assert!(
        cx.debug_bounds("ticker-current-subagent-g1-n1-work")
            .is_some(),
        "the running agent's work rolls on the ticker"
    );
}

#[gpui::test]
fn a_generated_image_loads_once_says_its_state_and_opens_when_ready(cx: &mut TestAppContext) {
    const CHART: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"><rect width="200" height="100" fill="red"/></svg>"#;
    let too_big = MAX_ATTACHMENT_BYTES + 1;
    let drawn = session(json!([
        { "role": "user", "id": "u1", "text": "Draw it", "turn": { "runId": "r1", "state": "settled" } },
        { "role": "image", "id": "i1",
          "image": { "blobId": "b1", "name": "chart.svg", "mimeType": "image/svg+xml", "size": CHART.len() } },
        { "role": "image", "id": "i2",
          "image": { "blobId": "b2", "name": "huge.png", "mimeType": "image/png", "size": too_big } },
        { "role": "assistant", "id": "a1", "text": "Here it is." },
    ]));
    let mut transcript = Transcript::default();
    transcript.sync(&drawn);
    assert_eq!(
        transcript.unloaded_images(),
        vec![("b1".to_owned(), CHART.len() as u64)],
        "only a photo within the limit is read"
    );
    transcript.set_image("b1".to_owned(), ImageLoad::Loading);
    assert!(
        transcript.unloaded_images().is_empty(),
        "a load is asked once"
    );
    let (host, cx) = mount_history_host(transcript, cx);
    assert!(
        cx.debug_bounds("photo-text-b1").is_some(),
        "loading says so"
    );
    assert!(
        cx.debug_bounds("photo-text-b2").is_some() && cx.debug_bounds("file-b2").is_none(),
        "an image past the limit says it could not open, not a file chip"
    );
    let blob = Blob {
        name: "chart.svg".into(),
        mime_type: "image/svg+xml".into(),
        size: CHART.len() as u64,
        bytes: CHART.as_bytes().to_vec(),
    };
    let image = decoded_image(blob, cx.update(|_, cx| cx.svg_renderer())).expect("decodes");
    host.update(cx, |host, cx| {
        host.transcript
            .set_image("b1".to_owned(), ImageLoad::Ready(image));
        cx.notify();
    });
    cx.run_until_parked();
    let photo = cx.debug_bounds("photo-b1").expect("the ready photo");
    let caption = cx.debug_bounds("caption-b1").expect("its caption");
    assert!(photo.bottom() <= caption.top());
    cx.simulate_click(photo.center(), Modifiers::none());
    assert_eq!(
        host.read_with(cx, |host, _| host.photos_opened.clone()),
        vec!["chart.svg".to_owned()]
    );
}

#[gpui::test]
fn generated_images_in_a_row_share_one_feed_row_and_one_gallery(cx: &mut TestAppContext) {
    const SKY: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="2400" height="900"><rect width="2400" height="900" fill="blue"/></svg>"#;
    const CUP: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="1024" height="1024"><rect width="1024" height="1024" fill="red"/></svg>"#;
    let drawn = session(json!([
        { "role": "user", "id": "u1", "text": "Draw them", "turn": { "runId": "r1", "state": "settled" } },
        { "role": "image", "id": "i1",
          "image": { "blobId": "b1", "name": "sky.svg", "mimeType": "image/svg+xml", "size": SKY.len() } },
        { "role": "tool", "id": "t1", "title": "Generate image", "kind": "other", "status": "completed" },
        { "role": "image", "id": "i2",
          "image": { "blobId": "b2", "name": "cup.svg", "mimeType": "image/svg+xml", "size": CUP.len() } },
        { "role": "image", "id": "i3",
          "image": { "blobId": "b3", "name": "bowl.svg", "mimeType": "image/svg+xml", "size": CUP.len() } },
        { "role": "assistant", "id": "a1", "text": "Here they are." },
    ]));
    let mut transcript = Transcript::default();
    transcript.sync(&drawn);
    for (blob, name, svg) in [
        ("b1", "sky.svg", SKY),
        ("b2", "cup.svg", CUP),
        ("b3", "bowl.svg", CUP),
    ] {
        let bytes = Blob {
            name: name.into(),
            mime_type: "image/svg+xml".into(),
            size: svg.len() as u64,
            bytes: svg.as_bytes().to_vec(),
        };
        let image = decoded_image(bytes, cx.update(|cx| cx.svg_renderer())).expect("decodes");
        transcript.set_image(blob.to_owned(), ImageLoad::Ready(image));
    }
    let first = transcript.row_of_block("i1");
    assert!(first.is_some());
    assert_eq!(
        [transcript.row_of_block("i2"), transcript.row_of_block("i3")],
        [first, first],
        "find and scrolling reach the images folded into the first one's row"
    );
    assert_eq!(
        transcript.find_in_history("i3"),
        None,
        "find scrolls the feed to a grouped image instead of opening the turn's history"
    );
    let (host, cx) = mount_host(transcript, cx);
    let photos = ["photo-b1", "photo-b2", "photo-b3"]
        .map(|photo| cx.debug_bounds(photo).unwrap_or_else(|| panic!("{photo}")));
    assert!(
        photos
            .windows(2)
            .all(|pair| pair[0].top() == pair[1].top() && pair[0].right() <= pair[1].left()),
        "the images line up side by side: {photos:?}"
    );
    let reply = cx.debug_bounds("reply-a1").expect("the reply");
    assert!(
        photos[0].size.width < reply.size.width / 2.,
        "a wide image is a preview, not the feed's width"
    );
    cx.simulate_click(photos[1].center(), Modifiers::none());
    assert_eq!(
        host.read_with(cx, |host, _| host.galleries_opened.clone()),
        vec![(
            vec![
                "sky.svg".to_owned(),
                "cup.svg".to_owned(),
                "bowl.svg".to_owned()
            ],
            1
        )],
        "one gallery steps through the whole group"
    );
    assert!(
        host.update(cx, |host, _| host
            .transcript
            .find_in_history("t1")
            .is_some()),
        "a hidden step between grouped images still opens in the turn's history"
    );
}

#[gpui::test]
fn a_loaded_image_in_a_reply_opens_in_the_viewer(cx: &mut TestAppContext) {
    const ID: &str = "0b5c3f1e-8a54-4b6a-9d5e-1f2a3b4c5d6e";
    const CHART: &str = r#"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="100"><rect width="200" height="100" fill="red"/></svg>"#;
    let drawn = session(json!([
        { "role": "user", "id": "u1", "text": "Show it", "turn": { "runId": "r1", "state": "settled" } },
        { "role": "assistant", "id": "a1", "text": format!("![chart](blob:{ID})") },
    ]));
    let mut transcript = Transcript::default();
    transcript.sync(&drawn);
    let blob = Blob {
        name: "chart.svg".into(),
        mime_type: "image/svg+xml".into(),
        size: CHART.len() as u64,
        bytes: CHART.as_bytes().to_vec(),
    };
    let image = decoded_image(blob, cx.update(|cx| cx.svg_renderer())).expect("decodes");
    transcript.set_image(ID.to_owned(), ImageLoad::Ready(image));
    let (host, cx) = mount_host(transcript, cx);
    let shown = cx
        .debug_bounds("reply-inline-image")
        .expect("the inline image");
    cx.simulate_click(shown.center(), Modifiers::none());
    assert_eq!(
        host.read_with(cx, |host, _| host.galleries_opened.clone()),
        vec![(vec!["chart".to_owned()], 0)]
    );
}

#[gpui::test]
fn a_task_list_draws_its_card_without_the_items_it_cannot_name(cx: &mut TestAppContext) {
    let planned = session(json!([
        { "role": "user", "id": "u1", "text": "Plan it", "turn": { "runId": "r1", "state": "settled" } },
        { "role": "tasks", "id": "k1", "text": "Tasks", "explanation": "Two steps left",
          "items": [
            { "text": "Read the code", "status": "completed" },
            { "text": "Mystery", "status": "later" },
            { "text": "Fix the rail", "status": "in_progress" },
            { "text": "Ship", "status": "pending" }
          ] },
        { "role": "tasks", "id": "k2", "text": "Tasks", "items": [{ "text": "Mystery", "status": "later" }] },
        { "role": "assistant", "id": "a1", "text": "On it." },
    ]));
    let (_, cx) = mount_history(&planned, cx);
    let card = cx.debug_bounds("tasks-k1").expect("the task card");
    let reply = cx.debug_bounds("reply-a1").expect("the reply");
    assert!(card.bottom() <= reply.top(), "in the turn's order");
    let rows = ["tasks-k1-0", "tasks-k1-1", "tasks-k1-2"]
        .map(|row| cx.debug_bounds(row).unwrap_or_else(|| panic!("{row}")));
    assert!(
        rows.windows(2)
            .all(|pair| pair[0].bottom() <= pair[1].top())
    );
    assert!(
        cx.debug_bounds("tasks-k1-3").is_none(),
        "an unknown status is dropped"
    );
    assert!(cx.debug_bounds("tasks-k1-progress").is_some());
    assert!(
        cx.debug_bounds("tasks-k2").is_none(),
        "a list with nothing to name draws nothing"
    );
}

#[gpui::test]
fn the_list_the_dock_shows_leaves_its_turn_while_earlier_lists_stay_history(
    cx: &mut TestAppContext,
) {
    let mut transcript = Transcript::default();
    transcript.sync(&session(json!([
        { "role": "user", "id": "u1", "text": "Plan it", "turn": { "runId": "r1", "state": "settled" } },
        { "role": "tasks", "id": "k1", "text": "Tasks",
          "items": [{ "text": "Read the code", "status": "completed" }] },
        { "role": "assistant", "id": "a1", "text": "Planned." },
        { "role": "user", "id": "u2", "text": "Do it", "turn": { "runId": "r2", "state": "settled" } },
        { "role": "tasks", "id": "k2", "text": "Tasks",
          "items": [{ "text": "Fix the rail", "status": "in_progress" }] },
        { "role": "assistant", "id": "a2", "text": "On it." },
    ])));
    let (host, cx) = mount_history_host(transcript, cx);
    assert!(
        cx.debug_bounds("tasks-k2").is_some(),
        "drawn while nothing docks it"
    );
    let shown = |list: Option<&str>, cx: &mut VisualTestContext| {
        host.update(cx, |host, cx| {
            host.shown_tasks = list.map(str::to_owned);
            host.transcript.history_feed().state().remeasure();
            cx.notify();
        });
        cx.run_until_parked();
    };
    shown(Some("k2"), cx);
    assert!(
        cx.debug_bounds("tasks-k2").is_none(),
        "the list the dock or pill shows is not drawn again in its turn"
    );
    assert!(
        cx.debug_bounds("reply-a2").is_some(),
        "the rest of the turn stays"
    );
    host.update(cx, |host, cx| {
        let focus = minicode_ui::focus::ButtonFocus::new(cx);
        host.transcript.toggle_history("agent:u1", focus);
        cx.notify();
    });
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("tasks-k1").is_some(),
        "an earlier turn keeps its list as history"
    );
    host.update(cx, |host, cx| {
        assert!(host.transcript.find_in_history("k2").is_some());
        host.find = Some(crate::transcript_find::FindPaint {
            query: "rail".into(),
            matched: gpui::transparent_black(),
            current: gpui::transparent_black(),
            current_block: Some("k2".into()),
            unclaimed: Rc::new(Cell::new(true)),
        });
        host.transcript.history_feed().state().remeasure();
        cx.notify();
    });
    cx.run_until_parked();
    assert!(
        cx.debug_bounds("tasks-k2-0").is_some(),
        "Find reveals the matched task"
    );
}

#[gpui::test]
fn an_open_approval_waits_after_everything_in_the_transcript_while_its_call_keeps_its_place(
    cx: &mut TestAppContext,
) {
    let asking = worked(
        "running",
        json!([{ "role": "tool", "id": "t4", "title": "Bash", "kind": "execute", "status": "pending",
                 "preview": { "kind": "shell", "command": "pnpm test" },
                 "approval": { "requestId": "perm_1" } }]),
    );
    let mut transcript = Transcript::default();
    transcript.sync(&asking);
    let (host, cx) = mount_host(transcript, cx);
    assert!(
        cx.debug_bounds("open-approvals").is_none(),
        "nothing is asked yet"
    );
    host.update(cx, |host, cx| {
        host.approvals = vec![("perm_1".to_owned(), "pnpm test".to_owned())];
        cx.notify();
    });
    cx.run_until_parked();
    let card = cx
        .debug_bounds("open-approval-perm_1")
        .expect("the approval is drawn in the transcript");
    let line = cx.debug_bounds(LIVE_LINE).expect("live status");
    assert!(line.bottom() <= card.top(), "{line:?} above {card:?}");
}

#[gpui::test]
fn a_message_steered_into_a_running_turn_sits_between_the_replies_around_it(
    cx: &mut TestAppContext,
) {
    let steered = session(json!([
        { "role": "user", "id": "u1", "text": "Fix the theme",
          "turn": { "runId": "r1", "state": "running", "dispatchedAt": 1 } },
        { "role": "assistant", "id": "a1", "text": "Looking at the theme." },
        { "role": "user", "id": "u2", "text": "Use the dark palette too" },
        { "role": "assistant", "id": "a2", "text": "Both palettes, then." }
    ]));
    let (_, cx) = mount(&steered, cx);
    let before = cx
        .debug_bounds("reply-a1")
        .expect("the reply before the steer");
    let steer = cx
        .debug_bounds("user-turn-user:u2")
        .expect("the steered message is drawn as the user's message");
    let after = cx
        .debug_bounds("reply-a2")
        .expect("the reply after the steer");
    assert!(before.bottom() <= steer.top() && steer.bottom() <= after.top());
}

#[gpui::test]
fn code_in_an_opened_thought_copies_and_its_links_open(cx: &mut TestAppContext) {
    let running = worked(
        "running",
        json!([{ "role": "reasoning", "id": "r2",
                 "text": "See [the guide](https://example.com/guide) first.\n\n```\nlet accent = 1;\n```" }]),
    );
    let (seen, cx) = mount_history(&running, cx);
    let row = cx.debug_bounds("row-r2").expect("the thought is a row");
    cx.simulate_click(row.center(), Modifiers::none());
    let copy = cx
        .debug_bounds("markdown-code-copy")
        .expect("the opened thought draws its code's Copy");
    cx.simulate_click(copy.center(), Modifiers::none());
    assert_eq!(*seen.copied.borrow(), vec!["let accent = 1;".to_owned()]);
    let body = cx.debug_bounds("row-r2-open").expect("the opened thought");
    cx.simulate_click(
        point(body.left() + px(40.), body.top() + px(10.)),
        Modifiers::none(),
    );
    cx.run_until_parked();
    assert_eq!(
        cx.opened_url().as_deref(),
        Some("https://example.com/guide")
    );
}
