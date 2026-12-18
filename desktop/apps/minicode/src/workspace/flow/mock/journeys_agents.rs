use minicode_connection::minicode_protocol::sessions::SessionsConfigure;

use super::journeys::{
    click, demo_flow, open_agent_parent, title_tabs, transcript_has, until_drawn,
};
use super::journeys_deck::frames;
use super::*;
use crate::settings::remaining::local::Local;
use crate::settings::runtime::SettingsRuntime;
use crate::support::mock_fault::{FaultControl, wire_error};
use crate::workspace::open_agent::{OPEN_AGENT_TITLE, unopenable};

const CHILD: &str = "agent-test-writer";
const WRITES: [&str; 7] = [
    "sessions.send",
    "sessions.steer",
    "sessions.queue",
    "sessions.cancel",
    "sessions.configure",
    "sessions.editLastTurn",
    "sessions.update",
];

fn follow_up(flow: &mut Flow, mode: &str) {
    flow.cx.update(|_, cx| {
        let store = cx.global::<SettingsRuntime>().store.clone();
        Local::write(&store, device::FOLLOW_UP, mode, cx).expect("the follow-up is saved")
    });
}

fn writes_since(flow: &Flow, from: usize) -> Vec<serde_json::Value> {
    frames(&flow.sent)
        .into_iter()
        .skip(from)
        .filter(|frame| {
            frame["t"] == "req" && WRITES.iter().any(|method| frame["method"] == *method)
        })
        .collect()
}

fn until_write(
    flow: &mut Flow,
    from: usize,
    method: &str,
    check: impl Fn(&serde_json::Value) -> bool,
) {
    let sent = flow.sent.clone();
    flow.until(&format!("the child gets {method}"), |_, _| {
        frames(&sent)
            .into_iter()
            .skip(from)
            .any(|frame| {
                frame["t"] == "req"
                    && frame["method"] == method
                    && frame["params"]["sessionId"] == CHILD
                    && check(&frame["params"])
            })
            .then_some(())
    });
}

#[gpui::test]
fn agents_does_not_send_steer_queue_stop_or_configure_the_parent_from_its_childs_composer(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "agents") else {
        return;
    };
    let configure = serde_json::from_value(serde_json::json!({
        "sessionId": CHILD,
        "harness": "claude",
        "model": "claude:opus-5-5",
        "modelSettings": { "effort": "high" },
        "runtimeMode": "supervised",
    }))
    .expect("configure params");
    flow.call::<SessionsConfigure>(configure);
    let preferences = tempfile::tempdir().expect("a settings root");
    flow.cx
        .update(|_, cx| crate::settings::runtime::init(preferences.path(), cx));
    flow.cx.update(|_, cx| {
        let store = cx.global::<SettingsRuntime>().store.clone();
        Local::write(&store, device::UNDO_SEND, "false", cx).expect("sends without the undo window")
    });
    open_agent_parent(&mut flow);
    click(&mut flow, &format!("overview-agent-{CHILD}"));
    flow.until("the child's own session opens", |workspace, cx| {
        (workspace
            .open
            .as_ref()
            .is_some_and(|view| view.read(cx).row_id() == CHILD)
            && transcript_has(
                workspace,
                cx,
                "Add a regression test for the expired-token path",
            ))
        .then_some(())
    });
    flow.until_action("the child's turn runs", ComposerPrimaryAction::Stop);
    let from = frames(&flow.sent).len();

    follow_up(&mut flow, "steer");
    flow.send("Check cancellation too");
    until_write(&mut flow, from, "sessions.steer", |params| {
        params["text"] == "Check cancellation too"
    });
    follow_up(&mut flow, "queue");
    flow.send("Wait for my review");
    until_write(&mut flow, from, "sessions.queue", |params| {
        params["text"] == "Wait for my review"
    });
    flow.stop();
    until_write(&mut flow, from, "sessions.cancel", |_| true);
    flow.until("the child's queue pauses", |workspace, cx| {
        live_value(workspace, cx)?
            .session
            .queue_status
            .filter(|status| {
                *status == minicode_connection::minicode_protocol::sessions::QueueStatus::Paused
            })
            .map(|_| ())
    });
    flow.until_action("the stopped child offers Send", ComposerPrimaryAction::Send);
    flow.send("Start a new turn");
    until_write(&mut flow, from, "sessions.send", |params| {
        params["text"] == "Start a new turn"
    });

    click(&mut flow, crate::access_picker::ACCESS_PICKER);
    click(&mut flow, "access-mode-Full access");
    until_write(&mut flow, from, "sessions.configure", |params| {
        params["runtimeMode"] == "full-access"
    });

    flow.until("the picker knows the child's model", |workspace, cx| {
        let composer = open_view(workspace).read(cx).composer().read(cx);
        let picker = composer.model_picker()?.read(cx);
        (!picker.current(cx).settings.is_empty()).then_some(())
    });
    click(&mut flow, "composer-model");
    let rail = flow
        .cx
        .debug_bounds("composer-effort-rail")
        .expect("the card's effort rail");
    flow.cx.simulate_click(
        gpui::point(rail.left() + gpui::px(16.), rail.center().y),
        gpui::Modifiers::none(),
    );
    flow.cx.run_until_parked();
    until_write(&mut flow, from, "sessions.configure", |params| {
        params["modelSettings"]["effort"] == "low"
    });

    let strays: Vec<serde_json::Value> = writes_since(&flow, from)
        .into_iter()
        .filter(|frame| frame["params"]["sessionId"] != CHILD)
        .collect();
    assert_eq!(strays, Vec::<serde_json::Value>::new());
}

#[gpui::test]
fn agents_says_so_when_an_agents_session_cant_be_opened(cx: &mut TestAppContext) {
    let Some((mut flow, server, runtime)) = demo_flow(cx, "agents") else {
        return;
    };
    open_agent_parent(&mut flow);
    until_drawn(&mut flow, "overview-agent-agent-token-fixer");
    let before = flow
        .workspace
        .read_with(flow.cx, |workspace, _| title_tabs(workspace));
    FaultControl::open(runtime.handle(), &server).send(serde_json::json!({
        "action": "fail",
        "topic": "session",
        "match": { "sessionId": "agent-token-fixer" },
        "error": wire_error("not_found", "agent-token-fixer is not served here"),
        "end": "not_found",
    }));
    click(&mut flow, "overview-agent-agent-token-fixer");
    let started = Instant::now();
    let prompt = loop {
        flow.cx.run_until_parked();
        if let Some(prompt) = flow.cx.pending_prompt() {
            break prompt;
        }
        assert!(
            started.elapsed() < WAIT,
            "no dialog says the agent can't be opened"
        );
        std::thread::sleep(POLL);
    };
    assert_eq!(
        prompt,
        (OPEN_AGENT_TITLE.to_owned(), unopenable("agent-token-fixer"))
    );
    let tabs = flow
        .workspace
        .read_with(flow.cx, |workspace, _| title_tabs(workspace));
    assert_eq!(tabs, before, "no tab opens for the agent");
}

#[gpui::test]
fn agents_keeps_overview_visibility_in_the_session_tab_when_opening_a_diff(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "agents") else {
        return;
    };
    open_agent_parent(&mut flow);
    click(&mut flow, "overview-tab-changes");
    click(&mut flow, "overview-change-README.md");
    flow.until("the diff opens in its own tab", |workspace, _| {
        title_tabs(workspace)
            .iter()
            .any(|(title, active)| *active && title.contains("Session Changes"))
            .then_some(())
    });
    flow.workspace.read_with(flow.cx, |workspace, cx| {
        assert!(!transcript_has(workspace, cx, "Fix the token refresh race"));
    });
    assert!(flow.cx.debug_bounds("overview-body").is_none());
    assert!(
        flow.cx.debug_bounds("overview-toggle").is_none(),
        "no feed under the diff for the toggle to float on"
    );
    flow.open("agent-parent");
    until_drawn(&mut flow, "overview-change-README.md");
    click(&mut flow, "overview-close");
    flow.cx.update(|window, _| window.refresh());
    flow.cx.run_until_parked();
    assert!(flow.cx.debug_bounds("overview-body").is_none());
}

fn open_overview_agent_after(flow: &mut Flow, modifiers: gpui::Modifiers) -> Vec<(String, bool)> {
    super::journeys::restored(flow);
    flow.workspace.update_in(flow.cx, |workspace, window, cx| {
        let row = workspace
            .sessions
            .rows()
            .find(|row| row.id == "agent-parent")
            .expect("the parent is listed")
            .clone();
        workspace.open_clicked(&row, modifiers, window, cx);
    });
    flow.until("the parent's transcript shows", |workspace, cx| {
        transcript_has(workspace, cx, "Fix the token refresh race").then_some(())
    });
    click(flow, "overview-toggle");
    click(flow, "overview-agent-agent-token-fixer");
    flow.until("the agent's own session opens", |workspace, cx| {
        workspace
            .open
            .as_ref()
            .is_some_and(|view| view.read(cx).row_id() == "agent-token-fixer")
            .then_some(())
    });
    flow.workspace
        .read_with(flow.cx, |workspace, _| title_tabs(workspace))
}

#[gpui::test]
fn agents_opens_an_agent_in_a_new_tab_beside_a_parent_opened_by_a_plain_click(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "agents") else {
        return;
    };
    let tabs = open_overview_agent_after(&mut flow, gpui::Modifiers::default());
    assert_eq!(
        tabs,
        vec![
            ("Harden token refresh".to_owned(), false),
            ("Token fixer".to_owned(), true),
        ]
    );
}

#[gpui::test]
fn agents_opens_an_agent_in_a_new_tab_beside_a_parent_opened_in_its_own_tab(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "agents") else {
        return;
    };
    let tabs = open_overview_agent_after(
        &mut flow,
        gpui::Modifiers {
            alt: true,
            ..Default::default()
        },
    );
    assert_eq!(
        tabs,
        vec![
            ("Review minicode · 6".to_owned(), false),
            ("Harden token refresh".to_owned(), false),
            ("Token fixer".to_owned(), true),
        ]
    );
}

fn painted_within(
    cx: &mut gpui::VisualTestContext,
    held: gpui::Bounds<gpui::Pixels>,
) -> gpui::Bounds<gpui::Pixels> {
    cx.update(|window, _| {
        let scale = window.scale_factor();
        window
            .painted_quads()
            .iter()
            .map(|quad| {
                gpui::Bounds::new(
                    gpui::point(
                        gpui::px(quad.bounds.origin.x.0 / scale),
                        gpui::px(quad.bounds.origin.y.0 / scale),
                    ),
                    gpui::size(
                        gpui::px(quad.bounds.size.width.0 / scale),
                        gpui::px(quad.bounds.size.height.0 / scale),
                    ),
                )
            })
            .filter(|quad| {
                quad.left() >= held.left()
                    && quad.right() <= held.right()
                    && quad.top() >= held.top()
                    && quad.bottom() <= held.bottom()
            })
            .reduce(|a, b| a.union(&b))
            .expect("the head orb paints its dots")
    })
}

#[gpui::test]
fn a_parent_whose_turn_ended_while_its_agents_run_shows_their_work_at_full_size_beside_stop(
    cx: &mut TestAppContext,
) {
    let Some((mut flow, _server, _runtime)) = demo_flow(cx, "agents") else {
        return;
    };
    open_agent_parent(&mut flow);
    flow.until_action(
        "the parent's running agents offer Stop",
        ComposerPrimaryAction::Stop,
    );
    let word = flow.until("the head's word names the agents' work", |workspace, cx| {
        workspace
            .open
            .as_ref()?
            .read(cx)
            .transcript()
            .ticking_statuses()
            .into_iter()
            .map(|(_, status)| status.label)
            .find(|label| label.contains("background agent"))
    });
    flow.cx.run_until_parked();
    assert!(
        flow.cx.debug_bounds("head-orb-idle").is_none(),
        "the head does not rest while its agents work and the composer offers Stop ({word})"
    );
    let held = flow
        .cx
        .debug_bounds("head-orb-agents")
        .expect("the head orb shows the agents' work the composer can stop");
    assert_eq!(held.size.width, gpui::px(crate::transcript::FEED_ORB));
    let painted = painted_within(flow.cx, held);
    assert!(
        painted.size.width.max(painted.size.height) > gpui::px(15.),
        "the agents head paints its full 25.5 pt shape (about 17.6 pt of ink), not the 18 pt rest (about 12.5 pt): {painted:?}"
    );
    assert_eq!(
        flow.workspace.read_with(flow.cx, |workspace, cx| {
            crate::workspace::flow::primary(workspace, cx)
        }),
        ComposerPrimaryAction::Stop
    );
}
