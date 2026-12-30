use super::*;
use crate::settings::flow_tests::{Fixture, until};
use std::sync::Arc;

fn connected(cx: &mut gpui::TestAppContext, scenario: &str) -> (Fixture, Entity<SessionView>) {
    let fixture = Fixture::with_scenario(cx, scenario);
    let session = if scenario == "agents" {
        "agent-parent"
    } else {
        "session-rich"
    };
    let view = cx.new(|cx| {
        let composer = cx.new(|cx| Composer::new(None, false, fixture.machine.clone(), cx));
        SessionView::new(
            DraftKey {
                environment_id: "local".into(),
                session_id: session.into(),
            },
            session.into(),
            composer,
            fixture.machine.clone(),
            Rc::new(Clock::system()),
            cx,
        )
    });
    until(cx, "the real conversation snapshot", |cx| {
        view.read(cx).live.value().is_some()
    });
    let projects = fixture
        .faults()
        .call::<minicode_connection::minicode_protocol::sessions::ProjectsList>(Default::default());
    view.update(cx, |view, cx| {
        view.set_agent_listing(
            AgentListing {
                paths: projects
                    .into_iter()
                    .map(|project| (project.id, project.cwd))
                    .collect(),
                ..Default::default()
            },
            cx,
        )
    });
    (fixture, view)
}

fn subscriptions(fixture: &Fixture, topic: &str, session: Option<&str>) -> usize {
    fixture
        .sent
        .frames
        .lock()
        .expect("sent frames")
        .iter()
        .filter(|frame| {
            let frame: serde_json::Value = serde_json::from_str(frame).expect("wire frame");
            frame["t"] == "sub"
                && frame["topic"] == topic
                && session.is_none_or(|session| frame["params"]["sessionId"] == session)
        })
        .count()
}

#[gpui::test]
fn a_github_reference_loads_its_details_on_hover_and_reports_unavailable_details(
    cx: &mut gpui::TestAppContext,
) {
    let (fixture, view) = connected(cx, "demo");
    let show_link = |view: &Entity<SessionView>, cx: &mut gpui::TestAppContext, url: &str| {
        view.update(cx, |view, cx| {
            let mut host = view.live.value().expect("snapshot").clone();
            host.session.blocks = serde_json::from_value::<Vec<Block>>(json!([
                {"id":"u", "role":"user", "text":url}
            ]))
            .expect("link message")
            .into_iter()
            .map(Arc::new)
            .collect();
            view.seed(host, cx);
        });
    };
    let ready_url = "https://github.com/minicode/minicode/issues/43";
    show_link(&view, cx, ready_url);
    let mounted = view.clone();
    let (_, cx) = cx.add_window_view(|_, cx| Pair {
        view: mounted,
        overview: cx.new(SessionOverview::new),
        history: cx.new(TurnHistory::new),
    });
    settle(cx);
    cx.executor().advance_clock(
        crate::transcript_prefs::PROMPT_RISE + crate::transcript_prefs::PROMPT_REVEAL,
    );
    settle(cx);
    assert!(fixture.calls("inbox.item").is_empty(), "details are lazy");
    let chip = cx
        .debug_bounds("github-work-item-chip")
        .expect("an issue chip, not a generic website title");
    cx.simulate_mouse_move(chip.center(), None, gpui::Modifiers::none());
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(220));
    settle(cx);
    until(cx, "both GitHub detail requests", |_| {
        !fixture.calls("inbox.item").is_empty() && !fixture.calls("inbox.details").is_empty()
    });
    let wait_for = |cx: &mut gpui::VisualTestContext, selector: &'static str| {
        let deadline = std::time::Instant::now() + Duration::from_secs(20);
        loop {
            cx.update(|window, _| window.refresh());
            cx.run_until_parked();
            if cx.debug_bounds(selector).is_some() {
                break;
            }
            assert!(std::time::Instant::now() < deadline, "{selector} is drawn");
            std::thread::sleep(Duration::from_millis(10));
        }
    };
    wait_for(cx, "github-work-item-ready");
    assert!(cx.debug_bounds("github-work-item-ready").is_some());
    cx.simulate_mouse_move(gpui::point(px(0.), px(0.)), None, gpui::Modifiers::none());
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(100));
    settle(cx);
    cx.update(|window, _| window.activate_window());
    cx.simulate_a11y_activation();
    let mut focused = false;
    for _ in 0..40 {
        cx.update(|window, cx| {
            window.focus_next(cx);
            window.refresh();
        });
        settle(cx);
        if cx
            .update(|window, _| minicode_ui::a11y::Tree::read(window))
            .and_then(|tree| tree.focused())
            .is_some_and(|control| control.name.starts_with("Open issue #43"))
        {
            focused = true;
            break;
        }
    }
    assert!(focused, "the GitHub link is keyboard reachable");
    assert!(
        cx.debug_bounds("github-work-item-ready").is_some(),
        "focus reopens details"
    );
    cx.simulate_keystrokes("enter");
    cx.simulate_event(gpui::KeyUpEvent {
        keystroke: gpui::Keystroke::parse("enter").expect("key"),
    });
    assert_eq!(cx.opened_url().as_deref(), Some(ready_url));
    for method in ["inbox.item", "inbox.details"] {
        fixture.faults().send(json!({"action":"fail", "method":method, "times":1, "error":crate::support::mock_fault::wire_error("unavailable", "synthetic lookup refusal")}));
    }
    show_link(&view, cx, "https://github.com/minicode/atlas-api/issues/53");
    settle(cx);
    cx.executor().advance_clock(
        crate::transcript_prefs::PROMPT_RISE + crate::transcript_prefs::PROMPT_REVEAL,
    );
    settle(cx);
    let chip = cx
        .debug_bounds("github-work-item-chip")
        .expect("another issue chip");
    cx.simulate_mouse_move(chip.center(), None, gpui::Modifiers::none());
    settle(cx);
    cx.executor().advance_clock(Duration::from_millis(220));
    settle(cx);
    wait_for(cx, "github-work-item-unavailable");
    assert!(cx.debug_bounds("github-work-item-unavailable").is_some());
}

#[gpui::test]
fn scrolling_to_the_top_reveals_the_mock_servers_oldest_turn(cx: &mut gpui::TestAppContext) {
    let (_fixture, view) = connected(cx, "demo");
    let first = cx.read(|cx| {
        view.read(cx)
            .live
            .value()
            .expect("snapshot")
            .session
            .blocks
            .iter()
            .find_map(|block| match block.as_ref() {
                Block::User(user) => Some(user.id.clone()),
                _ => None,
            })
            .expect("oldest user turn")
    });
    let mounted = view.clone();
    let (_, cx) = cx.add_window_view(|_, cx| Pair {
        view: mounted,
        overview: cx.new(SessionOverview::new),
        history: cx.new(TurnHistory::new),
    });
    settle(cx);
    let (viewport, distance) = view.read_with(cx, |view, _| {
        let state = view.transcript.feed().state();
        assert!(state.is_following_tail());
        (
            state.viewport_bounds(),
            state.max_offset_for_scrollbar().y + state.viewport_bounds().size.height,
        )
    });
    cx.simulate_event(gpui::ScrollWheelEvent {
        position: viewport.center(),
        delta: gpui::ScrollDelta::Pixels(gpui::point(px(0.), distance)),
        ..Default::default()
    });
    settle(cx);
    let row = cx
        .debug_bounds(format!("user-{first}").leak())
        .expect("the oldest prompt is drawn");
    assert!(
        viewport.contains(&row.center()),
        "{row:?} is inside {viewport:?}"
    );
    assert_eq!(
        view.read_with(cx, |view, _| view
            .transcript
            .feed()
            .state()
            .logical_scroll_top()
            .item_ix),
        0
    );
}

#[gpui::test]
fn an_external_git_refresh_rereads_the_open_sessions_changes(cx: &mut gpui::TestAppContext) {
    let (fixture, view) = connected(cx, "agents");
    let cwd = view.read_with(cx, |view, _| {
        crate::session_review::work_cwd(view.live.value().expect("session")).to_owned()
    });
    view.update(cx, |view, cx| {
        let mut host = view.live.value().expect("session").clone();
        host.checkpoint = None;
        view.seed(host, cx);
    });
    let mounted = view.clone();
    let (_, cx) = cx.add_window_view(|_, cx| Pair {
        view: mounted,
        overview: cx.new(SessionOverview::new),
        history: cx.new(TurnHistory::new),
    });
    settle(cx);
    let before = fixture.calls("checkpoints.status").len();
    cx.update(|_, cx| minicode_app_core::resource::refresh(&fixture.machine, &cwd, false, cx));
    until(cx, "the external refresh rereads the checkpoint", |_| {
        fixture.calls("checkpoints.status").len() > before
    });
    until(cx, "the changes card adopts the fresh checkpoint", |cx| {
        !crate::overview::changed_files(view.read(cx), cx)
            .1
            .is_empty()
    });
    settle(cx);
    assert!(
        cx.debug_bounds("session-review").is_some(),
        "the changes card is drawn again"
    );
    let before = fixture.calls("checkpoints.status").len();
    cx.update(|_, cx| {
        minicode_app_core::resource::refresh(&fixture.machine, "/another/checkout", false, cx)
    });
    settle(cx);
    assert_eq!(
        fixture.calls("checkpoints.status").len(),
        before,
        "another cwd does not reread this session"
    );
    cx.update(|_, cx| minicode_app_core::resource::resume_all(cx));
    until(cx, "resume rereads the checkpoint", |_| {
        fixture.calls("checkpoints.status").len() > before
    });
}

#[gpui::test]
fn a_childs_live_feed_resubscribes_after_a_gap(cx: &mut gpui::TestAppContext) {
    let (fixture, view) = connected(cx, "agents");
    until(cx, "a live child snapshot", |cx| {
        view.read(cx)
            .agent_feeds
            .live
            .values()
            .any(|agent| agent.facts.is_some())
    });
    let child = cx.read(|cx| {
        view.read(cx)
            .agent_feeds
            .live
            .iter()
            .find(|(_, agent)| agent.facts.is_some())
            .map(|(id, _)| id.clone())
            .expect("live child")
    });
    let before = subscriptions(&fixture, "session", Some(&child));
    fixture.faults().send(json!({ "action":"end", "topic":"session", "match":{"sessionId":child}, "end":"gap", "error":crate::support::mock_fault::wire_error("unavailable", "missed child events") }));
    until(cx, "a replacement child subscription", |_| {
        subscriptions(&fixture, "session", Some(&child)) > before
    });
    until(cx, "the child remains live", |cx| {
        view.read(cx).live_agent(&child).is_some()
    });
}
