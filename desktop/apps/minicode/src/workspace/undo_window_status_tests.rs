use gpui::TestAppContext;
use minicode_app_client::rules::navigator::SessionSort;

use crate::workspace::narrow::tests::open;

#[gpui::test]
fn a_row_in_its_undo_window_keeps_its_working_agents_orb_and_count_in_the_rail_and_tab(
    cx: &mut TestAppContext,
) {
    use minicode_connection::minicode_protocol::sessions::{HostSessionSummary, SessionsListEvent};
    use serde_json::json;

    cx.update(minicode_ui::locator::start_locating);
    let (workspace, cx, _data) = open(cx);
    cx.simulate_a11y_activation();
    workspace.update(cx, |workspace, cx| {
        for (id, subagents) in [("sending-own", 2), ("sending-attached", 0)] {
            let row: HostSessionSummary = serde_json::from_value(json!({
                "id":id, "projectId":"p", "revision":1, "status":"idle", "createdAt":0,
                "updatedAt":3, "title":id, "harness":"claude", "cwd":"/work/p",
                "model":"", "runtimeMode":"supervised", "sending":true,
                "runningSubagents":subagents
            }))
            .expect("summary");
            workspace
                .sessions
                .apply_event(
                    "p",
                    SessionsListEvent::Upsert {
                        session: Box::new(row),
                    },
                )
                .expect("upsert");
        }
        let active = serde_json::from_value(json!([{
            "id":"attached-worker", "revision":2,
            "row":{"projectId":"p", "title":"Worker", "status":"running", "needsInput":false,
                "createdAt":1, "parentSessionId":"sending-attached"}
        }]))
        .expect("machine activity");
        workspace.sessions.set_activity([(None, active)].into());
        workspace.set_session_sort(SessionSort::Priority, cx);
    });
    cx.run_until_parked();
    let frame = cx.update(minicode_ui::locator::fresh_frame);
    for id in ["sending-own", "sending-attached"] {
        let selector = format!("rail-orb-{id}");
        assert!(
            frame
                .iter()
                .any(|entry| entry.id.as_deref() == Some(selector.as_str())
                    && entry.label == "Working"),
            "{selector}: {frame:?}"
        );
    }
    let controls = cx
        .update(|window, _| minicode_ui::a11y::Tree::read(window))
        .expect("the rendered rail")
        .controls();
    for count in ["2", "1"] {
        assert!(
            controls.contains(&minicode_ui::a11y::Control::new("Status", count)),
            "{count}: {controls:?}"
        );
    }
    workspace.read_with(cx, |workspace, _| {
        for id in ["sending-own", "sending-attached"] {
            assert_eq!(
                workspace
                    .tab_statuses()
                    .session(id, false)
                    .expect("tab row")
                    .1,
                super::tabs::TabActivity::Working,
                "{id}"
            );
        }
    });
}
